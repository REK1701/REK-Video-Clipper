//! The transcript of one clip (the Transcript tab of the Text panel, clip scope: the clip picked in the Project panel or open in
//! the Source monitor), as lines of words with timestamps. Click a word to park the Source playhead on it, drag across
//! words to select a passage, and send it to the timeline (`rek.transcript.send`), which sets the
//! Source In/Out to the passage and places it. The search box finds phrases and steps through them.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_project::Transcript;
use filmcraft_time::Tick;
use serde_json::json;
use std::sync::Arc;

use crate::FilmcraftApp;
use crate::theme::Tokens;

const ROW_H: f32 = 22.0;
const STAMP_W: f32 = 64.0;
const WORD_GAP: f32 = 5.0;

/// State of the tab (lives in `RekUi::transcript`).
#[derive(Default)]
pub struct ClipTranscriptUi {
    /// Selected word range (inclusive, ordered) and the anchor of an ongoing drag.
    pub sel: Option<(usize, usize)>,
    drag_anchor: Option<usize>,
    pub search: String,
    /// Index into the current hit list the prev/next buttons are on.
    hit: usize,
    scroll_to_line: Option<usize>,
    lines: Option<LineCache>,
}

struct LineCache {
    key: (u64, usize, i32),
    /// (first word, one past the last word) of every line.
    lines: Vec<(usize, usize)>,
}

impl ClipTranscriptUi {
    /// Select words `a..=b` and scroll to them.
    pub fn highlight(&mut self, a: usize, b: usize) {
        self.sel = Some((a.min(b), a.max(b)));
        self.scroll_to_line = Some(a.min(b));
    }
}

pub fn stamp(t: Tick) -> String {
    let s = t.seconds().max(0.0);
    let (h, m, sec) = ((s / 3600.0) as u64, ((s % 3600.0) / 60.0) as u64, s % 60.0);
    if h > 0 { format!("{h}:{m:02}:{:04.1}", sec) } else { format!("{m}:{:04.1}", sec) }
}

/// Phrase hits for `query`: (first word, last word) of every run of words that spells it.
fn find_hits(tr: &Transcript, query: &str) -> Vec<(usize, usize)> {
    let q: Vec<String> = query.split_whitespace().map(filmcraft_project::transcript::normalize_word).filter(|w| !w.is_empty()).collect();
    if q.is_empty() || q.len() > tr.words.len() {
        return Vec::new();
    }
    let norm: Vec<String> = tr.words.iter().map(|w| w.normalized()).collect();
    let mut out = Vec::new();
    for i in 0..=norm.len() - q.len() {
        // the last query word may be a prefix, so a half-typed word already finds something
        let ok = q.iter().enumerate().all(|(k, w)| if k + 1 == q.len() { norm[i + k].starts_with(w.as_str()) } else { norm[i + k] == *w });
        if ok {
            out.push((i, i + q.len() - 1));
        }
    }
    out
}

/// Split the words into display lines: a new line after a pause, after a sentence once the line is
/// long enough, or when the row is full.
fn build_lines(painter: &egui::Painter, tr: &Transcript, avail: f32) -> Vec<(usize, usize)> {
    let font = Tokens::ui(13.0);
    let mut lines = Vec::new();
    let (mut start, mut x) = (0usize, 0.0f32);
    for (i, w) in tr.words.iter().enumerate() {
        let ww = painter.layout_no_wrap(w.text.clone(), font.clone(), Color32::WHITE).size().x + WORD_GAP;
        let gap = if i > start { w.start.seconds() - tr.words[i - 1].end.seconds() } else { 0.0 };
        if i > start && (x + ww > avail || gap > 0.9) {
            lines.push((start, i));
            start = i;
            x = 0.0;
        }
        x += ww;
        let count = i + 1 - start;
        let sentence_end = w.text.ends_with(['.', '?', '!']);
        if sentence_end && count >= 6 && i + 1 < tr.words.len() {
            lines.push((start, i + 1));
            start = i + 1;
            x = 0.0;
        }
    }
    if start < tr.words.len() {
        lines.push((start, tr.words.len()));
    }
    lines
}

pub(super) fn pill(ui: &mut egui::Ui, app: &mut FilmcraftApp, r: Rect, id: &str, label: &str, go: bool, enabled: bool) -> bool {
    let t = app.tokens;
    let resp = ui.interact(r, egui::Id::unique(("rek-ct", id)), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if !enabled {
        t.field_bg
    } else if go {
        if resp.hovered() { t.go_fill_hover } else { t.go_fill }
    } else if resp.hovered() {
        t.btn_fill_hover
    } else {
        t.btn_fill
    };
    ui.painter().rect_filled(r, r.height() / 2.0, fill);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, Tokens::semibold(12.0), if enabled { t.btn_text } else { t.text_faint });
    app.auto.add(id, r, label);
    resp.clicked() && enabled
}

/// The transcript of the clip open in the Source monitor.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let Some(item) = app.session.state.source_item else {
        crate::dock::placeholder(ui, rect, &t, "Open a downloaded video in the Source monitor to see its transcript");
        return;
    };
    show_for(app, ui, rect, item);
}

/// Make `root` the clip of the Source monitor (so a click on a word parks its playhead there) and put the playhead at `time`.
fn park(app: &mut FilmcraftApp, root: filmcraft_project::ItemId, time: Tick) {
    let open = app.session.state.source_item.and_then(|i| app.session.project.resolve_media(i)).map(|r| r.0);
    if open != Some(root) {
        let _ = app.session.execute("source.open", json!({"item": root.0}));
    }
    let _ = app.session.execute("source.setPlayhead", json!({"time": time.0}));
}

/// The transcript of clip `item`, as lines of words: click parks the Source playhead on a word (opening the clip in the Source
/// monitor first when another is open), drag selects a passage, and the passage can be sent to the timeline.
pub fn show_for(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, item: filmcraft_project::ItemId) {
    let t = app.tokens;
    let project = app.session.project.clone();
    let Some(root) = project.resolve_media(item).map(|(id, _, _)| id) else {
        crate::dock::placeholder(ui, rect, &t, "Pick a video or audio clip in the Project panel to see its transcript");
        return;
    };
    let Some(tr): Option<Arc<Transcript>> = project.transcripts.get(&root).cloned() else {
        crate::dock::placeholder(
            ui,
            rect,
            &t,
            "This clip has no transcript yet. Press Transcribe above (videos downloaded from YouTube get theirs from the captions).",
        );
        return;
    };
    if tr.words.is_empty() {
        crate::dock::placeholder(ui, rect, &t, "This transcript is empty");
        return;
    }
    let n = tr.words.len();
    let st = &mut app.rek.transcript;
    if st.sel.is_some_and(|(a, b)| a >= n || b >= n) {
        st.sel = None;
    }

    // ---- top bar: search, hit stepper
    let bar = Rect::from_min_size(rect.min + vec2(10.0, 2.0), vec2(rect.width() - 20.0, 26.0));
    let sw = 220.0f32.min(bar.width() * 0.5);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(bar.min, vec2(sw, 24.0))));
    let before = app.rek.transcript.search.clone();
    let sresp = crate::widgets::search_field(&mut child, &mut app.rek.transcript.search, "Search the transcript", sw, &t);
    app.auto.add("rek.transcript.search", sresp.rect, "Search the transcript");
    let query = app.rek.transcript.search.clone();
    let hits = find_hits(&tr, &query);
    if query != before {
        app.rek.transcript.hit = 0;
        app.rek.transcript.scroll_to_line = None;
    }
    let mut jump: Option<usize> = None;
    let mut x = bar.min.x + sw + 10.0;
    if !query.trim().is_empty() {
        let label = if hits.is_empty() { "No matches".to_string() } else { format!("{} of {}", app.rek.transcript.hit.min(hits.len() - 1) + 1, hits.len()) };
        ui.painter().text(pos2(x, bar.center().y), Align2::LEFT_CENTER, &label, Tokens::ui(12.0), t.text_dim);
        x += 84.0;
        if !hits.is_empty() {
            let cur = app.rek.transcript.hit.min(hits.len() - 1);
            if pill(ui, app, Rect::from_min_size(pos2(x, bar.min.y), vec2(52.0, 24.0)), "rek.transcript.prev", "Prev", false, true) {
                jump = Some((cur + hits.len() - 1) % hits.len());
            }
            if pill(ui, app, Rect::from_min_size(pos2(x + 58.0, bar.min.y), vec2(52.0, 24.0)), "rek.transcript.next", "Next", false, true)
                || (sresp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                jump = Some((cur + 1) % hits.len());
            }
        }
    }
    if let Some(h) = jump {
        app.rek.transcript.hit = h;
        let (a, _) = hits[h];
        app.rek.transcript.sel = Some(hits[h]);
        park(app, root, tr.words[a].start);
        // placed after the lines are known (below)
        app.rek.transcript.scroll_to_line = Some(a);
    }

    // ---- bottom bar: the selection and what to do with it
    let foot_h = 60.0;
    let foot = Rect::from_min_max(pos2(rect.min.x + 10.0, rect.max.y - foot_h), pos2(rect.max.x - 10.0, rect.max.y - 4.0));
    let body = Rect::from_min_max(pos2(rect.min.x, bar.max.y + 4.0), pos2(rect.max.x, foot.min.y - 4.0));
    let sel = app.rek.transcript.sel;
    let mut send: Option<&'static str> = None;
    let mut clear = false;
    match sel {
        Some((a, b)) => {
            let (s, e) = (tr.words[a].start, tr.words[b].end);
            let info = format!("{} - {}   {:.1} s   {} words", stamp(s), stamp(e), (e - s).seconds().max(0.0), b - a + 1);
            ui.painter().text(pos2(foot.min.x, foot.min.y + 8.0), Align2::LEFT_CENTER, info, Tokens::semibold(12.0), t.text);
            let mut bx = foot.max.x;
            for (id, label, mode, go, w) in [
                ("rek.transcript.clear", "Clear", "", false, 54.0),
                ("rek.transcript.marks", "Set marks", "marks", false, 82.0),
                ("rek.transcript.overwrite", "Overwrite", "overwrite", false, 82.0),
                ("rek.transcript.insert", "Insert", "insert", false, 64.0),
                ("rek.transcript.add", "Add to timeline", "append", true, 118.0),
            ] {
                bx -= w;
                let r = Rect::from_min_size(pos2(bx, foot.min.y + 24.0), vec2(w, 26.0));
                if pill(ui, app, r, id, label, go, true) {
                    match mode {
                        "" => clear = true,
                        "marks" => send = Some("marks"),
                        "overwrite" => send = Some("overwrite"),
                        "insert" => send = Some("insert"),
                        _ => send = Some("append"),
                    }
                }
                bx -= 6.0;
            }
        }
        None => {
            ui.painter().text(pos2(foot.min.x, foot.min.y + 8.0), Align2::LEFT_CENTER, "Drag across words to select a passage.", Tokens::ui(12.0), t.text_dim);
        }
    }

    // ---- the words
    let width = body.width() - STAMP_W - 24.0;
    let key = (root.0, n, width as i32);
    if app.rek.transcript.lines.as_ref().is_none_or(|c| c.key != key) {
        let lines = build_lines(ui.painter(), &tr, width.max(120.0));
        app.rek.transcript.lines = Some(LineCache { key, lines });
    }
    let lines: Vec<(usize, usize)> = app.rek.transcript.lines.as_ref().map(|c| c.lines.clone()).unwrap_or_default();
    // the word the Source playhead is on, when this clip is the one open there
    let on_source = app.session.state.source_item.and_then(|i| project.resolve_media(i)).map(|r| r.0) == Some(root);
    let playhead = app.session.state.source_playhead;
    let cur_word = on_source.then(|| tr.words.partition_point(|w| w.end <= playhead).min(n - 1));
    let hit_of = |i: usize| hits.iter().any(|&(a, b)| i >= a && i <= b);

    let mut area = egui::ScrollArea::vertical().id_salt("rek-clip-transcript").auto_shrink([false, false]);
    if let Some(w) = app.rek.transcript.scroll_to_line.take() {
        let line = lines.iter().position(|&(a, b)| w >= a && w < b).unwrap_or(0);
        area = area.vertical_scroll_offset((line as f32 * ROW_H - body.height() / 3.0).max(0.0));
    }
    let mut word_rects: Vec<(usize, Rect)> = Vec::new();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink2(vec2(12.0, 0.0))));
    // the rows are painted ROW_H apart, so the list must count them that way too: with the usual gap between items it
    // thinks they are taller, and a jump far down stops short of its line
    child.spacing_mut().item_spacing.y = 0.0;
    area.show_rows(&mut child, ROW_H, lines.len(), |ui, range| {
        let painter = ui.painter().clone();
        let left = ui.max_rect().min.x;
        let top = ui.max_rect().min.y;
        ui.set_min_width(width + STAMP_W);
        // show_rows hands over the ui already moved down to the first visible row
        let first = range.start;
        for li in range {
            let (a, b) = lines[li];
            let y = top + (li - first) as f32 * ROW_H;
            painter.text(pos2(left, y + ROW_H / 2.0), Align2::LEFT_CENTER, stamp(tr.words[a].start), Tokens::ui(11.0), t.text_faint);
            let mut x = left + STAMP_W;
            for i in a..b {
                let w = &tr.words[i];
                let g = painter.layout_no_wrap(w.text.clone(), Tokens::ui(13.0), t.text);
                let r = Rect::from_min_size(pos2(x, y + 1.0), vec2(g.size().x + WORD_GAP, ROW_H - 2.0));
                let selected = sel.is_some_and(|(s, e)| i >= s && i <= e);
                if selected {
                    painter.rect_filled(r, 4.0, t.accent.gamma_multiply(0.55));
                } else if hit_of(i) {
                    painter.rect_filled(r, 4.0, t.go_fill.gamma_multiply(0.35));
                }
                if Some(i) == cur_word {
                    painter.rect_stroke(r, 4.0, Stroke::new(1.5, t.go_fill), StrokeKind::Inside);
                }
                painter.galley(pos2(x + WORD_GAP / 2.0, y + (ROW_H - g.size().y) / 2.0), g, t.text);
                word_rects.push((i, r));
                x += r.width();
            }
        }
    });

    // ---- pointer: click seeks, drag selects
    let over = |p: egui::Pos2| word_rects.iter().find(|(_, r)| r.contains(p)).map(|(i, _)| *i);
    let (pressed, down, released, pos, shift) =
        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.interact_pos(), i.modifiers.shift));
    let in_body = pos.is_some_and(|p| body.contains(p)) && ui.rect_contains_pointer(body);
    let mut park_at: Option<Tick> = None;
    let st = &mut app.rek.transcript;
    if pressed && in_body {
        if let Some(w) = pos.and_then(over) {
            if shift && let Some((a, b)) = st.sel {
                let anchor = if w < a { b } else { a };
                st.sel = Some((anchor.min(w), anchor.max(w)));
                st.drag_anchor = Some(anchor);
            } else {
                st.drag_anchor = Some(w);
                st.sel = Some((w, w));
            }
            park_at = Some(tr.words[w].start);
        } else {
            st.drag_anchor = None;
        }
    } else if down
        && let Some(anchor) = st.drag_anchor
        && let Some(w) = pos.and_then(over)
    {
        st.sel = Some((anchor.min(w), anchor.max(w)));
    }
    if released {
        st.drag_anchor = None;
    }
    if let Some(at) = park_at {
        park(app, root, at);
    }
    let st = &mut app.rek.transcript;
    if clear || (in_body && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        st.sel = None;
    }
    // Enter sends the selection when nothing is being typed
    if send.is_none() && st.sel.is_some() && in_body && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        send = Some("append");
    }
    if let (Some(mode), Some((a, b))) = (send, app.rek.transcript.sel) {
        match app.session.execute("rek.transcript.send", json!({"item": root.0, "from": a, "to": b, "mode": mode})) {
            Ok(r) => {
                let words = r["range"]["words"].as_u64().unwrap_or(0);
                app.ui.status = if mode == "marks" {
                    format!("Source In/Out set to the selected passage ({words} words)")
                } else {
                    format!("Sent {words} words to the timeline")
                };
            }
            Err(e) => app.ui.status = e.to_string(),
        }
    }
}
