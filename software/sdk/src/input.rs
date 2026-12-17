//! Press input for a game: the joystick report's changes, each with the time
//! it happened, taken from the master's own edge stamps when they can be
//! matched (`docs/TIMESTAMPED_INPUT.md`).
//!
//! **The joystick report stays the authority on what is pressed.** Edges only
//! refine the *time* of a change the report already announced. A change with
//! no edge to go with it (1–5 per run had none in the Tester's tests, cause
//! not found) is reported with the time its report arrived, and says so
//! ([`InputChange::pad_stamped`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::clocksync::{EdgeWatch, HostEdge, SyncQuality};
use crate::error::{Error, Result};
use crate::pad::Pad;

/// How long a report change waits for its edge before going out with the
/// report's own time, ns. Edges ride the same 8 kHz poll as the reports, so
/// they are normally in hand already; this bounds the delay when one is not.
const EDGE_WAIT_NS: u64 = 4_000_000;
/// An edge this far before its report, or further, is some other step's, ns.
const EDGE_BEFORE_NS: u64 = 100_000_000;
/// An edge up to this far after its report is clock error, and is clamped to
/// the report's time; further is some other step's, ns.
const EDGE_AFTER_NS: u64 = 2_000_000;
/// Unmatched edges older than this are dropped, ns.
const EDGE_KEEP_NS: u64 = 250_000_000;

/// Which clock a change's time comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Timestamps {
    /// When the joystick report reached the host. No edge stream is started.
    #[default]
    Report,
    /// When the master's interrupt saw the press, matched to the host's clock;
    /// the report's time where no edge matches.
    Pad,
}

/// One panel pressed or released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputChange {
    /// 0–8, UL first (`docs/USB_PROTOCOL.md`).
    pub panel: u8,
    /// A press; false is a release.
    pub down: bool,
    /// When it happened, on the clock given to
    /// [`Pad::watch_input`](crate::Pad::watch_input).
    pub at: u64,
    /// True if `at` is the master's own stamp; false if it is when the report
    /// arrived (always, in [`Timestamps::Report`]).
    pub pad_stamped: bool,
}

/// A change the joystick report announced, before an edge is found for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReportChange {
    pub panel: u8,
    pub down: bool,
    pub at: u64,
}

struct Pending {
    change: ReportChange,
    /// When it goes out with the report's time instead.
    deadline: u64,
}

/// Pairs report changes with edges. Pure: times come in as arguments, so the
/// rules can be tested without a pad or a clock.
#[derive(Default)]
pub(crate) struct Matcher {
    pending: VecDeque<Pending>,
    /// Edges that arrived before their report.
    edges: VecDeque<HostEdge>,
}

impl Matcher {
    /// Whether `edge` can be the edge of a report that arrived at `report_at`.
    fn fits(report_at: u64, edge: &HostEdge) -> bool {
        edge.at <= report_at.saturating_add(EDGE_AFTER_NS)
            && edge.at.saturating_add(EDGE_BEFORE_NS) >= report_at
    }

    fn stamped(change: ReportChange, edge: &HostEdge) -> InputChange {
        InputChange {
            panel: change.panel,
            down: change.down,
            // Never later than the report that announced it.
            at: edge.at.min(change.at),
            pad_stamped: true,
        }
    }

    /// Takes a report change; returns what can go out now, in order.
    pub fn on_report(&mut self, change: ReportChange, now: u64) -> Vec<InputChange> {
        let mut out = Vec::new();
        // Oldest edge first: the steps of one panel alternate press and
        // release, so the oldest match is the right one.
        let found = self.edges.iter().position(|e| {
            e.panel == change.panel && e.down == change.down && Self::fits(change.at, e)
        });
        match found {
            Some(i) => {
                let edge = self.edges.remove(i).expect("position is in range");
                // Earlier changes of this panel still waiting must go first.
                self.flush_panel(change.panel, &mut out);
                out.push(Self::stamped(change, &edge));
            }
            None => self.pending.push_back(Pending {
                change,
                deadline: now.saturating_add(EDGE_WAIT_NS),
            }),
        }
        out
    }

    /// Takes an edge; returns what can go out now, in order.
    pub fn on_edge(&mut self, edge: HostEdge) -> Vec<InputChange> {
        let mut out = Vec::new();
        let found = self.pending.iter().position(|p| {
            p.change.panel == edge.panel
                && p.change.down == edge.down
                && Self::fits(p.change.at, &edge)
        });
        match found {
            Some(i) => {
                // The panel's older waiting changes go out first, with their
                // own times; the matched one then follows.
                let mut matched = None;
                let mut kept = VecDeque::new();
                for (k, p) in self.pending.drain(..).enumerate() {
                    if k < i && p.change.panel == edge.panel {
                        out.push(Self::fallback(p.change));
                    } else if k == i {
                        matched = Some(p.change);
                    } else {
                        kept.push_back(p);
                    }
                }
                self.pending = kept;
                out.push(Self::stamped(matched.expect("position is in range"), &edge));
            }
            None => {
                self.edges.push_back(edge);
            }
        }
        out
    }

    /// What has waited long enough, as of `now`; also forgets stale edges.
    pub fn expire(&mut self, now: u64) -> Vec<InputChange> {
        let mut out = Vec::new();
        // Everything up to the last overdue change goes, so order holds.
        while let Some(p) = self.pending.front() {
            if p.deadline > now {
                break;
            }
            out.push(Self::fallback(p.change));
            self.pending.pop_front();
        }
        self.edges
            .retain(|e| e.received.saturating_add(EDGE_KEEP_NS) >= now);
        out
    }

    /// When `expire` next has something to do, if anything is waiting.
    pub fn next_deadline(&self) -> Option<u64> {
        self.pending.front().map(|p| p.deadline)
    }

    fn fallback(change: ReportChange) -> InputChange {
        InputChange {
            panel: change.panel,
            down: change.down,
            at: change.at,
            pad_stamped: false,
        }
    }

    /// Sends the waiting changes of one panel, with the report's time.
    fn flush_panel(&mut self, panel: u8, out: &mut Vec<InputChange>) {
        self.pending.retain(|p| {
            if p.change.panel == panel {
                out.push(Self::fallback(p.change));
                false
            } else {
                true
            }
        });
    }
}

/// The nine panels as one joystick report says them: `[1, 0-7, 8, sequence]`.
pub(crate) fn decode_report(report: &[u8]) -> Option<u16> {
    match *report {
        [1, low, high, _seq, ..] => Some((u16::from(low) | u16::from(high) << 8) & 0x1FF),
        _ => None,
    }
}

enum Msg {
    Report(ReportChange),
    Edge(HostEdge),
}

/// A pad's presses and releases, for a game, while it lives.
///
/// Built by [`Pad::watch_input_with`] or [`Pad::watch_input`]. Dropping it
/// stops everything it started.
pub struct InputWatch {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    edges: Option<EdgeWatch>,
    /// Report changes with no edge to refine them (Pad mode only).
    unmatched: Arc<std::sync::atomic::AtomicU64>,
    /// Changes in all.
    total: Arc<std::sync::atomic::AtomicU64>,
}

impl InputWatch {
    /// How the pad's and the host's clocks were matched, last seen. Default
    /// (all zero) in [`Timestamps::Report`].
    pub fn sync_quality(&self) -> SyncQuality {
        self.edges
            .as_ref()
            .map(EdgeWatch::quality)
            .unwrap_or_default()
    }

    /// Edges the master dropped because its ring was full.
    pub fn edges_lost(&self) -> u64 {
        self.edges.as_ref().map_or(0, EdgeWatch::lost)
    }

    /// Changes that went out with the report's time because no edge came
    /// for them, and all changes, in [`Timestamps::Pad`]: (without, total).
    pub fn unmatched(&self) -> (u64, u64) {
        (
            self.unmatched.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

impl Drop for InputWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The edge watcher joins its own thread.
        self.edges = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

type Sink = Arc<dyn Fn(InputChange) + Send + Sync>;

impl Pad {
    /// The pad's presses and releases, for a game, each handed to `sink`.
    ///
    /// Reads the joystick interface (the report every game already sees), so
    /// the transport must be able to open it. `clock` is the host clock in ns
    /// that the changes are timed on: the one the game's own timestamps use.
    /// In [`Timestamps::Pad`] the master's edge stream is started too, and a
    /// change's time is the master's stamp where one matches
    /// (`docs/TIMESTAMPED_INPUT.md`).
    ///
    /// `sink` runs on an SDK thread, in order, and should only pass the change
    /// on: in [`Timestamps::Report`] it is called by the thread that read the
    /// report, so nothing stands between the report and the program. The
    /// first report only sets the starting state: panels already held when
    /// this starts are not reported as presses. The watch ends with the pad
    /// (the sink is never called again) or when it is dropped.
    pub fn watch_input_with(
        &self,
        clock: fn() -> u64,
        timestamps: Timestamps,
        sink: impl Fn(InputChange) + Send + Sync + 'static,
    ) -> Result<InputWatch> {
        let sink: Sink = Arc::new(sink);
        let mut link = self
            .inner
            .opener
            .lock()
            .unwrap()
            .open_joystick(&self.inner.path)?;
        let (msg_tx, msg_rx) = mpsc::channel::<Msg>();
        let stop = Arc::new(AtomicBool::new(false));
        let unmatched = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let total = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let use_edges = timestamps == Timestamps::Pad;

        let edges = if use_edges {
            let tx = Mutex::new(msg_tx.clone());
            Some(EdgeWatch::start(self, clock, move |e| {
                let _ = tx.lock().unwrap().send(Msg::Edge(e));
            })?)
        } else {
            None
        };

        let mut threads = Vec::new();
        // The joystick reader: turns reports into changes. Without edges it
        // hands them straight to the sink.
        {
            let (stop, sink, total) = (Arc::clone(&stop), Arc::clone(&sink), Arc::clone(&total));
            threads.push(
                thread::Builder::new()
                    .name("krakenpad-joystick".into())
                    .spawn(move || {
                        let mut buf = [0u8; 64];
                        let mut last: Option<u16> = None;
                        while !stop.load(Ordering::Relaxed) {
                            let report = match link.read(&mut buf, 50) {
                                Ok(Some(r)) => r,
                                Ok(None) => continue,
                                Err(_) => return,
                            };
                            let at = report.at.unwrap_or_else(clock);
                            let Some(mask) = decode_report(&buf[..report.len.min(buf.len())])
                            else {
                                continue;
                            };
                            let Some(before) = last.replace(mask) else {
                                continue;
                            };
                            let diff = before ^ mask;
                            for panel in 0..9u8 {
                                if diff >> panel & 1 == 0 {
                                    continue;
                                }
                                let change = ReportChange {
                                    panel,
                                    down: mask >> panel & 1 != 0,
                                    at,
                                };
                                if use_edges {
                                    if msg_tx.send(Msg::Report(change)).is_err() {
                                        return;
                                    }
                                } else {
                                    total.fetch_add(1, Ordering::Relaxed);
                                    sink(Matcher::fallback(change));
                                }
                            }
                        }
                    })
                    .map_err(|e| Error::Hid(format!("could not start the joystick thread: {e}")))?,
            );
        }
        // The matcher, only when there are edges to pair them with.
        if use_edges {
            let (stop, unmatched, total) =
                (Arc::clone(&stop), Arc::clone(&unmatched), Arc::clone(&total));
            threads.push(
                thread::Builder::new()
                    .name("krakenpad-input".into())
                    .spawn(move || matcher_loop(&msg_rx, &sink, &stop, clock, &unmatched, &total))
                    .map_err(|e| Error::Hid(format!("could not start the input thread: {e}")))?,
            );
        }
        Ok(InputWatch {
            stop,
            threads,
            edges,
            unmatched,
            total,
        })
    }

    /// [`Pad::watch_input_with`], the changes arriving on a channel.
    pub fn watch_input(
        &self,
        clock: fn() -> u64,
        timestamps: Timestamps,
    ) -> Result<(InputWatch, Receiver<InputChange>)> {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let watch = self.watch_input_with(clock, timestamps, move |c| {
            let _ = tx.lock().unwrap().send(c);
        })?;
        Ok((watch, rx))
    }
}

fn matcher_loop(
    msgs: &Receiver<Msg>,
    sink: &Sink,
    stop: &AtomicBool,
    clock: fn() -> u64,
    unmatched: &std::sync::atomic::AtomicU64,
    total: &std::sync::atomic::AtomicU64,
) {
    let mut m = Matcher::default();
    let send = |list: Vec<InputChange>| {
        for c in list {
            total.fetch_add(1, Ordering::Relaxed);
            if !c.pad_stamped {
                unmatched.fetch_add(1, Ordering::Relaxed);
            }
            sink(c);
        }
    };
    while !stop.load(Ordering::Relaxed) {
        let wait = match m.next_deadline() {
            Some(d) => {
                Duration::from_nanos(d.saturating_sub(clock())).max(Duration::from_micros(50))
            }
            None => Duration::from_millis(50),
        };
        match msgs.recv_timeout(wait) {
            Ok(Msg::Report(c)) => send(m.on_report(c, clock())),
            Ok(Msg::Edge(e)) => send(m.on_edge(e)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        send(m.expire(clock()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn rep(panel: u8, down: bool, at: u64) -> ReportChange {
        ReportChange { panel, down, at }
    }

    fn edge(panel: u8, down: bool, at: u64) -> HostEdge {
        HostEdge {
            at,
            received: at + MS,
            panel,
            down,
            resync: false,
        }
    }

    #[test]
    fn the_report_decodes_nine_panels_and_drops_the_pad_bits() {
        assert_eq!(decode_report(&[1, 0x81, 0xFF, 7]), Some(0x181));
        assert_eq!(decode_report(&[2, 0, 0, 0]), None);
        assert_eq!(decode_report(&[1, 0, 0]), None);
    }

    #[test]
    fn an_edge_that_came_first_stamps_the_report() {
        let mut m = Matcher::default();
        assert!(m.on_edge(edge(4, true, 100 * MS)).is_empty());
        let out = m.on_report(rep(4, true, 103 * MS), 103 * MS);
        assert_eq!(
            out,
            [InputChange {
                panel: 4,
                down: true,
                at: 100 * MS,
                pad_stamped: true
            }]
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn an_edge_that_comes_second_releases_the_waiting_report() {
        let mut m = Matcher::default();
        assert!(m.on_report(rep(4, true, 103 * MS), 103 * MS).is_empty());
        assert_eq!(m.next_deadline(), Some(107 * MS));
        let out = m.on_edge(edge(4, true, 100 * MS));
        assert_eq!(out.len(), 1);
        assert!(out[0].pad_stamped && out[0].at == 100 * MS);
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn a_report_with_no_edge_goes_out_with_its_own_time_when_the_wait_ends() {
        let mut m = Matcher::default();
        assert!(m.on_report(rep(2, false, 50 * MS), 50 * MS).is_empty());
        assert!(m.expire(53 * MS).is_empty());
        let out = m.expire(54 * MS);
        assert_eq!(
            out,
            [InputChange {
                panel: 2,
                down: false,
                at: 50 * MS,
                pad_stamped: false
            }]
        );
    }

    #[test]
    fn an_edge_is_matched_by_panel_and_kind_not_just_time() {
        let mut m = Matcher::default();
        m.on_edge(edge(1, true, 100 * MS));
        // A release of another panel, and a press of a third: no match.
        assert_eq!(m.on_report(rep(3, false, 101 * MS), 101 * MS), []);
        assert_eq!(m.on_report(rep(2, true, 101 * MS), 101 * MS), []);
        // The same panel's release isn't the press's edge either.
        assert_eq!(m.on_report(rep(1, false, 101 * MS), 101 * MS), []);
        let out = m.on_report(rep(1, true, 102 * MS), 102 * MS);
        // The release above came first, so it goes out first, on its own time.
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].down, out[0].pad_stamped), (false, false));
        assert_eq!((out[1].down, out[1].pad_stamped), (true, true));
    }

    #[test]
    fn an_edge_from_long_before_is_not_taken_for_this_step() {
        let mut m = Matcher::default();
        m.on_edge(edge(0, true, 10 * MS));
        // 300 ms later: that edge belongs to some other step.
        assert_eq!(m.on_report(rep(0, true, 310 * MS), 310 * MS), []);
        let out = m.expire(320 * MS);
        assert_eq!(out.len(), 1);
        assert!(!out[0].pad_stamped);
    }

    #[test]
    fn an_edge_a_little_after_its_report_is_clamped_to_the_report() {
        let mut m = Matcher::default();
        m.on_report(rep(3, true, 100 * MS), 100 * MS);
        let out = m.on_edge(edge(3, true, 101 * MS));
        assert_eq!(out[0].at, 100 * MS);
        assert!(out[0].pad_stamped);
        // Far after: not this report's.
        m.on_report(rep(3, false, 200 * MS), 200 * MS);
        assert!(m.on_edge(edge(3, false, 210 * MS)).is_empty());
    }

    #[test]
    fn one_panels_changes_keep_their_order_when_only_the_second_has_an_edge() {
        let mut m = Matcher::default();
        // A press whose edge never comes, then its release, which has one.
        m.on_report(rep(5, true, 100 * MS), 100 * MS);
        m.on_report(rep(5, false, 120 * MS), 120 * MS);
        let out = m.on_edge(edge(5, false, 118 * MS));
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].down, out[0].pad_stamped, out[0].at),
            (true, false, 100 * MS)
        );
        assert_eq!(
            (out[1].down, out[1].pad_stamped, out[1].at),
            (false, true, 118 * MS)
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn unmatched_edges_are_forgotten() {
        let mut m = Matcher::default();
        m.on_edge(edge(0, true, 10 * MS));
        m.expire(10 * MS + 400 * MS);
        assert!(m.edges.is_empty());
    }
}
