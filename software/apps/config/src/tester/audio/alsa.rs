//! ALSA output, after DeadSync's `deadlib-audio-backend-alsa` (GPL-3.0,
//! commit `bacdc3e37`).
//!
//! As there: interleaved 16-bit at a 240-frame period and two of them buffered,
//! each buffer timed by the status's monotonic timestamp plus the frames still
//! queued. Different: it takes the default card's hardware device for itself,
//! so no software mixer sits in the path, and only falls back to `default` if
//! something else holds it. What the codec adds after the buffer isn't known to
//! ALSA; calibration takes it up.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::thread::JoinHandle;

use alsa::pcm::{Access, Format, HwParams, PCM, State, TstampType};
use alsa::{Ctl, Direction, ValueOr};

use super::{Anchor, Render};
use crate::tester::clock;

const CHANNELS: usize = 2;
const RATE: u32 = 48_000;
const PERIOD: u32 = 240;
const PERIODS: u32 = 2;
/// Anchors waiting for the reader, about 5 s.
const ANCHORS: usize = 1024;
/// A status time further than this from now is not believed, ns.
const STALE_NS: u64 = 50_000_000;

/// The default output card.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    /// The card's ID, which stays across reboots.
    pub uid: String,
    pub sample_rate: u32,
    /// The buffer's length, in frames.
    pub latency_frames: u32,
    /// Never true here: Bluetooth needs a sound server, which isn't used.
    pub wireless: bool,
}

impl Device {
    /// Read from the card's control device, so a running stream is no bother.
    pub fn default_output() -> Result<Self, String> {
        let ctl = Ctl::new("default", false).map_err(|e| format!("no default sound card: {e}"))?;
        let info = ctl
            .card_info()
            .map_err(|e| format!("can't read the sound card: {e}"))?;
        let id = info
            .get_id()
            .map_err(|e| format!("the card has no ID: {e}"))?;
        Ok(Self {
            name: info.get_name().unwrap_or(id).to_owned(),
            uid: format!("alsa:{id}"),
            sample_rate: RATE,
            latency_frames: PERIOD * PERIODS,
            wireless: false,
        })
    }

    pub fn latency_ns(&self) -> u64 {
        frames_ns(u64::from(self.latency_frames), self.sample_rate)
    }

    fn id(&self) -> &str {
        self.uid.trim_start_matches("alsa:")
    }
}

fn frames_ns(frames: u64, rate: u32) -> u64 {
    frames * 1_000_000_000 / u64::from(rate)
}

fn open(device: &Device) -> Result<(PCM, u32), String> {
    let hardware = format!("plughw:CARD={},DEV=0", device.id());
    let pcm = PCM::new(&hardware, Direction::Playback, false)
        .or_else(|_| PCM::new("default", Direction::Playback, false))
        .map_err(|e| format!("can't open the sound card: {e}"))?;
    let fail = |e: alsa::Error| format!("can't set the sound card up: {e}");
    let buffer_frames = {
        let hw = HwParams::any(&pcm).map_err(fail)?;
        hw.set_access(Access::RWInterleaved).map_err(fail)?;
        hw.set_format(Format::s16()).map_err(fail)?;
        hw.set_channels(CHANNELS as u32).map_err(fail)?;
        // Nothing is resampled: the synth renders at the card's rate.
        hw.set_rate_resample(false).map_err(fail)?;
        hw.set_rate(RATE, ValueOr::Nearest).map_err(fail)?;
        hw.set_period_size_near(PERIOD.into(), ValueOr::Nearest)
            .map_err(fail)?;
        hw.set_buffer_size_near((PERIOD * PERIODS).into())
            .map_err(fail)?;
        pcm.hw_params(&hw).map_err(fail)?;
        hw.get_buffer_size().map_err(fail)? as u32
    };
    {
        let period = pcm.hw_params_current().map_err(fail)?;
        let period = period.get_period_size().map_err(fail)?;
        let sw = pcm.sw_params_current().map_err(fail)?;
        sw.set_start_threshold(period).map_err(fail)?;
        sw.set_avail_min(period).map_err(fail)?;
        sw.set_tstamp_mode(true).map_err(fail)?;
        // The clock the pad's events are on.
        sw.set_tstamp_type(TstampType::Monotonic).map_err(fail)?;
        pcm.sw_params(&sw).map_err(fail)?;
    }
    Ok((pcm, buffer_frames))
}

/// A running stream. Dropping it stops the sound.
pub struct Output {
    pub device: Device,
    pub buffer_frames: u32,
    anchors: rtrb::Consumer<Anchor>,
    lost: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Output {
    pub fn start(render: impl Render) -> Result<Self, String> {
        let device = Device::default_output()?;
        let (tx, anchors) = rtrb::RingBuffer::new(ANCHORS);
        let lost = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready) = channel();
        let thread = {
            let (device, lost, stop) = (device.clone(), Arc::clone(&lost), Arc::clone(&stop));
            std::thread::Builder::new()
                .name("alsa-out".into())
                .spawn(move || match open(&device) {
                    Ok((pcm, buffer_frames)) => {
                        let _ = ready_tx.send(Ok(buffer_frames));
                        if let Err(e) = play(&pcm, render, tx, &lost, &stop) {
                            eprintln!("audio stopped: {e}");
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                })
                .map_err(|e| format!("can't start the audio thread: {e}"))?
        };
        let buffer_frames = ready
            .recv()
            .map_err(|_| "the audio thread stopped".to_string())??;
        Ok(Self {
            device,
            buffer_frames,
            anchors,
            lost,
            stop,
            thread: Some(thread),
        })
    }

    /// The next buffer's anchor not yet read.
    pub fn next_anchor(&mut self) -> Option<Anchor> {
        self.anchors.pop().ok()
    }

    /// Anchors thrown away because nothing read them in time.
    pub fn anchors_lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    /// The default card is another one now.
    pub fn changed(&self) -> bool {
        Device::default_output().is_ok_and(|now| now != self.device)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Real-time priority, where the user is allowed it.
fn raise_priority() {
    let param = libc::sched_param { sched_priority: 70 };
    // SAFETY: the parameter is only read; 0 is this thread.
    let _ = unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO, &raw const param) };
}

fn play(
    pcm: &PCM,
    mut render: impl Render,
    mut anchors: rtrb::Producer<Anchor>,
    lost: &AtomicU64,
    stop: &AtomicBool,
) -> Result<(), String> {
    raise_priority();
    let io = pcm.io_i16().map_err(|e| e.to_string())?;
    let period = pcm
        .hw_params_current()
        .and_then(|p| p.get_period_size())
        .map_err(|e| e.to_string())? as usize;
    let mut mix = vec![0.0f32; period * CHANNELS];
    let mut out = vec![0i16; period * CHANNELS];
    let mut frame = 0u64;
    // Frames lost to underruns, so that the reader counts a skip.
    let mut skipped = 0u64;
    while !stop.load(Ordering::Relaxed) {
        // Waits for room first, so the status is from just before this buffer
        // is queued.
        let _ = pcm.wait(Some(100));
        let entered = clock::now();
        let status = pcm.status().map_err(|e| e.to_string())?;
        let queued = frames_ns(status.get_delay().max(0) as u64, RATE);
        let at = status.get_htstamp();
        let at = at.tv_sec as u64 * 1_000_000_000 + at.tv_nsec as u64;
        let fallback = status.get_state() != State::Running || entered.abs_diff(at) > STALE_NS;
        let heard = if fallback { entered } else { at } + queued;
        render.render(&mut mix, CHANNELS, frame);
        for (o, &s) in out.iter_mut().zip(&mix) {
            *o = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        }
        // Before the stream runs there is nothing to be timed against.
        if status.get_state() == State::Running {
            let anchor = Anchor {
                frame,
                frames: period as u32,
                heard,
                sample_time: (frame + skipped) as f64,
                lead: heard as i64 - entered as i64,
                fallback,
            };
            if anchors.push(anchor).is_err() {
                lost.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut written = 0;
        while written < period && !stop.load(Ordering::Relaxed) {
            match io.writei(&out[written * CHANNELS..]) {
                Ok(n) => written += n,
                Err(e) => {
                    pcm.try_recover(e, true).map_err(|e| e.to_string())?;
                    skipped += period as u64;
                }
            }
        }
        frame += period as u64;
    }
    let _ = pcm.drop();
    Ok(())
}
