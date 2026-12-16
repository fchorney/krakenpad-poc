//! The tester's music: a drum groove, a bass line and a metronome, computed
//! sample by sample from the frame number.
//!
//! A sample depends on nothing but its frame and the grid, so the same settings
//! always give the same sound, at any BPM, and the audio thread keeps no state
//! and allocates nothing.

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use super::audio::Render;
use super::beats::Grid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Sound {
    Groove,
    Metronome,
    Both,
}

impl Sound {
    pub const ALL: [(Sound, &str); 3] = [
        (Sound::Groove, "Drums and bass"),
        (Sound::Metronome, "Metronome"),
        (Sound::Both, "Both"),
    ];

    fn groove(self) -> bool {
        self != Sound::Metronome
    }

    fn metronome(self) -> bool {
        self != Sound::Groove
    }
}

/// What can change while the stream runs.
pub struct Mix {
    sound: AtomicU8,
    volume: AtomicU32,
}

impl Mix {
    pub fn new(sound: Sound, volume: f32) -> Arc<Self> {
        let mix = Self {
            sound: AtomicU8::new(0),
            volume: AtomicU32::new(0),
        };
        mix.set(sound, volume);
        Arc::new(mix)
    }

    pub fn set(&self, sound: Sound, volume: f32) {
        self.sound.store(sound as u8, Ordering::Relaxed);
        self.volume
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> (Sound, f32) {
        let sound = Sound::ALL[usize::from(self.sound.load(Ordering::Relaxed)) % 3].0;
        (sound, f32::from_bits(self.volume.load(Ordering::Relaxed)))
    }
}

pub struct Synth {
    pub grid: Grid,
    pub mix: Arc<Mix>,
    /// Frames that get an assist tick, in order.
    pub ticks: Arc<[u64]>,
}

impl Render for Synth {
    fn render(&mut self, out: &mut [f32], channels: usize, first_frame: u64) {
        let (sound, volume) = self.mix.get();
        for (i, frame) in out.chunks_mut(channels).enumerate() {
            let n = first_frame + i as u64;
            let mut value = sample(&self.grid, sound, n);
            // The last tick at or before this frame.
            if let Some(&tick) = self.ticks[..self.ticks.partition_point(|&t| t <= n)].last() {
                let t = (n - tick) as f64 / self.grid.rate;
                value = (value + 0.5 * click(t, 3200.0) as f32).clamp(-1.0, 1.0);
            }
            frame.fill(volume * value);
        }
    }
}

/// The sample at `frame`, within ±1.
pub fn sample(grid: &Grid, sound: Sound, frame: u64) -> f32 {
    // Position in 16th notes since beat 0, and the step it is in.
    let sixteenth = grid.period() / 4.0;
    let at = frame as f64 - grid.start;
    if at < -0.5 {
        return 0.0;
    }
    // A step begins on the frame nearest its exact time.
    let step = ((at + 0.5) / sixteenth).floor() as u64;
    // Seconds since the step `back` steps ago began.
    let since = |back: u64| {
        let onset = (grid.start + (step - back) as f64 * sixteenth).round();
        (frame as f64 - onset).max(0.0) / grid.rate
    };
    // The latest step, of those in this bar that `pattern` marks.
    let last = |pattern: u16| {
        (0..16)
            .take_while(|&back| back <= step)
            .find(|&back| pattern & (1 << ((step - back) % 16)) != 0)
    };
    let mut out = 0.0;
    if sound.groove() {
        // Bit n is the bar's n-th sixteenth.
        if let Some(back) = last(0x0501) {
            out += 0.55 * kick(since(back));
        }
        if let Some(back) = last(0x1010) {
            out += 0.3 * snare(since(back), frame);
        }
        if let Some(back) = last(0x5555) {
            out += 0.12 * hat(since(back), frame);
        }
        if let Some(back) = last(0x5555) {
            // Two bars of eighth notes: A, then F and G.
            const NOTES: [f64; 16] = [
                55.0, 55.0, 110.0, 55.0, 55.0, 55.0, 82.41, 55.0, //
                43.65, 43.65, 87.31, 43.65, 49.0, 49.0, 98.0, 49.0,
            ];
            let eighth = (step - back) / 2;
            out += 0.22 * bass(since(back), NOTES[(eighth % 16) as usize]);
        }
    }
    if sound.metronome()
        && let Some(back) = last(0x1111)
    {
        let first = (step - back).is_multiple_of(16);
        out += 0.5 * click(since(back), if first { 2000.0 } else { 1400.0 });
    }
    out.clamp(-1.0, 1.0) as f32
}

/// A short fade in, so a note doesn't start with a jump.
fn attack(t: f64) -> f64 {
    (t / 0.001).min(1.0)
}

/// A sine falling from 150 to 50 Hz.
fn kick(t: f64) -> f64 {
    const TAU_PITCH: f64 = 0.03;
    let phase = TAU * (50.0 * t + 100.0 * TAU_PITCH * (1.0 - (-t / TAU_PITCH).exp()));
    attack(t) * phase.sin() * (-t / 0.12).exp()
}

/// The same noise for the same frame, within ±1.
fn noise(frame: u64) -> f64 {
    let mut x = frame.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

fn snare(t: f64, frame: u64) -> f64 {
    noise(frame) * (-t / 0.05).exp() + 0.6 * (TAU * 190.0 * t).sin() * (-t / 0.07).exp()
}

/// Noise with the lows taken out.
fn hat(t: f64, frame: u64) -> f64 {
    0.5 * (noise(frame) - noise(frame.wrapping_sub(1))) * (-t / 0.015).exp()
}

fn bass(t: f64, hz: f64) -> f64 {
    let phase = TAU * hz * t;
    attack(t) * (phase.sin() + 0.4 * (2.0 * phase).sin()) / 1.4 * (-t / 0.18).exp()
}

/// No fade in: its start is what a step is timed against.
fn click(t: f64, hz: f64) -> f64 {
    (TAU * hz * t).sin() * (-t / 0.008).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        // A BPM whose beats fall between frames.
        Grid::new(48_000, 173.0)
    }

    fn render(sound: Sound, buffer: usize, frames: usize) -> Vec<f32> {
        let mut synth = Synth {
            grid: grid(),
            mix: Mix::new(sound, 1.0),
            ticks: Arc::from([]),
        };
        let mut out = vec![0.0; frames * 2];
        for (n, chunk) in out.chunks_mut(buffer * 2).enumerate() {
            synth.render(chunk, 2, (n * buffer) as u64);
        }
        out
    }

    #[test]
    fn the_sound_does_not_depend_on_the_buffer_size() {
        assert_eq!(
            render(Sound::Both, 512, 96_000),
            render(Sound::Both, 137, 96_000)
        );
    }

    #[test]
    fn silent_before_the_first_beat_and_clicks_start_on_every_beat() {
        let g = grid();
        let out = render(Sound::Metronome, 512, 480_000);
        let at = |frame: u64| out[frame as usize * 2];
        for n in 0..20 {
            let onset = g.frame_of(n).round() as u64;
            // A sine from phase 0: silent at its onset, sounding right after,
            // with the last click long gone.
            assert_eq!(at(onset), 0.0, "beat {n}");
            assert!(at(onset + 2).abs() > 0.1, "beat {n}");
            assert!(at(onset - 1).abs() < 1e-6, "beat {n}");
        }
        assert!((0..g.start as u64).all(|f| at(f) == 0.0));
    }

    #[test]
    fn stays_in_range_and_makes_a_noise() {
        for bpm in [30.0, 140.0, 300.0] {
            let g = Grid::new(44_100, bpm);
            let samples: Vec<f32> = (0..200_000).map(|f| sample(&g, Sound::Both, f)).collect();
            assert!(samples.iter().all(|s| s.abs() <= 1.0), "{bpm}");
            assert!(samples.iter().any(|s| s.abs() > 0.3), "{bpm}");
        }
    }
}
