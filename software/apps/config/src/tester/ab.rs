//! An A/B trial: one chart several times over, the pad's config changed and
//! changed back in the gaps between, never saved, and put back at the end.

use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use krakenpad::{Pad, PadConfig};

use super::chart::{Kind, Note, ROWS_PER_BEAT, row_ms};
use super::judge::Judge;

/// Which side each block plays: `true` the changed config.
pub const BLOCKS: [bool; 4] = [false, true, false, true];
/// The least beats without a note between blocks.
const GAP_BEATS: u32 = 8;

#[derive(Clone)]
pub struct Chart {
    pub notes: Vec<Note>,
    /// When to change side: (ms, the changed config).
    pub switches: Vec<(f64, bool)>,
    /// Rows from one block to the next.
    stride: u32,
}

/// `notes` once for every block.
pub fn chart(notes: &[Note], bpm: f64) -> Chart {
    let end = |n: &Note| match n.kind {
        Kind::Hold { end } => end,
        _ => n.row,
    };
    let first = notes.iter().map(|n| n.row).min().unwrap_or(0);
    let last = notes.iter().map(end).max().unwrap_or(0);
    let measure = 4 * ROWS_PER_BEAT;
    let stride = (last - first + GAP_BEATS * ROWS_PER_BEAT).div_ceil(measure) * measure;
    let mut all = Vec::new();
    let mut switches = Vec::new();
    for (k, &changed) in (0u32..).zip(&BLOCKS) {
        let shift = k * stride;
        all.extend(notes.iter().map(|&n| Note {
            row: n.row + shift,
            kind: match n.kind {
                Kind::Hold { end } => Kind::Hold { end: end + shift },
                kind => kind,
            },
            ..n
        }));
        if k > 0 {
            // Half way through the gap.
            let gap_from = last + shift - stride;
            let middle = gap_from + (first + shift - gap_from) / 2;
            switches.push((row_ms(middle, bpm), changed));
        }
    }
    Chart {
        notes: all,
        switches,
        stride,
    }
}

impl Chart {
    /// One side's part of a run.
    pub fn side(&self, judge: &Judge, changed: bool) -> Judge {
        let block = |row: u32| (row / self.stride) as usize;
        let mine = |ms: f64| {
            let after = self.switches.iter().filter(|s| s.0 <= ms).count();
            BLOCKS[after] == changed
        };
        let mut side = judge.clone();
        side.notes
            .retain(|n| BLOCKS.get(block(n.note.row)) == Some(&changed));
        side.strays.retain(|s| mine(s.1));
        side
    }
}

/// Changes a pad between its config and the trial one, off the threads that
/// time the run, and puts the config back when finished or dropped.
pub struct Switcher {
    tx: Option<Sender<bool>>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl Switcher {
    pub fn new(pad: Pad, original: PadConfig, changed: PadConfig) -> Result<Self, String> {
        // Applying marks the master's config unsaved, even back to what it
        // was; saving then clears that, if nothing was unsaved before.
        let save = !pad.info().unsaved_edits;
        let (tx, rx) = channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("a/b".into())
            .spawn(move || {
                let mut failed = None;
                for side in rx {
                    let config = if side { &changed } else { &original };
                    if let Err(e) = pad.apply_config(config) {
                        failed = Some(format!("a config change failed: {e}"));
                    }
                }
                pad.apply_config(&original).map_err(|e| {
                    format!("the pad's config wasn't put back ({e}); replug it to get it back")
                })?;
                if save && let Err(e) = pad.save_config() {
                    failed = Some(format!("the config is back but wasn't saved: {e}"));
                }
                failed.map_or(Ok(()), Err)
            })
            .map_err(|e| format!("can't start the A/B thread: {e}"))?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    pub fn sender(&self) -> Sender<bool> {
        self.tx.clone().expect("present until finished")
    }

    /// Puts the config back. Every [`Switcher::sender`] must be gone.
    pub fn finish(&mut self) -> Result<(), String> {
        self.tx = None;
        match self.thread.take() {
            Some(t) => t
                .join()
                .unwrap_or_else(|_| Err("the A/B thread stopped".into())),
            None => Ok(()),
        }
    }
}

impl Drop for Switcher {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            eprintln!("A/B: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::autoplay;
    use crate::tester::chart::Lanes;
    use crate::tester::judge::Windows;
    use crate::tester::patterns::{Pattern, Spec, generate};

    #[test]
    fn the_blocks_are_the_chart_again_with_the_changes_in_the_gaps() {
        let notes = generate(&Spec {
            pattern: Pattern::Footswitch,
            lanes: Lanes::Four,
            per_beat: 2,
            measures: 4,
            run: 2,
            gallop_every: 48,
            gallop_gap: 12,
            gallop_side: Default::default(),
            gallop_shift: 0,
            holds: true,
            mines: true,
            seed: 3,
        });
        let c = chart(&notes, 150.0);
        assert_eq!(c.notes.len(), notes.len() * 4);
        assert_eq!(c.switches.len(), 3);
        for &(at, _) in &c.switches {
            let near = c
                .notes
                .iter()
                .map(|n| (row_ms(n.row, 150.0) - at).abs())
                .fold(f64::MAX, f64::min);
            // Over three beats from any note.
            assert!(near > 1200.0, "{near}");
        }
        let edges = autoplay::play(&c.notes, 150.0, 0.0, 0.0, 1);
        let mut judge = Judge::new(&c.notes, 150.0, Windows::default());
        for e in &edges {
            if e.down {
                judge.press(e.panel, e.at);
            } else {
                judge.release(e.panel, e.at);
            }
        }
        judge.advance(judge.end() + 1000.0);
        let (a, b) = (c.side(&judge, false), c.side(&judge, true));
        assert_eq!(a.notes.len(), notes.len() * 2);
        assert_eq!(b.notes.len(), notes.len() * 2);
        assert!(a.offsets().count() > 0 && b.offsets().count() > 0);
    }

    #[test]
    fn the_config_is_changed_and_put_back() {
        let sim = krakenpad::sim::Simulator::new();
        sim.plug(krakenpad::sim::SimPad::default());
        let context = sim.context().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let pad = loop {
            if let Some(pad) = context.pads().into_iter().find(|p| p.config().is_some()) {
                break pad;
            }
            assert!(std::time::Instant::now() < until, "no pad");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let original = pad.config().unwrap();
        let mut changed = original;
        changed.settings.release_debounce_ms += 1;
        let mut switcher = Switcher::new(pad.clone(), original, changed).unwrap();
        let side = switcher.sender();
        side.send(true).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pad.config() != Some(changed) {
            assert!(std::time::Instant::now() < until, "not changed");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(side);
        switcher.finish().unwrap();
        pad.get_config().unwrap();
        assert_eq!(pad.config(), Some(original));
        assert!(!pad.info().unsaved_edits);
    }
}
