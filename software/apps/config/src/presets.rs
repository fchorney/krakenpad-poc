//! The Sensors page's row of presets and config files. Presets are kept on this
//! PC, written as soon as they change; a file or a preset applies to the pad
//! the page is editing, or to every pad.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, RichText};
use krakenpad::{MAX_GROUPS, Pad, PadConfig};

use crate::files::{self, Contents, Preset};
use crate::groups::{self, Group};

/// The preset last applied to each pad, by player.
pub type Marks = BTreeMap<u8, String>;

/// What the open file dialog is for.
enum Purpose {
    SaveConfig(Contents),
    Export(Preset),
    Load,
}

/// The "Save as preset" window.
struct Draft {
    name: String,
    /// Which of the built-in and the pad's groups go in, by position.
    chosen: Vec<bool>,
    /// The timing and footswitch settings too.
    settings: bool,
    /// Which sensors are off, too.
    on_off: bool,
}

#[derive(Default)]
pub struct PresetBar {
    /// Where the presets are kept, if this system has a place for them.
    store: Option<PathBuf>,
    presets: Vec<Preset>,
    /// The store exists but couldn't be read: leave it alone.
    store_broken: bool,
    /// The system dialog in progress: its answer, and what it was for.
    dialog: Option<(Receiver<Option<PathBuf>>, Purpose)>,
    current: Marks,
    last_dir: Option<PathBuf>,
    draft: Option<Draft>,
    /// A file read and waiting for a yes.
    loading: Option<(String, Contents)>,
    /// Config and applied preset as they were before the last preset or
    /// file.
    undo: Vec<(u8, PadConfig, Option<String>)>,
    /// What happened last, and whether it failed.
    message: Option<(String, bool)>,
}

impl PresetBar {
    pub fn new(current: Marks) -> Self {
        let store = eframe::storage_dir("KrakenPad Config").map(|d| d.join("presets.yaml"));
        let mut bar = PresetBar {
            store,
            current,
            ..Default::default()
        };
        if let Some(path) = bar.store.as_ref().filter(|p| p.exists()) {
            match files::read(path) {
                Ok(c) => bar.presets = c.presets,
                Err(e) => {
                    bar.store_broken = true;
                    bar.fail(format!(
                        "Presets not read, and won't be saved: {}: {e}",
                        path.display()
                    ));
                }
            }
        }
        bar
    }

    pub fn current(&self) -> &Marks {
        &self.current
    }

    /// The preset applied to this pad, and whether the pad has been changed
    /// from it since. None once the preset is deleted.
    fn mark(&self, player: u8, config: &PadConfig) -> Option<(String, bool)> {
        let name = self.current.get(&player)?;
        let preset = files::built_in()
            .into_iter()
            .chain(self.presets.iter().cloned())
            .find(|p| &p.name == name)?;
        Some((name.clone(), files::differs(config, &preset)))
    }

    fn apply(&mut self, targets: &[&Pad], preset: &Preset) {
        let ok = self.change(targets, |c| files::apply_preset(c, preset));
        for p in targets {
            self.current.insert(p.player(), preset.name.clone());
        }
        if ok {
            self.say(format!("Applied \"{}\"", preset.name));
        }
    }

    /// Replaces a saved preset's values with what `config` has now.
    fn update(&mut self, player: u8, config: &PadConfig, at: usize) {
        let Some(old) = self.presets.get(at) else {
            return;
        };
        let new = files::update(config, old);
        let name = new.name.clone();
        let differ = files::changes(config, &new);
        let mut list = self.presets.clone();
        list[at] = new;
        self.keep(list);
        self.current.insert(player, name.clone());
        // `keep` says so itself if it couldn't save.
        if differ == 0 {
            self.say(format!("Updated \"{name}\""));
        } else {
            self.say(format!(
                "Updated \"{name}\", but its groups can't hold {differ} sensors' own values"
            ));
        }
    }

    /// An edit made by hand since: undoing would throw it away too.
    pub fn forget_undo(&mut self) {
        self.undo.clear();
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), false));
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), true));
    }

    fn keep(&mut self, presets: Vec<Preset>) {
        self.presets = presets;
        let Some(path) = self.store.clone().filter(|_| !self.store_broken) else {
            return;
        };
        let contents = Contents {
            presets: self.presets.clone(),
            ..Default::default()
        };
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        if let Err(e) = made
            .map_err(|e| e.to_string())
            .and_then(|()| files::write(&path, &contents))
        {
            self.fail(format!("Presets not saved: {e}"));
        }
    }

    /// Changes each pad's config, remembering what it was.
    fn change(&mut self, pads: &[&Pad], with: impl Fn(&mut PadConfig)) -> bool {
        let mut undo = Vec::new();
        let mut ok = true;
        for p in pads {
            let Some(before) = p.config() else { continue };
            let mut after = before;
            with(&mut after);
            match p.queue_config(&after) {
                Ok(()) => undo.push((p.player(), before, self.current.get(&p.player()).cloned())),
                Err(e) => {
                    self.fail(format!("P{}: {e}", p.player() + 1));
                    ok = false;
                }
            }
        }
        self.undo = undo;
        ok
    }

    /// Puts the config back, on whichever pads were changed.
    fn undo(&mut self, pads: &[Pad]) {
        self.say("Undone");
        for (player, before, mark) in std::mem::take(&mut self.undo) {
            match mark {
                Some(name) => self.current.insert(player, name),
                None => self.current.remove(&player),
            };
            if let Some(p) = pads.iter().find(|p| p.player() == player)
                && let Err(e) = p.queue_config(&before)
            {
                self.fail(format!("P{}: {e}", player + 1));
            }
        }
    }

    /// Opens the system's dialog. It answers on a thread, so the window keeps
    /// drawing and nothing runs inside its event handling.
    fn open_dialog(
        &mut self,
        ctx: &egui::Context,
        parent: &eframe::Frame,
        purpose: Purpose,
        file_name: &str,
    ) {
        let mut d = rfd::AsyncFileDialog::new()
            .set_parent(parent)
            .add_filter("KrakenPad (.yaml)", &["yaml", "yml"]);
        if let Some(dir) = self.last_dir.clone().or_else(std::env::home_dir) {
            d = d.set_directory(dir);
        }
        let (send, answer) = mpsc::channel();
        let ctx = ctx.clone();
        let done = move |file: Option<rfd::FileHandle>| {
            // The window may have gone: then nobody wants the answer.
            let _ = send.send(file.map(|f| f.path().to_path_buf()));
            ctx.request_repaint();
        };
        // The dialog is made here, on the main thread, as macOS requires.
        match purpose {
            Purpose::Load => {
                let picking = d.pick_file();
                std::thread::spawn(move || done(pollster::block_on(picking)));
            }
            _ => {
                let saving = d.set_file_name(file_name).save_file();
                std::thread::spawn(move || done(pollster::block_on(saving)));
            }
        }
        self.dialog = Some((answer, purpose));
    }

    /// The row, and whichever window it has open. `targets` are the pads that
    /// changes go to; `editing` is the one on screen, which files are saved
    /// from and new presets are taken from.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        pads: &[Pad],
        editing: &Pad,
        targets: &[&Pad],
    ) {
        let config = editing.config();
        let pad_groups = editing.sensor_groups();
        let mut apply = None;
        let mark = config.as_ref().and_then(|c| self.mark(editing.player(), c));
        let changed_tip = "Changed since this preset was applied";
        let idle = self.dialog.is_none();
        ui.horizontal(|ui| {
            ui.label("Presets");
            for p in files::built_in() {
                let tip = format!(
                    "Every sensor to press {}, release {}, re-press {} (not yet tuned)",
                    p.entries[0].press, p.entries[0].release, p.entries[0].repress
                );
                let on = mark.as_ref().filter(|m| m.0 == p.name);
                let (label, tip) = match on {
                    Some((_, true)) => (format!("{} *", p.name), format!("{changed_tip}. {tip}")),
                    _ => (p.name.clone(), tip),
                };
                let button = egui::Button::selectable(on.is_some(), label);
                if ui.add(button).on_hover_text(tip).clicked() {
                    apply = Some(p);
                }
            }
            let mut remove = None;
            let mut export = None;
            let mut update = None;
            let mine = mark
                .as_ref()
                .filter(|m| self.presets.iter().any(|p| p.name == m.0));
            let title = match mine {
                Some((name, true)) => format!("Mine: {name} *"),
                Some((name, false)) => format!("Mine: {name}"),
                None => "Mine".to_string(),
            };
            ui.menu_button(title, |ui| {
                if self.presets.is_empty() {
                    ui.weak("None saved on this computer.");
                }
                for (i, p) in self.presets.iter().enumerate() {
                    ui.menu_button(&p.name, |ui| {
                        for e in &p.entries {
                            ui.weak(format!(
                                "{}: {}/{}/{}",
                                e.group, e.press, e.release, e.repress
                            ));
                        }
                        if p.settings.is_some() {
                            ui.weak("and timing and footswitch settings");
                        }
                        if let Some(off) = p.off {
                            ui.weak(format!("and sensors on or off: {}", off_text(off)));
                        }
                        if ui.button("Apply").clicked() {
                            apply = Some(p.clone());
                        }
                        if ui
                            .add_enabled(config.is_some(), egui::Button::new("Update"))
                            .on_hover_text(
                                "Replace its values with this pad's, for the same groups",
                            )
                            .clicked()
                        {
                            update = Some(i);
                        }
                        if ui.button("Export…").clicked() {
                            export = Some(p.clone());
                        }
                        if ui.button("Delete").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let (Some(i), Some(c)) = (update, &config) {
                self.update(editing.player(), c, i);
            }
            if let Some(i) = remove {
                let mut list = self.presets.clone();
                let gone = list.remove(i);
                self.keep(list);
                self.say(format!("Deleted \"{}\"", gone.name));
            }
            if let Some(p) = export {
                let name = format!("{}.yaml", p.name.replace(['/', '\\', ':'], "-"));
                self.open_dialog(ui.ctx(), frame, Purpose::Export(p), &name);
            }
            if ui.button("Save as preset…").clicked() {
                let count = groups::built_in().len() + pad_groups.as_ref().map_or(0, Vec::len);
                let mut chosen = vec![false; count];
                chosen[0] = true;
                self.draft = Some(Draft {
                    name: String::new(),
                    chosen,
                    settings: true,
                    on_off: true,
                });
            }
            ui.add_space(16.0);
            if ui
                .add_enabled(idle && config.is_some(), egui::Button::new("Save file…"))
                .on_hover_text(
                    "This pad's thresholds, sensors on or off, settings, lights and groups, \
                     and your presets",
                )
                .clicked()
                && let Some(c) = &config
            {
                let contents = Contents {
                    thresholds: files::thresholds(c),
                    off: Some(files::off_sensors(c)),
                    settings: Some(c.settings),
                    groups: pad_groups.clone().unwrap_or_default(),
                    presets: self.presets.clone(),
                    lights: editing.lights(),
                };
                let name = format!("krakenpad-p{}.yaml", editing.player() + 1);
                self.open_dialog(ui.ctx(), frame, Purpose::SaveConfig(contents), &name);
            }
            if ui
                .add_enabled(idle, egui::Button::new("Load file…"))
                .on_hover_text("A saved config or an exported preset")
                .clicked()
            {
                self.open_dialog(ui.ctx(), frame, Purpose::Load, "");
            }
            if !self.undo.is_empty()
                && ui
                    .button("Undo")
                    .on_hover_text("The pad as it was before the preset or file")
                    .clicked()
            {
                self.undo(pads);
            }
        });
        // Always a line, so nothing below moves when there is something to say.
        match &self.message {
            Some((text, true)) => {
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
            Some((text, false)) => {
                ui.weak(text);
            }
            None => {
                ui.label("");
            }
        }

        if let Some(p) = apply {
            self.apply(targets, &p);
        }
        self.finish_dialog();
        if let Some(config) = config {
            self.show_draft(
                ui.ctx(),
                editing.player(),
                &config,
                pad_groups.as_deref().unwrap_or_default(),
            );
        }
        self.show_loading(ui.ctx(), editing, targets);
    }

    /// Acts on the system dialog's answer, once it has one.
    fn finish_dialog(&mut self) {
        let Some((answer, _)) = &self.dialog else {
            return;
        };
        let picked = match answer.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(path) => path,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some((_, purpose)) = self.dialog.take() else {
            return;
        };
        let Some(mut path) = picked else {
            if let Some(hint) = files::no_dialog_hint() {
                self.fail(hint);
            }
            return;
        };
        // Not every system's dialog adds the extension.
        if !matches!(purpose, Purpose::Load) && path.extension().is_none() {
            path.set_extension("yaml");
        }
        self.last_dir = path.parent().map(PathBuf::from);
        let shown = path.display().to_string();
        let written = match purpose {
            Purpose::SaveConfig(c) => files::write(&path, &c),
            Purpose::Export(p) => files::write(
                &path,
                &Contents {
                    presets: vec![p],
                    ..Default::default()
                },
            ),
            Purpose::Load => {
                match files::read(&path) {
                    Ok(c) => self.loading = Some((shown, c)),
                    Err(e) => self.fail(format!("{shown}: {e}")),
                }
                return;
            }
        };
        match written {
            Ok(()) => self.say(format!("Saved {shown}")),
            Err(e) => self.fail(format!("{shown}: {e}")),
        }
    }

    fn show_draft(
        &mut self,
        ctx: &egui::Context,
        player: u8,
        config: &PadConfig,
        custom: &[Group],
    ) {
        let Some(mut draft) = self.draft.take() else {
            return;
        };
        let all: Vec<Group> = groups::built_in()
            .into_iter()
            .chain(custom.iter().cloned())
            .collect();
        draft.chosen.resize(all.len(), false);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("save-preset")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Save as preset");
            ui.label("Takes the values this pad has now.");
            ui.add_space(6.0);
            ui.add(egui::TextEdit::singleline(&mut draft.name).hint_text("Name"));
            ui.add_space(6.0);
            ui.label("Groups to include. A smaller group overrides a larger one.");
            let picked: Vec<Group> = all
                .iter()
                .zip(&draft.chosen)
                .filter(|(_, on)| **on)
                .map(|(g, _)| g.clone())
                .collect();
            let name = draft.name.trim().to_string();
            let preset = files::capture(&name, config, &picked, draft.settings, draft.on_off);
            for (g, on) in all.iter().zip(&mut draft.chosen) {
                ui.horizontal(|ui| {
                    ui.checkbox(on, &g.name);
                    if let Some(e) = preset.entries.iter().find(|e| e.group == g.name) {
                        ui.weak(format!(
                            "press {}, release {}, re-press {}",
                            e.press, e.release, e.repress
                        ));
                    }
                });
            }
            ui.add_space(6.0);
            ui.checkbox(&mut draft.settings, "Timing and footswitch settings");
            ui.checkbox(
                &mut draft.on_off,
                format!(
                    "Which sensors are off: {}",
                    off_text(files::off_sensors(config))
                ),
            );
            ui.add_space(6.0);
            let differ = files::changes(config, &preset);
            if differ > 0 {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("{differ} sensors differ from this; applying it would change them."),
                );
            } else {
                ui.weak("Matches every sensor as it is now.");
            }
            let built_in = files::built_in().iter().any(|p| p.name == name);
            let replaces = self.presets.iter().any(|p| p.name == name);
            ui.horizontal(|ui| {
                let label = if replaces { "Replace" } else { "Save" };
                let ready = !name.is_empty() && !built_in && !preset.entries.is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(label))
                    .on_disabled_hover_text("Needs a name of its own and a group")
                    .clicked()
                {
                    let (list, _) = files::merge(
                        &self.presets,
                        std::slice::from_ref(&preset),
                        |p| &p.name,
                        usize::MAX,
                    );
                    self.keep(list);
                    self.current.insert(player, name.clone());
                    self.say(format!("Saved preset \"{name}\""));
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if !close && !modal.should_close() {
            self.draft = Some(draft);
        }
    }

    fn show_loading(&mut self, ctx: &egui::Context, editing: &Pad, targets: &[&Pad]) {
        let Some((path, contents)) = self.loading.take() else {
            return;
        };
        let pads: Vec<String> = targets
            .iter()
            .map(|p| format!("P{}", p.player() + 1))
            .collect();
        let pads = pads.join(" and ");
        let mut load = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("load-file")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Load file");
            ui.label(RichText::new(&path).weak());
            ui.add_space(6.0);
            if !contents.thresholds.is_empty() {
                ui.label(format!(
                    "Thresholds for {} sensors, replacing {pads}'s.",
                    contents.thresholds.len()
                ));
            }
            if let Some(off) = contents.off {
                ui.label(format!(
                    "Sensors on or off, replacing {pads}'s: {}.",
                    off_text(off)
                ));
            }
            if contents.settings.is_some() {
                ui.label(format!(
                    "Timing and footswitch settings, replacing {pads}'s."
                ));
            }
            if !contents.groups.is_empty() {
                let names: Vec<&str> = contents.groups.iter().map(|g| g.name.as_str()).collect();
                ui.label(format!("Groups for {pads}: {}", names.join(", ")));
            }
            if !contents.presets.is_empty() {
                let names: Vec<&str> = contents.presets.iter().map(|p| p.name.as_str()).collect();
                ui.label(format!("Presets for this computer: {}", names.join(", ")));
                ui.weak("These are added to yours, not applied. One of the same name is replaced.");
            }
            if contents.lights.is_some() {
                ui.label(format!("Light settings, replacing {pads}'s."));
            }
            let empty = contents == Contents::default();
            if empty {
                ui.label("The file holds nothing.");
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                load = ui.add_enabled(!empty, egui::Button::new("Load")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if load {
            self.load(&contents, editing, targets);
        } else if !cancel && !modal.should_close() {
            self.loading = Some((path, contents));
        }
    }

    fn load(&mut self, c: &Contents, editing: &Pad, targets: &[&Pad]) {
        self.say("Loaded");
        let mut left = Vec::new();
        if !c.presets.is_empty() {
            let (list, _) = files::merge(&self.presets, &c.presets, |p| &p.name, usize::MAX);
            self.keep(list);
        }
        if !c.thresholds.is_empty() || c.settings.is_some() || c.off.is_some() {
            self.change(targets, |config| {
                files::apply_thresholds(config, &c.thresholds);
                if let Some(s) = c.settings {
                    config.settings = s;
                }
                if let Some(off) = c.off {
                    files::apply_off(config, off);
                }
            });
            for p in targets {
                self.current.remove(&p.player());
            }
        }
        if let Some(lights) = c.lights {
            for p in targets {
                if let Err(e) = p.queue_lights(&lights) {
                    self.fail(format!("P{}: lights not loaded: {e}", p.player() + 1));
                }
            }
        }
        if !c.groups.is_empty() {
            // A save of a few milliseconds, on a click: fine on the UI thread.
            for p in targets {
                let Some(have) = p.sensor_groups() else {
                    self.fail(format!(
                        "P{}: this master can't store groups",
                        p.player() + 1
                    ));
                    continue;
                };
                let (list, over) = files::merge(&have, &c.groups, |g| &g.name, MAX_GROUPS);
                if let Err(e) = p.set_sensor_groups(&list) {
                    self.fail(format!("P{}: groups not saved: {e}", p.player() + 1));
                } else if p.player() == editing.player() {
                    left = over;
                }
            }
        }
        if !left.is_empty() {
            self.fail(format!(
                "Loaded, but no room for these groups ({MAX_GROUPS} at most): {}",
                left.join(", ")
            ));
        }
    }
}

fn off_text(off: groups::Sensors) -> String {
    match off.count_ones() {
        0 => "none off".to_string(),
        n => format!("{n} off"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use krakenpad::sim::{SimPad, Simulator};

    use super::*;

    #[test]
    fn a_loaded_file_reaches_the_pad_and_undoes() {
        let sim = Simulator::new();
        sim.plug(SimPad::default());
        let sdk = sim.context().unwrap();
        let start = Instant::now();
        while sdk.pads().first().and_then(Pad::config).is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no pad");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pads = sdk.pads();
        let pad = &pads[0];
        let before = pad.config().unwrap();
        // No store: a test must not touch this computer's presets.
        let mut bar = PresetBar::default();
        let contents = Contents {
            thresholds: vec![files::Threshold {
                panel: 1,
                ch: 0,
                press: 870,
                release: 865,
                repress: 880,
            }],
            off: Some(groups::sensor(4, 0)),
            settings: Some(krakenpad::PadSettings {
                repress: false,
                ..Default::default()
            }),
            groups: vec![Group {
                name: "Ups".into(),
                sensors: groups::panel(1),
            }],
            presets: files::built_in(),
            lights: None,
        };
        bar.load(&contents, pad, &[pad]);
        assert_eq!(bar.message, Some(("Loaded".into(), false)));
        assert_eq!(pad.config().unwrap().panels[1].channels[0].press, 870);
        assert_eq!(pad.sensor_groups().unwrap(), contents.groups);
        assert!(!pad.config().unwrap().settings.repress);
        assert!(!pad.config().unwrap().panels[4].channels[0].enabled);
        assert_eq!(bar.presets, contents.presets);
        bar.undo(&pads);
        assert_eq!(pad.config().unwrap(), before);

        let low = files::built_in().remove(0);
        bar.apply(&[pad], &low);
        let mark = |bar: &PresetBar| bar.mark(0, &pad.config().unwrap());
        assert_eq!(mark(&bar), Some(("Low".into(), false)));
        let mut edited = pad.config().unwrap();
        edited.panels[0].channels[0].press -= 1;
        pad.queue_config(&edited).unwrap();
        assert_eq!(mark(&bar), Some(("Low".into(), true)));
        bar.undo(&pads);
        assert_eq!(mark(&bar), None, "as before the preset");
        pad.flush_config().unwrap();
    }
}
