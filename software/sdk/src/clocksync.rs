//! Matching the master's µs clock to the host's, so a press edge the master
//! stamped can be put on the host's clock (`docs/TIMESTAMPED_INPUT.md`).
//!
//! Moved here from the config app's Tester (2026-12-17), where it was
//! measured: on Linux at 8 kHz the matched stamps sit within ~45 µs sd of the
//! reports; at 1 kHz they remove ~0.3 ms of jitter (`docs/TESTER.md` → "Pad
//! clock").

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::messages::{ClockProbe, EdgeBatch};
use crate::pad::Pad;

/// Probes in a burst; the one with the shortest round trip is kept.
const BURST: usize = 4;
/// Between bursts.
const EVERY: Duration = Duration::from_secs(2);
/// Bursts the fit looks back over.
const KEPT: usize = 60;
/// A slope further than this from 1 µs per µs is a bad fit, not a drift.
const MAX_DRIFT: f64 = 500e-6;

/// How well the two clocks were matched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SyncQuality {
    pub bursts: usize,
    /// The shortest probe round trip seen, µs.
    pub best_round_trip_us: f64,
    /// How far the kept probes lie from the fitted line, one standard
    /// deviation, µs. Probes that hit a busy moment make this larger, and say
    /// nothing against the edges themselves.
    pub residual_us: f64,
    /// The master's clock against the host's, parts per million.
    pub drift_ppm: f64,
}

/// Master µs to host ns: a line through the best probe of each burst.
#[derive(Default)]
pub struct ClockMap {
    /// (master µs unwrapped from the first probe, host ns, round trip µs).
    points: VecDeque<(f64, f64, f64)>,
    /// The latest probe's raw clock, which edges are measured from.
    last_raw: u32,
    last_x: f64,
    /// Line through the points: host ns = `y0 + slope * (x - x0)`.
    fit: Option<(f64, f64, f64)>,
    quality: SyncQuality,
}

impl ClockMap {
    /// A probe's master time, taken midway between its read and its reply,
    /// against the host's midway between its send and its answer.
    pub fn add(&mut self, probe: &ClockProbe, host_mid_ns: u64) {
        let span = probe.master_send_us.wrapping_sub(probe.master_receive_us) as i32;
        let raw = probe.master_receive_us.wrapping_add((span / 2) as u32);
        let x = match self.points.back() {
            None => 0.0,
            Some(_) => self.last_x + f64::from(raw.wrapping_sub(self.last_raw) as i32),
        };
        self.last_raw = raw;
        self.last_x = x;
        self.points
            .push_back((x, host_mid_ns as f64, probe.round_trip.as_secs_f64() * 1e6));
        while self.points.len() > KEPT {
            self.points.pop_front();
        }
        self.refit();
    }

    fn refit(&mut self) {
        let n = self.points.len() as f64;
        let x0 = self.points.iter().map(|p| p.0).sum::<f64>() / n;
        let y0 = self.points.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = self.points.iter().map(|p| (p.0 - x0).powi(2)).sum();
        let sxy: f64 = self.points.iter().map(|p| (p.0 - x0) * (p.1 - y0)).sum();
        // Ns per µs. With too little spread to tell a slope, or a silly one,
        // the clocks are taken to run alike.
        let mut slope = if sxx > 1e10 { sxy / sxx } else { 1000.0 };
        if (slope / 1000.0 - 1.0).abs() > MAX_DRIFT {
            slope = 1000.0;
        }
        self.fit = Some((x0, y0, slope));
        let resid = (self
            .points
            .iter()
            .map(|p| (p.1 - (y0 + slope * (p.0 - x0))).powi(2))
            .sum::<f64>()
            / n)
            .sqrt();
        self.quality = SyncQuality {
            bursts: self.points.len(),
            best_round_trip_us: self.points.iter().map(|p| p.2).fold(f64::MAX, f64::min),
            residual_us: resid / 1e3,
            drift_ppm: (slope / 1000.0 - 1.0) * 1e6,
        };
    }

    /// True once a probe has been added.
    pub fn is_matched(&self) -> bool {
        self.fit.is_some()
    }

    /// Host ns of a master time. None before the first probe.
    pub fn host_ns(&self, master_us: u32) -> Option<u64> {
        let (x0, y0, slope) = self.fit?;
        let x = self.last_x + f64::from(master_us.wrapping_sub(self.last_raw) as i32);
        Some((y0 + slope * (x - x0)).max(0.0) as u64)
    }

    pub fn quality(&self) -> SyncQuality {
        self.quality
    }
}

/// One press or release, on the host clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostEdge {
    /// When it happened, by the master's clock mapped to the host's.
    pub at: u64,
    /// When the SDK read the packet that carried it.
    pub received: u64,
    pub panel: u8,
    pub down: bool,
    /// Noticed by the master's slow check, not its interrupt: `at` is when it
    /// noticed.
    pub resync: bool,
}

/// One burst of probes, the best of them put into `map`.
fn burst(pad: &Pad, clock: fn() -> u64, map: &mut ClockMap) {
    let mut best: Option<(ClockProbe, u64)> = None;
    for _ in 0..BURST {
        let t0 = clock();
        let Ok(probe) = pad.clock_probe() else {
            continue;
        };
        let t1 = clock();
        if best
            .as_ref()
            .is_none_or(|b| probe.round_trip < b.0.round_trip)
        {
            best = Some((probe, t0 + (t1 - t0) / 2));
        }
    }
    if let Some((probe, mid)) = best {
        map.add(&probe, mid);
    }
}

/// A pad's edges on the host clock, while it lives. A thread of its own keeps
/// the clocks matched (a burst of probes every 2 s) and hands each edge on.
/// Dropping it stops the edge stream.
pub struct EdgeWatch {
    pad: Pad,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    quality: Arc<Mutex<SyncQuality>>,
    lost: Arc<AtomicU64>,
}

impl Pad {
    /// The master's press edges on the host's clock: [`Pad::watch_edges`] plus
    /// the clock matching, for a program that wants the edges themselves (the
    /// config app's Tester compares them with the reports). Games want
    /// [`Pad::watch_input`](crate::Pad::watch_input), which pairs them with
    /// the joystick report. The stream stops when the [`EdgeWatch`] is
    /// dropped.
    pub fn watch_host_edges(&self, clock: fn() -> u64) -> Result<(EdgeWatch, Receiver<HostEdge>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let watch = EdgeWatch::start(self, clock, move |e| {
            let _ = tx.lock().unwrap().send(e);
        })?;
        Ok((watch, rx))
    }
}

impl EdgeWatch {
    /// Starts the master's edge stream and the clock matching; every edge
    /// goes to `sink`, on the watcher's thread, in the master's order. Fails
    /// on a master that predates the stream (protocol 6).
    ///
    /// `clock` is the host clock in ns that `HostEdge`s are on (the one the
    /// program's audio or input is stamped with).
    pub(crate) fn start(
        pad: &Pad,
        clock: fn() -> u64,
        sink: impl Fn(HostEdge) + Send + 'static,
    ) -> Result<Self> {
        let batches = pad.watch_edges(clock)?;
        let stop = Arc::new(AtomicBool::new(false));
        let quality = Arc::new(Mutex::new(SyncQuality::default()));
        let lost = Arc::new(AtomicU64::new(0));
        let thread = {
            let (pad, stop, quality, lost) = (
                pad.clone(),
                Arc::clone(&stop),
                Arc::clone(&quality),
                Arc::clone(&lost),
            );
            thread::Builder::new()
                .name("krakenpad-clock".into())
                .spawn(move || run(&pad, clock, &batches, &sink, &stop, &lost, &quality))
                .map_err(|e| crate::Error::Hid(format!("could not start the clock thread: {e}")))?
        };
        Ok(EdgeWatch {
            pad: pad.clone(),
            stop,
            thread: Some(thread),
            quality,
            lost,
        })
    }

    /// Edges the master dropped because its ring was full.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    /// How the clocks were matched, last seen.
    pub fn quality(&self) -> SyncQuality {
        *self.quality.lock().unwrap()
    }
}

impl Drop for EdgeWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = self.pad.stop_edges();
    }
}

fn run(
    pad: &Pad,
    clock: fn() -> u64,
    batches: &Receiver<EdgeBatch>,
    sink: &impl Fn(HostEdge),
    stop: &AtomicBool,
    lost: &AtomicU64,
    quality: &Mutex<SyncQuality>,
) {
    let mut map = ClockMap::default();
    // Edges that came before the first match, kept until there is one.
    let mut waiting = Vec::new();
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next {
            burst(pad, clock, &mut map);
            *quality.lock().unwrap() = map.quality();
            next = Instant::now() + EVERY;
        }
        match batches.recv_timeout(Duration::from_millis(20)) {
            Ok(b) => {
                lost.fetch_add(u64::from(b.lost), Ordering::Relaxed);
                waiting.push(b);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !map.is_matched() {
            continue;
        }
        for b in waiting.drain(..) {
            for e in &b.edges {
                let Some(at) = map.host_ns(e.master_us) else {
                    continue;
                };
                sink(HostEdge {
                    at,
                    received: b.received,
                    panel: e.panel,
                    down: e.down,
                    resync: e.resync,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(master_us: u32, rtt_us: u64) -> ClockProbe {
        ClockProbe {
            round_trip: Duration::from_micros(rtt_us),
            master_receive_us: master_us,
            master_send_us: master_us,
        }
    }

    /// Master clock at `ppm` fast against the host's, 5 s into the host's.
    #[test]
    fn it_finds_the_offset_and_the_drift_across_a_wrap() {
        let mut map = ClockMap::default();
        let ppm = 30.0;
        for k in 0..30u64 {
            let host_ns = 5_000_000_000 + k * 2_000_000_000;
            // The master's µs, wrapping, 4_294_000_000 at the first probe.
            let master = (4_294_000_000.0 + (k as f64 * 2e6) * (1.0 + ppm * 1e-6)) as u64;
            map.add(&probe(master as u32, 600), host_ns);
        }
        let q = map.quality();
        assert!((q.drift_ppm + ppm).abs() < 1.0, "{q:?}");
        assert!(q.residual_us < 5.0, "{q:?}");
        // An edge 40 s later, past the wrap.
        let k = 20.5;
        let host = 5_000_000_000.0 + k * 2e9;
        let master = (4_294_000_000.0 + (k * 2e6) * (1.0 + ppm * 1e-6)) as u64 as u32;
        let got = map.host_ns(master).unwrap() as f64;
        assert!(
            (got - host).abs() < 10_000.0,
            "{} us off",
            (got - host) / 1e3
        );
    }

    #[test]
    fn with_one_probe_the_clocks_run_alike() {
        let mut map = ClockMap::default();
        map.add(&probe(1_000, 500), 9_000_000);
        assert!(map.is_matched());
        assert_eq!(map.host_ns(3_000), Some(11_000_000));
        assert!(ClockMap::default().host_ns(5).is_none());
    }
}
