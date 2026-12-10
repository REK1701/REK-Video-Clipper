//! 3D title animation: `graphics.keyframe` (one property of a text or shape object at one time) and
//! `graphics.animate3d` (ready-made moves). A ready-made move is nothing but the ordinary settings
//! and keyframes, so everything in it can be changed by hand afterwards.

use filmcraft_project::graphic::{self, three_d};
use filmcraft_project::graphic_design::GraphicMeta;
use filmcraft_project::{EffectInstance, Interpolation, ItemKind, Keyframe, ParamValue};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use super::{layer_effect_index, param_entry, param_id, target_clip};
use crate::commands::{bad, bool_p, f64_p, str_p, time_p};
use crate::{Result, Session};

/// The ready-made moves: (id, name).
pub const PRESETS: &[(&str, &str)] = &[
    ("flyIn", "Fly In From Camera"),
    ("rise", "Rise Up"),
    ("drop", "Drop In"),
    ("spin", "Spin In"),
    ("assemble", "Assemble From Pieces"),
    ("swing", "Swing In"),
    ("push", "Slow Push In"),
    ("sweep", "Light Sweep"),
];

/// The settings that make up a letter animation (a move replaces them all).
const LETTER_PARAMS: &[&str] = &[
    "d3_from_x",
    "d3_from_y",
    "d3_from_z",
    "d3_from_tilt",
    "d3_from_swivel",
    "d3_from_spin",
    "d3_from_scale",
    "d3_from_opacity",
    "d3_stagger",
    "d3_order",
    "d3_ease",
    "d3_scatter",
    "d3_scatter_turn",
];
/// The settings a ready-made move may keyframe.
const MOVED_PARAMS: &[&str] = &["d3_progress", "d3_distance", "d3_swivel", "d3_light_angle"];

/// `graphics.keyframe`: put a keyframe of a property at the playhead (or `time`), or take away the
/// one that is there; with `all`, take away its whole animation, keeping its value at that time.
pub(super) fn keyframe(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "graphics.keyframe";
    let clip = target_clip(s, p).ok_or_else(|| bad(ID, "no graphic clip"))?;
    let (_, ei) = layer_effect_index(s, clip, p)?;
    let pid = param_id(str_p(p, "param").ok_or_else(|| bad(ID, "need `param`"))?).to_string();
    let all = bool_p(p, "all").unwrap_or(false);
    let at = time_p(s, p, "").unwrap_or_else(|| s.playhead());
    s.edit_sequence(if all { "Remove Animation" } else { "Add/Remove Keyframe" }, |q, _, _| {
        let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let mt = it.source_time_at(at.clamp(it.start, (it.end() - Tick(1)).max(it.start)));
        let e = it.effects.get_mut(ei).ok_or_else(|| bad(ID, "no such layer"))?;
        if !e.def().and_then(|d| d.param(&pid)).is_some_and(|d| d.animatable) {
            return Err(bad(ID, format!("`{pid}` cannot be animated")));
        }
        let prm = param_entry(e, &pid).ok_or_else(|| bad(ID, format!("no property `{pid}`")))?;
        let added = if all {
            if prm.is_animated() {
                prm.value = prm.value_at(mt);
                prm.keyframes.clear();
            }
            false
        } else {
            let added = !prm.remove_keyframe_at(mt);
            if added {
                prm.add_keyframe(mt);
            }
            added
        };
        Ok(json!({"added": added, "keyframes": prm.keyframes.len(), "mediaTime": mt.0}))
    })
}

fn set(e: &mut EffectInstance, id: &str, v: ParamValue) {
    if let Some(p) = param_entry(e, id) {
        p.value = v;
        p.keyframes.clear();
    }
}

fn num(e: &EffectInstance, id: &str) -> f64 {
    e.params.get(id).and_then(|p| p.value.as_f64()).filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// Put look and/or lighting `ids` on layer `e` (each `None`: left as it is). False when one is unknown.
fn put_style(e: &mut EffectInstance, look: Option<&str>, lighting: Option<&str>) -> bool {
    let mut settings = Vec::new();
    if let Some(id) = look {
        let Some(v) = three_d::look(id) else { return false };
        settings.extend(v);
    }
    if let Some(id) = lighting {
        let Some(v) = three_d::lighting(id) else { return false };
        settings.extend(v);
    }
    for (id, v) in settings {
        set(e, id, v);
    }
    true
}

/// The ids of the looks or lightings, for an error message.
fn ids(list: &[(&str, &str)]) -> String {
    list.iter().map(|(id, _)| *id).collect::<Vec<_>>().join(", ")
}

/// `graphics.style3d`: put a ready-made look and/or lighting on a text object (made 3D if it was not).
pub(super) fn style(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "graphics.style3d";
    let clip = target_clip(s, p).ok_or_else(|| bad(ID, "no graphic clip"))?;
    let (_, ei) = layer_effect_index(s, clip, p)?;
    let (look, lighting) = (str_p(p, "look").map(str::to_string), str_p(p, "lighting").map(str::to_string));
    if look.is_none() && lighting.is_none() {
        return Err(bad(ID, "need `look` or `lighting`"));
    }
    if look.as_deref().is_some_and(|l| three_d::look(l).is_none()) {
        return Err(bad(ID, format!("`look` is one of {}", ids(three_d::LOOKS))));
    }
    if lighting.as_deref().is_some_and(|l| three_d::lighting(l).is_none()) {
        return Err(bad(ID, format!("`lighting` is one of {}", ids(three_d::LIGHTINGS))));
    }
    let label = if look.is_some() { "3D Look" } else { "3D Lighting" };
    s.edit_sequence(label, |q, _, _| {
        let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let e = it.effects.get_mut(ei).ok_or_else(|| bad(ID, "no such layer"))?;
        if e.effect != graphic::TEXT_LAYER {
            return Err(bad(ID, "3D looks work on text objects"));
        }
        set(e, three_d::THREE_D, ParamValue::Bool(true));
        put_style(e, look.as_deref(), lighting.as_deref());
        Ok(json!({"look": look, "lighting": lighting}))
    })
}

/// `graphics.template3d`: a whole 3D title at once: its look, lighting and ready-made move, in one undo step.
pub(super) fn template(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "graphics.template3d";
    let id = str_p(p, "template").ok_or_else(|| bad(ID, "need `template`"))?;
    let Some(t) = three_d::TEMPLATES.iter().find(|t| t.id == id) else {
        let known: Vec<&str> = three_d::TEMPLATES.iter().map(|t| t.id).collect();
        return Err(bad(ID, format!("`template` is one of {}", known.join(", "))));
    };
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.insert("preset".into(), json!(t.motion));
        o.insert("look".into(), json!(t.look));
        o.insert("lighting".into(), json!(t.lighting));
    }
    let mut out = animate_as(s, &q, "Apply 3D Template")?;
    if let Some(o) = out.as_object_mut() {
        o.insert("template".into(), json!(t.id));
    }
    Ok(out)
}

/// Take any 3D animation off a layer: the letters at rest with their start unset, and the moved
/// settings standing still where they rest.
fn clear(e: &mut EffectInstance) {
    for id in MOVED_PARAMS {
        if let Some(p) = e.params.get_mut(*id)
            && p.is_animated()
        {
            // a move goes from away to rest (and may leave again): rest is its second keyframe
            if let Some(k) = p.keyframes.get(1).or(p.keyframes.first()) {
                p.value = k.value.clone();
            }
            p.keyframes.clear();
        }
    }
    let def = filmcraft_project::find_effect(graphic::TEXT_LAYER);
    for id in LETTER_PARAMS {
        if let Some(d) = def.as_ref().and_then(|d| d.param(id)) {
            let v = d.default.clone();
            set(e, id, v);
        }
    }
    set(e, "d3_progress", ParamValue::Float(100.0));
}

/// Where the move of a title happens in its clip.
struct Timing {
    first: Tick,
    last: Tick,
    /// How long the way in (and the way out) takes.
    d: Tick,
    out: bool,
}

/// Keyframe `id` from `away` to `rest`, and back again at the end when the move also leaves.
/// `soft` slows the arrival and the departure.
fn moving(e: &mut EffectInstance, id: &str, away: f64, rest: f64, t: &Timing, soft: bool) {
    let Some(p) = param_entry(e, id) else { return };
    let key = |time: Tick, v: f64, interp: Interpolation| {
        let mut k = Keyframe::new(time, ParamValue::Float(v));
        k.interp = interp;
        k
    };
    let (arrive, leave) = if soft { (Interpolation::EaseIn, Interpolation::EaseOut) } else { (Interpolation::Linear, Interpolation::Linear) };
    p.value = ParamValue::Float(rest);
    p.keyframes = vec![key(t.first, away, Interpolation::Linear), key(t.first + t.d, rest, arrive)];
    if t.out {
        let go = t.last - t.d;
        if go > t.first + t.d {
            p.keyframes.push(key(go, rest, leave));
        } else if let Some(k) = p.keyframes.last_mut() {
            k.interp = if soft { Interpolation::Bezier } else { Interpolation::Linear };
        }
        p.keyframes.push(key(t.last, away, Interpolation::Linear));
    }
}

/// Make layer `e` do move `preset` on a frame `frame` high.
fn apply(e: &mut EffectInstance, preset: &str, frame_h: f64, t: &Timing) -> bool {
    let fov = num(e, "d3_perspective");
    let fov = if fov > 1.0 { fov.min(120.0) } else { 40.0 };
    // from the camera to the screen
    let camera = frame_h / 2.0 / (fov.to_radians() / 2.0).tan();
    let float = ParamValue::Float;
    let letters = |e: &mut EffectInstance, order: u32, ease: u32, stagger: f64, start: &[(&str, f64)]| {
        set(e, "d3_order", ParamValue::Choice(order));
        set(e, "d3_ease", ParamValue::Choice(ease));
        set(e, "d3_stagger", float(stagger));
        for (id, v) in start {
            set(e, id, float(*v));
        }
        moving(e, "d3_progress", 0.0, 100.0, t, false);
    };
    let (first_to_last, center_out, random) = (0, 2, 4);
    let (ease_out, ease_in_out, overshoot) = (1, 3, 4);
    match preset {
        "flyIn" => letters(
            e,
            random,
            ease_out,
            60.0,
            &[("d3_from_z", -0.8 * camera), ("d3_scatter", 0.35 * frame_h), ("d3_scatter_turn", 90.0), ("d3_from_opacity", 0.0)],
        ),
        "rise" => letters(e, first_to_last, ease_out, 60.0, &[("d3_from_y", 0.2 * frame_h), ("d3_from_tilt", 90.0), ("d3_from_opacity", 0.0)]),
        "drop" => letters(e, first_to_last, overshoot, 60.0, &[("d3_from_y", -0.4 * frame_h), ("d3_from_opacity", 0.0)]),
        "spin" => letters(e, center_out, ease_out, 50.0, &[("d3_from_swivel", 270.0), ("d3_from_scale", 20.0), ("d3_from_opacity", 0.0)]),
        "assemble" => letters(e, random, ease_in_out, 30.0, &[("d3_scatter", 0.6 * frame_h), ("d3_scatter_turn", 360.0), ("d3_from_opacity", 0.0)]),
        "swing" => {
            let rest = num(e, "d3_swivel");
            moving(e, "d3_swivel", rest + 90.0, rest, t, true);
        }
        "push" => {
            // one slow move over the whole title
            let rest = num(e, "d3_distance");
            let whole = Timing { first: t.first, last: t.last, d: t.last - t.first, out: false };
            moving(e, "d3_distance", rest + 0.35 * camera, rest, &whole, false);
        }
        "sweep" => {
            // the main light passes across the letters over the whole title, so its highlight runs along them
            let rest = num(e, "d3_light_angle");
            let whole = Timing { first: t.first, last: t.last, d: t.last - t.first, out: false };
            moving(e, "d3_light_angle", rest + 150.0, rest, &whole, true);
        }
        _ => return false,
    }
    true
}

/// `graphics.animate3d`: replace a text object's 3D animation with a ready-made move (`none`: take
/// the animation off). The text is made 3D if it was not.
pub(super) fn animate(s: &mut Session, p: &Value) -> Result<Value> {
    animate_as(s, p, "Animate 3D Title")
}

/// [`animate`], with a `look` and `lighting` put on in the same undo step named `label`.
fn animate_as(s: &mut Session, p: &Value, label: &str) -> Result<Value> {
    const ID: &str = "graphics.animate3d";
    let clip = target_clip(s, p).ok_or_else(|| bad(ID, "no graphic clip"))?;
    let (_, ei) = layer_effect_index(s, clip, p)?;
    let preset = str_p(p, "preset").ok_or_else(|| bad(ID, "need `preset`"))?.to_string();
    if preset == "reset" {
        // every 3D setting back to how it started, 3D itself left as it is
        return s.edit_sequence("Reset 3D Settings", |q, _, _| {
            let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
            let e = it.effects.get_mut(ei).ok_or_else(|| bad(ID, "no such layer"))?;
            if let Some(def) = filmcraft_project::find_effect(&e.effect) {
                for d in def.params.iter().filter(|d| d.id.starts_with(three_d::PREFIX)) {
                    set(e, d.id, d.default.clone());
                }
            }
            Ok(json!({"preset": "reset"}))
        });
    }
    if preset != "none" && !PRESETS.iter().any(|(id, _)| *id == preset) {
        let known: Vec<&str> = PRESETS.iter().map(|(id, _)| *id).collect();
        return Err(bad(ID, format!("`preset` is one of {}, none or reset", known.join(", "))));
    }
    let (look, lighting) = (str_p(p, "look").map(str::to_string), str_p(p, "lighting").map(str::to_string));
    if look.as_deref().is_some_and(|l| three_d::look(l).is_none()) || lighting.as_deref().is_some_and(|l| three_d::lighting(l).is_none()) {
        return Err(bad(ID, "unknown `look` or `lighting`"));
    }
    let out = bool_p(p, "out").unwrap_or(false);
    let seconds = f64_p(p, "seconds").filter(|v| v.is_finite()).unwrap_or(1.5).clamp(0.1, 600.0);
    let (rate, size) = {
        let q = s.active_sequence().ok_or_else(|| bad(ID, "no sequence"))?;
        let (_, it) = q.find_item(clip).ok_or_else(|| bad(ID, "no such clip"))?;
        let size = match s.project.item(it.item).map(|i| &i.kind) {
            Some(ItemKind::Graphic { height, .. }) => *height,
            _ => q.settings.height,
        };
        (q.settings.frame_rate, size)
    };
    s.edit_sequence(label, |q, _, _| {
        let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let first = it.source_time_at(it.start);
        // the last frame the title is on screen
        let last = it.source_time_at((it.end() - rate.frame_duration()).max(it.start));
        let span = (last - first).max(Tick::ZERO);
        let most = if out { Tick(span.0 / 2) } else { span };
        let d = rate.snap(Tick::from_seconds_f64(seconds).min(most)).max(rate.frame_duration());
        let (source_in, length) = (it.source_in, it.duration);
        let e = it.effects.get_mut(ei).ok_or_else(|| bad(ID, "no such layer"))?;
        if e.effect != graphic::TEXT_LAYER {
            return Err(bad(ID, "3D animation works on text objects"));
        }
        clear(e);
        if preset != "none" {
            set(e, three_d::THREE_D, ParamValue::Bool(true));
            let all: Vec<&str> = filmcraft_project::find_effect(&e.effect)
                .into_iter()
                .flat_map(|d| d.params.iter().map(|p| p.id).filter(|p| p.starts_with(three_d::PREFIX)))
                .collect();
            for id in all {
                param_entry(e, id);
            }
            put_style(e, look.as_deref(), lighting.as_deref());
            apply(e, &preset, f64::from(size), &Timing { first, last, d, out });
            // the way in and the way out keep their length when the title is made longer or shorter
            if out {
                let meta = it.graphic.get_or_insert_with(|| Box::new(GraphicMeta::default()));
                if !meta.has_responsive_time() {
                    meta.design_in = source_in;
                    meta.design_duration = length;
                }
                let (intro, outro) = (meta.intro.max(d), meta.outro.max(d));
                if intro + outro <= meta.design_duration {
                    meta.intro = intro;
                    meta.outro = outro;
                }
            }
        }
        Ok(json!({"preset": preset, "seconds": d.seconds(), "out": out}))
    })
}

/// Width and height of the pictures [`preview`] makes.
pub const PREVIEW_SIZE: (u32, u32) = (192, 108);

/// A small picture of "Aa" as 3D text with look and lighting `ids`, turned a little so its depth
/// shows: straight RGBA8, [`PREVIEW_SIZE`], see-through around the letters. Made once for each pair.
pub fn preview(look: &str, lighting: &str) -> std::sync::Arc<Vec<u8>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    static CACHE: OnceLock<Mutex<HashMap<(String, String), Arc<Vec<u8>>>>> = OnceLock::new();
    let key = (look.to_string(), lighting.to_string());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(v) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        return v.clone();
    }
    let v = Arc::new(draw_preview(look, lighting));
    let mut c = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if c.len() > 128 {
        c.clear();
    }
    c.insert(key, v.clone());
    v
}

fn draw_preview(look: &str, lighting: &str) -> Vec<u8> {
    let (w, h) = PREVIEW_SIZE;
    // drawn on a frame four times the size, then scaled down onto the picture
    let canvas = (w * 4, h * 4);
    let mut e = graphic::new_text_layer("Aa", filmcraft_geom::Vec2::new(0.0, 0.0), 290.0);
    set(&mut e, three_d::THREE_D, ParamValue::Bool(true));
    put_style(&mut e, Some(look), Some(lighting));
    set(&mut e, "d3_swivel", ParamValue::Float(-24.0));
    set(&mut e, "d3_tilt", ParamValue::Float(8.0));
    set(&mut e, "d3_depth", ParamValue::Float(44.0));
    // put the letters in the middle of the frame
    let frame = (canvas.0, canvas.1);
    let specs = filmcraft_render::graphic_clip::graphic_specs(std::slice::from_ref(&e), Tick::ZERO, frame);
    if let Some(b) = specs.first().map(filmcraft_render::graphic_clip::layer_bounds) {
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        if cx.is_finite() && cy.is_finite() {
            let at = filmcraft_geom::Vec2::new(f64::from(canvas.0) / 2.0 - cx, f64::from(canvas.1) / 2.0 - cy);
            set(&mut e, "position", ParamValue::Vec2(at));
        }
    }
    let mut img = filmcraft_render::image::Image::new(w as usize, h as usize);
    let k = f64::from(w) / f64::from(canvas.0);
    filmcraft_render::graphic_clip::render_graphic_layers(std::slice::from_ref(&e), Tick::ZERO, frame, &filmcraft_geom::Affine::scale(k, k), &mut img);
    img.to_rgba8()
}
