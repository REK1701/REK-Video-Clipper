//! Sequence ▸ Captions ▸ Caption Looks… and the Captions tab's Looks… button: a floating window with the looks a caption
//! track can have (the ones that come with the program and the ones the user saved), each drawn as a small sample, and the
//! colour of each speaker's captions.
//!
//! Pointing at a look shows it on the Program monitor, on the captions at the playhead, without changing the project
//! ([`preview`]); clicking it puts it on the track (one undo step). The window stays open, beside the monitor, until it is
//! closed.
//!
//! Automation ids: `captionLooks.look.<name>` (the name in lower case, other characters as `-`), `captionLooks.delete.<name>`
//! (saved looks), `captionLooks.save.name`, `captionLooks.save`, `captionLooks.speaker.<name>`,
//! `captionLooks.speakers.auto`, `captionLooks.speakers.clear`, `captionLooks.close`.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{Color32, FontId, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{CaptionAlign, CaptionAnchor, CaptionLook, Project, TrackId};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::FilmcraftApp;

const TILE: egui::Vec2 = egui::vec2(124.0, 74.0);
/// Looks per row.
const COLUMNS: usize = 3;
/// A look seen this many frames ago is no longer pointed at (the window was closed or the pointer left).
const STALE_FRAMES: u64 = 2;

fn open_id() -> egui::Id {
    egui::Id::unique("caption-looks-open")
}

fn track_id() -> egui::Id {
    egui::Id::unique("caption-looks-track")
}

fn name_id() -> egui::Id {
    egui::Id::unique("caption-looks-save-name")
}

/// The name as an automation id part.
fn slug(name: &str) -> String {
    name.trim().chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect()
}

/// Open the window (the menu, the Looks… button, or an agent's `captions.showLooks`), for caption track `track` or the first one.
pub fn open(ctx: &egui::Context, track: Option<u64>) -> Result<Value, String> {
    ctx.data_mut(|m| {
        m.insert_temp(open_id(), true);
        m.insert_temp(track_id(), track.unwrap_or(0));
    });
    Ok(json!({"dialog": "captionLooks"}))
}

fn color(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

/// A look drawn small, on a stand-in for a picture.
fn paint_sample(ui: &egui::Ui, r: Rect, look: &CaptionLook) {
    let p = ui.painter_at(r);
    p.rect_filled(r, 4.0, Color32::from_rgb(58, 66, 78));
    p.rect_filled(Rect::from_min_max(pos2(r.min.x, r.center().y), r.max), 4.0, Color32::from_rgb(40, 46, 54));
    // the size relative to the default, within what fits the tile
    let px = (look.size / 54.0 * 12.0).clamp(8.0, 22.0);
    let font = FontId::proportional(px);
    let text = "Caption text";
    let galley = p.layout_no_wrap(text.into(), font.clone(), color(look.color));
    let pad = vec2(5.0, 2.0);
    let (w, h) = (galley.size().x + pad.x * 2.0, galley.size().y + pad.y * 2.0);
    let x = match look.align.unwrap_or(CaptionAlign::Center) {
        CaptionAlign::Left => r.min.x + 6.0,
        CaptionAlign::Center => r.center().x - w / 2.0,
        CaptionAlign::Right => r.max.x - 6.0 - w,
    };
    let y = match look.anchor.unwrap_or(CaptionAnchor::Bottom) {
        CaptionAnchor::Top => r.min.y + 6.0,
        CaptionAnchor::Middle => r.center().y - h / 2.0,
        CaptionAnchor::Bottom => r.max.y - 6.0 - h - look.margin.unwrap_or(0.08) * 40.0,
    };
    let box_rect = Rect::from_min_size(pos2(x, y), vec2(w, h)).intersect(r.shrink(2.0));
    if look.background {
        p.rect_filled(box_rect, 2.0, color(look.background_color));
    }
    let at = box_rect.min + pad;
    if look.outline > 0.0 {
        let d = (look.outline / 3.0).clamp(0.6, 2.0);
        for (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d), (-d, -d), (d, d), (-d, d), (d, -d)] {
            let g = p.layout_no_wrap(text.into(), font.clone(), color(look.outline_color));
            p.galley(at + vec2(dx, dy), g, color(look.outline_color));
        }
    }
    p.galley(at, galley, color(look.color));
}

/// The caption track the window works on and its speakers.
struct Target {
    id: TrackId,
    name: String,
    /// The look the track has now, to mark the matching tile.
    current: CaptionLook,
    speakers: Vec<(String, Option<[u8; 4]>)>,
}

fn target(app: &FilmcraftApp, ctx: &egui::Context) -> Option<Target> {
    // the track the window was opened for, if it is still there; else the first captions track
    let asked = ctx.data(|m| m.get_temp::<u64>(track_id())).filter(|t| *t != 0);
    let id = asked
        .map(TrackId)
        .filter(|id| app.session.active_sequence().is_some_and(|q| q.caption_track(*id).is_some_and(|t| !t.is_scene_labels())))
        .or_else(|| filmcraft_engine::captions::track_param(&app.session, &json!({})))?;
    let t = app.session.active_sequence()?.caption_track(id)?;
    let speakers = filmcraft_engine::caption_looks::track_speakers(&t.style, &t.captions)
        .into_iter()
        .map(|n| (t.style.speaker_colors.get(&n).copied(), n))
        .map(|(c, n)| (n, c))
        .collect();
    Some(Target { id, name: t.name.clone(), current: CaptionLook::from_style("", &t.style), speakers })
}

/// Whether `a` is the look `b` describes (the name aside; a look that leaves the place alone is judged on the rest).
fn same_look(a: &CaptionLook, b: &CaptionLook) -> bool {
    let place = |x: &CaptionLook, y: &CaptionLook| {
        x.align.is_none_or(|v| y.align == Some(v))
            && x.anchor.is_none_or(|v| y.anchor == Some(v))
            && x.margin.is_none_or(|v| y.margin.is_some_and(|w| (v - w).abs() < 0.001))
    };
    a.font == b.font
        && (a.size - b.size).abs() < 0.01
        && a.color == b.color
        && a.background == b.background
        && a.background_color == b.background_color
        && (a.outline - b.outline).abs() < 0.01
        && a.outline_color == b.outline_color
        && (a.line_spacing - b.line_spacing).abs() < 0.001
        && place(a, b)
}

pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let frame_nr = ctx.cumulative_frame_nr();
    if !ctx.data(|m| m.get_temp::<bool>(open_id())).unwrap_or(false) {
        app.ui.caption_look_preview = None;
        return;
    }
    let mut close = false;
    let mut hovered: Option<(String, u64)> = None;
    let mut actions: Vec<(&'static str, Value)> = Vec::new();
    let mut elems: Vec<(String, Rect, String)> = Vec::new();
    let tgt = target(app, ctx);
    let looks = app.session.caption_looks.all();
    let custom: Vec<bool> = looks.iter().map(|l| app.session.caption_looks.is_user(&l.name)).collect();
    // (it opens over the Source monitor, away from the Program monitor and the Timeline it is there to look at)
    let screen = ctx.input(|i| i.viewport_rect());
    let mut name = ctx.data(|m| m.get_temp::<String>(name_id())).unwrap_or_default();
    let shown = tl!("Caption Looks");
    egui::Window::new(shown)
        .id(egui::Id::unique("Caption Looks"))
        .collapsible(false)
        .resizable(false)
        .default_pos(pos2(screen.min.x + 16.0, screen.min.y + 70.0))
        .show(ctx, |ui| {
            ui.set_width(COLUMNS as f32 * (TILE.x + 8.0));
            let Some(t) = &tgt else {
                ui.label(tl!("The sequence has no caption track. Add captions first (Transcript ▸ Create captions)."));
                if ui.button(tl!("Close")).clicked() {
                    close = true;
                }
                return;
            };
            ui.label(egui::RichText::new(tlf!("Looks for {name}", name = t.name)).strong());
            ui.label(egui::RichText::new(tl!("Point at a look to see it on the Program monitor; click to use it.")).small().weak());
            ui.add_space(4.0);
            for (row, chunk) in looks.chunks(COLUMNS).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for (col, l) in chunk.iter().enumerate() {
                        let i = row * COLUMNS + col;
                        let (rect, resp) = ui.allocate_exact_size(TILE + vec2(0.0, 18.0), Sense::click());
                        let sample = Rect::from_min_size(rect.min, TILE);
                        paint_sample(ui, sample, l);
                        let on = same_look(l, &t.current);
                        let stroke = if on {
                            Stroke::new(2.0, app.tokens.accent)
                        } else if resp.hovered() {
                            Stroke::new(1.5, Color32::from_gray(200))
                        } else {
                            Stroke::new(1.0, Color32::from_gray(90))
                        };
                        ui.painter().rect_stroke(sample, 4.0, stroke, egui::StrokeKind::Inside);
                        ui.painter().text(
                            pos2(rect.min.x + 2.0, sample.max.y + 3.0),
                            egui::Align2::LEFT_TOP,
                            &l.name,
                            FontId::proportional(11.5),
                            ui.visuals().text_color(),
                        );
                        elems.push((format!("captionLooks.look.{}", slug(&l.name)), rect, l.name.clone()));
                        if resp.hovered() {
                            hovered = Some((l.name.clone(), t.id.0));
                        }
                        if resp.clicked() {
                            actions.push(("captions.applyLook", json!({"look": l.name, "track": t.id.0})));
                        }
                        if custom.get(i).copied().unwrap_or(false) {
                            let x = Rect::from_center_size(pos2(sample.max.x - 9.0, sample.min.y + 9.0), vec2(16.0, 16.0));
                            let xr = ui.interact(x, egui::Id::unique(("look-del", &l.name)), Sense::click());
                            ui.painter().circle_filled(
                                x.center(),
                                8.0,
                                if xr.hovered() { Color32::from_rgb(190, 60, 60) } else { Color32::from_black_alpha(160) },
                            );
                            ui.painter().text(x.center(), egui::Align2::CENTER_CENTER, "×", FontId::proportional(13.0), Color32::WHITE);
                            elems.push((format!("captionLooks.delete.{}", slug(&l.name)), x, "Delete look".into()));
                            if xr.clicked() {
                                actions.push(("captions.deleteLook", json!({"name": l.name})));
                            }
                            if xr.hovered() {
                                hovered = None;
                            }
                        }
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text(tl!("Name for this look")).desired_width(190.0));
                elems.push(("captionLooks.save.name".into(), r.rect, "Name for this look".into()));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let can = !name.trim().is_empty();
                let b = ui.add_enabled(can, egui::Button::new(tl!("Save current look")));
                elems.push(("captionLooks.save".into(), b.rect, "Save current look".into()));
                if (b.clicked() || (enter && can)) && can {
                    actions.push(("captions.saveLook", json!({"name": name.trim(), "track": t.id.0})));
                    name.clear();
                }
            });

            ui.separator();
            ui.label(egui::RichText::new(tl!("Speaker colours")).strong());
            if t.speakers.is_empty() {
                ui.label(egui::RichText::new(tl!("The captions name no speaker. Transcribe with speaker labels to colour each speaker.")).small().weak());
            }
            for (who, c) in &t.speakers {
                ui.horizontal(|ui| {
                    let mut col = c.map_or(Color32::from_gray(160), color);
                    let resp = egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::Opaque);
                    elems.push((format!("captionLooks.speaker.{}", slug(who)), resp.rect, who.clone()));
                    if resp.changed() {
                        actions.push(("captions.setSpeakerColor", json!({"speaker": who, "color": col.to_srgba_unmultiplied(), "track": t.id.0})));
                    }
                    ui.label(who);
                    if c.is_none() {
                        ui.label(egui::RichText::new(tl!("(the track's colour)")).small().weak());
                    } else if ui.small_button("×").on_hover_text(tl!("Use the track's colour")).clicked() {
                        actions.push(("captions.setSpeakerColor", json!({"speaker": who, "color": Value::Null, "track": t.id.0})));
                    }
                });
            }
            if !t.speakers.is_empty() {
                ui.horizontal(|ui| {
                    let a = ui.button(tl!("Colour the speakers"));
                    elems.push(("captionLooks.speakers.auto".into(), a.rect, "Colour the speakers".into()));
                    if a.clicked() {
                        actions.push(("captions.autoSpeakerColors", json!({"track": t.id.0})));
                    }
                    let c = ui.button(tl!("Clear colours"));
                    elems.push(("captionLooks.speakers.clear".into(), c.rect, "Clear colours".into()));
                    if c.clicked() {
                        actions.push(("captions.autoSpeakerColors", json!({"clear": true, "track": t.id.0})));
                    }
                });
            }
            ui.add_space(4.0);
            let c = ui.button(tl!("Close"));
            elems.push(("captionLooks.close".into(), c.rect, "Close".into()));
            if c.clicked() {
                close = true;
            }
        });
    for (id, r, l) in elems {
        app.auto.add(&id, r, &l);
    }
    ctx.data_mut(|m| m.insert_temp(name_id(), name));
    for (cmd, params) in actions {
        if let Err(e) = app.session.execute(cmd, params) {
            app.ui.status = e.to_string();
        }
    }
    if crate::widgets::escape_closes(ctx) {
        close = true;
    }
    // the look the pointer is over is the one on show; none when it leaves (or the window goes)
    app.ui.caption_look_preview = if close { None } else { hovered.map(|(n, t)| (n, t, frame_nr)) };
    if close {
        ctx.data_mut(|m| m.insert_temp(open_id(), false));
    }
}

/// The Program monitor's picture while the pointer is over a look in the window: the project with that look on the track
/// (never saved), the time it is shown at (the playhead's) and a revision of its own for the frame cache. `None` when no
/// look is pointed at. Made again only when the look, the track or the project changes.
pub fn preview(app: &FilmcraftApp, ctx: &egui::Context, time: Tick) -> Option<(Arc<Project>, Tick, u64)> {
    let (name, track, seen) = app.ui.caption_look_preview.clone()?;
    if ctx.cumulative_frame_nr() > seen + STALE_FRAMES {
        return None;
    }
    let look = app.session.caption_looks.find(&name)?;
    let seq = app.session.state.active_sequence?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&name, track, app.session.revision, serde_json::to_string(&look).unwrap_or_default()).hash(&mut h);
    let key = h.finish();
    let cache = egui::Id::unique("caption-look-preview");
    if let Some((k, p)) = ctx.data(|m| m.get_temp::<(u64, Arc<Project>)>(cache))
        && k == key
    {
        return Some((p, time, (1 << 61) | (key >> 4)));
    }
    let mut project = (*app.session.project).clone();
    look.apply_to(&mut project.sequence_mut(seq)?.caption_track_mut(TrackId(track))?.style);
    let project = Arc::new(project);
    ctx.data_mut(|m| m.insert_temp(cache, (key, project.clone())));
    Some((project, time, (1 << 61) | (key >> 4)))
}
