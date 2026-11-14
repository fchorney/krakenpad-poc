//! Sensor groups (`docs/HOST_SOFTWARE.md` → "Config app"): named sets of
//! sensors that one slider edits together. A group owns no values; they stay
//! per sensor, as the master keeps them, so groups may overlap freely.

use krakenpad::{CAL_MAX, NUM_CHANNELS, NUM_PANELS, PadConfig};
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub sensors: Sensors,
}

impl Group {
    fn new(name: &str, sensors: Sensors) -> Self {
        Group {
            name: name.into(),
            sensors,
        }
    }
}

/// The simple view: the stock app's normal-mode sliders, plus All.
pub fn built_in() -> Vec<Group> {
    vec![
        Group::new("All", ALL),
        Group::new("Up", panel(1)),
        Group::new("Center", panel(4)),
        Group::new("Cardinals (L, R, D)", panels(&[3, 5, 7])),
        Group::new("Corners", panels(&[0, 2, 6, 8])),
    ]
}

/// A set's thresholds on one pad, over its populated sensors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spread {
    pub count: usize,
    /// (lowest, highest, mean)
    pub press: (u16, u16, u16),
    pub release: (u16, u16, u16),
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
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Every sensor's press threshold to this; releases pushed down if needed.
    Press(u16),
    /// Every sensor's release threshold to this; presses pushed up if needed.
    Release(u16),
    /// Both thresholds of every sensor moved by this, keeping differences.
    Shift(i32),
}

/// Applies an edit to the populated sensors of a set, keeping each valid
/// (`release < press <= 1000`).
pub fn apply(config: &mut PadConfig, s: Sensors, edit: Edit) {
    let max = CAL_MAX as i32;
    for (p, ch) in iter(s) {
        let c = &mut config.panels[p].channels[ch];
        if !c.populated {
            continue;
        }
        let (mut press, mut release) = (c.press as i32, c.release as i32);
        match edit {
            Edit::Press(v) => {
                press = (v as i32).clamp(1, max);
                release = release.min(press - 1);
            }
            Edit::Release(v) => {
                release = (v as i32).clamp(0, max - 1);
                press = press.max(release + 1);
            }
            Edit::Shift(d) => {
                press = (press + d).clamp(1, max);
                release = (release + d).clamp(0, press - 1);
            }
        }
        c.press = press as u16;
        c.release = release as u16;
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
        assert_eq!(c.panels[0].channels[0].release, 499);
        assert_eq!(c.panels[0].channels[1].press, 930, "unpopulated, untouched");
        apply(&mut c, panel(0), Edit::Release(700));
        assert_eq!(c.panels[0].channels[0].press, 701);
        apply(&mut c, ALL, Edit::Shift(200));
        assert_eq!(c.panels[4].channels[0].press, 1000);
        assert_eq!(c.panels[4].channels[0].release, 999);
        assert_eq!(c.first_invalid(), None);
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
}
