//! Judging a chart against presses and releases, after DeadSync's rules
//! (`deadsync-rules` `timing.rs`, `note.rs`, `combo.rs`, and the closest-note
//! search in `deadsync-gameplay` `mines.rs`; GPL-3.0, commit `bacdc3e37`).
//!
//! Times are ms from the start of the music, with the global offset already
//! taken off. Feed it in time order.

use serde::{Deserialize, Serialize};

use super::chart::{Kind, Note, row_ms};

/// ITG's 1.5 ms added to every window.
const ADD: f64 = 1.5;
const MINE_WINDOW: f64 = 70.0 + ADD;
/// How long a hold lasts off the panel.
const HOLD_WINDOW: f64 = 320.0 + ADD;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Preset {
    Itg,
    #[default]
    FaPlus15,
    FaPlus10,
    Custom,
}

impl Preset {
    pub const ALL: [(Preset, &str); 4] = [
        (Preset::Itg, "ITG"),
        (Preset::FaPlus15, "FA+ 15 ms"),
        (Preset::FaPlus10, "FA+ 10 ms"),
        (Preset::Custom, "Custom"),
    ];
}

/// The tap windows, ms either side, narrowest first.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Windows {
    /// The inner Fantastic window of FA+.
    pub fa_plus: Option<f64>,
    /// Fantastic, Excellent, Great, Decent, Way off.
    pub tap: [f64; 5],
}

impl Windows {
    pub fn of(preset: Preset, custom: Windows) -> Self {
        let tap = [21.5, 43.0, 102.0, 135.0, 180.0].map(|w| w + ADD);
        let fa_plus = match preset {
            Preset::Itg => None,
            Preset::FaPlus15 => Some(13.5 + ADD),
            Preset::FaPlus10 => Some(8.5 + ADD),
            Preset::Custom => return custom,
        };
        Self { fa_plus, tap }
    }

    pub fn widest(&self) -> f64 {
        self.tap.iter().copied().fold(0.0, f64::max)
    }

    pub fn grade(&self, offset: f64) -> Option<Grade> {
        let abs = offset.abs();
        if self.fa_plus.is_some_and(|w| abs <= w) {
            return Some(Grade::FantasticPlus);
        }
        let grades = [
            Grade::Fantastic,
            Grade::Excellent,
            Grade::Great,
            Grade::Decent,
            Grade::WayOff,
        ];
        grades
            .into_iter()
            .zip(self.tap)
            .find(|&(_, w)| abs <= w)
            .map(|(g, _)| g)
    }
}

impl Default for Windows {
    fn default() -> Self {
        Windows::of(
            Preset::FaPlus15,
            Windows {
                fa_plus: None,
                tap: [0.0; 5],
            },
        )
    }
}

/// Best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Grade {
    FantasticPlus,
    Fantastic,
    Excellent,
    Great,
    Decent,
    WayOff,
    Miss,
}

impl Grade {
    pub const ALL: [(Grade, &str); 7] = [
        (Grade::FantasticPlus, "Fantastic+"),
        (Grade::Fantastic, "Fantastic"),
        (Grade::Excellent, "Excellent"),
        (Grade::Great, "Great"),
        (Grade::Decent, "Decent"),
        (Grade::WayOff, "Way off"),
        (Grade::Miss, "Miss"),
    ];
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Pending,
    /// A tap or a hold's head: the grade and, unless missed, ms late.
    Judged(Grade, Option<f64>),
    MineHit,
    MineAvoided,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HoldState {
    /// Not started, or not a hold.
    None,
    Active {
        life: f64,
    },
    Held,
    Dropped,
}

#[derive(Clone, Copy, Debug)]
pub struct Judged {
    pub note: Note,
    /// When it is due, ms.
    pub at: f64,
    pub state: State,
    pub hold: HoldState,
}

/// What just happened, for showing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Latest {
    pub grade: Grade,
    pub offset: Option<f64>,
    /// Which row judgement this is, so the same one twice still flashes.
    pub serial: u32,
}

#[derive(Clone)]
pub struct Judge {
    pub windows: Windows,
    pub notes: Vec<Judged>,
    bpm: f64,
    /// Rows judged, by grade.
    pub counts: [u32; 7],
    pub combo: u32,
    pub max_combo: u32,
    pub holds_held: u32,
    pub holds_dropped: u32,
    pub mines_hit: u32,
    /// Presses that hit nothing: (panel, ms).
    pub strays: Vec<(u8, f64)>,
    pub latest: Option<Latest>,
    /// A bit per panel held down.
    pub held: u16,
    now: f64,
    /// Notes before this are finished with.
    done: usize,
}

impl Judge {
    /// `notes` in row order.
    pub fn new(notes: &[Note], bpm: f64, windows: Windows) -> Self {
        Self {
            windows,
            notes: notes
                .iter()
                .map(|&note| Judged {
                    note,
                    at: row_ms(note.row, bpm),
                    state: State::Pending,
                    hold: HoldState::None,
                })
                .collect(),
            bpm,
            counts: [0; 7],
            combo: 0,
            max_combo: 0,
            holds_held: 0,
            holds_dropped: 0,
            mines_hit: 0,
            strays: Vec::new(),
            latest: None,
            held: 0,
            now: f64::MIN,
            done: 0,
        }
    }

    /// Every note is judged and every hold over.
    pub fn finished(&self) -> bool {
        self.done == self.notes.len()
    }

    /// When the last note or hold ends, ms.
    pub fn end(&self) -> f64 {
        self.notes
            .iter()
            .map(|n| match n.note.kind {
                Kind::Hold { end } => row_ms(end, self.bpm),
                _ => n.at,
            })
            .fold(0.0, f64::max)
    }

    /// The offsets of every note hit, ms.
    pub fn offsets(&self) -> impl Iterator<Item = f64> + Clone {
        self.notes.iter().filter_map(|n| match n.state {
            State::Judged(_, offset) => offset,
            _ => None,
        })
    }

    pub fn press(&mut self, panel: u8, at: f64) {
        self.advance(at);
        let bit = 1 << panel;
        if self.held & bit != 0 {
            return;
        }
        self.held |= bit;
        let widest = self.windows.widest();
        // The nearest note on this panel still waiting, the later on a tie.
        let mut best: Option<(usize, f64)> = None;
        for (i, n) in self.notes.iter().enumerate().skip(self.done) {
            if n.at > at + widest {
                break;
            }
            if n.note.panel != panel || n.state != State::Pending {
                continue;
            }
            let off = at - n.at;
            if best.is_none_or(|(_, b)| off.abs() <= b.abs()) {
                best = Some((i, off));
            }
        }
        let Some((i, off)) = best else {
            self.strays.push((panel, at));
            return;
        };
        if self.notes[i].note.kind == Kind::Mine {
            if off.abs() <= MINE_WINDOW {
                self.hit_mine(i);
            }
            return;
        }
        let Some(grade) = self.windows.grade(off) else {
            self.strays.push((panel, at));
            return;
        };
        let n = &mut self.notes[i];
        n.state = State::Judged(grade, Some(off));
        if matches!(n.note.kind, Kind::Hold { .. }) {
            n.hold = HoldState::Active { life: 1.0 };
        }
        self.judge_row(i);
    }

    pub fn release(&mut self, panel: u8, at: f64) {
        self.advance(at);
        self.held &= !(1 << panel);
    }

    /// Everything that happens by `to` with the panels as they are.
    pub fn advance(&mut self, to: f64) {
        if to <= self.now {
            return;
        }
        let elapsed = to - self.now;
        let was = self.now;
        self.now = to;
        let widest = self.windows.widest();
        for i in self.done..self.notes.len() {
            let n = self.notes[i];
            // Nothing later can have happened.
            if n.at > to + MINE_WINDOW {
                break;
            }
            let held = self.held & (1 << n.note.panel) != 0;
            match n.note.kind {
                Kind::Mine if n.state == State::Pending => {
                    if held && n.at <= to && n.at > was {
                        self.hit_mine(i);
                    } else if n.at + MINE_WINDOW < to {
                        self.notes[i].state = State::MineAvoided;
                    }
                }
                _ if n.state == State::Pending && n.at + widest < to => {
                    self.notes[i].state = State::Judged(Grade::Miss, None);
                    if matches!(n.note.kind, Kind::Hold { .. }) {
                        self.notes[i].hold = HoldState::Dropped;
                        self.holds_dropped += 1;
                    }
                    self.judge_row(i);
                }
                Kind::Hold { end } => {
                    let HoldState::Active { life } = n.hold else {
                        continue;
                    };
                    let end = row_ms(end, self.bpm);
                    let off = if held {
                        0.0
                    } else {
                        // Only the time since the last look, up to the end.
                        (end.min(to) - was.max(n.at)).clamp(0.0, elapsed)
                    };
                    let life = if held { 1.0 } else { life - off / HOLD_WINDOW };
                    self.notes[i].hold = if life <= 0.0 {
                        self.holds_dropped += 1;
                        HoldState::Dropped
                    } else if to >= end {
                        self.holds_held += 1;
                        HoldState::Held
                    } else {
                        HoldState::Active { life }
                    };
                }
                _ => {}
            }
        }
        while self.done < self.notes.len() {
            let n = &self.notes[self.done];
            if n.state == State::Pending || matches!(n.hold, HoldState::Active { .. }) {
                break;
            }
            self.done += 1;
        }
    }

    fn hit_mine(&mut self, i: usize) {
        self.notes[i].state = State::MineHit;
        self.mines_hit += 1;
    }

    /// Once every note on `i`'s row is judged, counts the row by its worst
    /// grade. A jump adds two to the combo, as in dance.
    fn judge_row(&mut self, i: usize) {
        let row = self.notes[i].note.row;
        let mut worst: Option<(Grade, Option<f64>)> = None;
        let mut size = 0;
        for n in self.notes.iter().filter(|n| n.note.row == row) {
            if n.note.kind == Kind::Mine {
                continue;
            }
            let State::Judged(grade, offset) = n.state else {
                return;
            };
            size += 1;
            if worst.is_none_or(|(w, _)| grade >= w) {
                worst = Some((grade, offset));
            }
        }
        let Some((grade, offset)) = worst else {
            return;
        };
        self.counts[grade as usize] += 1;
        if grade <= Grade::Great {
            self.combo += size;
            self.max_combo = self.max_combo.max(self.combo);
        } else {
            self.combo = 0;
        }
        self.latest = Some(Latest {
            grade,
            offset,
            serial: self.counts.iter().sum(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::chart::{D, L};

    fn note(row: u32, panel: u8, kind: Kind) -> Note {
        Note {
            row,
            panel,
            kind,
            foot: None,
        }
    }

    /// At 120 BPM a beat is 500 ms.
    fn judge(notes: &[Note]) -> Judge {
        Judge::new(notes, 120.0, Windows::default())
    }

    #[test]
    fn grades_by_the_windows() {
        let w = Windows::default();
        for (off, grade) in [
            (0.0, Some(Grade::FantasticPlus)),
            (-15.0, Some(Grade::FantasticPlus)),
            (15.1, Some(Grade::Fantastic)),
            (23.0, Some(Grade::Fantastic)),
            (-23.1, Some(Grade::Excellent)),
            (103.5, Some(Grade::Great)),
            (181.5, Some(Grade::WayOff)),
            (181.6, None),
        ] {
            assert_eq!(w.grade(off), grade, "{off}");
        }
    }

    #[test]
    fn a_jump_counts_once_by_its_worse_foot_and_adds_two_to_the_combo() {
        let mut j = judge(&[note(48, L, Kind::Tap), note(48, D, Kind::Tap)]);
        j.press(L, 500.0);
        assert_eq!(j.latest, None);
        j.press(D, 530.0);
        assert_eq!(j.counts[Grade::Excellent as usize], 1);
        assert_eq!((j.combo, j.strays.len()), (2, 0));
        j.advance(600.0);
        assert!(j.finished());
    }

    #[test]
    fn a_note_not_stepped_on_is_missed_and_breaks_the_combo() {
        let mut j = judge(&[note(48, L, Kind::Tap), note(96, L, Kind::Tap)]);
        j.press(L, 500.0);
        j.release(L, 550.0);
        j.advance(1181.0);
        assert!(!j.finished());
        j.advance(1182.0);
        assert_eq!(j.counts[Grade::Miss as usize], 1);
        assert_eq!((j.combo, j.max_combo), (0, 1));
        assert!(j.finished());
    }

    #[test]
    fn a_press_takes_the_nearest_note_and_a_second_one_is_a_stray() {
        let mut j = judge(&[note(48, L, Kind::Tap), note(60, L, Kind::Tap)]);
        // Notes at 500 and 625: nearer the second.
        j.press(L, 580.0);
        assert!(matches!(j.notes[1].state, State::Judged(..)));
        assert_eq!(j.notes[0].state, State::Pending);
        j.release(L, 590.0);
        j.press(L, 1500.0);
        assert_eq!(j.strays, [(L, 1500.0)]);
    }

    #[test]
    fn a_hold_survives_a_short_lift_and_drops_on_a_long_one() {
        let hold = [note(48, L, Kind::Hold { end: 192 })];
        let mut j = judge(&hold);
        j.press(L, 500.0);
        j.release(L, 800.0);
        j.press(L, 1100.0);
        j.advance(2000.0);
        assert_eq!((j.holds_held, j.holds_dropped), (1, 0));

        let mut j = judge(&hold);
        j.press(L, 500.0);
        j.release(L, 800.0);
        j.advance(1121.0);
        assert_eq!(j.holds_dropped, 0);
        j.advance(1123.0);
        assert_eq!((j.holds_held, j.holds_dropped), (0, 1));

        // Let go just before the end: still held.
        let mut j = judge(&hold);
        j.press(L, 500.0);
        j.release(L, 1900.0);
        j.advance(3000.0);
        assert_eq!(j.holds_held, 1);
    }

    #[test]
    fn a_mine_is_hit_by_a_press_near_it_or_a_foot_left_on_it() {
        let mine = [note(96, L, Kind::Mine)];
        let mut j = judge(&mine);
        j.press(L, 1060.0);
        assert_eq!(j.mines_hit, 1);

        let mut j = judge(&mine);
        j.press(L, 100.0);
        j.advance(990.0);
        j.advance(1010.0);
        assert_eq!(j.mines_hit, 1);

        let mut j = judge(&mine);
        j.press(L, 100.0);
        j.release(L, 900.0);
        j.advance(2000.0);
        assert_eq!((j.mines_hit, j.notes[0].state), (0, State::MineAvoided));
    }
}
