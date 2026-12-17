//! A player for the simulator: steps the chart with a chosen lateness and
//! spread.

use super::chart::{Kind, Note, row_ms};
use super::rng::Rng;

/// A panel going down or up, ms from the start of the music.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub at: f64,
    pub panel: u8,
    pub down: bool,
}

/// How long a tap keeps the panel down, ms.
const TAP: f64 = 60.0;

/// The edges for `notes`, in time order: each step `mean` ms late, spread by
/// `sd`. Mines are left alone.
pub fn play(notes: &[Note], bpm: f64, mean: f64, sd: f64, seed: u64) -> Vec<Edge> {
    let mut rng = Rng::new(seed);
    let steps: Vec<(u8, f64, f64)> = notes
        .iter()
        .filter(|n| n.kind != Kind::Mine)
        .map(|n| {
            let down = row_ms(n.row, bpm) + mean + sd * rng.normal();
            let up = match n.kind {
                Kind::Hold { end } => row_ms(end, bpm) + 10.0,
                _ => down + TAP,
            };
            (n.panel, down, up)
        })
        .collect();
    let mut edges = Vec::with_capacity(steps.len() * 2);
    for (i, &(panel, down, up)) in steps.iter().enumerate() {
        // Off the panel before it is stepped on again.
        let up = steps[i + 1..]
            .iter()
            .find(|s| s.0 == panel)
            .map_or(up, |next| up.min(next.1 - 5.0));
        edges.push(Edge {
            at: down,
            panel,
            down: true,
        });
        edges.push(Edge {
            at: up.max(down),
            panel,
            down: false,
        });
    }
    edges.sort_by(|a, b| a.at.total_cmp(&b.at));
    edges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::beats::stats;
    use crate::tester::chart::Lanes;
    use crate::tester::judge::{Grade, Judge, Windows};
    use crate::tester::patterns::{Pattern, Spec, generate};

    #[test]
    fn its_lateness_and_spread_come_back_from_the_judge() {
        for (pattern, name) in Pattern::ALL {
            let notes = generate(&Spec {
                pattern,
                lanes: Lanes::Four,
                per_beat: 2,
                measures: 32,
                run: 3,
                gallop_every: 48,
                gallop_gap: 12,
                gallop_side: Default::default(),
                gallop_shift: 0,
                holds: true,
                mines: true,
                seed: 3,
            });
            let mut judge = Judge::new(&notes, 150.0, Windows::default());
            for e in play(&notes, 150.0, 10.0, 5.0, 4) {
                if e.down {
                    judge.press(e.panel, e.at);
                } else {
                    judge.release(e.panel, e.at);
                }
            }
            judge.advance(judge.end() + 1000.0);
            let s = stats(judge.offsets());
            assert!(judge.finished(), "{name}");
            assert!((s.mean - 10.0).abs() < 1.0, "{name} mean {}", s.mean);
            assert!((s.sd - 5.0).abs() < 1.0, "{name} sd {}", s.sd);
            assert_eq!(judge.counts[Grade::Miss as usize], 0, "{name}");
            assert_eq!(
                (judge.strays.len(), judge.mines_hit, judge.holds_dropped),
                (0, 0, 0),
                "{name}"
            );
        }
    }
}
