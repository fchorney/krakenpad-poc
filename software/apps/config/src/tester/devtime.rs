//! Steps timed by the pad's own clock (`docs/TIMESTAMPED_INPUT.md`).
//!
//! The master stamps each press and release in its interrupt, with its own µs
//! clock. A watcher thread per pad matches that clock to the host's with
//! clock probes and hands every edge on with the host time it happened at,
//! beside the time the report reached the program, so a run can be judged by
//! either and the two compared.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use krakenpad::{ClockProbe, Pad};
use serde::Serialize;

use super::clock;

/// Probes in a burst; the one with the shortest round trip is kept.
const BURST: usize = 4;
/// Between bursts.
const EVERY: Duration = Duration::from_secs(2);
/// Bursts the fit looks back over.
const KEPT: usize = 60;
/// A slope further than this from 1 µs per µs is a bad fit, not a drift.
const MAX_DRIFT: f64 = 500e-6;

/// One press or release, on the host clock.
#[derive(Clone, Debug)]
pub struct DeviceEdge {
    pub serial: Arc<str>,
    /// When it happened, by the pad's clock mapped to the host's, ns.
    pub at: u64,
    /// When the program read the packet that carried it, ns.
    pub received: u64,
    pub panel: u8,
    pub down: bool,
    /// Noticed by the master's slow check, not its interrupt: `at` is when it
    /// noticed.
    pub resync: bool,
}

/// How well the two clocks were matched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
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

/// Edges from some pads, on the host clock, while it lives.
pub struct Watcher {
    pub edges: Receiver<DeviceEdge>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    quality: Arc<std::sync::Mutex<Vec<SyncQuality>>>,
    /// Edges the master dropped because its ring was full.
    lost: Arc<AtomicU64>,
    pads: Vec<Pad>,
}

impl Watcher {
    /// Starts the edge stream on each pad. Fails if any can't (an older master
    /// firmware), saying which.
    pub fn start(pads: &[Pad]) -> Result<Self, String> {
        let (tx, edges) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let quality = Arc::new(std::sync::Mutex::new(vec![
            SyncQuality::default();
            pads.len()
        ]));
        let lost = Arc::new(AtomicU64::new(0));
        let mut threads = Vec::new();
        for (i, pad) in pads.iter().enumerate() {
            let batches = pad
                .watch_edges(clock::now)
                .map_err(|e| format!("pad {}: {e}", pad.player() + 1))?;
            let serial: Arc<str> = pad.usb_serial().unwrap_or("").into();
            let (pad, tx, stop, quality, lost) = (
                pad.clone(),
                tx.clone(),
                Arc::clone(&stop),
                Arc::clone(&quality),
                Arc::clone(&lost),
            );
            threads.push(thread::spawn(move || {
                watch(&pad, &serial, &batches, &tx, &stop, &lost, |q| {
                    quality.lock().unwrap()[i] = q;
                });
            }));
        }
        Ok(Self {
            edges,
            stop,
            threads,
            quality,
            lost,
            pads: pads.to_vec(),
        })
    }

    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    /// How each pad's clocks were matched, last seen.
    pub fn quality(&self) -> Vec<SyncQuality> {
        self.quality.lock().unwrap().clone()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        for pad in &self.pads {
            let _ = pad.stop_edges();
        }
    }
}

/// One burst of probes, the best of them put into `map`.
fn burst(pad: &Pad, map: &mut ClockMap) {
    let mut best: Option<(ClockProbe, u64)> = None;
    for _ in 0..BURST {
        let t0 = clock::now();
        let Ok(probe) = pad.clock_probe() else {
            continue;
        };
        let t1 = clock::now();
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

fn watch(
    pad: &Pad,
    serial: &Arc<str>,
    batches: &Receiver<krakenpad::EdgeBatch>,
    out: &Sender<DeviceEdge>,
    stop: &AtomicBool,
    lost: &AtomicU64,
    report: impl Fn(SyncQuality),
) {
    let mut map = ClockMap::default();
    // Edges that came before the first match, kept until there is one.
    let mut waiting = Vec::new();
    let mut next = std::time::Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if std::time::Instant::now() >= next {
            burst(pad, &mut map);
            report(map.quality());
            next = std::time::Instant::now() + EVERY;
        }
        match batches.recv_timeout(Duration::from_millis(20)) {
            Ok(b) => {
                lost.fetch_add(u64::from(b.lost), Ordering::Relaxed);
                waiting.push(b);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if map.fit.is_none() {
            continue;
        }
        for b in waiting.drain(..) {
            for e in &b.edges {
                let Some(at) = map.host_ns(e.master_us) else {
                    continue;
                };
                let _ = out.send(DeviceEdge {
                    serial: Arc::clone(serial),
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

/// A change of a pad's panels as the joystick report said it, on the host
/// clock.
#[derive(Clone, Debug)]
pub struct ReportEdge {
    pub serial: Arc<str>,
    /// When the kernel received the report, ns.
    pub at: u64,
    pub panel: u8,
    pub down: bool,
}

/// One step, with the pad's time for it and the report's if there was one.
#[derive(Clone, Debug)]
pub struct Step {
    pub panel: u8,
    pub down: bool,
    /// By the pad's clock, ns on the host's.
    pub pad_at: u64,
    pub resync: bool,
    /// When the joystick report reached the kernel, minus the pad's time, ms.
    pub report_ms: Option<f64>,
    /// When the program read the vendor packet, minus the pad's time, ms.
    pub packet_ms: f64,
}

/// A distribution, in ms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Spread {
    pub n: usize,
    pub min: f64,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
    pub mean: f64,
    pub sd: f64,
}

impl Spread {
    pub fn of(mut v: Vec<f64>) -> Self {
        if v.is_empty() {
            return Self::default();
        }
        v.sort_by(f64::total_cmp);
        let n = v.len();
        let mean = v.iter().sum::<f64>() / n as f64;
        let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
        Self {
            n,
            min: v[0],
            median: v[n / 2],
            p95: v[(n * 95 / 100).min(n - 1)],
            max: v[n - 1],
            mean,
            sd,
        }
    }
}

/// The steps as a file, one row each: the time on the song's clock is the
/// caller's to supply, so rows are by the pad's own time in ms on the host
/// clock.
pub fn csv(c: &Comparison, song_ms: impl Fn(u64) -> Option<f64>) -> String {
    let mut out =
        String::from("pad_ms,panel,event,resync,report_minus_pad_ms,packet_minus_pad_ms\n");
    for s in &c.pairs {
        let panel = crate::overview::NAMES
            .get(usize::from(s.panel))
            .unwrap_or(&"?");
        let _ = std::fmt::Write::write_fmt(
            &mut out,
            format_args!(
                "{},{panel},{},{},{},{:.3}\n",
                song_ms(s.pad_at).map_or(String::new(), |m| format!("{m:.3}")),
                if s.down { "press" } else { "release" },
                u8::from(s.resync),
                s.report_ms.map_or(String::new(), |m| format!("{m:.3}")),
                s.packet_ms,
            ),
        );
    }
    out
}

/// How the pad's own step times compare with the reports' ones.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Comparison {
    #[serde(skip)]
    pub pairs: Vec<Step>,
    /// Steps found in both.
    pub paired: usize,
    /// Report changes with no edge from the pad, and the other way round.
    pub unmatched_reports: usize,
    pub unmatched_pad: usize,
    /// Edges the master dropped.
    pub lost: u64,
    /// Edges the master noticed late, not from the interrupt.
    pub resyncs: usize,
    pub report_delay: Spread,
    pub packet_delay: Spread,
    pub sync: Vec<SyncQuality>,
}

/// How far apart a report's change and the pad's edge for it may be, ns.
const PAIR_WITHIN: f64 = 100e6;

/// Matches each report change to the pad's edge for the same step.
pub fn compare(
    reports: &[ReportEdge],
    pad: &[DeviceEdge],
    lost: u64,
    sync: Vec<SyncQuality>,
) -> Comparison {
    let mut used = vec![false; pad.len()];
    let mut pairs = Vec::new();
    let mut unmatched_reports = 0;
    for r in reports {
        let best = pad
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                !used[*i] && e.serial == r.serial && e.panel == r.panel && e.down == r.down
            })
            .map(|(i, e)| (i, (r.at as f64 - e.at as f64).abs()))
            .filter(|(_, d)| *d <= PAIR_WITHIN)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, _)) => {
                used[i] = true;
                let e = &pad[i];
                pairs.push(Step {
                    panel: e.panel,
                    down: e.down,
                    pad_at: e.at,
                    resync: e.resync,
                    report_ms: Some((r.at as f64 - e.at as f64) / 1e6),
                    packet_ms: (e.received as f64 - e.at as f64) / 1e6,
                });
            }
            None => unmatched_reports += 1,
        }
    }
    let mut unmatched_pad = 0;
    for (e, _) in pad.iter().zip(&used).filter(|(_, u)| !**u) {
        unmatched_pad += 1;
        pairs.push(Step {
            panel: e.panel,
            down: e.down,
            pad_at: e.at,
            resync: e.resync,
            report_ms: None,
            packet_ms: (e.received as f64 - e.at as f64) / 1e6,
        });
    }
    pairs.sort_by_key(|p| p.pad_at);
    let report_delay = Spread::of(pairs.iter().filter_map(|p| p.report_ms).collect());
    let packet_delay = Spread::of(pairs.iter().map(|p| p.packet_ms).collect());
    Comparison {
        paired: report_delay.n,
        unmatched_reports,
        unmatched_pad,
        lost,
        resyncs: pad.iter().filter(|e| e.resync).count(),
        report_delay,
        packet_delay,
        sync,
        pairs,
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

    fn report(at: u64, panel: u8, down: bool) -> ReportEdge {
        ReportEdge {
            serial: "S".into(),
            at,
            panel,
            down,
        }
    }

    fn edge(at: u64, received: u64, panel: u8, down: bool) -> DeviceEdge {
        DeviceEdge {
            serial: "S".into(),
            at,
            received,
            panel,
            down,
            resync: false,
        }
    }

    #[test]
    fn steps_are_matched_by_panel_and_kind() {
        let ms = 1_000_000;
        let reports = [
            report(103 * ms, 4, true),
            report(110 * ms, 4, false),
            report(500 * ms, 1, true),
        ];
        let pad = [
            edge(100 * ms, 102 * ms, 4, true),
            // Released 3 ms before the report said.
            edge(107 * ms, 108 * ms, 4, false),
            // Never reported.
            edge(900 * ms, 901 * ms, 2, true),
        ];
        let c = compare(&reports, &pad, 0, Vec::new());
        assert_eq!((c.paired, c.unmatched_reports, c.unmatched_pad), (2, 1, 1));
        assert!((c.report_delay.min - 3.0).abs() < 1e-9 && (c.report_delay.max - 3.0).abs() < 1e-9);
        assert!((c.packet_delay.min - 1.0).abs() < 1e-9 && (c.packet_delay.max - 2.0).abs() < 1e-9);
        // Sorted by the pad's time.
        assert!(c.pairs.windows(2).all(|w| w[0].pad_at <= w[1].pad_at));
    }

    #[test]
    fn with_one_probe_the_clocks_run_alike() {
        let mut map = ClockMap::default();
        map.add(&probe(1_000, 500), 9_000_000);
        assert_eq!(map.host_ns(3_000), Some(11_000_000));
        assert!(ClockMap::default().host_ns(5).is_none());
    }
}
