//! `--timing-test [seconds]`: measures the audio clock and the pad's report
//! timing on this computer, with a click twice a second.

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn run(_seconds: u64) -> Result<(), String> {
    Err("the timing test is built for macOS and Linux only".into())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use mac::run;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod mac {
    use std::collections::BTreeMap;
    use std::f32::consts::TAU;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::tester::audio::backend::Output;
    use crate::tester::audio::{Render, SongClock};
    use crate::tester::input::backend::Reader;
    use crate::tester::input::{Event, Report};

    /// The pad's repeat of an unchanged report.
    const HEARTBEAT_NS: f64 = 10e6;

    /// A 10 ms, 1 kHz tick every half second.
    struct Click {
        rate: u32,
    }

    impl Render for Click {
        fn render(&mut self, out: &mut [f32], channels: usize, first_frame: u64) {
            let period = u64::from(self.rate / 2);
            let length = u64::from(self.rate / 100);
            for (i, frame) in out.chunks_mut(channels).enumerate() {
                let into = (first_frame + i as u64) % period;
                let sample = if into < length {
                    let t = into as f32 / self.rate as f32;
                    0.2 * (TAU * 1000.0 * t).sin() * (1.0 - into as f32 / length as f32)
                } else {
                    0.0
                };
                frame.fill(sample);
            }
        }
    }

    #[derive(Default)]
    struct Pad {
        last: Option<Report>,
        reports: u64,
        changes: u64,
        missed: u64,
        /// The last report changed the panels. The pad counts its repeat in
        /// 1 ms ticks, so the one after a change comes 9 to 10 ms later.
        changed: bool,
        /// Heartbeat intervals minus 10 ms, us.
        interval: Vec<f64>,
        /// Kernel time to this process, us.
        delivery: Vec<f64>,
    }

    impl Pad {
        fn add(&mut self, report: Report) {
            self.reports += 1;
            self.delivery
                .push(report.received.saturating_sub(report.at) as f64 / 1e3);
            if let Some(last) = &self.last {
                let step = report.seq.wrapping_sub(last.seq);
                self.changes += u64::from(step.min(1));
                self.missed += u64::from(step.saturating_sub(1));
                let repeat = step == 0 && report.mask == last.mask;
                if repeat && !self.changed {
                    let ns = report.at as f64 - last.at as f64;
                    self.interval.push((ns - HEARTBEAT_NS) / 1e3);
                }
                self.changed = !repeat;
            }
            self.last = Some(report);
        }
    }

    /// Spread of a set of values, in their own unit.
    fn spread(values: &mut [f64]) -> String {
        if values.is_empty() {
            return "nothing measured".into();
        }
        values.sort_by(f64::total_cmp);
        let n = values.len() as f64;
        let mean = values.iter().sum::<f64>() / n;
        let sd = (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt();
        let at = |q: f64| values[((n - 1.0) * q).round() as usize];
        format!(
            "n {}  mean {mean:.1}  sd {sd:.1}  min {:.1}  median {:.1}  p99 {:.1}  max {:.1}",
            values.len(),
            at(0.0),
            at(0.5),
            at(0.99),
            at(1.0),
        )
    }

    pub fn run(seconds: u64) -> Result<(), String> {
        let input = Reader::start()?;
        let device = crate::tester::audio::backend::Device::default_output()?;
        let mut output = Output::start(Click {
            rate: device.sample_rate,
        })?;
        let device = output.device.clone();
        println!(
            "audio: {}  {} Hz  buffer {} frames  latency {} frames ({:.1} ms){}",
            device.name,
            device.sample_rate,
            output.buffer_frames,
            device.latency_frames,
            device.latency_ns() as f64 / 1e6,
            if device.wireless {
                "  WIRELESS: its delay moves, don't time against it"
            } else {
                ""
            },
        );
        println!("measuring for {seconds} s; step on the pad in time with the click to try it");

        let mut clock = SongClock::new(device.sample_rate);
        let mut residuals = Vec::new();
        let mut leads = Vec::new();
        let (mut fallbacks, mut skips) = (0u64, 0u64);
        let mut next_sample_time = None;
        let mut pads: BTreeMap<Arc<str>, Pad> = BTreeMap::new();
        let end = Instant::now() + Duration::from_secs(seconds);
        let mut check = Instant::now();
        while Instant::now() < end {
            while let Some(anchor) = output.next_anchor() {
                fallbacks += u64::from(anchor.fallback);
                if next_sample_time.is_some_and(|t: f64| (anchor.sample_time - t).abs() > 0.5) {
                    skips += 1;
                }
                next_sample_time = Some(anchor.sample_time + f64::from(anchor.frames));
                leads.push(anchor.lead as f64 / 1e3);
                residuals.extend(clock.push(anchor).map(|ns| ns / 1e3));
            }
            match input.events().recv_timeout(Duration::from_millis(20)) {
                Ok(Event::Connected(serial)) => println!("pad {serial} connected"),
                Ok(Event::Disconnected(serial)) => println!("pad {serial} disconnected"),
                Ok(Event::Report(report)) => {
                    let pad = pads.entry(Arc::clone(&report.serial)).or_default();
                    let was = pad.last.as_ref().map_or(0, |r| r.mask);
                    if let Some(frame) = clock.frame_at(report.at)
                        && report.mask & !was != 0
                    {
                        // Uncalibrated: it includes how early or late the
                        // foot was, and the pad's own delay.
                        let period = f64::from(device.sample_rate / 2);
                        let off = frame - (frame / period).round() * period;
                        println!(
                            "  press {:#05x}  {:+7.1} ms from the nearest click",
                            report.mask & !was,
                            off * 1e3 / f64::from(device.sample_rate),
                        );
                    }
                    pad.add(report);
                }
                Err(_) => {}
            }
            if check.elapsed() > Duration::from_secs(1) {
                check = Instant::now();
                if output.changed() {
                    return Err("the audio output changed; run it again".into());
                }
            }
        }

        println!("\naudio clock (us)");
        println!("  buffer time error  {}", spread(&mut residuals));
        println!("  callback lead      {}", spread(&mut leads));
        println!(
            "  measured rate {:.3} Hz ({:+.1} ppm)  skips {skips}  jumps {}  no host time {fallbacks}  anchors lost {}",
            clock.rate(),
            (clock.rate() / f64::from(device.sample_rate) - 1.0) * 1e6,
            clock.discontinuities,
            output.anchors_lost(),
        );
        if pads.is_empty() {
            println!("\nno pad reports");
        }
        for (serial, pad) in &mut pads {
            println!("\npad {serial} (us)");
            println!("  10 ms repeat error {}", spread(&mut pad.interval));
            println!("  delivery delay     {}", spread(&mut pad.delivery));
            println!(
                "  reports {}  panel changes {}  missed changes {}",
                pad.reports, pad.changes, pad.missed
            );
        }
        Ok(())
    }
}
