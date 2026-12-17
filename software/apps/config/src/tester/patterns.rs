//! Seeded chart generators. Each note says which foot it expects.

use serde::{Deserialize, Serialize};

use super::chart::{
    C, D, DL, DR, Foot, Kind, L, Lanes, Note, R, ROWS_PER_BEAT, U, UL, UR, position,
};
use super::rng::Rng;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Pattern {
    #[default]
    Stream,
    Jacks,
    Footswitch,
    Jumps,
    Brackets,
    Gallops,
    Crossovers,
    Candles,
    Trills,
}

impl Pattern {
    pub const ALL: [(Pattern, &str); 9] = [
        (Pattern::Stream, "Stream"),
        (Pattern::Jacks, "Jacks"),
        (Pattern::Footswitch, "Footswitches"),
        (Pattern::Jumps, "Jumps"),
        (Pattern::Brackets, "Brackets"),
        (Pattern::Gallops, "Gallops"),
        (Pattern::Crossovers, "Crossovers"),
        (Pattern::Candles, "Candles"),
        (Pattern::Trills, "Trills"),
    ];
}

/// Where a gallop's extra step goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Side {
    /// Following the beat.
    #[default]
    After,
    /// Leading into the beat.
    Before,
    /// One gallop each way, starting after.
    Alternating,
}

impl Side {
    pub const ALL: [(Side, &str); 3] = [
        (Side::After, "after the beat"),
        (Side::Before, "before the beat"),
        (Side::Alternating, "alternating"),
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub pattern: Pattern,
    pub lanes: Lanes,
    /// Steps per beat: 1, 2, 3, 4 or 6. Gallops have their own.
    pub per_beat: u32,
    pub measures: u32,
    /// Arrows in a row: a jack's, a footswitch's or a trill's.
    pub run: u32,
    /// Rows from one gallop to the next.
    pub gallop_every: u32,
    /// Rows between a gallop's two steps.
    pub gallop_gap: u32,
    pub gallop_side: Side,
    /// Rows the extra step is moved off its note: less than zero is early.
    pub gallop_shift: i32,
    pub holds: bool,
    pub mines: bool,
    pub seed: u64,
}

/// Beats before the first note.
pub const COUNT_IN_BEATS: u32 = 4;

const FEET: [Foot; 2] = [Foot::Left, Foot::Right];

/// Where `foot` may go without crossing.
fn home(lanes: Lanes, foot: Foot) -> &'static [u8] {
    match (lanes, foot) {
        (Lanes::Four, Foot::Left) => &[L, D, U],
        (Lanes::Four, Foot::Right) => &[R, D, U],
        (Lanes::Five, Foot::Left) => &[L, D, U, C],
        (Lanes::Five, Foot::Right) => &[R, D, U, C],
        (Lanes::Nine, Foot::Left) => &[L, D, U, C, UL, DL],
        (Lanes::Nine, Foot::Right) => &[R, D, U, C, UR, DR],
    }
}

/// One step: up to two panels, each with its foot.
type Step = Vec<(u8, Foot)>;

/// Where each foot is.
struct Feet([u8; 2]);

impl Feet {
    fn at(&self, foot: Foot) -> u8 {
        self.0[foot as usize]
    }

    fn set(&mut self, foot: Foot, panel: u8) {
        self.0[foot as usize] = panel;
    }

    /// A move for `foot`: not where either foot is, not past the other, and
    /// not from one end of it to the other, which would be a spin.
    fn step(&mut self, rng: &mut Rng, lanes: Lanes, foot: Foot) -> u8 {
        let other = self.at(foot.other());
        let was = self.at(foot);
        let open: Vec<u8> = home(lanes, foot)
            .iter()
            .copied()
            .filter(|&p| p != was && p != other)
            .filter(|&p| match foot {
                Foot::Left => position(p).0 <= position(other).0,
                Foot::Right => position(p).0 >= position(other).0,
            })
            .filter(|&p| !passes(was, p, other))
            .collect();
        let panel = if open.is_empty() {
            was
        } else {
            rng.pick(&open)
        };
        self.set(foot, panel);
        panel
    }
}

/// Whether a foot going `from` one panel `to` another goes from one side of the
/// `other` foot to the far side while directly in line with it.
fn passes(from: u8, to: u8, other: u8) -> bool {
    let (x, y) = position(other);
    let ((from_x, from_y), (to_x, to_y)) = (position(from), position(to));
    from_x == x && to_x == x && (from_y - y).signum() * (to_y - y).signum() < 0
}

/// The arrow on `foot`'s own side.
fn side(foot: Foot) -> u8 {
    match foot {
        Foot::Left => L,
        Foot::Right => R,
    }
}

/// The two panels a foot can bracket.
fn brackets(lanes: Lanes, foot: Foot) -> Vec<[u8; 2]> {
    let s = side(foot);
    let mut out = vec![[s, U], [s, D]];
    if lanes != Lanes::Four {
        out.extend([[C, s], [C, U], [C, D]]);
    }
    out
}

/// Brackets on alternating feet, with a single step now and then. A foot never
/// takes a panel the other is on.
fn bracket_steps(lanes: Lanes, rng: &mut Rng, count: usize) -> Vec<Step> {
    let mut at = [vec![L], vec![R]];
    let mut foot = rng.pick(&FEET);
    let mut out: Vec<Step> = Vec::with_capacity(count);
    while out.len() < count {
        let other = &at[foot.other() as usize];
        // Without the single steps, four arrows allow only one pair each.
        let panels: Vec<u8> = if rng.chance(0.25) {
            let open: Vec<u8> = home(lanes, foot)
                .iter()
                .copied()
                .filter(|p| !other.contains(p))
                .collect();
            vec![rng.pick(&open)]
        } else {
            let open: Vec<[u8; 2]> = brackets(lanes, foot)
                .into_iter()
                .filter(|pair| pair.iter().all(|p| !other.contains(p)))
                .collect();
            // The other foot can leave no pair free.
            if open.is_empty() {
                vec![side(foot)]
            } else {
                rng.pick(&open).to_vec()
            }
        };
        out.push(panels.iter().map(|&p| (p, foot)).collect());
        at[foot as usize] = panels;
        foot = foot.other();
    }
    out
}

/// `count` steps of a pattern that goes one step after another. The feet
/// alternate, except within a jack.
fn steps(spec: &Spec, rng: &mut Rng, count: usize) -> Vec<Step> {
    if spec.pattern == Pattern::Brackets {
        return bracket_steps(spec.lanes, rng, count);
    }
    let run = spec.run.clamp(2, 32);
    let mut feet = Feet([L, R]);
    // The foot the next step is for.
    let mut foot = rng.pick(&FEET);
    let mut out: Vec<Step> = Vec::with_capacity(count + 40);
    while out.len() < count {
        let mut one = |panel: u8, foot: &mut Foot| {
            out.push(vec![(panel, *foot)]);
            *foot = foot.other();
        };
        match spec.pattern {
            Pattern::Stream | Pattern::Gallops => {
                let panel = feet.step(rng, spec.lanes, foot);
                one(panel, &mut foot);
            }
            Pattern::Jacks => {
                let panel = feet.step(rng, spec.lanes, foot);
                out.extend((0..run).map(|_| vec![(panel, foot)]));
                foot = foot.other();
            }
            Pattern::Trills => {
                let a = feet.step(rng, spec.lanes, foot);
                let b = feet.step(rng, spec.lanes, foot.other());
                for n in 0..run {
                    one(if n % 2 == 0 { a } else { b }, &mut foot);
                }
            }
            Pattern::Jumps => {
                let a = feet.step(rng, spec.lanes, foot);
                let b = feet.step(rng, spec.lanes, foot.other());
                out.push(vec![(a, foot), (b, foot.other())]);
                foot = foot.other();
            }
            Pattern::Footswitch => {
                let panels: &[u8] = if spec.lanes == Lanes::Four {
                    &[D, U]
                } else {
                    &[D, U, C]
                };
                let switch = rng.pick(panels);
                one(side(foot), &mut foot);
                for _ in 0..run {
                    one(switch, &mut foot);
                }
                one(side(foot), &mut foot);
            }
            Pattern::Crossovers => {
                // This foot goes across and back. The other stays on one arrow
                // until it has: moving it would turn the crossover into a spin.
                let still = rng.pick(&[D, U]);
                let across = side(foot.other());
                one(side(foot), &mut foot);
                one(still, &mut foot);
                one(across, &mut foot);
                one(still, &mut foot);
                // Back now and then, so the other foot crosses next.
                if rng.chance(0.5) {
                    one(side(foot), &mut foot);
                }
            }
            Pattern::Candles => {
                // This foot goes from one end to the other.
                let still = side(foot.other());
                let first = rng.pick(&[D, U]);
                let second = if first == D { U } else { D };
                one(first, &mut foot);
                one(still, &mut foot);
                one(second, &mut foot);
                one(still, &mut foot);
                // One more step now and then, and the other foot candles next.
                if rng.chance(0.5) {
                    one(side(foot), &mut foot);
                }
            }
            Pattern::Brackets => unreachable!("made above"),
        }
    }
    out.truncate(count);
    out
}

/// The chart `spec` describes, in row order.
pub fn generate(spec: &Spec) -> Vec<Note> {
    let mut rng = Rng::new(spec.seed);
    let beats = spec.measures * 4;
    let first = COUNT_IN_BEATS * ROWS_PER_BEAT;
    let step = ROWS_PER_BEAT / spec.per_beat.clamp(1, 6);
    let rows: Vec<u32> = if spec.pattern == Pattern::Gallops {
        // Two steps close together, then a rest. One of them is on the beat.
        let every = spec.gallop_every.max(ROWS_PER_BEAT / 2);
        let mut rows: Vec<u32> = (0..beats * ROWS_PER_BEAT)
            .step_by(every as usize)
            .enumerate()
            .flat_map(|(n, r)| {
                let on = first + r;
                let before = match spec.gallop_side {
                    Side::After => false,
                    Side::Before => true,
                    Side::Alternating => n % 2 == 1,
                };
                // A shift is in time, so it widens the gap on one side of the
                // beat and narrows it on the other.
                let shift = if before {
                    -spec.gallop_shift
                } else {
                    spec.gallop_shift
                };
                let gap = spec
                    .gallop_gap
                    .saturating_add_signed(shift)
                    .clamp(1, every - 1);
                if before {
                    [on - gap, on]
                } else {
                    [on, on + gap]
                }
            })
            .collect();
        // Alternating, neighbouring gallops can meet or pass each other.
        rows.sort_unstable();
        rows.dedup();
        rows
    } else {
        (0..beats * ROWS_PER_BEAT / step)
            .map(|n| first + n * step)
            .collect()
    };
    let mut notes: Vec<Note> = rows
        .iter()
        .zip(steps(spec, &mut rng, rows.len()))
        .flat_map(|(&row, step)| {
            step.into_iter().map(move |(panel, foot)| Note {
                row,
                panel,
                kind: Kind::Tap,
                foot: Some(foot),
            })
        })
        .collect();
    if spec.holds {
        add_holds(&mut notes, &mut rng);
    }
    if spec.mines {
        add_mines(&mut notes, &mut rng, spec.lanes);
    }
    notes.sort_by_key(|n| (n.row, n.panel));
    notes
}

/// The shortest hold, and the time left before the foot's next step, rows.
const HOLD_GAP: u32 = 12;

/// Turns some taps into holds that end before their foot or panel is next used.
fn add_holds(notes: &mut [Note], rng: &mut Rng) {
    for i in 0..notes.len() {
        let note = notes[i];
        let next = notes[i + 1..]
            .iter()
            .find(|n| n.row > note.row && (n.foot == note.foot || n.panel == note.panel));
        let Some(next) = next else {
            continue;
        };
        let length =
            (next.row - note.row - HOLD_GAP.min(next.row - note.row)).min(ROWS_PER_BEAT * 2);
        if length >= HOLD_GAP && rng.chance(0.2) {
            notes[i].kind = Kind::Hold {
                end: note.row + length,
            };
        }
    }
}

/// Puts some mines half way between steps, away from both feet and from every
/// note within half a beat.
fn add_mines(notes: &mut Vec<Note>, rng: &mut Rng, lanes: Lanes) {
    let mut rows: Vec<u32> = notes.iter().map(|n| n.row).collect();
    rows.dedup();
    let mut mines = Vec::new();
    let mut feet = [L, R];
    let mut next = 0;
    for pair in rows.windows(2) {
        let row = pair[0] + (pair[1] - pair[0]) / 2;
        while next < notes.len() && notes[next].row < row {
            if let Some(foot) = notes[next].foot {
                feet[foot as usize] = notes[next].panel;
            }
            next += 1;
        }
        if !rng.chance(0.1) {
            continue;
        }
        let near = |n: &Note| {
            let end = match n.kind {
                Kind::Hold { end } => end,
                _ => n.row,
            };
            n.row <= row + ROWS_PER_BEAT / 2 && end + ROWS_PER_BEAT / 2 >= row
        };
        let open: Vec<u8> = lanes
            .panels()
            .iter()
            .copied()
            .filter(|p| !feet.contains(p))
            .filter(|&p| !notes.iter().any(|n| n.panel == p && near(n)))
            .collect();
        if !open.is_empty() {
            mines.push(Note {
                row,
                panel: rng.pick(&open),
                kind: Kind::Mine,
                foot: None,
            });
        }
    }
    notes.extend(mines);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(pattern: Pattern, lanes: Lanes, seed: u64) -> Spec {
        Spec {
            pattern,
            lanes,
            per_beat: 4,
            measures: 16,
            run: match pattern {
                Pattern::Jacks => 4,
                Pattern::Trills => 8,
                _ => 2,
            },
            gallop_every: 48,
            gallop_gap: 12,
            gallop_side: Default::default(),
            gallop_shift: 0,
            holds: false,
            mines: false,
            seed,
        }
    }

    #[test]
    fn a_seed_reproduces_its_chart() {
        let mut s = spec(Pattern::Stream, Lanes::Nine, 7);
        (s.holds, s.mines) = (true, true);
        assert_eq!(generate(&s), generate(&s));
        assert_ne!(generate(&s), generate(&Spec { seed: 8, ..s }));
    }

    #[test]
    fn streams_alternate_feet_and_never_cross_or_repeat() {
        for (lanes, _) in Lanes::ALL {
            for seed in 0..50 {
                let notes = generate(&spec(Pattern::Stream, lanes, seed));
                assert_eq!(notes.len(), 256);
                let mut at = [L, R];
                let mut last = None;
                for n in &notes {
                    let foot = n.foot.unwrap();
                    assert_ne!(last.replace(foot), Some(foot), "{lanes:?} {seed}");
                    assert_ne!(at[foot as usize], n.panel, "jack {lanes:?} {seed}");
                    at[foot as usize] = n.panel;
                    assert_ne!(at[0], at[1], "footswitch {lanes:?} {seed}");
                    assert!(
                        position(at[0]).0 <= position(at[1]).0,
                        "crossed {lanes:?} {seed}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_pattern_stays_on_its_lanes_and_uses_each_panel_once_a_row() {
        for (pattern, name) in Pattern::ALL {
            for (lanes, _) in Lanes::ALL {
                for seed in 0..20 {
                    let mut s = spec(pattern, lanes, seed);
                    (s.holds, s.mines) = (true, true);
                    let notes = generate(&s);
                    assert!(notes.len() >= 128, "{name}");
                    for pair in notes.windows(2) {
                        assert!(
                            (pair[0].row, pair[0].panel) < (pair[1].row, pair[1].panel),
                            "{name} {seed}"
                        );
                    }
                    assert!(notes.iter().all(|n| lanes.panels().contains(&n.panel)));
                }
            }
        }
    }

    /// Feet alternate, and are never turned around: neither past each other
    /// (crossovers aside) nor from one end to the other in one step.
    #[test]
    fn no_double_steps_or_spins() {
        for (pattern, name) in Pattern::ALL {
            // Jacks double step on purpose, and both feet jump at once.
            if matches!(pattern, Pattern::Jacks | Pattern::Jumps) {
                continue;
            }
            for (lanes, _) in Lanes::ALL {
                for seed in 0..50 {
                    for run in [2, 3, 5] {
                        let notes = generate(&Spec {
                            run,
                            ..spec(pattern, lanes, seed)
                        });
                        let rows: Vec<&[Note]> = notes.chunk_by(|a, b| a.row == b.row).collect();
                        for pair in rows.windows(2) {
                            assert_ne!(pair[0][0].foot, pair[1][0].foot, "{name} {seed}");
                        }
                        // A bracketing foot covers two panels, checked below.
                        if pattern == Pattern::Brackets {
                            continue;
                        }
                        let mut at = [L, R];
                        for n in &notes {
                            let foot = n.foot.unwrap() as usize;
                            let other = at[1 - foot];
                            // A footswitch passes the panel to the other foot.
                            if pattern != Pattern::Footswitch {
                                assert!(!passes(at[foot], n.panel, other), "{name} {seed}");
                            }
                            at[foot] = n.panel;
                            if pattern != Pattern::Crossovers {
                                let (l, r) = (position(at[0]).0, position(at[1]).0);
                                assert!(l <= r, "crossed: {name} {lanes:?} {seed}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_crossed_foot_comes_back_before_the_other_moves() {
        for seed in 0..50 {
            let notes = generate(&spec(Pattern::Crossovers, Lanes::Four, seed));
            let mut crossings = 0;
            for w in notes.windows(4) {
                let far = side(w[1].foot.unwrap().other());
                if w[1].panel == far {
                    crossings += 1;
                    // Still, across, still, back.
                    assert!([D, U].contains(&w[0].panel), "{seed}");
                    assert_eq!(w[2].panel, w[0].panel, "{seed}");
                    assert_eq!(w[3].panel, side(w[1].foot.unwrap()), "{seed}");
                }
            }
            assert!(crossings > 20, "{seed}");
        }
    }

    #[test]
    fn brackets_take_two_free_panels_and_the_centre_when_there_is_one() {
        for (lanes, _) in Lanes::ALL {
            let notes = generate(&spec(Pattern::Brackets, lanes, 2));
            let rows: Vec<&[Note]> = notes.chunk_by(|a, b| a.row == b.row).collect();
            for pair in rows.windows(2) {
                assert!(
                    pair[1]
                        .iter()
                        .all(|n| pair[0].iter().all(|m| m.panel != n.panel)),
                    "{lanes:?}"
                );
            }
            assert!(rows.iter().filter(|r| r.len() == 2).count() > rows.len() / 2);
            let centred = rows.iter().any(|r| r.iter().any(|n| n.panel == C));
            assert_eq!(centred, lanes != Lanes::Four);
        }
    }

    #[test]
    fn gallops_come_as_far_apart_as_asked() {
        let notes = generate(&Spec {
            gallop_every: 96,
            ..spec(Pattern::Gallops, Lanes::Four, 1)
        });
        let rows: Vec<u32> = notes.iter().take(4).map(|n| n.row - 192).collect();
        assert_eq!(rows, [0, 12, 96, 108]);
    }

    #[test]
    fn a_swung_gallop_moves_the_extra_step_early_or_late() {
        // A 16th is 12 rows and a 64th is 3.
        for (side, shift, expected) in [
            (Side::After, -3, [0, 9]),
            (Side::After, 3, [0, 15]),
            (Side::Before, -3, [-15, 0]),
            (Side::Before, 3, [-9, 0]),
        ] {
            let notes = generate(&Spec {
                gallop_side: side,
                gallop_shift: shift,
                ..spec(Pattern::Gallops, Lanes::Four, 1)
            });
            let rows: Vec<i32> = notes.iter().take(2).map(|n| n.row as i32 - 192).collect();
            assert_eq!(rows, expected, "{side:?} {shift}");
        }
    }

    #[test]
    fn alternating_gallops_that_meet_share_the_step() {
        // Half a beat apart: the second leads in on the first one's last step.
        let notes = generate(&Spec {
            gallop_side: Side::Alternating,
            gallop_every: 24,
            ..spec(Pattern::Gallops, Lanes::Four, 1)
        });
        let rows: Vec<u32> = notes.iter().take(4).map(|n| n.row - 192).collect();
        assert_eq!(rows, [0, 12, 24, 48]);
    }

    #[test]
    fn a_gallop_takes_its_gap_and_either_side_of_the_beat() {
        // A 64th is 3 rows.
        for (side, expected) in [
            (Side::After, [0, 3, 48, 51]),
            (Side::Before, [-3, 0, 45, 48]),
            (Side::Alternating, [0, 3, 45, 48]),
        ] {
            let notes = generate(&Spec {
                gallop_gap: 3,
                gallop_side: side,
                ..spec(Pattern::Gallops, Lanes::Four, 1)
            });
            let rows: Vec<i32> = notes.iter().take(4).map(|n| n.row as i32 - 192).collect();
            assert_eq!(rows, expected);
        }
    }

    #[test]
    fn jacks_and_footswitches_run_as_long_as_asked() {
        for pattern in [Pattern::Jacks, Pattern::Footswitch] {
            for run in [2, 3, 6] {
                let notes = generate(&Spec {
                    run,
                    ..spec(pattern, Lanes::Four, 1)
                });
                let runs: Vec<usize> = notes
                    .chunk_by(|a, b| a.panel == b.panel)
                    .map(<[Note]>::len)
                    .filter(|&n| n > 1)
                    .collect();
                // The chart may end part way through the last.
                let whole = &runs[..runs.len() - 1];
                assert!(!whole.is_empty());
                assert!(whole.iter().all(|&n| n == run as usize), "{pattern:?}");
            }
        }
    }

    #[test]
    fn holds_end_before_their_panel_is_used_again_and_mines_keep_clear() {
        for seed in 0..20 {
            let mut s = spec(Pattern::Stream, Lanes::Four, seed);
            (s.per_beat, s.holds, s.mines) = (2, true, true);
            let notes = generate(&s);
            assert!(notes.iter().any(|n| matches!(n.kind, Kind::Hold { .. })));
            assert!(notes.iter().any(|n| n.kind == Kind::Mine));
            for (i, n) in notes.iter().enumerate() {
                // The next step on the panel; another mine doesn't matter.
                let later = notes[i + 1..]
                    .iter()
                    .find(|m| m.panel == n.panel && m.kind != Kind::Mine);
                match (n.kind, later) {
                    (Kind::Hold { end }, Some(m)) => assert!(end < m.row, "{seed}"),
                    (Kind::Mine, Some(m)) => assert!(m.row > n.row + 24, "{seed}"),
                    _ => {}
                }
            }
        }
    }
}
