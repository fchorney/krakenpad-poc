//! The Updates page: master and panel firmware from files, pad by pad. The SDK
//! runs the updates (`docs/FIELD_UPDATE.md`, `docs/USB_PROTOCOL.md`); this page
//! picks the images, asks first, and shows where they are. A master's update
//! comes first: the panels' goes through it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui;
use krakenpad::{
    Context, MasterImage, MasterUpdateStage, MasterUpdateStatus, NUM_PANELS, Pad, PanelImage,
    PanelUpdate, UpdateOptions, UpdateStage, UpdateStatus,
};

use crate::overview::NAMES;
use crate::worker::Shared;

const CARD_WIDTH: f32 = 330.0;

/// What one pad is set to update.
struct Choice {
    panels: u16,
    force: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Choice {
            panels: 0x1FF,
            force: false,
        }
    }
}

struct File<T> {
    path: String,
    image: Result<T, String>,
}

impl<T> File<T> {
    fn image(file: &Option<Self>) -> Option<&T> {
        file.as_ref().and_then(|f| f.image.as_ref().ok())
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Panel,
    Master,
}

#[derive(Default)]
pub struct UpdatesPage {
    panel: Option<File<PanelImage>>,
    master: Option<File<MasterImage>>,
    dialog: Option<(mpsc::Receiver<Option<PathBuf>>, Kind)>,
    last_dir: Option<PathBuf>,
    /// Said after a file dialog gave nothing, where one may not be possible.
    dialog_hint: Option<&'static str>,
    choices: BTreeMap<u8, Choice>,
    /// Pads whose panel update is waiting for a yes.
    confirm: BTreeSet<u8>,
    /// The master waiting for a yes: a pad's, or None for the one already in
    /// its bootloader.
    confirm_master: Option<Option<u8>>,
    master_error: Option<String>,
    /// Why a pad's update didn't start.
    errors: BTreeMap<u8, String>,
}

impl UpdatesPage {
    /// Dev aid with the screenshot: `KRAKENPAD_IMAGE=app.bin` or
    /// `KRAKENPAD_MASTER_IMAGE=master.hex` opens with it.
    pub fn new() -> Self {
        let mut page = UpdatesPage::default();
        if let Some(path) = std::env::var_os("KRAKENPAD_IMAGE") {
            page.open(Kind::Panel, path.into());
        }
        if let Some(path) = std::env::var_os("KRAKENPAD_MASTER_IMAGE") {
            page.open(Kind::Master, path.into());
        }
        page
    }

    fn open(&mut self, kind: Kind, path: PathBuf) {
        self.last_dir = path.parent().map(PathBuf::from);
        let data = std::fs::read(&path).map_err(|e| e.to_string());
        let path = path.display().to_string();
        match kind {
            Kind::Panel => {
                let image = data.and_then(|d| PanelImage::new(d).map_err(|e| e.to_string()));
                self.panel = Some(File { path, image });
                self.confirm.clear();
            }
            Kind::Master => {
                let image = data.and_then(|d| MasterImage::from_hex(&d).map_err(|e| e.to_string()));
                self.master = Some(File { path, image });
                self.confirm_master = None;
            }
        }
    }

    /// The system's file dialog, waited for on a thread of its own.
    fn pick(&mut self, kind: Kind, ctx: &egui::Context, frame: &eframe::Frame) {
        let mut d = rfd::AsyncFileDialog::new().set_parent(frame);
        d = match kind {
            Kind::Panel => d.add_filter("Panel firmware (.bin)", &["bin"]),
            Kind::Master => d.add_filter("Master firmware (.hex)", &["hex"]),
        };
        if let Some(dir) = self.last_dir.clone().or_else(std::env::home_dir) {
            d = d.set_directory(dir);
        }
        let (send, answer) = mpsc::channel();
        let ctx = ctx.clone();
        // The dialog is made here, on the main thread, as macOS requires.
        let picking = d.pick_file();
        std::thread::spawn(move || {
            let file = pollster::block_on(picking);
            // The window may have gone: then nobody wants the answer.
            let _ = send.send(file.map(|f| f.path().to_path_buf()));
            ctx.request_repaint();
        });
        self.dialog = Some((answer, kind));
    }

    /// A heading, the file chooser and what the file is.
    fn chooser(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, kind: Kind) {
        let (title, hint) = match kind {
            Kind::Master => (
                "Master firmware",
                "The .hex of a master build (master.ino.hex).",
            ),
            Kind::Panel => (
                "Panel firmware",
                "The .bin of a panel application (panel_firmware.bin).",
            ),
        };
        let file = match kind {
            Kind::Master => self.master.as_ref().map(|f| {
                let about = f.image.as_ref().map(|i| (i.len(), i.crc32()));
                (f.path.clone(), about.map_err(String::clone))
            }),
            Kind::Panel => self.panel.as_ref().map(|f| {
                let about = f.image.as_ref().map(|i| (i.len(), i.crc32()));
                (f.path.clone(), about.map_err(String::clone))
            }),
        };
        ui.strong(title);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.dialog.is_none(), egui::Button::new("Choose file…"))
                .clicked()
            {
                self.pick(kind, ui.ctx(), frame);
            }
            match &file {
                None => ui.weak(hint),
                Some((path, _)) => ui.label(path),
            };
        });
        match file {
            None => {}
            Some((_, Ok((len, crc)))) => {
                ui.label(format!("{len} bytes, CRC {crc:08X}"));
            }
            Some((_, Err(e))) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Can't use this file: {e}"),
                );
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        sdk: &Context,
        pads: &[Pad],
        shared: &Shared,
    ) {
        if let Some((answer, kind)) = &self.dialog
            && let Ok(answer) = answer.try_recv()
        {
            let kind = *kind;
            self.dialog = None;
            self.dialog_hint = None;
            match answer {
                Some(path) => self.open(kind, path),
                None => self.dialog_hint = crate::files::no_dialog_hint(),
            }
        }

        ui.heading("Updates");
        ui.label("Update a master before its panels.");
        if let Some(hint) = self.dialog_hint {
            ui.colored_label(ui.visuals().warn_fg_color, hint);
        }
        ui.add_space(8.0);
        self.chooser(ui, frame, Kind::Master);
        ui.add_space(6.0);
        self.chooser(ui, frame, Kind::Panel);
        ui.add_space(10.0);

        // A master's update belongs to no card while the pad is away.
        let master = sdk.master_update_status();
        if let Some(s) = &master {
            show_master(ui, s);
        }
        let running = master.as_ref().is_some_and(MasterUpdateStatus::running);
        let waiting = sdk.bootloaders_waiting();
        if !running && waiting > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "{waiting} Teensy(s) in the bootloader. It can be written with the \
                     master firmware above if it is a KrakenPad master's (the app can't tell)."
                ),
            );
            if waiting == 1 {
                self.master_button(ui, sdk, None, "Write this Teensy");
            }
        }
        if let Some(e) = &self.master_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }

        if pads.is_empty() {
            ui.label("No pads found.");
            return;
        }
        ui.horizontal_top(|ui| {
            for pad in pads {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(CARD_WIDTH);
                        self.card(ui, sdk, pad, shared, running, waiting);
                    });
                });
            }
        });
    }

    /// The button that writes a master, then its confirmation.
    fn master_button(&mut self, ui: &mut egui::Ui, sdk: &Context, target: Option<u8>, text: &str) {
        let Some(image) = File::image(&self.master) else {
            ui.add_enabled(false, egui::Button::new(text))
                .on_disabled_hover_text("Choose the master firmware first");
            return;
        };
        if self.confirm_master != Some(target) {
            if ui.button(text).clicked() {
                self.confirm_master = Some(target);
            }
            return;
        }
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "The pad drops off USB and nothing presses until it is back. \
             Not during play. Leave it plugged in. The saved config stays.",
        );
        ui.horizontal(|ui| {
            if ui.button("Update now").clicked() {
                self.master_error = sdk
                    .start_master_update(target, image)
                    .err()
                    .map(|e| format!("Not started: {e}"));
                self.confirm_master = None;
            }
            if ui.button("Not now").clicked() {
                self.confirm_master = None;
            }
        });
    }

    fn card(
        &mut self,
        ui: &mut egui::Ui,
        sdk: &Context,
        pad: &Pad,
        shared: &Shared,
        master_running: bool,
        bootloaders: usize,
    ) {
        let player = pad.player();
        ui.heading(format!("P{}", player + 1));
        let info = pad.info();
        let (major, minor, patch) = info.firmware_version;
        ui.label(format!(
            "Master {major}.{minor}.{patch}, build {:08X}",
            info.build_tag
        ));
        if let Some(status) = shared.status.get(&player) {
            let builds: BTreeSet<u32> = status.panels.iter().filter_map(|p| p.build_tag).collect();
            let builds: Vec<String> = builds.iter().map(|b| format!("{b:08X}")).collect();
            if !builds.is_empty() {
                ui.label(format!("Panels report build {}", builds.join(", ")));
            }
        }
        let status = pad.update_status();
        let running = status.as_ref().is_some_and(UpdateStatus::running);
        if !running && !master_running && bootloaders == 0 {
            self.master_button(ui, sdk, Some(player), "Update master");
        }
        ui.separator();
        let choice = self.choices.entry(player).or_default();
        egui::Grid::new(("update-panels", player))
            .num_columns(3)
            .min_col_width(CARD_WIDTH / 3.0 - 8.0)
            .show(ui, |ui| {
                for (p, name) in NAMES.iter().enumerate() {
                    ui.vertical(|ui| {
                        let mut on = choice.panels >> p & 1 != 0;
                        if ui
                            .add_enabled(!running, egui::Checkbox::new(&mut on, *name))
                            .changed()
                        {
                            choice.panels ^= 1 << p;
                        }
                        let text = status.as_ref().map_or("", |s| panel_text(s.panels[p]));
                        // The count is only fresh while copies are being checked.
                        let checking = status
                            .as_ref()
                            .is_some_and(|s| s.stage == UpdateStage::Verifying);
                        ui.weak(match status.as_ref().map(|s| s.panels[p]) {
                            Some(PanelUpdate::Receiving { missing }) if checking && missing > 0 => {
                                format!("{missing} to go")
                            }
                            _ => text.to_string(),
                        });
                    });
                    if p % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        ui.add_enabled(
            !running,
            egui::Checkbox::new(&mut choice.force, "Reinstall even if already on it"),
        );
        ui.add_space(6.0);

        if let Some(s) = &status {
            show_progress(ui, s);
        }
        if running {
            let committed = status.is_some_and(|s| s.committed);
            if ui
                .add_enabled(!committed, egui::Button::new("Cancel"))
                .on_disabled_hover_text("Installing: it has to finish")
                .clicked()
            {
                pad.cancel_update();
            }
            return;
        }

        if master_running {
            return;
        }
        let image = File::image(&self.panel);
        let choice = &self.choices[&player];
        if self.confirm.contains(&player)
            && let Some(image) = image
        {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "The lights freeze and nothing presses until it is done. \
                 Not during play. Leave the pad plugged in and powered.",
            );
            let mut answered = false;
            ui.horizontal(|ui| {
                if ui.button("Update now").clicked() {
                    answered = true;
                    let options = UpdateOptions {
                        panels: choice.panels,
                        force: choice.force,
                    };
                    match pad.start_panel_update(image, options) {
                        Ok(()) => self.errors.remove(&player),
                        Err(e) => self.errors.insert(player, format!("Not started: {e}")),
                    };
                }
                answered |= ui.button("Not now").clicked();
            });
            if answered {
                self.confirm.remove(&player);
            }
        } else if ui
            .add_enabled(
                image.is_some() && choice.panels != 0,
                egui::Button::new("Update panels"),
            )
            .clicked()
        {
            self.confirm.insert(player);
        }
        if let Some(e) = self.errors.get(&player) {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
    }
}

fn show_master(ui: &mut egui::Ui, s: &MasterUpdateStatus) {
    let who = s
        .player
        .map_or("Master".to_string(), |p| format!("P{} master", p + 1));
    match (s.stage, &s.result) {
        (MasterUpdateStage::Finished, Some(Ok(build))) => {
            ui.strong(format!("{who} updated: it now runs build {build:08X}"));
        }
        (MasterUpdateStage::Finished, Some(Err(e))) => {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("{who} update failed: {e}"),
            );
        }
        (stage, _) => {
            let (text, done) = match stage {
                MasterUpdateStage::Restarting => ("restarting into its bootloader…", 0.05),
                MasterUpdateStage::Writing => (
                    "writing… (erasing first takes a while)",
                    0.1 + 0.8 * s.blocks_written as f32 / s.blocks.max(1) as f32,
                ),
                MasterUpdateStage::Starting => ("waiting for it to come back…", 0.95),
                MasterUpdateStage::Finished => ("finishing…", 1.0),
            };
            ui.label(format!("{who}: {text}"));
            ui.add(egui::ProgressBar::new(done).desired_width(CARD_WIDTH));
        }
    }
    ui.add_space(8.0);
}

fn panel_text(p: PanelUpdate) -> &'static str {
    match p {
        PanelUpdate::Unknown => "",
        PanelUpdate::NoReply => "no reply",
        PanelUpdate::UpToDate => "already on it",
        PanelUpdate::Receiving { .. } => "receiving",
        PanelUpdate::Staged => "verified",
        PanelUpdate::Installed => "installed",
    }
}

fn show_progress(ui: &mut egui::Ui, s: &UpdateStatus) {
    let count = |want: PanelUpdate| s.panels.iter().filter(|&&p| p == want).count();
    match (s.stage, &s.result) {
        (UpdateStage::Finished, Some(Ok(()))) => {
            let installed = count(PanelUpdate::Installed);
            let missing: Vec<&str> = (0..NUM_PANELS)
                .filter(|&p| s.panels[p] == PanelUpdate::NoReply)
                .map(|p| NAMES[p])
                .collect();
            ui.strong(if installed == 0 {
                "Nothing to do: already on this image".to_string()
            } else {
                format!("Done: {installed} panel(s) now run {:08X}", s.image_crc)
            });
            if !missing.is_empty() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("Not updated, no reply: {}", missing.join(", ")),
                );
            }
        }
        (UpdateStage::Finished, Some(Err(e))) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("Update failed: {e}"));
            ui.label(if s.committed {
                "Panels are held in their bootloaders. Run the update again to finish."
            } else {
                "Nothing was installed."
            });
        }
        (stage, _) => {
            let (text, done) = match stage {
                UpdateStage::Holding => ("Stopping the panels…", 0.02),
                UpdateStage::Surveying => ("Asking what each panel runs…", 0.05),
                UpdateStage::Erasing => ("Making room…", 0.1),
                UpdateStage::Sending => (
                    "Sending…",
                    0.15 + 0.7 * s.blocks_sent as f32 / s.blocks.max(1) as f32,
                ),
                UpdateStage::Verifying => ("Checking each panel's copy…", 0.87),
                UpdateStage::Installing => ("Installing…", 0.93),
                UpdateStage::Finished => ("Finishing…", 1.0),
            };
            ui.label(text);
            ui.add(egui::ProgressBar::new(done));
        }
    }
}
