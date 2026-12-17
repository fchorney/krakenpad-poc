//! Reads the pads' joystick buttons through evdev, after DeadSync's
//! `deadlib-input-native/src/backend/evdev/linux.rs` (GPL-3.0, commit
//! `bacdc3e37`).
//!
//! As there, events are timed by the kernel on `CLOCK_MONOTONIC`. evdev passes
//! on changes only: the pad's 10 ms repeats and its sequence number aren't
//! seen, so the number here counts the changes, plus one more when the kernel
//! says it dropped some.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Event, Report};
use crate::tester::clock;

const VID: u16 = 0x16C0;
const PID: u16 = 0x0487;
/// Joystick button 1, the pad's panel 0.
const BTN_TRIGGER: u16 = 0x120;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
/// Bytes of the key bitmap, enough for every key code.
const KEY_BYTES: usize = 96;
/// How often new devices are looked for.
const RESCAN: Duration = Duration::from_secs(1);

/// An ioctl number for reading `size` bytes, type `E`.
const fn read_ioctl(nr: u32, size: usize) -> libc::c_ulong {
    ((2u32 << 30) | ((size as u32) << 16) | ((b'E' as u32) << 8) | nr) as libc::c_ulong
}

/// Fills `out` by ioctl `nr`. `true` if the kernel accepted it.
fn read_into<T>(file: &File, nr: u32, out: &mut T) -> bool {
    // SAFETY: the request's size field is `T`'s, so the kernel writes no more;
    // every caller's `T` is plain integers, valid for any bytes.
    unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            read_ioctl(nr, size_of::<T>()),
            std::ptr::from_mut(out),
        ) >= 0
    }
}

fn bit(map: &[u8; KEY_BYTES], code: u16) -> bool {
    map[usize::from(code / 8)] >> (code % 8) & 1 != 0
}

/// The panels down, from the key bitmap.
fn mask(map: &[u8; KEY_BYTES]) -> u16 {
    (0..9)
        .filter(|&i| bit(map, BTN_TRIGGER + i))
        .fold(0, |m, i| m | 1 << i)
}

/// The buttons held now.
fn held(file: &File) -> u16 {
    let mut map = [0u8; KEY_BYTES];
    // EVIOCGKEY.
    read_into(file, 0x18, &mut map);
    mask(&map)
}

struct Joystick {
    file: File,
    serial: Arc<str>,
    mask: u16,
    sent: u16,
    seq: u8,
}

impl Joystick {
    /// The pad's joystick, if that is what `path` is.
    fn open(path: &Path) -> Option<Self> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        // EVIOCGID: bus, vendor, product, version.
        let mut id = [0u16; 4];
        if !read_into(&file, 0x02, &mut id) || id[1] != VID || id[2] != PID {
            return None;
        }
        // The keyboard interface has the same IDs but no joystick buttons.
        let mut keys = [0u8; KEY_BYTES];
        // EVIOCGBIT for EV_KEY.
        if !read_into(&file, 0x20 + u32::from(EV_KEY), &mut keys) || !bit(&keys, BTN_TRIGGER) {
            return None;
        }
        // EVIOCGUNIQ: the USB serial number.
        let mut uniq = [0u8; 64];
        read_into(&file, 0x08, &mut uniq);
        let serial: String = String::from_utf8_lossy(&uniq)
            .trim_end_matches('\0')
            .to_owned();
        let clock_id: libc::c_int = libc::CLOCK_MONOTONIC;
        // SAFETY: EVIOCSCLOCKID reads one int, which lives through the call.
        let set = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                // Writing an int, type `E`, number 0xa0.
                0x4004_45a0 as libc::c_ulong,
                &raw const clock_id,
            )
        };
        if set != 0 {
            return None;
        }
        let mask = held(&file);
        Some(Self {
            file,
            serial: serial.into(),
            mask,
            sent: mask,
            seq: 0,
        })
    }

    fn report(&mut self, at: u64, tx: &Sender<Event>) {
        self.sent = self.mask;
        let _ = tx.send(Event::Report(Report {
            serial: Arc::clone(&self.serial),
            at,
            received: clock::now(),
            mask: self.mask,
            seq: self.seq,
        }));
    }

    /// Everything waiting. `false` once the device is gone.
    fn read(&mut self, tx: &Sender<Event>) -> bool {
        const SIZE: usize = size_of::<libc::input_event>();
        let mut buffer = [0u8; SIZE * 64];
        loop {
            let n = match self.file.read(&mut buffer) {
                Ok(0) => return false,
                Ok(n) => n,
                Err(e) => return e.kind() == std::io::ErrorKind::WouldBlock,
            };
            for bytes in buffer[..n].as_chunks::<SIZE>().0 {
                // SAFETY: the kernel writes whole `input_event`s, plain
                // integers, and the read is unaligned-safe.
                let e: libc::input_event =
                    unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
                let at = e.time.tv_sec as u64 * 1_000_000_000 + e.time.tv_usec as u64 * 1_000;
                match (e.type_, e.code) {
                    (EV_KEY, code) if (BTN_TRIGGER..BTN_TRIGGER + 9).contains(&code) => {
                        let b = 1 << (code - BTN_TRIGGER);
                        if e.value != 0 {
                            self.mask |= b;
                        } else {
                            self.mask &= !b;
                        }
                    }
                    (EV_SYN, SYN_REPORT) if self.mask != self.sent => {
                        self.seq = self.seq.wrapping_add(1);
                        self.report(at, tx);
                    }
                    (EV_SYN, SYN_DROPPED) => {
                        // Two on: one for this, one for what was lost.
                        self.seq = self.seq.wrapping_add(2);
                        self.mask = held(&self.file);
                        self.report(at, tx);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The reading thread. Dropping it stops it.
pub struct Reader {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    pub fn start() -> Result<Self, String> {
        let (tx, events) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("pad-input".into())
            .spawn(move || run(&tx, &stopped))
            .map_err(|e| format!("can't start the input thread: {e}"))?;
        Ok(Self {
            events,
            stop,
            thread: Some(thread),
        })
    }

    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn scan(pads: &mut HashMap<PathBuf, Joystick>, tx: &Sender<Event>) {
    let Ok(dir) = std::fs::read_dir("/dev/input") else {
        return;
    };
    for path in dir.flatten().map(|e| e.path()) {
        let event = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("event"));
        if !event || pads.contains_key(&path) {
            continue;
        }
        if let Some(mut pad) = Joystick::open(&path) {
            let _ = tx.send(Event::Connected(Arc::clone(&pad.serial)));
            // Where it starts, to compare the first change with.
            pad.report(clock::now(), tx);
            pads.insert(path, pad);
        }
    }
}

fn run(tx: &Sender<Event>, stop: &AtomicBool) {
    let mut pads = HashMap::new();
    let mut scanned: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        if scanned.is_none_or(|at| at.elapsed() >= RESCAN) {
            scan(&mut pads, tx);
            scanned = Some(Instant::now());
        }
        let mut fds: Vec<libc::pollfd> = pads
            .values()
            .map(|p: &Joystick| libc::pollfd {
                fd: p.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // SAFETY: the array is `fds.len()` long; with none, it only waits.
        // The wait bounds only how soon `stop` and new pads are seen.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 100) };
        pads.retain(|_, pad| {
            let there = pad.read(tx);
            if !there {
                let _ = tx.send(Event::Disconnected(Arc::clone(&pad.serial)));
            }
            there
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_one_to_nine_are_the_panels() {
        let mut map = [0u8; KEY_BYTES];
        for code in [BTN_TRIGGER, BTN_TRIGGER + 8, BTN_TRIGGER + 9] {
            map[usize::from(code / 8)] |= 1 << (code % 8);
        }
        assert_eq!(mask(&map), 0x101);
    }
}
