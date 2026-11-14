//! Generate Title Cards: a tab of the Text panel (under the AI Transcript Scanner, with the same model choice at its foot) that proposes animated full-screen cards for the key moments of the
//! narration (from the sequence's transcript), lets the wording be changed and cards be left out, and
//! then puts the chosen ones on a "Title Cards" video track. The cards are ordinary graphic clips: they
//! are edited afterwards in Essential Graphics or the Legacy Title Designer.
//!
//! The first proposals come from rules and need no model. "Scan" has the local model (the same
//! llama-server the AI Transcript Scanner uses, so a loaded model stays loaded) read the narration and
//! choose the moments and write the cards; it needs a model downloaded on the Models page. The model never
//! writes a time: every time comes from the transcript's word times (`filmcraft_engine::title_cards::ai`).
//!
//! Placing is the `graphics.cards.place` command, so it is also available to the CLI, the control channel
//! and MCP. Automation ids: `cards.*`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Color32, Margin, RichText, ScrollArea, vec2};
use filmcraft_engine::title_cards::{self, CardPlan, Density};
use filmcraft_time::{Tick, TimeDisplay};
use rek_clipper::gpu::GpuDevice;
use rek_clipper::llm::{self, LlmServer};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::rek::{Kind, pill};

/// State of the window (lives in `RekUi::cards`).
#[derive(Default)]
pub struct CardsUi {
    /// The first proposals (the rules') have been made.
    started: bool,
    proposals: Vec<Proposal>,
    /// What to tell the user above the list (no transcript, nothing found, what the model said went wrong).
    message: String,
    /// Who made the proposals: the rules, or the model.
    source: &'static str,
    /// The model is at work.
    job: Option<Job>,
    /// How many cards the model is asked for.
    density: Density,
}

impl CardsUi {
    /// Choose how many cards the model is asked for (the window's Cards choice).
    pub fn set_density(&mut self, density: Density) {
        self.density = density;
    }
}

/// One proposed card: the planner's JSON, whether it is wanted, and its wording (editable).
struct Proposal {
    card: Value,
    on: bool,
    values: Vec<(String, String)>,
}

enum Msg {
    Progress(String),
    Server(Box<LlmServer>),
    Devices(Vec<GpuDevice>),
    Done(Result<Vec<CardPlan>, String>),
}

struct Job {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    message: String,
    /// What was asked for, to merge the answers: how many cards, over how much narration.
    density: Density,
    narration: filmcraft_time::Tick,
    sentences: usize,
}

/// The most tokens the model may write for one part of the narration (a part is asked for about 20 cards, with room).
const REPLY_TOKENS: u32 = 3200;

/// Bring up the Title Cards tab of the Text panel with fresh proposals for the active sequence.
pub fn open(app: &mut FilmcraftApp) {
    if app.session.active_sequence().is_none() {
        app.ui.status = "Open a sequence first: title cards are made from its narration.".into();
        return;
    }
    crate::panels::rek::show_text_tab(app, "Title Cards");
    app.rek.cards.started = true;
    if app.rek.cards.job.is_none() {
        refresh(app);
    }
}

/// The proposals as the window lists them: the main wording first (the number before what it counts, the first line before the second).
fn proposals_from(cards: Vec<Value>) -> Vec<Proposal> {
    cards
        .into_iter()
        .map(|card| {
            let mut values: Vec<(String, String)> = card
                .get("values")
                .and_then(Value::as_object)
                .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
                .unwrap_or_default();
            values.sort_by_key(|(k, _)| match k.as_str() {
                "number" | "line1" | "text" => 0,
                "label" | "line2" => 1,
                _ => 2,
            });
            Proposal { card, on: true, values }
        })
        .collect()
}

/// Ask the rules planner again (the transcript may have changed).
fn refresh(app: &mut FilmcraftApp) {
    let r = match app.session.execute("graphics.cards.plan", json!({})) {
        Ok(r) => r,
        Err(e) => {
            app.ui.status = e.to_string();
            return;
        }
    };
    let cards = r.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    let st = &mut app.rek.cards;
    st.message = r.get("message").and_then(Value::as_str).unwrap_or("").to_string();
    st.proposals = proposals_from(cards);
    st.source = "rules";
}

/// Have the model read the narration and choose the cards.
fn ask_ai(app: &mut FilmcraftApp) {
    if app.rek.cards.job.is_some() || app.rek.ai.is_busy() {
        return;
    }
    let words = filmcraft_engine::transcript::sequence_words(&app.session);
    let density = app.rek.cards.density;
    let chunks = title_cards::ai_chunks(&words, density);
    let narration = match (words.first(), words.last()) {
        (Some(a), Some(b)) => (b.end - a.start).max(filmcraft_time::Tick::ZERO),
        _ => filmcraft_time::Tick::ZERO,
    };
    let sentences: usize = chunks.iter().map(|c| c.lines.len()).sum();
    if chunks.is_empty() {
        app.rek.cards.message = "There is no transcript to read: make one in the Text panel first.".into();
        return;
    }
    let access = crate::panels::rek_ai::model_access(app);
    if !access.usable() {
        app.rek.cards.message = "There is no AI model yet. Add one on the Models page of the AI Transcript Scanner (Text panel).".into();
        return;
    }
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    app.rek.cards.message.clear();
    app.rek.cards.job = Some(Job {
        rx,
        cancel,
        message: if access.loaded() { "The AI is reading...".into() } else { "Loading the AI model...".into() },
        density,
        narration,
        sentences,
    });
    app.rek.ai.set_cards_busy(true);
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || -> Result<Vec<CardPlan>, String> {
            let (port, key) = access.connect(
                &c2,
                &mut |m| {
                    let _ = tx.send(Msg::Progress(m.to_string()));
                },
                &mut |d| {
                    let _ = tx.send(Msg::Devices(d));
                },
                &mut |s| {
                    let _ = tx.send(Msg::Server(Box::new(s)));
                },
            )?;
            let mut plans = Vec::new();
            for (i, chunk) in chunks.iter().enumerate() {
                if c2.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                let _ = tx.send(Msg::Progress(if chunks.len() > 1 {
                    format!("The AI is reading part {} of {}...", i + 1, chunks.len())
                } else {
                    "The AI is reading...".into()
                }));
                let reply = llm::chat_at(port, &key, chunk.system, &chunk.user, REPLY_TOKENS, true)?;
                plans.extend(title_cards::parse_ai_reply(&reply, chunk));
            }
            Ok(plans)
        }));
        let _ = tx2.send(Msg::Done(r.unwrap_or_else(|_| Err("The AI worker crashed.".into()))));
    });
}

/// Stop the model's work (the window is closed, or Stop was pressed).
fn stop_ai(app: &mut FilmcraftApp) {
    if let Some(j) = app.rek.cards.job.take() {
        j.cancel.store(true, Ordering::Relaxed);
    }
    app.rek.ai.set_cards_busy(false);
}

/// Collect what the model's worker has to say. Called every frame.
pub fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(job) = app.rek.cards.job.as_mut() else { return };
    let (mut server, mut devices, mut finished) = (None, None, None);
    loop {
        match job.rx.try_recv() {
            Ok(Msg::Progress(m)) => job.message = m,
            Ok(Msg::Server(s)) => server = Some(*s),
            Ok(Msg::Devices(d)) => devices = Some(d),
            Ok(Msg::Done(r)) => finished = Some(r),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                finished.get_or_insert(Err("The AI worker stopped unexpectedly.".into()));
                break;
            }
        }
    }
    // the model stays loaded for the next question, here or in the AI Transcript Scanner
    if let Some(s) = server {
        app.rek.ai.set_server(s);
    }
    if let Some(d) = devices {
        app.rek.ai.mdl.devices = Some(d);
    }
    let Some(result) = finished else {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        return;
    };
    let (density, narration, sentences) =
        app.rek.cards.job.take().map_or((Density::default(), filmcraft_time::Tick::ZERO, 0), |j| (j.density, j.narration, j.sentences));
    app.rek.ai.set_cards_busy(false);
    match result {
        Ok(plans) => {
            let asked = plans.len();
            let cards = title_cards::merge_ai_plans(plans, &density.plan_options(narration));
            if cards.is_empty() {
                app.rek.cards.message =
                    "The AI did not suggest any cards for this narration. The list is still the rules' proposals; Refresh brings them back if you changed it."
                        .into();
            } else {
                let secs = narration.seconds().max(0.0) as u64;
                let note = format!(
                    "The AI chose {} cards for {}:{:02} of narration ({} sentences){}.",
                    cards.len(),
                    secs / 60,
                    secs % 60,
                    sentences,
                    if asked > cards.len() { format!("; {} more overlapped and were left out", asked - cards.len()) } else { String::new() }
                );
                let json: Vec<Value> = cards.iter().filter_map(|c| serde_json::to_value(c).ok()).collect();
                let st = &mut app.rek.cards;
                st.proposals = proposals_from(json);
                st.source = "the AI model";
                st.message = note;
            }
        }
        Err(e) if e == "cancelled" => app.rek.cards.message = "Stopped.".into(),
        Err(e) => {
            log::error!("Generate Title Cards: {e}");
            app.rek.cards.message = e;
        }
    }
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
fn add(app: &mut FilmcraftApp, proposals: &[Proposal]) -> bool {
    let cards: Vec<Value> = proposals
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

/// The Title Cards tab of the Text panel. Called every frame while the tab is showing.
pub fn show_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    app.rek.ai.refresh_models();
    // the models page (shared with the AI Transcript Scanner tab) replaces the tab until it is closed
    if app.rek.ai.mdl.open {
        crate::panels::rek_models::show(app, ui, rect);
        return;
    }
    // the first time the tab is looked at, the rules' proposals are made
    if !app.rek.cards.started && app.rek.cards.job.is_none() {
        app.rek.cards.started = true;
        if app.session.active_sequence().is_some() {
            refresh(app);
        }
    }
    let can_ask = app.rek.ai.server_info().is_some() || app.rek.ai.selected_model().is_some();
    let mut st = std::mem::take(&mut app.rek.cards);
    let t = app.tokens;
    let (mut do_add, mut do_refresh, mut do_ask, mut do_stop) = (false, false, false, false);
    let times: Vec<String> = st.proposals.iter().map(|p| when(app, p.card["start"].as_i64().unwrap_or(0))).collect();
    let inner = rect.shrink2(vec2(10.0, 2.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(rect);
    let ui = &mut child;
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new("Full-screen cards for the key moments of the narration, made from the sequence's transcript. Choose the ones you want and change their wording; they go on a Title Cards track and can be edited like any title.")
                .size(12.0)
                .color(t.text_dim),
        )
        .wrap(),
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        match &st.job {
            Some(job) => {
                let r = pill(ui, &t, "Stop", Kind::Stop, true);
                app.auto.add("cards.ai.stop", r.rect, "Stop");
                do_stop = r.clicked();
                let m = ui.label(RichText::new(&job.message).color(t.text_dim));
                app.auto.add("cards.ai.message", m.rect, &job.message);
            }
            None => {
                let r = pill(ui, &t, "Scan", Kind::Go, can_ask);
                app.auto.add("cards.ai", r.rect, "Scan");
                do_ask = r.clicked() && can_ask;
                // how many cards the AI is asked for
                ui.label(RichText::new("Cards:").color(t.text_dim));
                let current = st.density;
                let combo = craft_ui::ComboBox::from_id_salt("cards-density").selected_text(current.label()).width(110.0).show_ui(ui, |ui| {
                    for d in Density::ALL {
                        ui.selectable_value(&mut st.density, d, d.label());
                    }
                });
                app.auto.add("cards.density", combo.response.rect, current.label());
                let who = ui.label(RichText::new(format!("Proposed by {}", if st.source.is_empty() { "rules" } else { st.source })).color(t.text_dim));
                app.auto.add("cards.source", who.rect, st.source);
            }
        }
    });
    if st.job.is_none() {
        ui.add(egui::Label::new(RichText::new(format!("The AI is asked for {}.", st.density.hint())).small().color(t.text_dim)).wrap());
    }
    if !can_ask && st.job.is_none() {
        ui.add(
            egui::Label::new(
                RichText::new("The AI needs a model: add one with Models and graphics card, below. The rules, which need no model, find only figures and short sentences.")
                    .small()
                    .color(t.text_dim),
            )
            .wrap(),
        );
    }
    ui.add_space(4.0);
    if st.proposals.is_empty() || !st.message.is_empty() {
        let msg = if !st.message.is_empty() { st.message.as_str() } else { "No moments for cards were found in the transcript." };
        let r = ui.add(egui::Label::new(msg).wrap());
        app.auto.add("cards.message", r.rect, msg);
    }
    // the list takes what the add row and the model controls (the same as the AI Transcript Scanner's) leave
    let foot_h = 36.0 + 84.0;
    let list_h = (ui.available_height() - foot_h).max(60.0);
    ScrollArea::vertical().id_salt("cards-list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for (i, p) in st.proposals.iter_mut().enumerate() {
            egui::Frame::new().fill(t.field_bg).corner_radius(8.0).inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                    ui.add(egui::Label::new(RichText::new(format!("“{said}”")).italics().small().color(Color32::from_gray(150))).wrap());
                }
            });
            ui.add_space(4.0);
        }
    });
    ui.add_space(4.0);
    let chosen = st.proposals.iter().filter(|p| p.on).count();
    ui.horizontal(|ui| {
        if ui.button("All").clicked() {
            st.proposals.iter_mut().for_each(|p| p.on = true);
        }
        if ui.button("None").clicked() {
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
    ui.add_space(6.0);
    // ---- the model, under the list like the AI Transcript Scanner's (one choice for both tabs)
    app.rek.cards = st;
    let do_load = crate::panels::rek_ai::model_controls(app, ui, inner.width());

    if do_add {
        let proposals = std::mem::take(&mut app.rek.cards.proposals);
        if add(app, &proposals) {
            // done: the list is cleared so the same cards are not added twice
            app.rek.cards.message = app.ui.status.clone();
        } else {
            app.rek.cards.proposals = proposals;
        }
    }
    if do_stop {
        stop_ai(app);
    }
    if do_load {
        crate::panels::rek_ai::load_model(app);
    }
    if do_refresh {
        refresh(app);
    }
    if do_ask {
        ask_ai(app);
    }
}
