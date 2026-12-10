//! Legacy Title Properties: the panel on the right of the Title Designer, laid out as Premiere's Legacy Titler lays it out
//! (Transform, Properties, Fill, Strokes, Shadow, Background), with a second tab for 3D text. It edits the object picked in the picture, through
//! `graphics.*` commands. Objects are picked, deleted, duplicated and stacked on the picture itself (click, Delete, Ctrl+D, the
//! right-click menu) and aligned from the left of the window, not here.
//!
//! What Premiere has and a title object here does not (Aspect, Distort, Sheen, Texture, Small Caps Size, Repeat) is left out;
//! a stroke is an Inner, Center or Outer stroke (up to two), and Shadow Size is the blur.

use egui::{Color32, RichText};
use filmcraft_project::graphic::{self, layer_indices};
use filmcraft_project::{ClipId, EffectInstance, ParamValue, TrackItem};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::graphics::pv;
use crate::panels::rek::Kind;
use crate::theme::Tokens;

/// Width of the label column of a row.
const LABEL_W: f32 = 112.0;

/// The tabs of the panel.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Title,
    ThreeD,
    Animate,
}

/// How the ready-made moves are put on.
#[derive(Clone, Copy)]
pub(super) struct MovePick {
    /// How long the move takes.
    seconds: f64,
    /// The title also leaves the same way.
    out: bool,
}

impl Default for MovePick {
    fn default() -> Self {
        Self { seconds: 1.5, out: false }
    }
}

struct Cx<'a> {
    clip: ClipId,
    layer: usize,
    e: &'a EffectInstance,
    mt: Tick,
    t: Tokens,
    /// The title's canvas size (a position still on "the middle of the canvas" is shown as that).
    canvas: (u32, u32),
    actions: &'a mut Vec<(String, Value)>,
    /// Automation entries of the 3D tab's widgets: (id, where, label).
    autos: Vec<(String, egui::Rect, String)>,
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
    /// Make a widget of the 3D settings known to automation (`titler.3d.*`), when it is in view.
    fn auto(&mut self, ui: &egui::Ui, id: &str, rect: egui::Rect, label: &str) {
        let name = match id.strip_prefix(graphic::three_d::PREFIX) {
            Some(rest) => rest,
            None if id == graphic::three_d::THREE_D => "on",
            None => return,
        };
        if ui.clip_rect().contains(rect.center()) {
            self.autos.push((format!("titler.3d.{name}"), rect, label.to_string()));
        }
    }
    /// Make a widget known to automation under `id`, when it is in view.
    fn auto_id(&mut self, ui: &egui::Ui, id: String, rect: egui::Rect, label: &str) {
        if ui.clip_rect().contains(rect.center()) {
            self.autos.push((id, rect, label.to_string()));
        }
    }
    /// A command on this text object.
    fn run(&mut self, command: &str, mut p: Value) {
        if let Some(o) = p.as_object_mut() {
            o.insert("clip".into(), json!(self.clip.0));
            o.insert("layer".into(), json!(self.layer));
        }
        self.actions.push((command.into(), p));
    }
    /// An opaque colour (the surfaces and lights of 3D text have no transparency).
    fn solid_color(&mut self, ui: &mut egui::Ui, label: &str, id: &str) {
        let c = self.c(id);
        let mut px = [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8];
        ui.horizontal(|ui| {
            self.label(ui, label);
            let r = ui.color_edit_button_srgb(&mut px);
            self.auto(ui, id, r.rect, label);
            if r.changed() {
                self.set(id, json!([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0, 1.0]), true);
            }
        });
    }
    fn label(&self, ui: &mut egui::Ui, text: &str) {
        ui.add_sized([LABEL_W, 18.0], egui::Label::new(RichText::new(text).color(self.t.text_dim).size(12.0)));
    }
    fn num(&mut self, ui: &mut egui::Ui, label: &str, id: &str, speed: f64, range: std::ops::RangeInclusive<f64>) {
        let mut v = self.f(id);
        ui.horizontal(|ui| {
            self.label(ui, label);
            let r = ui.add(egui::DragValue::new(&mut v).speed(speed).range(range));
            self.auto(ui, id, r.rect, label);
            if r.changed() {
                self.set(id, json!(v), true);
            }
        });
    }
    /// A number that can be animated: the value, then its keyframe button.
    fn keyed(&mut self, ui: &mut egui::Ui, label: &str, id: &str, speed: f64, range: std::ops::RangeInclusive<f64>) {
        let mut v = self.f(id);
        ui.horizontal(|ui| {
            self.label(ui, label);
            let r = ui.add(egui::DragValue::new(&mut v).speed(speed).range(range));
            self.auto(ui, id, r.rect, label);
            if !id.starts_with(graphic::three_d::PREFIX) {
                self.autos.push((format!("titler.anim.{id}"), r.rect, label.to_string()));
            }
            if r.changed() {
                self.set(id, json!(v), true);
            }
            self.key_button(ui, id);
        });
    }
    /// The diamond beside a value: filled when there is a keyframe at this time, bright when the value is animated. A click
    /// adds or takes away the keyframe here; its right-click menu takes the whole animation away.
    fn key_button(&mut self, ui: &mut egui::Ui, id: &str) {
        let (animated, here) = self.e.params.get(id).map_or((false, false), |p| (p.is_animated(), p.keyframes.iter().any(|k| k.time == self.mt)));
        let (rect, r) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
        let c = rect.center();
        let s = 5.0;
        let diamond = vec![c + egui::vec2(0.0, -s), c + egui::vec2(s, 0.0), c + egui::vec2(0.0, s), c + egui::vec2(-s, 0.0)];
        let line = if r.hovered() {
            self.t.text
        } else if animated {
            self.t.go_fill
        } else {
            self.t.text_faint
        };
        let fill = if here { self.t.go_fill } else { Color32::TRANSPARENT };
        ui.painter().add(egui::Shape::convex_polygon(diamond, fill, egui::Stroke::new(1.2, line)));
        let name = id.strip_prefix(graphic::three_d::PREFIX).unwrap_or(id);
        if ui.clip_rect().contains(c) {
            self.autos.push((format!("titler.key.{name}"), rect, "Keyframe".to_string()));
        }
        let r = r.on_hover_text(if here { "Take away the keyframe here" } else { "Add a keyframe here" });
        if r.clicked() {
            self.actions.push(("graphics.keyframe".into(), json!({"clip": self.clip.0, "layer": self.layer, "param": id})));
        }
        r.context_menu(|ui| {
            if ui.add_enabled(animated, egui::Button::new("Remove all keyframes")).clicked() {
                self.actions.push(("graphics.keyframe".into(), json!({"clip": self.clip.0, "layer": self.layer, "param": id, "all": true})));
                ui.close();
            }
        });
    }
    fn check(&mut self, ui: &mut egui::Ui, label: &str, id: &str) {
        let mut v = self.b(id);
        ui.horizontal(|ui| {
            self.label(ui, label);
            if ui.checkbox(&mut v, "").changed() {
                self.set(id, json!(v), false);
            }
        });
    }
    fn color(&mut self, ui: &mut egui::Ui, label: &str, id: &str) {
        let c = self.c(id);
        let mut px = [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8, (c[3] * 255.0).round() as u8];
        ui.horizontal(|ui| {
            self.label(ui, label);
            if ui.color_edit_button_srgba_unmultiplied(&mut px).changed() {
                self.set(id, json!([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0, px[3] as f32 / 255.0]), true);
            }
        });
    }
    fn choice(&mut self, ui: &mut egui::Ui, label: &str, id: &str, opts: &[&str]) {
        let cur = self.n(id) as usize;
        ui.horizontal(|ui| {
            self.label(ui, label);
            let combo = craft_ui::ComboBox::from_id_salt(("titler-choice", id)).selected_text(opts.get(cur).copied().unwrap_or("")).show_ui(ui, |ui| {
                for (i, o) in opts.iter().enumerate() {
                    let r = ui.selectable_label(i == cur, *o);
                    self.auto(ui, id, r.rect, o);
                    if r.clicked() {
                        self.set(id, json!(i), false);
                    }
                }
            });
            self.auto(ui, id, combo.response.rect, label);
        });
    }
}

/// A section with a check box in its header (Fill, Shadow, Background) or without one; `body` runs when it is open.
fn section(ui: &mut egui::Ui, cx: &mut Cx, title: &str, switch: Option<&str>, default_open: bool, body: impl FnOnce(&mut egui::Ui, &mut Cx)) {
    let id = ui.make_persistent_id(("titler-section", title));
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let open = state.is_open();
    let mut on = switch.is_some_and(|s| cx.b(s));
    state
        .show_header(ui, |ui| match switch {
            Some(s) => {
                if ui.checkbox(&mut on, RichText::new(title).strong().color(cx.t.text)).changed() {
                    cx.set(s, json!(on), false);
                }
            }
            None => {
                ui.label(RichText::new(title).strong().color(cx.t.text));
            }
        })
        .body(|ui| {
            // a switched-off section keeps its values, shown dimmed
            ui.add_enabled_ui(switch.is_none() || on, |ui| body(ui, cx));
        });
    let _ = open;
}

pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, clip: ClipId, it: &TrackItem, actions: &mut Vec<(String, Value)>) {
    let t = app.tokens;
    let ph = app.session.playhead();
    let mt = it.source_time_at(ph.clamp(it.start, (it.end() - Tick(1)).max(it.start)));
    let idx = layer_indices(&it.effects);
    let sel = app.session.state.graphic_layers.first().copied().filter(|l| *l < idx.len());
    let canvas = match app.session.project.item(it.item).map(|i| &i.kind) {
        Some(filmcraft_project::ItemKind::Graphic { width, height, .. }) => (*width, *height),
        _ => app.session.active_sequence().map(|q| (q.settings.width, q.settings.height)).unwrap_or((1920, 1080)),
    };
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("titler-props-in"));
    bui.set_clip_rect(rect);
    let mut tab = app.rek.titler.tab;
    let mut pick = app.rek.titler.pick;
    let mut play = false;
    let mut autos = Vec::new();
    // the heading and the tabs stay put while what is under them scrolls
    bui.label(RichText::new("Legacy Title Properties").strong().color(t.text));
    bui.add_space(4.0);
    bui.horizontal(|ui| {
        for (label, id, this) in
            [("Title", "titler.tab.title", Tab::Title), ("3D", "titler.tab.3d", Tab::ThreeD), ("Animate", "titler.tab.animate", Tab::Animate)]
        {
            let r = ui.selectable_label(tab == this, RichText::new(label).strong());
            autos.push((id.to_string(), r.rect, label.to_string()));
            if r.clicked() {
                tab = this;
            }
        }
    });
    bui.separator();
    egui::ScrollArea::vertical().id_salt(("titler-props-scroll", tab as u8)).auto_shrink([false, false]).show(&mut bui, |ui| {
        ui.set_width(rect.width() - 14.0);
        let Some(l) = sel else {
            ui.label(RichText::new("Click an object in the picture to edit it.").color(t.text_faint));
            return;
        };
        let e = &it.effects[idx[l]];
        let is_text = e.effect == graphic::TEXT_LAYER;
        let mut cx = Cx { clip, layer: l, e, mt, t, canvas, actions, autos: Vec::new() };
        if tab != Tab::Title {
            if is_text && tab == Tab::ThreeD {
                play = three_d_tab(ui, &mut cx, &pick);
            } else if is_text {
                play = animate_tab(ui, &mut cx, &mut pick);
            } else {
                ui.label(RichText::new("3D works on text objects. Click a text object in the picture.").color(t.text_faint));
            }
            autos.append(&mut cx.autos);
            return;
        }
        if cx.b(graphic::three_d::THREE_D) {
            ui.label(RichText::new("3D is on: colors come from the 3D tab, and strokes are not drawn.").color(t.text_faint).size(11.5));
        }

        section(ui, &mut cx, "Transform", None, true, |ui, cx| {
            cx.num(ui, "Opacity", "opacity", 0.5, 0.0..=100.0);
            let pos = match pv(cx.e, "position", cx.mt) {
                ParamValue::Vec2(v) => {
                    (if v.x.is_nan() { f64::from(cx.canvas.0) / 2.0 } else { v.x }, if v.y.is_nan() { f64::from(cx.canvas.1) / 2.0 } else { v.y })
                }
                _ => (0.0, 0.0),
            };
            for (label, axis) in [("X Position", 0), ("Y Position", 1)] {
                let mut v = if axis == 0 { pos.0 } else { pos.1 };
                ui.horizontal(|ui| {
                    cx.label(ui, label);
                    if ui.add(egui::DragValue::new(&mut v).speed(1.0)).changed() {
                        let p = if axis == 0 { [v, pos.1] } else { [pos.0, v] };
                        cx.set("position", json!(p), true);
                    }
                });
            }
            size_rows(ui, cx);
            cx.num(ui, "Rotation", "rotation", 0.5, -3600.0..=3600.0);
        });

        section(ui, &mut cx, "Properties", None, true, |ui, cx| {
            if is_text {
                text_rows(ui, cx);
            } else {
                cx.choice(ui, "Shape", "shape", graphic::SHAPE_OPTS);
                cx.num(ui, "Corner Radius", "corner_radius", 0.25, 0.0..=10_000.0);
                if cx.n("shape") == 2 {
                    cx.num(ui, "Sides", "sides", 0.1, 3.0..=64.0);
                }
            }
        });

        section(ui, &mut cx, "Fill", Some("fill"), true, |ui, cx| {
            cx.choice(ui, "Fill Type", "fill_kind", graphic::FILL_KIND_OPTS);
            if cx.n("fill_kind") == 1 {
                cx.color(ui, "Color", "gradient_start");
                cx.color(ui, "Color Stop Color", "gradient_end");
                cx.num(ui, "Angle", "gradient_angle", 0.5, -360.0..=360.0);
            } else {
                cx.color(ui, "Color", "fill_color");
            }
        });

        section(ui, &mut cx, "Strokes", None, true, strokes);
        section(ui, &mut cx, "Shadow", Some("shadow"), true, |ui, cx| {
            cx.color(ui, "Color", "shadow_color");
            cx.num(ui, "Opacity", "shadow_opacity", 0.5, 0.0..=100.0);
            cx.num(ui, "Angle", "shadow_angle", 0.5, -360.0..=360.0);
            cx.num(ui, "Distance", "shadow_distance", 0.25, 0.0..=1000.0);
            cx.num(ui, "Size", "shadow_blur", 0.5, 0.0..=200.0);
            cx.num(ui, "Spread", "shadow_size", 0.25, 0.0..=1000.0);
        });
        section(ui, &mut cx, "Background", Some("background"), false, |ui, cx| {
            cx.color(ui, "Color", "background_color");
            cx.num(ui, "Opacity", "background_opacity", 0.5, 0.0..=100.0);
            cx.num(ui, "Padding", "background_size", 0.25, 0.0..=1000.0);
            cx.num(ui, "Corner Radius", "background_radius", 0.25, 0.0..=1000.0);
        });
    });
    app.rek.titler.tab = tab;
    app.rek.titler.pick = pick;
    if play {
        // a move that was just put on is played from the start (the command runs after this frame)
        app.rek.titler.playing = Some(ui.input(|i| i.time) + 0.05);
    }
    for (id, r, label) in autos {
        app.auto.add(&id, r, &label);
    }
}

/// The picture of "Aa" in a look and lighting, as an egui texture (made once).
fn preview_texture(ctx: &egui::Context, look: &str, lighting: &str) -> egui::TextureHandle {
    let px = filmcraft_engine::graphics::preview_3d(look, lighting);
    let (w, h) = filmcraft_engine::graphics::PREVIEW_3D_SIZE;
    let key = egui::Id::unique(("titler-3d-preview", look, lighting, std::sync::Arc::as_ptr(&px) as usize));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(key)) {
        return t;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
    let t = ctx.load_texture(format!("titler-3d-{look}-{lighting}"), img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, t.clone()));
    t
}

/// Clickable tiles in rows that fill the width: a picture (if any) over a name. `min_w`: the narrowest a tile gets.
/// Returns the index of the tile clicked.
fn tiles(ui: &mut egui::Ui, cx: &mut Cx, items: &[(String, String, Option<egui::TextureHandle>)], min_w: f32) -> Option<usize> {
    const GAP: f32 = 6.0;
    let avail = ui.available_width().max(min_w);
    let cols = (((avail + GAP) / (min_w + GAP)).floor() as usize).clamp(1, 8);
    let w = ((avail - GAP * (cols - 1) as f32) / cols as f32).floor();
    let pic_h = if items.iter().any(|i| i.2.is_some()) { (w * 9.0 / 16.0).round() } else { 0.0 };
    let h = pic_h + 22.0;
    let mut clicked = None;
    for (row, chunk) in items.chunks(cols).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (k, (id, name, tex)) in chunk.iter().enumerate() {
                let (rect, r) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
                let hover = r.hovered();
                let p = ui.painter();
                p.rect_filled(rect, 6.0, if hover { cx.t.btn_fill.gamma_multiply(1.4) } else { cx.t.btn_fill });
                if hover {
                    p.rect_stroke(rect, 6.0, egui::Stroke::new(1.5, cx.t.accent), egui::StrokeKind::Inside);
                }
                if let Some(tex) = tex {
                    let pic = egui::Rect::from_min_size(rect.min + egui::vec2(3.0, 3.0), egui::vec2(w - 6.0, pic_h - 3.0));
                    p.rect_filled(pic, 4.0, Color32::from_gray(24));
                    p.image(tex.id(), pic, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                let at = egui::pos2(rect.center().x, rect.max.y - 11.0);
                p.text(at, egui::Align2::CENTER_CENTER, name, Tokens::semibold(11.5), cx.t.text);
                cx.auto_id(ui, id.clone(), rect, name);
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    clicked = Some(row * cols + k);
                }
            }
        });
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }
    clicked
}

/// The 3D templates: each puts on a look, its lighting and a move, and plays it. Returns whether one was put on.
fn templates(ui: &mut egui::Ui, cx: &mut Cx, pick: &MovePick) -> bool {
    use graphic::three_d::TEMPLATES;
    let items: Vec<_> =
        TEMPLATES.iter().map(|t| (format!("titler.3d.template.{}", t.id), t.name.to_string(), Some(preview_texture(ui.ctx(), t.look, t.lighting)))).collect();
    let Some(t) = tiles(ui, cx, &items, 118.0).and_then(|i| TEMPLATES.get(i)) else { return false };
    cx.run("graphics.template3d", json!({"template": t.id, "seconds": pick.seconds, "out": pick.out}));
    true
}

/// The 3D tab: the switch and the templates, then looks and lighting, thickness, angle and perspective, surfaces and lights.
/// Returns whether a template was just put on (to be played).
fn three_d_tab(ui: &mut egui::Ui, cx: &mut Cx, pick: &MovePick) -> bool {
    // the switch is a large button, so it is not missed: teal to turn 3D on, and once on a plain line saying so with a way off
    let on = cx.b(graphic::three_d::THREE_D);
    ui.add_space(4.0);
    let r = ui
        .horizontal(|ui| {
            if on {
                ui.label(RichText::new("3D text is on").strong().size(15.0).color(cx.t.text));
                ui.add_space(8.0);
            }
            let (label, kind) = if on { ("Turn Off 3D", Kind::Normal) } else { ("Make This Text 3D", Kind::Go) };
            let button = egui::Button::new(RichText::new(label).color(cx.t.btn_text).strong().size(if on { 13.0 } else { 16.0 }))
                .fill(if matches!(kind, Kind::Go) { cx.t.go_fill } else { cx.t.btn_fill })
                .corner_radius(18.0)
                .min_size(egui::vec2(if on { 0.0 } else { ui.available_width() }, if on { 28.0 } else { 40.0 }));
            ui.add(button)
        })
        .inner;
    cx.auto(ui, graphic::three_d::THREE_D, r.rect, if on { "Turn Off 3D" } else { "Make This Text 3D" });
    if r.clicked() {
        cx.set(graphic::three_d::THREE_D, json!(!on), false);
    }
    ui.add_space(4.0);
    if !on {
        ui.label(
            RichText::new("Gives this text thickness, a viewing angle, surfaces and lights. Shadow and Background still apply.")
                .color(cx.t.text_faint)
                .size(11.5),
        );
        ui.add_space(10.0);
        ui.label(RichText::new("Or start from a 3D template").strong().size(14.0).color(cx.t.text));
        ui.label(RichText::new("Click one: the text becomes 3D with that look, lighting and move, and plays.").color(cx.t.text_faint).size(11.5));
        ui.add_space(4.0);
        return templates(ui, cx, pick);
    }
    let mut play = false;
    section(ui, cx, "Templates", None, true, |ui, cx| {
        ui.label(RichText::new("Look, lighting and move together; it plays at once.").color(cx.t.text_faint).size(11.5));
        play = templates(ui, cx, pick);
    });
    section(ui, cx, "Looks", None, true, |ui, cx| {
        use graphic::three_d::LOOKS;
        let items: Vec<_> =
            LOOKS.iter().map(|(id, name)| (format!("titler.3d.look.{id}"), (*name).to_string(), Some(preview_texture(ui.ctx(), id, "studio")))).collect();
        if let Some((id, _)) = tiles(ui, cx, &items, 92.0).and_then(|i| LOOKS.get(i)) {
            cx.run("graphics.style3d", json!({"look": id}));
        }
    });
    section(ui, cx, "Lighting", None, true, |ui, cx| {
        use graphic::three_d::LIGHTINGS;
        let items: Vec<_> = LIGHTINGS.iter().map(|(id, name)| (format!("titler.3d.lighting.{id}"), (*name).to_string(), None)).collect();
        if let Some((id, _)) = tiles(ui, cx, &items, 92.0).and_then(|i| LIGHTINGS.get(i)) {
            cx.run("graphics.style3d", json!({"lighting": id}));
        }
    });
    section(ui, cx, "Depth and Bevel", None, true, |ui, cx| {
        cx.keyed(ui, "Depth", "d3_depth", 0.5, 0.0..=2000.0);
        cx.choice(ui, "Bevel Style", "d3_bevel", graphic::three_d::BEVEL_OPTS);
        cx.keyed(ui, "Bevel Size", "d3_bevel_size", 0.1, 0.0..=200.0);
    });
    section(ui, cx, "Angle and Perspective", None, true, |ui, cx| {
        cx.keyed(ui, "Tilt", "d3_tilt", 0.5, -3600.0..=3600.0);
        cx.keyed(ui, "Swivel", "d3_swivel", 0.5, -3600.0..=3600.0);
        cx.keyed(ui, "Distance", "d3_distance", 2.0, -10_000.0..=10_000.0);
        cx.keyed(ui, "Perspective", "d3_perspective", 0.5, 0.0..=120.0);
        cx.keyed(ui, "View Point X", "d3_view_x", 0.5, -500.0..=500.0);
        cx.keyed(ui, "View Point Y", "d3_view_y", 0.5, -500.0..=500.0);
    });
    section(ui, cx, "Surface", None, true, |ui, cx| {
        cx.solid_color(ui, "Front Color", "d3_front_color");
        cx.solid_color(ui, "Bevel Color", "d3_bevel_color");
        cx.solid_color(ui, "Side Color", "d3_side_color");
        cx.num(ui, "Roughness", "d3_roughness", 0.5, 0.0..=100.0);
        cx.num(ui, "Shine", "d3_shine", 0.5, 0.0..=100.0);
        cx.num(ui, "Metal", "d3_metal", 0.5, 0.0..=100.0);
        cx.choice(ui, "Texture", "d3_texture", graphic::three_d::TEXTURE_OPTS);
        ui.add_enabled_ui(cx.n("d3_texture") != 0, |ui| {
            cx.num(ui, "Texture Amount", "d3_texture_amount", 0.5, 0.0..=100.0);
            cx.num(ui, "Texture Scale", "d3_texture_scale", 1.0, 1.0..=1000.0);
        });
    });
    section(ui, cx, "Light 1", None, true, |ui, cx| {
        cx.keyed(ui, "Angle", "d3_light_angle", 1.0, -3600.0..=3600.0);
        cx.keyed(ui, "Height", "d3_light_height", 0.5, -90.0..=90.0);
        cx.keyed(ui, "Intensity", "d3_light_strength", 0.5, 0.0..=1000.0);
        cx.solid_color(ui, "Color", "d3_light_color");
    });
    section(ui, cx, "Light 2", None, true, |ui, cx| {
        cx.keyed(ui, "Angle", "d3_light2_angle", 1.0, -3600.0..=3600.0);
        cx.keyed(ui, "Height", "d3_light2_height", 0.5, -90.0..=90.0);
        cx.keyed(ui, "Intensity", "d3_light2_strength", 0.5, 0.0..=1000.0);
        cx.solid_color(ui, "Color", "d3_light2_color");
    });
    section(ui, cx, "Light From Everywhere", None, true, |ui, cx| {
        cx.keyed(ui, "Intensity", "d3_ambient", 0.5, 0.0..=1000.0);
    });
    ui.add_space(6.0);
    let r = ui.button("Reset 3D settings");
    cx.auto(ui, "d3_reset", r.rect, "Reset 3D settings");
    if r.clicked() {
        cx.actions.push(("graphics.animate3d".into(), json!({"clip": cx.clip.0, "layer": cx.layer, "preset": "reset"})));
    }
    play
}

/// The Animate tab: ready-made moves, then everything they are made of, to set and keyframe by hand.
/// Returns whether a move was just put on (to be played).
fn animate_tab(ui: &mut egui::Ui, cx: &mut Cx, pick: &mut MovePick) -> bool {
    let mut play = false;
    let moves = filmcraft_engine::graphics::ANIMATE_3D_PRESETS;
    section(ui, cx, "Ready-Made Moves", None, true, |ui, cx| {
        ui.horizontal(|ui| {
            cx.label(ui, "Takes (seconds)");
            let r = ui.add(egui::DragValue::new(&mut pick.seconds).speed(0.05).range(0.1..=60.0));
            cx.autos.push(("titler.anim.seconds".into(), r.rect, "Takes".into()));
        });
        ui.horizontal(|ui| {
            cx.label(ui, "Also leave");
            let r = ui.checkbox(&mut pick.out, "");
            cx.autos.push(("titler.anim.out".into(), r.rect, "Also leave the same way".into()));
            r.on_hover_text("At the end of the title it goes out the way it came in");
        });
        ui.label(RichText::new("Click a move to put it on and play it.").color(cx.t.text_faint).size(11.5));
        ui.add_space(2.0);
        let items: Vec<_> = moves.iter().map(|(id, name)| (format!("titler.anim.move.{id}"), (*name).to_string(), None)).collect();
        if let Some((id, _)) = tiles(ui, cx, &items, 92.0).and_then(|i| moves.get(i)) {
            cx.run("graphics.animate3d", json!({"preset": id, "seconds": pick.seconds, "out": pick.out}));
            play = true;
        }
        let none = ui.button("Remove animation");
        cx.autos.push(("titler.anim.none".into(), none.rect, "Remove animation".into()));
        if none.clicked() {
            cx.run("graphics.animate3d", json!({"preset": "none"}));
        }
    });
    if !cx.b(graphic::three_d::THREE_D) {
        ui.label(RichText::new("Applying a move turns this text into 3D text.").color(cx.t.text_faint).size(11.5));
        return play;
    }
    ui.label(
        RichText::new("By hand: pick a time on the bar under the picture, click a diamond, change the value, pick another time and change it again.")
            .color(cx.t.text_faint)
            .size(11.5),
    );
    section(ui, cx, "Letters", None, true, |ui, cx| {
        cx.keyed(ui, "Progress", "d3_progress", 0.5, 0.0..=100.0);
        cx.choice(ui, "Order", "d3_order", graphic::three_d::ORDER_OPTS);
        cx.choice(ui, "Easing", "d3_ease", graphic::three_d::EASE_OPTS);
        cx.keyed(ui, "One by One", "d3_stagger", 0.5, 0.0..=100.0);
    });
    section(ui, cx, "Where Letters Start", None, true, |ui, cx| {
        cx.keyed(ui, "Right", "d3_from_x", 2.0, -10_000.0..=10_000.0);
        cx.keyed(ui, "Down", "d3_from_y", 2.0, -10_000.0..=10_000.0);
        cx.keyed(ui, "Away", "d3_from_z", 2.0, -10_000.0..=10_000.0);
        cx.keyed(ui, "Tilt", "d3_from_tilt", 1.0, -36_000.0..=36_000.0);
        cx.keyed(ui, "Swivel", "d3_from_swivel", 1.0, -36_000.0..=36_000.0);
        cx.keyed(ui, "Spin", "d3_from_spin", 1.0, -36_000.0..=36_000.0);
        cx.keyed(ui, "Size %", "d3_from_scale", 0.5, 0.0..=1000.0);
        cx.keyed(ui, "Opacity", "d3_from_opacity", 0.5, 0.0..=100.0);
        cx.keyed(ui, "Scatter", "d3_scatter", 2.0, 0.0..=10_000.0);
        cx.keyed(ui, "Scatter Turn", "d3_scatter_turn", 1.0, 0.0..=3600.0);
    });
    section(ui, cx, "Move the Whole Title", None, false, |ui, cx| {
        let at = match pv(cx.e, "position", cx.mt) {
            ParamValue::Vec2(v) => {
                [if v.x.is_nan() { f64::from(cx.canvas.0) / 2.0 } else { v.x }, if v.y.is_nan() { f64::from(cx.canvas.1) / 2.0 } else { v.y }]
            }
            _ => [0.0; 2],
        };
        for (axis, label) in ["X Position", "Y Position"].into_iter().enumerate() {
            let mut v = at[axis];
            ui.horizontal(|ui| {
                cx.label(ui, label);
                if ui.add(egui::DragValue::new(&mut v).speed(1.0)).changed() {
                    let p = if axis == 0 { [v, at[1]] } else { [at[0], v] };
                    cx.set("position", json!(p), true);
                }
                // one keyframe holds both
                if axis == 0 {
                    cx.key_button(ui, "position");
                }
            });
        }
        cx.keyed(ui, "Distance", "d3_distance", 2.0, -10_000.0..=10_000.0);
        cx.keyed(ui, "Tilt", "d3_tilt", 0.5, -3600.0..=3600.0);
        cx.keyed(ui, "Swivel", "d3_swivel", 0.5, -3600.0..=3600.0);
        cx.keyed(ui, "Rotation", "rotation", 0.5, -3600.0..=3600.0);
        cx.keyed(ui, "Scale", "scale", 0.5, 0.0..=10_000.0);
        cx.keyed(ui, "Opacity", "opacity", 0.5, 0.0..=100.0);
    });
    play
}

/// Width and Height in canvas pixels, as the object is drawn (its own size times its scale).
fn size_rows(ui: &mut egui::Ui, cx: &mut Cx) {
    let Some(spec) = graphic::eval_layer(cx.e, cx.mt, cx.canvas) else { return };
    let lb = filmcraft_render::graphic_clip::layer_local_bounds(&spec);
    let (w0, h0) = (f64::from(lb[2] - lb[0]).max(0.0), f64::from(lb[3] - lb[1]).max(0.0));
    let (sx, sy) = (spec.transform.scale.x.abs(), spec.transform.scale.y.abs());
    let mut width = w0 * sx;
    let mut height = h0 * sy;
    ui.horizontal(|ui| {
        cx.label(ui, "Width");
        if ui.add_enabled(w0 > 0.0, egui::DragValue::new(&mut width).speed(1.0).range(0.0..=100_000.0)).changed() && w0 > 0.0 {
            // a width of its own: Uniform Scale off, Scale Width = the new width over the object's own
            cx.set("uniform_scale", json!(false), false);
            cx.set("scale_width", json!(width / w0 * 100.0), true);
        }
    });
    ui.horizontal(|ui| {
        cx.label(ui, "Height");
        if ui.add_enabled(h0 > 0.0, egui::DragValue::new(&mut height).speed(1.0).range(0.0..=100_000.0)).changed() && h0 > 0.0 {
            cx.set("uniform_scale", json!(false), false);
            cx.set("scale", json!(height / h0 * 100.0), true);
        }
    });
}

fn text_rows(ui: &mut egui::Ui, cx: &mut Cx) {
    let (clip, layer, t) = (cx.clip, cx.layer, cx.t);
    let mut text = cx.s("text");
    ui.label(RichText::new("Text (type here or double-click it in the picture)").color(t.text_dim).size(11.5));
    let field = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(2).desired_width(ui.available_width()));
    crate::widgets::accessible_name(field.clone(), "Title text");
    if field.changed() {
        cx.actions.push(("graphics.setText".into(), json!({"clip": clip.0, "layer": layer, "text": text, "merge": true})));
    }
    TEXT_FIELD_RECT.with(|r| r.set(Some((field.rect, text))));
    let family = cx.s("font");
    let families = filmcraft_text::picker_families();
    let styles_of = |fam: &str| families.iter().find(|(f, _)| f == fam).map(|(_, s)| s.clone()).unwrap_or_default();
    ui.horizontal(|ui| {
        cx.label(ui, "Font Family");
        craft_ui::ComboBox::from_id_salt("titler-font").width(150.0).selected_text(family.clone()).show_ui(ui, |ui| {
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (f, _) in &families {
                    if ui.selectable_label(*f == family, f).clicked() {
                        cx.set("font", json!(f), false);
                    }
                }
            });
        });
    });
    let cur_style = cx.s("font_style");
    ui.horizontal(|ui| {
        cx.label(ui, "Font Style");
        craft_ui::ComboBox::from_id_salt("titler-fontstyle").width(150.0).selected_text(cur_style.clone()).show_ui(ui, |ui| {
            for s in styles_of(&family) {
                if ui.selectable_label(s == cur_style, &s).clicked() {
                    cx.set("font_style", json!(s), false);
                }
            }
        });
    });
    cx.num(ui, "Font Size", "size", 0.5, 1.0..=2000.0);
    cx.num(ui, "Leading", "leading", 0.5, -500.0..=2000.0);
    cx.check(ui, "Kerning", "kerning");
    cx.num(ui, "Tracking", "tracking", 1.0, -1000.0..=10_000.0);
    cx.num(ui, "Baseline Shift", "baseline_shift", 0.5, -5000.0..=5000.0);
    cx.check(ui, "Slant", "faux_italic");
    cx.choice(ui, "Capitals", "caps", graphic::CAPS_OPTS);
    cx.check(ui, "Underline", "underline");
    cx.choice(ui, "Alignment", "align", graphic::ALIGN_OPTS);
}

thread_local! {
    /// Where the title's Text field is drawn this frame, and what it holds (for the automation id `titler.text`).
    static TEXT_FIELD_RECT: std::cell::Cell<Option<(egui::Rect, String)>> = const { std::cell::Cell::new(None) };
}

/// The Text field drawn by the last [`show`], for the automation registry.
pub(super) fn take_text_field() -> Option<(egui::Rect, String)> {
    TEXT_FIELD_RECT.with(std::cell::Cell::take)
}

/// Strokes: Inner Strokes / Outer Strokes with an Add link each, then the strokes the object has (up to two).
fn strokes(ui: &mut egui::Ui, cx: &mut Cx) {
    let link = |ui: &mut egui::Ui, text: &str| {
        ui.add(egui::Label::new(RichText::new(text).color(Color32::from_rgb(0x4f, 0x8f, 0xff)).underline()).sense(egui::Sense::click())).clicked()
    };
    let slots = ["stroke", "stroke2"];
    let free = slots.iter().find(|s| !cx.b(s)).copied();
    for (label, kind) in [("Inner Strokes", 2u32), ("Outer Strokes", 0)] {
        ui.horizontal(|ui| {
            cx.label(ui, label);
            if link(ui, "Add")
                && let Some(slot) = free
            {
                let ty = format!("{slot}_type");
                cx.actions.push(("graphics.set".into(), json!({"clip": cx.clip.0, "layer": cx.layer, "props": {slot: true, ty: kind}, "merge": false})));
            }
        });
    }
    for slot in slots {
        if !cx.b(slot) {
            continue;
        }
        let ty = cx.n(&format!("{slot}_type"));
        let name = match ty {
            2 => "Inner Stroke",
            1 => "Center Stroke",
            _ => "Outer Stroke",
        };
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).strong().color(cx.t.text));
            if link(ui, "Delete") {
                cx.set(slot, json!(false), false);
            }
        });
        cx.choice(ui, "Type", &format!("{slot}_type"), graphic::STROKE_OPTS);
        cx.num(ui, "Size", &format!("{slot}_width"), 0.25, 0.0..=1000.0);
        cx.color(ui, "Color", &format!("{slot}_color"));
    }
}
