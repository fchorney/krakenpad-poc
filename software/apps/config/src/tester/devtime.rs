//! Steps timed by the pad's own clock (`docs/TIMESTAMPED_INPUT.md`).
//!
//! The master stamps each press and release in its interrupt, with its own µs
//! clock. A watcher thread per pad matches that clock to the host's with
//! clock probes and hands every edge on with the host time it happened at,
//! beside the time the report reached the program, so a run can be judged by
//! either and the two compared.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::{self, JoinHandle};

use krakenpad::Pad;
use serde::Serialize;

use super::clock;

pub use krakenpad::SyncQuality;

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

/// Edges from some pads, on the host clock, while it lives. The SDK matches
/// the clocks (`krakenpad::Pad::watch_host_edges`); this tags each edge with
/// its pad.
pub struct Watcher {
    pub edges: Receiver<DeviceEdge>,
    watches: Vec<krakenpad::EdgeWatch>,
    _forwarders: Vec<JoinHandle<()>>,
}

impl Watcher {
    /// Starts the edge stream on each pad. Fails if any can't (an older master
    /// firmware), saying which.
    pub fn start(pads: &[Pad]) -> Result<Self, String> {
        let (tx, edges) = channel();
        let mut watches = Vec::new();
        let mut forwarders = Vec::new();
        for pad in pads {
            let (watch, rx) = pad
                .watch_host_edges(clock::now)
                .map_err(|e| format!("pad {}: {e}", pad.player() + 1))?;
            let serial: Arc<str> = pad.usb_serial().unwrap_or("").into();
            let tx = tx.clone();
            forwarders.push(thread::spawn(move || {
                // Ends when the watch is dropped and its sender with it.
                for e in rx {
                    let sent = tx.send(DeviceEdge {
                        serial: Arc::clone(&serial),
                        at: e.at,
                        received: e.received,
                        panel: e.panel,
                        down: e.down,
                        resync: e.resync,
                    });
                    if sent.is_err() {
                        return;
                    }
                }
            }));
            watches.push(watch);
        }
        Ok(Self {
            edges,
            watches,
            _forwarders: forwarders,
        })
    }

    /// Edges the masters dropped because their rings were full.
    pub fn lost(&self) -> u64 {
        self.watches.iter().map(krakenpad::EdgeWatch::lost).sum()
    }

    /// How each pad's clocks were matched, last seen.
    pub fn quality(&self) -> Vec<SyncQuality> {
        self.watches
            .iter()
            .map(krakenpad::EdgeWatch::quality)
            .collect()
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
}
