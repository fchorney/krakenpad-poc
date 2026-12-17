//! Config changes a run argues for, each with what it was seen in. The rules
//! are a first set, to grow as more runs come in (`docs/TESTER.md`).

use krakenpad::{PadConfig, PanelConfig};

use super::autoplay::Edge;
use super::report::Report;
use super::session::Reading;
use crate::overview::NAMES;

/// An unasked press counts as chatter only if, since the release before it,
/// the strongest sensor stayed over this much of the panel's release level.
const STAYED_HIGH: f64 = 0.85;
/// This many of those on one panel before it is worth a change.
const CHATTER_MIN: u32 = 2;
/// How much a release level is lowered at a time.
const RELEASE_STEP: u16 = 20;
/// How much a re-press level is lowered at a time, never under press.
const REPRESS_STEP: u16 = 10;
/// How much the rest level is raised at a time, and where that stops.
const REST_STEP: u16 = 150;
const REST_MAX: u16 = 700;
/// An average this far off, over this many steps, is worth mentioning.
const OFFSET_MS: f64 = 10.0;
const OFFSET_STEPS: usize = 20;

/// One change to a config, the panels a bit each.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    RepressOn,
    RestLevel(u16),
    LowerRepress(u16),
    LowerRelease(u16),
}

impl Change {
    pub fn apply(self, config: &mut PadConfig) {
        match self {
            Change::RepressOn => config.settings.repress = true,
            Change::RestLevel(level) => config.settings.repress_rest = level,
            Change::LowerRepress(panels) => each(config, panels, |p| {
                for c in &mut p.channels {
                    c.repress = c.repress.saturating_sub(REPRESS_STEP).max(c.press);
                }
            }),
            Change::LowerRelease(panels) => each(config, panels, |p| {
                for c in &mut p.channels {
                    c.release = c.release.saturating_sub(RELEASE_STEP).max(1);
                }
            }),
        }
    }
}

fn each(config: &mut PadConfig, panels: u16, f: impl Fn(&mut PanelConfig)) {
    for (i, panel) in config.panels.iter_mut().enumerate() {
        if panels >> i & 1 != 0 {
            f(panel);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub change: Change,
    /// What to do.
    pub what: String,
    /// What the run showed.
    pub why: String,
}

fn names(panels: u16) -> String {
    let each: Vec<&str> = (0..9)
        .filter(|i| panels >> i & 1 != 0)
        .map(|i| NAMES[i])
        .collect();
    each.join(", ")
}

/// Whether the strongest sensor of `panel` stayed high from `from` to `to`;
/// no, if no reading fell in between.
fn stayed_high(
    readings: &[Reading],
    player: u8,
    panel: u8,
    config: &PadConfig,
    (from, to): (f64, f64),
) -> bool {
    let Some(set) = config.panels.get(usize::from(panel)) else {
        return false;
    };
    let used = || {
        set.channels
            .iter()
            .enumerate()
            .filter(|c| c.1.detects_presses())
    };
    let level = used().map(|c| c.1.release).max().unwrap_or(0);
    let mut seen = readings
        .iter()
        .filter(|r| r.player == player && r.sample.panel == panel)
        .filter(|r| r.at >= from && r.at <= to)
        .map(|r| {
            used()
                .map(|(i, _)| {
                    let tare = f64::from(r.sample.tare[i]);
                    (f64::from(r.sample.raw[i]) - tare) * 1000.0 / (4095.0 - tare)
                })
                .fold(0.0, f64::max)
        })
        .peekable();
    seen.peek().is_some() && seen.all(|v| v >= STAYED_HIGH * f64::from(level))
}

/// What to change about `config`, the pad's during the run.
pub fn suggest(
    report: &Report,
    edges: &[Edge],
    readings: &[Reading],
    player: u8,
    config: &PadConfig,
) -> Vec<Suggestion> {
    let mut out = Vec::new();

    let merged = &report.footswitches.merged;
    if !merged.is_empty() {
        let panels = merged.iter().fold(0u16, |m, x| m | 1 << x.0);
        let why = format!(
            "{} of {} footswitches merged, on {}.",
            merged.len(),
            report.footswitches.pairs,
            names(panels)
        );
        if !config.settings.repress {
            out.push(Suggestion {
                change: Change::RepressOn,
                what: "Turn footswitch re-press on".into(),
                why,
            });
        } else {
            let rest = config.settings.repress_rest;
            let higher = (rest + REST_STEP).min(REST_MAX);
            if higher > rest {
                out.push(Suggestion {
                    change: Change::RestLevel(higher),
                    what: format!("Raise the re-press rest level from {rest} to {higher}"),
                    why: why.clone(),
                });
            }
            let change = Change::LowerRepress(panels);
            let mut after = *config;
            change.apply(&mut after);
            if after != *config {
                out.push(Suggestion {
                    change,
                    what: format!(
                        "Lower the re-press level by {REPRESS_STEP} on {}",
                        names(panels)
                    ),
                    why,
                });
            }
        }
    }

    let mut chatter = [0u32; 9];
    for &(panel, at) in &report.ghosts {
        let released = edges
            .iter()
            .rfind(|e| e.panel == panel && !e.down && e.at < at);
        if let Some(up) = released
            && stayed_high(readings, player, panel, config, (up.at, at))
            && let Some(n) = chatter.get_mut(usize::from(panel))
        {
            *n += 1;
        }
    }
    let panels = (0..9)
        .filter(|&i| chatter[i] >= CHATTER_MIN)
        .fold(0u16, |m, i| m | 1 << i);
    if panels != 0 {
        let total: u32 = chatter.iter().sum();
        out.push(Suggestion {
            change: Change::LowerRelease(panels),
            what: format!(
                "Lower the release level by {RELEASE_STEP} on {}",
                names(panels)
            ),
            why: format!(
                "{total} times a panel let go and pressed again with the sensors still \
                 loaded, and no note asked for it."
            ),
        });
    }
    out
}

/// Said when the steps were early or late on the whole: no threshold's doing.
pub fn offset_note(report: &Report) -> Option<String> {
    let t = report.timing;
    (t.count >= OFFSET_STEPS && t.mean.abs() >= OFFSET_MS).then(|| {
        let side = if t.mean < 0.0 { "early" } else { "late" };
        format!(
            "Steps averaged {:.1} ms {side}. That is for the global offset (Calibrate), \
             not the pad.",
            t.mean.abs()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::beats::stats;
    use crate::tester::report::Footswitches;
    use krakenpad::{ChannelConfig, FsrSample};

    const U: u8 = 1;

    fn config() -> PadConfig {
        let mut config = PadConfig::default();
        for p in &mut config.panels {
            p.channels = [ChannelConfig {
                press: 930,
                release: 900,
                repress: 960,
                populated: true,
                enabled: true,
            }; 4];
        }
        config
    }

    fn report() -> Report {
        Report {
            timing: stats(std::iter::empty()),
            arrows: Vec::new(),
            footswitches: Footswitches::default(),
            quick: Vec::new(),
            repressed: Vec::new(),
            ghosts: Vec::new(),
            dropped_holds: Vec::new(),
        }
    }

    fn reading(at: f64, raw: u16) -> Reading {
        Reading {
            at,
            player: 0,
            sample: FsrSample {
                panel: U,
                raw: [raw, 100, 100, 100],
                tare: [100; 4],
                pressed: 0,
                master_us: 0,
                configured: true,
            },
        }
    }

    #[test]
    fn a_merged_footswitch_turns_re_press_on_and_then_tunes_it() {
        let mut r = report();
        r.footswitches.pairs = 8;
        r.footswitches.merged = vec![(U, 100.0)];
        let mut c = config();
        let s = suggest(&r, &[], &[], 0, &c);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].change, Change::RepressOn);
        s[0].change.apply(&mut c);
        let s = suggest(&r, &[], &[], 0, &c);
        let changes: Vec<Change> = s.iter().map(|s| s.change).collect();
        assert_eq!(changes, [Change::RestLevel(450), Change::LowerRepress(2)]);
        changes[1].apply(&mut c);
        assert_eq!(c.panels[1].channels[0].repress, 950);
        assert_eq!(c.panels[0].channels[0].repress, 960);
        assert!(c.first_invalid().is_none());
    }

    #[test]
    fn extra_steps_after_a_lift_change_nothing_but_chatter_does() {
        let mut r = report();
        r.ghosts = vec![(U, 100.0), (U, 300.0)];
        let edges: Vec<Edge> = [50.0, 250.0]
            .into_iter()
            .map(|at| Edge {
                at,
                panel: U,
                down: false,
            })
            .collect();
        // The foot left: the sensor fell to rest.
        let lifted = [reading(60.0, 100), reading(260.0, 100)];
        assert!(suggest(&r, &edges, &lifted, 0, &config()).is_empty());
        // It stayed loaded.
        let loaded = [reading(60.0, 3600), reading(260.0, 3600)];
        let s = suggest(&r, &edges, &loaded, 0, &config());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].change, Change::LowerRelease(2));
    }
}
