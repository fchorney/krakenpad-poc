//! Config and preset files (`docs/HOST_SOFTWARE.md` → "Config files").
//!
//! One YAML format holds any of: a pad's thresholds, which sensors are off, its
//! sensor groups and presets. A saved config has all of these, an exported preset only itself, and
//! the presets kept on this PC are the same file again.

use std::collections::BTreeMap;
use std::path::Path;

use krakenpad::{
    ByteOrder, CAL_MAX, Correction, GROUP_NAME_LEN, Lights, MAX_GROUPS, PadConfig, PadSettings,
};
use serde::{Deserialize, Serialize};

use crate::groups::{self, CHANNEL_NAMES, Group, Sensors};
use crate::overview::NAMES;

/// What to say when a file dialog gave nothing back, if this computer may not
/// be able to show one at all: on Linux it takes a desktop portal or zenity.
/// A cancelled dialog looks the same, so it is put as a question.
pub fn no_dialog_hint() -> Option<&'static str> {
    let has_zenity = || {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()))
    };
    (cfg!(target_os = "linux") && !has_zenity()).then_some(
        "No file dialog appeared? This computer needs zenity installed (or a desktop portal).",
    )
}

const FORMAT: &str = "krakenpad";
/// Older versions aren't read: no pads exist outside development yet.
const VERSION: u32 = 2;

/// A press and release pair per group. Groups may overlap: they are applied
/// from the most sensors to the fewest, so the narrower one wins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub entries: Vec<Entry>,
    /// The pad's timing and footswitch settings, if the preset sets them.
    pub settings: Option<PadSettings>,
    /// The sensors turned off, if the preset sets On / Off: every other fitted
    /// sensor is turned on.
    pub off: Option<Sensors>,
}

/// The group's sensors are kept here, not looked up by name: the pad a preset
/// is applied to may not have that group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub group: String,
    pub sensors: Sensors,
    pub press: u16,
    pub release: u16,
    pub repress: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Threshold {
    pub panel: usize,
    pub ch: usize,
    pub press: u16,
    pub release: u16,
    pub repress: u16,
}

/// What a file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub thresholds: Vec<Threshold>,
    /// As [`Preset::off`].
    pub off: Option<Sensors>,
    pub settings: Option<PadSettings>,
    pub groups: Vec<Group>,
    pub presets: Vec<Preset>,
    pub lights: Option<Lights>,
}

/// The built-in sensitivity levels, each re-pressing at its own press value.
/// Untuned placeholders; Medium's press and release are the firmware's defaults.
pub fn built_in() -> Vec<Preset> {
    [("Low", 950, 925), ("Medium", 930, 905), ("High", 890, 865)]
        .map(|(name, press, release)| Preset {
            name: name.into(),
            entries: vec![Entry {
                group: "All".into(),
                sensors: groups::ALL,
                press,
                release,
                repress: press,
            }],
            settings: None,
            off: None,
        })
        .into()
}

/// Broadest group first; equal sizes stay in list order.
fn broadest_first(sensors: &mut [(Sensors, usize)]) {
    sensors.sort_by_key(|&(s, _)| std::cmp::Reverse(s.count_ones()));
}

/// The fitted sensors that are turned off.
pub fn off_sensors(config: &PadConfig) -> Sensors {
    groups::iter(groups::ALL)
        .filter(|&(p, ch)| {
            let c = config.panels[p].channels[ch];
            c.populated && !c.enabled
        })
        .fold(0, |s, (p, ch)| s | groups::sensor(p, ch))
}

/// Turns the fitted sensors in `off` off and every other fitted one on. What is
/// fitted describes the pad, so it is never changed.
pub fn apply_off(config: &mut PadConfig, off: Sensors) {
    for (p, ch) in groups::iter(groups::ALL) {
        let c = &mut config.panels[p].channels[ch];
        if c.populated {
            c.enabled = off & groups::sensor(p, ch) == 0;
        }
    }
}

/// Sets the preset's values on the populated sensors. Sensors in none of its
/// groups keep theirs.
pub fn apply_preset(config: &mut PadConfig, preset: &Preset) {
    let mut order: Vec<_> = preset
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.sensors, i))
        .collect();
    broadest_first(&mut order);
    for (sensors, i) in order {
        for (p, ch) in groups::iter(sensors) {
            let c = &mut config.panels[p].channels[ch];
            if c.populated {
                let e = &preset.entries[i];
                c.press = e.press;
                c.release = e.release;
                c.repress = e.repress;
            }
        }
    }
    if let Some(s) = preset.settings {
        config.settings = s;
    }
    if let Some(off) = preset.off {
        apply_off(config, off);
    }
}

/// A preset of these groups that says what `config` does now. Each group takes
/// the mean of the sensors no narrower group will override, so a config that is
/// uniform per group comes back exactly. A group with no populated sensor is
/// left out.
pub fn capture(
    name: &str,
    config: &PadConfig,
    chosen: &[Group],
    settings: bool,
    on_off: bool,
) -> Preset {
    let mut order: Vec<_> = chosen
        .iter()
        .enumerate()
        .map(|(i, g)| (g.sensors, i))
        .collect();
    broadest_first(&mut order);
    let entries = order
        .iter()
        .enumerate()
        .filter_map(|(at, &(sensors, i))| {
            let later = order[at + 1..].iter().fold(0, |s, o| s | o.0);
            let spread = groups::spread(config, sensors & !later)
                .or_else(|| groups::spread(config, sensors))?;
            Some(Entry {
                group: chosen[i].name.clone(),
                sensors,
                press: spread.press.2,
                release: spread.release.2,
                repress: spread.repress.2,
            })
        })
        .collect();
    Preset {
        name: name.into(),
        entries,
        settings: settings.then_some(config.settings),
        off: on_off.then(|| off_sensors(config)),
    }
}

/// The preset with its values taken from `config`: the same groups, and the
/// timing settings and On / Off if it had them. A group with nothing populated
/// on this pad keeps the values it had, as does On / Off for a sensor this pad
/// doesn't have.
pub fn update(config: &PadConfig, preset: &Preset) -> Preset {
    let chosen: Vec<Group> = preset
        .entries
        .iter()
        .map(|e| Group {
            name: e.group.clone(),
            sensors: e.sensors,
        })
        .collect();
    let mut new = capture(
        &preset.name,
        config,
        &chosen,
        preset.settings.is_some(),
        preset.off.is_some(),
    );
    if let (Some(new), Some(old)) = (&mut new.off, preset.off) {
        for (p, ch) in groups::iter(old) {
            if !config.panels[p].channels[ch].populated {
                *new |= groups::sensor(p, ch);
            }
        }
    }
    new.entries = preset
        .entries
        .iter()
        .map(|old| {
            new.entries
                .iter()
                .find(|e| e.group == old.group && e.sensors == old.sensors)
                .unwrap_or(old)
                .clone()
        })
        .collect();
    new
}

/// Whether applying the preset would change anything.
pub fn differs(config: &PadConfig, preset: &Preset) -> bool {
    let mut after = *config;
    apply_preset(&mut after, preset);
    after != *config
}

/// How many populated sensors applying the preset would change.
pub fn changes(config: &PadConfig, preset: &Preset) -> usize {
    let mut after = *config;
    apply_preset(&mut after, preset);
    groups::iter(groups::ALL)
        .filter(|&(p, ch)| after.panels[p].channels[ch] != config.panels[p].channels[ch])
        .count()
}

/// Every sensor's thresholds, fitted or not.
pub fn thresholds(config: &PadConfig) -> Vec<Threshold> {
    groups::iter(groups::ALL)
        .map(|(p, ch)| {
            let c = config.panels[p].channels[ch];
            Threshold {
                panel: p,
                ch,
                press: c.press,
                release: c.release,
                repress: c.repress,
            }
        })
        .collect()
}

/// Only the thresholds: On / Off is [`apply_off`]'s.
pub fn apply_thresholds(config: &mut PadConfig, list: &[Threshold]) {
    for t in list {
        let c = &mut config.panels[t.panel].channels[t.ch];
        c.press = t.press;
        c.release = t.release;
        c.repress = t.repress;
    }
}

/// `into` with `new` replacing those of the same name and the rest added,
/// stopping at `max`. Also returns the names that didn't fit.
pub fn merge<T: Clone>(
    into: &[T],
    new: &[T],
    name: impl Fn(&T) -> &str,
    max: usize,
) -> (Vec<T>, Vec<String>) {
    let mut out = into.to_vec();
    let mut left = Vec::new();
    for n in new {
        if let Some(at) = out.iter().position(|o| name(o) == name(n)) {
            out[at] = n.clone();
        } else if out.len() < max {
            out.push(n.clone());
        } else {
            left.push(name(n).to_string());
        }
    }
    (out, left)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    format: String,
    version: u32,
    /// Panel name, then channel name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    thresholds: BTreeMap<String, BTreeMap<String, Pair>>,
    /// The sensors turned off, "U S"; absent leaves On / Off alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    off: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pad: Option<FileSettings>,
    #[serde(default, rename = "group", skip_serializing_if = "Vec::is_empty")]
    groups: Vec<FileGroup>,
    #[serde(default, rename = "preset", skip_serializing_if = "Vec::is_empty")]
    presets: Vec<FilePreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lights: Option<FileLights>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLights {
    panels: FileCorrection,
    underglow: FileCorrection,
    underglow_color: [u8; 3],
    /// "BRG": the order the strips take the three colours in.
    underglow_order: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCorrection {
    /// Red, green, blue.
    gain: [u8; 3],
    saturation: u8,
    /// In tenths: 22 = 2.2.
    gamma: u8,
}

impl From<Correction> for FileCorrection {
    fn from(c: Correction) -> Self {
        FileCorrection {
            gain: c.gain,
            saturation: c.saturation,
            gamma: c.gamma,
        }
    }
}

fn order_name(order: ByteOrder) -> String {
    format!("{order:?}").to_uppercase()
}

impl From<Lights> for FileLights {
    fn from(l: Lights) -> Self {
        FileLights {
            panels: l.panels.into(),
            underglow: l.underglow.into(),
            underglow_color: l.underglow_color,
            underglow_order: order_name(l.underglow_order),
        }
    }
}

impl FileLights {
    fn check(self) -> Result<Lights, String> {
        let correction = |c: FileCorrection| Correction {
            gain: c.gain,
            saturation: c.saturation,
            gamma: c.gamma,
        };
        let l = Lights {
            panels: correction(self.panels),
            underglow: correction(self.underglow),
            underglow_color: self.underglow_color,
            underglow_order: ByteOrder::ALL
                .into_iter()
                .find(|&o| order_name(o) == self.underglow_order)
                .ok_or_else(|| format!("no byte order \"{}\"", self.underglow_order))?,
        };
        if l.is_valid() {
            Ok(l)
        } else {
            Err("a light setting is out of range".into())
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    press: u16,
    release: u16,
    repress: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSettings {
    press_debounce_ms: u8,
    release_debounce_ms: u8,
    repress: bool,
    repress_pulse_ms: u8,
    repress_rest: u16,
    repress_rise_ms: u8,
    repress_min_ms: u8,
}

impl From<PadSettings> for FileSettings {
    fn from(s: PadSettings) -> Self {
        FileSettings {
            press_debounce_ms: s.press_debounce_ms,
            release_debounce_ms: s.release_debounce_ms,
            repress: s.repress,
            repress_pulse_ms: s.repress_pulse_ms,
            repress_rest: s.repress_rest,
            repress_rise_ms: s.repress_rise_ms,
            repress_min_ms: s.repress_min_ms,
        }
    }
}

impl FileSettings {
    fn check(self) -> Result<PadSettings, String> {
        let s = PadSettings {
            press_debounce_ms: self.press_debounce_ms,
            release_debounce_ms: self.release_debounce_ms,
            repress: self.repress,
            repress_pulse_ms: self.repress_pulse_ms,
            repress_rest: self.repress_rest,
            repress_rise_ms: self.repress_rise_ms,
            repress_min_ms: self.repress_min_ms,
        };
        if s.is_valid() {
            Ok(s)
        } else {
            Err("a pad setting is out of range".into())
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileGroup {
    name: String,
    /// "U S": panel, then channel.
    sensors: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePreset {
    name: String,
    #[serde(rename = "group")]
    groups: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pad: Option<FileSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    off: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    name: String,
    sensors: Vec<String>,
    press: u16,
    release: u16,
    repress: u16,
}

fn sensor_names(s: Sensors) -> Vec<String> {
    groups::iter(s)
        .map(|(p, ch)| format!("{} {}", NAMES[p], CHANNEL_NAMES[ch]))
        .collect()
}

fn panel_index(name: &str) -> Result<usize, String> {
    NAMES
        .iter()
        .position(|&n| n == name)
        .ok_or_else(|| format!("no panel called \"{name}\""))
}

fn channel_index(name: &str) -> Result<usize, String> {
    CHANNEL_NAMES
        .iter()
        .position(|&n| n == name)
        .ok_or_else(|| format!("no sensor called \"{name}\""))
}

fn sensor_set(names: &[String]) -> Result<Sensors, String> {
    names.iter().try_fold(0, |set, n| {
        let (p, ch) = n
            .split_once(' ')
            .ok_or_else(|| format!("\"{n}\" is not a panel and a sensor"))?;
        Ok(set | groups::sensor(panel_index(p)?, channel_index(ch)?))
    })
}

fn check_levels(press: u16, release: u16, repress: u16, what: &str) -> Result<(), String> {
    if release >= press || press > CAL_MAX {
        return Err(format!(
            "{what}: release {release} must be below press {press}, at most {CAL_MAX}"
        ));
    }
    if repress < press || repress > CAL_MAX {
        return Err(format!(
            "{what}: re-press {repress} must be from press {press} to {CAL_MAX}"
        ));
    }
    Ok(())
}

pub fn to_yaml(c: &Contents) -> String {
    let mut thresholds: BTreeMap<String, BTreeMap<String, Pair>> = BTreeMap::new();
    for t in &c.thresholds {
        thresholds.entry(NAMES[t.panel].into()).or_default().insert(
            CHANNEL_NAMES[t.ch].into(),
            Pair {
                press: t.press,
                release: t.release,
                repress: t.repress,
            },
        );
    }
    let data = FileData {
        format: FORMAT.into(),
        version: VERSION,
        thresholds,
        off: c.off.map(sensor_names),
        pad: c.settings.map(FileSettings::from),
        lights: c.lights.map(FileLights::from),
        groups: c
            .groups
            .iter()
            .map(|g| FileGroup {
                name: g.name.clone(),
                sensors: sensor_names(g.sensors),
            })
            .collect(),
        presets: c
            .presets
            .iter()
            .map(|p| FilePreset {
                name: p.name.clone(),
                groups: p
                    .entries
                    .iter()
                    .map(|e| FileEntry {
                        name: e.group.clone(),
                        sensors: sensor_names(e.sensors),
                        press: e.press,
                        release: e.release,
                        repress: e.repress,
                    })
                    .collect(),
                pad: p.settings.map(FileSettings::from),
                off: p.off.map(sensor_names),
            })
            .collect(),
    };
    serde_saphyr::to_string(&data).expect("strings, numbers and tables always serialise")
}

/// Reads and checks a whole file, so that nothing is applied from a bad one.
pub fn from_yaml(text: &str) -> Result<Contents, String> {
    let data: FileData = serde_saphyr::from_str(text).map_err(|e| e.to_string())?;
    if data.format != FORMAT {
        return Err("not a KrakenPad file".into());
    }
    if data.version != VERSION {
        return Err(format!(
            "file version {}, this app reads {VERSION}",
            data.version
        ));
    }
    let mut out = Contents {
        off: data.off.as_deref().map(sensor_set).transpose()?,
        settings: data.pad.map(FileSettings::check).transpose()?,
        lights: data.lights.map(FileLights::check).transpose()?,
        ..Default::default()
    };
    for (panel, channels) in &data.thresholds {
        let p = panel_index(panel)?;
        for (channel, pair) in channels {
            check_levels(
                pair.press,
                pair.release,
                pair.repress,
                &format!("{panel} {channel}"),
            )?;
            out.thresholds.push(Threshold {
                panel: p,
                ch: channel_index(channel)?,
                press: pair.press,
                release: pair.release,
                repress: pair.repress,
            });
        }
    }
    out.thresholds.sort_unstable();
    if data.groups.len() > MAX_GROUPS {
        return Err(format!("more than {MAX_GROUPS} groups"));
    }
    for g in data.groups {
        if g.name.is_empty() || g.name.len() > GROUP_NAME_LEN {
            return Err(format!(
                "group name \"{}\" must be 1 to {GROUP_NAME_LEN} bytes",
                g.name
            ));
        }
        out.groups.push(Group {
            sensors: sensor_set(&g.sensors)?,
            name: g.name,
        });
    }
    for p in data.presets {
        if p.name.is_empty() {
            return Err("a preset has no name".into());
        }
        let mut entries = Vec::new();
        for e in p.groups {
            let what = format!("preset \"{}\"", p.name);
            check_levels(e.press, e.release, e.repress, &what)?;
            entries.push(Entry {
                sensors: sensor_set(&e.sensors)?,
                group: e.name,
                press: e.press,
                release: e.release,
                repress: e.repress,
            });
        }
        out.presets.push(Preset {
            name: p.name,
            entries,
            settings: p.pad.map(FileSettings::check).transpose()?,
            off: p.off.as_deref().map(sensor_set).transpose()?,
        });
    }
    Ok(out)
}

pub fn read(path: &Path) -> Result<Contents, String> {
    from_yaml(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}

/// Writes beside the file and renames over it, so a failure leaves the old one.
pub fn write(path: &Path, c: &Contents) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, to_yaml(c))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, sensors: Sensors) -> Group {
        Group {
            name: name.into(),
            sensors,
        }
    }

    fn entry(sensors: Sensors, press: u16) -> Entry {
        Entry {
            group: "g".into(),
            sensors,
            press,
            release: press - 10,
            repress: press,
        }
    }

    #[test]
    fn the_narrower_group_wins_whatever_the_list_order() {
        let preset = Preset {
            name: "p".into(),
            entries: vec![
                entry(groups::sensor(1, 0), 700),
                entry(groups::ALL, 900),
                entry(groups::panel(1), 800),
            ],
            settings: None,
            off: None,
        };
        let mut c = PadConfig::default();
        c.panels[2].channels[0].populated = false;
        apply_preset(&mut c, &preset);
        assert_eq!(c.panels[1].channels[0].press, 700);
        assert_eq!(c.panels[1].channels[1].press, 800);
        assert_eq!(c.panels[4].channels[0].press, 900);
        assert_eq!(c.panels[2].channels[0].press, 930, "unpopulated");
        assert_eq!(c.first_invalid(), None);
    }

    #[test]
    fn capture_reproduces_a_config_uniform_per_group() {
        let mut c = PadConfig::default();
        groups::apply(&mut c, groups::panel(1), groups::Edit::Press(870));
        let chosen = [group("Up", groups::panel(1)), group("All", groups::ALL)];
        let p = capture("mine", &c, &chosen, true, false);
        assert_eq!(p.entries[0].group, "All");
        assert_eq!(p.entries[0].press, 930, "Up doesn't drag All's mean down");
        assert_eq!(p.entries[1].press, 870);
        assert_eq!(changes(&c, &p), 0);
        assert_eq!(
            changes(&c, &capture("m", &c, &chosen[1..], false, false)),
            36,
            "All alone: the mean"
        );
    }

    #[test]
    fn updating_keeps_the_groups_and_takes_the_values() {
        let mut c = PadConfig::default();
        let chosen = [group("Up", groups::panel(1)), group("All", groups::ALL)];
        let old = capture("mine", &c, &chosen, false, false);
        groups::apply(&mut c, groups::ALL, groups::Edit::Press(950));
        groups::apply(&mut c, groups::panel(1), groups::Edit::Press(870));
        let new = update(&c, &old);
        assert_eq!(new.settings, None);
        assert_eq!(changes(&c, &new), 0);
        assert_eq!(new.entries.len(), 2);
        for p in &mut c.panels[1].channels {
            p.populated = false;
        }
        assert_eq!(update(&c, &new).entries, new.entries, "Up keeps its values");
    }

    #[test]
    fn files_round_trip() {
        let mut c = PadConfig::default();
        c.panels[1].channels[2].press = 870;
        c.panels[1].channels[2].release = 865;
        c.panels[1].channels[2].repress = 990;
        c.settings.release_debounce_ms = 8;
        let contents = Contents {
            thresholds: thresholds(&c),
            off: Some(groups::sensor(4, 1)),
            settings: Some(c.settings),
            groups: vec![group("Ups", groups::panel(1))],
            presets: built_in(),
            lights: Some(Lights {
                underglow_color: [1, 2, 3],
                underglow_order: ByteOrder::Grb,
                ..Default::default()
            }),
        };
        let back = from_yaml(&to_yaml(&contents)).unwrap();
        assert_eq!(back, contents);
        let mut other = PadConfig::default();
        other.panels[0].channels[0].enabled = false;
        apply_thresholds(&mut other, &back.thresholds);
        assert_eq!(other.panels[1].channels[2], c.panels[1].channels[2]);
        assert!(!other.panels[0].channels[0].enabled, "On / Off stays");
        assert_eq!(
            from_yaml(&to_yaml(&Contents::default())).unwrap(),
            Contents::default()
        );
    }

    #[test]
    fn on_off_travels_only_where_it_is_included() {
        let chosen = [group("All", groups::ALL)];
        let mut off = PadConfig::default();
        groups::set_use(&mut off, groups::panel(4), groups::Use::Off);
        let center_off = capture("deadsync", &off, &chosen, false, true);
        let all_on = capture("all", &PadConfig::default(), &chosen, false, true);
        let thresholds_only = capture("t", &PadConfig::default(), &chosen, false, false);

        let mut pad = PadConfig::default();
        pad.panels[0].channels[0].populated = false;
        apply_preset(&mut pad, &center_off);
        assert_eq!(off_sensors(&pad), groups::panel(4));
        apply_preset(&mut pad, &thresholds_only);
        assert_eq!(off_sensors(&pad), groups::panel(4), "left alone");
        apply_preset(&mut pad, &all_on);
        assert_eq!(off_sensors(&pad), 0, "back on");
        assert!(!pad.panels[0].channels[0].populated, "fitted is the pad's");

        // Updating on a pad without the center keeps what the preset had.
        for c in &mut off.panels[4].channels {
            c.populated = false;
        }
        assert_eq!(update(&off, &center_off).off, Some(groups::panel(4)));

        let contents = Contents {
            presets: vec![center_off, all_on, thresholds_only],
            ..Default::default()
        };
        assert_eq!(from_yaml(&to_yaml(&contents)).unwrap(), contents);
    }

    #[test]
    fn names_that_look_like_yaml_survive() {
        let contents = Contents {
            groups: ["yes", "123", "a: b", "# x", "- y", "null"]
                .map(|n| group(n, 1))
                .into(),
            ..Default::default()
        };
        assert_eq!(from_yaml(&to_yaml(&contents)).unwrap(), contents);
    }

    #[test]
    fn bad_files_are_refused() {
        let head = "format: krakenpad\nversion: 2\n";
        for (text, part) in [
            ("format: x\nversion: 2".to_string(), "not a KrakenPad"),
            ("format: krakenpad\nversion: 3".to_string(), "version 3"),
            (
                format!(
                    "{head}thresholds: {{ UL: {{ S: {{ press: 5, release: 5, repress: 9 }} }} }}"
                ),
                "below press",
            ),
            (
                format!(
                    "{head}thresholds: {{ XX: {{ S: {{ press: 9, release: 5, repress: 9 }} }} }}"
                ),
                "no panel",
            ),
            (
                format!("{head}group: [{{ name: a, sensors: [UL Q] }}]"),
                "no sensor",
            ),
            (format!("{head}presets: []"), "unknown field"),
        ] {
            let err = from_yaml(&text).unwrap_err();
            assert!(err.contains(part), "{err}");
        }
    }

    #[test]
    fn merging_replaces_by_name_and_reports_what_did_not_fit() {
        let into = [group("a", 1), group("b", 2)];
        let new = [group("b", 3), group("c", 4), group("d", 5)];
        let (out, left) = merge(&into, &new, |g| &g.name, 3);
        assert_eq!(out, [group("a", 1), group("b", 3), group("c", 4)]);
        assert_eq!(left, ["d"]);
    }
}
