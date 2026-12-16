//! The Tester page's play mode: choosing a chart, the run itself and what came
//! of it.

use std::sync::Arc;

use eframe::egui::{self, RichText, vec2};
use krakenpad::Pad;
use serde::{Deserialize, Serialize};

use super::autoplay;
use super::beats;
use super::chart::{Lanes, Note};
use super::engine::{self, Faults, PlaySetup, State};
use super::judge::{Grade, Judge, Preset, Windows};
use super::notefield::{self, grade_colour};
use super::padview;
use super::patterns::{Pattern, Spec, generate};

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
    holds: bool,
    mines: bool,
    seed: u64,
    /// The next run has a new chart.
    new_chart: bool,
    preset: Preset,
    custom: Windows,
    xmod: f32,
    assist_tick: bool,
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
            holds: false,
            mines: false,
            seed: 1,
            new_chart: true,
            preset: Preset::FaPlus15,
            custom: Windows::default(),
            xmod: 1.5,
            assist_tick: false,
            autoplay: true,
            auto_late: 10.0,
            auto_spread: 5.0,
        }
    }
}

const GALLOP_EVERY: [(u32, &str); 5] = [
    (48, "1 beat"),
    (72, "1½ beats"),
    (96, "2 beats"),
    (144, "3 beats"),
    (192, "4 beats"),
];

const PER_BEAT: [(u32, &str); 5] = [
    (1, "4th"),
    (2, "8th"),
    (3, "12th"),
    (4, "16th"),
    (6, "24th"),
];

impl PlaySettings {
    /// A chart and how to judge it. `sim` allows the autoplayer.
    pub fn setup(&mut self, bpm: f64, offset_ms: f64, pad: Option<String>, sim: bool) -> PlaySetup {
        if self.new_chart {
            self.seed = engine::now() % 100_000;
        }
        let notes: Arc<[Note]> = generate(&Spec {
            pattern: self.pattern,
            lanes: self.lanes,
            per_beat: self.per_beat,
            measures: self.measures,
            run: match self.pattern {
                Pattern::Jacks => self.jack_run,
                Pattern::Trills => self.trill_run,
                _ => self.switch_run,
            },
            gallop_every: self.gallop_every,
            holds: self.holds,
            mines: self.mines,
            seed: self.seed,
        })
        .into();
        let autoplay = (sim && self.autoplay)
            .then(|| autoplay::play(&notes, bpm, self.auto_late, self.auto_spread, self.seed));
        PlaySetup {
            notes,
            windows: Windows::of(self.preset, self.custom),
            offset_ms,
            pad,
            assist_tick: self.assist_tick,
            autoplay,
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
                ui.weak("Pairs a 16th apart");
            } else {
                combo(ui, "per-beat", &mut self.per_beat, &PER_BEAT);
            }
            ui.end_row();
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
}

impl Results {
    pub fn show(&self, ui: &mut egui::Ui) {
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
            row("Extra presses", j.strays.to_string());
            let s = beats::stats(j.offsets());
            row(
                "Timing",
                format!("mean {:+.1} ms, spread (sd) {:.1} ms", s.mean, s.sd),
            );
        });
        faults(ui, self.faults);
    }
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
