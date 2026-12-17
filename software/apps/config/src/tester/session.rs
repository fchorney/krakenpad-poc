//! A run on disk: a folder of its own with what was asked for, what happened
//! and what the sensors read, for looking into later.
//!
//!     session.yaml     settings, chart, offsets, output device, faults
//!     pad-P1.yaml      the pad's config, a file the app can load
//!     presses.csv      every press and release, as judged
//!     judgements.csv   every note and what became of it
//!     telemetry.csv    every sensor reading seen

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use krakenpad::{FsrSample, Pad};
use serde::Serialize;

use super::autoplay::Edge;
use super::chart::{Foot, Kind, ROWS_PER_BEAT};
use super::devtime::Comparison;
use super::judge::{Grade, HoldState, Judge, State};
use crate::files::{self, Contents};
use crate::groups;
use crate::overview::NAMES;

/// One panel's reading during a run.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// When the SDK got it, on the judge's clock, ms.
    pub at: f64,
    pub player: u8,
    pub sample: FsrSample,
}

/// What was asked of the run, fixed when it starts.
#[derive(Clone, Serialize)]
pub struct Info {
    pub bpm: f64,
    pub pattern: String,
    pub lanes: String,
    pub per_beat: u32,
    pub measures: u32,
    pub run: u32,
    pub gallop_every_rows: u32,
    pub gallop_gap_rows: u32,
    pub gallop_side: String,
    pub gallop_shift_rows: i32,
    pub holds: bool,
    pub mines: bool,
    pub seed: u64,
    pub windows: String,
    pub fa_plus_ms: Option<f64>,
    pub tap_windows_ms: [f64; 5],
    pub global_offset_ms: f64,
    pub visual_offset_ms: f64,
    pub output: String,
    pub output_uid: String,
    pub sample_rate: u32,
    pub output_latency_ms: f64,
    pub wireless: bool,
    /// The autoplayer stepped, not a player.
    pub autoplay: bool,
    /// The change an A/B run tried: the chart four times, A B A B.
    pub trial: Option<String>,
    /// What timed the steps the judge saw: the joystick reports ("report") or
    /// the pad's own stamps ("pad").
    pub step_clock: String,
}

/// How it went.
#[derive(Serialize)]
pub struct Outcome {
    /// Every note was reached.
    pub complete: bool,
    pub no_host_time: u64,
    pub audio_skips: u64,
    pub clock_jumps: u64,
    pub audio_times_lost: u64,
    pub pad_changes_missed: u64,
    pub error: Option<String>,
    /// The pad's step times against the reports', if they were kept.
    pub pad_clock: Option<Comparison>,
}

#[derive(Serialize)]
struct File<'a> {
    #[serde(flatten)]
    info: &'a Info,
    #[serde(flatten)]
    outcome: &'a Outcome,
}

/// Where runs are kept.
pub fn folder() -> Option<PathBuf> {
    eframe::storage_dir("KrakenPad Config").map(|d| d.join("sessions"))
}

/// `secs` since 1970 as a UTC date and time that sorts and can name a folder.
fn stamp(secs: u64) -> String {
    let (days, time) = (secs / 86_400, secs % 86_400);
    // Days to a date, after Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

fn presses(edges: &[Edge]) -> String {
    let mut out = String::from("ms,panel,event\n");
    for e in edges {
        let event = if e.down { "press" } else { "release" };
        let panel = NAMES.get(usize::from(e.panel)).unwrap_or(&"?");
        let _ = writeln!(out, "{:.3},{panel},{event}", e.at);
    }
    out
}

fn judgements(judge: &Judge) -> String {
    let mut out = String::from("note_ms,beat,panel,foot,kind,result,offset_ms,hold\n");
    for n in &judge.notes {
        let foot = match n.note.foot {
            Some(Foot::Left) => "L",
            Some(Foot::Right) => "R",
            None => "",
        };
        let kind = match n.note.kind {
            Kind::Tap => "tap",
            Kind::Hold { .. } => "hold",
            Kind::Mine => "mine",
        };
        let (result, offset) = match n.state {
            State::Pending => ("not reached", None),
            State::Judged(grade, offset) => (Grade::ALL[grade as usize].1, offset),
            State::MineHit => ("mine hit", None),
            State::MineAvoided => ("mine avoided", None),
        };
        let hold = match n.hold {
            HoldState::Held => "held",
            HoldState::Dropped => "dropped",
            HoldState::Active { .. } => "not finished",
            HoldState::None => "",
        };
        let _ = writeln!(
            out,
            "{:.3},{:.4},{},{foot},{kind},{result},{},{hold}",
            n.at,
            f64::from(n.note.row) / f64::from(ROWS_PER_BEAT),
            NAMES[usize::from(n.note.panel)],
            offset.map_or(String::new(), |o| format!("{o:.3}")),
        );
    }
    out
}

fn telemetry(readings: &[Reading]) -> String {
    let mut out = String::from(
        "ms,player,panel,master_us,raw0,raw1,raw2,raw3,tare0,tare1,tare2,tare3,pressed\n",
    );
    for r in readings {
        let s = r.sample;
        let [a, b, c, d] = s.raw;
        let [e, f, g, h] = s.tare;
        let panel = NAMES.get(usize::from(s.panel)).unwrap_or(&"?");
        let _ = writeln!(
            out,
            "{:.3},P{},{panel},{},{a},{b},{c},{d},{e},{f},{g},{h},{}",
            r.at,
            r.player + 1,
            s.master_us,
            s.pressed
        );
    }
    out
}

/// A pad's config and groups, in the app's own file format.
pub fn pad_file(pad: &Pad) -> Option<(u8, String)> {
    let config = pad.config()?;
    let contents = Contents {
        thresholds: files::thresholds(&config),
        off: Some(files::off_sensors(&config)),
        settings: Some(config.settings),
        groups: pad
            .sensor_groups()
            .unwrap_or_default()
            .into_iter()
            .map(|g| groups::Group {
                name: g.name,
                sensors: g.sensors,
            })
            .collect(),
        ..Contents::default()
    };
    Some((pad.player(), files::to_yaml(&contents)))
}

/// What a run recorded.
pub struct Logs<'a> {
    pub edges: &'a [Edge],
    pub readings: &'a [Reading],
    /// The pad's step times against the reports', as a file.
    pub pad_times: Option<String>,
}

/// Writes a run into a new folder under `base`, named for now.
pub fn save(
    base: &Path,
    info: &Info,
    outcome: &Outcome,
    pads: &[(u8, String)],
    judge: &Judge,
    logs: &Logs,
) -> Result<PathBuf, String> {
    let Logs {
        edges,
        readings,
        pad_times,
    } = logs;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = stamp(now);
    std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
    // Two runs within a second get different folders.
    let dir = (1..100)
        .map(|n| match n {
            1 => base.join(&name),
            _ => base.join(format!("{name}_{n}")),
        })
        .find(|d| std::fs::create_dir(d).is_ok())
        .ok_or("can't make the session's folder")?;
    let session = serde_saphyr::to_string(&File { info, outcome }).map_err(|e| e.to_string())?;
    let mut all = vec![
        ("session.yaml".to_owned(), session),
        ("presses.csv".into(), presses(edges)),
        ("judgements.csv".into(), judgements(judge)),
        ("telemetry.csv".into(), telemetry(readings)),
    ];
    all.extend(pad_times.clone().map(|t| ("pad-times.csv".to_owned(), t)));
    all.extend(
        pads.iter()
            .map(|(player, text)| (format!("pad-P{}.yaml", player + 1), text.clone())),
    );
    for (file, text) in all {
        std::fs::write(dir.join(file), text).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(stamp(0), "1970-01-01_00-00-00Z");
        assert_eq!(stamp(951_827_696), "2000-02-29_12-34-56Z");
        assert_eq!(stamp(1_767_225_599), "2025-12-31_23-59-59Z");
    }
}
