//! The app's SDK thread. It reads the SDK's events and runs the commands that
//! block (telemetry on at connect, device info and pad status every few
//! seconds), so the window never waits on a master. The window reads what it
//! leaves in [`Shared`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use krakenpad::{ConfigState, Context, Event, NUM_CHANNELS, Pad, PadStatus};

use crate::groups::{self, CHANNEL_NAMES, DRAW_ORDER};
use crate::overview::NAMES;

/// Pad status and device info are asked for this often, and sooner after an
/// event that changes them.
const STATUS_INTERVAL: Duration = Duration::from_secs(2);
const STATUS_AFTER_EVENT: Duration = Duration::from_millis(100);

/// Events kept for the log; older ones are dropped.
const EVENT_LOG_LEN: usize = 500;
/// After telemetry is turned on, how long to wait for every panel's first
/// sample, so the connect entry can list the rest values.
const FIRST_SAMPLES: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct Shared {
    /// (seconds since start, line), oldest first.
    pub log: Vec<(f32, String)>,
    /// The latest pad status, by player.
    pub status: BTreeMap<u8, PadStatus>,
    /// The latest failed command, by player.
    pub errors: BTreeMap<u8, String>,
}

/// Runs until the window drops its [`Context`].
pub fn spawn(sdk: Weak<Context>, shared: Arc<Mutex<Shared>>, repaint: egui::Context) {
    thread::Builder::new()
        .name("config-sdk".into())
        .spawn(move || run(sdk, shared, repaint))
        .expect("could not start the SDK thread");
}

fn run(sdk: Weak<Context>, shared: Arc<Mutex<Shared>>, repaint: egui::Context) {
    let started = Instant::now();
    let mut next_status = Instant::now();
    while let Some(sdk) = sdk.upgrade() {
        let mut changed = false;
        if let Some(e) = sdk.wait_event(Duration::from_millis(200)) {
            changed = true;
            // Commands first: the window takes the lock every frame.
            let mut error = None;
            let mut pulled = Vec::new();
            match e {
                Event::PadConnected { player } => {
                    // Telemetry is off at connect; the window shows it live.
                    if let Some(Err(err)) = sdk.pad(player).map(|p| p.set_telemetry(true)) {
                        error = Some((player, format!("telemetry: {err}")));
                    }
                    if let Some(pad) = sdk.pad(player) {
                        thread::sleep(FIRST_SAMPLES);
                        pulled = describe(&pad);
                    }
                    next_status = next_status.min(Instant::now() + STATUS_AFTER_EVENT);
                }
                Event::PanelPresence { .. } | Event::ConfigResult { .. } => {
                    next_status = next_status.min(Instant::now() + STATUS_AFTER_EVENT);
                }
                _ => {}
            }
            // A dragged slider brings a result per panel per apply; only a
            // rejection is worth a line then.
            let routine = matches!(
                e,
                Event::ConfigResult {
                    player,
                    state: ConfigState::Waiting | ConfigState::Matches,
                    ..
                } if sdk.pad(player).is_some_and(|p| p.config_pending())
            );
            let mut sh = shared.lock().unwrap();
            if let Event::PadDisconnected { player } = e {
                sh.status.remove(&player);
                sh.errors.remove(&player);
            }
            if let Some((player, msg)) = error {
                sh.errors.insert(player, msg);
            }
            let t = started.elapsed().as_secs_f32();
            if !routine {
                sh.log.push((t, format!("{e:?}")));
            }
            sh.log.extend(pulled.into_iter().map(|line| (t, line)));
            let excess = sh.log.len().saturating_sub(EVENT_LOG_LEN);
            sh.log.drain(..excess);
        }
        if Instant::now() >= next_status {
            next_status = Instant::now() + STATUS_INTERVAL;
            for pad in sdk.pads() {
                let player = pad.player();
                // Device info refreshes the flags the window shows (config was
                // reset, unsaved edits); pad status the panel details.
                let result = pad.device_info().and_then(|_| pad.pad_status());
                let mut sh = shared.lock().unwrap();
                match result {
                    Ok(s) => {
                        sh.status.insert(player, s);
                        sh.errors.remove(&player);
                    }
                    Err(err) => {
                        sh.errors.insert(player, format!("pad status: {err}"));
                    }
                }
            }
            changed = true;
        }
        drop(sdk);
        if changed {
            repaint.request_repaint();
        }
    }
}

/// What was read from a pad as it connected, as log lines.
fn describe(pad: &Pad) -> Vec<String> {
    let p = format!("P{}", pad.player() + 1);
    let s = pad.snapshot();
    let i = s.info;
    let (major, minor, patch) = i.firmware_version;
    let mut out = vec![
        format!(
            "{p} master {major}.{minor}.{patch} build {:08X}, config version {}, USB {:?} speed",
            i.build_tag, i.config_version, i.usb_speed
        ),
        format!(
            "{p} termination {:?}, config reset {}, unsaved edits {}",
            i.termination, i.config_was_reset, i.unsaved_edits
        ),
    ];
    let status = pad.pad_status().ok();
    let config = pad.config();
    if let Some(c) = &config {
        out.push(format!("{p} {:?}", c.settings));
    }
    out.push(format!(
        "{p} sensors, per channel: press/release/re-press, rest (tare, raw counts)"
    ));
    for (n, name) in NAMES.iter().enumerate() {
        let panel = s.panels[n];
        let mut line = format!("{p}   {name:<2}");
        if let Some(c) = &config {
            for ch in DRAW_ORDER {
                let c = c.panels[n].channels[ch];
                let tare = panel
                    .sample
                    .map(|x| x.tare[ch])
                    .filter(|&t| t <= krakenpad::ADC_MAX)
                    .map_or("-".into(), |t| t.to_string());
                let flag = match (c.populated, c.enabled) {
                    (false, _) => " no sensor",
                    (true, false) => " disabled",
                    _ => "",
                };
                line += &format!(
                    "  {} {}/{}/{} rest {tare}{flag}",
                    CHANNEL_NAMES[ch], c.press, c.release, c.repress
                );
            }
        }
        if !panel.present {
            line += "  (not answering)";
        } else if let Some(st) = &status {
            let st = st.panels[n];
            line += &format!("  [{:?}", st.config_state);
            if let Some(tag) = st.build_tag {
                line += &format!(", build {tag:08X}");
            }
            line += "]";
        }
        out.push(line);
    }
    match pad.sensor_groups() {
        None => out.push(format!(
            "{p} sensor groups: not stored by this master firmware"
        )),
        Some(g) if g.is_empty() => out.push(format!("{p} sensor groups: none saved")),
        Some(list) => {
            for g in list {
                let members: Vec<String> = groups::iter(g.sensors)
                    .filter(|&(panel, ch)| panel < NAMES.len() && ch < NUM_CHANNELS)
                    .map(|(panel, ch)| format!("{} {}", NAMES[panel], CHANNEL_NAMES[ch]))
                    .collect();
                out.push(format!("{p} group \"{}\": {}", g.name, members.join(", ")));
            }
        }
    }
    out
}
