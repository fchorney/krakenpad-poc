//! The Tester page's play mode: choosing a chart, the run itself and what came
//! of it.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, RichText, Sense, pos2, vec2};
use krakenpad::Pad;
use serde::{Deserialize, Serialize};

use super::autoplay;
use super::chart::{Lanes, Note};
use super::devtime::Comparison;
use super::engine::{self, DeviceDesc, Faults, PlaySetup, State};
use super::judge::{Grade, Judge, Preset, Windows};
use super::notefield::{self, grade_colour};
use super::padview;
use super::patterns::{Pattern, Side, Spec, generate};
use super::report::{BINS, QUICK_MS, Report};
use super::session::Info;
use super::suggest::{self, Suggestion};
use crate::overview::NAMES;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaySettings {
    pattern: Pattern,
    lanes: Lanes,
    per_beat: u32,
    measures: u32,
    jack_run: u32,
    switch_run: u32,
    trill_run: u32,
    gallop_every: u32,
    gallop_gap: u32,
    gallop_side: Side,
    gallop_shift: i32,
    holds: bool,
    mines: bool,
    seed: u64,
    /// The next run has a new chart.
    new_chart: bool,
    preset: Preset,
    custom: Windows,
    xmod: f32,
    assist_tick: bool,
    /// Keep the pad's own step times beside the reports', for comparing.
    pad_times: bool,
    /// Judge by them.
    judge_by_pad: bool,
    autoplay: bool,
    auto_late: f64,
    auto_spread: f64,
}

impl Default for PlaySettings {
    fn default() -> Self {
        Self {
            pattern: Pattern::Stream,
            lanes: Lanes::Four,
            per_beat: 2,
            measures: 16,
            jack_run: 4,
            switch_run: 2,
            trill_run: 8,
            gallop_every: 48,
            gallop_gap: 12,
            gallop_side: Side::After,
            gallop_shift: 0,
            holds: false,
            mines: false,
            seed: 1,
            new_chart: true,
            preset: Preset::FaPlus15,
            custom: Windows::default(),
            xmod: 1.5,
            assist_tick: false,
            pad_times: true,
            judge_by_pad: false,
            autoplay: true,
            auto_late: 10.0,
            auto_spread: 5.0,
        }
    }
}

/// Opens a folder in the desktop's own file browser.
const OPEN: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

const GALLOP_EVERY: [(u32, &str); 6] = [
    (24, "½ beat"),
    (48, "1 beat"),
    (72, "1½ beats"),
    (96, "2 beats"),
    (144, "3 beats"),
    (192, "4 beats"),
];

/// Rows between a gallop's two steps, by the note that far apart.
const GALLOP_GAP: [(u32, &str); 6] = [
    (16, "12th"),
    (12, "16th"),
    (8, "24th"),
    (6, "32nd"),
    (4, "48th"),
    (3, "64th"),
];

/// Rows the extra step is moved, a 64th either way.
const GALLOP_SHIFT: [(i32, &str); 3] = [(0, "on time"), (-3, "a 64th early"), (3, "a 64th late")];

const PER_BEAT: [(u32, &str); 5] = [
    (1, "4th"),
    (2, "8th"),
    (3, "12th"),
    (4, "16th"),
    (6, "24th"),
];

impl PlaySettings {
    /// A chart and how to judge it. `sim` allows the autoplayer.
    pub fn setup(
        &mut self,
        bpm: f64,
        offset_ms: f64,
        pad: Option<String>,
        sim: bool,
        sensors: Vec<Pad>,
    ) -> PlaySetup {
        if self.new_chart {
            self.seed = engine::now() % 100_000;
        }
        let notes: Arc<[Note]> = generate(&Spec {
            pattern: self.pattern,
            lanes: self.lanes,
            per_beat: self.per_beat,
            measures: self.measures,
            run: self.run_length(),
            gallop_every: self.gallop_every,
            gallop_gap: self.gallop_gap,
            gallop_side: self.gallop_side,
            // Only a 16th swings; other gaps are chosen outright.
            gallop_shift: if self.gallop_gap == 12 {
                self.gallop_shift
            } else {
                0
            },
            holds: self.holds,
            mines: self.mines,
            seed: self.seed,
        })
        .into();
        let autoplay = self.autoplayed(&notes, bpm, sim);
        PlaySetup {
            notes,
            windows: Windows::of(self.preset, self.custom),
            offset_ms,
            pad,
            assist_tick: self.assist_tick,
            autoplay,
            sensors,
            switches: Vec::new(),
            switch: None,
            device: None,
            by_device: false,
        }
    }

    /// Whether the pads' step times are to be kept, and whether they judge.
    pub fn pad_clock(&self) -> (bool, bool) {
        (self.pad_times || self.judge_by_pad, self.judge_by_pad)
    }

    /// The autoplayer's steps for `notes`, if it is to play.
    pub fn autoplayed(&self, notes: &[Note], bpm: f64, sim: bool) -> Option<Vec<autoplay::Edge>> {
        (sim && self.autoplay)
            .then(|| autoplay::play(notes, bpm, self.auto_late, self.auto_spread, self.seed))
    }

    /// What a session says was asked for, once [`Self::setup`] has been made.
    pub fn info(
        &self,
        bpm: f64,
        offset_ms: f64,
        visual_offset_ms: f64,
        device: &DeviceDesc,
        sim: bool,
    ) -> Info {
        let windows = Windows::of(self.preset, self.custom);
        fn name<T: PartialEq>(all: &[(T, &str)], v: T) -> String {
            all.iter()
                .find(|a| a.0 == v)
                .map_or_else(String::new, |a| a.1.to_owned())
        }
        Info {
            bpm,
            pattern: name(&Pattern::ALL, self.pattern),
            lanes: name(&Lanes::ALL, self.lanes),
            per_beat: self.per_beat,
            measures: self.measures,
            run: self.run_length(),
            gallop_every_rows: self.gallop_every,
            gallop_gap_rows: self.gallop_gap,
            gallop_side: name(&Side::ALL, self.gallop_side),
            gallop_shift_rows: self.gallop_shift,
            holds: self.holds,
            mines: self.mines,
            seed: self.seed,
            windows: name(&Preset::ALL, self.preset),
            fa_plus_ms: windows.fa_plus,
            tap_windows_ms: windows.tap,
            global_offset_ms: offset_ms,
            visual_offset_ms,
            output: device.name.clone(),
            output_uid: device.uid.clone(),
            sample_rate: device.sample_rate,
            output_latency_ms: device.latency_ms,
            wireless: device.wireless,
            autoplay: sim && self.autoplay,
            trial: None,
            step_clock: if self.judge_by_pad { "pad" } else { "report" }.to_owned(),
        }
    }

    fn run_length(&self) -> u32 {
        match self.pattern {
            Pattern::Jacks => self.jack_run,
            Pattern::Trills => self.trill_run,
            _ => self.switch_run,
        }
    }

    /// The chart and judging controls.
    pub fn controls(&mut self, ui: &mut egui::Ui, sim: bool) {
        egui::Grid::new("play").num_columns(2).show(ui, |ui| {
            ui.label("Pattern");
            combo(ui, "pattern", &mut self.pattern, &Pattern::ALL);
            ui.end_row();
            let run = match self.pattern {
                Pattern::Jacks => Some(&mut self.jack_run),
                Pattern::Footswitch => Some(&mut self.switch_run),
                Pattern::Trills => Some(&mut self.trill_run),
                _ => None,
            };
            if let Some(run) = run {
                ui.label("In a row");
                ui.add(egui::DragValue::new(run).range(2..=32).suffix(" arrows"));
                ui.end_row();
            }
            if self.pattern == Pattern::Gallops {
                ui.label("One every");
                combo(ui, "gallop", &mut self.gallop_every, &GALLOP_EVERY);
                ui.end_row();
            }
            ui.label("Panels");
            combo(ui, "lanes", &mut self.lanes, &Lanes::ALL);
            ui.end_row();
            ui.label("Notes");
            if self.pattern == Pattern::Gallops {
                ui.horizontal(|ui| {
                    combo(ui, "gallop-gap", &mut self.gallop_gap, &GALLOP_GAP);
                    ui.label("gallops, the extra step");
                    combo(ui, "gallop-side", &mut self.gallop_side, &Side::ALL);
                });
            } else {
                combo(ui, "per-beat", &mut self.per_beat, &PER_BEAT);
            }
            ui.end_row();
            if self.pattern == Pattern::Gallops && self.gallop_gap == 12 {
                ui.label("Swing");
                ui.horizontal(|ui| {
                    ui.label("The extra step is");
                    combo(ui, "gallop-shift", &mut self.gallop_shift, &GALLOP_SHIFT);
                });
                ui.end_row();
            }
            ui.label("Measures");
            ui.add(egui::DragValue::new(&mut self.measures).range(2..=128));
            ui.end_row();
            ui.label("Extras");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.holds, "Holds");
                ui.checkbox(&mut self.mines, "Mines");
                ui.checkbox(&mut self.assist_tick, "Assist tick");
            });
            ui.end_row();
            ui.label("Step times");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.pad_times, "Compare with the pad's clock")
                    .on_hover_text(
                        "The master stamps each press and release itself, and the \
                         results show how much later the USB reports were.",
                    );
                ui.checkbox(&mut self.judge_by_pad, "Judge by it")
                    .on_hover_text(
                        "Time steps by the pad's stamp, not by when the report arrived.",
                    );
            });
            ui.end_row();
            ui.label("Chart");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.new_chart, "New each run");
                ui.label("Seed");
                ui.add_enabled(!self.new_chart, egui::DragValue::new(&mut self.seed));
            });
            ui.end_row();
            ui.label("Windows");
            ui.horizontal(|ui| {
                combo(ui, "windows", &mut self.preset, &Preset::ALL);
                let w = Windows::of(self.preset, self.custom);
                let inner = w.fa_plus.map_or(String::new(), |w| format!("{w:.1}, "));
                let tap: Vec<String> = w.tap.iter().map(|w| format!("{w:.1}")).collect();
                ui.weak(format!("±{inner}{} ms", tap.join(", ")));
            });
            ui.end_row();
            if self.preset == Preset::Custom {
                ui.label("");
                ui.horizontal(|ui| {
                    let mut inner = self.custom.fa_plus.is_some();
                    if ui.checkbox(&mut inner, "FA+").changed() {
                        self.custom.fa_plus = inner.then_some(15.0);
                    }
                    let windows = self.custom.fa_plus.iter_mut().chain(&mut self.custom.tap);
                    for w in windows {
                        ui.add(egui::DragValue::new(w).range(1.0..=300.0).speed(0.5));
                    }
                });
                ui.end_row();
            }
            ui.label("Speed");
            ui.add(
                egui::DragValue::new(&mut self.xmod)
                    .range(0.5..=8.0)
                    .speed(0.05)
                    .suffix("x"),
            );
            ui.end_row();
            if sim {
                ui.label("Autoplay");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.autoplay, "On");
                    ui.add_enabled_ui(self.autoplay, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.auto_late)
                                .range(-200.0..=200.0)
                                .suffix(" ms late"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut self.auto_spread)
                                .range(0.0..=100.0)
                                .suffix(" ms spread"),
                        );
                    });
                });
                ui.end_row();
            }
        });
    }

    /// The run on screen. Returns whether Stop was asked for.
    pub fn running(
        &self,
        ui: &mut egui::Ui,
        st: &State,
        pad: Option<&Pad>,
        visual_offset: f64,
    ) -> bool {
        let Some(play) = &st.play else {
            return false;
        };
        let judge = &play.judge;
        let at = engine::now().saturating_add_signed((-visual_offset * 1e6) as i64);
        let beat = st.song_ms(at).map_or(0.0, |ms| ms * st.grid.bpm / 60_000.0);
        let mut stop = false;
        ui.horizontal(|ui| {
            stop = ui
                .add(egui::Button::new("Stop (Esc)").min_size(vec2(90.0, 28.0)))
                .clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape));
            ui.label(format!("{} BPM", st.grid.bpm));
            faults(ui, st.faults);
        });
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            let width = (ui.available_width() - 260.0).clamp(300.0, 720.0);
            notefield::show(ui, judge, self.lanes, beat, self.xmod, width);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(240.0);
                match judge.latest {
                    Some(l) => {
                        let name = Grade::ALL[l.grade as usize].1;
                        ui.label(
                            RichText::new(name)
                                .size(30.0)
                                .strong()
                                .color(grade_colour(l.grade)),
                        );
                        ui.label(
                            RichText::new(l.offset.map_or(" ".into(), |o| {
                                let side = if o < 0.0 { "early" } else { "late" };
                                format!("{:.1} ms {side}", o.abs())
                            }))
                            .size(18.0),
                        );
                    }
                    None => {
                        ui.label(RichText::new("Ready").size(30.0));
                        ui.label(RichText::new(" ").size(18.0));
                    }
                }
                ui.label(RichText::new(format!("{} combo", judge.combo)).size(22.0));
                ui.add_space(16.0);
                padview::show(ui, pad, judge.held);
            });
        });
        stop
    }
}

fn faults(ui: &mut egui::Ui, f: Faults) {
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
}

/// A finished or stopped run.
pub struct Results {
    pub judge: Judge,
    pub faults: Faults,
    pub report: Report,
    /// The session's folder, or why it wasn't written.
    pub saved: Result<PathBuf, String>,
    /// The chart and tempo, to play again.
    pub notes: Arc<[Note]>,
    pub bpm: f64,
    /// What the run argues for, for the one pad it was of.
    pub suggestions: Vec<Suggestion>,
    /// The pad those are for.
    pub pad: Option<Pad>,
    /// A and B of a trial, and what was being tried.
    pub trial: Option<Trial>,
    /// The pad's own step times against the reports'.
    pub pad_clock: Option<Comparison>,
    /// Which of the two judged.
    pub judged_by_pad: bool,
}

/// What an A/B trial found.
pub struct Trial {
    pub tried: Suggestion,
    pub a: Report,
    pub b: Report,
    pub misses: (usize, usize),
    /// Why the comparison can't be trusted, if so.
    pub failed: Option<String>,
    pub complete: bool,
}

/// What was asked for on the results.
pub enum Ask {
    Try(Suggestion),
    Keep(Suggestion),
}

impl Results {
    pub fn show(&self, ui: &mut egui::Ui) -> Option<Ask> {
        let j = &self.judge;
        ui.strong("Last run");
        egui::Grid::new("results").num_columns(2).show(ui, |ui| {
            for (grade, name) in Grade::ALL {
                if grade == Grade::FantasticPlus && j.windows.fa_plus.is_none() {
                    continue;
                }
                ui.colored_label(grade_colour(grade), name);
                ui.label(j.counts[grade as usize].to_string());
                ui.end_row();
            }
            let mut row = |name: &str, value: String| {
                ui.label(name);
                ui.label(value);
                ui.end_row();
            };
            row("Max combo", j.max_combo.to_string());
            row(
                "Holds held",
                format!("{} of {}", j.holds_held, j.holds_held + j.holds_dropped),
            );
            row("Mines hit", j.mines_hit.to_string());
            let s = self.report.timing;
            row(
                "Timing",
                format!("mean {:+.1} ms, spread (sd) {:.1} ms", s.mean, s.sd),
            );
        });
        let ask = match &self.trial {
            Some(trial) => trial.show(ui),
            None => {
                self.diagnosis(ui);
                self.suggested(ui)
            }
        };
        self.pad_clock(ui);
        faults(ui, self.faults);
        match &self.saved {
            Ok(dir) => {
                ui.horizontal(|ui| {
                    ui.weak(format!("Saved to {}", dir.display()));
                    if ui.button("Show folder").clicked()
                        && let Err(e) = std::process::Command::new(OPEN).arg(dir).spawn()
                    {
                        eprintln!("can't open {}: {e}", dir.display());
                    }
                });
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("Not saved: {e}"));
            }
        }
        ask
    }

    /// The pad's clock against the reports'.
    fn pad_clock(&self, ui: &mut egui::Ui) {
        let Some(c) = &self.pad_clock else {
            return;
        };
        ui.add_space(10.0);
        ui.strong("Pad clock");
        ui.label(if self.judged_by_pad {
            "This run was judged by the pad's own step times."
        } else {
            "This run was judged by when the reports arrived."
        });
        if c.paired == 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "No step was seen both ways, so there is nothing to compare.",
            );
            return;
        }
        egui::Grid::new("pad-clock").num_columns(2).show(ui, |ui| {
            let spread = |s: &super::devtime::Spread| {
                format!(
                    "median {:.2}, p95 {:.2}, max {:.2} ms (sd {:.2}, n {})",
                    s.median, s.p95, s.max, s.sd, s.n
                )
            };
            ui.label("Report after the step");
            ui.label(spread(&c.report_delay));
            ui.end_row();
            ui.label("Vendor packet after");
            ui.label(spread(&c.packet_delay));
            ui.end_row();
            for (i, q) in c.sync.iter().enumerate() {
                ui.label(if c.sync.len() > 1 {
                    format!("Clock match, pad {}", i + 1)
                } else {
                    "Clock match".to_owned()
                });
                ui.label(format!(
                    "{} probes, best round trip {:.0} us, scatter {:.0} us, drift {:+.0} ppm",
                    q.bursts, q.best_round_trip_us, q.residual_us, q.drift_ppm
                ));
                ui.end_row();
            }
        });
        let loose = c.unmatched_reports + c.unmatched_pad;
        if loose + c.lost as usize + c.resyncs > 0 {
            ui.weak(format!(
                "Not matched: {} report changes, {} pad edges. Lost by the master: {}. \
                 Noticed late by the master: {}.",
                c.unmatched_reports, c.unmatched_pad, c.lost, c.resyncs
            ));
        }
    }

    fn suggested(&self, ui: &mut egui::Ui) -> Option<Ask> {
        ui.add_space(10.0);
        ui.strong("Suggestions");
        if let Some(note) = suggest::offset_note(&self.report) {
            ui.label(note);
        }
        if self.pad.is_none() {
            ui.weak("Choose one pad to get suggestions.");
            return None;
        }
        if self.suggestions.is_empty() {
            ui.label("No config change suggested.");
        }
        let mut ask = None;
        for s in &self.suggestions {
            ui.label(RichText::new(&s.what).strong());
            ui.label(&s.why);
            ui.horizontal(|ui| {
                if ui.button("Try it (A/B)").clicked() {
                    ask = Some(Ask::Try(s.clone()));
                }
                if ui.button("Keep it").clicked() {
                    ask = Some(Ask::Keep(s.clone()));
                }
            });
        }
        if !self.suggestions.is_empty() {
            ui.weak(
                "A/B plays this chart four times, A B A B, with the change on in B. \
                 Nothing is saved.",
            );
        }
        ask
    }

    /// Each arrow's timing, then what looks wrong.
    fn diagnosis(&self, ui: &mut egui::Ui) {
        let r = &self.report;
        ui.add_space(10.0);
        ui.strong("Each arrow");
        egui::Grid::new("arrows").num_columns(5).show(ui, |ui| {
            for heading in ["", "Mean", "Spread (sd)", "Missed", "Early to late, ±50 ms"] {
                ui.weak(heading);
            }
            ui.end_row();
            for a in &r.arrows {
                ui.label(NAMES[usize::from(a.panel)]);
                ui.label(format!("{:+.1} ms", a.timing.mean));
                ui.label(format!("{:.1} ms", a.timing.sd));
                ui.label(a.missed.to_string());
                histogram(ui, &a.histogram);
                ui.end_row();
            }
        });

        ui.add_space(10.0);
        ui.strong("Things to look at");
        let f = &r.footswitches;
        if f.pairs > 0 {
            ui.label(format!(
                "Footswitches: {} reached, {} merged, {} late. Second foot: {:+.1} ms mean, {:.1} ms sd.",
                f.pairs,
                f.merged.len(),
                f.late.len(),
                f.second.mean,
                f.second.sd,
            ));
        }
        finding(
            ui,
            "Footswitches merged (the panel never let go)",
            f.merged.iter().map(|m| m.0),
        );
        finding(ui, "Footswitches late", f.late.iter().map(|m| m.0));
        finding(
            ui,
            &format!("Pressed again within {QUICK_MS:.0} ms of a release"),
            r.quick.iter().map(|q| q.0),
        );
        finding(
            ui,
            "Footswitch re-press fired",
            r.repressed.iter().map(|q| q.0),
        );
        finding(
            ui,
            "Re-press fired where no note asked",
            r.repressed.iter().filter(|q| q.2).map(|q| q.0),
        );
        finding(ui, "Holds dropped", r.dropped_holds.iter().map(|h| h.0));
        if f.merged.is_empty()
            && f.late.is_empty()
            && r.quick.is_empty()
            && r.repressed.is_empty()
            && r.dropped_holds.is_empty()
        {
            ui.label("Nothing.");
        }
        if !r.ghosts.is_empty() {
            ui.weak(format!(
                "Extra steps, not counted against you: {}.",
                r.ghosts.len()
            ));
        }
    }
}

impl Trial {
    fn show(&self, ui: &mut egui::Ui) -> Option<Ask> {
        ui.add_space(10.0);
        ui.strong(format!("A/B: {}", self.tried.what));
        if let Some(e) = &self.failed {
            ui.colored_label(ui.visuals().error_fg_color, format!("Don't compare: {e}."));
        }
        if !self.complete {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Stopped early, so A and B didn't get the same notes.",
            );
        }
        let (a, b) = (&self.a, &self.b);
        egui::Grid::new("trial").num_columns(3).show(ui, |ui| {
            let mut row = |name: &str, a: String, b: String| {
                ui.label(name);
                ui.label(a);
                ui.label(b);
                ui.end_row();
            };
            row("", "A: as it was".into(), "B: changed".into());
            row(
                "Missed",
                self.misses.0.to_string(),
                self.misses.1.to_string(),
            );
            let count = |r: &Report| {
                let f = &r.footswitches;
                [
                    format!("{} of {}", f.merged.len(), f.pairs),
                    f.late.len().to_string(),
                    r.quick.len().to_string(),
                    r.repressed.iter().filter(|x| x.2).count().to_string(),
                    r.ghosts.len().to_string(),
                    format!("{:+.1} ms", r.timing.mean),
                    format!("{:.1} ms", r.timing.sd),
                ]
            };
            let names = [
                "Footswitches merged",
                "Footswitches late",
                "Quick re-presses",
                "Unasked re-presses",
                "Extra steps",
                "Mean",
                "Spread (sd)",
            ];
            for ((name, a), b) in names.into_iter().zip(count(a)).zip(count(b)) {
                row(name, a, b);
            }
        });
        ui.button("Keep the change")
            .clicked()
            .then(|| Ask::Keep(self.tried.clone()))
    }
}

/// A count, and which panels it was on; nothing if there were none.
fn finding(ui: &mut egui::Ui, what: &str, panels: impl Iterator<Item = u8>) {
    let mut counts = [0u32; 9];
    for p in panels {
        counts[usize::from(p)] += 1;
    }
    let total: u32 = counts.iter().sum();
    if total == 0 {
        return;
    }
    let each: Vec<String> = NAMES
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    ui.label(format!("{what}: {total} ({})", each.join(", ")));
}

fn histogram(ui: &mut egui::Ui, bins: &[u32; BINS]) {
    let (rect, _) = ui.allocate_exact_size(vec2(BINS as f32 * 9.0, 28.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let tallest = bins.iter().copied().max().unwrap_or(0).max(1) as f32;
    for (i, &n) in bins.iter().enumerate() {
        let left = rect.left() + i as f32 * 9.0;
        let top = rect.bottom() - n as f32 / tallest * rect.height();
        painter.rect_filled(
            egui::Rect::from_min_max(pos2(left + 1.0, top), pos2(left + 8.0, rect.bottom())),
            0.0,
            ui.visuals().text_color(),
        );
    }
    painter.vline(
        rect.center().x,
        rect.y_range(),
        egui::Stroke::new(1.0, ui.visuals().warn_fg_color),
    );
}

/// A drop-down over `all`'s values and names.
fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, value: &mut T, all: &[(T, &str)]) {
    let name = all.iter().find(|a| a.0 == *value).map_or("", |a| a.1);
    egui::ComboBox::from_id_salt(id)
        .selected_text(name)
        .show_ui(ui, |ui| {
            for &(v, name) in all {
                ui.selectable_value(value, v, name);
            }
        });
}
