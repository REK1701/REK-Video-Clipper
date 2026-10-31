//! Legacy Title Designer: a Premiere-style title window (not Essential Graphics). A title is a
//! graphic clip on the timeline whose layers are text and shapes; this window is a front end for
//! it: tools down the left, the picture with on-canvas editing in the middle, Title Properties
//! on the right (transform, text, fill, strokes, shadow, background), the Title Type (still /
//! roll / crawl), Title Templates and a row of Title Styles along the bottom.
//!
//! Everything is a `graphics.*` command, so every edit is undoable and the clip is an ordinary
//! graphic clip that the rest of the editor understands. Automation ids: `titler.*`.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_project::graphic::{self, layer_indices};
use filmcraft_project::{ClipId, EffectInstance, ParamValue};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::graphics::{color32, pv, selected_graphic};
use crate::panels::rek::{Kind, pill};
use crate::state::Tool;
use crate::theme::Tokens;

/// State of the window (lives in `RekUi::titler`).
#[derive(Default)]
pub struct TitlerUi {
    pub open: bool,
    /// Hide the safe-title / safe-action margins.
    safe_off: bool,
    /// The name typed for saving the title to the project, and the clip it belongs to.
    name: String,
    name_for: Option<u64>,
    /// The title the object list was last pointed at: a title opened with nothing picked in it gets its front text picked once.
    picked_for: Option<u64>,
    /// The project as the designer draws it (the open title as authored), kept for the revision and title it was made for.
    authored: Option<(u64, u64, std::sync::Arc<filmcraft_project::Project>)>,
}

pub fn open(app: &mut FilmcraftApp) {
    if app.session.active_sequence().is_none() {
        // no sequence yet: start one from the clip open in the Source monitor
        let Some(item) = app.session.state.source_item else {
            app.ui.status = "Open a video first (Import, then double-click it): titles are made on top of a sequence.".into();
            return;
        };
        if let Err(e) = app.session.execute("file.newSequenceFromClip", json!({"items": [item.0]})) {
            app.ui.status = e.to_string();
            return;
        }
    }
    app.ui.mode = crate::state::Mode::Edit;
    if selected_graphic(app).is_none_or(|(_, it)| !it.range().contains(app.session.playhead()))
        && let Err(e) = apply_template(app, Template::Centered)
    {
        app.ui.status = e;
        return;
    }
    app.rek.titler.picked_for = None;
    app.rek.titler.open = true;
}

/// Open the designer on the title `clip` (a double-click on it in the Timeline): the clip is picked, the playhead goes into
/// it when it is elsewhere so the picture shows it, and its front text is the object being edited.
pub fn open_for_clip(app: &mut FilmcraftApp, clip: ClipId) {
    let Some(start_end) = app.session.active_sequence().and_then(|q| q.find_item(clip)).map(|(_, it)| (it.start, it.end())) else { return };
    if let Err(e) = app.session.execute("timeline.select", json!({"clips": [clip.0]})) {
        app.ui.status = e.to_string();
        return;
    }
    let ph = app.session.playhead();
    if ph < start_end.0 || ph >= start_end.1 {
        app.session.set_playhead(start_end.0);
    }
    app.ui.mode = crate::state::Mode::Edit;
    app.rek.titler.picked_for = None;
    app.rek.titler.open = true;
}

// ---------------------------------------------------------------- templates and styles

#[derive(Clone, Copy, PartialEq)]
enum Template {
    Centered,
    LowerThird,
    Credits,
    Crawl,
}

const TEMPLATES: [(Template, &str); 4] =
    [(Template::Centered, "Centered title"), (Template::LowerThird, "Lower third"), (Template::Credits, "Credits roll"), (Template::Crawl, "News crawl")];

fn frame_size(app: &FilmcraftApp) -> (f64, f64) {
    app.session.active_sequence().map(|q| (q.settings.width as f64, q.settings.height as f64)).unwrap_or((1920.0, 1080.0))
}

fn run(app: &mut FilmcraftApp, cmd: &str, p: Value) -> Result<Value, String> {
    app.session.execute(cmd, p).map_err(|e| e.to_string())
}

/// Make a new title from a template at the playhead; its clip is selected.
fn apply_template(app: &mut FilmcraftApp, t: Template) -> Result<(), String> {
    let (w, h) = frame_size(app);
    let dur = 5.0;
    let first = |app: &mut FilmcraftApp, text: &str, size: f64, pos: [f64; 2], align: &str, props: Value| -> Result<u64, String> {
        let r = run(app, "graphics.newText", json!({"text": text, "size": size, "seconds": dur, "position": pos}))?;
        let clip = r["clip"].as_u64().ok_or("the title was not created")?;
        let mut p = props;
        p["align"] = json!(align);
        run(app, "graphics.set", json!({"clip": clip, "layer": r["layer"], "props": p}))?;
        Ok(clip)
    };
    match t {
        Template::Centered => {
            first(
                app,
                "Your Title",
                h / 8.0,
                [w / 2.0, h / 2.0 + h / 22.0],
                "center",
                json!({"font_style": "Bold", "shadow": true, "shadow_distance": h / 100.0, "shadow_blur": h / 40.0}),
            )?;
        }
        Template::LowerThird => {
            let bar =
                run(app, "graphics.newShape", json!({"shape": "rectangle", "position": [w * 0.30, h * 0.80], "size": [w * 0.52, h * 0.17], "seconds": dur}))?;
            let clip = bar["clip"].as_u64().ok_or("the title was not created")?;
            run(app, "graphics.set", json!({"clip": clip, "layer": bar["layer"], "props": {"fill_color": "#0a0d1a", "opacity": 85}}))?;
            let a = run(app, "graphics.newText", json!({"clip": clip, "text": "Name Here", "size": h / 14.0, "position": [w * 0.06, h * 0.795]}))?;
            run(app, "graphics.set", json!({"clip": clip, "layer": a["layer"], "props": {"font_style": "Bold", "fill_color": "#ffffff"}}))?;
            let b = run(app, "graphics.newText", json!({"clip": clip, "text": "Title or place", "size": h / 24.0, "position": [w * 0.06, h * 0.87]}))?;
            run(app, "graphics.set", json!({"clip": clip, "layer": b["layer"], "props": {"fill_color": "#34d8c4"}}))?;
        }
        Template::Credits => {
            let lines = "Directed by\nYour Name\n\nProduced by\nYour Name\n\nThank you for watching";
            let clip = first(app, lines, h / 16.0, [w / 2.0, h * 0.2], "center", json!({"leading": h / 60.0}))?;
            run(app, "graphics.setRoll", json!({"clip": clip, "mode": "roll", "startOffScreen": true, "endOffScreen": true}))?;
        }
        Template::Crawl => {
            let bar = run(app, "graphics.newShape", json!({"shape": "rectangle", "position": [w / 2.0, h * 0.93], "size": [w, h * 0.10], "seconds": dur}))?;
            let clip = bar["clip"].as_u64().ok_or("the title was not created")?;
            run(app, "graphics.set", json!({"clip": clip, "layer": bar["layer"], "props": {"fill_color": "#1c7d72", "opacity": 90}}))?;
            run(
                app,
                "graphics.newText",
                json!({"clip": clip, "text": "Breaking news: type your headline here and it will scroll across the screen", "size": h / 24.0, "position": [w * 0.02, h * 0.945]}),
            )?;
            run(app, "graphics.setRoll", json!({"clip": clip, "mode": "crawlLeft", "startOffScreen": true, "endOffScreen": true}))?;
        }
    }
    Ok(())
}

/// A Title Style: the look of a text layer.
struct Style {
    name: &'static str,
    fill: &'static str,
    props: fn() -> Value,
}

const STYLES: [Style; 8] = [
    Style {
        name: "Plain white",
        fill: "#ffffff",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#ffffff", "stroke": false, "shadow": false, "background": false}),
    },
    Style {
        name: "Bold yellow",
        fill: "#ffd23f",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#ffd23f", "font_style": "Bold", "stroke": false, "shadow": true, "shadow_color": "#000000", "shadow_distance": 8, "shadow_blur": 12}),
    },
    Style {
        name: "Black outline",
        fill: "#ffffff",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#ffffff", "font_style": "Bold", "stroke": true, "stroke_color": "#000000", "stroke_width": 6, "stroke_type": 0, "shadow": false}),
    },
    Style {
        name: "Drop shadow",
        fill: "#e6e9f7",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#e6e9f7", "stroke": false, "shadow": true, "shadow_color": "#000000", "shadow_opacity": 80, "shadow_distance": 14, "shadow_angle": 135, "shadow_blur": 20}),
    },
    Style {
        name: "Neon teal",
        fill: "#34d8c4",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#34d8c4", "font_style": "Bold", "stroke": true, "stroke_color": "#1c7d72", "stroke_width": 3, "shadow": true, "shadow_color": "#34d8c4", "shadow_distance": 0, "shadow_blur": 60, "shadow_opacity": 90}),
    },
    Style {
        name: "Gold gradient",
        fill: "#e3a72f",
        props: || json!({"fill": true, "fill_kind": 1, "gradient_start": "#ffe27a", "gradient_end": "#b8741a", "gradient_angle": 0, "font_style": "Bold", "stroke": true, "stroke_color": "#5a3a08", "stroke_width": 3, "shadow": true, "shadow_color": "#000000", "shadow_distance": 8, "shadow_blur": 10}),
    },
    Style {
        name: "Label bar",
        fill: "#ffffff",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#ffffff", "background": true, "background_color": "#0a0d1a", "background_opacity": 85, "background_size": 16, "background_radius": 10, "shadow": false}),
    },
    Style {
        name: "Rose alert",
        fill: "#e2495c",
        props: || json!({"fill": true, "fill_kind": 0, "fill_color": "#e2495c", "font_style": "Bold", "stroke": true, "stroke_color": "#ffffff", "stroke_width": 4, "shadow": false}),
    },
];

// ---------------------------------------------------------------- the window

pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.rek.titler.open {
        return;
    }
    floating(app, ctx);
}

/// The designer is a free-floating window of its own, which can go to another screen. Where the
/// platform cannot make one, egui shows it as an ordinary window inside the main one.
fn floating(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let builder = egui::ViewportBuilder::default().with_title("Legacy Title Designer").with_inner_size([1180.0, 740.0]).with_min_inner_size([900.0, 560.0]);
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("rek-titler-window"), builder, |ctx, class| {
        if class == egui::ViewportClass::EmbeddedWindow {
            let mut open = true;
            egui::Window::new("Legacy Title Designer")
                .id(egui::Id::unique("rek-titler"))
                .open(&mut open)
                .default_size([1180.0, 740.0])
                .resizable(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    body(app, ui);
                });
            if !open {
                app.rek.titler.open = false;
            }
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(app.tokens.panel_bg).inner_margin(egui::Margin::same(10))).show(ctx, |ui| {
            body(app, ui);
        });
        if ctx.input(|i| i.viewport().close_requested()) {
            app.rek.titler.open = false;
        }
    });
}

fn body(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let t = app.tokens;
    let full = ui.available_rect_before_wrap();
    // a press on an empty spot must not drag the window (only its title bar does): the widgets
    // below sit on top of this and still get their own clicks and drags
    ui.allocate_rect(full, Sense::click_and_drag());
    let top = Rect::from_min_size(full.min, vec2(full.width(), 34.0));
    let tools = Rect::from_min_max(pos2(full.min.x, top.max.y + 6.0), pos2(full.min.x + 64.0, full.max.y - 108.0));
    let props = Rect::from_min_max(pos2(full.max.x - 320.0, top.max.y + 6.0), pos2(full.max.x, full.max.y - 108.0));
    let canvas = Rect::from_min_max(pos2(tools.max.x + 8.0, top.max.y + 6.0), pos2(props.min.x - 8.0, full.max.y - 108.0));
    let styles = Rect::from_min_max(pos2(full.min.x, canvas.max.y + 8.0), full.max);
    let sel = selected_graphic(app);
    let mut actions: Vec<(String, Value)> = Vec::new();
    let mut template: Option<Template> = None;

    // A title opened with nothing picked in it (a saved project, a double-click) starts on its front text, so the Text field
    // shows it. Once per title: clicking an empty spot in the picture still leaves nothing picked.
    if let Some((clip, it)) = &sel
        && app.rek.titler.picked_for != Some(clip.0)
    {
        app.rek.titler.picked_for = Some(clip.0);
        let idx = layer_indices(&it.effects);
        if !app.session.state.graphic_layers.first().is_some_and(|l| *l < idx.len())
            && let Some(l) = idx.iter().rposition(|&ei| it.effects[ei].effect == graphic::TEXT_LAYER).or(idx.len().checked_sub(1))
        {
            actions.push(("graphics.selectLayer".into(), json!({"clip": clip.0, "layers": [l]})));
        }
    }

    // ---- top bar: title type, templates
    let mut x = top.min.x;
    let mode = sel.as_ref().and_then(|(_, it)| it.graphic.as_ref().map(|g| g.roll.mode)).unwrap_or_default();
    ui.painter().text(pos2(x, top.center().y), Align2::LEFT_CENTER, "Title type", Tokens::semibold(12.0), t.text_dim);
    x += 76.0;
    for (id, label, m, name) in [
        ("titler.type.still", "Still", filmcraft_project::graphic_design::RollMode::Off, "off"),
        ("titler.type.roll", "Roll", filmcraft_project::graphic_design::RollMode::Roll, "roll"),
        ("titler.type.crawlLeft", "Crawl left", filmcraft_project::graphic_design::RollMode::CrawlLeft, "crawlLeft"),
        ("titler.type.crawlRight", "Crawl right", filmcraft_project::graphic_design::RollMode::CrawlRight, "crawlRight"),
    ] {
        let w = 20.0 + label.len() as f32 * 7.0;
        let r = Rect::from_min_size(pos2(x, top.min.y + 3.0), vec2(w, 28.0));
        let on = mode == m;
        let resp = ui.interact(r, egui::Id::unique(id), Sense::click());
        ui.painter().rect_filled(
            r,
            14.0,
            if on {
                t.go_fill
            } else if resp.hovered() {
                t.btn_fill_hover
            } else {
                t.btn_fill
            },
        );
        ui.painter().text(r.center(), Align2::CENTER_CENTER, label, Tokens::semibold(12.0), t.btn_text);
        app.auto.add(id, r, label);
        if resp.clicked()
            && let Some((clip, _)) = &sel
        {
            let moving = m != filmcraft_project::graphic_design::RollMode::Off;
            actions.push(("graphics.setRoll".into(), json!({"clip": clip.0, "mode": name, "startOffScreen": moving, "endOffScreen": moving})));
        }
        x += w + 6.0;
    }
    x += 14.0;
    ui.painter().text(pos2(x, top.center().y), Align2::LEFT_CENTER, "New from template", Tokens::semibold(12.0), t.text_dim);
    x += 130.0;
    for (tp, name) in TEMPLATES {
        let w = 20.0 + name.len() as f32 * 6.6;
        let r = Rect::from_min_size(pos2(x, top.min.y + 3.0), vec2(w, 28.0));
        let resp = ui.interact(r, egui::Id::unique(("titler-tpl", name)), Sense::click());
        ui.painter().rect_filled(r, 14.0, if resp.hovered() { t.btn_fill_hover } else { t.btn_fill });
        ui.painter().text(r.center(), Align2::CENTER_CENTER, name, Tokens::semibold(12.0), t.btn_text);
        app.auto.add(&format!("titler.template.{name}"), r, name);
        if resp.clicked() {
            template = Some(tp);
        }
        x += w + 6.0;
    }

    // ---- tools
    let mut ty = tools.min.y;
    for (id, label, tool) in [
        ("titler.tool.select", "Select", Tool::Selection),
        ("titler.tool.text", "Text", Tool::Type),
        ("titler.tool.vtext", "Vertical", Tool::VerticalType),
        ("titler.tool.rect", "Rectangle", Tool::Rectangle),
        ("titler.tool.ellipse", "Ellipse", Tool::Ellipse),
        ("titler.tool.pen", "Pen", Tool::Pen),
    ] {
        let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
        let resp = ui.interact(r, egui::Id::unique(id), Sense::click());
        let on = app.ui.tool == tool;
        ui.painter().rect_filled(
            r,
            14.0,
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
        if resp.clicked() {
            app.ui.tool = tool;
        }
        ty += 34.0;
    }
    ty += 8.0;
    let safe_label = if app.rek.titler.safe_off { "Safe: off" } else { "Safe: on" };
    let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
    if pill_at(ui, app, r, "titler.safe", safe_label, false) {
        app.rek.titler.safe_off = !app.rek.titler.safe_off;
    }
    ty += 34.0;
    if let Some((clip, _)) = &sel {
        let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
        if pill_at(ui, app, r, "titler.addText", "+ Text", false) {
            actions.push(("graphics.newText".into(), json!({"clip": clip.0, "text": "New text", "size": frame_size(app).1 / 12.0})));
        }
        ty += 34.0;
        let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
        if pill_at(ui, app, r, "titler.addBox", "+ Box", false) {
            actions.push(("graphics.newShape".into(), json!({"clip": clip.0, "shape": "rectangle"})));
        }
    }

    // ---- canvas
    let frame = app.session.active_sequence().map(|q| (q.settings.width, q.settings.height)).unwrap_or((1920, 1080));
    let pic = crate::panels::monitor::fit(canvas.shrink(4.0), frame.0 as f32, frame.1 as f32);
    ui.painter().rect_filled(canvas, 12.0, t.monitor_bg);
    let picture = match &sel {
        Some((clip, _)) => designer_picture(app, ui.ctx(), *clip, pic.width()),
        None => None,
    }
    .or(app.program_pic.map(|(t, _)| t));
    if let Some(tex) = picture {
        ui.painter().image(tex, pic, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        ui.painter().rect_filled(pic, 0.0, t.panel_bg);
        ui.painter().text(pic.center(), Align2::CENTER_CENTER, "The Program monitor must be showing for the preview", Tokens::ui(12.0), t.text_dim);
    }
    if !app.rek.titler.safe_off {
        for (f, c) in [(0.9, Color32::from_rgba_unmultiplied(255, 255, 255, 90)), (0.8, Color32::from_rgba_unmultiplied(52, 216, 196, 140))] {
            ui.painter().rect_stroke(Rect::from_center_size(pic.center(), pic.size() * f), 0.0, Stroke::new(1.0, c), StrokeKind::Middle);
        }
    }
    app.gfx_authored = true;
    crate::panels::graphics::monitor_overlay(app, ui, pic, frame);
    app.gfx_authored = false;
    // A title on a track that is switched off (or turned off as a clip) is drawn here to be edited, but is not in the film:
    // say so, with the way to bring it back.
    if let Some((clip, it)) = &sel {
        let off_track = app
            .session
            .active_sequence()
            .and_then(|q| q.video_tracks.iter().find(|tr| tr.items.iter().any(|i| i.id == *clip)))
            .filter(|tr| !tr.enabled)
            .map(|tr| (tr.id, tr.name.clone()));
        let why = match (&off_track, it.enabled) {
            (Some((_, name)), _) => Some(format!("Not in the film: its track ({name}) is switched off. Shown here for editing.")),
            (None, false) => Some("Not in the film: its clip is disabled. Shown here for editing.".to_string()),
            _ => None,
        };
        if let Some(why) = why {
            let bar = Rect::from_min_size(pic.min + vec2(8.0, 8.0), vec2((pic.width() - 16.0).max(0.0), 32.0));
            ui.painter().rect_filled(bar, 8.0, t.panel_bg);
            ui.painter().rect_stroke(bar, 8.0, Stroke::new(1.0, t.danger), StrokeKind::Inside);
            ui.painter().text(pos2(bar.min.x + 10.0, bar.center().y), Align2::LEFT_CENTER, &why, Tokens::ui(12.0), t.text);
            let button = Rect::from_min_size(pos2(bar.max.x - 130.0, bar.min.y + 2.0), vec2(124.0, 28.0));
            if pill_at(ui, app, button, "titler.showTitle", "Turn it on", true) {
                match off_track {
                    Some((track, _)) => actions.push(("timeline.setTrack".into(), json!({"track": track.0, "enabled": true}))),
                    None => actions.push(("clip.enable".into(), json!({"clips": [clip.0]}))),
                }
            }
        }
    }
    ui.painter().rect_stroke(pic.expand(2.0), 4.0, Stroke::new(2.0, t.btn_fill), StrokeKind::Outside);

    // ---- properties
    let mut pui = ui.new_child(egui::UiBuilder::new().max_rect(props).id_salt("titler-props"));
    pui.set_clip_rect(props);
    pui.painter().rect_filled(props, 12.0, t.panel_bg);
    pui.painter().rect_stroke(props, 12.0, Stroke::new(1.0, t.panel_line), StrokeKind::Inside);
    match &sel {
        Some((clip, it)) => properties(app, &mut pui, props.shrink(8.0), *clip, it, &mut actions),
        None => {
            pui.painter().text(props.center(), Align2::CENTER_CENTER, "Select a title on the timeline", Tokens::ui(12.0), t.text_dim);
        }
    }

    // ---- styles
    ui.painter().text(
        pos2(styles.min.x, styles.min.y + 4.0),
        Align2::LEFT_TOP,
        "Title styles (applied to the selected text)",
        Tokens::semibold(12.0),
        t.text_dim,
    );
    let mut sx = styles.min.x;
    let sy = styles.min.y + 24.0;
    for (i, st) in STYLES.iter().enumerate() {
        let r = Rect::from_min_size(pos2(sx, sy), vec2(92.0, 68.0));
        let resp = ui.interact(r, egui::Id::unique(("titler-style", i)), Sense::click());
        ui.painter().rect_filled(r, 10.0, t.field_bg);
        ui.painter().rect_stroke(r, 10.0, Stroke::new(1.0, if resp.hovered() { t.go_fill } else { t.panel_line }), StrokeKind::Inside);
        let fill = filmcraft_color::parse_hex(st.fill).map(color32).unwrap_or(Color32::WHITE);
        ui.painter().text(pos2(r.center().x, r.min.y + 26.0), Align2::CENTER_CENTER, "Aa", Tokens::semibold(24.0), fill);
        ui.painter().text(pos2(r.center().x, r.max.y - 12.0), Align2::CENTER_CENTER, st.name, Tokens::ui(10.5), t.text_dim);
        app.auto.add(&format!("titler.style.{}", st.name), r, st.name);
        if resp.clicked()
            && let Some((clip, it)) = &sel
            && let Some(l) = app.session.state.graphic_layers.first().copied().filter(|l| *l < layer_indices(&it.effects).len())
        {
            actions.push(("graphics.set".into(), json!({"clip": clip.0, "layer": l, "props": (st.props)()})));
        }
        sx += 100.0;
    }

    // ---- save to the project panel
    let save_area = Rect::from_min_size(pos2(full.max.x - 420.0, styles.min.y + 24.0), vec2(420.0, 68.0));
    if let Some((clip, it)) = &sel {
        if app.rek.titler.name_for != Some(clip.0) {
            app.rek.titler.name_for = Some(clip.0);
            app.rek.titler.name = it.name.clone();
        }
        let saved = app.session.project.source_graphics.contains_key(&it.item);
        ui.painter().text(
            pos2(save_area.min.x, save_area.min.y + 4.0),
            Align2::LEFT_CENTER,
            if saved { "Saved in the project panel" } else { "Title name" },
            Tokens::semibold(12.0),
            t.text_dim,
        );
        let name_r = Rect::from_min_size(pos2(save_area.min.x, save_area.min.y + 16.0), vec2(250.0, 24.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(name_r));
        let resp = c.add_sized(name_r.size(), egui::TextEdit::singleline(&mut app.rek.titler.name));
        app.auto.add("titler.name", name_r, "Title name");
        let go_r = Rect::from_min_size(pos2(name_r.max.x + 8.0, name_r.min.y - 2.0), vec2(150.0, 28.0));
        let label = if saved { "Rename" } else { "Save to project" };
        let name = app.rek.titler.name.trim().to_string();
        if (pill_at(ui, app, go_r, "titler.save", label, true) || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))) && !name.is_empty() {
            let mut item = it.item.0;
            if !saved {
                match app.session.execute("graphics.upgradeToSourceGraphic", json!({"clip": clip.0})) {
                    Ok(r) => item = r["item"].as_u64().unwrap_or(item),
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
            match app.session.execute("clip.rename", json!({"item": item, "name": name})) {
                Ok(_) => app.ui.status = format!("Title \"{name}\" is in the project panel. Drag it onto the timeline to reuse it."),
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    }

    // ---- act
    for (cmd, p) in actions {
        if let Err(e) = app.session.execute(&cmd, p) {
            app.ui.status = e.to_string();
        }
    }
    if let Some(tp) = template
        && let Err(e) = apply_template(app, tp)
    {
        app.ui.status = e;
    }
}

fn pill_at(ui: &mut egui::Ui, app: &mut FilmcraftApp, r: Rect, id: &str, label: &str, go: bool) -> bool {
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
    let resp = pill(&mut c, &app.tokens.clone(), label, if go { Kind::Go } else { Kind::Normal }, true);
    // (the button is as wide as its label, not the room given to it)
    app.auto.add(id, resp.rect, label);
    resp.clicked()
}

// ---------------------------------------------------------------- Title Properties

struct Cx<'a> {
    clip: ClipId,
    layer: usize,
    e: &'a EffectInstance,
    mt: Tick,
    t: Tokens,
    actions: &'a mut Vec<(String, Value)>,
}

impl Cx<'_> {
    fn f(&self, id: &str) -> f64 {
        match pv(self.e, id, self.mt) {
            ParamValue::Float(v) => v,
            _ => 0.0,
        }
    }
    fn b(&self, id: &str) -> bool {
        matches!(pv(self.e, id, self.mt), ParamValue::Bool(true))
    }
    fn c(&self, id: &str) -> [f32; 4] {
        match pv(self.e, id, self.mt) {
            ParamValue::Color(c) => c,
            _ => [1.0; 4],
        }
    }
    fn n(&self, id: &str) -> u32 {
        match pv(self.e, id, self.mt) {
            ParamValue::Choice(c) => c,
            _ => 0,
        }
    }
    fn s(&self, id: &str) -> String {
        match pv(self.e, id, self.mt) {
            ParamValue::Text(s) => s,
            _ => String::new(),
        }
    }
    fn set(&mut self, id: &str, v: Value, merge: bool) {
        self.actions.push(("graphics.set".into(), json!({"clip": self.clip.0, "layer": self.layer, "props": {id: v}, "merge": merge})));
    }
    fn num(&mut self, ui: &mut egui::Ui, label: &str, id: &str, speed: f64, range: std::ops::RangeInclusive<f64>) {
        let mut v = self.f(id);
        ui.horizontal(|ui| {
            ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new(label).color(self.t.text_dim).size(12.0)));
            if ui.add(egui::DragValue::new(&mut v).speed(speed).range(range)).changed() {
                self.set(id, json!(v), true);
            }
        });
    }
    fn check(&mut self, ui: &mut egui::Ui, label: &str, id: &str) {
        let mut v = self.b(id);
        if ui.checkbox(&mut v, label).changed() {
            self.set(id, json!(v), false);
        }
    }
    fn color(&mut self, ui: &mut egui::Ui, label: &str, id: &str) {
        let c = self.c(id);
        let mut px = [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8, (c[3] * 255.0).round() as u8];
        ui.horizontal(|ui| {
            ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new(label).color(self.t.text_dim).size(12.0)));
            if ui.color_edit_button_srgba_unmultiplied(&mut px).changed() {
                self.set(id, json!([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0, px[3] as f32 / 255.0]), true);
            }
        });
    }
    fn choice(&mut self, ui: &mut egui::Ui, label: &str, id: &str, opts: &[&str]) {
        let cur = self.n(id) as usize;
        ui.horizontal(|ui| {
            ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new(label).color(self.t.text_dim).size(12.0)));
            craft_ui::ComboBox::from_id_salt(("titler-choice", id)).selected_text(opts.get(cur).copied().unwrap_or("")).show_ui(ui, |ui| {
                for (i, o) in opts.iter().enumerate() {
                    if ui.selectable_label(i == cur, *o).clicked() {
                        self.set(id, json!(i), false);
                    }
                }
            });
        });
    }
}

fn properties(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, clip: ClipId, it: &filmcraft_project::TrackItem, actions: &mut Vec<(String, Value)>) {
    let t = app.tokens;
    let ph = app.session.playhead();
    let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
    let idx = layer_indices(&it.effects);
    let sel = app.session.state.graphic_layers.first().copied().filter(|l| *l < idx.len());
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("titler-props-in"));
    bui.set_clip_rect(rect);
    egui::ScrollArea::vertical().id_salt("titler-props-scroll").auto_shrink([false, false]).show(&mut bui, |ui| {
        ui.set_width(rect.width() - 14.0);
        ui.label(egui::RichText::new("Title properties").strong().color(t.text));
        ui.add_space(4.0);
        // the objects of the title, front first
        for (li, &ei) in idx.iter().enumerate().rev() {
            let e = &it.effects[ei];
            let on = sel == Some(li);
            let name = graphic::layer_display_name(e, li);
            let kind = if e.effect == graphic::TEXT_LAYER { "T" } else { "[]" };
            let label = format!("{kind}  {}", name.chars().take(28).collect::<String>());
            let r = ui.add_sized(
                [ui.available_width(), 24.0],
                egui::Button::new(egui::RichText::new(label).color(t.btn_text)).fill(if on { t.go_fill } else { t.btn_fill }).corner_radius(12.0),
            );
            app.auto.add(&format!("titler.object.{li}"), r.rect, &name);
            if r.clicked() {
                actions.push(("graphics.selectLayer".into(), json!({"clip": clip.0, "layers": [li]})));
            }
        }
        if let Some(l) = sel {
            let last = idx.len().saturating_sub(1);
            ui.add_space(2.0);
            ui.label(egui::RichText::new("Layer order (the list is front first) and centering").color(t.text_dim).size(11.5));
            // stacking order, then centring in the picture
            ui.horizontal_wrapped(|ui| {
                let mut small = |ui: &mut egui::Ui, id: &str, label: &str, tip: &str, on: bool| {
                    let b = ui
                        .add_enabled(on, egui::Button::new(egui::RichText::new(label).color(t.btn_text).size(12.0)).fill(t.btn_fill).corner_radius(12.0))
                        .on_hover_text(tip);
                    app.auto.add(&format!("titler.{id}"), b.rect, tip);
                    b.clicked()
                };
                for (id, label, tip, to, on) in [
                    ("front", "To front", "Move the layer to the front", "front", l < last),
                    ("forward", "Forward", "Move the layer one step forward", "forward", l < last),
                    ("backward", "Backward", "Move the layer one step back", "backward", l > 0),
                    ("back", "To back", "Move the layer to the back", "back", l > 0),
                ] {
                    if small(ui, id, label, tip, on) {
                        actions.push(("graphics.arrangeLayer".into(), json!({"clip": clip.0, "layer": l, "to": to})));
                    }
                }
                for (id, label, tip, how) in [
                    ("centerH", "Center left-right", "Center the object side to side in the picture", "hcenter"),
                    ("centerV", "Center up-down", "Center the object up and down in the picture", "vcenter"),
                ] {
                    if small(ui, id, label, tip, true) {
                        actions.push(("graphics.align".into(), json!({"clip": clip.0, "layers": [l], "align": how, "to": "frame"})));
                    }
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(egui::RichText::new("Delete object").color(t.btn_text)).fill(t.danger).corner_radius(12.0)).clicked() {
                    actions.push(("graphics.deleteLayer".into(), json!({"clip": clip.0, "layer": l})));
                }
            });
        }
        ui.add_space(6.0);
        let Some(l) = sel else {
            ui.label(egui::RichText::new("Click an object in the picture to edit it.").color(t.text_faint));
            return;
        };
        let e = &it.effects[idx[l]];
        let is_text = e.effect == graphic::TEXT_LAYER;
        let mut cx = Cx { clip, layer: l, e, mt, t, actions };
        egui::CollapsingHeader::new("Transform").default_open(true).show(ui, |ui| {
            let pos = match pv(e, "position", mt) {
                ParamValue::Vec2(v) => (v.x, v.y),
                _ => (0.0, 0.0),
            };
            let (mut x, mut y) = pos;
            ui.horizontal(|ui| {
                ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new("X / Y position").color(t.text_dim).size(12.0)));
                let a = ui.add(egui::DragValue::new(&mut x).speed(1.0)).changed();
                let b = ui.add(egui::DragValue::new(&mut y).speed(1.0)).changed();
                if a || b {
                    cx.set("position", json!([x, y]), true);
                }
            });
            cx.num(ui, "Scale", "scale", 0.5, 0.0..=1000.0);
            cx.num(ui, "Rotation", "rotation", 0.5, -3600.0..=3600.0);
            cx.num(ui, "Opacity", "opacity", 0.5, 0.0..=100.0);
        });
        if is_text {
            egui::CollapsingHeader::new("Text").default_open(true).show(ui, |ui| {
                let mut text = cx.s("text");
                ui.label(egui::RichText::new("Text (type here or double-click it in the picture)").color(t.text_dim).size(11.5));
                let field = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(2).desired_width(ui.available_width()));
                app.auto.add("titler.text", field.rect, &text);
                if field.changed() {
                    cx.actions.push(("graphics.setText".into(), json!({"clip": clip.0, "layer": l, "text": text, "merge": true})));
                }
                let mut family = cx.s("font");
                let families = filmcraft_text::families();
                let styles_of = |fam: &str| families.iter().find(|(f, _)| f == fam).map(|(_, s)| s.clone()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new("Font").color(t.text_dim).size(12.0)));
                    craft_ui::ComboBox::from_id_salt("titler-font").width(150.0).selected_text(family.clone()).show_ui(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for (f, _) in &families {
                                if ui.selectable_label(*f == family, f).clicked() {
                                    family = f.clone();
                                    cx.set("font", json!(f), false);
                                }
                            }
                        });
                    });
                });
                let cur_style = cx.s("font_style");
                ui.horizontal(|ui| {
                    ui.add_sized([104.0, 20.0], egui::Label::new(egui::RichText::new("Style").color(t.text_dim).size(12.0)));
                    craft_ui::ComboBox::from_id_salt("titler-fontstyle").width(150.0).selected_text(cur_style.clone()).show_ui(ui, |ui| {
                        for s in styles_of(&family) {
                            if ui.selectable_label(s == cur_style, &s).clicked() {
                                cx.set("font_style", json!(s), false);
                            }
                        }
                    });
                });
                cx.num(ui, "Size", "size", 0.5, 1.0..=2000.0);
                cx.num(ui, "Leading", "leading", 0.5, -500.0..=2000.0);
                cx.num(ui, "Tracking", "tracking", 1.0, -1000.0..=10_000.0);
                cx.choice(ui, "Alignment", "align", graphic::ALIGN_OPTS);
                cx.choice(ui, "Capitals", "caps", graphic::CAPS_OPTS);
            });
        }
        egui::CollapsingHeader::new("Fill").default_open(true).show(ui, |ui| {
            cx.check(ui, "Fill", "fill");
            cx.choice(ui, "Fill type", "fill_kind", graphic::FILL_KIND_OPTS);
            if cx.n("fill_kind") == 1 {
                cx.color(ui, "Gradient start", "gradient_start");
                cx.color(ui, "Gradient end", "gradient_end");
                cx.num(ui, "Angle", "gradient_angle", 0.5, -360.0..=360.0);
            } else {
                cx.color(ui, "Color", "fill_color");
            }
        });
        egui::CollapsingHeader::new("Strokes").default_open(false).show(ui, |ui| {
            for (k, name) in [("", "Outer stroke"), ("2", "Second stroke")] {
                cx.check(ui, name, &format!("stroke{k}"));
                if cx.b(&format!("stroke{k}")) {
                    cx.choice(ui, "Type", &format!("stroke{k}_type"), graphic::STROKE_OPTS);
                    cx.num(ui, "Size", &format!("stroke{k}_width"), 0.25, 0.0..=1000.0);
                    cx.color(ui, "Color", &format!("stroke{k}_color"));
                }
            }
        });
        egui::CollapsingHeader::new("Shadow").default_open(false).show(ui, |ui| {
            cx.check(ui, "Shadow", "shadow");
            if cx.b("shadow") {
                cx.color(ui, "Color", "shadow_color");
                cx.num(ui, "Opacity", "shadow_opacity", 0.5, 0.0..=100.0);
                cx.num(ui, "Angle", "shadow_angle", 0.5, -360.0..=360.0);
                cx.num(ui, "Distance", "shadow_distance", 0.25, 0.0..=1000.0);
                cx.num(ui, "Spread", "shadow_size", 0.25, 0.0..=1000.0);
                cx.num(ui, "Blur", "shadow_blur", 0.5, 0.0..=200.0);
            }
        });
        egui::CollapsingHeader::new("Background").default_open(false).show(ui, |ui| {
            cx.check(ui, "Background", "background");
            if cx.b("background") {
                cx.color(ui, "Color", "background_color");
                cx.num(ui, "Opacity", "background_opacity", 0.5, 0.0..=100.0);
                cx.num(ui, "Padding", "background_size", 0.25, 0.0..=1000.0);
                cx.num(ui, "Corner radius", "background_radius", 0.25, 0.0..=1000.0);
            }
        });
    });
}

/// The picture the designer edits on: the sequence at the playhead with the open title as authored (its clip on, at full
/// strength, with untouched Motion and Opacity and without the effects added to it). Moving or fading the title on the Timeline
/// changes where it sits in the film, never how it is laid out in here. `None` until the first frame is drawn.
fn designer_picture(app: &mut FilmcraftApp, ctx: &egui::Context, clip: ClipId, width: f32) -> Option<egui::TextureId> {
    let seq_id = app.session.state.active_sequence?;
    let rev = app.session.revision;
    let project = match &app.rek.titler.authored {
        Some((r, c, p)) if *r == rev && *c == clip.0 => p.clone(),
        _ => {
            let mut p = (*app.session.project).clone();
            let size = match p.item(p.sequence(seq_id)?.find_item(clip)?.1.item).map(|i| &i.kind) {
                Some(filmcraft_project::ItemKind::Graphic { width, height, .. }) => (*width, *height),
                _ => return None,
            };
            let q = p.sequence_mut(seq_id)?;
            let frame = (q.settings.width, q.settings.height);
            let (track, it) = q.find_item(clip).map(|(t, it)| (t, it.clone()))?;
            *q.find_item_mut(clip)?.1 = crate::panels::graphics::authored_clip(&it, frame, size);
            q.track_mut(track)?.enabled = true;
            let p = std::sync::Arc::new(p);
            app.rek.titler.authored = Some((rev, clip.0, p.clone()));
            p
        }
    };
    let q = project.sequence(seq_id)?;
    let rate = q.settings.frame_rate;
    let frame = rate.frame_at(app.session.playhead());
    let scale = crate::panels::monitor::quantize_scale((width * ctx.pixels_per_point() / q.settings.width.max(1) as f32).clamp(1.0 / 32.0, 1.0));
    // a key of its own: never the Program monitor's frame of the same time
    let key = crate::frames::FrameKey {
        target: crate::frames::Target::SequenceLive(seq_id),
        frame,
        size: (scale * 1000.0) as u32,
        revision: rev ^ 0x4000_0000_0000_0000 ^ (clip.0 << 20),
        draft: false,
    };
    app.frames.request(key, rate.tick_of(frame), scale, &project, 0);
    crate::panels::monitor::cpu_texture(app, ctx, "titler-picture", key, &[], crate::state::DisplayMode::Composite).0
}
