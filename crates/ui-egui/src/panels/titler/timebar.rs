//! The time bar under the designer's picture, for titles with 3D text: Play, a bar to pick the time
//! on, the keyframes of the picked object as marks on it, and steps to the keyframe before and after.
//! The designer's time is the playhead of the session it works in.

use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::TrackItem;
use filmcraft_project::graphic::{self, layer_indices, three_d};
use filmcraft_time::Tick;

use crate::FilmcraftApp;
use crate::panels::graphics::selected_graphic;
use crate::theme::Tokens;

/// Whether the title has 3D text and anything of its objects is animated.
pub(super) fn is_animated_3d(it: &TrackItem) -> bool {
    three_d::is_3d(&it.effects) && it.effects.iter().filter(|e| graphic::is_layer(e)).any(|e| e.params.values().any(|p| p.is_animated()))
}

/// The last time into the title that still shows a frame of it.
fn last_time(app: &FilmcraftApp, it: &TrackItem) -> Tick {
    let frame = app.session.sequence_rate().frame_duration();
    (it.duration - frame).max(Tick::ZERO)
}

/// Move the designer to `local` time into the title.
pub(super) fn go_to(app: &mut FilmcraftApp, it: &TrackItem, local: Tick) {
    let local = local.clamp(Tick::ZERO, last_time(app, it));
    // (moving the playhead must not move the picking away from the title, as it can when the selection follows the playhead)
    let (selection, layers) = (app.session.state.selection.clone(), app.session.state.graphic_layers.clone());
    app.session.set_playhead(it.start + local);
    app.session.state.selection = selection;
    app.session.state.graphic_layers = layers;
}

/// While playing, move on to the time the window's clock says, once the picture of the last one is
/// there (a picture that takes longer than a frame makes frames be skipped, not the title run slow).
pub(super) fn advance(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(since) = app.rek.titler.playing else { return };
    ctx.request_repaint();
    if !app.rek.titler.frame_ready {
        return;
    }
    let Some((_, it)) = selected_graphic(app) else {
        app.rek.titler.playing = None;
        return;
    };
    let length = it.duration.seconds();
    let passed = (ctx.input(|i| i.time) - since).max(0.0);
    if length <= 0.0 || !passed.is_finite() {
        app.rek.titler.playing = None;
        return;
    }
    // round and round
    go_to(app, &it, Tick::from_seconds_f64(passed % length));
}

/// The keyframe times of the picked object, as times into the title.
fn marks(app: &FilmcraftApp, it: &TrackItem) -> Vec<Tick> {
    let idx = layer_indices(&it.effects);
    let Some(e) = app.session.state.graphic_layers.first().and_then(|l| idx.get(*l)).and_then(|i| it.effects.get(*i)) else { return Vec::new() };
    let first = it.source_time_at(it.start);
    let mut out: Vec<Tick> = e.params.values().flat_map(|p| p.keyframes.iter().map(|k| k.time - first)).collect();
    out.retain(|t| *t >= Tick::ZERO && *t <= it.duration);
    out.sort_unstable();
    out.dedup();
    out
}

fn button(ui: &mut egui::Ui, app: &mut FilmcraftApp, r: Rect, id: &str, label: &str, on: bool) -> bool {
    let t = app.tokens;
    let resp = ui.interact(r, egui::Id::unique(id), Sense::click());
    ui.painter().rect_filled(
        r,
        12.0,
        if on {
            t.go_fill
        } else if resp.hovered() {
            t.btn_fill_hover
        } else {
            t.btn_fill
        },
    );
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, Tokens::semibold(11.0), t.btn_text);
    app.auto.add(id, r, label);
    resp.clicked()
}

pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, area: Rect, it: &TrackItem) {
    let t = app.tokens;
    let last = last_time(app, it);
    let now = (app.session.playhead() - it.start).clamp(Tick::ZERO, last);
    let keys = marks(app, it);
    let row = Rect::from_center_size(area.center(), vec2(area.width(), 26.0));
    let slot = |x: f32, w: f32| Rect::from_min_size(pos2(x, row.min.y), vec2(w, row.height()));

    let playing = app.rek.titler.playing.is_some();
    if button(ui, app, slot(row.min.x, 56.0), "titler.time.play", if playing { "Stop" } else { "Play" }, playing) {
        app.rek.titler.playing = if playing {
            None
        } else {
            // from here on; from the start when standing at the end
            let from = if now >= last { 0.0 } else { now.seconds() };
            Some(ui.input(|i| i.time) - from)
        };
    }
    let mut jump = None;
    if button(ui, app, slot(row.min.x + 62.0, 52.0), "titler.time.prev", "< Key", false) {
        jump = keys.iter().rev().find(|k| **k < now).copied().or(Some(Tick::ZERO));
    }
    if button(ui, app, slot(row.min.x + 120.0, 52.0), "titler.time.next", "Key >", false) {
        jump = keys.iter().find(|k| **k > now).copied().or(Some(last));
    }

    // the bar
    let track = Rect::from_min_max(pos2(row.min.x + 184.0, row.min.y), pos2((row.max.x - 108.0).max(row.min.x + 200.0), row.max.y));
    let resp = ui.interact(track, egui::Id::unique("titler-time-bar"), Sense::click_and_drag());
    app.auto.add("titler.time.bar", track, "Time");
    let length = it.duration.seconds().max(1e-6);
    let x_of = |at: Tick| track.min.x + track.width() * (at.seconds() / length).clamp(0.0, 1.0) as f32;
    let mid = track.center().y;
    ui.painter().line_segment([pos2(track.min.x, mid), pos2(track.max.x, mid)], Stroke::new(3.0, t.btn_fill));
    for k in &keys {
        let c = pos2(x_of(*k), mid);
        let s = 4.5;
        let diamond = vec![c + vec2(0.0, -s), c + vec2(s, 0.0), c + vec2(0.0, s), c + vec2(-s, 0.0)];
        ui.painter().add(egui::Shape::convex_polygon(diamond, t.text, Stroke::NONE));
    }
    let x = x_of(now);
    ui.painter().line_segment([pos2(x, track.min.y + 2.0), pos2(x, track.max.y - 2.0)], Stroke::new(2.0, t.go_fill));
    ui.painter().circle_filled(pos2(x, track.min.y + 4.0), 4.0, t.go_fill);
    if (resp.is_pointer_button_down_on() || resp.dragged())
        && let Some(p) = resp.interact_pointer_pos()
        && track.width() > 0.0
    {
        let share = f64::from(((p.x - track.min.x) / track.width()).clamp(0.0, 1.0));
        let mut at = Tick::from_seconds_f64(share * length);
        // close to a keyframe is on it
        let near = Tick::from_seconds_f64(length * f64::from(5.0 / track.width()));
        if let Some(k) = keys.iter().find(|k| (**k - at).max(at - **k) <= near) {
            at = *k;
        }
        jump = Some(at);
    }
    ui.painter().text(
        pos2(row.max.x, mid),
        Align2::RIGHT_CENTER,
        format!("{:.2} / {:.2} s", now.seconds(), it.duration.seconds()),
        Tokens::ui(11.5),
        t.text_dim,
    );
    if let Some(at) = jump {
        app.rek.titler.playing = None;
        go_to(app, it, at);
        ui.ctx().request_repaint();
    }
}
