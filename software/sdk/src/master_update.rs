//! Master firmware updates: a command reboots the Teensy into its own
//! bootloader (PJRC's HalfKay), and the new firmware is written to that over
//! HID (`docs/USB_PROTOCOL.md` → "firmware updates through the SDK"). The
//! write protocol is `teensy_loader_cli`'s for the Teensy 4.0.
//!
//! The bootloader is on a chip of its own, so a failed or interrupted write
//! leaves a master that can be written again: the board's button starts the
//! bootloader if nothing else will.

use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::context::{Context, Shared};
use crate::error::{Error, Result};
use crate::events::Event;
use crate::pad::PadShared;
use crate::transport::Bootloader;
use crate::update::crc32;

/// The i.MX RT1062's flash as a Teensy hex file addresses it.
const FLASH_BASE: u32 = 0x6000_0000;
/// What a Teensy 4.0 program may fill; the rest holds the EEPROM emulation
/// (the saved config) and the bootloader's own space.
const FLASH_SIZE: u32 = 2_031_616;
pub(crate) const BLOCK: usize = 1024;
/// A HalfKay report: a 64-byte header, then the block.
pub(crate) const PACKET: usize = 64 + BLOCK;
/// The USB product name of the master's firmware, as it is in the image.
const PRODUCT_UTF16: &[u8] = b"K\0r\0a\0k\0e\0n\0P\0a\0d\0";

/// How long to wait for the bootloader to appear after the reboot command.
const RESTART_TIMEOUT: Duration = Duration::from_secs(10);
/// The first blocks wait for the chip erase.
const ERASE_TIMEOUT: Duration = Duration::from_secs(45);
const SLOW_BLOCKS: usize = 5;
const BLOCK_TIMEOUT: Duration = Duration::from_millis(500);
/// How long the new firmware has to come back as a pad.
const RETURN_TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);

/// Master firmware from the `.hex` the build makes.
#[derive(Clone)]
pub struct MasterImage {
    /// From the start of flash, gaps filled as erased.
    data: Arc<[u8]>,
    crc: u32,
}

impl fmt::Debug for MasterImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MasterImage({} B, {:08X})", self.data.len(), self.crc)
    }
}

/// Why a file isn't master firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MasterImageError {
    /// Not Intel HEX, or a damaged one, at this line.
    BadHex(usize),
    /// Data outside a Teensy 4.0's program flash.
    OutOfRange,
    /// No Teensy 4 boot header.
    NotTeensy4,
    /// Teensy 4 firmware, but not the KrakenPad master's.
    NotKrakenPad,
}

impl fmt::Display for MasterImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MasterImageError::BadHex(line) => write!(f, "not a sound Intel HEX file (line {line})"),
            MasterImageError::OutOfRange => f.write_str("not built for a Teensy 4.0"),
            MasterImageError::NotTeensy4 => f.write_str("not Teensy 4 firmware"),
            MasterImageError::NotKrakenPad => f.write_str("not KrakenPad master firmware"),
        }
    }
}

impl std::error::Error for MasterImageError {}

fn hex_record(line: &str) -> Option<Vec<u8>> {
    let s = line.strip_prefix(':')?.as_bytes();
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes: Vec<u8> = s
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect::<Option<_>>()?;
    let sum = bytes.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    (bytes.len() >= 5 && bytes.len() == 5 + bytes[0] as usize && sum == 0).then_some(bytes)
}

impl MasterImage {
    pub fn from_hex(text: &[u8]) -> std::result::Result<Self, MasterImageError> {
        use MasterImageError::*;
        let text = std::str::from_utf8(text).map_err(|_| BadHex(1))?;
        let mut data = Vec::new();
        let mut upper = 0u32;
        let mut ended = false;
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let bad = BadHex(n + 1);
            let r = hex_record(line).ok_or(bad)?;
            let at = u16::from_be_bytes([r[1], r[2]]) as u32;
            let body = &r[4..r.len() - 1];
            match r[3] {
                0 => {
                    let start = upper
                        .checked_add(at)
                        .and_then(|a| a.checked_sub(FLASH_BASE))
                        .ok_or(OutOfRange)?;
                    let end = start as usize + body.len();
                    if end > FLASH_SIZE as usize {
                        return Err(OutOfRange);
                    }
                    if end > data.len() {
                        data.resize(end, 0xFF);
                    }
                    data[start as usize..end].copy_from_slice(body);
                }
                1 => {
                    ended = true;
                    break;
                }
                2 | 4 if body.len() == 2 => {
                    let v = u16::from_be_bytes([body[0], body[1]]) as u32;
                    upper = v << if r[3] == 4 { 16 } else { 4 };
                }
                // Start addresses: the boot header says where to start.
                3 | 5 => {}
                _ => return Err(bad),
            }
        }
        // A file cut short would otherwise be written as if whole.
        if !ended {
            return Err(BadHex(text.lines().count()));
        }
        // The FlexSPI config block, then the image vector table's header.
        if !data.starts_with(b"FCFB") || data.get(0x1000..0x1003) != Some(&[0xD1, 0x00, 0x20]) {
            return Err(NotTeensy4);
        }
        if !data
            .windows(PRODUCT_UTF16.len())
            .any(|w| w == PRODUCT_UTF16)
        {
            return Err(NotKrakenPad);
        }
        let crc = crc32(&data);
        Ok(MasterImage {
            data: data.into(),
            crc,
        })
    }

    /// Bytes of flash it fills.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Of the flash contents, to tell two files apart.
    pub fn crc32(&self) -> u32 {
        self.crc
    }

    /// The blocks to write: the first always, as it erases the chip, then
    /// every one holding anything.
    fn blocks(&self) -> Vec<usize> {
        self.data
            .chunks(BLOCK)
            .enumerate()
            .filter(|(i, c)| *i == 0 || c.iter().any(|&b| b != 0xFF))
            .map(|(i, _)| i)
            .collect()
    }

    fn packet(&self, block: usize) -> [u8; PACKET] {
        let mut p = [0u8; PACKET];
        let at = block * BLOCK;
        p[..3].copy_from_slice(&(at as u32).to_le_bytes()[..3]);
        p[64..].fill(0xFF);
        let chunk = &self.data[at..self.data.len().min(at + BLOCK)];
        p[64..64 + chunk.len()].copy_from_slice(chunk);
        p
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MasterUpdateStage {
    /// Waiting for the Teensy's bootloader.
    Restarting,
    Writing,
    /// Written; waiting for it to come back as a pad.
    Starting,
    /// [`MasterUpdateStatus::result`] says how it ended.
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MasterUpdateError {
    /// Talking to the master failed before it restarted.
    Sdk(Error),
    /// The Teensy's bootloader never showed up.
    NoBootloader,
    /// More than one Teensy is in its bootloader; which is which can't be told.
    SeveralBootloaders,
    /// A block couldn't be written. The master stays in its bootloader.
    WriteFailed,
    /// Written, but no pad came back.
    NotBack,
}

impl fmt::Display for MasterUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MasterUpdateError::Sdk(e) => e.fmt(f),
            MasterUpdateError::NoBootloader => {
                f.write_str("no Teensy bootloader appeared: press the button on the Teensy")
            }
            MasterUpdateError::SeveralBootloaders => {
                f.write_str("more than one Teensy is in its bootloader: leave only one plugged in")
            }
            MasterUpdateError::WriteFailed => f.write_str("writing to the Teensy failed"),
            MasterUpdateError::NotBack => f.write_str("written, but the pad didn't come back"),
        }
    }
}

impl std::error::Error for MasterUpdateError {}

/// Where a master update is, or how the last one ended. One at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasterUpdateStatus {
    /// The pad it was started on; None for one already in its bootloader.
    pub player: Option<u8>,
    pub stage: MasterUpdateStage,
    pub blocks_written: usize,
    pub blocks: usize,
    /// Set at [`MasterUpdateStage::Finished`]: the build tag the restarted
    /// master reports.
    pub result: Option<std::result::Result<u32, MasterUpdateError>>,
}

impl MasterUpdateStatus {
    pub fn running(&self) -> bool {
        self.stage != MasterUpdateStage::Finished
    }
}

#[derive(Default)]
pub(crate) struct MasterSlot(pub Mutex<Option<MasterUpdateStatus>>);

fn set(shared: &Shared, f: impl FnOnce(&mut MasterUpdateStatus)) {
    if let Some(s) = shared.master.0.lock().unwrap().as_mut() {
        f(s);
    }
}

fn stage(shared: &Shared, stage: MasterUpdateStage) {
    set(shared, |s| s.stage = stage);
    shared.events.push(Event::MasterUpdateProgress);
    shared.events.wake();
}

/// The only bootloader plugged in, waiting for one to appear.
fn open_bootloader(shared: &Shared) -> std::result::Result<Box<dyn Bootloader>, MasterUpdateError> {
    let deadline = Instant::now() + RESTART_TIMEOUT;
    loop {
        {
            let mut opener = shared.opener.lock().unwrap();
            let found = opener.bootloaders();
            if found.len() > 1 {
                return Err(MasterUpdateError::SeveralBootloaders);
            }
            // Just enumerated, it may not open at the first try.
            if let Some(Ok(b)) = found.first().map(|p| opener.open_bootloader(p)) {
                return Ok(b);
            }
        }
        if Instant::now() >= deadline {
            return Err(MasterUpdateError::NoBootloader);
        }
        thread::sleep(POLL);
    }
}

fn write(
    shared: &Shared,
    image: &MasterImage,
    boot: &mut dyn Bootloader,
) -> std::result::Result<(), MasterUpdateError> {
    for (n, block) in image.blocks().into_iter().enumerate() {
        let packet = image.packet(block);
        let timeout = if n < SLOW_BLOCKS {
            ERASE_TIMEOUT
        } else {
            BLOCK_TIMEOUT
        };
        // The bootloader refuses writes while it is busy: try until it takes
        // one.
        let deadline = Instant::now() + timeout;
        while boot.write(&packet).is_err() {
            if Instant::now() >= deadline {
                return Err(MasterUpdateError::WriteFailed);
            }
            thread::sleep(Duration::from_millis(10));
        }
        set(shared, |s| s.blocks_written = n + 1);
    }
    // Address 0xFFFFFF starts the new program. It may leave the bus before the
    // write is acknowledged.
    let mut jump = [0u8; PACKET];
    jump[..3].fill(0xFF);
    let _ = boot.write(&jump);
    Ok(())
}

/// Waits for a pad that wasn't there before the write, and returns its build.
fn wait_for_pad(
    shared: &Shared,
    player: Option<u8>,
    before: &[Arc<PadShared>],
) -> std::result::Result<u32, MasterUpdateError> {
    let deadline = Instant::now() + RETURN_TIMEOUT;
    while Instant::now() < deadline {
        let back = shared.pads().into_iter().find(|p| {
            player.is_none_or(|n| p.player() == n)
                && !before.iter().any(|b| Arc::ptr_eq(b, &p.inner))
        });
        if let Some(pad) = back {
            return Ok(pad.info().build_tag);
        }
        thread::sleep(POLL);
    }
    Err(MasterUpdateError::NotBack)
}

fn run(
    shared: &Shared,
    pad: Option<crate::Pad>,
    image: &MasterImage,
) -> std::result::Result<u32, MasterUpdateError> {
    let player = pad.as_ref().map(crate::Pad::player);
    if let Some(pad) = pad {
        // A fresh look: restarting one while another waits would leave two.
        if !shared.opener.lock().unwrap().bootloaders().is_empty() {
            return Err(MasterUpdateError::SeveralBootloaders);
        }
        pad.flush_config().map_err(MasterUpdateError::Sdk)?;
        pad.reboot_to_bootloader().map_err(MasterUpdateError::Sdk)?;
    }
    let mut boot = open_bootloader(shared)?;
    stage(shared, MasterUpdateStage::Writing);
    let before: Vec<Arc<PadShared>> = shared.pads().into_iter().map(|p| p.inner).collect();
    write(shared, image, boot.as_mut())?;
    drop(boot);
    stage(shared, MasterUpdateStage::Starting);
    wait_for_pad(shared, player, &before)
}

impl Context {
    /// Teensys sitting in their bootloader, as of the last scan (about a
    /// second ago at most): a master left there by a failed update, or one
    /// whose button was pressed.
    pub fn bootloaders_waiting(&self) -> usize {
        self.shared.bootloaders.load(Ordering::Relaxed)
    }

    /// The master update running now, or the last one.
    pub fn master_update_status(&self) -> Option<MasterUpdateStatus> {
        self.shared.master.0.lock().unwrap().clone()
    }

    /// Starts writing `image` to a master and returns at once.
    /// [`Context::master_update_status`] says where it is,
    /// [`Event::MasterUpdateProgress`] when the stage changes and
    /// [`Event::MasterUpdateFinished`] when it ends.
    ///
    /// With `player`, that pad is restarted into its bootloader first, after
    /// any queued config is saved. With None, the Teensy already in its
    /// bootloader is written. Either way only one Teensy may be in its
    /// bootloader, as they can't be told apart, and **the SDK can't tell what
    /// board it is**: it must be a KrakenPad master's Teensy 4.0.
    ///
    /// The saved config stays. **Never during gameplay**, and keep the program
    /// running until it finishes.
    pub fn start_master_update(&self, player: Option<u8>, image: &MasterImage) -> Result<()> {
        let pad = match player {
            Some(n) => Some(self.pad(n).ok_or(Error::Disconnected)?),
            None => None,
        };
        let waiting = self.bootloaders_waiting();
        // Restarting one while another waits would leave two.
        if waiting != usize::from(player.is_none()) {
            return Err(Error::Bootloaders(waiting));
        }
        {
            let mut slot = self.shared.master.0.lock().unwrap();
            let updating = |p: crate::Pad| p.update_status().is_some_and(|s| s.running());
            if slot.as_ref().is_some_and(MasterUpdateStatus::running)
                || self.pads().into_iter().any(updating)
            {
                return Err(Error::UpdateRunning);
            }
            *slot = Some(MasterUpdateStatus {
                player,
                stage: MasterUpdateStage::Restarting,
                blocks_written: 0,
                blocks: image.blocks().len(),
                result: None,
            });
        }
        let shared = self.shared.clone();
        let image = image.clone();
        let started = thread::Builder::new()
            .name("krakenpad-master-update".into())
            .spawn(move || {
                let result = run(&shared, pad, &image);
                let ok = result.is_ok();
                set(&shared, |s| {
                    s.stage = MasterUpdateStage::Finished;
                    s.result = Some(result);
                });
                shared.events.push(Event::MasterUpdateFinished { ok });
                shared.events.wake();
            });
        if let Err(e) = started {
            *self.shared.master.0.lock().unwrap() = None;
            return Err(Error::Hid(format!(
                "could not start the update thread: {e}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn record(kind: u8, at: u16, body: &[u8]) -> String {
        let mut r = vec![body.len() as u8, (at >> 8) as u8, at as u8, kind];
        r.extend(body);
        r.push(r.iter().fold(0u8, |a, &b| a.wrapping_sub(b)));
        format!(
            ":{}\n",
            r.iter().map(|b| format!("{b:02X}")).collect::<String>()
        )
    }

    /// `parts` at offsets into flash, as a hex file.
    fn hex_of(parts: &[(u32, &[u8])]) -> String {
        let mut out = String::new();
        for &(offset, data) in parts {
            for (i, chunk) in data.chunks(16).enumerate() {
                let a = FLASH_BASE + offset + 16 * i as u32;
                out += &record(4, 0, &((a >> 16) as u16).to_be_bytes());
                out += &record(0, a as u16, chunk);
            }
        }
        out + ":00000001FF\n"
    }

    /// A valid image of 3 KB and a bit, with a blank block in it.
    pub(crate) fn hex() -> String {
        let code: Vec<u8> = (0..40u8).chain(PRODUCT_UTF16.iter().copied()).collect();
        hex_of(&[
            (0, b"FCFB"),
            (0x1000, &[0xD1, 0x00, 0x20, 0x43]),
            (0x1800, &code),
        ])
    }

    #[test]
    fn only_krakenpad_masters_are_accepted() {
        let image = MasterImage::from_hex(hex().as_bytes()).unwrap();
        assert_eq!(image.len(), 0x1800 + 58);
        assert_eq!(image.blocks(), [0, 4, 6], "blank blocks are skipped");
        let p = image.packet(4);
        assert_eq!(&p[..4], &[0, 0x10, 0, 0]);
        assert_eq!(&p[64..68], &[0xD1, 0x00, 0x20, 0x43]);
        assert!(p[68..].iter().all(|&b| b == 0xFF));

        let err = |s: String| MasterImage::from_hex(s.as_bytes()).unwrap_err();
        use MasterImageError::*;
        assert_eq!(err("\u{1}binary".into()), BadHex(1));
        assert_eq!(err(hex().replace(":00000001FF\n", "")), BadHex(12));
        let damaged = hex().replacen("46434642", "46434643", 1);
        assert_eq!(err(damaged), BadHex(2), "checksum");
        assert_eq!(err(hex_of(&[(0, b"FCFB")])), NotTeensy4);
        assert_eq!(
            err(hex_of(&[(0, b"FCFB"), (0x1000, &[0xD1, 0x00, 0x20, 0x43])])),
            NotKrakenPad
        );
        assert_eq!(err(hex_of(&[(FLASH_SIZE, b"x")])), OutOfRange);
    }
}
