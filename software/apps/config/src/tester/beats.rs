//! Where the beats are, how far a press is from one, and calibration.

/// The stream starts with this much silence, s.
const LEAD_IN: f64 = 0.5;

/// The beats of a run, in stream frames.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub rate: f64,
    pub bpm: f64,
    /// The frame of beat 0.
    pub start: f64,
}

impl Grid {
    pub fn new(sample_rate: u32, bpm: f64) -> Self {
        let rate = f64::from(sample_rate);
        Self {
            rate,
            bpm,
            start: rate * LEAD_IN,
        }
    }

    /// Frames per beat.
    pub fn period(&self) -> f64 {
        self.rate * 60.0 / self.bpm
    }

    pub fn frame_of(&self, beat: u64) -> f64 {
        self.start + beat as f64 * self.period()
    }

    /// The beat at `frame`, fractional.
    pub fn beat_at(&self, frame: f64) -> f64 {
        (frame - self.start) / self.period()
    }

    /// The beat nearest `frame`, and how many ms after it `frame` is.
    pub fn nearest(&self, frame: f64) -> (u64, f64) {
        let beat = self.beat_at(frame).round().max(0.0) as u64;
        (beat, (frame - self.frame_of(beat)) * 1e3 / self.rate)
    }
}

/// A step, against the beat nearest it.
#[derive(Clone, Debug)]
pub struct Tap {
    /// The pad's USB serial number.
    pub serial: std::sync::Arc<str>,
    pub beat: u64,
    /// ms after the beat was heard, before any offset.
    pub off_ms: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub count: usize,
    pub mean: f64,
    pub sd: f64,
}

pub fn stats(values: impl Iterator<Item = f64> + Clone) -> Stats {
    let count = values.clone().count();
    if count == 0 {
        return Stats::default();
    }
    let n = count as f64;
    let mean = values.clone().sum::<f64>() / n;
    let sd = (values.map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt();
    Stats { count, mean, sd }
}

/// Beats heard before calibration counts steps.
pub const COUNT_IN: u64 = 4;
/// Steps a calibration takes.
pub const CALIBRATION_STEPS: usize = 32;
/// Steps more spread out than this give no offset (DeadSync's limit,
/// `AUTOSYNC_STDDEV_MAX_SECONDS`), ms.
pub const CALIBRATION_MAX_SD: f64 = 30.0;

/// The steps a calibration has taken so far: the first on each beat after the
/// count-in. Its mean is the global offset.
pub fn calibration<'a>(taps: impl Iterator<Item = &'a Tap>) -> Stats {
    let mut last = None;
    let taken: Vec<f64> = taps
        .filter(|t| t.beat >= COUNT_IN && last.replace(t.beat) != Some(t.beat))
        .take(CALIBRATION_STEPS)
        .map(|t| t.off_ms)
        .collect();
    stats(taken.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_from_the_nearest_beat() {
        let g = Grid::new(48_000, 120.0);
        assert_eq!(g.frame_of(2), 72_000.0);
        assert_eq!(g.nearest(72_480.0), (2, 10.0));
        assert_eq!(g.nearest(71_520.0), (2, -10.0));
        // Before the first beat there is only the first.
        assert_eq!(g.nearest(0.0), (0, -500.0));
    }

    fn tap(beat: u64, off_ms: f64) -> Tap {
        Tap {
            serial: "a".into(),
            beat,
            off_ms,
        }
    }

    #[test]
    fn calibration_takes_one_step_a_beat_after_the_count_in() {
        let mut taps = vec![tap(1, 200.0), tap(3, 200.0)];
        for beat in COUNT_IN..COUNT_IN + 40 {
            let off = if beat % 2 == 0 { 12.0 } else { 8.0 };
            taps.push(tap(beat, off));
            // The other foot of a jump.
            taps.push(tap(beat, 90.0));
        }
        let s = calibration(taps.iter());
        assert_eq!(s.count, CALIBRATION_STEPS);
        assert!((s.mean - 10.0).abs() < 1e-9 && (s.sd - 2.0).abs() < 1e-9);
    }
}
