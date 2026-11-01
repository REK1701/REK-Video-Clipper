//! The Framing track of the Timeline: one row, always there, between the ruler and the tracks (above the caption tracks).
//! It holds the aspect-ratio bars that are drawn over the picture (and baked into exports).
//!
//! One bar set at a time: a switch turns the bars on and off, a drop-down picks the aspect ratio (a preset, or any
//! ratio typed in), a second drop-down holds the colour (quick colours and a picker with opacity). The eye in the header
//! shows or hides the bars. Under it is the Timecode track, a row of its own (badge `TC`, its own eye and switch), whose
//! look is set in Effect Controls. Every change is one `framing.*` command; every element registers an automation id
//! (`timeline.framing.*`, `timeline.timecode.*`).

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, UiBuilder, pos2, vec2};
use filmcraft_project::{Framing, Sequence};
use serde_json::{Value, json};

use super::timeline::{DIVIDER_H, Layout};
use crate::FilmcraftApp;
use crate::icons::Icon;
use crate::theme::Tokens;

/// Height of the Framing row.
pub const ROW_H: f32 = 28.0;
/// The Framing row, the Timecode row and the Scene label row, each with the strip below: the Timeline reserves it between the
/// ruler and the tracks.
pub const BLOCK_H: f32 = ROW_H + DIVIDER_H + ROW_H + DIVIDER_H + super::timeline_captions::ROW_H + DIVIDER_H;
/// The badge colour of the track.
const BADGE: Color32 = Color32::from_rgb(0x2f, 0x8f, 0x83);

fn color32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn run(app: &mut FilmcraftApp, ui: &egui::Ui, actions: Vec<(String, Value)>) {
    let ctx = ui.ctx().clone();
    for (cmd, p) in actions {
        if let Err(e) = crate::menus::invoke(app, &ctx, &cmd, p) {
            app.ui.status = e;
        }
    }
}

/// Paint the row and handle its controls.
pub fn paint(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, area: Rect, layout: &Layout, t: &Tokens) {
    let hw = app.ui.timeline.header_w;
    let content = layout.content;
    let f = &seq.framing;
    let painter = ui.painter().with_clip_rect(area);
    let mut actions: Vec<(String, Value)> = Vec::new();
    let row = area;
    let lane = Rect::from_min_max(pos2(content.min.x, row.min.y), pos2(content.max.x, row.max.y));
    painter.rect_filled(lane, 0.0, t.caption_track_bg);
    // header: badge, eye, name
    let hrect = Rect::from_min_max(row.min, pos2(row.min.x + hw, row.max.y));
    painter.rect_filled(hrect, 0.0, t.tl_header_bg);
    painter.line_segment([pos2(hrect.min.x, hrect.max.y - 0.5), pos2(hrect.max.x, hrect.max.y - 0.5)], Stroke::new(1.0, t.separator));
    let badge = Rect::from_min_size(pos2(hrect.min.x + 13.0, row.min.y + 3.0), vec2(24.0, ROW_H - 6.0));
    painter.rect_filled(badge, 3.0, if f.visible { BADGE } else { t.field_bg });
    painter.text(badge.center(), Align2::CENTER_CENTER, "FR", Tokens::semibold(10.5), Color32::WHITE);
    app.auto.add("timeline.framing.badge", badge, "Framing");
    let eye_r = Rect::from_center_size(pos2(hrect.min.x + 49.0, row.center().y), vec2(18.0, 18.0));
    let eresp =
        crate::widgets::icon_toggle(ui, eye_r, if f.visible { Icon::Eye } else { Icon::EyeOff }, true, t, egui::Id::unique("framing-eye"), Some(t.text_dim));
    app.auto.add("timeline.framing.visible", eye_r, "Toggle Framing Track Output");
    if eresp.clicked() {
        actions.push(("framing.setVisible".into(), json!({"visible": !f.visible})));
    }
    painter.with_clip_rect(Rect::from_min_max(pos2(hrect.min.x + 62.0, row.min.y), pos2(hrect.max.x - 4.0, row.max.y))).text(
        pos2(hrect.min.x + 66.0, row.center().y),
        Align2::LEFT_CENTER,
        tl!("Framing"),
        Tokens::ui(11.0),
        t.text_dim,
    );
    painter.line_segment([pos2(row.min.x + hw - 0.5, row.min.y), pos2(row.min.x + hw - 0.5, row.max.y)], Stroke::new(1.0, t.separator));

    // the controls along the lane: switch, ratio, colour, TC
    let cy = row.center().y;
    let ch = ROW_H - 8.0;
    let mut x = content.min.x + 10.0;
    let switch = Rect::from_min_size(pos2(x, cy - 8.0), vec2(32.0, 16.0));
    x += switch.width() + 8.0;
    if on_off_switch(
        app,
        ui,
        &painter,
        t,
        f.bar.enabled,
        switch,
        ("framing-switch", "timeline.framing.toggle", "Framing Bars On/Off"),
        tl!("Show the aspect-ratio bars"),
    ) {
        actions.push(("framing.setBar".into(), json!({"enabled": !f.bar.enabled})));
    }
    let ratio = Rect::from_min_size(pos2(x, cy - ch / 2.0), vec2(104.0, ch));
    x += ratio.width() + 8.0;
    ratio_dropdown(app, ui, f, ratio, &mut actions);
    let color = Rect::from_min_size(pos2(x, cy - ch / 2.0), vec2(92.0, ch));
    color_dropdown(app, ui, &painter, t, f, color, &mut actions);
    if !f.visible {
        painter.rect_filled(lane, 0.0, Color32::from_black_alpha(60));
    }
    run(app, ui, actions);
}

/// A switch that turns something on and off (the bars, the timecode); true when it was clicked. `names` is the widget id, the
/// automation id and its label.
#[allow(clippy::too_many_arguments)]
fn on_off_switch(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    t: &Tokens,
    on: bool,
    rect: Rect,
    names: (&str, &str, &str),
    hint: &str,
) -> bool {
    let resp = ui.interact(rect, egui::Id::unique(names.0), Sense::click());
    painter.rect_filled(rect, rect.height() / 2.0, if on { BADGE } else { t.field_bg });
    painter.rect_stroke(rect, rect.height() / 2.0, Stroke::new(1.0, if on { BADGE } else { t.separator }), StrokeKind::Inside);
    let knob_x = if on { rect.max.x - rect.height() / 2.0 } else { rect.min.x + rect.height() / 2.0 };
    painter.circle_filled(pos2(knob_x, rect.center().y), rect.height() / 2.0 - 2.5, Color32::WHITE);
    if resp.hovered() {
        painter.rect_stroke(rect, rect.height() / 2.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
    }
    app.auto.add(names.1, rect, names.2);
    resp.on_hover_text(hint).clicked()
}

/// The aspect ratio drop-down: the presets, and a box for any other ratio.
fn ratio_dropdown(app: &mut FilmcraftApp, ui: &mut egui::Ui, f: &Framing, rect: Rect, actions: &mut Vec<(String, Value)>) {
    let current = f.bar.name();
    let custom_id = egui::Id::unique("framing-custom-ratio");
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        let r = craft_ui::ComboBox::from_id_salt("framing-ratio").selected_text(current.clone()).width(rect.width() - 14.0).show_ui(ui, |ui| {
            for (name, ratio) in filmcraft_project::framing::PRESETS {
                let here = (f.bar.ratio - ratio).abs() < 0.0005;
                let r = ui.selectable_label(here, *name);
                app.auto.add(&format!("timeline.framing.ratio.option.{name}"), r.rect, name);
                if r.clicked() {
                    actions.push(("framing.setBar".into(), json!({"preset": name})));
                }
            }
            ui.separator();
            let mut text: String = ui.data_mut(|d| d.get_temp::<String>(custom_id)).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(tl!("Other"));
                let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(64.0).hint_text("2.35"));
                app.auto.add("timeline.framing.ratio.custom", r.rect, "Custom Framing Ratio");
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty() {
                    actions.push(("framing.setBar".into(), json!({"ratio": text.trim()})));
                    text.clear();
                    ui.close();
                }
            });
            ui.data_mut(|d| d.insert_temp(custom_id, text));
        });
        let response = crate::widgets::accessible_name(r.response, tl!("Framing aspect ratio"));
        app.auto.add("timeline.framing.ratio", response.rect, "Framing Aspect Ratio");
    });
}

/// The colour drop-down: quick colours and a picker with opacity.
fn color_dropdown(app: &mut FilmcraftApp, ui: &mut egui::Ui, painter: &egui::Painter, t: &Tokens, f: &Framing, rect: Rect, actions: &mut Vec<(String, Value)>) {
    let resp = ui.interact(rect, egui::Id::unique("framing-color"), Sense::click());
    painter.rect_filled(rect, 4.0, if resp.hovered() { t.hover } else { t.field_bg });
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
    let sw = Rect::from_min_size(pos2(rect.min.x + 6.0, rect.center().y - 7.0), vec2(14.0, 14.0));
    painter.rect_filled(sw, 2.0, Color32::from_gray(90));
    painter.rect_filled(Rect::from_min_max(sw.min, pos2(sw.center().x, sw.center().y)), 2.0, Color32::from_gray(150));
    painter.rect_filled(sw, 2.0, color32(f.bar.color));
    painter.rect_stroke(sw, 2.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
    painter.text(pos2(sw.max.x + 8.0, rect.center().y), Align2::LEFT_CENTER, tl!("Colour"), Tokens::ui(11.0), t.text);
    // a small down arrow, drawn (not a character: not every font has it)
    let (ax, ay) = (rect.max.x - 11.0, rect.center().y);
    painter.add(egui::Shape::convex_polygon(vec![pos2(ax - 4.0, ay - 2.0), pos2(ax + 4.0, ay - 2.0), pos2(ax, ay + 3.0)], t.text_dim, Stroke::NONE));
    app.auto.add("timeline.framing.color", rect, "Framing Bar Colour");
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(236.0);
        ui.label(tl!("Quick colours"));
        ui.horizontal_wrapped(|ui| {
            for (name, c) in filmcraft_project::framing::COLORS {
                let (r, cr) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                ui.painter().rect_filled(r, 3.0, Color32::from_gray(110));
                ui.painter().rect_filled(r, 3.0, color32(*c));
                let on = *c == f.bar.color;
                ui.painter().rect_stroke(r, 3.0, Stroke::new(if on { 2.0 } else { 1.0 }, if on { Color32::WHITE } else { t.separator }), StrokeKind::Outside);
                app.auto.add(&format!("timeline.framing.color.option.{name}"), r, name);
                if cr.on_hover_text(*name).clicked() {
                    actions.push(("framing.setBar".into(), json!({"color": c})));
                }
            }
        });
        ui.separator();
        ui.label(tl!("Any colour, with opacity"));
        let mut c = color32(f.bar.color);
        if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::OnlyBlend) {
            let [r, g, b, a] = c.to_srgba_unmultiplied();
            actions.push(("framing.setBar".into(), json!({"color": [r, g, b, a]})));
        }
    });
}

/// The Timecode row, under the Framing row: `TC` badge and eye (shows or hides the timecode), a switch that turns it on and off, and a
/// button that picks it, as a click picks a clip: its look is in Effect Controls.
pub fn paint_timecode(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, area: Rect, layout: &Layout, t: &Tokens) {
    let hw = app.ui.timeline.header_w;
    let content = layout.content;
    let tc = &seq.framing.timecode;
    let painter = ui.painter().with_clip_rect(area);
    let mut actions: Vec<(String, Value)> = Vec::new();
    let row = area;
    let lane = Rect::from_min_max(pos2(content.min.x, row.min.y), pos2(content.max.x, row.max.y));
    painter.rect_filled(lane, 0.0, t.caption_track_bg);
    let hrect = Rect::from_min_max(row.min, pos2(row.min.x + hw, row.max.y));
    painter.rect_filled(hrect, 0.0, t.tl_header_bg);
    painter.line_segment([pos2(hrect.min.x, hrect.max.y - 0.5), pos2(hrect.max.x, hrect.max.y - 0.5)], Stroke::new(1.0, t.separator));
    let badge = Rect::from_min_size(pos2(hrect.min.x + 13.0, row.min.y + 3.0), vec2(24.0, ROW_H - 6.0));
    painter.rect_filled(badge, 3.0, if tc.visible { BADGE } else { t.field_bg });
    painter.text(badge.center(), Align2::CENTER_CENTER, "TC", Tokens::semibold(10.5), Color32::WHITE);
    app.auto.add("timeline.timecode.badge", badge, "Timecode");
    let eye_r = Rect::from_center_size(pos2(hrect.min.x + 49.0, row.center().y), vec2(18.0, 18.0));
    let eresp =
        crate::widgets::icon_toggle(ui, eye_r, if tc.visible { Icon::Eye } else { Icon::EyeOff }, true, t, egui::Id::unique("timecode-eye"), Some(t.text_dim));
    app.auto.add("timeline.timecode.visible", eye_r, "Toggle Timecode Track Output");
    if eresp.clicked() {
        actions.push(("framing.setTimecode".into(), json!({"visible": !tc.visible})));
    }
    painter.with_clip_rect(Rect::from_min_max(pos2(hrect.min.x + 62.0, row.min.y), pos2(hrect.max.x - 4.0, row.max.y))).text(
        pos2(hrect.min.x + 66.0, row.center().y),
        Align2::LEFT_CENTER,
        tl!("Timecode"),
        Tokens::ui(11.0),
        t.text_dim,
    );
    painter.line_segment([pos2(row.min.x + hw - 0.5, row.min.y), pos2(row.min.x + hw - 0.5, row.max.y)], Stroke::new(1.0, t.separator));

    // the controls along the lane: switch, pick
    let (cy, ch) = (row.center().y, ROW_H - 8.0);
    let x = content.min.x + 10.0;
    let switch = Rect::from_min_size(pos2(x, cy - 8.0), vec2(32.0, 16.0));
    if on_off_switch(
        app,
        ui,
        &painter,
        t,
        tc.enabled,
        switch,
        ("timecode-switch", "timeline.timecode.toggle", "Timecode On/Off"),
        tl!("Show the timeline timecode"),
    ) {
        actions.push(("framing.setTimecode".into(), json!({"enabled": !tc.enabled})));
    }
    let pick = Rect::from_min_size(pos2(switch.max.x + 8.0, cy - ch / 2.0), vec2(34.0, ch));
    let resp = ui.interact(pick, egui::Id::unique("timecode-pick"), Sense::click());
    painter.rect_filled(pick, 4.0, if tc.enabled { t.field_bg } else { t.tl_bg });
    painter.rect_stroke(pick, 4.0, Stroke::new(1.0, if tc.enabled { BADGE } else { t.separator }), StrokeKind::Inside);
    if resp.hovered() {
        painter.rect_filled(pick, 4.0, t.hover);
    }
    painter.text(pick.center(), Align2::CENTER_CENTER, "TC", Tokens::semibold(10.5), if tc.enabled { Color32::WHITE } else { t.text_dim });
    app.auto.add("timeline.timecode.pick", pick, "Pick Timecode");
    // lit while it is the thing picked: its controls are in Effect Controls
    if app.ui.timecode_selected {
        painter.rect_stroke(pick, 4.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
    }
    // a click picks the timecode, as a click picks a clip (and turns it on when it is off)
    if resp.on_hover_text(tl!("Pick the timecode: its controls are in Effect Controls")).clicked() {
        let _ = app.session.execute("edit.deselectAll", json!({}));
        app.session.state.transition_selection.clear();
        app.ui.timecode_selected = true;
        if !tc.enabled {
            actions.push(("framing.setTimecode".into(), json!({"enabled": true})));
        }
    }
    if !tc.visible {
        painter.rect_filled(lane, 0.0, Color32::from_black_alpha(60));
    }
    run(app, ui, actions);
}
