//! The look controls of the Scene label editor (in the Effect Controls pane): font, size, colour, box, outline, alignment,
//! position, distance from the edge and where it sits against the Framing bars, for the one selected label. Each change is a
//! `captions.setCaptionStyle` on that label, laid over the track's look; "Use track look" clears them.

use egui::{Color32, vec2};
use filmcraft_project::{Caption, CaptionAlign, CaptionAnchor, CaptionFraming, CaptionStyle};
use serde_json::{Value, json};

use crate::FilmcraftApp;

/// The controls for `c`, whose look is its own settings over `track` (the scene track's style). Commands go to `actions`.
pub fn controls(app: &mut FilmcraftApp, ui: &mut egui::Ui, c: &Caption, track: &CaptionStyle, actions: &mut Vec<(String, Value)>) {
    let t = app.tokens;
    let st = c.style.apply(track);
    let id = c.id.0;
    let set = |actions: &mut Vec<(String, Value)>, key: &str, v: Value| {
        let mut p = serde_json::Map::new();
        p.insert("caption".into(), json!(id));
        p.insert(key.into(), v);
        actions.push(("captions.setCaptionStyle".into(), Value::Object(p)));
    };
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tl!("Look")).size(12.0).color(t.text_dim));
    ui.add_space(2.0);

    // font
    let r =
        craft_ui::ComboBox::from_id_salt(("scene-font", id)).selected_text(&st.font).width(ui.available_width().min(240.0)).height(400.0).show_ui(ui, |ui| {
            if !filmcraft_text::fonts::system_scanned() {
                filmcraft_text::fonts::scan_system();
            }
            // names starting with '.' are macOS-private system faces
            for (f, _) in filmcraft_text::families().into_iter().filter(|(f, _)| !f.starts_with('.')) {
                let resp = ui.selectable_label(f.eq_ignore_ascii_case(&st.font), &f);
                let visible = resp.rect.intersect(ui.clip_rect());
                if visible.is_positive() {
                    app.auto.add(&format!("properties.scene.font.option.{f}"), visible, &f);
                }
                if resp.clicked() {
                    set(actions, "font", json!(f));
                }
            }
        });
    crate::widgets::accessible_name(r.response.clone(), "Scene label font");
    app.auto.add("properties.scene.font", r.response.rect, "Scene label font");

    // size, colour, box
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let mut size = st.size;
        let resp = ui.add(crate::widgets::number_drag(&mut size).range(8.0..=200.0).speed(0.5).suffix(" px"));
        app.auto.add("properties.scene.size", resp.rect, "Scene label size");
        // a drag ended by Escape keeps the size it had (#580)
        let escaped = resp.drag_stopped() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !escaped && (resp.drag_stopped() || (resp.changed() && !resp.dragged())) {
            set(actions, "size", json!(size));
        }
        let mut col = Color32::from_rgba_unmultiplied(st.color[0], st.color[1], st.color[2], st.color[3]);
        let resp = egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::Opaque);
        app.auto.add("properties.scene.color", resp.rect, "Scene label colour");
        if resp.changed() {
            set(actions, "color", json!(col.to_srgba_unmultiplied()));
        }
        let mut bg = st.background;
        let resp = ui.checkbox(&mut bg, tl!("Box"));
        app.auto.add("properties.scene.background", resp.rect, "Scene label box");
        if resp.changed() {
            set(actions, "background", json!(bg));
        }
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(64.0, 22.0), egui::Label::new(egui::RichText::new(tl!("Outline")).size(12.0).color(t.text_dim)));
        let mut outline = st.outline;
        let resp = ui.add(crate::widgets::number_drag(&mut outline).range(0.0..=20.0).speed(0.1).suffix(" px"));
        app.auto.add("properties.scene.outline", resp.rect, "Scene label outline");
        let escaped = resp.drag_stopped() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !escaped && (resp.drag_stopped() || (resp.changed() && !resp.dragged())) {
            set(actions, "outline", json!(outline));
        }
    });

    // place: across, up and down, and against the bars
    let choice =
        |ui: &mut egui::Ui, app: &mut FilmcraftApp, label: &str, items: &[(bool, &str, &str)], prefix: &str, actions: &mut Vec<(String, Value)>, key: &str| {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(64.0, 22.0), egui::Label::new(egui::RichText::new(label).size(12.0).color(app.tokens.text_dim)));
                for (on, name, text) in items {
                    let resp = ui.selectable_label(*on, *text);
                    app.auto.add(&format!("properties.scene.{prefix}.{name}"), resp.rect, name);
                    if resp.clicked() {
                        let mut p = serde_json::Map::new();
                        p.insert("caption".into(), json!(id));
                        p.insert(key.into(), json!(name));
                        actions.push(("captions.setCaptionStyle".into(), Value::Object(p)));
                    }
                }
            });
        };
    choice(
        ui,
        app,
        tl!("Position"),
        &[
            (st.anchor == CaptionAnchor::Top, "top", tl!("Top")),
            (st.anchor == CaptionAnchor::Middle, "middle", tl!("Middle")),
            (st.anchor == CaptionAnchor::Bottom, "bottom", tl!("Bottom")),
        ],
        "anchor",
        actions,
        "anchor",
    );
    choice(
        ui,
        app,
        tl!("Align"),
        &[
            (st.align == CaptionAlign::Left, "left", tl!("Left")),
            (st.align == CaptionAlign::Center, "center", tl!("Centre")),
            (st.align == CaptionAlign::Right, "right", tl!("Right")),
        ],
        "align",
        actions,
        "align",
    );
    choice(
        ui,
        app,
        tl!("Bars"),
        &[
            (st.framing == CaptionFraming::Free, "free", tl!("Free")),
            (st.framing == CaptionFraming::InsideBars, "insideBars", tl!("In")),
            (st.framing == CaptionFraming::AboveBars, "aboveBars", tl!("Above")),
        ],
        "framing",
        actions,
        "framing",
    );
    ui.horizontal(|ui| {
        ui.add_sized(vec2(64.0, 22.0), egui::Label::new(egui::RichText::new(tl!("Up/down")).size(12.0).color(t.text_dim)));
        let mut up = st.margin * 100.0;
        let resp = ui.add(crate::widgets::number_drag(&mut up).range(0.0..=45.0).speed(0.2).suffix(" %"));
        let resp = resp.on_hover_text(tl!("Distance from the edge, as a share of the picture height"));
        app.auto.add("properties.scene.margin", resp.rect, "Scene label distance from the edge");
        let escaped = resp.drag_stopped() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !escaped && (resp.drag_stopped() || (resp.changed() && !resp.dragged())) {
            set(actions, "margin", json!(up / 100.0));
        }
    });

    ui.add_space(4.0);
    let r = ui.add_enabled(!c.style.is_empty(), egui::Button::new(tl!("Use track look")));
    app.auto.add("properties.scene.reset", r.rect, "Use track look");
    if r.clicked() {
        actions.push(("captions.setCaptionStyle".into(), json!({"caption": id, "reset": true})));
    }
}
