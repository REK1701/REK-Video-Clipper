//! Effect Controls of the two layers the Framing track burns onto the picture: the timeline timecode and a scene label.
//! They are laid out as a clip's are: Motion (Position, Scale, Rotation), Opacity, then the Text (font, size, colour, box,
//! outline) and where it is Placed. A Position, Scale, Rotation or Opacity is a number to drag or type, as for any clip.
//!
//! The timecode's settings are `framing.setTimecode`, a scene label's `captions.setCaptionStyle` (laid over its track's
//! look; the reset arrows clear them back to it). Every control registers `properties.timecode.*` or `properties.scene.*`.

use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{Caption, CaptionAlign, CaptionAnchor, CaptionFraming, CaptionStyle, ClipId, OverlayMotion, Sequence};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;
use crate::widgets::HotNumberOptions;

const ROW_H: f32 = 22.0;
const HEAD_H: f32 = 24.0;

/// What the controls edit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// The timeline timecode of the active sequence.
    Timecode,
    /// A scene label (a caption on a scene label track).
    Scene(ClipId),
}

/// Everything the controls show, whichever layer it is.
struct Look {
    font: String,
    size: f32,
    color: [u8; 4],
    background: bool,
    outline: f32,
    outline_color: [u8; 4],
    motion: OverlayMotion,
}

impl Look {
    fn of_style(st: &CaptionStyle) -> Self {
        Look {
            font: st.font.clone(),
            size: st.size,
            color: st.color,
            background: st.background,
            outline: st.outline,
            outline_color: st.outline_color,
            motion: st.motion,
        }
    }
}

/// The controls for the timecode of the active sequence, in the Effect Controls pane when it is picked in the Timeline.
pub fn timecode_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    panel(app, ui, rect, Target::Timecode);
}

fn panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, target: Target) {
    let t = app.tokens;
    let mut actions: Vec<(String, Value)> = Vec::new();
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 6.0))).id_salt("ec-overlay"));
    let (hr, _) = bui.allocate_exact_size(vec2(bui.available_width(), 22.0), Sense::hover());
    let pill = Rect::from_min_size(hr.min, vec2(hr.width().min(300.0), 22.0));
    bui.painter().rect_filled(pill, 4.0, t.pill_active_bg);
    let name = match target {
        Target::Timecode => tl!("Timecode"),
        Target::Scene(_) => tl!("Scene label"),
    };
    bui.painter().text(pos2(pill.min.x + 8.0, pill.center().y), Align2::LEFT_CENTER, name, Tokens::ui(11.5), t.text);
    bui.add_space(4.0);
    egui::ScrollArea::vertical().id_salt("ec-overlay-scroll").auto_shrink([false, false]).show(&mut bui, |bui| {
        sections(app, bui, target, &mut actions);
    });
    run(app, ui, actions);
}

/// The sections, one under the other.
pub fn sections(app: &mut FilmcraftApp, ui: &mut egui::Ui, target: Target, actions: &mut Vec<(String, Value)>) {
    let project = app.session.project.clone();
    let Some(seq) = app.session.state.active_sequence.and_then(|id| project.sequence(id)) else { return };
    let (look, caption) = match target {
        Target::Timecode => {
            let tc = &seq.framing.timecode;
            (
                Look {
                    font: tc.font.clone(),
                    size: tc.size,
                    color: tc.color,
                    background: tc.background,
                    outline: tc.outline,
                    outline_color: tc.outline_color,
                    motion: tc.motion,
                },
                None,
            )
        }
        Target::Scene(id) => {
            let Some((track, c)) = seq.find_caption(id) else { return };
            let Some(track) = seq.caption_track(track) else { return };
            (Look::of_style(&c.style.apply(&track.style)), Some((c.clone(), track.style.clone())))
        }
    };
    let prefix = if target == Target::Timecode { "timecode" } else { "scene" };
    let cmd = Cmd { target, prefix };
    if target == Target::Timecode {
        // the switch that shows it
        let on = seq.framing.timecode.enabled;
        let mut v = on;
        let r = ui.checkbox(&mut v, tl!("Show the timeline timecode"));
        app.auto.add("properties.timecode.enabled", r.rect, "Show Timeline Timecode");
        if r.changed() {
            actions.push(cmd.set("enabled", json!(v)));
        }
    }
    motion_section(app, ui, seq, &look, caption.as_ref().map(|c| &c.0), cmd, actions);
    text_section(app, ui, &look, cmd, actions);
    place_section(app, ui, seq, caption.as_ref(), cmd, actions);
    if let Some((c, _)) = &caption {
        ui.add_space(4.0);
        let r = ui.add_enabled(!c.style.is_empty(), egui::Button::new(tl!("Use track look")));
        app.auto.add("properties.scene.reset", r.rect, "Use track look");
        if r.clicked() {
            actions.push(("captions.setCaptionStyle".into(), json!({"caption": c.id.0, "reset": true})));
        }
    }
}

/// How a setting becomes a command for the layer.
#[derive(Clone, Copy)]
struct Cmd {
    target: Target,
    prefix: &'static str,
}

impl Cmd {
    fn set(&self, key: &str, v: Value) -> (String, Value) {
        match self.target {
            Target::Timecode => ("framing.setTimecode".into(), json!({ key: v })),
            Target::Scene(id) => ("captions.setCaptionStyle".into(), json!({"caption": id.0, key: v})),
        }
    }

    /// Several settings in one command.
    fn set_many(&self, kv: &[(&str, Value)]) -> (String, Value) {
        let mut m = serde_json::Map::new();
        for (k, v) in kv {
            m.insert((*k).to_string(), v.clone());
        }
        match self.target {
            Target::Timecode => ("framing.setTimecode".into(), Value::Object(m)),
            Target::Scene(id) => {
                m.insert("caption".into(), json!(id.0));
                ("captions.setCaptionStyle".into(), Value::Object(m))
            }
        }
    }

    /// Back to the default Motion and Opacity.
    fn reset_motion(&self) -> (String, Value) {
        match self.target {
            Target::Timecode => self.set("resetMotion", json!(true)),
            Target::Scene(_) => self.set_many(&[("offset", Value::Null), ("scale", Value::Null), ("rotation", Value::Null), ("opacity", Value::Null)]),
        }
    }
}

/// A section's header, as the effect rows of a clip: an arrow that opens it, and an arrow that resets it.
fn header(app: &mut FilmcraftApp, ui: &mut egui::Ui, name: &'static str, prefix: &str, reset: bool) -> (bool, bool) {
    let t = app.tokens;
    let key = format!("overlay:{prefix}:{name}");
    let open = !app.ui.collapsed_fx.contains(&key);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEAD_H), Sense::click());
    ui.painter().line_segment([r.left_top(), r.right_top()], Stroke::new(1.0, t.separator));
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.min.x + 10.0, r.center().y), vec2(10.0, 10.0)),
        if open { Icon::ChevronDown } else { Icon::ChevronRight },
        t.text_dim,
    );
    ui.painter().text(pos2(r.min.x + 28.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(name), Tokens::semibold(12.0), t.text);
    app.auto.add(&format!("properties.{prefix}.section.{}", name.to_ascii_lowercase()), r, name);
    let mut reset_clicked = false;
    if reset {
        let rr = Rect::from_center_size(pos2(r.max.x - 14.0, r.center().y), vec2(16.0, 16.0));
        let rresp = ui.interact(rr, egui::Id::unique(("overlay-reset", prefix, name)), Sense::click()).on_hover_text(tl!("Reset Effect"));
        icons::paint(ui.painter(), rr.shrink(2.0), Icon::Reset, if rresp.hovered() { t.text } else { t.text_dim });
        app.auto.add(&format!("properties.{prefix}.reset.{}", name.to_ascii_lowercase()), rr, "Reset");
        reset_clicked = rresp.clicked();
        if resp.clicked() && !reset_clicked {
            toggle(app, key);
        }
    } else if resp.clicked() {
        toggle(app, key);
    }
    (open, reset_clicked)
}

fn toggle(app: &mut FilmcraftApp, key: String) {
    if app.ui.collapsed_fx.contains(&key) {
        app.ui.collapsed_fx.retain(|k| *k != key);
    } else {
        app.ui.collapsed_fx.push(key);
    }
}

/// A row of a section: the label at the left, the space for the controls from half way.
fn row(app: &FilmcraftApp, ui: &mut egui::Ui, label: &str) -> egui::Ui {
    let t = app.tokens;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    ui.painter().text(pos2(r.min.x + 28.0, r.center().y), Align2::LEFT_CENTER, label, Tokens::ui(12.0), t.text);
    // a column of their own, narrow enough that three choices still fit in a narrow panel
    let vx = r.min.x + (r.width() * 0.3).clamp(96.0, 150.0);
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(vx, r.min.y), pos2(r.max.x - 8.0, r.max.y)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    )
}

/// One number of a row. `Some(new)` when it was changed.
fn number(app: &FilmcraftApp, ui: &mut egui::Ui, label: &str, id: &str, v: f64, speed: f64, range: (f64, f64), decimals: usize, unit: &str) -> Option<f64> {
    let t = app.tokens;
    crate::widgets::hot_number(ui, label, egui::Id::unique(("overlay-number", id)), v, HotNumberOptions::new(speed, range, decimals, unit, &t)).1
}

fn motion_section(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    seq: &Sequence,
    look: &Look,
    caption: Option<&Caption>,
    cmd: Cmd,
    actions: &mut Vec<(String, Value)>,
) {
    let m = look.motion;
    let (fw, fh) = (seq.settings.width.max(1) as f32, seq.settings.height.max(1) as f32);
    let centre = match cmd.target {
        Target::Timecode => filmcraft_render::framing::timecode_centre(seq, fw as usize, fh as usize),
        Target::Scene(_) => caption.and_then(|c| filmcraft_render::scene_label_centre(seq, c.id, fw as usize, fh as usize)),
    }
    .unwrap_or([fw / 2.0, fh / 2.0]);
    let (open, reset) = header(app, ui, "Motion", cmd.prefix, !m.is_neutral());
    if reset {
        actions.push(cmd.reset_motion());
    }
    if open {
        let mut ro = row(app, ui, tl!("Position"));
        let nx = number(app, &mut ro, "Position X", &format!("{}-px", cmd.prefix), centre[0] as f64, 1.0, (-100_000.0, 100_000.0), 1, "");
        ro.add_space(10.0);
        let ny = number(app, &mut ro, "Position Y", &format!("{}-py", cmd.prefix), centre[1] as f64, 1.0, (-100_000.0, 100_000.0), 1, "");
        app.auto.add(&format!("properties.{}.position", cmd.prefix), ro.min_rect(), "Position");
        if nx.is_some() || ny.is_some() {
            // moving the middle by so many pixels moves the offset by that share of the frame
            let ox = m.offset[0] + (nx.map_or(centre[0], |v| v as f32) - centre[0]) / fw;
            let oy = m.offset[1] + (ny.map_or(centre[1], |v| v as f32) - centre[1]) / fh;
            actions.push(cmd.set("offset", json!([ox, oy])));
        }
        let mut ro = row(app, ui, tl!("Scale"));
        if let Some(v) = number(app, &mut ro, "Scale", &format!("{}-scale", cmd.prefix), m.scale as f64, 0.5, (1.0, OverlayMotion::MAX_SCALE as f64), 0, " %") {
            actions.push(cmd.set("scale", json!(v)));
        }
        app.auto.add(&format!("properties.{}.scale", cmd.prefix), ro.min_rect(), "Scale");
        let mut ro = row(app, ui, tl!("Rotation"));
        if let Some(v) = number(app, &mut ro, "Rotation", &format!("{}-rot", cmd.prefix), m.rotation as f64, 0.5, (-36000.0, 36000.0), 1, " °") {
            actions.push(cmd.set("rotation", json!(v)));
        }
        app.auto.add(&format!("properties.{}.rotation", cmd.prefix), ro.min_rect(), "Rotation");
    }
    let (open, reset) = header(app, ui, "Opacity", cmd.prefix, (m.opacity - 100.0).abs() > f32::EPSILON);
    if reset {
        actions.push(cmd.set("opacity", if cmd.target == Target::Timecode { json!(100.0) } else { Value::Null }));
    }
    if open {
        let mut ro = row(app, ui, tl!("Opacity"));
        if let Some(v) = number(app, &mut ro, "Opacity", &format!("{}-opacity", cmd.prefix), m.opacity as f64, 0.5, (0.0, 100.0), 0, " %") {
            actions.push(cmd.set("opacity", json!(v)));
        }
        app.auto.add(&format!("properties.{}.opacity", cmd.prefix), ro.min_rect(), "Opacity");
    }
}

fn text_section(app: &mut FilmcraftApp, ui: &mut egui::Ui, look: &Look, cmd: Cmd, actions: &mut Vec<(String, Value)>) {
    let (open, _) = header(app, ui, "Text", cmd.prefix, false);
    if !open {
        return;
    }
    let prefix = cmd.prefix;
    // font
    let mut ro = row(app, ui, tl!("Font"));
    let r = craft_ui::ComboBox::from_id_salt(("overlay-font", prefix)).selected_text(&look.font).width(ro.available_width().min(240.0)).height(400.0).show_ui(
        &mut ro,
        |ui| {
            if !filmcraft_text::fonts::system_scanned() {
                filmcraft_text::fonts::scan_system();
            }
            // names starting with '.' are macOS-private system faces
            for (f, _) in filmcraft_text::picker_families().into_iter().filter(|(f, _)| !f.starts_with('.')) {
                let resp = ui.selectable_label(f.eq_ignore_ascii_case(&look.font), &f);
                let visible = resp.rect.intersect(ui.clip_rect());
                if visible.is_positive() {
                    app.auto.add(&format!("properties.{prefix}.font.option.{f}"), visible, &f);
                }
                if resp.clicked() {
                    actions.push(cmd.set("font", json!(f)));
                }
            }
        },
    );
    crate::widgets::accessible_name(r.response.clone(), "Font");
    app.auto.add(&format!("properties.{prefix}.font"), r.response.rect, "Font");

    let mut ro = row(app, ui, tl!("Size"));
    if let Some(v) = number(app, &mut ro, "Size", &format!("{prefix}-size"), look.size as f64, 0.5, (6.0, 300.0), 0, " px") {
        actions.push(cmd.set("size", json!(v)));
    }
    app.auto.add(&format!("properties.{prefix}.size"), ro.min_rect(), "Size");

    let mut ro = row(app, ui, tl!("Fill"));
    let mut col = Color32::from_rgba_unmultiplied(look.color[0], look.color[1], look.color[2], look.color[3]);
    let resp = egui::color_picker::color_edit_button_srgba(&mut ro, &mut col, egui::color_picker::Alpha::OnlyBlend);
    app.auto.add(&format!("properties.{prefix}.color"), resp.rect, "Fill colour");
    if resp.changed() {
        actions.push(cmd.set("color", json!(col.to_srgba_unmultiplied())));
    }
    let mut bg = look.background;
    let resp = ro.checkbox(&mut bg, tl!("Box"));
    app.auto.add(&format!("properties.{prefix}.background"), resp.rect, "Box behind the text");
    if resp.changed() {
        actions.push(cmd.set("background", json!(bg)));
    }

    let mut ro = row(app, ui, tl!("Outline"));
    if let Some(v) = number(app, &mut ro, "Outline", &format!("{prefix}-outline"), look.outline as f64, 0.1, (0.0, 40.0), 1, " px") {
        actions.push(cmd.set("outline", json!(v)));
    }
    app.auto.add(&format!("properties.{prefix}.outline"), ro.min_rect(), "Outline");
    ro.add_space(8.0);
    let mut oc = Color32::from_rgba_unmultiplied(look.outline_color[0], look.outline_color[1], look.outline_color[2], look.outline_color[3]);
    let resp = egui::color_picker::color_edit_button_srgba(&mut ro, &mut oc, egui::color_picker::Alpha::OnlyBlend);
    app.auto.add(&format!("properties.{prefix}.outlineColor"), resp.rect, "Outline colour");
    if resp.changed() {
        actions.push(cmd.set("outlineColor", json!(oc.to_srgba_unmultiplied())));
    }
}

fn place_section(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    seq: &Sequence,
    caption: Option<&(Caption, CaptionStyle)>,
    cmd: Cmd,
    actions: &mut Vec<(String, Value)>,
) {
    let (open, _) = header(app, ui, "Placement", cmd.prefix, false);
    if !open {
        return;
    }
    let prefix = cmd.prefix;
    // a row of choices: `(selected, name, text)`; picking one sends `key: name`
    let choice = |app: &mut FilmcraftApp, ui: &mut egui::Ui, label: &str, items: &[(bool, &str, &str)], key: &str, actions: &mut Vec<(String, Value)>| {
        let mut ro = row(app, ui, label);
        ro.spacing_mut().item_spacing.x = 3.0;
        ro.spacing_mut().button_padding.x = 4.0;
        for (on, name, text) in items {
            let resp = ro.selectable_label(*on, *text);
            app.auto.add(&format!("properties.{prefix}.{key}.{name}"), resp.rect, name);
            if resp.clicked() {
                actions.push(cmd.set(key, json!(name)));
            }
        }
    };
    match caption {
        None => {
            let tc = &seq.framing.timecode;
            let p = tc.position;
            let is_top = p.is_top();
            // the six corners and edges it can be set to, where they sit on the picture
            for (top, label) in [(true, tl!("Top")), (false, tl!("Bottom"))] {
                let names = if top { ["topLeft", "topCenter", "topRight"] } else { ["bottomLeft", "bottomCenter", "bottomRight"] };
                let texts = [tl!("Left"), tl!("Centre"), tl!("Right")];
                let items: Vec<(bool, &str, &str)> = names.iter().zip(texts).map(|(n, x)| ((is_top == top) && p.name() == *n, *n, x)).collect();
                choice(app, ui, label, &items, "position", actions);
            }
            let mut ro = row(app, ui, tl!("In the bars"));
            let mut inside = tc.inside_bars;
            let resp = ro.checkbox(&mut inside, tl!("Centre it in the bar when there is one"));
            app.auto.add("properties.timecode.insideBars", resp.rect, "Timecode Inside Bars");
            if resp.changed() {
                actions.push(cmd.set("insideBars", json!(inside)));
            }
        }
        Some((c, track)) => {
            let st = c.style.apply(track);
            choice(
                app,
                ui,
                tl!("Position"),
                &[
                    (st.anchor == CaptionAnchor::Top, "top", tl!("Top")),
                    (st.anchor == CaptionAnchor::Middle, "middle", tl!("Middle")),
                    (st.anchor == CaptionAnchor::Bottom, "bottom", tl!("Bottom")),
                ],
                "anchor",
                actions,
            );
            choice(
                app,
                ui,
                tl!("Align"),
                &[
                    (st.align == CaptionAlign::Left, "left", tl!("Left")),
                    (st.align == CaptionAlign::Center, "center", tl!("Centre")),
                    (st.align == CaptionAlign::Right, "right", tl!("Right")),
                ],
                "align",
                actions,
            );
            choice(
                app,
                ui,
                tl!("Bars"),
                &[
                    (st.framing == CaptionFraming::Free, "free", tl!("Free")),
                    (st.framing == CaptionFraming::InsideBars, "insideBars", tl!("In")),
                    (st.framing == CaptionFraming::AboveBars, "aboveBars", tl!("Above")),
                ],
                "framing",
                actions,
            );
            let mut ro = row(app, ui, tl!("Up/down"));
            let mut up = st.margin as f64 * 100.0;
            if let Some(v) = number(app, &mut ro, "Distance from the edge", "scene-margin", up, 0.2, (0.0, 45.0), 1, " %") {
                up = v;
                actions.push(cmd.set("margin", json!(up / 100.0)));
            }
            app.auto.add("properties.scene.margin", ro.min_rect(), "Scene label distance from the edge");
        }
    }
}

fn run(app: &mut FilmcraftApp, ui: &egui::Ui, actions: Vec<(String, Value)>) {
    let ctx = ui.ctx().clone();
    for (cmd, p) in actions {
        if let Err(e) = crate::menus::invoke(app, &ctx, &cmd, p) {
            app.ui.status = e;
        }
    }
}
