//! What a run shows about the pad: timing for each arrow, footswitches that
//! merged or landed late, presses nothing asked for and holds that dropped.

use super::autoplay::Edge;
use super::beats::{Stats, stats};
use super::chart::Kind;
use super::judge::{Grade, HoldState, Judge, State};

/// A press this soon after a release on the same panel is a quick re-press, ms.
pub const QUICK_MS: f64 = 30.0;
/// A gap this much over the pad's re-press pulse or less is the pulse itself
/// (measured 0.9 to 1.0 ms for a 1 ms pulse, 2026-12-16), ms.
pub const PULSE_SLACK_MS: f64 = 0.5;
/// The second foot of a footswitch this much later than the run's mean is late,
/// ms. A first guess, to tune from real runs.
pub const LATE_MS: f64 = 20.0;
/// The histogram's bins: this wide, ms, centred on zero, the outer two taking
/// everything further out.
pub const BIN_MS: f64 = 5.0;
pub const BINS: usize = 21;

pub struct Arrow {
    pub panel: u8,
    pub timing: Stats,
    pub missed: u32,
    pub histogram: [u32; BINS],
}

#[derive(Default)]
pub struct Footswitches {
    /// Pairs in the chart that were reached.
    pub pairs: u32,
    /// The panel stayed down from one foot to the other: (panel, ms).
    pub merged: Vec<(u8, f64)>,
    /// (panel, ms, ms later than the run's mean).
    pub late: Vec<(u8, f64, f64)>,
    /// The second foot's offsets.
    pub second: Stats,
}

pub struct Report {
    pub timing: Stats,
    /// The panels the chart used, in panel order.
    pub arrows: Vec<Arrow>,
    pub footswitches: Footswitches,
    /// (panel, ms, ms since the release).
    pub quick: Vec<(u8, f64, f64)>,
    /// The pad's footswitch re-press firing: (panel, ms). Wanted on a
    /// footswitch; `true` if no note asked for it.
    pub repressed: Vec<(u8, f64, bool)>,
    /// Presses that hit no note, re-presses aside: (panel, ms).
    pub ghosts: Vec<(u8, f64)>,
    /// (panel, ms of the hold's head).
    pub dropped_holds: Vec<(u8, f64)>,
}

fn bin(offset: f64) -> usize {
    let middle = (BINS / 2) as f64;
    ((offset / BIN_MS).round() + middle).clamp(0.0, (BINS - 1) as f64) as usize
}

/// Whether `panel` was down at `from` or went down, and then stayed so to `to`.
fn held_through(edges: &[Edge], panel: u8, from: f64, to: f64) -> bool {
    let mine = || edges.iter().filter(|e| e.panel == panel);
    let down_at_to = mine()
        .take_while(|e| e.at <= to)
        .last()
        .is_some_and(|e| e.down);
    down_at_to && !mine().any(|e| !e.down && e.at >= from && e.at <= to)
}

/// `edges` in time order, as the judge was given them. `pulse` is the pad's
/// re-press release pulse in ms, if its re-press is on.
pub fn report(judge: &Judge, edges: &[Edge], pulse: Option<u8>) -> Report {
    let timing = stats(judge.offsets());

    let mut arrows: Vec<Arrow> = Vec::new();
    for panel in 0..9 {
        let mine = || {
            judge
                .notes
                .iter()
                .filter(move |n| n.note.panel == panel && n.note.kind != Kind::Mine)
        };
        if mine().next().is_none() {
            continue;
        }
        let offsets: Vec<f64> = mine()
            .filter_map(|n| match n.state {
                State::Judged(_, offset) => offset,
                _ => None,
            })
            .collect();
        let mut histogram = [0; BINS];
        for &o in &offsets {
            histogram[bin(o)] += 1;
        }
        arrows.push(Arrow {
            panel,
            timing: stats(offsets.iter().copied()),
            missed: mine()
                .filter(|n| matches!(n.state, State::Judged(Grade::Miss, _)))
                .count() as u32,
            histogram,
        });
    }

    // A footswitch: one step, then the next on the same panel with the other
    // foot. Only single steps: a jump is nobody's footswitch.
    let steps: Vec<_> = judge
        .notes
        .iter()
        .filter(|n| n.note.kind != Kind::Mine)
        .collect();
    let rows: Vec<_> = steps.chunk_by(|a, b| a.note.row == b.note.row).collect();
    let mut footswitches = Footswitches::default();
    let mut seconds = Vec::new();
    for pair in rows.windows(2) {
        let ([a], [b]) = (pair[0], pair[1]) else {
            continue;
        };
        let feet = a.note.foot.zip(b.note.foot);
        if a.note.panel != b.note.panel || !feet.is_some_and(|(x, y)| x != y) {
            continue;
        }
        let State::Judged(grade, offset) = b.state else {
            continue;
        };
        footswitches.pairs += 1;
        let panel = b.note.panel;
        match offset {
            Some(o) => {
                seconds.push(o);
                if o - timing.mean > LATE_MS {
                    footswitches.late.push((panel, b.at, o - timing.mean));
                }
            }
            None if grade == Grade::Miss && held_through(edges, panel, a.at, b.at) => {
                footswitches.merged.push((panel, b.at));
            }
            None => {}
        }
    }
    footswitches.second = stats(seconds.iter().copied());

    let mut released = [None; 9];
    let mut quick = Vec::new();
    let mut repressed = Vec::new();
    let mut ghosts = judge.strays.clone();
    for e in edges {
        let Some(last) = released.get_mut(usize::from(e.panel)) else {
            continue;
        };
        if !e.down {
            *last = Some(e.at);
        } else if let Some(up) = last.take()
            && e.at - up < QUICK_MS
        {
            if pulse.is_some_and(|p| e.at - up <= f64::from(p) + PULSE_SLACK_MS) {
                let stray = ghosts.iter().position(|&g| g == (e.panel, e.at));
                if let Some(i) = stray {
                    ghosts.remove(i);
                }
                repressed.push((e.panel, e.at, stray.is_some()));
            } else {
                quick.push((e.panel, e.at, e.at - up));
            }
        }
    }

    Report {
        timing,
        arrows,
        footswitches,
        quick,
        repressed,
        ghosts,
        dropped_holds: judge
            .notes
            .iter()
            .filter(|n| n.hold == HoldState::Dropped)
            .map(|n| (n.note.panel, n.at))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::autoplay;
    use crate::tester::chart::{Lanes, Note};
    use crate::tester::judge::Windows;
    use crate::tester::patterns::{Pattern, Spec, generate};

    fn footswitches() -> Vec<Note> {
        generate(&Spec {
            pattern: Pattern::Footswitch,
            lanes: Lanes::Four,
            per_beat: 2,
            measures: 8,
            run: 2,
            gallop_every: 48,
            gallop_gap: 12,
            gallop_side: Default::default(),
            gallop_shift: 0,
            holds: false,
            mines: false,
            seed: 5,
        })
    }

    fn judged(notes: &[Note], edges: &[Edge]) -> Judge {
        let mut judge = Judge::new(notes, 150.0, Windows::default());
        for e in edges {
            if e.down {
                judge.press(e.panel, e.at);
            } else {
                judge.release(e.panel, e.at);
            }
        }
        judge.advance(judge.end() + 1000.0);
        judge
    }

    #[test]
    fn a_clean_run_has_its_lateness_and_nothing_to_flag() {
        let notes = footswitches();
        let edges = autoplay::play(&notes, 150.0, 10.0, 5.0, 1);
        let r = report(&judged(&notes, &edges), &edges, None);
        assert!((r.timing.mean - 10.0).abs() < 1.5 && (r.timing.sd - 5.0).abs() < 1.5);
        assert!(r.footswitches.pairs > 10);
        assert!(r.footswitches.merged.is_empty() && r.footswitches.late.is_empty());
        assert!(r.quick.is_empty() && r.ghosts.is_empty() && r.dropped_holds.is_empty());
        let binned: u32 = r.arrows.iter().flat_map(|a| a.histogram).sum();
        assert_eq!(binned as usize, notes.len());
    }

    #[test]
    fn a_footswitch_the_pad_never_let_go_of_is_merged() {
        let notes = footswitches();
        let mut edges = autoplay::play(&notes, 150.0, 0.0, 0.0, 1);
        // The first pair on one panel: no release, no second press.
        let pair = notes.windows(2).find(|p| p[0].panel == p[1].panel).unwrap();
        let (a, b) = (
            super::super::chart::row_ms(pair[0].row, 150.0),
            super::super::chart::row_ms(pair[1].row, 150.0),
        );
        edges.retain(|e| {
            e.panel != pair[0].panel
                || !((!e.down && e.at > a && e.at < b) || (e.down && (e.at - b).abs() < 1.0))
        });
        let r = report(&judged(&notes, &edges), &edges, None);
        assert_eq!(r.footswitches.merged, [(pair[1].panel, b)]);
    }

    #[test]
    fn a_bounce_is_a_quick_re_press_and_a_ghost() {
        let notes = footswitches();
        let mut edges = autoplay::play(&notes, 150.0, 0.0, 0.0, 1);
        let end = edges.last().unwrap().at + 2000.0;
        for (at, down) in [(0.0, true), (50.0, false), (58.0, true), (90.0, false)] {
            edges.push(Edge {
                at: end + at,
                panel: 4,
                down,
            });
        }
        let r = report(&judged(&notes, &edges), &edges, None);
        assert_eq!(r.quick.len(), 1);
        assert!((r.quick[0].2 - 8.0).abs() < 1e-9);
        assert_eq!(r.ghosts.len(), 2);
    }

    #[test]
    fn a_re_press_pulse_is_neither_a_bounce_nor_a_ghost() {
        let notes = footswitches();
        let mut edges = autoplay::play(&notes, 150.0, 0.0, 0.0, 1);
        let end = edges.last().unwrap().at + 2000.0;
        for (at, down) in [(0.0, true), (50.0, false), (51.0, true), (90.0, false)] {
            edges.push(Edge {
                at: end + at,
                panel: 4,
                down,
            });
        }
        let r = report(&judged(&notes, &edges), &edges, Some(1));
        assert!(r.quick.is_empty());
        assert_eq!(r.repressed, [(4, end + 51.0, true)]);
        // The first press is still one nothing asked for.
        assert_eq!(r.ghosts, [(4, end)]);
    }
}
