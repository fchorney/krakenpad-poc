//! The window: a sidebar of sections, and the chosen section beside it.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use eframe::egui::{self, RichText};
use krakenpad::sim::Simulator;

use crate::lights::LightsPage;
use crate::sensors::SensorsPage;
use crate::sim_window::SimWindow;
use crate::tester::page::TesterPage;
use crate::updates::UpdatesPage;
use crate::{overview, timing, worker};

/// Storage key for the Sensors page's Auto view checkbox.
const AUTO_VIEW_KEY: &str = "sensor-view-auto";
/// Storage key for the preset last applied to each pad.
const PRESETS_KEY: &str = "applied-presets";
/// Storage key for the Tester page's settings and offsets.
const TESTER_KEY: &str = "tester";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Sensors,
    Timing,
    Lights,
    Tester,
    Updates,
}

const PAGES: [(Page, &str); 6] = [
    (Page::Overview, "Overview"),
    (Page::Sensors, "Sensors"),
    (Page::Timing, "Timing"),
    (Page::Lights, "Lights"),
    (Page::Tester, "Tester"),
    (Page::Updates, "Updates"),
];

/// Live telemetry has no event to wake the window, so while a pad is
/// connected it redraws at this interval.
const LIVE_REDRAW: Duration = Duration::from_millis(33);

pub struct App {
    /// An error here means the SDK wouldn't start; the window says so.
    sdk: Result<Arc<krakenpad::Context>, String>,
    shared: Arc<Mutex<worker::Shared>>,
    page: Page,
    sensors: SensorsPage,
    lights: LightsPage,
    updates: UpdatesPage,
    tester: TesterPage,
    sim: Option<SimWindow>,
    /// Dev aid: `KRAKENPAD_SCREENSHOT=out.bmp` saves the window once it has
    /// settled, then quits, for checking a layout without the screen.
    screenshot: Option<String>,
}

fn updating(pad: &krakenpad::Pad) -> bool {
    pad.update_status().is_some_and(|s| s.running())
}

fn master_updating(sdk: &krakenpad::Context) -> bool {
    sdk.master_update_status().is_some_and(|s| s.running())
}

/// Before the program goes: ends every update, then saves every pad's queued
/// edits. An update past its commit is left to finish; one before it is
/// cancelled, which releases the panels.
fn save_pending(sdk: &krakenpad::Context) {
    while master_updating(sdk) {
        std::thread::sleep(Duration::from_millis(50));
    }
    for pad in sdk.pads() {
        pad.cancel_update();
        while updating(&pad) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Err(err) = pad.flush_config() {
            eprintln!("P{}: config not saved: {err}", pad.player() + 1);
        }
    }
}

/// Ctrl-C, `kill` and a closed terminal skip `on_exit`, so they save from the
/// signal's own thread and quit: the window may not be drawing to do it.
fn save_on_signal(sdk: Weak<krakenpad::Context>) {
    let handler = move || {
        if let Some(sdk) = sdk.upgrade() {
            save_pending(&sdk);
        }
        std::process::exit(130);
    };
    if let Err(err) = ctrlc::set_handler(handler) {
        eprintln!("Ctrl-C will quit without saving pending edits: {err}");
    }
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        sdk: krakenpad::Result<krakenpad::Context>,
        sim: Option<Simulator>,
    ) -> Self {
        let shared = Arc::new(Mutex::new(worker::Shared::default()));
        let sdk = sdk.map(Arc::new).map_err(|e| e.to_string());
        if let Ok(sdk) = &sdk {
            worker::spawn(Arc::downgrade(sdk), shared.clone(), cc.egui_ctx.clone());
            save_on_signal(Arc::downgrade(sdk));
        }
        App {
            sdk,
            shared,
            // Dev aid with the screenshot: KRAKENPAD_PAGE=sensors opens there.
            page: match std::env::var("KRAKENPAD_PAGE").as_deref() {
                Ok("sensors") => Page::Sensors,
                Ok("timing") => Page::Timing,
                Ok("lights") => Page::Lights,
                Ok("tester") => Page::Tester,
                Ok("updates") => Page::Updates,
                _ => Page::Overview,
            },
            sensors: SensorsPage::new(
                cc.storage
                    .and_then(|s| eframe::get_value(s, AUTO_VIEW_KEY))
                    .unwrap_or(true),
                cc.storage
                    .and_then(|s| eframe::get_value(s, PRESETS_KEY))
                    .unwrap_or_default(),
            ),
            lights: LightsPage::default(),
            updates: UpdatesPage::new(),
            tester: TesterPage::new(
                cc.storage
                    .and_then(|s| eframe::get_value(s, TESTER_KEY))
                    .unwrap_or_default(),
                sim.is_some(),
            ),
            sim: sim.map(SimWindow::new),
            screenshot: std::env::var("KRAKENPAD_SCREENSHOT").ok(),
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, AUTO_VIEW_KEY, &self.sensors.auto_view);
        eframe::set_value(storage, PRESETS_KEY, self.sensors.current_presets());
        eframe::set_value(storage, TESTER_KEY, &self.tester.settings);
    }

    /// An edit queued in the last second would otherwise be lost.
    fn on_exit(&mut self) {
        // Puts back the config of an A/B run.
        self.tester.stop();
        if let Ok(sdk) = &self.sdk {
            save_pending(sdk);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // A chart being played takes the whole window.
        let full = self.tester.full_window();
        let sections = egui::Panel::left("sections");
        if !full {
            sections.resizable(false).exact_size(150.0).show(ui, |ui| {
                ui.add_space(10.0);
                ui.label(RichText::new("KrakenPad").heading().strong());
                ui.weak(format!("SDK {}", krakenpad::VERSION));
                if self.sim.is_some() {
                    ui.colored_label(ui.visuals().warn_fg_color, "Simulated pads");
                }
                ui.add_space(10.0);
                for (page, name) in PAGES {
                    let b = egui::Button::selectable(self.page == page, name)
                        .min_size([ui.available_width(), 28.0].into());
                    if ui.add(b).clicked() {
                        self.page = page;
                        // Patterns stop when their page is left.
                        if page != Page::Lights {
                            self.lights.stop_patterns();
                        }
                        // So does the tester's music.
                        if page != Page::Tester {
                            self.tester.stop();
                        }
                    }
                }
                if let Some(sim) = &mut self.sim {
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                        ui.add_space(10.0);
                        ui.checkbox(&mut sim.open, "Simulator controls");
                    });
                }
            });
        }

        egui::CentralPanel::default().show(ui, |ui| match &self.sdk {
            Err(e) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("The SDK didn't start: {e}"),
                );
            }
            Ok(sdk) => {
                let pads = sdk.pads();
                if !pads.is_empty() {
                    ui.ctx().request_repaint_after(LIVE_REDRAW);
                }
                // Sensors lays itself out in the window and scrolls its own
                // lists; the other pages scroll whole.
                if self.page == Page::Sensors {
                    self.sensors.show(ui, frame, &pads);
                    return;
                }
                if full {
                    self.tester.show(ui, &pads);
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                    Page::Overview => overview::show(ui, &pads, &self.shared.lock().unwrap()),
                    Page::Sensors => {}
                    Page::Timing => {
                        if timing::show(ui, &pads) {
                            self.sensors.forget_undo();
                        }
                    }
                    Page::Lights => self.lights.show(ui, sdk, &pads),
                    Page::Tester => self.tester.show(ui, &pads),
                    Page::Updates => {
                        self.updates
                            .show(ui, frame, sdk, &pads, &self.shared.lock().unwrap());
                    }
                });
            }
        });

        if let Some(sim) = &mut self.sim
            && !full
        {
            sim.show(ui.ctx());
        }

        // Closing the window mid-update would cut it off without a word.
        if ui.input(|i| i.viewport().close_requested())
            && let Ok(sdk) = &self.sdk
            && (master_updating(sdk) || sdk.pads().iter().any(updating))
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.page = Page::Updates;
        }

        if self.screenshot.is_some() {
            if ui.input(|i| i.time) < 2.0 {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            } else if let Some(path) = self.screenshot.take() {
                let ctx = ui.ctx().clone();
                ui.ctx().request_screenshot(move |image| {
                    if let Err(e) = write_bmp(&path, &image) {
                        eprintln!("screenshot to {path}: {e}");
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
    }
}

/// A 32-bit top-down BMP: no image crate for one dev aid.
fn write_bmp(path: &str, image: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = image.size;
    let data = (w * h * 4) as u32;
    let mut out = Vec::with_capacity(54 + data as usize);
    out.extend(b"BM");
    out.extend((54 + data).to_le_bytes());
    out.extend([0; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((-(h as i32)).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(data.to_le_bytes());
    out.extend([0; 16]);
    for c in &image.pixels {
        out.extend([c.b(), c.g(), c.r(), 255]);
    }
    std::fs::write(path, out)
}
