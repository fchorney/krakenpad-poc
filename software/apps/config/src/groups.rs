//! Sensor groups (`docs/HOST_SOFTWARE.md` → "Config app"): named sets of
//! sensors that one slider edits together. A group owns no values; they stay
//! per sensor, as the master keeps them, so groups may overlap freely. The
//! custom ones are stored on the pad.

use krakenpad::{CAL_MAX, NUM_CHANNELS, NUM_PANELS, PadConfig};

pub use krakenpad::SensorGroup as Group;

/// A set of sensors: bit `panel * 4 + channel`.
pub type Sensors = u64;

pub const ALL: Sensors = (1 << (NUM_PANELS * NUM_CHANNELS)) - 1;

/// Channel names by channel (ADC 0–3): South, West, North, East on rev-1
/// panels (`docs/DUAL_PANEL.md`).
pub const CHANNEL_NAMES: [&str; NUM_CHANNELS] = ["S", "W", "N", "E"];

/// Channels left to right as drawn: W, N, S, E.
pub const DRAW_ORDER: [usize; NUM_CHANNELS] = [1, 2, 0, 3];

pub fn sensor(panel: usize, ch: usize) -> Sensors {
    1 << (panel * NUM_CHANNELS + ch)
}

pub fn panel(p: usize) -> Sensors {
    0xF << (p * NUM_CHANNELS)
}

fn panels(ps: &[usize]) -> Sensors {
    ps.iter().fold(0, |s, &p| s | panel(p))
}

/// The same channel on every panel: "every N sensor".
pub fn channel(ch: usize) -> Sensors {
    (0..NUM_PANELS).fold(0, |s, p| s | sensor(p, ch))
}

/// (panel, channel) of every sensor in the set.
pub fn iter(s: Sensors) -> impl Iterator<Item = (usize, usize)> {
    (0..NUM_PANELS * NUM_CHANNELS)
        .filter(move |i| s >> i & 1 != 0)
        .map(|i| (i / NUM_CHANNELS, i % NUM_CHANNELS))
}

fn group(name: &str, sensors: Sensors) -> Group {
    Group {
        name: name.into(),
        sensors,
    }
}

/// The simple view: the stock app's normal-mode sliders, plus All.
pub fn built_in() -> Vec<Group> {
    vec![
        group("All", ALL),
        group("Up", panel(1)),
        group("Center", panel(4)),
        group("Cardinals (L, R, D)", panels(&[3, 5, 7])),
        group("Corners", panels(&[0, 2, 6, 8])),
    ]
}

/// A set's thresholds on one pad, over its populated sensors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spread {
    pub count: usize,
    /// (lowest, highest, mean)
    pub press: (u16, u16, u16),
    pub release: (u16, u16, u16),
    pub repress: (u16, u16, u16),
}

pub fn spread(config: &PadConfig, s: Sensors) -> Option<Spread> {
    let chans: Vec<_> = iter(s)
        .map(|(p, ch)| config.panels[p].channels[ch])
        .filter(|c| c.populated)
        .collect();
    if chans.is_empty() {
        return None;
    }
    let stats = |f: fn(&krakenpad::ChannelConfig) -> u16| {
        let vs: Vec<u16> = chans.iter().map(f).collect();
        let mean = vs.iter().map(|&v| v as u32).sum::<u32>() / vs.len() as u32;
        (
            *vs.iter().min().unwrap(),
            *vs.iter().max().unwrap(),
            mean as u16,
        )
    };
    Some(Spread {
        count: chans.len(),
        press: stats(|c| c.press),
        release: stats(|c| c.release),
        repress: stats(|c| c.repress),
    })
}

/// What a sensor is to its panel: the config's two flags as the three states
/// that behave differently (`docs/PANEL_CONFIG.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Fitted and used for presses.
    On,
    /// Fitted and read, but ignored for presses.
    Off,
    /// Nothing on the connector.
    NotFitted,
}

impl Use {
    pub fn of(c: krakenpad::ChannelConfig) -> Use {
        match (c.populated, c.enabled) {
            (false, _) => Use::NotFitted,
            (true, false) => Use::Off,
            (true, true) => Use::On,
        }
    }
}

/// What every sensor of the set is, or None if they differ or the set is empty.
pub fn common_use(config: &PadConfig, s: Sensors) -> Option<Use> {
    let mut uses = iter(s).map(|(p, ch)| Use::of(config.panels[p].channels[ch]));
    let first = uses.next()?;
    uses.all(|u| u == first).then_some(first)
}

/// Sets every sensor of the set, fitted or not. Thresholds are kept.
pub fn set_use(config: &mut PadConfig, s: Sensors, to: Use) {
    for (p, ch) in iter(s) {
        let c = &mut config.panels[p].channels[ch];
        c.populated = to != Use::NotFitted;
        // Not fitted leaves `enabled` alone: it means nothing there.
        if to != Use::NotFitted {
            c.enabled = to == Use::On;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Every sensor's press threshold to this, typed: a release in the way
    /// is pushed just below it.
    Press(u16),
    /// Every sensor's release threshold to this, typed: a press in the way
    /// is pushed just above it.
    Release(u16),
    /// Every sensor's press dragged to this, stopping just above its release.
    DragPress(u16),
    /// Every sensor's release dragged to this, stopping just below its press.
    DragRelease(u16),
    /// Every sensor's press moved by this, keeping their differences and
    /// leaving releases where they are.
    MovePress(i32),
    /// Every sensor's release moved by this, keeping their differences and
    /// leaving presses where they are.
    MoveRelease(i32),
    /// Every sensor's re-press level to this, stopping at its press.
    Repress(u16),
    /// Every sensor's re-press level moved by this, keeping their differences.
    MoveRepress(i32),
    /// All three thresholds of every sensor moved by this.
    Shift(i32),
}

/// Applies an edit to the populated sensors of a set, keeping each valid
/// (`release < press <= repress <= 1000`). Press and release: a typed value
/// pushes the other out of its way; a drag or a move never does. The re-press
/// level is never below press, so raising press past it takes it along. A move
/// stops for the whole set when any sensor reaches a limit, so differences are
/// never squashed.
pub fn apply(config: &mut PadConfig, s: Sensors, edit: Edit) {
    let max = CAL_MAX as i32;
    let populated: Vec<(usize, usize)> = iter(s)
        .filter(|&(p, ch)| config.panels[p].channels[ch].populated)
        .collect();
    // How far the whole set can move before a sensor reaches a limit.
    let chans: Vec<_> = populated
        .iter()
        .map(|&(p, ch)| config.panels[p].channels[ch])
        .collect();
    let lowest = |f: fn(&krakenpad::ChannelConfig) -> i32| chans.iter().map(f).min().unwrap_or(0);
    let highest =
        |f: fn(&krakenpad::ChannelConfig) -> i32| chans.iter().map(f).max().unwrap_or(max);
    let lowest_release = lowest(|c| c.release as i32);
    let highest_press = highest(|c| c.press as i32);
    let highest_repress = highest(|c| c.repress as i32);
    // Between a sensor's release and press, and its press and re-press.
    let room = (lowest(|c| c.press as i32 - c.release as i32) - 1).max(0);
    let above = lowest(|c| c.repress as i32 - c.press as i32).max(0);
    for (p, ch) in populated {
        let c = &mut config.panels[p].channels[ch];
        let (press, release, repress) = (c.press as i32, c.release as i32, c.repress as i32);
        let (press, release, repress) = match edit {
            Edit::Press(v) => {
                let v = (v as i32).clamp(1, max);
                (v, release.min(v - 1), repress.max(v))
            }
            Edit::Release(v) => {
                let v = (v as i32).clamp(0, max - 1);
                let press = press.max(v + 1);
                (press, v, repress.max(press))
            }
            Edit::DragPress(v) => {
                let v = (v as i32).clamp(release + 1, max);
                (v, release, repress.max(v))
            }
            Edit::DragRelease(v) => (press, (v as i32).clamp(0, press - 1), repress),
            Edit::MovePress(d) => {
                let v = press + d.clamp(-room, max - highest_press);
                (v, release, repress.max(v))
            }
            Edit::MoveRelease(d) => (press, release + d.clamp(-lowest_release, room), repress),
            Edit::Repress(v) => (press, release, (v as i32).clamp(press, max)),
            Edit::MoveRepress(d) => (
                press,
                release,
                repress + d.clamp(-above, max - highest_repress),
            ),
            Edit::Shift(d) => {
                let d = d.clamp(-lowest_release, max - highest_press);
                (press + d, release + d, (repress + d).clamp(press + d, max))
            }
        };
        c.press = press as u16;
        c.release = release as u16;
        c.repress = repress as u16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_and_names() {
        assert_eq!(ALL.count_ones(), 36);
        assert_eq!(
            iter(panel(4)).collect::<Vec<_>>(),
            [(4, 0), (4, 1), (4, 2), (4, 3)]
        );
        assert_eq!(channel(2).count_ones(), 9);
        assert!(iter(channel(2)).all(|(_, ch)| CHANNEL_NAMES[ch] == "N"));
    }

    #[test]
    fn edits_keep_every_sensor_valid_and_skip_unpopulated() {
        let mut c = PadConfig::default();
        c.panels[0].channels[1].populated = false;
        apply(&mut c, panel(0), Edit::Press(500));
        assert_eq!(c.panels[0].channels[0].press, 500);
        assert_eq!(c.panels[0].channels[0].release, 499, "pushed just below");
        assert_eq!(c.panels[0].channels[1].press, 930, "unpopulated, untouched");
        apply(&mut c, panel(0), Edit::Release(700));
        assert_eq!(c.panels[0].channels[0].press, 701);
        assert_eq!(c.first_invalid(), None);
    }

    #[test]
    fn a_drag_never_moves_the_other_threshold() {
        let mut c = PadConfig::default();
        apply(&mut c, panel(0), Edit::DragRelease(990));
        assert_eq!(c.panels[0].channels[0].release, 929);
        assert_eq!(c.panels[0].channels[0].press, 930);
        apply(&mut c, panel(0), Edit::DragPress(10));
        assert_eq!(c.panels[0].channels[0].press, 930);
        assert_eq!(c.panels[0].channels[0].release, 929);
    }

    #[test]
    fn moves_keep_differences_and_stop_at_limits() {
        let mut c = PadConfig::default();
        c.panels[1].channels[0].press = 870;
        c.panels[1].channels[0].release = 865;
        apply(&mut c, ALL, Edit::MovePress(200));
        assert_eq!(c.panels[4].channels[0].press, 1000, "930 + 70");
        assert_eq!(c.panels[1].channels[0].press, 940, "870 + 70");
        assert_eq!(c.panels[1].channels[0].release, 865, "press alone moved");
        apply(&mut c, ALL, Edit::MovePress(-2000));
        assert_eq!(c.panels[1].channels[0].press, 866, "one above its release");
        assert_eq!(c.panels[1].channels[0].release, 865, "release stays");
        assert_eq!(c.panels[4].channels[0].press, 926, "moved by the same 74");
        apply(&mut c, ALL, Edit::MovePress(50));
        apply(&mut c, ALL, Edit::MoveRelease(2000));
        assert_eq!(
            c.panels[1].channels[0].release, 915,
            "up to the narrowest gap"
        );
        assert_eq!(c.panels[1].channels[0].press, 916, "press stays");
        assert_eq!(c.panels[4].channels[0].release, 955);
        assert_eq!(c.first_invalid(), None);
        apply(&mut c, ALL, Edit::Shift(5000));
        assert_eq!(c.first_invalid(), None);
        assert_eq!(
            c.panels[4].channels[0].press - c.panels[1].channels[0].press,
            60
        );
    }

    #[test]
    fn all_closes_the_gap_without_moving_press() {
        let mut c = PadConfig::default();
        apply(&mut c, ALL, Edit::MoveRelease(20));
        assert_eq!(c.panels[0].channels[0].release, 925);
        assert_eq!(c.panels[0].channels[0].press, 930);
    }

    #[test]
    fn use_covers_unfitted_sensors_and_keeps_thresholds() {
        let mut c = PadConfig::default();
        c.panels[2].channels[0].press = 800;
        set_use(&mut c, panel(2), Use::NotFitted);
        assert_eq!(common_use(&c, panel(2)), Some(Use::NotFitted));
        assert!(spread(&c, panel(2)).is_none());
        set_use(&mut c, sensor(2, 0), Use::Off);
        assert_eq!(common_use(&c, panel(2)), None, "mixed");
        assert_eq!(common_use(&c, sensor(2, 0)), Some(Use::Off));
        assert!(!c.panels[2].channels[0].detects_presses());
        set_use(&mut c, panel(2), Use::On);
        assert!(c.panels[2].channels.iter().all(|ch| ch.detects_presses()));
        assert_eq!(c.panels[2].channels[0].press, 800);
        assert_eq!(common_use(&c, 0), None);
    }

    #[test]
    fn spread_over_populated_sensors() {
        let mut c = PadConfig::default();
        c.panels[1].channels[0].press = 950;
        c.panels[1].channels[3].populated = false;
        c.panels[1].channels[3].press = 10;
        let s = spread(&c, panel(1)).unwrap();
        assert_eq!(s.count, 3);
        assert_eq!(s.press, (930, 950, 936));
    }

    #[test]
    fn repress_is_never_below_press() {
        let mut c = PadConfig::default();
        let ch = |c: &PadConfig| c.panels[0].channels[0];
        apply(&mut c, panel(0), Edit::DragPress(985));
        assert_eq!((ch(&c).press, ch(&c).repress), (985, 985), "taken along");
        apply(&mut c, panel(0), Edit::Repress(100));
        assert_eq!(ch(&c).repress, 985, "stops at press");
        apply(&mut c, panel(0), Edit::Repress(995));
        apply(&mut c, panel(0), Edit::DragPress(940));
        assert_eq!(ch(&c).repress, 995, "press alone comes down");
        apply(&mut c, ALL, Edit::MoveRepress(-500));
        assert_eq!(ch(&c).repress, 965, "panel 1's 960 - 930 is the narrowest");
        apply(&mut c, ALL, Edit::Shift(1000));
        assert_eq!(c.first_invalid(), None);
    }
}
