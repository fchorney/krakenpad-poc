//! The Lights page: each pad's colour correction and underglow, which the
//! master stores and applies, and test patterns for checking the LEDs.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use krakenpad::{
    ByteOrder, Correction, GAMMA_MAX, GAMMA_MIN, LedFrame, LedMode, Lights, NUM_PANELS, Pad,
    SATURATION_MAX, UNDERGLOW_GROUPS,
};

/// A test pattern is sent this often: the master goes back to its own lights
/// 1 s after the last frame.
const SEND_EVERY: Duration = Duration::from_millis(100);
/// How long the chase stays on each LED.
const CHASE_STEP_MS: u128 = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pattern {
    Red,
    Green,
    Blue,
    White,
    Grey,
    Ramp,
    Chase,
    Panels,
}

const PATTERNS: [(Pattern, &str, &str); 8] = [
    (Pattern::Red, "Red", "Every LED full red"),
    (Pattern::Green, "Green", "Every LED full green"),
    (Pattern::Blue, "Blue", "Every LED full blue"),
    (Pattern::White, "White", "Every LED full white"),
    (Pattern::Grey, "Grey", "Every LED half white, for gamma"),
    (
        Pattern::Ramp,
        "Ramp",
        "Each panel's LEDs from dark to white, in wire order",
    ),
    (Pattern::Chase, "Chase", "One LED at a time, in wire order"),
    (
        Pattern::Panels,
        "Panels",
        "A colour per panel, to check the panel IDs",
    ),
];

/// What a pattern looks like `elapsed` into it.
fn frame(pattern: Pattern, elapsed: Duration) -> LedFrame {
    let mut f = LedFrame::new();
    let leds = LedFrame::LEDS_PER_PANEL;
    match pattern {
        Pattern::Red => f.fill([255, 0, 0]),
        Pattern::Green => f.fill([0, 255, 0]),
        Pattern::Blue => f.fill([0, 0, 255]),
        Pattern::White => f.fill([255; 3]),
        Pattern::Grey => f.fill([128; 3]),
        Pattern::Ramp => {
            for p in 0..NUM_PANELS {
                for led in 0..leds {
                    f.set(p, led, [(led * 255 / (leds - 1)) as u8; 3]);
                }
            }
        }
        Pattern::Chase => {
            let led = (elapsed.as_millis() / CHASE_STEP_MS) as usize % leds;
            for p in 0..NUM_PANELS {
                f.set(p, led, [255; 3]);
            }
        }
        Pattern::Panels => {
            const COLOURS: [[u8; 3]; NUM_PANELS] = [
                [255, 0, 0],
                [255, 128, 0],
                [255, 255, 0],
                [0, 255, 0],
                [0, 255, 255],
                [0, 0, 255],
                [160, 0, 255],
                [255, 0, 160],
                [255, 255, 255],
            ];
            for (p, colour) in COLOURS.iter().enumerate() {
                for led in 0..leds {
                    f.set(p, led, *colour);
                }
            }
        }
    }
    f
}

/// The pattern each pad is showing, by player, and since when.
type Running = Arc<Mutex<BTreeMap<u8, (Pattern, Instant)>>>;

#[derive(Default)]
pub struct LightsPage {
    running: Running,
    sending: bool,
    /// The colour in each pad's underglow picker.
    picked: BTreeMap<u8, [u8; 3]>,
    error: BTreeMap<u8, String>,
}

impl LightsPage {
    /// Ends every test pattern, as when the page is left.
    pub fn stop_patterns(&mut self) {
        self.running.lock().unwrap().clear();
    }

    /// Starts the thread that sends the patterns, once. It ends when the SDK's
    /// context does.
    fn start_sender(&mut self, sdk: Weak<krakenpad::Context>) {
        if self.sending {
            return;
        }
        self.sending = true;
        let running = self.running.clone();
        thread::Builder::new()
            .name("config-patterns".into())
            .spawn(move || {
                while let Some(sdk) = sdk.upgrade() {
                    let now = running.lock().unwrap().clone();
                    for pad in sdk.pads() {
                        if let Some(&(pattern, since)) = now.get(&pad.player()) {
                            // A pad unplugged mid-send shows up as an event.
                            let _ = pad.send_led_frame(&frame(pattern, since.elapsed()));
                        }
                    }
                    drop(sdk);
                    thread::sleep(SEND_EVERY);
                }
            })
            .expect("could not start the pattern thread");
    }

    pub fn show(&mut self, ui: &mut egui::Ui, sdk: &Arc<krakenpad::Context>, pads: &[Pad]) {
        self.start_sender(Arc::downgrade(sdk));
        ui.heading("Lights");
        ui.add_space(8.0);
        if pads.is_empty() {
            ui.label("No pads found.");
            return;
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for pad in pads {
                egui::Frame::group(ui.style())
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.push_id(pad.player(), |ui| self.card(ui, pad));
                        });
                    });
            }
        });
    }

    fn card(&mut self, ui: &mut egui::Ui, pad: &Pad) {
        let player = pad.player();
        ui.set_width(440.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("P{}", player + 1)).heading().strong());
            if pad.config_pending() {
                ui.weak("Saving…");
            } else if let Some(e) = pad.last_config_error() {
                ui.colored_label(ui.visuals().error_fg_color, format!("Save failed: {e}"));
            } else {
                ui.weak("Saved");
            }
        });
        if let Some(e) = self.error.get(&player) {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        let Some(mut lights) = pad.lights() else {
            ui.label("This master has no light settings.");
            return;
        };
        let before = lights;
        let mut result = Ok(());

        ui.add_space(8.0);
        ui.strong("Panels");
        ui.weak("Applied by the master to every colour it sends the panels.");
        ui.push_id("panels", |ui| correction(ui, &mut lights.panels));

        ui.add_space(8.0);
        ui.strong("Test patterns");
        ui.weak("Replace the game's lights while on. The correction above applies.");
        ui.horizontal_wrapped(|ui| {
            let mut running = self.running.lock().unwrap();
            let on = running.get(&player).map(|r| r.0);
            if ui.selectable_label(on.is_none(), "Off").clicked() {
                running.remove(&player);
            }
            for (pattern, name, what) in PATTERNS {
                if ui
                    .selectable_label(on == Some(pattern), name)
                    .on_hover_text(what)
                    .clicked()
                {
                    running.insert(player, (pattern, Instant::now()));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Panels' own modes:");
            for (mode, name) in [
                (LedMode::Normal, "Normal"),
                (LedMode::Id, "ID image"),
                (LedMode::SensorTest, "Sensor test"),
            ] {
                if ui.button(name).clicked() {
                    result = pad.set_led_mode(0x1FF, mode, 0);
                }
            }
        });

        ui.add_space(14.0);
        ui.separator();
        ui.strong("Underglow");
        let picked = self.picked.entry(player).or_insert(lights.underglow_color);
        ui.horizontal(|ui| {
            ui.label("Colour");
            ui.color_edit_button_srgb(picked);
            if ui
                .button("Show now")
                .on_hover_text("Not saved: gone at the pad's next power-up")
                .clicked()
            {
                result = pad.set_underglow(&[*picked; UNDERGLOW_GROUPS]);
            }
            if ui
                .button("Save as the pad's colour")
                .on_hover_text("What the underglow shows from power-up")
                .clicked()
            {
                result = pad.restore_underglow();
                lights.underglow_color = *picked;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Saved colour");
            swatch(ui, lights.underglow_color);
            if pad.underglow_overridden() {
                ui.weak("Showing another colour.");
                if ui.button("Back to saved").clicked() {
                    result = pad.restore_underglow();
                }
            }
        });
        ui.push_id("underglow", |ui| correction(ui, &mut lights.underglow));
        ui.horizontal(|ui| {
            ui.label("Byte order");
            egui::ComboBox::from_id_salt("order")
                .selected_text(order_name(lights.underglow_order))
                .show_ui(ui, |ui| {
                    for order in ByteOrder::ALL {
                        ui.selectable_value(&mut lights.underglow_order, order, order_name(order));
                    }
                });
        });
        ui.weak("Change it if red, green and blue come out as other colours.");

        ui.add_space(12.0);
        if ui
            .add_enabled(lights != Lights::default(), egui::Button::new("Defaults"))
            .on_hover_text("No correction, underglow off, byte order BRG")
            .clicked()
        {
            lights = Lights::default();
            self.picked.remove(&player);
        }
        if lights != before {
            result = result.and(pad.queue_lights(&lights));
        }
        match result {
            Err(e) => {
                self.error.insert(player, e.to_string());
            }
            Ok(()) if ui.input(|i| i.pointer.any_click()) => {
                self.error.remove(&player);
            }
            Ok(()) => {}
        }
    }
}

fn order_name(order: ByteOrder) -> String {
    format!("{order:?}").to_uppercase()
}

fn swatch(ui: &mut egui::Ui, [r, g, b]: [u8; 3]) {
    let (rect, _) = ui.allocate_exact_size([36.0, 14.0].into(), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 3.0, egui::Color32::from_rgb(r, g, b));
}

fn correction(ui: &mut egui::Ui, c: &mut Correction) {
    egui::Grid::new("correction").num_columns(2).show(ui, |ui| {
        for (name, gain) in ["Red", "Green", "Blue"].into_iter().zip(&mut c.gain) {
            ui.label(name);
            ui.add(egui::Slider::new(gain, 0..=255));
            ui.end_row();
        }
        ui.label("Saturation");
        ui.add(egui::Slider::new(&mut c.saturation, 0..=SATURATION_MAX).suffix(" %"));
        ui.end_row();
        ui.label("Gamma");
        let mut gamma = f64::from(c.gamma) / 10.0;
        let range = f64::from(GAMMA_MIN) / 10.0..=f64::from(GAMMA_MAX) / 10.0;
        if ui
            .add(
                egui::Slider::new(&mut gamma, range)
                    .fixed_decimals(1)
                    .step_by(0.1),
            )
            .changed()
        {
            c.gamma = (gamma * 10.0).round() as u8;
        }
        ui.end_row();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_differ_and_the_chase_moves() {
        let t = Duration::ZERO;
        for (i, a) in PATTERNS.iter().enumerate() {
            for b in &PATTERNS[i + 1..] {
                assert!(frame(a.0, t) != frame(b.0, t), "{} and {}", a.1, b.1);
            }
        }
        let step = Duration::from_millis(CHASE_STEP_MS as u64);
        assert!(frame(Pattern::Chase, t) != frame(Pattern::Chase, step));
    }
}
