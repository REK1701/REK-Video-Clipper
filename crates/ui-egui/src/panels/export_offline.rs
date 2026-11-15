//! The question before an export that plays media which is offline, missing or cannot be read.
//!
//! Those clips export as the offline graphic (a red slate saying why) and the export carries on. This tells the user
//! first, listing the files, so a missing drive or a format we cannot read is seen before a long render rather than
//! after it. "Export Anyway" runs the export as it was asked; "Link Media…" opens the relink dialog; Cancel leaves.
//!
//! Automation ids: `exportOffline.list`, `exportOffline.item.<n>`, `exportOffline.linkMedia`,
//! `exportOffline.cancel`, `exportOffline.render`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;

/// An export waiting for the answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OfflinePrompt {
    /// The export command and its parameters, to run on "Export Anyway".
    pub command: String,
    pub params: Value,
    /// `{item, name, path, status, error}` of each offline item (`status`: `missing`, `offline` or `unreadable`).
    pub offline: Vec<Value>,
}

/// How many files the dialog lists before "and N more".
const SHOWN: usize = 8;

/// Run an export command, asking first when the sequence plays offline media. Returns the command's result, or `None`
/// when the question is open (the dialog runs it on "Export Anyway").
pub fn run(app: &mut FilmcraftApp, command: &str, params: Value) -> Option<Result<Value, String>> {
    let offline =
        app.session.execute("export.offlineCheck", json!({})).ok().and_then(|v| v.get("offline").and_then(Value::as_array).cloned()).unwrap_or_default();
    if offline.is_empty() {
        return Some(app.session.execute(command, params).map_err(|e| e.to_string()));
    }
    app.ui.export.offline_prompt = Some(OfflinePrompt { command: command.to_string(), params, offline });
    None
}

/// The status line for the result of an export command.
pub fn status_of(command: &str, result: &Result<Value, String>) -> String {
    match result {
        Err(e) => e.clone(),
        Ok(v) if command == "export.quick" => tlf!("Quick Export: {path}", path = v["path"].as_str().unwrap_or("")),
        Ok(v) => tlf!("Exporting {path}", path = v["path"].as_str().unwrap_or("")),
    }
}

fn status_word(status: &str) -> &'static str {
    match status {
        "missing" => tl!("not found"),
        "offline" => tl!("set offline"),
        _ => tl!("cannot be read"),
    }
}

pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(prompt) = app.ui.export.offline_prompt.clone() else { return };
    let mut close = false;
    let mut link = false;
    let mut go = false;
    let mut elems: Vec<(String, egui::Rect, String)> = Vec::new();
    let n = prompt.offline.len();
    egui::Window::new(tl!("Offline Media"))
        .id(egui::Id::unique("Export Offline Media"))
        .collapsible(false)
        .resizable(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(crate::widgets::dialog_center(ctx))
        .show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.add_space(4.0);
            let head = if n == 1 {
                tl!("1 file this sequence plays is offline or cannot be read.").to_string()
            } else {
                tlf!("{n} files this sequence plays are offline or cannot be read.", n = n)
            };
            ui.label(head);
            ui.label(egui::RichText::new(tl!("Those sections will export as the offline graphic.")).color(app.tokens.text_dim));
            ui.add_space(6.0);
            let list = ui.group(|ui| {
                for (i, o) in prompt.offline.iter().take(SHOWN).enumerate() {
                    let name = o["name"].as_str().unwrap_or("");
                    let path = o["path"].as_str().unwrap_or("");
                    let text = format!("{name} — {}", status_word(o["status"].as_str().unwrap_or("")));
                    let r = ui.label(text.clone()).on_hover_text(path);
                    elems.push((format!("exportOffline.item.{i}"), r.rect, text));
                }
                if n > SHOWN {
                    ui.label(egui::RichText::new(tlf!("and {n} more", n = n - SHOWN)).color(app.tokens.text_dim));
                }
            });
            elems.push(("exportOffline.list".into(), list.response.rect, "Offline media".into()));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let c = ui.button(tl!("Cancel"));
                elems.push(("exportOffline.cancel".into(), c.rect, "Cancel".into()));
                close |= c.clicked();
                let l = ui.button(tl!("Link Media…"));
                elems.push(("exportOffline.linkMedia".into(), l.rect, "Link Media…".into()));
                link |= l.clicked();
                let o = ui.add(egui::Button::new(egui::RichText::new(tl!("Export Anyway")).color(egui::Color32::WHITE)).fill(app.tokens.accent));
                elems.push(("exportOffline.render".into(), o.rect, "Export Anyway".into()));
                go |= o.clicked();
            });
        });
    for (id, r, l) in elems {
        app.auto.add(&id, r, &l);
    }
    if crate::widgets::escape_closes(ctx) {
        close = true;
    }
    if link {
        app.ui.export.offline_prompt = None;
        if let Err(e) = crate::menus::invoke(app, ctx, "media.linkMedia", json!({})) {
            app.ui.status = e;
        }
    } else if go {
        app.ui.export.offline_prompt = None;
        let r = app.session.execute(&prompt.command, prompt.params.clone()).map_err(|e| e.to_string());
        app.ui.status = status_of(&prompt.command, &r);
    } else if close {
        app.ui.export.offline_prompt = None;
    }
}
