//! The Timing page: each pad's debounce and footswitch re-press settings.

use std::ops::RangeInclusive;

use eframe::egui::{self, RichText};
use krakenpad::{CAL_MAX, Pad, PadSettings};

/// Returns whether anything was changed.
pub fn show(ui: &mut egui::Ui, pads: &[Pad]) -> bool {
    ui.heading("Timing");
    ui.add_space(8.0);
    if pads.is_empty() {
        ui.label("No pads found.");
        return false;
    }
    let mut changed = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for pad in pads {
            egui::Frame::group(ui.style())
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.push_id(pad.player(), |ui| changed |= card(ui, pad));
                    });
                });
        }
    });
    changed
}

fn card(ui: &mut egui::Ui, pad: &Pad) -> bool {
    ui.set_width(380.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("P{}", pad.player() + 1))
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
    let Some(mut config) = pad.config() else {
        ui.label("This master speaks another config format.");
        return false;
    };
    let before = config.settings;
    let s = &mut config.settings;

    ui.add_space(8.0);
    ui.strong("Debounce");
    ui.weak("How long a panel's sensors must agree before it changes.");
    egui::Grid::new("debounce").num_columns(2).show(ui, |ui| {
        ms(ui, "Press", &mut s.press_debounce_ms, 0..=20);
        ms(ui, "Release", &mut s.release_debounce_ms, 0..=50);
    });

    ui.add_space(12.0);
    ui.strong("Footswitch");
    ui.checkbox(&mut s.repress, "Re-press when a second foot lands");
    ui.weak(
        "For footswitches: the second foot lands as the first lifts, so the panel releases briefly and presses again. Each sensor's re-press level is on the Sensors page.",
    );
    ui.add_enabled_ui(s.repress, |ui| {
        egui::Grid::new("repress").num_columns(2).show(ui, |ui| {
            ms(ui, "Release for", &mut s.repress_pulse_ms, 1..=20);
        });
        ui.collapsing("Advanced", |ui| {
            ui.label(
                "A re-press needs a second foot to be seen landing. These decide what counts \
                 as a landing. A sensor lands when it goes from nearly unloaded to its re-press \
                 level quickly.",
            );
            setting(ui, "Rest level", |ui| {
                ui.add(
                    egui::Slider::new(&mut s.repress_rest, 0..=CAL_MAX)
                        .clamping(egui::SliderClamping::Never),
                );
            });
            ui.weak(
                "\"Nearly unloaded\" means below this, on the 0-1000 scale. Raise it and a \
                 foot already resting on the sensor can count. Lower it and the foot has to \
                 come from further off.",
            );
            setting(ui, "Rise time", |ui| {
                time(ui, &mut s.repress_rise_ms, 1..=100);
            });
            ui.weak(
                "How long it may take to get from below the rest level to the re-press level. \
                 Raise it to catch slower, softer steps. Lower it to ignore weight shifting \
                 onto the sensor.",
            );
            setting(ui, "Not within", |ui| {
                time(ui, &mut s.repress_min_ms, 0..=250);
            });
            ui.weak(
                "No re-press this soon after a press or the last re-press. One foot loads the \
                 sensors one after another, which this stops counting twice. Keep it shorter \
                 than your fastest footswitch.",
            );
        });
    });

    ui.add_space(12.0);
    if ui
        .add_enabled(*s != PadSettings::default(), egui::Button::new("Defaults"))
        .clicked()
    {
        *s = PadSettings::default();
    }
    if *s == before {
        return false;
    }
    if let Err(e) = pad.queue_config(&config) {
        ui.colored_label(ui.visuals().error_fg_color, e.to_string());
    }
    true
}

/// A slider for a time. A value outside its range is shown as it is.
fn time(ui: &mut egui::Ui, value: &mut u8, range: RangeInclusive<u8>) {
    ui.add(
        egui::Slider::new(value, range)
            .suffix(" ms")
            .clamping(egui::SliderClamping::Never),
    );
}

/// The same as a grid row.
fn ms(ui: &mut egui::Ui, name: &str, value: &mut u8, range: RangeInclusive<u8>) {
    ui.label(name);
    time(ui, value, range);
    ui.end_row();
}

/// A named control with room for an explanation under it.
fn setting(ui: &mut egui::Ui, name: &str, control: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.strong(name);
        control(ui);
    });
}
