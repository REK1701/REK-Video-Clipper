//! Align, Center and Distribute: the three small button groups under the tools on the left of the Title Designer, as in
//! Premiere's Legacy Titler. Align lines the picked objects up with each other (one object: with the picture), Center puts
//! the picked objects in the middle of the picture, Distribute spaces three or more of them evenly. Every button is a
//! `graphics.align` or `graphics.distribute` command on the objects picked in the picture (Shift-click adds to them).

use egui::{Color32, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::ClipId;
use serde_json::{Value, json};

use crate::FilmcraftApp;

const SIZE: f32 = 28.0;
const GAP: f32 = 4.0;

/// What a button draws.
#[derive(Clone, Copy)]
enum Glyph {
    /// Two bars lined up on an edge or middle line: `(vertical axis, 0 start / 1 middle / 2 end)`.
    Align(bool, u8),
    /// A bar in the middle of a frame: vertically (a column) or horizontally.
    Center(bool),
    /// Three bars spread along an axis by their start / middle / end line, or with equal gaps (`3`).
    Distribute(bool, u8),
}

/// The buttons of the three groups, as `(automation id, tip, glyph, command, params)`, in rows of two.
fn buttons() -> [(&'static str, Vec<(&'static str, &'static str, Glyph, &'static str, Value)>); 3] {
    let align = |how: &str| json!({"align": how, "to": "selection"});
    let centre = |how: &str| json!({"align": how, "to": "frame"});
    let dist = |axis: &str, by: &str| json!({"axis": axis, "by": by});
    [
        (
            "Align",
            vec![
                ("align.left", "Align left edges", Glyph::Align(false, 0), "graphics.align", align("left")),
                ("align.top", "Align top edges", Glyph::Align(true, 0), "graphics.align", align("top")),
                ("align.hcenter", "Align horizontal centers", Glyph::Align(false, 1), "graphics.align", align("hcenter")),
                ("align.vcenter", "Align vertical centers", Glyph::Align(true, 1), "graphics.align", align("vcenter")),
                ("align.right", "Align right edges", Glyph::Align(false, 2), "graphics.align", align("right")),
                ("align.bottom", "Align bottom edges", Glyph::Align(true, 2), "graphics.align", align("bottom")),
            ],
        ),
        (
            "Center",
            vec![
                ("center.horizontal", "Center horizontally in the picture", Glyph::Center(false), "graphics.align", centre("hcenter")),
                ("center.vertical", "Center vertically in the picture", Glyph::Center(true), "graphics.align", centre("vcenter")),
            ],
        ),
        (
            "Distribute",
            vec![
                ("distribute.left", "Distribute left edges", Glyph::Distribute(false, 0), "graphics.distribute", dist("horizontal", "start")),
                ("distribute.top", "Distribute top edges", Glyph::Distribute(true, 0), "graphics.distribute", dist("vertical", "start")),
                ("distribute.hcenter", "Distribute horizontal centers", Glyph::Distribute(false, 1), "graphics.distribute", dist("horizontal", "center")),
                ("distribute.vcenter", "Distribute vertical centers", Glyph::Distribute(true, 1), "graphics.distribute", dist("vertical", "center")),
                ("distribute.right", "Distribute right edges", Glyph::Distribute(false, 2), "graphics.distribute", dist("horizontal", "end")),
                ("distribute.bottom", "Distribute bottom edges", Glyph::Distribute(true, 2), "graphics.distribute", dist("vertical", "end")),
                ("distribute.hspace", "Distribute with equal horizontal gaps", Glyph::Distribute(false, 3), "graphics.distribute", dist("horizontal", "space")),
                ("distribute.vspace", "Distribute with equal vertical gaps", Glyph::Distribute(true, 3), "graphics.distribute", dist("vertical", "space")),
            ],
        ),
    ]
}

/// Draw the groups from `origin` down, in the column `width` wide; commands go to `actions`.
pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, origin: egui::Pos2, width: f32, clip: Option<ClipId>, actions: &mut Vec<(String, Value)>) {
    let t = app.tokens;
    let picked = app.session.state.graphic_layers.len();
    let mut y = origin.y;
    for (title, group) in buttons() {
        let rows = group.len().div_ceil(2);
        ui.painter().text(pos2(origin.x + 2.0, y), egui::Align2::LEFT_TOP, title, crate::theme::Tokens::semibold(11.0), t.text_dim);
        y += 16.0;
        let left = origin.x + (width - (2.0 * SIZE + GAP)) / 2.0;
        for (n, (id, tip, glyph, cmd, params)) in group.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(left + (n % 2) as f32 * (SIZE + GAP), y + (n / 2) as f32 * (SIZE + GAP)), vec2(SIZE, SIZE));
            // Align needs an object (one lines up with the picture), Distribute three
            let need = if cmd == "graphics.distribute" { 3 } else { 1 };
            let enabled = clip.is_some() && picked >= need;
            let resp = ui.interact(r, egui::Id::unique(("titler-align", id)), if enabled { Sense::click() } else { Sense::hover() });
            let fill = if !enabled {
                t.field_bg
            } else if resp.hovered() {
                t.btn_fill_hover
            } else {
                t.btn_fill
            };
            ui.painter().rect_filled(r, 6.0, fill);
            glyph_paint(ui.painter(), r.shrink(6.0), glyph, if enabled { t.btn_text } else { t.text_faint });
            app.auto.add(&format!("titler.{id}"), r, tip);
            let resp = resp.on_hover_text(tip);
            if resp.clicked()
                && let Some(c) = clip
            {
                let mut p = params;
                p["clip"] = json!(c.0);
                actions.push((cmd.into(), p));
            }
        }
        y += rows as f32 * (SIZE + GAP) + 6.0;
    }
}

/// Draw `glyph` inside `r`.
fn glyph_paint(p: &egui::Painter, r: Rect, glyph: Glyph, color: Color32) {
    let line = Stroke::new(1.5, color);
    // work in a frame where the axis along which things line up is x; flip for the vertical kinds
    let pt = |vertical: bool, a: f32, b: f32| {
        if vertical { pos2(r.min.x + b * r.width(), r.min.y + a * r.height()) } else { pos2(r.min.x + a * r.width(), r.min.y + b * r.height()) }
    };
    let bar = |vertical: bool, a0: f32, a1: f32, b0: f32, b1: f32| {
        let (p0, p1) = (pt(vertical, a0, b0), pt(vertical, a1, b1));
        p.rect_filled(Rect::from_two_pos(p0, p1), 1.0, color);
    };
    match glyph {
        Glyph::Align(v, at) => {
            // the guide line and two bars of different lengths hanging off it
            let g = [0.0, 0.5, 1.0][usize::from(at.min(2))];
            p.line_segment([pt(v, g, 0.0), pt(v, g, 1.0)], line);
            let (len1, len2) = (0.75, 0.45);
            for (b0, b1, len) in [(0.1, 0.4, len1), (0.6, 0.9, len2)] {
                let (a0, a1) = match at {
                    0 => (g, g + len),
                    1 => (g - len / 2.0, g + len / 2.0),
                    _ => (g - len, g),
                };
                bar(v, a0.clamp(0.0, 1.0), a1.clamp(0.0, 1.0), b0, b1);
            }
        }
        Glyph::Center(v) => {
            p.rect_stroke(r, 2.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
            bar(v, 0.2, 0.8, 0.42, 0.58);
        }
        Glyph::Distribute(v, by) => {
            // three bars of different widths spread along the axis: by their start, middle or end, or with equal gaps
            let w = [0.22_f32, 0.12, 0.2];
            let gap = (1.0 - w.iter().sum::<f32>()) / 2.0;
            let mut at = 0.0;
            for (i, wi) in w.into_iter().enumerate() {
                let (a0, a1) = match by {
                    0 => (i as f32 * 0.39, i as f32 * 0.39 + wi),
                    1 => (0.11 + i as f32 * 0.39 - wi / 2.0, 0.11 + i as f32 * 0.39 + wi / 2.0),
                    2 => (0.22 + i as f32 * 0.39 - wi, 0.22 + i as f32 * 0.39),
                    _ => {
                        let a0 = at;
                        at += wi + gap;
                        (a0, a0 + wi)
                    }
                };
                bar(v, a0.clamp(0.0, 1.0), a1.clamp(0.0, 1.0), 0.1, 0.9);
            }
        }
    }
}
