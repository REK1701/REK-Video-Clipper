//! Legacy Title Designer: a Premiere-style title window (not Essential Graphics). A title is a
//! graphic clip on the timeline whose layers are text and shapes; this window is a front end for
//! it: tools down the left, the picture with on-canvas editing in the middle, Title Properties
//! on the right (transform, text, fill, strokes, shadow, background), the Title Type (still /
//! roll / crawl), Title Templates and a row of Title Styles along the bottom.
//!
//! Everything is a `graphics.*` command, so every edit is undoable and the clip is an ordinary
//! graphic clip that the rest of the editor understands. Automation ids: `titler.*`.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_project::ClipId;
use filmcraft_project::graphic::{self, layer_indices};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::graphics::{color32, selected_graphic};
use crate::panels::rek::{Kind, pill};
mod align;
mod props;
mod timebar;

use crate::state::Tool;
use crate::theme::Tokens;

/// State of the window (lives in `RekUi::titler`).
#[derive(Default)]
pub struct TitlerUi {
    pub open: bool,
    /// Hide the safe-title / safe-action margins.
    safe_off: bool,
    /// The tab of the properties panel.
    tab: props::Tab,
    /// What the Animate tab has picked.
    pick: props::MovePick,
    /// Playing the title: the window's clock at the title's start. `None`: standing still.
    playing: Option<f64>,
    /// The picture of the time the designer is at has been drawn (playing waits for it before moving on).
    frame_ready: bool,
    /// The name typed for saving the title to the project, and the clip it belongs to.
    name: String,
    name_for: Option<u64>,
    /// The title the object list was last pointed at: a title opened with nothing picked in it gets its front text picked once.
    picked_for: Option<u64>,
    /// The project as the designer draws it (the open title as authored), kept for the revision and title it was made for.
    authored: Option<(u64, u64, bool, std::sync::Arc<filmcraft_project::Project>)>,
    /// The eye on the picture: the Timeline's picture behind the title is hidden (the title alone, on the transparency grid).
    pub backdrop_hidden: bool,
    /// The designer is a window inside the main one (no OS window for it): the main window's shortcuts see its keys, so they
    /// are given to the designer first.
    pub(crate) embedded: bool,
    /// The title being designed lives in a private copy of the project, so nothing of it is on the open Timeline until it is
    /// saved to the Project panel and dragged there. `None`: the designer is editing a title clip of the open Timeline (a
    /// double-click on one there).
    scratch: Option<Scratch>,
    /// `app.session` is the private copy right now (see [`Scratch::parked`]).
    swapped: bool,
    /// How far the row of Title styles is scrolled, in points.
    style_scroll: f32,
    /// How far the picture is scrolled down (in frame pixels) over a title taller than the frame (a roll, or a long list), and the
    /// title it was scrolled for.
    pub view_y: f32,
    view_for: Option<u64>,
    /// Private copies made so far: part of the key of their pictures, so one never shows another's.
    generation: u64,
    /// Closing was asked for while the new title had changes that are not saved: say so and ask.
    close_prompt: bool,
}

/// A title being designed in a private copy of the project (the designer's own session, sharing the media with the real one).
struct Scratch {
    /// The session that `app.session` is NOT right now. While the designer draws, `app.session` is the private copy and this
    /// holds the project's real session; the rest of the time it is the other way round ([`with_designer`] does the swap).
    parked: filmcraft_engine::Session,
    /// The title of the Project panel this edits (`None`: a new one that was not saved yet).
    item: Option<filmcraft_project::ItemId>,
    /// The title's clip in the private copy (the picked one, kept for when nothing is).
    clip: ClipId,
    /// The title's objects as they were when it was opened or last saved: what differs from them is not saved.
    baseline: (Vec<filmcraft_project::EffectInstance>, Option<filmcraft_project::graphic_design::GraphicMeta>),
    generation: u64,
}

/// Run `f` with `app.session` being the designer's private copy (when the designer has one; else as it is). The copy and the real
/// session trade places for the call and are put back after it, a panic in `f` included.
fn with_designer<R>(app: &mut FilmcraftApp, f: impl FnOnce(&mut FilmcraftApp) -> R) -> R {
    if app.rek.titler.swapped || app.rek.titler.scratch.is_none() {
        return f(app);
    }
    swap_sessions(app);
    app.rek.titler.swapped = true;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.rek.titler.swapped = false;
    swap_sessions(app);
    match r {
        Ok(r) => r,
        Err(e) => std::panic::resume_unwind(e),
    }
}

fn swap_sessions(app: &mut FilmcraftApp) {
    if let Some(sc) = app.rek.titler.scratch.as_mut() {
        std::mem::swap(&mut app.session, &mut sc.parked);
    }
}

/// The objects of the title the private copy holds (only while `app.session` is that copy).
fn current_layers(app: &FilmcraftApp) -> Option<(Vec<filmcraft_project::EffectInstance>, Option<filmcraft_project::graphic_design::GraphicMeta>)> {
    let sc = app.rek.titler.scratch.as_ref()?;
    let (_, it) = app.session.active_sequence()?.find_item(sc.clip)?;
    Some((it.effects.iter().filter(|e| graphic::is_layer(e)).cloned().collect(), it.graphic.as_deref().cloned()))
}

/// Whether the private copy's title differs from what is saved (only while `app.session` is that copy).
fn unsaved(app: &FilmcraftApp) -> bool {
    match (app.rek.titler.scratch.as_ref(), current_layers(app)) {
        (Some(sc), Some(now)) => now != sc.baseline,
        _ => false,
    }
}

/// Open the designer on a new title (Graphics and Titles ▸ Legacy Title Designer). It is made in a private copy of the project:
/// nothing goes onto the open Timeline, and the title is in the Project panel only once it is saved there from the designer.
pub fn open(app: &mut FilmcraftApp) {
    begin(app, None);
}

/// Open the designer on the title `clip` (a double-click on it in the Timeline): the clip is picked, the playhead goes into
/// it when it is elsewhere so the picture shows it, and its front text is the object being edited. This edits the clip on the
/// Timeline itself, as it always did.
pub fn open_for_clip(app: &mut FilmcraftApp, clip: ClipId) {
    if !leave_other_title(app) {
        return;
    }
    if pick_clip(app, clip) {
        app.ui.mode = crate::state::Mode::Edit;
        app.rek.titler.picked_for = None;
        app.rek.titler.open = true;
    }
}

/// Select `clip`, and put the playhead into it when it is elsewhere so the picture shows it.
fn pick_clip(app: &mut FilmcraftApp, clip: ClipId) -> bool {
    let Some(start_end) = app.session.active_sequence().and_then(|q| q.find_item(clip)).map(|(_, it)| (it.start, it.end())) else { return false };
    if let Err(e) = app.session.execute("timeline.select", json!({"clips": [clip.0]})) {
        app.ui.status = e.to_string();
        return false;
    }
    let ph = app.session.playhead();
    if ph < start_end.0 || ph >= start_end.1 {
        app.session.set_playhead(start_end.0);
    }
    true
}

/// Open the designer on the title `item` of the Project panel (a double-click on it there). It is edited in a private copy
/// of the project: nothing is placed on the open Timeline, and what is changed goes back to the title in the Project panel
/// (Save, or when the designer closes).
pub fn open_for_item(app: &mut FilmcraftApp, item: filmcraft_project::ItemId) {
    if !app.session.project.source_graphics.contains_key(&item) {
        app.ui.status = "That is not a title in the project.".into();
        return;
    }
    begin(app, Some(item));
}

/// Make the private copy and fill it with a new title or with the Project panel's `item`.
fn begin(app: &mut FilmcraftApp, item: Option<filmcraft_project::ItemId>) {
    if !leave_other_title(app) {
        return;
    }
    let main = &app.session;
    let mut copy = filmcraft_engine::Session::new(main.services.clone());
    copy.project = main.project.clone();
    copy.media = main.media.clone();
    copy.previews = main.previews.clone();
    copy.prefs = main.prefs.clone();
    // where the user's templates are: a title style saved in the copy goes to the same folder (the copy never saves preferences)
    copy.prefs_path = main.prefs_path.clone();
    copy.state = main.state.clone();
    copy.state.selection.clear();
    copy.state.graphic_layers.clear();
    copy.state.project_selection.clear();
    // a title of the Project panel is designed at its own size: its objects are placed in those pixels
    let own = item.and_then(|i| main.project.item(i)).and_then(|i| match i.kind {
        filmcraft_project::ItemKind::Graphic { width, height, rate } => Some((width, height, rate)),
        _ => None,
    });
    let fits = own.is_none_or(|(w, h, _)| copy.active_sequence().is_some_and(|q| q.settings.width == w && q.settings.height == h));
    if copy.active_sequence().is_none() || !fits {
        // nothing open that the title fits: a sequence which only the copy has
        let mut p = json!({"name": "Title", "video": 1, "audio": 0});
        if let Some((w, h, rate)) = own {
            (p["width"], p["height"], p["fps"]) = (json!(w), json!(h), json!(rate.as_f64()));
        }
        if let Err(e) = copy.execute("file.newSequence", p) {
            app.ui.status = e.to_string();
            return;
        }
    }
    let name = item.and_then(|i| main.project.item(i)).map(|i| i.name.clone());
    app.rek.titler.generation += 1;
    let generation = app.rek.titler.generation;
    app.rek.titler.scratch = Some(Scratch { parked: copy, item, clip: ClipId(0), baseline: Default::default(), generation });
    // (the real session is app.session until the first swap: the copy is `parked`, so the first swap puts it to work)
    let made = with_designer(app, |app| -> Result<ClipId, String> {
        let ph = app.session.playhead();
        let clip = match item {
            None => {
                apply_template(app, Template::Centered)?;
                selected_graphic(app).map(|(c, _)| c).ok_or("the title was not created")?
            }
            Some(i) => {
                let r = run(app, "timeline.place", json!({"item": i.0, "time": ph.0}))?;
                ClipId(r["clips"].as_array().and_then(|a| a.first()).and_then(Value::as_u64).ok_or("the title could not be opened")?)
            }
        };
        if !pick_clip(app, clip) {
            return Err("the title could not be opened".into());
        }
        if let Some(sc) = app.rek.titler.scratch.as_mut() {
            sc.clip = clip;
        }
        if let Some(layers) = current_layers(app)
            && let Some(sc) = app.rek.titler.scratch.as_mut()
        {
            sc.baseline = layers;
        }
        // (undo in the designer goes back to the title as it opened, never to before it existed)
        app.session.history.clear();
        Ok(clip)
    });
    match made {
        Ok(clip) => {
            let t = &mut app.rek.titler;
            t.picked_for = None;
            t.authored = None;
            t.close_prompt = false;
            t.name_for = Some(clip.0);
            t.name = name.unwrap_or_else(|| "Title".into());
            app.ui.gfx_edit = None;
            t.open = true;
        }
        Err(e) => {
            app.rek.titler.scratch = None;
            app.ui.status = e;
        }
    }
}

/// A title already being designed (in a private copy) is finished before another one is opened: a new one with changes that
/// are not saved asks first (returns `false`), one of the Project panel is saved back.
fn leave_other_title(app: &mut FilmcraftApp) -> bool {
    if app.rek.titler.scratch.is_none() {
        return true;
    }
    let ask = with_designer(app, |app| app.rek.titler.scratch.as_ref().is_some_and(|sc| sc.item.is_none()) && unsaved(app));
    if ask {
        app.rek.titler.close_prompt = true;
        app.ui.status = "Save the title that is open in the designer, or discard it, first.".into();
        return false;
    }
    app.rek.titler.open = false;
    finish_close(app);
    true
}

/// Closing was asked for (the window's close button, or Discard): a new title with unsaved changes asks first.
fn request_close(app: &mut FilmcraftApp, discard: bool) {
    if !discard && app.rek.titler.scratch.as_ref().is_some_and(|sc| sc.item.is_none()) && unsaved(app) {
        app.rek.titler.close_prompt = true;
        return;
    }
    // (a new title that is not saved is simply dropped with its private copy; one of the Project panel is saved back)
    app.rek.titler.close_prompt = false;
    app.rek.titler.open = false;
}

/// The designer is closed (`open` is false, and `app.session` is the real session again): the changes of a title of the Project
/// panel are saved back to it, and the private copy goes.
fn finish_close(app: &mut FilmcraftApp) {
    if app.rek.titler.scratch.is_none() {
        return;
    }
    let bound = app.rek.titler.scratch.as_ref().is_some_and(|sc| sc.item.is_some());
    if bound {
        let name = app.rek.titler.name.trim().to_string();
        let saved = with_designer(app, |app| if unsaved(app) { Some(save_scratch(app, &name)) } else { None });
        if let Some(Err(e)) = saved {
            app.ui.status = e;
        }
    }
    app.rek.titler.scratch = None;
    app.rek.titler.authored = None;
    app.rek.titler.close_prompt = false;
    app.rek.titler.playing = None;
    app.ui.gfx_edit = None;
}

/// Write the private copy's title to the Project panel: as a new title, or back to the one it was opened from. (Only while
/// `app.session` is the private copy, so the real session is the parked one.)
fn save_scratch(app: &mut FilmcraftApp, name: &str) -> Result<filmcraft_project::ItemId, String> {
    if !app.rek.titler.swapped {
        return Err("The title could not be saved.".into());
    }
    let (layers, meta) = current_layers(app).ok_or("There is no title to save.")?;
    let (w, h, rate) =
        app.session.active_sequence().map(|q| (q.settings.width, q.settings.height, q.settings.frame_rate)).ok_or("There is no title to save.")?;
    let sc = app.rek.titler.scratch.as_mut().ok_or("The title could not be saved.")?;
    let params = json!({"name": name, "layers": layers, "meta": meta, "item": sc.item.map(|i| i.0), "width": w, "height": h, "rate": rate});
    let r = sc.parked.execute("graphics.saveTitle", params).map_err(|e| e.to_string())?;
    let id = r.get("item").and_then(Value::as_u64).map(filmcraft_project::ItemId).ok_or("The title was not saved.")?;
    sc.item = Some(id);
    sc.baseline = (layers, meta);
    Ok(id)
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
        // closed (by the window, Discard, or a command): the private copy of a title of the Project panel is written back
        finish_close(app);
        return;
    }
    floating(app, ctx);
    if !app.rek.titler.open {
        finish_close(app);
    }
}

/// The designer is a free-floating window of its own, which can go to another screen. Where the
/// platform cannot make one, egui shows it as an ordinary window inside the main one.
fn floating(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let builder = egui::ViewportBuilder::default().with_title("Legacy Title Designer").with_inner_size([1200.0, 860.0]).with_min_inner_size([940.0, 700.0]);
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("rek-titler-window"), builder, |ctx, class| {
        app.rek.titler.embedded = class == egui::ViewportClass::EmbeddedWindow;
        if class == egui::ViewportClass::EmbeddedWindow {
            let mut open = true;
            egui::Window::new("Legacy Title Designer")
                .id(egui::Id::unique("rek-titler"))
                .open(&mut open)
                .default_size([1200.0, 860.0])
                .resizable(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    with_designer(app, |app| body(app, ui));
                });
            if !open {
                with_designer(app, |app| request_close(app, false));
            }
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(app.tokens.panel_bg).inner_margin(egui::Margin::same(10))).show(ctx, |ui| {
            with_designer(app, |app| body(app, ui));
        });
        if ctx.input(|i| i.viewport().close_requested()) {
            with_designer(app, |app| request_close(app, false));
            if app.rek.titler.open {
                // asked about an unsaved new title: the window stays
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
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
    // a second row of the top section: the title's name and Save to project
    let head_bottom = top.max.y + 34.0;
    let tools = Rect::from_min_max(pos2(full.min.x, head_bottom + 6.0), pos2(full.min.x + 64.0, full.max.y - 108.0));
    let props = Rect::from_min_max(pos2(full.max.x - 320.0, head_bottom + 6.0), pos2(full.max.x, full.max.y - 108.0));
    let mut canvas = Rect::from_min_max(pos2(tools.max.x + 8.0, head_bottom + 6.0), pos2(props.min.x - 8.0, full.max.y - 108.0));
    let styles = Rect::from_min_max(pos2(full.min.x, canvas.max.y + 8.0), full.max);
    // (before the title is read: playing moves the time everything below is shown at)
    timebar::advance(app, ui.ctx());
    let sel = selected_graphic(app);
    // a title with 3D text has a time bar under the picture
    let timed = sel.as_ref().is_some_and(|(_, it)| graphic::three_d::is_3d(&it.effects));
    let bar = timed.then(|| {
        let bar = Rect::from_min_max(pos2(canvas.min.x, canvas.max.y - 34.0), canvas.max);
        canvas.max.y = bar.min.y - 4.0;
        bar
    });
    if !timed {
        app.rek.titler.playing = None;
    }
    if let (Some((clip, _)), Some(sc)) = (&sel, app.rek.titler.scratch.as_mut()) {
        sc.clip = *clip;
    }
    let mut actions: Vec<(String, Value)> = Vec::new();
    let mut template: Option<Template> = None;

    // A title opened with nothing picked in it (a saved project, a double-click) starts on its front text, so the Text field
    // shows it. Once per title: clicking an empty spot in the picture still leaves nothing picked.
    if let Some((clip, it)) = &sel
        && app.rek.titler.picked_for != Some(clip.0)
    {
        app.rek.titler.picked_for = Some(clip.0);
        // an animated 3D title opens in its middle, where it is at rest, not at a start it may not have arrived at
        if timebar::is_animated_3d(it) {
            timebar::go_to(app, it, filmcraft_time::Tick(it.duration.0 / 2));
        }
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
        ty += 30.0;
    }
    ty += 8.0;
    let safe_label = if app.rek.titler.safe_off { "Safe: off" } else { "Safe: on" };
    let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
    if pill_at(ui, app, r, "titler.safe", safe_label, false) {
        app.rek.titler.safe_off = !app.rek.titler.safe_off;
    }
    ty += 30.0;
    if let Some((clip, _)) = &sel {
        let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
        if pill_at(ui, app, r, "titler.addText", "+ Text", false) {
            actions.push(("graphics.newText".into(), json!({"clip": clip.0, "text": "New text", "size": frame_size(app).1 / 12.0})));
        }
        ty += 30.0;
        let r = Rect::from_min_size(pos2(tools.min.x, ty), vec2(tools.width(), 28.0));
        if pill_at(ui, app, r, "titler.addBox", "+ Box", false) {
            actions.push(("graphics.newShape".into(), json!({"clip": clip.0, "shape": "rectangle"})));
        }
        ty += 30.0;
    }
    // Align, Center and Distribute, under the tools (as in Premiere's Legacy Titler)
    align::show(app, ui, pos2(tools.min.x, ty + 8.0), tools.width(), sel.as_ref().map(|(c, _)| *c), &mut actions);

    // ---- canvas
    let frame = app.session.active_sequence().map(|q| (q.settings.width, q.settings.height)).unwrap_or((1920, 1080));
    let pic = crate::panels::monitor::fit(canvas.shrink(4.0), frame.0 as f32, frame.1 as f32);
    ui.painter().rect_filled(canvas, 12.0, t.monitor_bg);
    // the wheel scrolls the picture over a title that runs past the frame (a roll, a long list): the whole of it can be reached
    let pic_scale = pic.width() / frame.0.max(1) as f32;
    let sel_clip = sel.as_ref().map(|(c, _)| c.0);
    if app.rek.titler.view_for != sel_clip {
        app.rek.titler.view_for = sel_clip;
        app.rek.titler.view_y = 0.0;
    }
    let extent = sel.as_ref().and_then(|(c, _)| content_extent(app, *c, frame));
    let (view_min, view_max) = extent.map_or((0.0, 0.0), |(lo, hi)| ((lo - 40.0).min(0.0), (hi - frame.1 as f32 + 40.0).max(0.0)));
    if ui.rect_contains_pointer(canvas) {
        let d = ui.input(|i| i.smooth_scroll_delta.y);
        if d != 0.0 && pic_scale > 0.0 {
            app.rek.titler.view_y -= d / pic_scale;
        }
    }
    app.rek.titler.view_y = app.rek.titler.view_y.clamp(view_min, view_max);
    let view = app.rek.titler.view_y.round();
    let picture = match &sel {
        Some((clip, _)) => designer_picture(app, ui.ctx(), *clip, pic.width(), view),
        None => None,
    }
    .or(app.program_pic.map(|(t, _)| t));
    // the eye: show or hide the Timeline's picture behind the title (hidden: the title alone on the transparency grid)
    if let Some(tex) = picture {
        if app.rek.titler.backdrop_hidden && sel.is_some() {
            let dark = sel.as_ref().and_then(|(c, _)| app.session.active_sequence()?.find_item(*c)).is_some_and(|(_, it)| dark_text(&it.effects));
            let (light, shade) = if dark { LIGHT_SQUARES } else { DARK_SQUARES };
            crate::panels::monitor_view::checker(ui.painter(), pic, canvas, light, shade);
        }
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
    // (the designer's picture, for tests and automation: `program.picture` is the Program monitor's)
    app.auto.add("titler.picture", pic, "Title picture");
    app.gfx_visible = Some(pic);
    app.gfx_authored = true;
    // the picture is scrolled: the objects' boxes and handles are drawn where the scrolled picture has them, and only inside it
    let scrolled = pic.translate(vec2(0.0, -view * pic_scale));
    ui.scope_builder(egui::UiBuilder::new().max_rect(ui.max_rect()), |ui| {
        ui.set_clip_rect(pic.intersect(ui.clip_rect()));
        crate::panels::graphics::monitor_overlay(app, ui, scrolled, frame);
    });
    app.gfx_visible = None;
    app.gfx_authored = false;
    if view_max > view_min {
        // a thin scroll bar at the right edge of the picture
        let span = (view_max - view_min + frame.1 as f32).max(1.0);
        let track = Rect::from_min_max(pos2(pic.max.x - 5.0, pic.min.y + 4.0), pos2(pic.max.x - 2.0, pic.max.y - 4.0));
        let thumb_h = track.height() * (frame.1 as f32 / span).clamp(0.05, 1.0);
        let top = track.min.y + (track.height() - thumb_h) * ((view - view_min) / (view_max - view_min).max(1.0));
        ui.painter().rect_filled(track, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30));
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(track.min.x, top), vec2(track.width(), thumb_h)),
            2.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 140),
        );
    }
    {
        let hidden = app.rek.titler.backdrop_hidden;
        let eye = Rect::from_min_size(pos2(pic.max.x - 36.0, pic.min.y + 6.0), vec2(30.0, 26.0));
        let resp = ui.interact(eye, egui::Id::unique("titler-backdrop"), Sense::click());
        ui.painter().rect_filled(eye, 13.0, if resp.hovered() { t.btn_fill_hover } else { t.btn_fill });
        crate::icons::paint(ui.painter(), eye.shrink(5.0), if hidden { crate::icons::Icon::EyeOff } else { crate::icons::Icon::Eye }, t.btn_text);
        app.auto.add("titler.backdrop", eye, if hidden { "Show the Timeline picture behind the title" } else { "Hide the Timeline picture behind the title" });
        if resp.on_hover_text(if hidden { "Show the Timeline picture behind the title" } else { "Hide the Timeline picture behind the title" }).clicked() {
            app.rek.titler.backdrop_hidden = !hidden;
        }
    }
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

    if let (Some(bar), Some((_, it))) = (bar, &sel) {
        if ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| pic.contains(p))) {
            // working on the picture stops the playing
            app.rek.titler.playing = None;
        }
        timebar::show(app, ui, bar, it);
    }

    // ---- properties
    let mut pui = ui.new_child(egui::UiBuilder::new().max_rect(props).id_salt("titler-props"));
    pui.set_clip_rect(props);
    pui.painter().rect_filled(props, 12.0, t.panel_bg);
    pui.painter().rect_stroke(props, 12.0, Stroke::new(1.0, t.panel_line), StrokeKind::Inside);
    match &sel {
        Some((clip, it)) => {
            props::show(app, &mut pui, props.shrink(8.0), *clip, it, &mut actions);
            if let Some((r, text)) = props::take_text_field() {
                app.auto.add("titler.text", r, &text);
            }
        }
        None => {
            pui.painter().text(props.center(), Align2::CENTER_CENTER, "Select a title on the timeline", Tokens::ui(12.0), t.text_dim);
        }
    }

    designer_keys(app, ui.ctx());

    // ---- styles: the text styles (applied to the selected text), then the titles the user saved as styles (each starts a new
    // title like it); the row scrolls with the wheel when it is longer than the window
    ui.painter().text(
        pos2(styles.min.x, styles.min.y + 4.0),
        Align2::LEFT_TOP,
        "Title styles: a text style applies to the selected text; a picture is a saved title and starts a new one",
        Tokens::semibold(12.0),
        t.text_dim,
    );
    let saved_styles: Vec<filmcraft_engine::graphic_templates::LibraryEntry> = crate::panels::graphics_templates::cached_library(app, ui.ctx())
        .into_iter()
        .filter(|e| e.path.is_some() && e.template.category == STYLES_CATEGORY)
        .collect();
    let sy = styles.min.y + 24.0;
    let strip = Rect::from_min_max(pos2(styles.min.x, sy), pos2(styles.max.x, sy + 68.0));
    let max_scroll = ((STYLES.len() + saved_styles.len()) as f32 * 100.0 - strip.width()).max(0.0);
    if ui.rect_contains_pointer(strip) {
        let d = ui.input(|i| i.smooth_scroll_delta);
        app.rek.titler.style_scroll -= d.x + d.y;
    }
    app.rek.titler.style_scroll = app.rek.titler.style_scroll.clamp(0.0, max_scroll);
    let off = app.rek.titler.style_scroll;
    let pc = ui.painter_at(strip.expand2(vec2(0.0, 2.0)));
    let mut style_action: Option<StyleAction> = None;
    for (i, st) in STYLES.iter().enumerate() {
        let r = Rect::from_min_size(pos2(styles.min.x + i as f32 * 100.0 - off, sy), vec2(92.0, 68.0));
        if !r.intersects(strip) {
            continue;
        }
        let resp = ui.interact(r.intersect(strip), egui::Id::unique(("titler-style", i)), Sense::click());
        pc.rect_filled(r, 10.0, t.field_bg);
        pc.rect_stroke(r, 10.0, Stroke::new(1.0, if resp.hovered() { t.go_fill } else { t.panel_line }), StrokeKind::Inside);
        let fill = filmcraft_color::parse_hex(st.fill).map(color32).unwrap_or(Color32::WHITE);
        pc.text(pos2(r.center().x, r.min.y + 26.0), Align2::CENTER_CENTER, "Aa", Tokens::semibold(24.0), fill);
        pc.text(pos2(r.center().x, r.max.y - 12.0), Align2::CENTER_CENTER, st.name, Tokens::ui(10.5), t.text_dim);
        app.auto.add(&format!("titler.style.{}", st.name), r.intersect(strip), st.name);
        if resp.clicked()
            && let Some((clip, it)) = &sel
            && let Some(l) = app.session.state.graphic_layers.first().copied().filter(|l| *l < layer_indices(&it.effects).len())
        {
            actions.push(("graphics.set".into(), json!({"clip": clip.0, "layer": l, "props": (st.props)()})));
        }
    }
    for (k, e) in saved_styles.iter().enumerate() {
        let r = Rect::from_min_size(pos2(styles.min.x + (STYLES.len() + k) as f32 * 100.0 - off, sy), vec2(92.0, 68.0));
        if !r.intersects(strip) {
            continue;
        }
        let resp = ui.interact(r.intersect(strip), egui::Id::unique(("titler-saved-style", e.template.id.as_str())), Sense::click());
        pc.rect_filled(r, 10.0, t.field_bg);
        let tex = crate::panels::graphics_templates::thumb_texture(ui.ctx(), e);
        let pic = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(84.0, 47.0));
        pc.image(tex.id(), pic, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        pc.rect_stroke(r, 10.0, Stroke::new(1.0, if resp.hovered() { t.go_fill } else { t.panel_line }), StrokeKind::Inside);
        let name: String =
            if e.template.name.chars().count() > 14 { e.template.name.chars().take(13).chain(['…']).collect() } else { e.template.name.clone() };
        pc.text(pos2(r.center().x, r.max.y - 9.0), Align2::CENTER_CENTER, name, Tokens::ui(10.0), t.text_dim);
        app.auto.add(&format!("titler.savedStyle.{}", filmcraft_project::gtemplate::slug(&e.template.name)), r.intersect(strip), &e.template.name);
        let resp = resp.on_hover_text("Start a new title like this one");
        if resp.clicked() {
            style_action = Some(StyleAction::Start(e.template.id.clone()));
        }
        resp.context_menu(|ui| {
            let del = ui.button("Delete this style");
            app.auto.add("titler.savedStyle.delete", del.rect, "Delete this style");
            if del.clicked() {
                style_action = Some(StyleAction::Delete(e.template.id.clone()));
                ui.close();
            }
        });
    }

    // ---- save to the project panel
    let save_area = Rect::from_min_size(pos2(full.min.x, top.max.y + 4.0), vec2(full.width(), 30.0));
    if let Some((clip, it)) = &sel {
        // in a private copy: `Some(None)` a new title, `Some(Some(item))` one of the Project panel, `None` a clip of the Timeline
        let in_copy = app.rek.titler.scratch.as_ref().map(|sc| sc.item);
        if app.rek.titler.name_for != Some(clip.0) {
            app.rek.titler.name_for = Some(clip.0);
            if !matches!(in_copy, Some(Some(_))) {
                app.rek.titler.name = it.name.clone();
            }
        }
        let saved = match in_copy {
            Some(item) => item.is_some(),
            None => app.session.project.source_graphics.contains_key(&it.item),
        };
        let status = match (saved, in_copy.is_some() && unsaved(app)) {
            (true, true) => "Changed since it was saved",
            (true, false) => "Saved in the project panel",
            (false, _) => "Title name",
        };
        ui.painter().text(pos2(save_area.min.x + 2.0, save_area.center().y), Align2::LEFT_CENTER, status, Tokens::semibold(12.0), t.text_dim);
        let name_r = Rect::from_min_size(pos2(save_area.min.x + 176.0, save_area.min.y + 3.0), vec2(260.0, 24.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(name_r));
        let resp = c.add_sized(name_r.size(), egui::TextEdit::singleline(&mut app.rek.titler.name));
        app.auto.add("titler.name", name_r, "Title name");
        let go_r = Rect::from_min_size(pos2(name_r.max.x + 8.0, name_r.min.y - 2.0), vec2(150.0, 28.0));
        let label = match (in_copy.is_some(), saved) {
            (true, true) => "Save changes",
            (false, true) => "Rename",
            (_, false) => "Save to project",
        };
        let name = app.rek.titler.name.trim().to_string();
        // Save as style: the whole title, with the keyframes of its elements, goes to the Title styles row
        let style_r = Rect::from_min_size(pos2(go_r.min.x + 158.0, go_r.min.y), vec2(130.0, 28.0));
        if pill_at(ui, app, style_r, "titler.saveStyle", "Save as style", false) && !name.is_empty() {
            let p = json!({"clip": clip.0, "name": name, "category": STYLES_CATEGORY, "description": "A title style saved from the Legacy Title Designer"});
            match app.session.execute("graphics.template.export", p) {
                Ok(_) => {
                    crate::panels::graphics_templates::invalidate(ui.ctx());
                    app.ui.status = format!("Title style \"{name}\" saved: click its picture in Title styles to start a new title like it.");
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if (pill_at(ui, app, go_r, "titler.save", label, true) || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))) && !name.is_empty() {
            if in_copy.is_some() {
                // from the private copy into the Project panel: no clip is placed anywhere
                match save_scratch(app, &name) {
                    Ok(_) => app.ui.status = format!("Title \"{name}\" is in the project panel. Drag it onto the timeline to reuse it."),
                    Err(e) => app.ui.status = e,
                }
            } else {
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
    }

    // ---- an unsaved new title, and the window was asked to close
    if app.rek.titler.close_prompt {
        let bar = Rect::from_min_size(pic.min + vec2(8.0, 8.0), vec2((pic.width() - 16.0).max(0.0), 36.0));
        ui.painter().rect_filled(bar, 8.0, t.panel_bg);
        ui.painter().rect_stroke(bar, 8.0, Stroke::new(1.0, t.danger), StrokeKind::Inside);
        ui.painter().text(pos2(bar.min.x + 10.0, bar.center().y), Align2::LEFT_CENTER, "This title is not in the project yet.", Tokens::ui(12.0), t.text);
        let keep = Rect::from_min_size(pos2(bar.max.x - 130.0, bar.min.y + 4.0), vec2(124.0, 28.0));
        let discard = Rect::from_min_size(pos2(keep.min.x - 96.0, bar.min.y + 4.0), vec2(90.0, 28.0));
        if pill_at(ui, app, keep, "titler.keepEditing", "Keep editing", true) {
            app.rek.titler.close_prompt = false;
        }
        if pill_at(ui, app, discard, "titler.discard", "Discard", false) {
            request_close(app, true);
        }
    }

    // ---- act
    // (in a private copy a new template or style replaces the title being designed, as the title is the only thing in there)
    if (template.is_some() || matches!(style_action, Some(StyleAction::Start(_))))
        && let Some(clip) = app.rek.titler.scratch.as_ref().map(|sc| sc.clip)
        && let Err(e) = app.session.execute("edit.clear", json!({"clips": [clip.0]}))
    {
        app.ui.status = e.to_string();
    }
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
    match style_action {
        Some(StyleAction::Start(id)) => {
            if let Err(e) = run(app, "graphics.template.apply", json!({"template": id})) {
                app.ui.status = e;
            }
        }
        Some(StyleAction::Delete(id)) => match run(app, "graphics.template.remove", json!({"template": id})) {
            Ok(_) => crate::panels::graphics_templates::invalidate(ui.ctx()),
            Err(e) => app.ui.status = e,
        },
        None => {}
    }
}

/// What a click on a title style the user saved asks for.
enum StyleAction {
    /// Start a new title from the style (template id).
    Start(String),
    /// Delete the style.
    Delete(String),
}

/// The category a title saved as a style is filed under (the Title styles row lists these).
const STYLES_CATEGORY: &str = "Title Styles";

fn pill_at(ui: &mut egui::Ui, app: &mut FilmcraftApp, r: Rect, id: &str, label: &str, go: bool) -> bool {
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
    let resp = pill(&mut c, &app.tokens.clone(), label, if go { Kind::Go } else { Kind::Normal }, true);
    // (the button is as wide as its label, not the room given to it)
    app.auto.add(id, resp.rect, label);
    resp.clicked()
}

/// The picture the designer edits on: the sequence at the playhead with the open title as authored (its clip on, at full
/// strength, with untouched Motion and Opacity and without the effects added to it). Moving or fading the title on the Timeline
/// changes where it sits in the film, never how it is laid out in here. `None` until the first frame is drawn.
fn designer_picture(app: &mut FilmcraftApp, ctx: &egui::Context, clip: ClipId, width: f32, view: f32) -> Option<egui::TextureId> {
    let hidden = app.rek.titler.backdrop_hidden;
    let seq_id = app.session.state.active_sequence?;
    // (a scrolled picture is another picture: the scroll is part of what its cache is keyed by)
    let rev = app.session.revision ^ ((view as i64 as u64 & 0xF_FFFF) << 40);
    let project = match &app.rek.titler.authored {
        Some((r, c, h, p)) if *r == rev && *c == clip.0 && *h == hidden => p.clone(),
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
            lay_out(q.find_item_mut(clip)?.1, f64::from(view), frame);
            q.track_mut(track)?.enabled = true;
            if hidden {
                // the title alone: no other picture, no bars, timecode, scene labels or captions
                for tr in &mut q.video_tracks {
                    tr.enabled = tr.id == track;
                }
                q.caption_tracks.clear();
                q.framing = Default::default();
            }
            let p = std::sync::Arc::new(p);
            app.rek.titler.authored = Some((rev, clip.0, hidden, p.clone()));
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
        // (a private copy of the project has its own revisions and ids: its generation keeps its pictures apart)
        revision: rev
            ^ 0x4000_0000_0000_0000
            ^ (clip.0 << 20)
            ^ (u64::from(hidden) << 61)
            ^ (app.rek.titler.scratch.as_ref().map_or(0, |s| s.generation & 0xFF) << 52),
        draft: false,
    };
    app.frames.request(key, rate.tick_of(frame), scale, &project, 0);
    app.rek.titler.frame_ready = app.frames.get(&key).is_some();
    crate::panels::monitor::cpu_texture_as(app, ctx, "titler-picture", key, &[], crate::state::DisplayMode::Composite, hidden).0
}

/// Keys on the picture, as in Premiere's Legacy Titler: Delete (or Backspace) removes the picked object, Ctrl+D duplicates it,
/// Ctrl+] and Ctrl+[ (with Shift: to the front or back) move it in the stack. Not while a field or the picture's text is
/// being typed into. `ctx` is the designer's own window (or the main one when the designer is a window inside it).
pub(crate) fn designer_keys(app: &mut FilmcraftApp, ctx: &egui::Context) {
    // (a title in its private copy: the keys work on that, never on the Timeline behind it)
    with_designer(app, |app| designer_keys_in(app, ctx));
}

fn designer_keys_in(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.rek.titler.open || app.ui.gfx_edit.is_some() || ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    // Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) undo and redo what was done in the designer: its own history when it works in a private
    // copy, the project's when it edits a Timeline title. (The designer is its own window, so the main window's shortcuts never see these.)
    let (undo, redo) = ctx.input_mut(|i| {
        let redo = i.consume_key(egui::Modifiers { command: true, shift: true, ..Default::default() }, egui::Key::Z)
            || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
        (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z), redo)
    });
    for (go, cmd) in [(undo, "edit.undo"), (redo, "edit.redo")] {
        if go && let Err(e) = app.session.execute(cmd, json!({})) {
            app.ui.status = e.to_string();
        }
    }
    let Some((clip, it)) = selected_graphic(app) else { return };
    let n = layer_indices(&it.effects).len();
    let Some(layer) = app.session.state.graphic_layers.first().copied().filter(|l| *l < n) else { return };
    let cmd = egui::Modifiers::COMMAND;
    let cmd_shift = egui::Modifiers { command: true, shift: true, ..Default::default() };
    let (delete, duplicate, front, forward, backward, back) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace),
            i.consume_key(cmd, egui::Key::D),
            i.consume_key(cmd_shift, egui::Key::CloseBracket),
            i.consume_key(cmd, egui::Key::CloseBracket),
            i.consume_key(cmd, egui::Key::OpenBracket),
            i.consume_key(cmd_shift, egui::Key::OpenBracket),
        )
    });
    let mut run: Vec<(&str, Value)> = Vec::new();
    if delete {
        run.push(("graphics.deleteLayer", json!({"clip": clip.0, "layer": layer})));
    }
    if duplicate {
        run.push(("graphics.duplicateLayer", json!({"clip": clip.0, "layer": layer})));
    }
    for (go, to) in [(front, "front"), (forward, "forward"), (backward, "backward"), (back, "back")] {
        if go {
            run.push(("graphics.arrangeLayer", json!({"clip": clip.0, "layer": layer, "to": to})));
        }
    }
    for (cmd, p) in run {
        if let Err(e) = app.session.execute(cmd, p) {
            app.ui.status = e.to_string();
        }
    }
}

/// The top and bottom (in frame pixels) of everything the title's layers cover, at the start of the clip.
fn content_extent(app: &FilmcraftApp, clip: ClipId, frame: (u32, u32)) -> Option<(f32, f32)> {
    let seq = app.session.active_sequence()?;
    let (_, it) = seq.find_item(clip)?;
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for e in it.effects.iter().filter(|e| graphic::is_layer(e)) {
        let Some(spec) = graphic::eval_layer(e, filmcraft_time::Tick::ZERO, frame) else { continue };
        for p in filmcraft_render::graphic_clip::layer_quad(&spec) {
            if p.y.is_finite() {
                lo = lo.min(p.y as f32);
                hi = hi.max(p.y as f32);
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// The clip as the designer draws it: laid out, its layers standing where they start (a roll's scroll and other animation
/// are the clip's, not the layout), scrolled by `view` frame pixels. A title with 3D text is shown as it is at the designer's
/// time, for its animation to be worked on.
///
/// The roll or crawl is switched off here: left on, the picture stands where the playhead has rolled it (and takes a view
/// scroll back out, as it is worked out from where the layers are) while the objects' boxes and the text cursor, which have
/// no roll, stand at the layout.
fn lay_out(item: &mut filmcraft_project::TrackItem, view: f64, frame: (u32, u32)) {
    if let Some(meta) = item.graphic.as_mut() {
        meta.roll.mode = filmcraft_project::RollMode::Off;
    }
    if graphic::three_d::is_3d(&item.effects) {
        scroll_layers(item, view);
    } else {
        shift_layers(item, view, frame);
    }
}

/// Move every layer of `item` up by `dy` frame pixels, its animation kept.
fn scroll_layers(item: &mut filmcraft_project::TrackItem, dy: f64) {
    if dy == 0.0 {
        return;
    }
    for e in item.effects.iter_mut().filter(|e| graphic::is_layer(e)) {
        if let Some(p) = e.params.get_mut("position") {
            p.map_values(|v| match v {
                filmcraft_project::ParamValue::Vec2(at) => filmcraft_project::ParamValue::Vec2(filmcraft_geom::Vec2::new(at.x, at.y - dy)),
                other => other,
            });
        }
    }
}

/// Move every layer of `item` up by `dy` frame pixels (the picture scrolled down by that much).
fn shift_layers(item: &mut filmcraft_project::TrackItem, dy: f64, frame: (u32, u32)) {
    for e in item.effects.iter_mut().filter(|e| graphic::is_layer(e)) {
        freeze_layer(e, dy, frame);
    }
}

/// One layer laid out where it starts (every parameter at its value at the start of the clip, its animation dropped), moved up by
/// `dy` frame pixels.
fn freeze_layer(e: &mut filmcraft_project::EffectInstance, dy: f64, frame: (u32, u32)) {
    for p in e.params.values_mut() {
        if p.is_animated() {
            p.value = p.value_at(filmcraft_time::Tick::ZERO);
            p.keyframes.clear();
        }
    }
    let Some(spec) = graphic::eval_layer(e, filmcraft_time::Tick::ZERO, frame) else { return };
    let p = spec.transform.position;
    e.params.insert("position".to_string(), filmcraft_project::Param::new(filmcraft_project::ParamValue::Vec2(filmcraft_geom::Vec2::new(p.x, p.y - dy))));
}

#[cfg(test)]
mod freeze_tests {
    use super::*;

    #[test]
    fn a_layer_with_animation_is_laid_out_where_it_starts_and_scrolled() {
        let mut e = graphic::new_text_layer("Roll", filmcraft_geom::Vec2::new(400.0, 600.0), 100.0);
        let key = |t: f64, y: f64| {
            filmcraft_project::Keyframe::new(
                filmcraft_time::Tick::from_seconds_f64(t),
                filmcraft_project::ParamValue::Vec2(filmcraft_geom::Vec2::new(400.0, y)),
            )
        };
        e.params.get_mut("position").unwrap().keyframes = vec![key(0.0, 600.0), key(4.0, -3000.0)];
        // halfway through the clip the animation has it 1800 px up: the layout does not
        freeze_layer(&mut e, 0.0, (1920, 1080));
        let p = e.params.get("position").unwrap();
        assert!(!p.is_animated(), "the animation is dropped");
        assert_eq!(p.value_at(filmcraft_time::Tick::from_seconds_f64(2.0)).as_vec2().map(|v| (v.x, v.y)), Some((400.0, 600.0)));
        // scrolled down by 250 px, everything is 250 px higher
        freeze_layer(&mut e, 250.0, (1920, 1080));
        assert_eq!(e.params.get("position").unwrap().value.as_vec2().map(|v| (v.x, v.y)), Some((400.0, 350.0)));
    }

    #[test]
    fn a_rolling_title_is_drawn_where_its_objects_are_picked() {
        use filmcraft_project::graphic_design::{GraphicMeta, Roll, RollMode};
        let mut p = filmcraft_project::Project::new("t");
        let rate = filmcraft_time::FrameRate::FPS_25;
        let title = p.add_item("Roll", filmcraft_project::Label::Rose, filmcraft_project::ItemKind::Graphic { width: 1920, height: 1080, rate }, None);
        let secs = filmcraft_time::Tick::from_seconds_f64;
        let range = filmcraft_time::TimeRange::new(secs(0.0), secs(10.0));
        let mut item = p.make_track_item(title, filmcraft_project::TrackKind::Video, secs(0.0), range, rate).unwrap();
        item.effects.push(graphic::new_text_layer("Cast", filmcraft_geom::Vec2::new(400.0, 600.0), 100.0));
        item.graphic = Some(Box::new(GraphicMeta {
            roll: Roll { mode: RollMode::Roll, start_off_screen: true, end_off_screen: true, ..Default::default() },
            ..Default::default()
        }));
        let drawn_y = |item: &filmcraft_project::TrackItem, at: f64| {
            filmcraft_render::graphic_clip::item_layer_specs(item, secs(at), (1920, 1080))[0].1.transform.position.y
        };
        assert_ne!(drawn_y(&item, 3.0), 600.0, "on the Timeline the roll moves it");
        for view in [0.0, 250.0] {
            let mut laid = item.clone();
            lay_out(&mut laid, view, (1920, 1080));
            // wherever the playhead stands: at the layout, and moved only by the designer's own scroll
            for at in [0.0, 3.0, 9.0] {
                assert_eq!(drawn_y(&laid, at), 600.0 - view, "scrolled {view}, at {at} s");
            }
        }
    }
}

/// The squares behind a title shown alone: dark, so that white and pale text reads against them.
const DARK_SQUARES: (Color32, Color32) = (Color32::from_gray(0x42), Color32::from_gray(0x34));
/// The squares behind a title whose text is dark.
const LIGHT_SQUARES: (Color32, Color32) = (Color32::from_gray(0xe0), Color32::from_gray(0xbe));

/// Whether the title's text is dark: it has text, and none of it has a pale face.
fn dark_text(effects: &[filmcraft_project::EffectInstance]) -> bool {
    use filmcraft_project::ParamValue;
    let luma = |e: &filmcraft_project::EffectInstance, id: &str| match e.params.get(id).map(|p| &p.value) {
        Some(ParamValue::Color(c)) => Some(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]),
        _ => None,
    };
    let mut text = effects.iter().filter(|e| e.effect == "graphic_text").peekable();
    text.peek().is_some()
        && text.all(|e| {
            let ramp = matches!(e.params.get("fill_kind").map(|p| &p.value), Some(ParamValue::Choice(1)));
            // (a face with no colour set is white)
            let face = if ramp { luma(e, "gradient_start").zip(luma(e, "gradient_end")).map(|(a, b)| a.max(b)) } else { luma(e, "fill_color") };
            face.unwrap_or(1.0) < 0.3
        })
}

#[cfg(test)]
mod backdrop_tests {
    use filmcraft_geom::Vec2;
    use filmcraft_project::{Param, ParamValue, graphic};

    #[test]
    fn only_a_title_with_dark_text_alone_gets_light_squares() {
        let layer = |colour: [f32; 4]| {
            let mut e = graphic::new_text_layer("Credits", Vec2::new(0.0, 0.0), 100.0);
            e.params.insert("fill_color".into(), Param::new(ParamValue::Color(colour)));
            e
        };
        let (white, black) = (layer([1.0, 1.0, 1.0, 1.0]), layer([0.0, 0.0, 0.0, 1.0]));
        assert!(!super::dark_text(std::slice::from_ref(&white)));
        assert!(super::dark_text(std::slice::from_ref(&black)));
        assert!(!super::dark_text(&[black, white]), "one pale line needs the dark squares");
        assert!(!super::dark_text(&[]), "no text: the usual dark squares");
    }
}
