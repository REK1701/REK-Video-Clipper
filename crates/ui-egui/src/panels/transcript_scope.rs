//! The Transcript tab's target: what it shows and what Transcribe will transcribe, always named at the top.
//!
//! A bar says what the tab is looking at (a clip, several clips, or the sequence) and what the Transcribe button will do to it.
//! By default it follows what was picked last: a clip in the Project panel (or the Media Browser) or in the Source monitor makes
//! it a clip; the Timeline or Program monitor makes it the sequence. The **Auto / Clip / Sequence** switch pins it. Under the
//! bar is the transcript of that target: one clip's own transcript, a list when several clips are picked, or the sequence's
//! (text-based editing). Transcribing uses the same target (`transcript.generate` with the clips named, or `scope: "sequence"`),
//! so what the bar says is what runs. Automation ids: `text.scope.*`.

use egui::{Align2, Rect, pos2, vec2};
use filmcraft_project::ItemId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::dock::PanelKind;
use crate::theme::Tokens;

/// Which target the Transcript tab has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pin {
    /// Follow what was picked last.
    #[default]
    Auto,
    Clip,
    Sequence,
}

/// What was picked last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Last {
    /// The Timeline or the Program monitor.
    #[default]
    Sequence,
    /// The Project panel or the Media Browser.
    Bin,
    /// The Source monitor.
    Source,
}

/// The tab's choice of target (the switch is saved with the layout; the rest is not).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScopeState {
    pub pin: Pin,
    #[serde(skip)]
    last: Last,
    /// One clip out of several that are picked, whose transcript is being read.
    #[serde(skip)]
    pub focus: Option<ItemId>,
}

impl ScopeState {
    /// The Source monitor and the Project panel are where clips are picked: show a clip's transcript.
    pub fn pick_clip(&mut self) {
        self.last = Last::Bin;
        self.pin = Pin::Clip;
    }
}

/// What the tab is looking at.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The active sequence.
    Sequence,
    /// Clips (the media behind what is picked), `all` of them; `focus` is the one being read when several are picked.
    Clips { all: Vec<ItemId>, focus: Option<ItemId> },
}

/// Remember what was picked last, from the panel that has the focus. Called every frame.
pub fn track_focus(app: &mut FilmcraftApp) {
    app.ui.transcript_scope.last = match app.ui.focused {
        PanelKind::Project | PanelKind::MediaBrowser | PanelKind::Downloader => Last::Bin,
        PanelKind::Source => Last::Source,
        PanelKind::Timeline | PanelKind::Program => Last::Sequence,
        _ => app.ui.transcript_scope.last,
    };
}

/// The media behind the clips picked in the Project panel, then (when none) the clip open in the Source monitor, or the other
/// way round when the Source monitor was used last.
fn picked_clips(app: &FilmcraftApp) -> Vec<ItemId> {
    let p = &app.session.project;
    let mut bin: Vec<ItemId> = Vec::new();
    for id in &app.session.state.project_selection {
        if let Some((root, _, _)) = p.resolve_media(*id)
            && !bin.contains(&root)
        {
            bin.push(root);
        }
    }
    let source: Vec<ItemId> = app.session.state.source_item.and_then(|i| p.resolve_media(i)).map(|r| r.0).into_iter().collect();
    match app.ui.transcript_scope.last {
        Last::Source if !source.is_empty() => source,
        _ if !bin.is_empty() => bin,
        _ => source,
    }
}

/// The target now: the switch, else what was picked last.
pub fn target(app: &FilmcraftApp) -> Target {
    let st = &app.ui.transcript_scope;
    let clip = match st.pin {
        Pin::Clip => true,
        Pin::Sequence => false,
        Pin::Auto => st.last != Last::Sequence,
    };
    if !clip {
        return Target::Sequence;
    }
    let all = picked_clips(app);
    let focus = st.focus.filter(|f| all.contains(f)).or_else(|| (all.len() == 1).then(|| all[0]));
    Target::Clips { all, focus }
}

/// The parameters of `transcript.generate` / `transcript.targets` for a target.
pub fn params(t: &Target) -> Value {
    match t {
        Target::Sequence => json!({"scope": "sequence"}),
        Target::Clips { all, focus } => {
            let ids: Vec<u64> = match focus {
                Some(f) => vec![f.0],
                None => all.iter().map(|i| i.0).collect(),
            };
            json!({"items": ids})
        }
    }
}

const BAR_H: f32 = 54.0;

/// The Transcript tab: the bar, then the transcript of the target.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let tgt = target(app);
    let infos = filmcraft_engine::transcript::describe_targets(&app.session, &params(&tgt));
    let bar = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
    let body = Rect::from_min_max(pos2(rect.min.x, bar.max.y), rect.max);
    let mut actions: Vec<(String, Value)> = Vec::new();

    // ---- row 1: the switch, and Transcribe
    let (mut x, y) = (bar.min.x + 10.0, bar.min.y + 4.0);
    for (pin, label, id, w) in
        [(Pin::Auto, "Auto", "text.scope.auto", 52.0), (Pin::Clip, "Clip", "text.scope.clip", 52.0), (Pin::Sequence, "Sequence", "text.scope.sequence", 78.0)]
    {
        let on = app.ui.transcript_scope.pin == pin;
        if super::rek_transcript::pill(ui, app, Rect::from_min_size(pos2(x, y), vec2(w, 24.0)), id, label, on, true) {
            app.ui.transcript_scope.pin = pin;
            app.ui.transcript_scope.focus = None;
        }
        x += w + 4.0;
    }
    let idle = !app.session.jobs.iter().any(|j| j.label.starts_with("Transcribing") && !j.progress.finished.load(std::sync::atomic::Ordering::Relaxed));
    let speech = app.session.transcriber.is_some() || filmcraft_engine::transcript::speech_available();
    let with_sound = infos.iter().filter(|i| i.audio).count();
    let every = !infos.is_empty() && infos.iter().all(|i| i.words.is_some() || !i.audio);
    let (label, enabled) = if !idle {
        (tl!("Transcribing…"), false)
    } else if every && with_sound > 0 {
        (tl!("Re-transcribe"), speech)
    } else {
        (tl!("Transcribe"), speech && with_sound > 0)
    };
    let bw = 112.0;
    let btn = Rect::from_min_size(pos2(bar.max.x - bw - 10.0, y), vec2(bw, 24.0));
    if super::rek_transcript::pill(ui, app, btn, "text.scope.transcribe", label, true, enabled) {
        app.ui.transcript_note.clear();
        actions.push(("transcript.generate".into(), params(&tgt)));
    }

    // ---- row 2: what is the target, in words
    let line = target_line(app, &tgt, &infos, speech);
    let line_y = bar.min.y + 36.0;
    let mut text_x = bar.min.x + 12.0;
    if let Target::Clips { all, focus: Some(_) } = &tgt
        && all.len() > 1
        && super::rek_transcript::pill(
            ui,
            app,
            Rect::from_min_size(pos2(text_x, line_y - 10.0), vec2(74.0, 20.0)),
            "text.scope.all",
            &format!("◀ All {}", all.len()),
            false,
            true,
        )
    {
        app.ui.transcript_scope.focus = None;
    }
    if matches!(&tgt, Target::Clips { all, focus: Some(_) } if all.len() > 1) {
        text_x += 82.0;
    }
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(pos2(text_x, bar.min.y + 28.0), pos2(bar.max.x - 8.0, bar.max.y)));
    clip.text(pos2(text_x, line_y), Align2::LEFT_CENTER, &line.0, Tokens::ui(12.0), if line.1 { t.hot_text } else { t.text_dim });
    app.auto.add("text.scope.target", Rect::from_min_max(pos2(text_x, bar.min.y + 28.0), pos2(bar.max.x - 8.0, bar.max.y)), &line.0);

    // ---- the transcript of the target
    match &tgt {
        Target::Sequence => super::text::transcript(app, ui, body),
        Target::Clips { all, focus: Some(item) } => {
            let _ = all;
            super::rek_transcript::show_for(app, ui, body, *item)
        }
        Target::Clips { all, focus: None } => clip_list(app, ui, body, all, &infos),
    }
    let ctx = ui.ctx().clone();
    for (cmd, p) in actions {
        if let Err(e) = crate::menus::invoke(app, &ctx, &cmd, p) {
            app.ui.transcript_note = e.clone();
            app.ui.status = e;
        }
    }
}

/// The words under the switch: what is looked at and what it has (`true`: a problem).
fn target_line(app: &FilmcraftApp, tgt: &Target, infos: &[filmcraft_engine::transcript::TargetInfo], speech: bool) -> (String, bool) {
    use std::sync::atomic::Ordering;
    if let Some(j) = app.session.jobs.iter().rev().find(|j| j.label.starts_with("Transcribing") && !j.progress.finished.load(Ordering::Relaxed)) {
        return (format!("{} {:.0}%", tl!("Transcribing…"), j.progress.fraction().clamp(0.0, 1.0) * 100.0), false);
    }
    // why the last job failed
    if let Some(j) = app.session.jobs.iter().rev().find(|j| j.label.starts_with("Transcribing")) {
        let failed = j.result.lock().map(|r| matches!(r.as_ref(), Some(Err(e)) if e != "stopped")).unwrap_or(false);
        if failed && j.progress.finished.load(Ordering::Relaxed) {
            let status = j.progress.status.lock().map(|s| s.clone()).unwrap_or_default();
            if !status.is_empty() {
                return (status, true);
            }
        }
    }
    if !app.ui.transcript_note.is_empty() {
        return (app.ui.transcript_note.clone(), true);
    }
    let words = |n: usize| tlf!("{n} words", n);
    let state = |i: &filmcraft_engine::transcript::TargetInfo| match (i.audio, i.words) {
        (false, _) => tl!("no sound").to_string(),
        (true, Some(n)) => words(n),
        (true, None) => tl!("not transcribed").to_string(),
    };
    let text = match tgt {
        Target::Sequence => {
            if app.session.active_sequence().is_none() {
                return (tl!("Open a sequence to see its transcript").to_string(), true);
            }
            let mut name = app.session.state.active_sequence.and_then(|id| app.session.project.item(id)).map_or(String::new(), |i| i.name.clone());
            // (when the transcript is of one audio track, which)
            if let Some(i) = filmcraft_engine::transcript::chosen_track(&app.session, &serde_json::Value::Null)
                && let Some(t) = app.session.active_sequence().and_then(|q| q.audio_tracks.get(i))
            {
                name = format!("{name} ({} A{} · {})", tl!("track"), i + 1, t.name);
            }
            let done = infos.iter().filter(|i| i.words.is_some()).count();
            let n = infos.len();
            if n == 0 {
                format!("{}: {name} — {}", tl!("Sequence"), tl!("no clips with sound"))
            } else {
                format!("{}: {name} — {}", tl!("Sequence"), tlf!("{n} clips with sound, {done} transcribed", n, done))
            }
        }
        Target::Clips { all, focus } => match (all.len(), focus) {
            (0, _) => return (tl!("Pick a clip in the Project panel, or open one in the Source monitor").to_string(), false),
            (_, Some(_)) | (1, None) => match infos.first() {
                Some(i) => format!("{}: {} — {}", tl!("Clip"), i.name, state(i)),
                None => String::new(),
            },
            (n, None) => {
                let done = infos.iter().filter(|i| i.words.is_some()).count();
                tlf!("{n} clips picked, {done} transcribed", n, done)
            }
        },
    };
    if !speech {
        return (format!("{text} — {}", tl!("this build has no speech-to-text")), true);
    }
    (text, false)
}

/// Several clips are picked: one row each, with whether it has a transcript, and a way into it.
fn clip_list(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, all: &[ItemId], infos: &[filmcraft_engine::transcript::TargetInfo]) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, 0.0, t.app_bg);
    let row_h = 30.0;
    for (k, item) in all.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.min.y + 8.0 + k as f32 * (row_h + 2.0)), vec2(rect.width() - 20.0, row_h));
        if r.max.y > rect.max.y {
            break;
        }
        let info = infos.iter().find(|i| i.item == *item);
        ui.painter().rect_filled(r, 4.0, t.panel_bg);
        let name = info.map_or(String::new(), |i| i.name.clone());
        let status = match info {
            Some(i) if !i.audio => tl!("no sound").to_string(),
            Some(i) => match i.words {
                Some(n) => tlf!("{n} words", n),
                None => tl!("not transcribed").to_string(),
            },
            None => String::new(),
        };
        let name_w = (r.width() - 250.0).max(60.0);
        ui.painter().with_clip_rect(Rect::from_min_size(r.min, vec2(name_w, row_h))).text(
            pos2(r.min.x + 10.0, r.center().y),
            Align2::LEFT_CENTER,
            &name,
            Tokens::ui(12.5),
            t.text,
        );
        ui.painter().text(pos2(r.min.x + name_w + 14.0, r.center().y), Align2::LEFT_CENTER, status, Tokens::ui(11.5), t.text_dim);
        app.auto.add(&format!("text.scope.clip.{}", item.0), r, &name);
        let has = info.is_some_and(|i| i.words.is_some());
        let view = Rect::from_min_size(pos2(r.max.x - 80.0, r.min.y + 3.0), vec2(72.0, 24.0));
        if super::rek_transcript::pill(ui, app, view, &format!("text.scope.view.{}", item.0), "View", false, has) {
            app.ui.transcript_scope.focus = Some(*item);
        }
    }
    if all.is_empty() {
        crate::dock::placeholder(ui, rect, &t, "Pick a clip in the Project panel, or open one in the Source monitor");
    }
}
