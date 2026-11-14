//! Sensors: every pad's sensors live, with their thresholds, and the editor.
//! The groups list is the simple view; selecting sensors in the grids (click,
//! shift-click) is the power view, and any selection can be saved as a group.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use krakenpad::{CAL_MAX, NUM_CHANNELS, NUM_PANELS, Pad, PadConfig, PadSnapshot};

use crate::groups::{self, CHANNEL_NAMES, DRAW_ORDER, Edit, Group, Sensors, Spread};
use crate::overview::NAMES;

const CELL: Vec2 = Vec2::new(112.0, 124.0);
const GAP: f32 = 6.0;
const BAR_W: f32 = 18.0;
const SLIDER_W: f32 = 340.0;
const NUDGE: i32 = 10;

#[derive(Default)]
pub struct SensorsPage {
    /// Named groups, kept on this PC (`App::save`).
    pub groups: Vec<Group>,
    selection: Sensors,
    /// The pad the selection and the editor act on.
    target: Option<u8>,
    every_pad: bool,
    new_group: String,
    error: Option<String>,
}

impl SensorsPage {
    pub fn new(groups: Vec<Group>) -> Self {
        SensorsPage {
            groups,
            ..Default::default()
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pads: &[Pad]) {
        ui.heading("Sensors");
        ui.add_space(8.0);
        if pads.is_empty() {
            ui.label("No pads found.");
            return;
        }
        if !pads.iter().any(|p| Some(p.player()) == self.target) {
            self.target = Some(pads[0].player());
            self.selection = 0;
        }
        let target = self.target.unwrap();

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(12.0);
            for pad in pads {
                let highlight = if self.every_pad || pad.player() == target {
                    self.selection
                } else {
                    0
                };
                if let Some(click) = pad_card(ui, pad, highlight) {
                    self.click(pad.player(), click, ui.input(|i| i.modifiers));
                }
            }
        });

        ui.add_space(12.0);
        ui.separator();
        let Some(pad) = pads.iter().find(|p| p.player() == target) else {
            return;
        };
        let Some(config) = pad.config() else {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "This master speaks another config format: update the app or the master.",
            );
            return;
        };
        let mut edit: Option<(Sensors, Edit)> = None;

        ui.horizontal(|ui| {
            ui.label("Editing");
            for p in pads {
                let b =
                    egui::Button::selectable(p.player() == target, format!("P{}", p.player() + 1));
                if ui.add(b).clicked() && p.player() != target {
                    self.target = Some(p.player());
                    self.selection = 0;
                }
            }
            if pads.len() > 1 {
                ui.checkbox(&mut self.every_pad, "Apply edits to every pad");
            }
        });
        ui.add_space(6.0);

        egui::Grid::new("groups")
            .num_columns(5)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.weak("Group");
                ui.horizontal(|ui| {
                    ui.weak("release");
                    ui.colored_label(release_color(ui), "●");
                    ui.weak("press");
                    ui.colored_label(press_color(ui), "●");
                });
                ui.weak("Release");
                ui.weak("Press");
                ui.end_row();

                let built_in = groups::built_in();
                let mut remove = None;
                for (i, g) in built_in.iter().chain(self.groups.iter()).enumerate() {
                    let custom = i >= built_in.len();
                    let selected = self.selection == g.sensors && g.sensors != 0;
                    if ui.selectable_label(selected, &g.name).clicked() {
                        self.selection = g.sensors;
                    }
                    if let Some(e) = threshold_row(ui, ("group", i), &config, g.sensors) {
                        edit = Some((g.sensors, e));
                    }
                    if custom && ui.small_button("✕").on_hover_text("Delete group").clicked() {
                        remove = Some(i - built_in.len());
                    }
                    ui.end_row();
                }
                if let Some(i) = remove {
                    self.groups.remove(i);
                }

                if self.selection != 0 {
                    ui.strong(format!("Selection ({})", self.selection.count_ones()));
                    if let Some(e) = threshold_row(ui, "selection", &config, self.selection) {
                        edit = Some((self.selection, e));
                    }
                    ui.end_row();
                }
            });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Select every");
            for ch in DRAW_ORDER {
                if ui.button(CHANNEL_NAMES[ch]).clicked() {
                    self.selection = groups::channel(ch);
                }
            }
            ui.label("sensor");
            if ui.button("Clear").clicked() {
                self.selection = 0;
            }
            ui.add_space(16.0);
            ui.add_enabled_ui(self.selection != 0, |ui| {
                ui.label("Save the selection as");
                ui.add(egui::TextEdit::singleline(&mut self.new_group).desired_width(140.0));
                let name = self.new_group.trim().to_string();
                if ui
                    .add_enabled(!name.is_empty(), egui::Button::new("Save group"))
                    .clicked()
                {
                    self.groups.retain(|g| g.name != name);
                    self.groups.push(Group {
                        name,
                        sensors: self.selection,
                    });
                    self.new_group.clear();
                }
            });
        });
        ui.weak("Click a sensor to select it, shift-click to add or remove one; click a panel's name for all four.");

        if let Some((sensors, e)) = edit {
            self.error = None;
            for p in pads
                .iter()
                .filter(|p| self.every_pad || p.player() == target)
            {
                if let Some(mut c) = p.config() {
                    groups::apply(&mut c, sensors, e);
                    if let Err(err) = p.queue_config(&c) {
                        self.error = Some(format!("P{}: {err}", p.player() + 1));
                    }
                }
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
    }

    fn click(&mut self, player: u8, click: Sensors, m: egui::Modifiers) {
        if Some(player) != self.target {
            self.target = Some(player);
            self.selection = 0;
        }
        if m.shift || m.command {
            self.selection ^= click;
        } else {
            self.selection = click;
        }
    }
}

fn press_color(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

fn release_color(ui: &egui::Ui) -> Color32 {
    ui.visuals().text_color().gamma_multiply(0.7)
}

/// One pad: its name, its save state and its 3×3 panels. Returns the sensors
/// a click picked.
fn pad_card(ui: &mut egui::Ui, pad: &Pad, highlight: Sensors) -> Option<Sensors> {
    let s = pad.snapshot();
    let config = pad.config();
    let mut picked = None;
    egui::Frame::group(ui.style())
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("P{}", s.player + 1))
                            .heading()
                            .strong(),
                    );
                    if pad.config_pending() {
                        ui.weak("Saving…");
                    } else if let Some(e) = pad.last_config_error() {
                        ui.colored_label(ui.visuals().error_fg_color, format!("Save failed: {e}"));
                    } else {
                        ui.weak("Saved");
                    }
                });
                let side = Vec2::new(3.0 * CELL.x + 2.0 * GAP, 3.0 * CELL.y + 2.0 * GAP);
                let (grid, _) = ui.allocate_exact_size(side, Sense::hover());
                for p in 0..NUM_PANELS {
                    let min = grid.min
                        + Vec2::new(
                            (p % 3) as f32 * (CELL.x + GAP),
                            (p / 3) as f32 * (CELL.y + GAP),
                        );
                    let rect = Rect::from_min_size(min, CELL);
                    if let Some(c) = panel_cell(ui, &s, config.as_ref(), p, rect, highlight) {
                        picked = Some(c);
                    }
                }
            });
        });
    picked
}

fn panel_cell(
    ui: &mut egui::Ui,
    s: &PadSnapshot,
    config: Option<&PadConfig>,
    p: usize,
    rect: Rect,
    highlight: Sensors,
) -> Option<Sensors> {
    let v = ui.visuals().clone();
    let panel = &s.panels[p];
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 6.0, v.faint_bg_color);
    painter.rect_stroke(
        rect,
        6.0,
        v.widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );

    let mut picked = None;
    let title = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 22.0));
    let title_resp = ui
        .interact(
            title,
            egui::Id::unique(("sensor-panel", s.player, p)),
            Sense::click(),
        )
        .on_hover_text("Select this panel's four sensors");
    if title_resp.clicked() {
        picked = Some(groups::panel(p));
    }
    painter.text(
        title.center(),
        Align2::CENTER_CENTER,
        NAMES[p],
        FontId::proportional(14.0),
        if title_resp.hovered() {
            v.strong_text_color()
        } else {
            v.text_color()
        },
    );
    if !panel.present {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "not answering",
            FontId::proportional(11.0),
            v.weak_text_color(),
        );
        return picked;
    }

    let sample = panel.sample;
    let cal = sample.map(|x| x.calibrated());
    let bars_w = NUM_CHANNELS as f32 * BAR_W + (NUM_CHANNELS - 1) as f32 * 6.0;
    let left = rect.center().x - bars_w / 2.0;
    let top = title.bottom() + 2.0;
    let bottom = rect.bottom() - 18.0;
    let scale = |value: f32| bottom - (value / CAL_MAX as f32).clamp(0.0, 1.0) * (bottom - top);
    for (i, &ch) in DRAW_ORDER.iter().enumerate() {
        let x = left + i as f32 * (BAR_W + 6.0);
        let bar = Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + BAR_W, bottom));
        let c = config.map(|c| c.panels[p].channels[ch]);
        let populated = c.is_none_or(|c| c.populated);
        let value = cal.and_then(|v| v[ch]).unwrap_or(0).max(0) as f32;
        let pressed = sample.is_some_and(|x| x.pressed >> ch & 1 != 0);

        painter.rect_filled(bar, 2.0, v.extreme_bg_color);
        if populated {
            let fill = Rect::from_min_max(Pos2::new(bar.left(), scale(value)), bar.max);
            let color = if pressed {
                v.selection.bg_fill
            } else {
                v.text_color().gamma_multiply(0.35)
            };
            painter.rect_filled(fill, 2.0, color);
            if let Some(c) = c {
                painter.hline(
                    bar.x_range(),
                    scale(c.release as f32),
                    Stroke::new(1.0, release_color(ui)),
                );
                painter.hline(
                    bar.x_range(),
                    scale(c.press as f32),
                    Stroke::new(2.0, press_color(ui)),
                );
            }
        }
        if highlight & groups::sensor(p, ch) != 0 {
            painter.rect_stroke(
                bar.expand(2.0),
                3.0,
                Stroke::new(2.0, v.selection.stroke.color),
                StrokeKind::Outside,
            );
        }
        painter.text(
            Pos2::new(bar.center().x, rect.bottom() - 9.0),
            Align2::CENTER_CENTER,
            CHANNEL_NAMES[ch],
            FontId::proportional(11.0),
            if populated {
                v.text_color()
            } else {
                v.weak_text_color()
            },
        );

        let hit = Rect::from_min_max(bar.min, Pos2::new(bar.max.x, rect.bottom()));
        let resp = ui
            .interact(
                hit,
                egui::Id::unique(("sensor", s.player, p, ch)),
                Sense::click(),
            )
            .on_hover_ui(|ui| {
                ui.strong(format!("{} {}", NAMES[p], CHANNEL_NAMES[ch]));
                if !populated {
                    ui.label("Not populated: no sensor fitted, per the config");
                }
                match (sample, cal.and_then(|v| v[ch])) {
                    (Some(x), Some(cv)) => {
                        ui.label(format!(
                            "{cv} calibrated (raw {}, tare {})",
                            x.raw[ch], x.tare[ch]
                        ));
                    }
                    (Some(x), None) => {
                        ui.label(format!("raw {} (no tare from the panel)", x.raw[ch]));
                    }
                    _ => {
                        ui.label("No telemetry yet");
                    }
                }
                if let Some(c) = c {
                    ui.label(format!("Press {} · release {}", c.press, c.release));
                }
                if pressed {
                    ui.label("Pressed");
                }
            });
        if resp.clicked() {
            picked = Some(groups::sensor(p, ch));
        }
    }
    picked
}

/// The double slider, then the two values and the nudge buttons, for one
/// set of sensors. Returns the edit made, if any.
fn threshold_row(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    config: &PadConfig,
    sensors: Sensors,
) -> Option<Edit> {
    let Some(sp) = groups::spread(config, sensors) else {
        ui.weak("no populated sensors");
        ui.label("");
        ui.label("");
        return None;
    };
    let mut edit = double_slider(ui, egui::Id::unique(("slider", &id)), &sp);

    let mut release = sp.release.2;
    let r = ui.add(
        egui::DragValue::new(&mut release)
            .range(0..=CAL_MAX - 1)
            .custom_formatter(move |v, _| mixed(v, sp.release)),
    );
    if r.changed() {
        edit = Some(Edit::Release(release));
    }
    let mut press = sp.press.2;
    let r = ui.add(
        egui::DragValue::new(&mut press)
            .range(1..=CAL_MAX)
            .custom_formatter(move |v, _| mixed(v, sp.press)),
    );
    if r.changed() {
        edit = Some(Edit::Press(press));
    }
    ui.horizontal(|ui| {
        if ui
            .small_button(format!("−{NUDGE}"))
            .on_hover_text("Lighter: both thresholds down, keeping differences")
            .clicked()
        {
            edit = Some(Edit::Shift(-NUDGE));
        }
        if ui
            .small_button(format!("+{NUDGE}"))
            .on_hover_text("Firmer: both thresholds up, keeping differences")
            .clicked()
        {
            edit = Some(Edit::Shift(NUDGE));
        }
    });
    edit
}

/// A value, or its range when the sensors differ.
fn mixed(v: f64, (lo, hi, _): (u16, u16, u16)) -> String {
    if lo == hi {
        format!("{v:.0}")
    } else {
        format!("{lo}–{hi}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Press,
    Release,
}

/// Release and press on one track, 0–1000. Where sensors differ, a band shows
/// the spread and the handle sits at the mean; dragging sets them all.
fn double_slider(ui: &mut egui::Ui, id: egui::Id, sp: &Spread) -> Option<Edit> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(SLIDER_W, 20.0), Sense::click_and_drag());
    let x_of = |v: u16| rect.left() + v as f32 / CAL_MAX as f32 * rect.width();
    let value_at = |x: f32| {
        ((x - rect.left()) / rect.width() * CAL_MAX as f32)
            .round()
            .clamp(0.0, CAL_MAX as f32) as u16
    };
    let (press_x, release_x) = (x_of(sp.press.2), x_of(sp.release.2));
    let v = ui.visuals().clone();
    let (press_c, release_c) = (press_color(ui), release_color(ui));

    let painter = ui.painter();
    let y = rect.center().y;
    painter.rect_filled(
        Rect::from_x_y_ranges(rect.x_range(), y - 2.0..=y + 2.0),
        2.0,
        v.widgets.inactive.bg_fill,
    );
    painter.rect_filled(
        Rect::from_x_y_ranges(release_x..=press_x, y - 2.0..=y + 2.0),
        2.0,
        v.selection.bg_fill,
    );
    for ((lo, hi, _), c) in [(sp.release, release_c), (sp.press, press_c)] {
        if lo != hi {
            painter.rect_filled(
                Rect::from_x_y_ranges(x_of(lo)..=x_of(hi), y - 7.0..=y + 7.0),
                3.0,
                c.gamma_multiply(0.3),
            );
        }
    }
    painter.circle_filled(Pos2::new(release_x, y), 6.0, release_c);
    painter.circle_filled(Pos2::new(press_x, y), 7.0, press_c);

    let pos = resp.interact_pointer_pos()?;
    let nearest = if (pos.x - press_x).abs() <= (pos.x - release_x).abs() {
        Handle::Press
    } else {
        Handle::Release
    };
    let handle = if resp.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, nearest));
        nearest
    } else if resp.dragged() {
        ui.data(|d| d.get_temp(id)).unwrap_or(nearest)
    } else if resp.clicked() {
        nearest
    } else {
        return None;
    };
    let value = value_at(pos.x);
    Some(match handle {
        Handle::Press => Edit::Press(value.max(1)),
        Handle::Release => Edit::Release(value.min(CAL_MAX - 1)),
    })
}
