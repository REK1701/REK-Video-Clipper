//! Effect presets in the UI: the Presets bin of the Effects panel (built-in and user presets; drag
//! onto a clip or double-click to apply to the selection; right-click a user preset to delete or
//! export it) and the Save Preset dialog (Effect Controls ▸ right-click an effect ▸ Save Preset…).
//!
//! Save Preset… is offered by every place that edits an effect: Effect Controls (right-click the
//! effect), the Lumetri Color panel (header button and right-click) and the audio Clip Fx
//! Editor windows. User presets can be renamed, deleted and exported from their right-click menu;
//! a saved Lumetri Color effect is also listed under Lumetri Presets ▸ Saved Looks (`effects.rs`).
//!
//! The Presets bin has user bins like Premiere's (right-click Presets ▸ New Presets Bin; a bin's menu
//! renames and deletes it; Move to Bin ▸ in a preset's menu, or drag the preset onto a bin).
//!
//! Automation ids: `effects.preset.<name>`, `effects.presetMenu.<item>`, `effects.presetsMenu.<item>`,
//! `effects.binMenu.<item>`, `effects.folder.Presets/<bin>`, `presetBin.name|ok|cancel`, `savePreset.name`, `savePreset.description`,
//! `savePreset.keyframes.<scale|anchorIn|anchorOut|none>`, `savePreset.ok`, `savePreset.cancel`.

use egui::{Align2, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::native_dialogs::FileDialog;
use crate::state::SavePresetDraft;
use crate::theme::Tokens;

/// Does anything in the Presets bin match the search? (Without one: always, the built-ins are there.)
pub fn any_match(app: &FilmcraftApp, filter: &str) -> bool {
    filter.is_empty()
        || app.session.presets.all().iter().any(|p| crate::i18n::matches_query(&p.name, filter))
        || app.session.presets.bins.iter().any(|b| crate::i18n::matches_query(filmcraft_engine::presets::bin_leaf(b), filter))
}

/// Does bin `bin` hold a preset or a bin matching the search?
fn bin_matches(app: &FilmcraftApp, bin: &str, filter: &str) -> bool {
    use filmcraft_engine::presets::{bin_leaf, in_bin};
    filter.is_empty()
        || app.session.presets.bins.iter().any(|b| in_bin(b, bin) && crate::i18n::matches_query(bin_leaf(b), filter))
        || app.session.presets.user.iter().any(|p| in_bin(&p.bin, bin) && crate::i18n::matches_query(&p.name, filter))
}

/// Right-click menu of the Presets folder row: New Presets Bin…, Import Presets….
pub fn top_menu(app: &mut FilmcraftApp, resp: &egui::Response) -> Option<(String, String)> {
    let mut action = None;
    resp.context_menu(|ui| {
        let b = ui.button(tl!("New Presets Bin"));
        app.auto.add("effects.presetsMenu.newBin", b.rect, "New Presets Bin");
        if b.clicked() {
            app.ui.bin_dialog = Some(("new".into(), String::new(), String::new()));
            ui.close();
        }
        let b = ui.button(tl!("Import Presets…"));
        app.auto.add("effects.presetsMenu.import", b.rect, "Import Presets…");
        if b.clicked() {
            action = Some(("presets.import".to_string(), String::new()));
            ui.close();
        }
        // `<data dir>/Effect Presets`: Premiere .prfpset and preset .json files dropped there load by themselves
        let b = ui.button(tl!("Scan Presets Folder"));
        app.auto.add("effects.presetsMenu.scan", b.rect, "Scan Presets Folder");
        if b.clicked() {
            action = Some(("presets.scan".to_string(), String::new()));
            ui.close();
        }
    });
    action
}

/// The rows of the Presets folder (inside the Effects panel's scroll area): the user's bins, then
/// the presets at the top.
pub fn folder_rows(app: &mut FilmcraftApp, ui: &mut egui::Ui, filter: &str) -> Option<(String, String)> {
    let all = app.session.presets.all();
    let mut action = None;
    rows_in(app, ui, filter, &all, "", 0, &mut action);
    action
}

/// The bins inside `parent` (a folder at tree depth `depth`), each with what is in it, then the
/// presets that are directly in `parent`.
fn rows_in(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    filter: &str,
    all: &[filmcraft_engine::presets::EffectPreset],
    parent: &str,
    depth: usize,
    action: &mut Option<(String, String)>,
) {
    use filmcraft_engine::presets::bin_leaf;
    let t = app.tokens;
    for bin in app.session.presets.bins_in(parent) {
        if !bin_matches(app, &bin, filter) {
            continue;
        }
        let key = format!("Presets/{bin}");
        let (open, resp) = crate::panels::effects::folder_row_resp(app, ui, &key, depth + 1, filter, Some(bin_leaf(&bin)));
        // a preset dragged onto the bin moves into it
        if let Some(name) = crate::panels::dragged_effect(ui).and_then(|e| e.strip_prefix("preset:").map(str::to_string))
            && ui.rect_contains_pointer(resp.rect)
        {
            ui.painter().rect_stroke(resp.rect, 2.0, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
            if crate::panels::released(ui.ctx()) {
                if let Err(e) = app.session.execute("presets.move", json!({"name": name, "bin": bin})) {
                    app.ui.status = e.to_string();
                }
                crate::panels::clear_drag(ui);
            }
        }
        if let Some(a) = bin_menu(app, &resp, &bin) {
            *action = Some(a);
        }
        if open {
            rows_in(app, ui, filter, all, &bin, depth + 1, action);
        }
    }
    for p in all.iter().filter(|p| p.bin == parent && crate::i18n::matches_query(&p.name, filter)) {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
        if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, t.hover);
        }
        // inside its folder: icon and label one level deeper than it (#2329)
        let x = r.min.x + crate::panels::effects::tree_x(depth + 1) + 18.0;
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
            *action = Some(("presets.apply".to_string(), p.name.clone()));
        }
        if let Some(a) = row_menu(app, &resp, &p.name, p.builtin) {
            *action = Some(a);
        }
    }
}

/// Right-click menu of a bin: New Presets Bin (inside it), Rename Bin…, Delete Bin. Automation ids
/// `effects.binMenu.<item>`.
fn bin_menu(app: &mut FilmcraftApp, resp: &egui::Response, bin: &str) -> Option<(String, String)> {
    let mut action = None;
    resp.context_menu(|ui| {
        let mut item = |ui: &mut egui::Ui, id: &str, label: &str| -> bool {
            let b = ui.button(label);
            app.auto.add(&format!("effects.binMenu.{id}"), b.rect, label);
            let clicked = b.clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, "newBin", tl!("New Presets Bin")) {
            app.ui.bin_dialog = Some(("new".into(), bin.to_string(), String::new()));
        }
        if item(ui, "rename", tl!("Rename Bin…")) {
            app.ui.bin_dialog = Some(("rename".into(), bin.to_string(), filmcraft_engine::presets::bin_leaf(bin).to_string()));
        }
        if item(ui, "delete", tl!("Delete Bin")) {
            action = Some(("presets.deleteBin".to_string(), bin.to_string()));
        }
    });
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
        // Move to Bin ▸ (the top of the Presets bin, or one of the user's bins)
        let moves: Vec<(String, String)> = if builtin {
            Vec::new()
        } else {
            std::iter::once((String::new(), tl!("Presets").to_string())).chain(app.session.presets.bins.iter().map(|b| (b.clone(), b.clone()))).collect()
        };
        if !moves.is_empty() {
            let current = app.session.presets.user.iter().find(|p| p.name == name).map(|p| p.bin.clone()).unwrap_or_default();
            let menu = ui.menu_button(tl!("Move to Bin"), |ui| {
                for (bin, label) in &moves {
                    let b = ui.add_enabled(*bin != current, egui::Button::new(label));
                    app.auto.add(&format!("effects.presetMenu.moveTo.{bin}"), b.rect, label);
                    if b.clicked() {
                        if let Err(e) = app.session.execute("presets.move", json!({"name": name, "bin": bin})) {
                            app.ui.status = e.to_string();
                        }
                        ui.close();
                    }
                }
            });
            app.auto.add("effects.presetMenu.moveToBin", menu.response.rect, "Move to Bin");
        }
    });
    action
}

/// The New Presets Bin / Rename Bin dialog (`UiState::bin_dialog` = kind, the parent or the bin,
/// the name). Automation ids `presetBin.name`, `presetBin.ok`, `presetBin.cancel`.
pub fn bin_dialog(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some((kind, target, mut name)) = app.ui.bin_dialog.clone() else { return };
    let (mut open, mut close, mut apply) = (true, false, false);
    let title = if kind == "new" { tl!("New Presets Bin") } else { tl!("Rename Bin") };
    egui::Window::new(title).id(egui::Id::unique("Presets Bin")).open(&mut open).collapsible(false).resizable(false).default_width(300.0).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(tl!("Name:"));
            let r = ui.text_edit_singleline(&mut name);
            app.auto.add("presetBin.name", r.rect, "Name");
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let c = ui.button(tl!("Cancel"));
            app.auto.add("presetBin.cancel", c.rect, "Cancel");
            let o = ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tl!("OK")));
            app.auto.add("presetBin.ok", o.rect, "OK");
            apply = o.clicked();
            close = apply || c.clicked();
        });
    });
    app.ui.bin_dialog = if close || !open { None } else { Some((kind.clone(), target.clone(), name.clone())) };
    if apply {
        let r = if kind == "new" {
            let p = json!({"name": name.trim(), "parent": target});
            app.session.execute("presets.newBin", p)
        } else {
            app.session.execute("presets.renameBin", json!({"bin": target, "to": name.trim()}))
        };
        match r {
            // the folder a new bin is made in opens, so what was just made is in view
            Ok(_) if kind == "new" => {
                for k in std::iter::once("Presets".to_string()).chain((!target.is_empty()).then(|| format!("Presets/{target}"))) {
                    if !app.ui.expanded_fx.contains(&k) {
                        app.ui.expanded_fx.push(k);
                    }
                }
            }
            Ok(_) => {}
            Err(e) => app.ui.status = e.to_string(),
        }
    }
}

/// The Rename Preset dialog (`presets.rename`). Automation ids `renamePreset.name`,
/// `renamePreset.ok`, `renamePreset.cancel`.
pub fn rename_dialog(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some((from, mut to)) = app.ui.rename_preset.clone() else { return };
    let mut open = true;
    let mut close = false;
    let mut apply = false;
    egui::Window::new(tl!("Rename Preset"))
        .id(egui::Id::unique("Rename Preset"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(300.0)
        .show(ctx, |ui| {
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
        });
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
        "presets.deleteBin" => app.session.execute(cmd, json!({"bin": name})),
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
            app.pick_ui(FileDialog::open_files(&["prfpset", "json"]), |app, paths| {
                let mut imported = 0usize;
                let mut skipped = 0usize;
                let mut warnings = 0usize;
                let mut errors = Vec::new();
                for path in paths {
                    match app.session.execute("presets.import", json!({"path": path})) {
                        Ok(v) => {
                            imported += v["imported"].as_array().map_or(0, Vec::len);
                            skipped += v["skipped"].as_array().map_or(0, Vec::len);
                            warnings += v["warning_count"].as_u64().unwrap_or(0) as usize;
                        }
                        Err(e) => errors.push(e.to_string()),
                    }
                }
                if imported > 0 && !app.ui.expanded_fx.contains(&"Presets".to_string()) {
                    app.ui.expanded_fx.push("Presets".to_string());
                }
                app.ui.status = if let Some(e) = errors.first() {
                    if imported > 0 { tlf!("Imported {n} preset(s); not imported: {error}", n = imported, error = e) } else { e.clone() }
                } else if skipped > 0 && warnings > 0 {
                    tlf!(
                        "Imported {n} preset(s); {skipped} skipped, {warnings} with unsupported parameters",
                        n = imported,
                        skipped = skipped,
                        warnings = warnings
                    )
                } else if skipped > 0 {
                    tlf!("Imported {n} preset(s); {skipped} skipped", n = imported, skipped = skipped)
                } else if warnings > 0 {
                    tlf!("Imported {n} preset(s); {warnings} with unsupported parameters", n = imported, warnings = warnings)
                } else {
                    tlf!("Imported {n} preset(s)", n = imported)
                };
            });
            return;
        }
        "presets.scan" => {
            match app.session.execute("presets.scan", json!({})) {
                Ok(v) => {
                    let imported = v["imported"].as_u64().unwrap_or(0);
                    let removed = v["removed"].as_u64().unwrap_or(0);
                    let changed = v["changed"].as_bool().unwrap_or(false);
                    app.ui.status = if let Some(e) = v["errors"].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
                        e.to_string()
                    } else if imported > 0 || removed > 0 {
                        tlf!("Preset library updated: {imported} loaded, {removed} removed", imported = imported, removed = removed)
                    } else if changed {
                        tl!("Preset library updated").to_string()
                    } else {
                        tl!("Preset library is up to date").to_string()
                    };
                }
                Err(e) => app.ui.status = e.to_string(),
            }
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
    egui::Window::new(tl!("Save Preset")).id(egui::Id::unique("Save Preset")).open(&mut open).collapsible(false).resizable(false).default_width(340.0).show(
        ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(tl!("Name:"));
                let r = crate::widgets::accessible_name(ui.text_edit_singleline(&mut d.name), tl!("Name"));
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
            let r = crate::widgets::accessible_name(ui.text_edit_multiline(&mut d.description), tl!("Description"));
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
