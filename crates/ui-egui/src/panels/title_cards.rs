//! Generate Title Cards: a window that proposes animated full-screen cards for the key moments of the
//! narration (from the sequence's transcript), lets the wording be changed and cards be left out, and
//! then puts the chosen ones on a "Title Cards" video track. The cards are ordinary graphic clips: they
//! are edited afterwards in Essential Graphics or the Legacy Title Designer.
//!
//! Everything is a `graphics.cards.*` command (`plan`, `place`), so every step is also available to the
//! CLI, the control channel and MCP. Automation ids: `cards.*`.

use egui::{Color32, Margin, RichText, ScrollArea, vec2};
use filmcraft_time::{Tick, TimeDisplay};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::rek::{Kind, pill};

/// State of the window (lives in `RekUi::cards`).
#[derive(Default)]
pub struct CardsUi {
    pub open: bool,
    proposals: Vec<Proposal>,
    /// Why there is nothing to show (no transcript), from the planner.
    message: String,
}

/// One proposed card: the planner's JSON, whether it is wanted, and its wording (editable).
struct Proposal {
    card: Value,
    on: bool,
    values: Vec<(String, String)>,
}

/// Open the window with fresh proposals for the active sequence.
pub fn open(app: &mut FilmcraftApp) {
    if app.session.active_sequence().is_none() {
        app.ui.status = "Open a sequence first: title cards are made from its narration.".into();
        return;
    }
    app.rek.cards.open = true;
    refresh(app);
}

/// Ask the planner again (the transcript may have changed).
fn refresh(app: &mut FilmcraftApp) {
    let r = match app.session.execute("graphics.cards.plan", json!({})) {
        Ok(r) => r,
        Err(e) => {
            app.ui.status = e.to_string();
            return;
        }
    };
    let cards = r.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    app.rek.cards.message = r.get("message").and_then(Value::as_str).unwrap_or("").to_string();
    app.rek.cards.proposals = cards
        .into_iter()
        .map(|card| {
            let mut values: Vec<(String, String)> = card
                .get("values")
                .and_then(Value::as_object)
                .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
                .unwrap_or_default();
            // the main wording first: the number before what it counts, the first line before the second
            values.sort_by_key(|(k, _)| match k.as_str() {
                "number" | "line1" | "text" => 0,
                "label" | "line2" => 1,
                _ => 2,
            });
            Proposal { card, on: true, values }
        })
        .collect();
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "stat" => "Number",
        "headline" => "Headline",
        _ => "Statement",
    }
}

fn when(app: &FilmcraftApp, ticks: i64) -> String {
    match app.session.active_sequence() {
        Some(q) => filmcraft_time::format_time(Tick(ticks), q.settings.frame_rate, q.settings.drop_frame, TimeDisplay::Timecode, 48000),
        None => String::new(),
    }
}

/// Put the chosen cards on the Timeline.
fn add(app: &mut FilmcraftApp, st: &CardsUi) -> bool {
    let cards: Vec<Value> = st
        .proposals
        .iter()
        .filter(|p| p.on)
        .map(|p| {
            let values: serde_json::Map<String, Value> = p.values.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            json!({"template": p.card["template"], "values": values, "start": p.card["start"], "duration": p.card["duration"]})
        })
        .collect();
    if cards.is_empty() {
        return false;
    }
    match app.session.execute("graphics.cards.place", json!({"cards": cards})) {
        Ok(r) => {
            let n = r["placed"].as_array().map_or(0, Vec::len);
            let skipped = r["skipped"].as_array().map_or(0, Vec::len);
            app.ui.status = if skipped == 0 {
                format!("{n} title cards added on the Title Cards track.")
            } else {
                format!("{n} title cards added, {skipped} left out (they overlapped).")
            };
            true
        }
        Err(e) => {
            app.ui.status = e.to_string();
            false
        }
    }
}

/// The window. Called every frame.
pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.rek.cards.open {
        return;
    }
    let mut st = std::mem::take(&mut app.rek.cards);
    let t = app.tokens;
    let (mut open, mut do_add, mut do_refresh) = (true, false, false);
    let times: Vec<String> = st.proposals.iter().map(|p| when(app, p.card["start"].as_i64().unwrap_or(0))).collect();
    egui::Window::new("Generate Title Cards").id(egui::Id::unique("rek-title-cards")).open(&mut open).collapsible(false).default_width(720.0).show(ctx, |ui| {
        ui.label(
            RichText::new("Full-screen cards for the key moments of the narration, made from the sequence's transcript. Choose the ones you want and change their wording; they go on a Title Cards track and can be edited like any title.")
                .color(t.text_dim),
        );
        ui.add_space(6.0);
        if st.proposals.is_empty() {
            let msg = if st.message.is_empty() { "No moments for cards were found in the transcript." } else { st.message.as_str() };
            let r = ui.label(msg);
            app.auto.add("cards.message", r.rect, msg);
        }
        ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
            for (i, p) in st.proposals.iter_mut().enumerate() {
                egui::Frame::new().fill(t.field_bg).corner_radius(8.0).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let r = ui.checkbox(&mut p.on, "");
                        app.auto.add(&format!("cards.row.{i}"), r.rect, "Use this card");
                        ui.label(RichText::new(kind_label(p.card["kind"].as_str().unwrap_or(""))).strong().color(t.go_fill));
                        let dur = Tick(p.card["duration"].as_i64().unwrap_or(0)).seconds();
                        let at = times.get(i).map(String::as_str).unwrap_or("");
                        ui.label(RichText::new(format!("{at}  ·  {dur:.1} s")).color(t.text_dim));
                    });
                    for (k, v) in p.values.iter_mut() {
                        ui.horizontal(|ui| {
                            ui.add_sized(vec2(70.0, 20.0), egui::Label::new(RichText::new(k.replace('_', " ")).color(t.text_dim)));
                            let r = ui.add(egui::TextEdit::singleline(v).desired_width(f32::INFINITY));
                            app.auto.add(&format!("cards.row.{i}.{k}"), r.rect, k);
                        });
                    }
                    let said = p.card["text"].as_str().unwrap_or("");
                    if !said.is_empty() {
                        ui.label(RichText::new(format!("“{said}”")).italics().small().color(Color32::from_gray(150)));
                    }
                });
                ui.add_space(4.0);
            }
        });
        ui.add_space(8.0);
        let chosen = st.proposals.iter().filter(|p| p.on).count();
        ui.horizontal(|ui| {
            if ui.button("Select all").clicked() {
                st.proposals.iter_mut().for_each(|p| p.on = true);
            }
            if ui.button("Select none").clicked() {
                st.proposals.iter_mut().for_each(|p| p.on = false);
            }
            let r = ui.button("Refresh");
            app.auto.add("cards.refresh", r.rect, "Refresh");
            do_refresh = r.clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = match chosen {
                    1 => "Add 1 card".to_string(),
                    n => format!("Add {n} cards"),
                };
                let r = pill(ui, &t, &label, Kind::Go, chosen > 0);
                app.auto.add("cards.add", r.rect, &label);
                do_add = r.clicked() && chosen > 0;
            });
        });
    });
    if do_add && add(app, &st) {
        open = false;
    }
    app.rek.cards = st;
    app.rek.cards.open = open;
    if do_refresh {
        refresh(app);
    }
}
