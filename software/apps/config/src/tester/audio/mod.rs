//! Audio output and the song clock.
//!
//! The backend calls a [`Render`] for each buffer and records an [`Anchor`]:
//! which frame it was and the host time it will be heard. [`SongClock`] turns
//! any host time, such as a press's, back into a frame.

use std::collections::VecDeque;

#[cfg(target_os = "linux")]
pub mod alsa;
#[cfg(target_os = "macos")]
pub mod coreaudio;

/// This platform's output.
#[cfg(target_os = "linux")]
pub use self::alsa as backend;
#[cfg(target_os = "macos")]
pub use self::coreaudio as backend;

/// Fills the output. Runs on the audio thread: it must not allocate, lock or
/// do I/O.
pub trait Render: Send + 'static {
    /// `out` is interleaved and `first_frame` counts from the stream's start.
    fn render(&mut self, out: &mut [f32], channels: usize, first_frame: u64);
}

/// One callback's buffer.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    /// The buffer's first frame, counted from the stream's start.
    pub frame: u64,
    pub frames: u32,
    /// Host time at which that frame is heard: the hardware's time for the
    /// buffer plus the device's latency.
    pub heard: u64,
    /// The device's own sample count for the buffer. A jump means it skipped.
    pub sample_time: f64,
    /// How long before the hardware needed the buffer the callback ran, ns.
    pub lead: i64,
    /// The hardware gave no host time, so `heard` is from the clock at entry.
    pub fallback: bool,
}

/// An anchor this far from where the one before puts it is a discontinuity: a
/// change of latency or a skip, not jitter.
const JUMP_NS: f64 = 1_000_000.0;
/// Anchors kept, about 5 s at 512 frames.
const HISTORY: usize = 512;
/// The shortest span a measured sample rate is taken from.
const FIT_NS: u64 = 1_000_000_000;

/// Maps host time to stream frames. Fed with anchors in order, on whichever
/// thread reads it.
pub struct SongClock {
    nominal: f64,
    anchors: VecDeque<Anchor>,
    /// Times the anchors jumped, which drops the history before the jump.
    pub discontinuities: u64,
}

impl SongClock {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            nominal: f64::from(sample_rate),
            anchors: VecDeque::with_capacity(HISTORY),
            discontinuities: 0,
        }
    }

    /// Adds an anchor and returns how far it fell from where the clock
    /// expected it, in ns (`None` for the first, and after a jump).
    pub fn push(&mut self, anchor: Anchor) -> Option<f64> {
        let residual = self.anchors.back().map(|last| {
            let frames = (anchor.frame - last.frame) as f64;
            (anchor.heard as f64 - last.heard as f64) - frames * 1e9 / self.rate()
        });
        let jumped = residual.is_some_and(|r| r.abs() > JUMP_NS);
        if jumped {
            self.discontinuities += 1;
            self.anchors.clear();
        }
        if self.anchors.len() == HISTORY {
            self.anchors.pop_front();
        }
        self.anchors.push_back(anchor);
        residual.filter(|_| !jumped)
    }

    /// The device's sample rate as measured against the host clock, or the
    /// nominal one until there is enough to measure.
    pub fn rate(&self) -> f64 {
        let (Some(first), Some(last)) = (self.anchors.front(), self.anchors.back()) else {
            return self.nominal;
        };
        let span = last.heard.saturating_sub(first.heard);
        if span < FIT_NS {
            return self.nominal;
        }
        let rate = (last.frame - first.frame) as f64 * 1e9 / span as f64;
        // A real clock is within parts per million of its nominal rate.
        if (rate / self.nominal - 1.0).abs() > 0.001 {
            self.nominal
        } else {
            rate
        }
    }

    /// The stream frame heard at host time `at`, fractional, and negative
    /// before the stream began. `None` until the first anchor.
    pub fn frame_at(&self, at: u64) -> Option<f64> {
        // The buffer playing then, or the oldest one kept.
        let anchor = self
            .anchors
            .iter()
            .rev()
            .find(|a| a.heard <= at)
            .or_else(|| self.anchors.front())?;
        let since = at as f64 - anchor.heard as f64;
        Some(anchor.frame as f64 + since * self.rate() / 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn anchor(n: u64, rate: f64, jitter: i64) -> Anchor {
        let frame = n * 512;
        let heard = 5_000_000_000 + (frame as f64 * 1e9 / rate).round() as i64 + jitter;
        Anchor {
            frame,
            frames: 512,
            heard: heard as u64,
            sample_time: frame as f64,
            lead: 0,
            fallback: false,
        }
    }

    /// The host time frame `frame` is really heard at.
    fn time_of(frame: f64, rate: f64) -> u64 {
        5_000_000_000 + (frame * 1e9 / rate).round() as u64
    }

    #[test]
    fn no_time_before_the_first_anchor() {
        assert_eq!(SongClock::new(RATE).frame_at(1), None);
    }

    #[test]
    fn follows_a_device_that_is_not_quite_nominal() {
        // 100 ppm fast, with 20 us of jitter on the anchors.
        let rate = 48_004.8;
        let mut clock = SongClock::new(RATE);
        for n in 0..400 {
            let jitter = if n % 2 == 0 { 20_000 } else { -20_000 };
            clock.push(anchor(n, rate, jitter));
        }
        assert!((clock.rate() - rate).abs() < 0.5, "{}", clock.rate());
        for frame in [150_000.0, 199_000.5, 204_700.0] {
            let got = clock.frame_at(time_of(frame, rate)).unwrap();
            // 2 frames is 42 us.
            assert!((got - frame).abs() < 2.0, "{frame} read as {got}");
        }
        assert_eq!(clock.discontinuities, 0);
    }

    #[test]
    fn a_time_before_the_oldest_anchor_extrapolates_back() {
        let mut clock = SongClock::new(RATE);
        clock.push(anchor(10, 48_000.0, 0));
        let got = clock.frame_at(time_of(0.0, 48_000.0)).unwrap();
        assert!(got.abs() < 0.001, "{got}");
    }

    #[test]
    fn a_change_of_latency_starts_over() {
        let mut clock = SongClock::new(RATE);
        for n in 0..10 {
            clock.push(anchor(n, 48_000.0, 0));
        }
        assert_eq!(clock.push(anchor(10, 48_000.0, 8_000_000)), None);
        assert_eq!(clock.discontinuities, 1);
        let at = time_of(5120.0, 48_000.0) + 8_000_000;
        assert!((clock.frame_at(at).unwrap() - 5120.0).abs() < 0.001);
    }
}
