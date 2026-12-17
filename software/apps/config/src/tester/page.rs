//! The Tester page: the free loop (what each step was against the beat),
//! calibration of the global offset, and playing a generated chart.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Sense, Stroke, vec2};
use krakenpad::{Pad, PadConfig};
use serde::{Deserialize, Serialize};

use super::ab::{self, Switcher};
use super::autoplay::Edge;
use super::beats::{self, CALIBRATION_MAX_SD, CALIBRATION_STEPS, COUNT_IN, Stats, Tap};
use super::chart::Note;
use super::devtime;
use super::engine::{self, DeviceDesc, Engine, PlaySetup};
use super::judge::{Grade, State};
use super::play::{Ask, PlaySettings, Results, Trial};
use super::report::report;
use super::session::{self, Info, Outcome};
use super::suggest::{self, Suggestion};
use super::synth::{Mix, Sound};

/// What the page remembers on this computer.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TesterSettings {
    bpm: f64,
    sound: Sound,
    volume: f32,
    /// ms, by output device UID.
    offsets: BTreeMap<String, f64>,
    /// Moves what is drawn later, ms. Never a judgement.
    visual_offset: f64,
    /// Play rather than the free loop.
    playing: bool,
    play: PlaySettings,
}

impl Default for TesterSettings {
    fn default() -> Self {
        Self {
            bpm: 140.0,
            sound: Sound::Both,
            volume: 0.6,
            offsets: BTreeMap::new(),
            visual_offset: 0.0,
            playing: false,
            play: PlaySettings::default(),
        }
    }
}

/// Steps shown in the spread strip.
const RECENT: usize = 32;
/// The strip's half width, ms.
const STRIP_MS: f64 = 100.0;

struct Calibrated {
    device: DeviceDesc,
    stats: Stats,
}

/// The run being played.
struct Run {
    info: Info,
    /// Each pad's config, as a file.
    files: Vec<(u8, String)>,
    /// The re-press pulse in ms, if re-press is on.
    pulse: Option<u8>,
    /// The one pad the run is of, and its config.
    pad: Option<(Pad, PadConfig)>,
    notes: Arc<[Note]>,
    bpm: f64,
    trial: Option<Trying>,
}

/// An A/B run.
struct Trying {
    suggestion: Suggestion,
    chart: ab::Chart,
    switcher: Switcher,
}

#[derive(Default)]
pub struct TesterPage {
    pub settings: TesterSettings,
    engine: Option<Engine>,
    calibrating: bool,
    /// There are simulated pads, so the autoplayer is offered.
    sim: bool,
    results: Option<Results>,
    run: Option<Run>,
    /// A finished calibration waiting to be used or dropped.
    result: Option<Calibrated>,
    /// The pad whose steps count, or every pad's.
    pad: Option<String>,
    /// Steps before this many are cleared from the figures.
    cleared: usize,
    error: Option<String>,
    /// The default output while nothing plays, and when it was read.
    idle_device: Option<(Instant, Result<DeviceDesc, String>)>,
}

impl TesterPage {
    pub fn new(settings: TesterSettings, sim: bool) -> Self {
        Self {
            settings,
            sim,
            ..Self::default()
        }
    }

    /// A chart is being played, which takes the whole window.
    pub fn full_window(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|e| e.state().play.is_some())
    }

    pub fn stop(&mut self) {
        // A run's figures outlast it, however it ended.
        let mut results = None;
        if let Some(engine) = &self.engine {
            let st = engine.state();
            if let Some(play) = &st.play
                && let Some(run) = self.run.take()
            {
                let f = st.faults;
                let pad_clock = play.comparison();
                let outcome = Outcome {
                    complete: play.judge.finished(),
                    no_host_time: f.no_host_time,
                    audio_skips: f.skips,
                    clock_jumps: f.jumps,
                    audio_times_lost: f.anchors_lost,
                    pad_changes_missed: f.missed_reports,
                    error: st.error.clone(),
                    pad_clock: pad_clock.clone(),
                };
                let saved = session::folder()
                    .ok_or_else(|| "no folder to keep it in".to_owned())
                    .and_then(|base| {
                        session::save(
                            &base,
                            &run.info,
                            &outcome,
                            &run.files,
                            &play.judge,
                            &session::Logs {
                                edges: &play.edges,
                                readings: &play.readings,
                                pad_times: pad_clock
                                    .as_ref()
                                    .map(|c| devtime::csv(c, |ns| st.song_ms(ns))),
                            },
                        )
                    });
                let report = report(&play.judge, &play.edges, run.pulse);
                let suggestions = match &run.pad {
                    Some((pad, config)) if run.trial.is_none() => {
                        suggest::suggest(&report, &play.edges, &play.readings, pad.player(), config)
                    }
                    _ => Vec::new(),
                };
                results = Some((
                    Results {
                        judge: play.judge.clone(),
                        faults: f,
                        report,
                        saved,
                        notes: run.notes,
                        bpm: run.bpm,
                        suggestions,
                        pad: run.pad.map(|p| p.0),
                        trial: None,
                        pad_clock,
                        judged_by_pad: run.info.step_clock == "pad",
                    },
                    run.trial,
                    play.edges.clone(),
                    run.pulse,
                    outcome.complete,
                ));
                self.error = st.error.clone();
            }
        }
        // The engine first: it holds the trial's sender.
        self.engine = None;
        self.calibrating = false;
        if let Some((mut results, trying, edges, pulse, complete)) = results {
            if let Some(mut t) = trying {
                let failed = t.switcher.finish().err();
                let side = |changed| {
                    let judge = t.chart.side(&results.judge, changed);
                    // Its own stretches of the run.
                    let edges: Vec<Edge> = edges
                        .iter()
                        .copied()
                        .filter(|e| {
                            let after = t.chart.switches.iter().filter(|s| s.0 <= e.at).count();
                            ab::BLOCKS[after] == changed
                        })
                        .collect();
                    let missed = judge
                        .notes
                        .iter()
                        .filter(|n| matches!(n.state, State::Judged(Grade::Miss, _)))
                        .count();
                    (report(&judge, &edges, pulse), missed)
                };
                let (a, b) = (side(false), side(true));
                results.trial = Some(Trial {
                    tried: t.suggestion,
                    a: a.0,
                    b: b.0,
                    misses: (a.1, b.1),
                    failed,
                    complete,
                });
            }
            self.results = Some(results);
        }
    }

    fn start(&mut self, ctx: &egui::Context, calibrate: bool) {
        self.stop();
        let s = &self.settings;
        // Calibration is stepped to the plainest sound.
        let sound = if calibrate { Sound::Metronome } else { s.sound };
        self.launch(ctx, sound, None, calibrate);
    }

    /// A new chart, from the settings.
    fn start_chart(&mut self, ctx: &egui::Context, device: &DeviceDesc, pads: &[Pad]) {
        self.stop();
        let offset = self.offset(device);
        let s = &mut self.settings;
        let chosen: Vec<Pad> = pads
            .iter()
            .filter(|p| {
                self.pad
                    .as_deref()
                    .is_none_or(|serial| p.usb_serial() == Some(serial))
            })
            .cloned()
            .collect();
        let files = chosen.iter().filter_map(session::pad_file).collect();
        // Suggestions are about one pad.
        let one = match chosen.as_slice() {
            [pad] => pad.config().map(|c| (pad.clone(), c)),
            _ => None,
        };
        // With more than one pad's steps counting, the longest pulse.
        let pulse = chosen
            .iter()
            .filter_map(Pad::config)
            .filter(|c| c.settings.repress)
            .map(|c| c.settings.repress_pulse_ms)
            .max();
        let mut setup = s
            .play
            .setup(s.bpm, offset, self.pad.clone(), self.sim, chosen.clone());
        let (keep, judge) = s.play.pad_clock();
        if keep && setup.autoplay.is_none() && !chosen.is_empty() {
            match devtime::Watcher::start(&chosen) {
                Ok(w) => {
                    setup.device = Some(w);
                    setup.by_device = judge;
                }
                Err(e) => {
                    self.error = Some(format!("can't get the pad's own step times: {e}"));
                    return;
                }
            }
        }
        let info = s
            .play
            .info(s.bpm, offset, s.visual_offset, device, self.sim);
        self.run = Some(Run {
            info,
            files,
            pulse,
            pad: one,
            notes: Arc::clone(&setup.notes),
            bpm: s.bpm,
            trial: None,
        });
        self.results = None;
        self.launch(ctx, self.settings.sound, Some(setup), false);
    }

    /// The last run's chart again, with and without a suggested change.
    fn start_trial(
        &mut self,
        ctx: &egui::Context,
        device: &DeviceDesc,
        last: &Results,
        suggestion: Suggestion,
    ) {
        self.stop();
        let Some(pad) = last.pad.clone() else {
            return;
        };
        // Anything still waiting is saved first, so it can't land mid-trial.
        if let Err(e) = pad.flush_config() {
            self.error = Some(format!("can't save the pad's config first: {e}"));
            return;
        }
        let Some(original) = pad.config() else {
            self.error = Some("the pad's config isn't known".into());
            return;
        };
        let mut changed = original;
        suggestion.change.apply(&mut changed);
        let chart = ab::chart(&last.notes, last.bpm);
        let switcher = match Switcher::new(pad.clone(), original, changed) {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.settings.bpm = last.bpm;
        let offset = self.offset(device);
        let s = &mut self.settings;
        let notes: Arc<[Note]> = chart.notes.clone().into();
        let setup = PlaySetup {
            autoplay: s.play.autoplayed(&notes, last.bpm, self.sim),
            notes: Arc::clone(&notes),
            windows: last.judge.windows,
            offset_ms: offset,
            pad: pad.usb_serial().map(str::to_owned),
            assist_tick: false,
            sensors: vec![pad.clone()],
            switches: chart.switches.clone(),
            switch: Some(switcher.sender()),
            device: None,
            by_device: false,
        };
        let mut info = s
            .play
            .info(last.bpm, offset, s.visual_offset, device, self.sim);
        info.trial = Some(suggestion.what.clone());
        info.step_clock = "report".to_owned();
        // Either side may pulse; the change may be what turns re-press on.
        let pulse = changed
            .settings
            .repress
            .then_some(changed.settings.repress_pulse_ms);
        self.run = Some(Run {
            info,
            files: session::pad_file(&pad).into_iter().collect(),
            pulse,
            pad: Some((pad, original)),
            notes,
            bpm: last.bpm,
            trial: Some(Trying {
                suggestion,
                chart,
                switcher,
            }),
        });
        self.results = None;
        self.launch(ctx, self.settings.sound, Some(setup), false);
        if self.engine.is_none() {
            // Dropping the switcher puts the config back.
            self.run = None;
        }
    }

    fn launch(
        &mut self,
        ctx: &egui::Context,
        sound: Sound,
        setup: Option<PlaySetup>,
        calibrate: bool,
    ) {
        let mix = Mix::new(sound, self.settings.volume);
        match Engine::start(self.settings.bpm, mix, setup, ctx.clone()) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.calibrating = calibrate;
                self.cleared = 0;
                self.error = None;
                self.result = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pads: &[Pad]) {
        if self.full_window() {
            self.chart(ui, pads);
            return;
        }
        ui.heading("Tester");
        ui.horizontal(|ui| {
            let playing = &mut self.settings.playing;
            let was = *playing;
            ui.selectable_value(playing, false, "Free loop");
            ui.selectable_value(playing, true, "Play a chart");
            if *playing != was {
                self.stop();
            }
        });
        ui.weak(if self.settings.playing {
            "A generated chart, judged."
        } else {
            "Step to the beat and see how early or late each step is."
        });
        ui.add_space(8.0);

        let Some(device) = self.device(ui) else {
            return;
        };
        self.controls(ui, pads);
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.add_space(12.0);
        let results = self
            .results
            .take()
            .filter(|_| self.settings.playing && self.engine.is_none());
        let mut ask = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| self.below(ui, &device, pads));
            if let Some(results) = &results {
                ui.add_space(40.0);
                // Stacked inside: a scroll area takes its parent's direction,
                // which here is a row.
                egui::ScrollArea::both()
                    .id_salt("results")
                    .show(ui, |ui| ui.vertical(|ui| ask = results.show(ui)));
            }
        });
        match (ask, &results) {
            (Some(Ask::Try(s)), Some(last)) => {
                self.start_trial(ui.ctx(), &device, last, s);
                if self.engine.is_some() {
                    return;
                }
            }
            (Some(Ask::Keep(s)), Some(last)) => self.keep(&s, last.pad.as_ref()),
            _ => {}
        }
        // Kept, unless a new run has just begun.
        if self.engine.is_none() || !self.settings.playing {
            self.results = self.results.take().or(results);
        }
    }

    /// Makes a suggested change for good.
    fn keep(&mut self, suggestion: &Suggestion, pad: Option<&Pad>) {
        let Some((pad, mut config)) = pad.and_then(|p| Some((p, p.config()?))) else {
            self.error = Some("the pad isn't there".into());
            return;
        };
        let was = config;
        suggestion.change.apply(&mut config);
        self.error = if config == was {
            Some(format!("Already so: {}.", suggestion.what))
        } else {
            pad.queue_config(&config)
                .err()
                .map(|e| format!("not changed: {e}"))
        };
    }

    /// The chart's settings, the offsets and the loop.
    fn below(&mut self, ui: &mut egui::Ui, device: &DeviceDesc, pads: &[Pad]) {
        if self.settings.playing && !self.calibrating {
            ui.add_space(12.0);
            self.settings.play.controls(ui, self.sim);
            if ui
                .add(egui::Button::new("Start").min_size(vec2(80.0, 28.0)))
                .clicked()
            {
                self.start_chart(ui.ctx(), device, pads);
                return;
            }
        }
        ui.add_space(12.0);
        self.offsets(ui, device);
        ui.add_space(12.0);
        self.run(ui, device);
    }

    /// The chart being played.
    fn chart(&mut self, ui: &mut egui::Ui, pads: &[Pad]) {
        let Some(engine) = &self.engine else {
            return;
        };
        ui.ctx().request_repaint();
        // The sensor bars are the chosen pad's, or the first's.
        let pad = match &self.pad {
            Some(serial) => pads.iter().find(|p| p.usb_serial() == Some(serial)),
            None => pads.first(),
        };
        let st = engine.state();
        let stop = self
            .settings
            .play
            .running(ui, &st, pad, self.settings.visual_offset);
        let over = st.play.as_ref().is_some_and(|p| {
            p.judge.finished() && st.song_ms(engine::now()) > Some(p.judge.end() + 1000.0)
        });
        let failed = st.error.is_some();
        drop(st);
        if stop || over || failed {
            self.stop();
        }
    }

    /// The output in use, shown; `None` if there is none.
    fn device(&mut self, ui: &mut egui::Ui) -> Option<DeviceDesc> {
        let device = match &self.engine {
            Some(engine) => Ok(engine.state().device.clone()),
            None => {
                let stale = |at: &Instant| at.elapsed() > Duration::from_secs(1);
                if self.idle_device.as_ref().is_none_or(|(at, _)| stale(at)) {
                    self.idle_device = Some((Instant::now(), engine::default_device()));
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                self.idle_device.as_ref()?.1.clone()
            }
        };
        match device {
            Ok(d) => {
                ui.label(format!(
                    "Output: {}, {} Hz, {:.1} ms latency",
                    d.name, d.sample_rate, d.latency_ms
                ));
                if d.wireless {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "Wireless output: its delay moves, so don't set anything from these times.",
                    );
                }
                Some(d)
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("No audio output: {e}"));
                None
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, pads: &[Pad]) {
        let mut restart = false;
        ui.horizontal(|ui| {
            let playing = self.engine.is_some();
            // A chart has a button of its own, under its settings.
            let loop_button = !self.settings.playing || self.calibrating;
            let label = if playing { "Stop" } else { "Play" };
            let button = egui::Button::new(label).min_size(vec2(80.0, 28.0));
            if loop_button && ui.add(button).clicked() {
                if playing {
                    self.stop();
                } else {
                    self.start(ui.ctx(), false);
                }
            }
            ui.label("BPM");
            let bpm = ui.add(
                egui::DragValue::new(&mut self.settings.bpm)
                    .range(30.0..=300.0)
                    .speed(0.5)
                    .max_decimals(1),
            );
            // A new tempo is a new run; not on every step of a drag.
            restart |= bpm.drag_stopped() || (bpm.changed() && !bpm.dragged());
            ui.label("Sound");
            egui::ComboBox::from_id_salt("sound")
                .selected_text(name_of(self.settings.sound))
                .show_ui(ui, |ui| {
                    for (sound, name) in Sound::ALL {
                        ui.selectable_value(&mut self.settings.sound, sound, name);
                    }
                });
            ui.label("Volume");
            ui.add(egui::Slider::new(&mut self.settings.volume, 0.0..=1.0).show_value(false));

            ui.label("Pad");
            let name = |serial: &str| {
                pads.iter()
                    .find(|p| p.usb_serial() == Some(serial))
                    .map_or_else(|| serial.to_owned(), |p| format!("P{}", p.player() + 1))
            };
            egui::ComboBox::from_id_salt("pad")
                .selected_text(self.pad.as_deref().map_or("Any".into(), name))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pad, None, "Any");
                    for serial in pads.iter().filter_map(Pad::usb_serial) {
                        ui.selectable_value(&mut self.pad, Some(serial.to_owned()), name(serial));
                    }
                });
        });
        if let Some(engine) = &self.engine {
            if restart {
                let calibrating = self.calibrating;
                self.start(ui.ctx(), calibrating);
            } else if !self.calibrating {
                engine.mix.set(self.settings.sound, self.settings.volume);
            } else {
                engine.mix.set(Sound::Metronome, self.settings.volume);
            }
        }
    }

    fn offsets(&mut self, ui: &mut egui::Ui, device: &DeviceDesc) {
        ui.strong("Offsets");
        egui::Grid::new("offsets").num_columns(3).show(ui, |ui| {
            ui.label("Global");
            let mut global = self.offset(device);
            let r = ui.add(
                egui::DragValue::new(&mut global)
                    .range(-500.0..=500.0)
                    .speed(0.1)
                    .max_decimals(1)
                    .suffix(" ms"),
            );
            if r.changed() {
                self.settings.offsets.insert(device.uid.clone(), global);
            }
            ui.weak("Taken off every step's time. Kept for each output.");
            ui.end_row();
            ui.label("Visual");
            ui.add(
                egui::DragValue::new(&mut self.settings.visual_offset)
                    .range(-500.0..=500.0)
                    .speed(0.5)
                    .max_decimals(0)
                    .suffix(" ms"),
            );
            ui.weak("Higher draws the beat later. No effect on times.");
            ui.end_row();
        });
        if ui
            .add_enabled(!self.calibrating, egui::Button::new("Calibrate"))
            .clicked()
        {
            self.start(ui.ctx(), true);
        }
        if let Some(c) = &self.result {
            let Stats { mean, sd, count } = c.stats;
            ui.label(format!(
                "{count} steps on {}: {mean:+.1} ms, spread (sd) {sd:.1} ms.",
                c.device.name
            ));
            let good = sd < CALIBRATION_MAX_SD;
            if !good {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!(
                        "Too uneven to use (sd {CALIBRATION_MAX_SD:.0} ms or more). Try again."
                    ),
                );
            }
            let mut done = false;
            ui.horizontal(|ui| {
                if good && ui.button(format!("Use {mean:+.1} ms")).clicked() {
                    let ms = (mean * 10.0).round() / 10.0;
                    self.settings.offsets.insert(c.device.uid.clone(), ms);
                    done = true;
                }
                done |= ui.button("Discard").clicked();
            });
            if done {
                self.result = None;
            }
        }
    }

    fn offset(&self, device: &DeviceDesc) -> f64 {
        self.settings
            .offsets
            .get(&device.uid)
            .copied()
            .unwrap_or(0.0)
    }

    /// The running loop: the beat, the steps and any faults.
    fn run(&mut self, ui: &mut egui::Ui, device: &DeviceDesc) {
        let global = self.offset(device);
        let Some(engine) = &self.engine else {
            return;
        };
        ui.ctx().request_repaint();
        let st = engine.state();
        let at = engine::now().saturating_add_signed((-self.settings.visual_offset * 1e6) as i64);
        beat_lamps(ui, st.beat_at(at));

        let pad = self.pad.as_deref();
        let taps: Vec<&Tap> = st
            .taps
            .iter()
            .skip(self.cleared)
            .filter(|t| pad.is_none_or(|p| *t.serial == *p))
            .collect();
        let mut finished = None;
        if self.calibrating {
            let s = beats::calibration(taps.iter().copied());
            let beat = st.beat_at(at).unwrap_or(0.0);
            ui.label(if beat < COUNT_IN as f64 - 0.5 {
                "Calibration: listen to the count-in.".to_owned()
            } else {
                format!(
                    "Calibration: stomp on every click. {} of {CALIBRATION_STEPS}.",
                    s.count
                )
            });
            if s.count == CALIBRATION_STEPS {
                finished = Some(Calibrated {
                    device: st.device.clone(),
                    stats: s,
                });
            }
        } else {
            let s = beats::stats(taps.iter().map(|t| t.off_ms - global));
            match taps.last() {
                Some(t) => {
                    ui.label(RichText::new(format!("{:+.1} ms", t.off_ms - global)).size(32.0))
                }
                None => ui.label(RichText::new("Step on the beat").size(32.0)),
            };
            ui.label(format!(
                "{} steps, mean {:+.1} ms, spread (sd) {:.1} ms. Negative is early.",
                s.count, s.mean, s.sd
            ));
            let recent = taps.iter().rev().take(RECENT).map(|t| t.off_ms - global);
            strip(ui, recent);
            if ui.button("Clear steps").clicked() {
                self.cleared = st.taps.len();
            }
        }

        let f = st.faults;
        if st.reopened > 0 {
            ui.weak("The audio output changed, so the loop started again.");
        }
        if f.no_host_time + f.skips + f.jumps + f.anchors_lost + f.missed_reports > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "Timing faults: no hardware time {}, audio skips {}, clock jumps {}, \
                     audio times lost {}, pad changes missed {}.",
                    f.no_host_time, f.skips, f.jumps, f.anchors_lost, f.missed_reports
                ),
            );
        }
        if let Some(e) = &st.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.weak(format!("Buffer {} frames.", st.buffer_frames));
        drop(st);
        if let Some(result) = finished {
            self.result = Some(result);
            self.stop();
        }
    }
}

fn name_of(sound: Sound) -> &'static str {
    Sound::ALL
        .iter()
        .find(|(s, _)| *s == sound)
        .map_or("", |(_, name)| name)
}

/// Four lamps, the one for the beat in the bar lit as it is heard.
fn beat_lamps(ui: &mut egui::Ui, beat: Option<f64>) {
    let (rect, _) = ui.allocate_exact_size(vec2(200.0, 40.0), Sense::hover());
    let dim = ui.visuals().widgets.inactive.bg_fill;
    let lit = ui.visuals().strong_text_color();
    for n in 0..4u64 {
        let centre = rect.left_center() + vec2(20.0 + 50.0 * n as f32, 0.0);
        ui.painter().circle_filled(centre, 14.0, dim);
        if let Some(b) = beat.filter(|b| *b >= 0.0)
            && b as u64 % 4 == n
        {
            // Fades over the beat.
            let fade = 1.0 - (b.fract() as f32 * 2.0).min(1.0);
            ui.painter()
                .circle_filled(centre, 14.0, lit.gamma_multiply(fade));
        }
    }
}

/// Recent steps as marks, early to the left of the middle, newest brightest.
fn strip(ui: &mut egui::Ui, newest_first: impl Iterator<Item = f64>) {
    let (rect, _) = ui.allocate_exact_size(vec2(500.0, 44.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    let x = |ms: f64| rect.center().x + (ms / STRIP_MS).clamp(-1.0, 1.0) as f32 * 246.0;
    let weak = ui.visuals().weak_text_color();
    painter.vline(x(0.0), rect.y_range(), Stroke::new(1.0, weak));
    let mark: Color32 = ui.visuals().strong_text_color();
    for (age, ms) in newest_first.enumerate() {
        let alpha = 1.0 - age as f32 / RECENT as f32;
        painter.vline(
            x(ms),
            rect.shrink(8.0).y_range(),
            Stroke::new(2.0, mark.gamma_multiply(alpha)),
        );
    }
    for ms in [-STRIP_MS, STRIP_MS] {
        let align = if ms < 0.0 {
            egui::Align2::LEFT_BOTTOM
        } else {
            egui::Align2::RIGHT_BOTTOM
        };
        painter.text(
            egui::pos2(x(ms), rect.bottom()),
            align,
            format!("{ms:+.0} ms"),
            egui::FontId::proportional(11.0),
            weak,
        );
    }
}
