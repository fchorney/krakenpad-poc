//! Panel firmware updates over the bus, through the master's passthrough
//! (`docs/FIELD_UPDATE.md`). The same sequence, timeouts and abort rules as
//! `tools/panel_update.py`; the master only forwards frames.
//!
//! Nothing is installed anywhere until every participating panel holds a
//! verified copy. A failure or a cancel before that releases the panels, which
//! restart the firmware they had. A failure after it leaves them held in their
//! bootloaders, so the pad never runs a mix; running the update again finishes
//! it.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::NUM_PANELS;
use crate::error::{Error, Result};
use crate::events::Event;
use crate::pad::Pad;
use crate::protocol::u32_at;

const BCAST: u8 = 0xFF;
pub(crate) const BLOCK: usize = 64;
const APP_BASE: u32 = 0x1000_8000;
const APP_SIZE: u32 = 480 * 1024;
/// The vector table follows the app's own (unused) boot2 slot.
const APP_VTOR_OFFSET: u32 = 0x100;

/// `'B'` every 20 ms this many times: long enough that a panel booting
/// meanwhile hears it in its listen window.
const HOLD_FRAMES: usize = 50;
const HOLD_GAP: Duration = Duration::from_millis(20);
/// One wait for a panel's reply.
const REPLY: Duration = Duration::from_millis(50);
const ERASE_TIMEOUT: Duration = Duration::from_secs(30);
const STAGE_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(30);

// The bootloader's states ('q' byte 0).
const ST_RECEIVING: u8 = 2;
const ST_STAGED: u8 = 3;
const ST_CRC_FAIL: u8 = 4;
const ST_REFUSED: u8 = 5;
const ST_INSTALLED: u8 = 6;
const ST_COPY_FAIL: u8 = 7;

/// A panel application image: the `.bin` of an app linked behind the
/// bootloader.
#[derive(Clone)]
pub struct PanelImage {
    data: Arc<[u8]>,
    crc: u32,
}

impl fmt::Debug for PanelImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PanelImage({} B, {:08X})", self.data.len(), self.crc)
    }
}

/// Why a file isn't a panel application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    TooLarge(usize),
    TooSmall,
    /// The initial stack pointer isn't in the panel's RAM.
    NotPanelFirmware,
    /// Linked at 0x10000000: it would install and then never run.
    Standalone,
    /// The reset vector is outside the app region.
    BadResetVector(u32),
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::TooLarge(n) => {
                write!(f, "{n} bytes; the app region holds {APP_SIZE}")
            }
            ImageError::TooSmall => f.write_str("too small to be a panel application"),
            ImageError::NotPanelFirmware => f.write_str("not a panel application"),
            ImageError::Standalone => f.write_str(
                "a standalone build: rebuild it to run behind the bootloader \
                 (PANEL_UNDER_BOOTLOADER=ON)",
            ),
            ImageError::BadResetVector(pc) => {
                write!(f, "reset vector {pc:#010x} is outside the app region")
            }
        }
    }
}

impl std::error::Error for ImageError {}

impl PanelImage {
    /// Checked against the app region's fixed requirements: its size, and a
    /// vector table whose stack is in RAM and whose reset handler lies inside
    /// the region.
    pub fn new(data: Vec<u8>) -> std::result::Result<Self, ImageError> {
        if data.len() > APP_SIZE as usize {
            return Err(ImageError::TooLarge(data.len()));
        }
        let v = APP_VTOR_OFFSET as usize;
        if data.len() < v + 8 {
            return Err(ImageError::TooSmall);
        }
        let (sp, pc) = (u32_at(&data, v), u32_at(&data, v + 4));
        if !(0x2000_0000..=0x2004_2000).contains(&sp) {
            return Err(ImageError::NotPanelFirmware);
        }
        if pc & 1 == 0 || !(APP_BASE + APP_VTOR_OFFSET..APP_BASE + APP_SIZE).contains(&pc) {
            return Err(if (0x1000_0000..APP_BASE).contains(&pc) {
                ImageError::Standalone
            } else {
                ImageError::BadResetVector(pc)
            });
        }
        let crc = crc32(&data);
        Ok(PanelImage {
            data: data.into(),
            crc,
        })
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// What a panel running this image reports.
    pub fn crc32(&self) -> u32 {
        self.crc
    }

    fn blocks(&self) -> usize {
        self.data.len().div_ceil(BLOCK)
    }

    /// A `'D'` payload: the block number, then the block.
    fn block(&self, i: usize) -> Vec<u8> {
        let end = ((i + 1) * BLOCK).min(self.data.len());
        let mut p = (i as u16).to_le_bytes().to_vec();
        p.extend_from_slice(&self.data[i * BLOCK..end]);
        p
    }
}

/// zlib's CRC-32, as the bootloader computes it.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

#[derive(Clone, Copy, Debug)]
pub struct UpdateOptions {
    /// Bit n = update panel n.
    pub panels: u16,
    /// Also reinstall on panels that already run this image.
    pub force: bool,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        UpdateOptions {
            panels: 0x1FF,
            force: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStage {
    /// Getting every panel into its bootloader.
    Holding,
    /// Asking each panel what it runs.
    Surveying,
    Erasing,
    Sending,
    /// Re-sending what panels missed, until each has a verified copy.
    Verifying,
    /// Past here it can't be cancelled.
    Installing,
    /// [`UpdateStatus::result`] says how it ended.
    Finished,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelUpdate {
    /// Not selected, or not asked yet.
    #[default]
    Unknown,
    NoReply,
    /// Already runs this image; left alone.
    UpToDate,
    /// Taking the update; `missing` blocks are still to arrive.
    Receiving {
        missing: u16,
    },
    Staged,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// Talking to the master failed.
    Sdk(Error),
    /// No selected panel answered.
    NoPanels,
    /// A panel reported a failure.
    Panel {
        panel: u8,
        what: &'static str,
    },
    /// Panels (bit n = panel n) didn't get there in time.
    TimedOut {
        panels: u16,
        waiting_for: &'static str,
    },
    /// A panel's missing-block count stopped falling.
    Stuck {
        panel: u8,
        missing: u16,
    },
    Cancelled,
}

impl From<Error> for UpdateError {
    fn from(e: Error) -> Self {
        UpdateError::Sdk(e)
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Sdk(e) => e.fmt(f),
            UpdateError::NoPanels => f.write_str(
                "no panel answered: check the bus, the DIP IDs and that the bootloader is installed",
            ),
            UpdateError::Panel { panel, what } => write!(f, "panel {panel}: {what}"),
            UpdateError::TimedOut {
                panels,
                waiting_for,
            } => {
                let list: Vec<String> = (0..NUM_PANELS)
                    .filter(|p| panels >> p & 1 != 0)
                    .map(|p| p.to_string())
                    .collect();
                write!(f, "panel(s) {} never {waiting_for}", list.join(", "))
            }
            UpdateError::Stuck { panel, missing } => {
                write!(f, "panel {panel} stuck with {missing} blocks missing")
            }
            UpdateError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// Where a pad's update is, or how the last one ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatus {
    pub stage: UpdateStage,
    pub panels: [PanelUpdate; NUM_PANELS],
    pub blocks_sent: usize,
    pub blocks: usize,
    pub image_crc: u32,
    /// Panels may hold the new image: the update can no longer be cancelled,
    /// and a failure leaves them held in their bootloaders.
    pub committed: bool,
    /// Set at [`UpdateStage::Finished`].
    pub result: Option<std::result::Result<(), UpdateError>>,
}

impl UpdateStatus {
    pub fn running(&self) -> bool {
        self.stage != UpdateStage::Finished
    }
}

/// The update's state on a pad.
#[derive(Default)]
pub(crate) struct UpdateSlot {
    pub status: Option<UpdateStatus>,
    pub cancel: Arc<AtomicBool>,
}

/// A frame heard on the bus: command, address, payload.
pub(crate) type BusFrame = (u8, u8, Vec<u8>);

struct BootStatus {
    state: u8,
    app_crc: u32,
    missing_count: u16,
    missing: Vec<u16>,
}

impl BootStatus {
    fn parse(p: &[u8]) -> Option<Self> {
        if p.len() < 16 {
            return None;
        }
        Some(BootStatus {
            state: p[0],
            app_crc: u32_at(p, 8),
            missing_count: u16::from_le_bytes([p[2], p[3]]),
            missing: p[16..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .collect(),
        })
    }

    fn failure(&self) -> Option<&'static str> {
        match self.state {
            ST_CRC_FAIL => Some("the copy it received failed its CRC"),
            ST_REFUSED => Some("refused the image"),
            ST_COPY_FAIL => Some("installing it failed"),
            _ => None,
        }
    }
}

struct Updater {
    pad: Pad,
    image: PanelImage,
    options: UpdateOptions,
    cancel: Arc<AtomicBool>,
    frames: Receiver<BusFrame>,
}

impl Updater {
    fn status(&self, f: impl FnOnce(&mut UpdateStatus)) {
        if let Some(s) = self.pad.inner.update.lock().unwrap().status.as_mut() {
            f(s);
        }
    }

    fn stage(&self, stage: UpdateStage) {
        self.status(|s| s.stage = stage);
        let player = self.pad.player();
        self.pad.inner.events.push(Event::UpdateProgress { player });
        self.pad.inner.events.wake();
    }

    fn check_cancel(&self) -> std::result::Result<(), UpdateError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        Ok(())
    }

    fn send(&self, cmd: u8, addr: u8, payload: &[u8]) -> Result<()> {
        self.pad.bus_frame(cmd, addr, payload)
    }

    fn broadcast(&self, cmd: u8, times: usize) -> Result<()> {
        for _ in 0..times {
            self.send(cmd, BCAST, &[])?;
            thread::sleep(HOLD_GAP);
        }
        Ok(())
    }

    /// `'Q'` one panel. None if it didn't answer.
    fn query(&self, panel: u8, tries: usize) -> Result<Option<BootStatus>> {
        for _ in 0..tries {
            while self.frames.try_recv().is_ok() {}
            self.send(b'Q', panel, &[])?;
            let deadline = Instant::now() + REPLY;
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match self.frames.recv_timeout(left) {
                    Ok((b'q', a, p)) if a == panel => {
                        if let Some(s) = BootStatus::parse(&p) {
                            return Ok(Some(s));
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        Ok(None)
    }

    /// Polls `panels` until each reports `want`, calling `other` for one that
    /// answers with anything else that isn't a failure. A panel busy erasing
    /// or copying doesn't answer, so silence is normal until the timeout.
    fn wait_state(
        &self,
        panels: &[u8],
        want: u8,
        waiting_for: &'static str,
        timeout: Duration,
        mut other: impl FnMut(&Self, u8, &BootStatus) -> std::result::Result<(), UpdateError>,
    ) -> std::result::Result<(), UpdateError> {
        let mut waiting = panels.to_vec();
        let deadline = Instant::now() + timeout;
        while !waiting.is_empty() && Instant::now() < deadline {
            if !self.committed() {
                self.check_cancel()?;
            }
            for panel in waiting.clone() {
                let Some(st) = self.query(panel, 1)? else {
                    continue;
                };
                if st.state == want {
                    waiting.retain(|&p| p != panel);
                    let now = match want {
                        ST_STAGED => PanelUpdate::Staged,
                        ST_INSTALLED => PanelUpdate::Installed,
                        _ => PanelUpdate::Receiving {
                            missing: st.missing_count,
                        },
                    };
                    self.status(|s| s.panels[panel as usize] = now);
                } else if let Some(what) = st.failure() {
                    return Err(UpdateError::Panel { panel, what });
                } else {
                    other(self, panel, &st)?;
                }
            }
            thread::sleep(HOLD_GAP);
        }
        if waiting.is_empty() {
            return Ok(());
        }
        Err(UpdateError::TimedOut {
            panels: waiting.iter().fold(0, |m, &p| m | 1 << p),
            waiting_for,
        })
    }

    fn committed(&self) -> bool {
        let slot = self.pad.inner.update.lock().unwrap();
        slot.status.as_ref().is_some_and(|s| s.committed)
    }

    fn stream_all(&self) -> std::result::Result<(), UpdateError> {
        for i in 0..self.image.blocks() {
            self.check_cancel()?;
            self.send(b'D', BCAST, &self.image.block(i))?;
            self.status(|s| s.blocks_sent = i + 1);
        }
        Ok(())
    }

    fn run(&self) -> std::result::Result<(), UpdateError> {
        self.stage(UpdateStage::Holding);
        for _ in 0..HOLD_FRAMES {
            self.check_cancel()?;
            self.broadcast(b'B', 1)?;
        }
        thread::sleep(Duration::from_millis(300));

        self.stage(UpdateStage::Surveying);
        let mut present = 0;
        let mut targets = Vec::new();
        for panel in (0..NUM_PANELS as u8).filter(|p| self.options.panels >> p & 1 != 0) {
            self.check_cancel()?;
            let found = match self.query(panel, 3)? {
                None => PanelUpdate::NoReply,
                Some(st) => {
                    present += 1;
                    if self.options.force || st.app_crc != self.image.crc {
                        targets.push(panel);
                        PanelUpdate::Receiving {
                            missing: self.image.blocks() as u16,
                        }
                    } else {
                        PanelUpdate::UpToDate
                    }
                }
            };
            self.status(|s| s.panels[panel as usize] = found);
        }
        if present == 0 {
            return Err(UpdateError::NoPanels);
        }
        if targets.is_empty() {
            return Ok(()); // the release at the end restarts them
        }

        // 'U' and 'A' go to each target by address, never broadcast: every
        // panel is held, and a held panel acts on any broadcast. 'D' can stay
        // broadcast, as a panel that got no 'U' drops it.
        self.stage(UpdateStage::Erasing);
        let mut begin = (self.image.len() as u32).to_le_bytes().to_vec();
        begin.extend(self.image.crc.to_le_bytes());
        for &panel in &targets {
            self.send(b'U', panel, &begin)?;
        }
        self.wait_state(
            &targets,
            ST_RECEIVING,
            "started receiving",
            ERASE_TIMEOUT,
            |u, panel, _| Ok(u.send(b'U', panel, &begin)?),
        )?;

        self.stage(UpdateStage::Sending);
        self.stream_all()?;
        thread::sleep(Duration::from_millis(100));

        self.stage(UpdateStage::Verifying);
        let mut history: [Vec<u16>; NUM_PANELS] = Default::default();
        self.wait_state(
            &targets,
            ST_STAGED,
            "verified their copy",
            STAGE_TIMEOUT,
            |u, panel, st| {
                if st.state != ST_RECEIVING {
                    return Ok(());
                }
                let missing = st.missing_count;
                u.status(|s| s.panels[panel as usize] = PanelUpdate::Receiving { missing });
                let h = &mut history[panel as usize];
                h.push(missing);
                if h.len() > 6 && missing >= h[h.len() - 6] {
                    return Err(UpdateError::Stuck { panel, missing });
                }
                if missing > 256 {
                    u.stream_all()?;
                } else {
                    for &i in &st.missing {
                        if (i as usize) < u.image.blocks() {
                            u.send(b'D', panel, &u.image.block(i as usize))?;
                        }
                    }
                }
                Ok(())
            },
        )?;

        self.check_cancel()?;
        self.status(|s| s.committed = true);
        self.stage(UpdateStage::Installing);
        let commit = self.image.crc.to_le_bytes();
        for &panel in &targets {
            self.send(b'A', panel, &commit)?;
        }
        self.wait_state(
            &targets,
            ST_INSTALLED,
            "finished installing",
            INSTALL_TIMEOUT,
            |u, panel, st| {
                if st.state == ST_STAGED {
                    u.send(b'A', panel, &commit)?;
                }
                Ok(())
            },
        )
    }
}

impl Pad {
    /// Starts updating the panels' firmware to `image` and returns at once.
    /// [`Pad::update_status`] says where it is, [`Event::UpdateProgress`] when
    /// the stage changes and [`Event::UpdateFinished`] when it ends. A queued
    /// config is saved first.
    ///
    /// Errors: [`Error::UpdateRunning`], or whatever stopped the master from
    /// entering passthrough ([`Error::Device`] with `Busy` if its console's
    /// `P` holds the bus).
    ///
    /// **Never during gameplay:** the panels reboot, so nothing presses until
    /// it is done. Keep the program running until it finishes: one that exits
    /// part way leaves the panels held until they are power-cycled or updated
    /// again.
    pub fn start_panel_update(&self, image: &PanelImage, options: UpdateOptions) -> Result<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = self.inner.update.lock().unwrap();
            if slot.status.as_ref().is_some_and(|s| s.running()) {
                return Err(Error::UpdateRunning);
            }
            *slot = UpdateSlot {
                status: Some(UpdateStatus {
                    stage: UpdateStage::Holding,
                    panels: Default::default(),
                    blocks_sent: 0,
                    blocks: image.blocks(),
                    image_crc: image.crc,
                    committed: false,
                    result: None,
                }),
                cancel: cancel.clone(),
            };
        }
        let started = self
            .flush_config()
            .and_then(|_| self.enter_passthrough())
            .and_then(|frames| {
                let updater = Updater {
                    pad: self.clone(),
                    image: image.clone(),
                    options,
                    cancel,
                    frames,
                };
                thread::Builder::new()
                    .name("krakenpad-update".into())
                    .spawn(move || finish(updater))
                    .map(|_| ())
                    .map_err(|e| Error::Hid(format!("could not start the update thread: {e}")))
            });
        if let Err(e) = &started {
            let _ = self.leave_passthrough();
            self.inner.update.lock().unwrap().status = None;
            return Err(e.clone());
        }
        started
    }

    /// The update running now, or the last one since this pad connected.
    pub fn update_status(&self) -> Option<UpdateStatus> {
        self.inner.update.lock().unwrap().status.clone()
    }

    /// Stops a running update before anything is installed; the panels restart
    /// the firmware they had. Ignored once [`UpdateStatus::committed`].
    pub fn cancel_update(&self) {
        self.inner
            .update
            .lock()
            .unwrap()
            .cancel
            .store(true, Ordering::Release);
    }
}

fn finish(u: Updater) {
    let result = u.run();
    // After a failure past the commit, some panels may hold the new image and
    // some the old: leave them all held. Otherwise release them.
    let release = result.is_ok() || !u.committed();
    if release {
        for _ in 0..3 {
            if u.send(b'X', BCAST, &[]).is_err() {
                break;
            }
            thread::sleep(HOLD_GAP);
        }
    }
    let _ = u.pad.leave_passthrough();
    let ok = result.is_ok();
    u.status(|s| {
        s.stage = UpdateStage::Finished;
        s.result = Some(result);
    });
    let player = u.pad.player();
    u.pad
        .inner
        .events
        .push(Event::UpdateFinished { player, ok });
    u.pad.inner.events.wake();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A valid image of `len` bytes.
    pub(crate) fn image(len: usize) -> Vec<u8> {
        let mut d: Vec<u8> = (0..len).map(|i| (i * 7 + i / 64) as u8).collect();
        d[0x100..0x104].copy_from_slice(&0x2004_2000u32.to_le_bytes());
        d[0x104..0x108].copy_from_slice(&0x1000_81F7u32.to_le_bytes());
        d
    }

    #[test]
    fn crc_is_zlibs() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn only_apps_behind_the_bootloader_are_accepted() {
        assert!(PanelImage::new(image(4096)).is_ok());
        let err = |d: Vec<u8>| PanelImage::new(d).unwrap_err();
        assert_eq!(err(vec![0; 100]), ImageError::TooSmall);
        assert_eq!(err(vec![0; 4096]), ImageError::NotPanelFirmware);
        assert_eq!(
            err(vec![0; APP_SIZE as usize + 1]),
            ImageError::TooLarge(APP_SIZE as usize + 1)
        );
        let mut standalone = image(4096);
        standalone[0x104..0x108].copy_from_slice(&0x1000_01F7u32.to_le_bytes());
        assert_eq!(err(standalone), ImageError::Standalone);
        let mut outside = image(4096);
        outside[0x104..0x108].copy_from_slice(&0x2000_0001u32.to_le_bytes());
        assert_eq!(err(outside), ImageError::BadResetVector(0x2000_0001));
    }
}
