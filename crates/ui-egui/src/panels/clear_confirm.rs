//! The question Clear asks when what it clears is on a timeline: which clips of which sequences
//! go with it. Clear (Delete in the Project panel, its button, the item and bin menus, Edit ▸
//! Clear) runs through [`intercept`]; with nothing on a timeline it clears at once, as before.
//! Proceed runs `project.delete` (clips leave the timelines; one undo step brings it all back),
//! Cancel and Escape leave everything as it was.
//!
//! Each use has an Open button: it shows that sequence with the clips selected, and the question stays up.
//!
//! Automation ids: `clearConfirm.list`, `clearConfirm.ok`, `clearConfirm.cancel`, `clearConfirm.open.<row>`.

use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::state::ClearConfirm;

/// Ask first when the items `params` names (or the Project panel's selection) are used on a
/// timeline: `Some(result)` when the dialog took over, `None` to clear straight away.
pub fn intercept(app: &mut FilmcraftApp, params: &Value) -> Option<Result<Value, String>> {
    let asked: Vec<u64> = match params.get("items").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).collect(),
        None => app.session.state.project_selection.iter().map(|i| i.0).collect(),
    };
    if asked.is_empty() {
        return None;
    }
    let usage = app.session.execute("project.usage", json!({"items": asked})).ok()?;
    if usage["clips"].as_u64().unwrap_or(0) == 0 {
        return None;
    }
    let uses = usage["uses"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|u| {
                    (
                        u["name"].as_str().unwrap_or_default().to_string(),
                        u["sequenceName"].as_str().unwrap_or_default().to_string(),
                        u["clips"].as_u64().unwrap_or(0) as usize,
                        u["item"].as_u64().unwrap_or(0),
                        u["sequence"].as_u64().unwrap_or(0),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    app.ui.clear_confirm = Some(ClearConfirm { items: asked, clips: usage["clips"].as_u64().unwrap_or(0) as usize, uses });
    Some(Ok(Value::Null))
}

/// Open `sequence` with the clips of `item` selected, the playhead on the first and that clip in view.
fn open_found(app: &mut FilmcraftApp, item: u64, sequence: u64) {
    if let Err(e) = app.session.execute("sequence.open", json!({"item": sequence})) {
        app.ui.status = e.to_string();
        return;
    }
    let mut found: Vec<(filmcraft_time::Tick, filmcraft_project::ClipId)> = app
        .session
        .active_sequence()
        .map(|q| q.all_tracks().flat_map(|t| &t.items).filter(|c| c.item.0 == item).map(|c| (c.start, c.id)).collect())
        .unwrap_or_default();
    found.sort_by_key(|f| (f.0, f.1.0));
    let Some(&(start, first)) = found.first() else {
        app.ui.status = tl!("That clip is no longer on this timeline.").into();
        return;
    };
    let ids: Vec<u64> = found.iter().map(|f| f.1.0).collect();
    let selected = app.session.execute("timeline.select", json!({"clips": ids, "linked": false}));
    let moved = app.session.execute("playhead.set", json!({"time": start.0}));
    if let Err(e) = selected.and(moved) {
        app.ui.status = e.to_string();
    }
    app.tl.reveal = Some(first);
}

pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(c) = app.ui.clear_confirm.clone() else { return };
    let (mut open, mut proceed, mut cancel) = (true, false, false);
    let mut look = None;
    let mut buttons = Vec::new();
    let names: std::collections::BTreeSet<&str> = c.uses.iter().map(|u| u.0.as_str()).collect();
    egui::Window::new(tl!("Clear")).id(egui::Id::unique("clear-confirm")).open(&mut open).collapsible(false).resizable(false).default_width(440.0).show(
        ctx,
        |ui| {
            ui.label(if names.len() == 1 { tl!("This item is used on a timeline:") } else { tl!("These items are used on a timeline:") });
            ui.add_space(4.0);
            let list = egui::ScrollArea::vertical().max_height(220.0).auto_shrink([true, true]).show(ui, |ui| {
                for (row, (item, sequence, clips, item_id, sequence_id)) in c.uses.iter().enumerate() {
                    ui.horizontal(|ui| {
                        // the button first, so a long name never pushes it out of reach
                        let r = ui.button(tl!("Open")).on_hover_text(tl!("Show this timeline with the clip selected"));
                        buttons.push((row, r.rect));
                        if r.clicked() {
                            look = Some((*item_id, *sequence_id));
                        }
                        ui.label(
                            egui::RichText::new(if *clips == 1 {
                                tlf!("{item} · in {sequence} · 1 clip", item = item, sequence = sequence)
                            } else {
                                tlf!("{item} · in {sequence} · {n} clips", item = item, sequence = sequence, n = clips)
                            })
                            .strong(),
                        );
                    });
                }
            });
            app.auto.add("clearConfirm.list", list.inner_rect, "Used on a timeline");
            ui.add_space(6.0);
            ui.label(tl!("Clearing it also removes it from the timeline."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = ui.button(tl!("Clear and Remove from Timeline"));
                app.auto.add("clearConfirm.ok", ok.rect, "Clear and Remove from Timeline");
                let no = ui.button(tl!("Cancel"));
                app.auto.add("clearConfirm.cancel", no.rect, "Cancel");
                proceed = ok.clicked();
                cancel = no.clicked();
            });
        },
    );
    for (row, rect) in buttons {
        app.auto.add(&format!("clearConfirm.open.{row}"), rect, "Open");
    }
    if let Some((item, sequence)) = look {
        open_found(app, item, sequence);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel = true;
    }
    if proceed {
        app.ui.clear_confirm = None;
        match app.session.execute("project.delete", json!({"items": c.items})) {
            Ok(r) => {
                let clips = r["clips"].as_u64().unwrap_or(0);
                app.ui.status = tlf!("Cleared; {n} clips removed from the timeline", n = clips);
            }
            Err(e) => app.ui.status = e.to_string(),
        }
    } else if cancel || !open {
        app.ui.clear_confirm = None;
    }
}
