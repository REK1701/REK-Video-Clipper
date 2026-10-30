//! The Framing track of the Timeline: one row, always there, between the ruler and the tracks (above the caption tracks). It holds the aspect-ratio
//! bars that are drawn over the picture (and baked into exports) and the timeline timecode.
//!
//! Each bar set is a chip: click the chip to switch it on or off, click its colour square to change the colour and
//! opacity, right-click it to change the ratio or remove it. `+` adds a ratio (a preset or any number). `TC` opens the
//! timecode settings. The eye in the header shows or hides the whole track. Every change is one `framing.*` command;
//! every element registers an automation id (`timeline.framing.*`).

use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_project::{Framing, FramingBar, Sequence};
use serde_json::{Value, json};

use super::timeline::{DIVIDER_H, Layout};
use crate::FilmcraftApp;
use crate::icons::Icon;
use crate::theme::Tokens;

/// Height of the Framing row.
pub const ROW_H: f32 = 28.0;
/// The badge colour of the track.
const BADGE: Color32 = Color32::from_rgb(0x2f, 0x8f, 0x83);

/// Height of the Framing row and the strip under it: the Timeline reserves it between the ruler and the tracks.
pub const BLOCK_H: f32 = ROW_H + DIVIDER_H;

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

    // chips along the lane
    let font = FontId::proportional(11.0);
    let mut x = content.min.x + 8.0;
    let cy = row.center().y;
    let ch = ROW_H - 8.0;
    for b in &f.bars {
        let galley = painter.layout_no_wrap(b.name.clone(), font.clone(), if b.enabled && f.visible { Color32::WHITE } else { t.text_dim });
        let w = galley.size().x + 36.0;
        let chip = Rect::from_min_size(pos2(x, cy - ch / 2.0), vec2(w, ch));
        x += w + 6.0;
        if chip.min.x > lane.max.x {
            break;
        }
        bar_chip(app, ui, &painter, t, f, b, chip, galley, &mut actions);
    }
    // + (add a ratio)
    let add = Rect::from_min_size(pos2(x, cy - ch / 2.0), vec2(ch + 6.0, ch));
    x += add.width() + 6.0;
    add_button(app, ui, &painter, t, add, &mut actions);
    // TC (timecode settings)
    let tc = Rect::from_min_size(pos2(x + 6.0, cy - ch / 2.0), vec2(34.0, ch));
    timecode_button(app, ui, &painter, t, f, tc, &mut actions);
    if !f.visible {
        painter.rect_filled(lane, 0.0, Color32::from_black_alpha(60));
    }
    run(app, ui, actions);
}

#[allow(clippy::too_many_arguments)]
fn bar_chip(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    t: &Tokens,
    f: &Framing,
    b: &FramingBar,
    chip: Rect,
    galley: std::sync::Arc<egui::Galley>,
    actions: &mut Vec<(String, Value)>,
) {
    let on = b.enabled && f.visible;
    let resp = ui.interact(chip, egui::Id::unique(("framing-bar", b.id)), Sense::click());
    painter.rect_filled(chip, 4.0, if on { t.field_bg } else { t.tl_bg });
    painter.rect_stroke(chip, 4.0, Stroke::new(1.0, if on { BADGE } else { t.separator }), StrokeKind::Inside);
    if resp.hovered() {
        painter.rect_filled(chip, 4.0, t.hover);
    }
    // the colour square
    let sw = Rect::from_min_size(pos2(chip.min.x + 6.0, chip.center().y - 7.0), vec2(14.0, 14.0));
    painter.rect_filled(sw, 2.0, Color32::from_gray(90));
    painter.rect_filled(Rect::from_min_max(sw.min, pos2(sw.center().x, sw.center().y)), 2.0, Color32::from_gray(150));
    painter.rect_filled(sw, 2.0, color32(b.color));
    painter.rect_stroke(sw, 2.0, Stroke::new(1.0, if on { Color32::WHITE } else { t.text_faint }), StrokeKind::Outside);
    painter.galley(pos2(chip.min.x + 26.0, chip.center().y - galley.size().y / 2.0), galley, t.text);
    let id = b.id;
    app.auto.add(&format!("timeline.framing.bar.{id}"), chip, &b.name);
    let sw_resp = ui.interact(sw, egui::Id::unique(("framing-swatch", b.id)), Sense::click());
    app.auto.add(&format!("timeline.framing.bar.{id}.color"), sw, "Framing Bar Colour");
    egui::Popup::menu(&sw_resp).show(|ui| {
        ui.set_min_width(220.0);
        let mut c = color32(b.color);
        if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::OnlyBlend) {
            let [r, g, bl, a] = c.to_srgba_unmultiplied();
            actions.push(("framing.setBar".into(), json!({"bar": id, "color": [r, g, bl, a]})));
        }
    });
    if resp.clicked() && !sw_resp.contains_pointer() {
        actions.push(("framing.setBar".into(), json!({"bar": id, "enabled": !b.enabled})));
    }
    resp.context_menu(|ui| {
        ui.set_min_width(200.0);
        let state_id = egui::Id::unique(("framing-ratio-text", id));
        let mut text: String = ui.data_mut(|d| d.get_temp::<String>(state_id)).unwrap_or_else(|| format!("{}", b.ratio));
        ui.horizontal(|ui| {
            ui.label(tl!("Ratio"));
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(70.0));
            app.auto.add(&format!("timeline.framing.bar.{id}.ratio"), r.rect, "Framing Bar Ratio");
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                actions.push(("framing.setBar".into(), json!({"bar": id, "ratio": text.clone()})));
                ui.close();
            }
        });
        ui.data_mut(|d| d.insert_temp(state_id, text));
        ui.separator();
        let rm = ui.button(tl!("Remove"));
        app.auto.add(&format!("timeline.framing.bar.{id}.remove"), rm.rect, "Remove Framing Bar");
        if rm.clicked() {
            actions.push(("framing.removeBar".into(), json!({"bar": id})));
            ui.close();
        }
    });
}

fn add_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, painter: &egui::Painter, t: &Tokens, rect: Rect, actions: &mut Vec<(String, Value)>) {
    let resp = ui.interact(rect, egui::Id::unique("framing-add"), Sense::click());
    painter.rect_filled(rect, 4.0, if resp.hovered() { t.hover } else { t.tl_bg });
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
    painter.text(rect.center(), Align2::CENTER_CENTER, "+", Tokens::semibold(13.0), t.text);
    app.auto.add("timeline.framing.add", rect, "Add Framing Bar");
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(150.0);
        for (name, _) in filmcraft_project::framing::PRESETS {
            let r = ui.button(*name);
            app.auto.add(&format!("timeline.framing.add.{name}"), r.rect, name);
            if r.clicked() {
                actions.push(("framing.addBar".into(), json!({"preset": name})));
                ui.close();
            }
        }
        ui.separator();
        let state_id = egui::Id::unique("framing-add-text");
        let mut text: String = ui.data_mut(|d| d.get_temp::<String>(state_id)).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(tl!("Custom"));
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(70.0).hint_text("2.35"));
            app.auto.add("timeline.framing.add.custom", r.rect, "Custom Framing Ratio");
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty() {
                actions.push(("framing.addBar".into(), json!({"ratio": text.trim()})));
                text.clear();
                ui.close();
            }
        });
        ui.data_mut(|d| d.insert_temp(state_id, text));
    });
}

fn timecode_button(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    t: &Tokens,
    f: &Framing,
    rect: Rect,
    actions: &mut Vec<(String, Value)>,
) {
    let tc = &f.timecode;
    let resp = ui.interact(rect, egui::Id::unique("framing-tc"), Sense::click());
    painter.rect_filled(rect, 4.0, if tc.enabled { t.field_bg } else { t.tl_bg });
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0, if tc.enabled { BADGE } else { t.separator }), StrokeKind::Inside);
    if resp.hovered() {
        painter.rect_filled(rect, 4.0, t.hover);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, "TC", Tokens::semibold(10.5), if tc.enabled { Color32::WHITE } else { t.text_dim });
    app.auto.add("timeline.framing.timecode", rect, "Framing Timecode");
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(230.0);
        let mut on = tc.enabled;
        let r = ui.checkbox(&mut on, tl!("Show the timeline timecode"));
        app.auto.add("timeline.framing.timecode.enabled", r.rect, "Show Timeline Timecode");
        if r.changed() {
            actions.push(("framing.setTimecode".into(), json!({"enabled": on})));
        }
        ui.separator();
        ui.label(tl!("Position"));
        egui::Grid::new("framing-tc-pos").show(ui, |ui| {
            for (row, tops) in [(true, ["topLeft", "topCenter", "topRight"]), (false, ["bottomLeft", "bottomCenter", "bottomRight"])] {
                for name in tops {
                    let here = tc.position.name() == name;
                    let label = if row { name.trim_start_matches("top") } else { name.trim_start_matches("bottom") };
                    let r = ui.selectable_label(here, format!("{} {}", if row { "▀" } else { "▄" }, label));
                    app.auto.add(&format!("timeline.framing.timecode.{name}"), r.rect, name);
                    if r.clicked() {
                        actions.push(("framing.setTimecode".into(), json!({"position": name})));
                    }
                }
                ui.end_row();
            }
        });
        let mut inside = tc.inside_bars;
        let r = ui.checkbox(&mut inside, tl!("Centre it in the bar when there is one"));
        app.auto.add("timeline.framing.timecode.insideBars", r.rect, "Timecode Inside Bars");
        if r.changed() {
            actions.push(("framing.setTimecode".into(), json!({"insideBars": inside})));
        }
        let mut bg = tc.background;
        let r = ui.checkbox(&mut bg, tl!("Dark box behind it"));
        app.auto.add("timeline.framing.timecode.background", r.rect, "Timecode Background");
        if r.changed() {
            actions.push(("framing.setTimecode".into(), json!({"background": bg})));
        }
        let mut size = tc.size;
        ui.horizontal(|ui| {
            ui.label(tl!("Size"));
            let r = ui.add(egui::DragValue::new(&mut size).range(6.0..=300.0).speed(0.5));
            app.auto.add("timeline.framing.timecode.size", r.rect, "Timecode Size");
            if r.changed() {
                actions.push(("framing.setTimecode".into(), json!({"size": size})));
            }
        });
        let mut c = color32(tc.color);
        ui.horizontal(|ui| {
            ui.label(tl!("Colour"));
            let r = egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend);
            app.auto.add("timeline.framing.timecode.color", r.rect, "Timecode Colour");
            if r.changed() {
                let [r8, g8, b8, a8] = c.to_srgba_unmultiplied();
                actions.push(("framing.setTimecode".into(), json!({"color": [r8, g8, b8, a8]})));
            }
        });
    });
}
