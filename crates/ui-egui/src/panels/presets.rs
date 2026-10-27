//! Effect presets in the UI: the Presets bin of the Effects panel (built-in and user presets; drag
//! onto a clip or double-click to apply to the selection; right-click a user preset to delete or
//! export it) and the Save Preset dialog (Effect Controls ▸ right-click an effect ▸ Save Preset…).
//!
//! Save Preset… is offered by every place that edits an effect: Effect Controls (right-click the
//! effect), the Lumetri Color panel (header button and right-click) and the audio Clip Fx
//! Editor windows. User presets can be renamed, deleted and exported from their right-click menu;
//! a saved Lumetri Color effect is also listed under Lumetri Presets ▸ Saved Looks (`effects.rs`).
//!
//! Automation ids: `effects.preset.<name>`, `effects.presetMenu.<item>`, `savePreset.name`, `savePreset.description`,
//! `savePreset.keyframes.<scale|anchorIn|anchorOut|none>`, `savePreset.ok`, `savePreset.cancel`.

use egui::{Align2, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::native_dialogs::FileDialog;
use crate::state::SavePresetDraft;
use crate::theme::Tokens;

/// The rows of the Presets folder (inside the Effects panel's scroll area).
pub fn folder_rows(app: &mut FilmcraftApp, ui: &mut egui::Ui, filter: &str) -> Option<(String, String)> {
    let t = app.tokens;
    let mut action = None;
    for p in app.session.presets.all() {
        if !crate::i18n::matches_query(&p.name, filter) {
            continue;
        }
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
        if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, t.hover);
        }
        // inside the Presets folder: icon and label one level deeper than it (#2329)
        let x = r.min.x + crate::panels::effects::tree_x(1) + 18.0;
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(x, r.center().y), vec2(13.0, 13.0)),
            Icon::Sparkle,
            if p.builtin { t.text_dim } else { t.accent },
        );
        ui.painter().text(pos2(x + 12.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(&p.name), Tokens::ui(12.0), t.text);
        app.auto.add(&format!("effects.preset.{}", p.name), r, &p.name);
        let tip = crate::i18n::t(if p.description.is_empty() { &p.name } else { &p.description }).to_string();
        let resp = resp.on_hover_text(tip);
        if resp.drag_started() {
            crate::panels::start_drag_effect(ui, &format!("preset:{}", p.name));
        }
        if resp.double_clicked() {
            action = Some(("presets.apply".to_string(), p.name.clone()));
        }
        if let Some(a) = row_menu(app, &resp, &p.name, p.builtin) {
            action = Some(a);
        }
    }
    action
}

/// Right-click menu of a preset in the Effects panel (the Presets bin, and a saved Lumetri look
/// under Lumetri Presets): Apply to Selected Clips, Rename Preset…, Delete Preset (user presets
/// only), Export Preset…, Import Presets…. Automation ids `effects.presetMenu.<item>`. The
/// command to run, with the preset's name, when one is chosen.
pub fn row_menu(app: &mut FilmcraftApp, resp: &egui::Response, name: &str, builtin: bool) -> Option<(String, String)> {
    let mut action = None;
    resp.context_menu(|ui| {
        let mut item = |ui: &mut egui::Ui, id: &str, label: &str, cmd: &str, with_name: bool| {
            let b = ui.button(label);
            app.auto.add(&format!("effects.presetMenu.{id}"), b.rect, label);
            if b.clicked() {
                action = Some((cmd.to_string(), if with_name { name.to_string() } else { String::new() }));
                ui.close();
            }
        };
        item(ui, "applyPreset", tl!("Apply to Selected Clips"), "presets.apply", true);
        if !builtin {
            item(ui, "rename", tl!("Rename Preset…"), "presets.rename", true);
            item(ui, "delete", tl!("Delete Preset"), "presets.delete", true);
        }
        item(ui, "export", tl!("Export Preset…"), "presets.export", true);
        item(ui, "import", tl!("Import Presets…"), "presets.import", false);
    });
    action
}

/// The Rename Preset dialog (`presets.rename`). Automation ids `renamePreset.name`,
/// `renamePreset.ok`, `renamePreset.cancel`.
pub fn rename_dialog(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some((from, mut to)) = app.ui.rename_preset.clone() else { return };
    let mut open = true;
    let mut close = false;
    let mut apply = false;
    egui::Window::new(tl!("Rename Preset")).id(egui::Id::new("Rename Preset")).open(&mut open).collapsible(false).resizable(false).default_width(300.0).show(
        ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(tl!("Name:"));
                let r = ui.text_edit_singleline(&mut to);
                app.auto.add("renamePreset.name", r.rect, "Name");
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let c = ui.button(tl!("Cancel"));
                app.auto.add("renamePreset.cancel", c.rect, "Cancel");
                let o = ui.add_enabled(!to.trim().is_empty() && to.trim() != from, egui::Button::new(tl!("OK")));
                app.auto.add("renamePreset.ok", o.rect, "OK");
                apply = o.clicked();
                close = apply || c.clicked();
            });
        },
    );
    app.ui.rename_preset = if close || !open { None } else { Some((from.clone(), to.clone())) };
    if apply && let Err(e) = app.session.execute("presets.rename", json!({"name": from, "to": to.trim()})) {
        app.ui.status = e.to_string();
    }
}

/// Run a Presets-bin action.
pub fn run(app: &mut FilmcraftApp, cmd: &str, name: &str) {
    let r = match cmd {
        "presets.apply" => app.session.execute(cmd, json!({"preset": name})),
        "presets.delete" => app.session.execute(cmd, json!({"name": name})),
        "presets.rename" => {
            app.ui.rename_preset = Some((name.to_string(), name.to_string()));
            return;
        }
        "presets.export" => {
            let name = name.to_string();
            app.pick_ui(FileDialog::save_as(tl!("Effect presets"), &["json"], &format!("{name}.json")), move |app, paths| {
                let Some(path) = paths.into_iter().next() else { return };
                if let Err(e) = app.session.execute("presets.export", json!({"path": path, "names": [name]})) {
                    app.ui.status = e.to_string();
                }
            });
            return;
        }
        "presets.import" => {
            app.pick_ui(FileDialog::open_file(tl!("Effect presets"), &["json"]), |app, paths| {
                let Some(path) = paths.into_iter().next() else { return };
                if let Err(e) = app.session.execute("presets.import", json!({"path": path})) {
                    app.ui.status = e.to_string();
                }
            });
            return;
        }
        _ => return,
    };
    if let Err(e) = r {
        app.ui.status = e.to_string();
    }
}

/// Open the Save Preset dialog for effects of a clip.
pub fn open_save(app: &mut FilmcraftApp, clip: u64, effects: Vec<usize>, name: &str) {
    app.ui.save_preset = Some(SavePresetDraft { clip, effects, name: name.to_string(), description: String::new(), keyframes: "scale".into() });
}

pub fn save_dialog(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(mut d) = app.ui.save_preset.clone() else { return };
    let mut open = true;
    let mut close = false;
    let mut apply = false;
    egui::Window::new(tl!("Save Preset")).id(egui::Id::new("Save Preset")).open(&mut open).collapsible(false).resizable(false).default_width(340.0).show(
        ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(tl!("Name:"));
                let r = ui.text_edit_singleline(&mut d.name);
                app.auto.add("savePreset.name", r.rect, "Name");
            });
            ui.add_space(4.0);
            ui.label(egui::RichText::new(tl!("Type")).strong());
            for (key, label) in [
                ("scale", tl!("Scale")),
                ("anchorIn", tl!("Anchor to In Point")),
                ("anchorOut", tl!("Anchor to Out Point")),
                ("none", tl!("Without keyframes")),
            ] {
                let r = ui.radio(d.keyframes == key, label);
                app.auto.add(&format!("savePreset.keyframes.{key}"), r.rect, label);
                if r.clicked() {
                    d.keyframes = key.into();
                }
            }
            ui.add_space(4.0);
            ui.label(tl!("Description:"));
            let r = ui.text_edit_multiline(&mut d.description);
            app.auto.add("savePreset.description", r.rect, "Description");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let c = ui.button(tl!("Cancel"));
                app.auto.add("savePreset.cancel", c.rect, "Cancel");
                let o = ui.add_enabled(!d.name.trim().is_empty(), egui::Button::new(tl!("OK")));
                app.auto.add("savePreset.ok", o.rect, "OK");
                apply = o.clicked();
                close = apply || c.clicked();
            });
        },
    );
    app.ui.save_preset = if close || !open { None } else { Some(d.clone()) };
    if apply {
        let r = app.session.execute(
            "presets.save",
            json!({"clip": d.clip, "effects": d.effects, "name": d.name.trim(), "description": d.description, "keyframes": d.keyframes}),
        );
        match r {
            Ok(_) => app.ui.status = tlf!("Saved preset “{name}”", name = d.name.trim()),
            Err(e) => app.ui.status = e.to_string(),
        }
    }
}
