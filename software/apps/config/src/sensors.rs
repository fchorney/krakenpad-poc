//! Sensors: every pad's sensors live, with their thresholds, and the editor.
//! The groups list is the simple view; selecting sensors in the grids (click,
//! shift-click) is the power view, and any selection can be saved as a group.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use krakenpad::{
    CAL_MAX, GROUP_NAME_LEN, MAX_GROUPS, NUM_CHANNELS, NUM_PANELS, Pad, PadConfig, PadSnapshot,
};

use crate::groups::{self, CHANNEL_NAMES, DRAW_ORDER, Edit, Group, Sensors, Spread, Use};
use crate::overview::NAMES;
use crate::presets::{Marks, PresetBar};

const CELL_W: f32 = 112.0;
/// A panel's height shrinks with the window, between these, so the sliders
/// keep some room.
const CELL_H: (f32, f32) = (86.0, 124.0);
/// Roughly what a pad card and the editor need besides the panels themselves,
/// with five group rows showing.
const BELOW_PANELS: f32 = 390.0;
const NAME_W: f32 = 170.0;
/// Wide enough for the longest range, "1000–1000", so nothing after it moves.
const VALUE_W: f32 = 82.0;
const GAP: f32 = 6.0;
const BAR_W: f32 = 18.0;
const SLIDER_W: f32 = 340.0;
const NUDGE: i32 = 10;
/// The narrowest range the view can be zoomed to.
const MIN_VIEW: u16 = 50;
/// When a pad connects, the view is fitted to its thresholds with this much
/// either side.
const VIEW_MARGIN: u16 = 25;

/// The part of the 0–1000 scale the bars and sliders show: (bottom, top).
type View = (u16, u16);

#[derive(Default)]
pub struct SensorsPage {
    /// Keep the view fitted to the thresholds. Kept on this PC.
    pub auto_view: bool,
    view: View,
    /// Players whose thresholds the view has been fitted to.
    fitted: Vec<u8>,
    drag: Option<Drag>,
    selection: Sensors,
    /// The pad the selection and the editor act on.
    target: Option<u8>,
    every_pad: bool,
    new_group: String,
    error: Option<String>,
    presets: PresetBar,
}

/// A slider drag in progress. Moves are applied to the thresholds as they
/// were when it began, so dragging back restores them.
struct Drag {
    slider: egui::Id,
    handle: Handle,
    /// The handle's value at the start.
    from: u16,
    /// Move the sensors together (All) instead of setting each to the value.
    relative: bool,
    /// Each edited pad's config at the start.
    configs: Vec<(u8, PadConfig)>,
}

/// The lowest release and highest press on any of the pads.
fn threshold_bounds(pads: &[Pad]) -> Option<(u16, u16)> {
    pads.iter()
        .filter_map(Pad::config)
        .filter_map(|c| groups::spread(&c, groups::ALL))
        .map(|s| (s.release.0, s.press.1.max(s.repress.1)))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

impl SensorsPage {
    pub fn new(auto_view: bool, current_presets: Marks) -> Self {
        SensorsPage {
            auto_view,
            presets: PresetBar::new(current_presets),
            ..Default::default()
        }
    }

    /// The preset last applied to each pad, to keep on this PC.
    pub fn current_presets(&self) -> &Marks {
        self.presets.current()
    }

    /// With Auto, the view follows the thresholds. Without it, the view is
    /// fitted when a pad appears and only widens to keep them inside.
    /// Neither happens during a drag: the scale would move under the pointer.
    fn update_view(&mut self, pads: &[Pad]) {
        let players: Vec<u8> = pads
            .iter()
            .filter(|p| p.config().is_some())
            .map(Pad::player)
            .collect();
        let new = players.iter().any(|p| !self.fitted.contains(p));
        self.fitted = players;
        let Some((lo, hi)) = threshold_bounds(pads) else {
            if self.view.1 == 0 {
                self.view = (0, CAL_MAX);
            }
            return;
        };
        if new || (self.auto_view && self.drag.is_none()) {
            self.view = (
                lo.saturating_sub(VIEW_MARGIN),
                (hi + VIEW_MARGIN).min(CAL_MAX),
            );
        } else if self.drag.is_none() {
            // An edit can move a threshold past the view's end.
            self.view = (self.view.0.min(lo), self.view.1.max(hi));
        }
    }

    /// The config was changed elsewhere in the app.
    pub fn forget_undo(&mut self) {
        self.presets.forget_undo();
    }

    pub fn show(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, pads: &[Pad]) {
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

        if !ui.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }
        self.update_view(pads);

        // The handles stop at the outermost thresholds, so nothing is hidden.
        let (lowest, highest) = threshold_bounds(pads).unwrap_or((CAL_MAX, 0));
        let lo_max = lowest.min(self.view.1.saturating_sub(MIN_VIEW));
        let hi_min = highest.max(self.view.0 + MIN_VIEW).min(CAL_MAX);
        let mut slider_left = 0.0;
        let row_left = ui.cursor().left();
        ui.horizontal(|ui| {
            ui.label("View");
            ui.checkbox(&mut self.auto_view, "Auto")
                .on_hover_text(format!(
                    "Keep the view fitted to the thresholds, {VIEW_MARGIN} either side"
                ));
            let manual = !self.auto_view;
            ui.add_enabled(
                manual,
                egui::DragValue::new(&mut self.view.0)
                    .range(0..=lo_max)
                    .update_while_editing(false),
            );
            slider_left = ui.cursor().left();
            ui.add_enabled_ui(manual, |ui| {
                range_slider(ui, &mut self.view, lo_max, hi_min)
            });
            ui.add_enabled(
                manual,
                egui::DragValue::new(&mut self.view.1)
                    .range(hi_min..=CAL_MAX)
                    .update_while_editing(false),
            );
        });
        ui.horizontal(|ui| {
            ui.add_space((slider_left - row_left - ui.spacing().item_spacing.x).max(0.0));
            ui.weak("Adjust threshold view");
        });
        // Read after the controls: everything below follows them as they move.
        let shown = self.view;
        ui.add_space(6.0);

        let cell = Vec2::new(
            CELL_W,
            ((ui.available_height() - BELOW_PANELS) / 3.0).clamp(CELL_H.0, CELL_H.1),
        );
        egui::ScrollArea::horizontal()
            .id_salt("pads")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for pad in pads {
                        let highlight = if self.every_pad || pad.player() == target {
                            self.selection
                        } else {
                            0
                        };
                        if let Some(click) = pad_card(ui, pad, cell, shown, highlight) {
                            self.click(pad.player(), click, ui.input(|i| i.modifiers));
                        }
                    }
                });
            });

        ui.add_space(4.0);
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
        let mut edit: Option<(Sensors, Change)> = None;
        let groups_on_pad = pad.sensor_groups();
        let mut new_groups = None;
        let mut new_use = None;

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
            ui.add_space(16.0);
            ui.add_enabled_ui(self.selection != 0, |ui| {
                ui.label("Selected sensors:");
                let now = groups::common_use(&config, self.selection);
                for (to, label, tip) in [
                    (Use::On, "On", "Fitted and used for presses"),
                    (
                        Use::Off,
                        "Off",
                        "Fitted and still read, but ignored for presses",
                    ),
                    (Use::NotFitted, "No sensor", "Nothing on the connector"),
                ] {
                    let b = egui::Button::selectable(now == Some(to), label);
                    if ui.add(b).on_hover_text(tip).clicked() {
                        new_use = Some(to);
                    }
                }
            });
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        });

        let targets: Vec<&Pad> = pads
            .iter()
            .filter(|p| self.every_pad || p.player() == target)
            .collect();
        self.presets.show(ui, frame, pads, pad, &targets);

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
            let Some(custom) = &groups_on_pad else {
                ui.weak("Update the master's firmware to save groups on the pad.");
                return;
            };
            ui.add_enabled_ui(self.selection != 0, |ui| {
                ui.label("Save the selection as");
                ui.add(egui::TextEdit::singleline(&mut self.new_group).desired_width(140.0));
                let name = self.new_group.trim().to_string();
                let mut list = custom.clone();
                list.retain(|g| g.name != name);
                let fits = name.len() <= GROUP_NAME_LEN && list.len() < MAX_GROUPS;
                if ui
                    .add_enabled(!name.is_empty() && fits, egui::Button::new("Save group"))
                    .on_disabled_hover_text(format!(
                        "Up to {MAX_GROUPS} groups, names up to {GROUP_NAME_LEN} characters"
                    ))
                    .clicked()
                {
                    list.push(Group {
                        name,
                        sensors: self.selection,
                    });
                    new_groups = Some(list);
                    self.new_group.clear();
                }
            });
        });
        ui.weak("Click a sensor to select it, shift-click to add or remove one; click a panel's name for all four.");
        ui.add_space(6.0);

        row(
            ui,
            |ui| {
                ui.weak("Group");
            },
            |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(SLIDER_W, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(SLIDER_W);
                        ui.weak("release");
                        ui.colored_label(release_color(ui), "●");
                        ui.weak("press");
                        ui.colored_label(press_color(ui), "●");
                        ui.weak("re-press");
                        ui.colored_label(repress_color(ui), "▼")
                            .on_hover_text("Footswitch: drag it from just above the track");
                    },
                );
                for name in ["Release", "Press", "Re-press"] {
                    ui.add_sized(
                        [VALUE_W, 18.0],
                        egui::Label::new(RichText::new(name).weak()),
                    );
                }
            },
        );
        // Always there, so nothing below moves when a selection is made.
        let count = self.selection.count_ones();
        row(
            ui,
            |ui| {
                if count == 0 {
                    ui.weak("Selection");
                } else {
                    ui.strong(format!("Selection ({count})"));
                }
            },
            |ui| {
                if count == 0 {
                    ui.weak("nothing selected");
                } else if let Some(e) =
                    threshold_row(ui, "selection", &config, self.selection, shown, false)
                {
                    edit = Some((self.selection, e));
                }
            },
        );
        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("groups")
            .auto_shrink([false, false])
            .min_scrolled_height(90.0)
            .show(ui, |ui| {
                let built_in = groups::built_in();
                let custom_groups = groups_on_pad.as_deref().unwrap_or_default();
                let mut remove = None;
                for (i, g) in built_in.iter().chain(custom_groups).enumerate() {
                    let selected = self.selection == g.sensors && g.sensors != 0;
                    row(
                        ui,
                        |ui| {
                            if ui.selectable_label(selected, &g.name).clicked() {
                                self.selection = g.sensors;
                            }
                        },
                        |ui| {
                            if let Some(e) =
                                threshold_row(ui, ("group", i), &config, g.sensors, shown, i == 0)
                            {
                                edit = Some((g.sensors, e));
                            }
                            if i >= built_in.len()
                                && ui.small_button("🗑").on_hover_text("Delete group").clicked()
                            {
                                remove = Some(i - built_in.len());
                            }
                        },
                    );
                }
                if let Some(i) = remove {
                    let mut list = custom_groups.to_vec();
                    list.remove(i);
                    new_groups = Some(list);
                }
            });

        if new_use.is_some() || edit.is_some() {
            self.presets.forget_undo();
        }

        if let Some(to) = new_use {
            self.error = None;
            for p in pads
                .iter()
                .filter(|p| self.every_pad || p.player() == target)
            {
                let Some(mut c) = p.config() else { continue };
                groups::set_use(&mut c, self.selection, to);
                if let Err(err) = p.queue_config(&c) {
                    self.error = Some(format!("P{}: {err}", p.player() + 1));
                }
            }
        }

        // A save of a few milliseconds, on a click: fine on the UI thread.
        if let Some(list) = new_groups {
            self.error = pad.set_sensor_groups(&list).err().map(|e| e.to_string());
        }

        if let Some((sensors, change)) = edit {
            self.error = None;
            let every_pad = self.every_pad;
            let edited = || {
                pads.iter()
                    .filter(move |p| every_pad || p.player() == target)
            };
            if let Change::Drag {
                slider,
                handle,
                relative,
                ..
            } = change
                && self.drag.as_ref().is_none_or(|d| d.slider != slider)
                && let Some(sp) = groups::spread(&config, sensors)
            {
                self.drag = Some(Drag {
                    slider,
                    handle,
                    relative,
                    from: match handle {
                        Handle::Press => sp.press.2,
                        Handle::Release => sp.release.2,
                        Handle::Repress => sp.repress.2,
                    },
                    configs: edited()
                        .filter_map(|p| Some((p.player(), p.config()?)))
                        .collect(),
                });
            }
            for p in edited() {
                let (start, e) = match change {
                    Change::Once(e) => (p.config(), e),
                    Change::Drag { to, .. } => {
                        let Some(d) = &self.drag else { continue };
                        let moved = to as i32 - d.from as i32;
                        let e = match (d.handle, d.relative) {
                            (Handle::Press, true) => Edit::MovePress(moved),
                            (Handle::Release, true) => Edit::MoveRelease(moved),
                            (Handle::Press, false) => Edit::DragPress(to),
                            (Handle::Release, false) => Edit::DragRelease(to),
                            (Handle::Repress, true) => Edit::MoveRepress(moved),
                            (Handle::Repress, false) => Edit::Repress(to),
                        };
                        let start = d.configs.iter().find(|c| c.0 == p.player());
                        (start.map(|c| c.1), e)
                    }
                };
                if let Some(mut c) = start {
                    groups::apply(&mut c, sensors, e);
                    if let Err(err) = p.queue_config(&c) {
                        self.error = Some(format!("P{}: {err}", p.player() + 1));
                    }
                }
            }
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

/// One line of the slider table: a name column of fixed width, then the rest.
fn row(ui: &mut egui::Ui, name: impl FnOnce(&mut egui::Ui), rest: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.allocate_ui_with_layout(
            Vec2::new(NAME_W, 20.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(NAME_W);
                name(ui);
            },
        );
        rest(ui);
    });
}

fn press_color(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

fn repress_color(ui: &egui::Ui) -> Color32 {
    ui.visuals().warn_fg_color
}

fn release_color(ui: &egui::Ui) -> Color32 {
    ui.visuals().text_color().gamma_multiply(0.7)
}

/// One pad: its name, its save state and its 3×3 panels. Returns the sensors
/// a click picked.
fn pad_card(
    ui: &mut egui::Ui,
    pad: &Pad,
    cell: Vec2,
    view: View,
    highlight: Sensors,
) -> Option<Sensors> {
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
                let side = Vec2::new(3.0 * cell.x + 2.0 * GAP, 3.0 * cell.y + 2.0 * GAP);
                let (grid, _) = ui.allocate_exact_size(side, Sense::hover());
                for p in 0..NUM_PANELS {
                    let min = grid.min
                        + Vec2::new(
                            (p % 3) as f32 * (cell.x + GAP),
                            (p / 3) as f32 * (cell.y + GAP),
                        );
                    let rect = Rect::from_min_size(min, cell);
                    if let Some(c) = panel_cell(ui, &s, config.as_ref(), p, rect, view, highlight) {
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
    view: View,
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
    let dead = config.is_some_and(|c| !c.panels[p].channels.iter().any(|c| c.detects_presses()));
    painter.text(
        title.center(),
        Align2::CENTER_CENTER,
        if dead {
            format!("{} (can't press)", NAMES[p])
        } else {
            NAMES[p].to_string()
        },
        FontId::proportional(14.0),
        if dead {
            v.warn_fg_color
        } else if title_resp.hovered() {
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
    let scale = |value: f32| {
        let t = (value - view.0 as f32) / (view.1 - view.0) as f32;
        bottom - t.clamp(0.0, 1.0) * (bottom - top)
    };
    for (i, &ch) in DRAW_ORDER.iter().enumerate() {
        let x = left + i as f32 * (BAR_W + 6.0);
        let bar = Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + BAR_W, bottom));
        let c = config.map(|c| c.panels[p].channels[ch]);
        let used = c.map_or(Use::On, Use::of);
        let populated = used != Use::NotFitted;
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
                if config.is_some_and(|c| c.settings.repress) {
                    painter.hline(
                        bar.x_range(),
                        scale(c.repress as f32),
                        Stroke::new(1.0, repress_color(ui)),
                    );
                }
            }
        }
        if used == Use::Off {
            // Struck through: still live, but no press comes from it.
            painter.line_segment(
                [bar.left_bottom(), bar.right_top()],
                Stroke::new(2.0, v.warn_fg_color),
            );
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
            match used {
                Use::On => v.text_color(),
                Use::Off => v.warn_fg_color,
                Use::NotFitted => v.weak_text_color(),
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
                match used {
                    Use::On => {}
                    Use::Off => {
                        ui.label("Off: read, but ignored for presses");
                    }
                    Use::NotFitted => {
                        ui.label("No sensor fitted, per the config");
                    }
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
                    ui.label(format!(
                        "Press {} · release {} · re-press {}",
                        c.press, c.release, c.repress
                    ));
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
    view: View,
    relative: bool,
) -> Option<Change> {
    let Some(sp) = groups::spread(config, sensors) else {
        ui.weak("no populated sensors");
        ui.label("");
        ui.label("");
        ui.label("");
        return None;
    };
    let mut edit = threshold_slider(
        ui,
        egui::Id::unique(("slider", &id)),
        &sp,
        view,
        relative,
        config.settings.repress,
    );

    let mut release = sp.release.2;
    let r = ui.add_sized(
        [VALUE_W, 20.0],
        egui::DragValue::new(&mut release)
            .speed(0.0)
            .update_while_editing(false)
            .range(0..=CAL_MAX - 1)
            .custom_formatter(move |v, _| mixed(v, sp.release)),
    );
    if r.changed() {
        edit = Some(Change::Once(Edit::Release(release)));
    }
    let mut press = sp.press.2;
    let r = ui.add_sized(
        [VALUE_W, 20.0],
        egui::DragValue::new(&mut press)
            .speed(0.0)
            .update_while_editing(false)
            .range(1..=CAL_MAX)
            .custom_formatter(move |v, _| mixed(v, sp.press)),
    );
    if r.changed() {
        edit = Some(Change::Once(Edit::Press(press)));
    }
    let mut repress = sp.repress.2;
    let r = ui
        .add_enabled_ui(config.settings.repress, |ui| {
            ui.add_sized(
                [VALUE_W, 20.0],
                egui::DragValue::new(&mut repress)
                    .speed(0.0)
                    .update_while_editing(false)
                    .range(1..=CAL_MAX)
                    .custom_formatter(move |v, _| mixed(v, sp.repress)),
            )
        })
        .inner
        .on_disabled_hover_text("Footswitch re-press is off (Timing page)");
    if r.changed() {
        edit = Some(Change::Once(Edit::Repress(repress)));
    }
    ui.horizontal(|ui| {
        if ui
            .small_button(format!("−{NUDGE}"))
            .on_hover_text("Lighter: both thresholds down, keeping differences")
            .clicked()
        {
            edit = Some(Change::Once(Edit::Shift(-NUDGE)));
        }
        if ui
            .small_button(format!("+{NUDGE}"))
            .on_hover_text("Firmer: both thresholds up, keeping differences")
            .clicked()
        {
            edit = Some(Change::Once(Edit::Shift(NUDGE)));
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
    Repress,
}

/// What a threshold row asks for.
#[derive(Clone, Copy)]
enum Change {
    Once(Edit),
    /// A slider handle held at `to`.
    Drag {
        slider: egui::Id,
        handle: Handle,
        relative: bool,
        to: u16,
    },
}

/// Where a value sits on a track showing `view`, and back.
fn x_of(rect: Rect, view: View, v: u16) -> f32 {
    let t = (v as f32 - view.0 as f32) / (view.1 - view.0) as f32;
    rect.left() + t.clamp(0.0, 1.0) * rect.width()
}

fn value_at(rect: Rect, view: View, x: f32) -> u16 {
    let t = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    (view.0 as f32 + t * (view.1 - view.0) as f32).round() as u16
}

/// Which end of the view's range is being set, over the whole 0–1000.
fn range_slider(ui: &mut egui::Ui, view: &mut View, lo_max: u16, hi_min: u16) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(SLIDER_W, 20.0), Sense::click_and_drag());
    let full = (0, CAL_MAX);
    let (lo_x, hi_x) = (x_of(rect, full, view.0), x_of(rect, full, view.1));
    let v = ui.visuals().clone();
    let y = rect.center().y;
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_x_y_ranges(rect.x_range(), y - 2.0..=y + 2.0),
        2.0,
        v.widgets.inactive.bg_fill,
    );
    painter.rect_filled(
        Rect::from_x_y_ranges(lo_x..=hi_x, y - 4.0..=y + 4.0),
        2.0,
        v.selection.bg_fill,
    );
    for x in [lo_x, hi_x] {
        painter.rect_filled(
            Rect::from_center_size(Pos2::new(x, y), Vec2::new(6.0, 16.0)),
            2.0,
            v.text_color(),
        );
    }
    let id = egui::Id::unique("view-range");
    let Some(pos) = resp.interact_pointer_pos() else {
        return;
    };
    let low_end = if resp.drag_started() || resp.clicked() {
        let low = (pos.x - lo_x).abs() < (pos.x - hi_x).abs();
        ui.data_mut(|d| d.insert_temp(id, low));
        low
    } else {
        ui.data(|d| d.get_temp(id)).unwrap_or(true)
    };
    let value = value_at(rect, full, pos.x);
    if low_end {
        view.0 = value.min(lo_max);
    } else {
        view.1 = value.max(hi_min);
    }
}

/// Release and press on one track, showing `view`, with the re-press level as
/// a marker above it. Where sensors differ, a band shows the spread and the
/// handle sits at the mean. Dragging sets them all to the value, or with
/// `relative` moves them all by the same amount. The marker is picked from
/// above the track, so it can sit on top of the press handle.
fn threshold_slider(
    ui: &mut egui::Ui,
    id: egui::Id,
    sp: &Spread,
    view: View,
    relative: bool,
    repress: bool,
) -> Option<Change> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(SLIDER_W, 24.0), Sense::click_and_drag());
    let x = |v: u16| x_of(rect, view, v);
    let (press_x, release_x) = (x(sp.press.2), x(sp.release.2));
    let repress_x = x(sp.repress.2);
    let v = ui.visuals().clone();
    let (press_c, release_c) = (press_color(ui), release_color(ui));
    let repress_c = repress_color(ui);

    let painter = ui.painter();
    let y = rect.bottom() - 9.0;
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
                Rect::from_x_y_ranges(x(lo)..=x(hi), y - 7.0..=y + 7.0),
                3.0,
                c.gamma_multiply(0.3),
            );
        }
    }
    painter.circle_filled(Pos2::new(release_x, y), 6.0, release_c);
    painter.circle_filled(Pos2::new(press_x, y), 7.0, press_c);
    // The marker's zone: everything above the handles.
    let split = y - 7.0;
    if repress {
        let (lo, hi, _) = sp.repress;
        if lo != hi {
            painter.rect_filled(
                Rect::from_x_y_ranges(x(lo)..=x(hi), rect.top()..=split),
                2.0,
                repress_c.gamma_multiply(0.3),
            );
        }
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(repress_x - 5.0, rect.top()),
                Pos2::new(repress_x + 5.0, rect.top()),
                Pos2::new(repress_x, split),
            ],
            repress_c,
            Stroke::NONE,
        ));
    }

    let pos = resp.interact_pointer_pos()?;
    let pick = |at: Pos2| {
        if repress && at.y < split && (at.x - repress_x).abs() <= 8.0 {
            Handle::Repress
        } else if (at.x - press_x).abs() <= (at.x - release_x).abs() {
            Handle::Press
        } else {
            Handle::Release
        }
    };
    let handle = if resp.drag_started() {
        // Where the button went down, not where the drag was recognised.
        let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        let h = pick(from);
        ui.data_mut(|d| d.insert_temp(id, h));
        h
    } else if resp.dragged() {
        ui.data(|d| d.get_temp(id)).unwrap_or_else(|| pick(pos))
    } else if resp.clicked() {
        pick(pos)
    } else {
        return None;
    };
    Some(Change::Drag {
        slider: id,
        handle,
        relative,
        to: value_at(rect, view, pos.x),
    })
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    #[test]
    fn a_mixed_range_does_not_widen_its_box() {
        let mut config = PadConfig::default();
        let c = &mut config.panels[0].channels;
        (c[0].press, c[0].release) = (999, 998);
        (c[1].press, c[1].release) = (1000, 999);
        for ch in &mut c[2..] {
            ch.populated = false;
        }
        let h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                ui.horizontal(|ui| {
                    threshold_row(ui, 0, &config, groups::panel(0), (0, CAL_MAX), false);
                });
            });
        for value in h.get_all_by_role(egui::accesskit::Role::SpinButton) {
            assert_eq!(value.rect().width(), VALUE_W);
        }
    }
}
