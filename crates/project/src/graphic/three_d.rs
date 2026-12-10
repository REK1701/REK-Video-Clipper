//! 3D text: the settings that give a text layer thickness, a viewing angle, perspective,
//! surfaces and lights. They are ordinary parameters of the text layer, so they serialize with the
//! project and can be keyframed, in the Title Designer or in Effect Controls (under Title Elements).
//! Off by default: a layer with
//! [`THREE_D`] off is drawn exactly as a flat layer.

use filmcraft_time::Tick;

use super::{bb, bo, cc, ch, chc, co, fl, p, val};
use crate::effect::{EffectInstance, ParamDef, ParamKind};
use crate::keyframe::ParamValue;

/// How the letters follow one another.
pub const ORDER_OPTS: &[&str] = &["First to Last", "Last to First", "Center Out", "Edges In", "Random"];
/// How a letter's speed changes on its way.
pub const EASE_OPTS: &[&str] = &["Linear", "Ease Out", "Ease In", "Ease In Out", "Overshoot"];

/// The switch: the text layer is drawn as 3D text.
pub const THREE_D: &str = "three_d";
/// Every other 3D parameter id starts with this.
pub const PREFIX: &str = "d3_";
pub const BEVEL_OPTS: &[&str] = &["None", "Angular", "Concave", "Convex"];
/// The built-in surface pictures (the owner's own), in the order of the Texture setting. New ones go
/// at the end: a stored project keeps its texture by its place in this list.
pub const TEXTURE_OPTS: &[&str] = &[
    "None",
    "Rusted Metal 1",
    "Rusted Metal 2",
    "Rusted Metal 3",
    "Rusted Metal 4",
    "Rusted Metal 5",
    "Rusted Metal 6",
    "Rusted Metal 7",
    "Rusted Metal 8",
    "Rusted Metal 9",
    "Rusted Metal 10",
    "Rusted Metal 11",
    "Rusted Metal 12",
    "Rusted Metal 13",
    "Stainless Steel 1",
    "Stainless Steel 2",
    "Stainless Steel 3",
    "Stainless Steel 4",
    "Stainless Steel 5",
    "Weathered Amber Wood",
    "Weathered Rustic Wood",
];

/// The place of a texture in [`TEXTURE_OPTS`].
fn texture(name: &str) -> u32 {
    TEXTURE_OPTS.iter().position(|n| *n == name).map_or(0, |i| i as u32)
}

/// Ready-made looks: (id, name). [`look`] gives their settings.
pub const LOOKS: &[(&str, &str)] = &[
    ("stone", "Carved Stone"),
    ("matte", "Matte White"),
    ("gloss", "Red Gloss"),
    ("chrome", "Chrome"),
    ("gold", "Gold"),
    ("steel", "Brushed Steel"),
    ("rust", "Rusted Metal"),
    ("amber", "Amber Wood"),
    ("rustic", "Rustic Wood"),
];

/// Ready-made lighting: (id, name). [`lighting`] gives their settings.
pub const LIGHTINGS: &[(&str, &str)] =
    &[("studio", "Studio"), ("dramatic", "Dramatic Side"), ("rim", "Rim Light"), ("warm", "Warm Sunset"), ("cold", "Cold Night"), ("top", "From Above")];

/// A 3D title template: a look, its lighting and a ready-made move, all ordinary settings that can be
/// changed afterwards.
pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub look: &'static str,
    pub lighting: &'static str,
    /// A ready-made move of `graphics.animate3d`.
    pub motion: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template { id: "stoneFly", name: "Stone Fly-In", look: "stone", lighting: "dramatic", motion: "flyIn" },
    Template { id: "rustRise", name: "Rusted Rise", look: "rust", lighting: "warm", motion: "rise" },
    Template { id: "steelPush", name: "Steel Push-In", look: "steel", lighting: "cold", motion: "push" },
    Template { id: "chromeSpin", name: "Chrome Spin", look: "chrome", lighting: "studio", motion: "spin" },
    Template { id: "goldDrop", name: "Gold Drop", look: "gold", lighting: "warm", motion: "drop" },
    Template { id: "woodSwing", name: "Rustic Wood Swing", look: "rustic", lighting: "top", motion: "swing" },
    Template { id: "amberAssemble", name: "Amber Assemble", look: "amber", lighting: "studio", motion: "assemble" },
    Template { id: "chromeSweep", name: "Chrome Light Sweep", look: "chrome", lighting: "rim", motion: "sweep" },
    Template { id: "glossDrop", name: "Red Gloss Drop", look: "gloss", lighting: "studio", motion: "drop" },
];

/// The settings of look `id` (`None`: no such look).
pub fn look(id: &str) -> Option<Vec<(&'static str, ParamValue)>> {
    let f = ParamValue::Float;
    let c = |r: f32, g: f32, b: f32| ParamValue::Color([r, g, b, 1.0]);
    // (front, bevel, side, roughness, shine, metal, bevel style, texture)
    let (front, bevel, side, rough, shine, metal, style, tex) = match id {
        "stone" => (c(0.66, 0.62, 0.56), c(0.74, 0.70, 0.63), c(0.40, 0.37, 0.33), 80.0, 12.0, 0.0, 1, "None"),
        "matte" => (c(0.92, 0.92, 0.90), c(0.96, 0.96, 0.94), c(0.62, 0.62, 0.60), 90.0, 5.0, 0.0, 1, "None"),
        "gloss" => (c(0.80, 0.08, 0.10), c(0.92, 0.16, 0.16), c(0.45, 0.04, 0.05), 15.0, 80.0, 0.0, 3, "None"),
        "chrome" => (c(0.82, 0.84, 0.88), c(0.95, 0.95, 0.97), c(0.60, 0.62, 0.66), 8.0, 90.0, 100.0, 3, "None"),
        "gold" => (c(1.0, 0.78, 0.34), c(1.0, 0.86, 0.50), c(0.80, 0.56, 0.20), 22.0, 70.0, 100.0, 3, "None"),
        "steel" => (c(0.70, 0.71, 0.73), c(0.82, 0.83, 0.85), c(0.50, 0.51, 0.53), 40.0, 55.0, 70.0, 1, "Stainless Steel 2"),
        "rust" => (c(0.55, 0.30, 0.16), c(0.62, 0.36, 0.20), c(0.35, 0.20, 0.12), 85.0, 15.0, 15.0, 1, "Rusted Metal 1"),
        "amber" => (c(0.60, 0.36, 0.18), c(0.70, 0.44, 0.24), c(0.40, 0.24, 0.12), 70.0, 20.0, 0.0, 3, "Weathered Amber Wood"),
        "rustic" => (c(0.50, 0.34, 0.22), c(0.58, 0.40, 0.26), c(0.34, 0.23, 0.15), 75.0, 15.0, 0.0, 1, "Weathered Rustic Wood"),
        _ => return None,
    };
    Some(vec![
        ("d3_front_color", front),
        ("d3_bevel_color", bevel),
        ("d3_side_color", side),
        ("d3_roughness", f(rough)),
        ("d3_shine", f(shine)),
        ("d3_metal", f(metal)),
        ("d3_bevel", ParamValue::Choice(style)),
        ("d3_texture", ParamValue::Choice(texture(tex))),
        ("d3_texture_amount", f(100.0)),
        ("d3_texture_scale", f(100.0)),
    ])
}

/// The settings of lighting `id` (`None`: no such lighting).
pub fn lighting(id: &str) -> Option<Vec<(&'static str, ParamValue)>> {
    let f = ParamValue::Float;
    let c = |r: f32, g: f32, b: f32| ParamValue::Color([r, g, b, 1.0]);
    // (angle, height, strength, colour) of each light, then the ambient light
    let ((a1, h1, s1, c1), (a2, h2, s2, c2), ambient) = match id {
        "studio" => ((320.0, 40.0, 100.0, c(1.0, 0.96, 0.90)), (110.0, 20.0, 40.0, c(0.72, 0.80, 1.0)), 30.0),
        "dramatic" => ((270.0, 15.0, 170.0, c(1.0, 0.97, 0.92)), (90.0, 10.0, 12.0, c(0.6, 0.7, 1.0)), 10.0),
        "rim" => ((0.0, 8.0, 150.0, c(0.80, 0.88, 1.0)), (180.0, 35.0, 60.0, c(1.0, 0.90, 0.78)), 15.0),
        "warm" => ((300.0, 20.0, 130.0, c(1.0, 0.72, 0.42)), (120.0, 30.0, 50.0, c(0.52, 0.42, 0.80)), 20.0),
        "cold" => ((330.0, 50.0, 95.0, c(0.62, 0.76, 1.0)), (150.0, 20.0, 40.0, c(0.30, 0.40, 0.72)), 12.0),
        "top" => ((0.0, 70.0, 125.0, c(1.0, 0.97, 0.92)), (180.0, 10.0, 30.0, c(0.80, 0.85, 1.0)), 20.0),
        _ => return None,
    };
    Some(vec![
        ("d3_light_angle", f(a1)),
        ("d3_light_height", f(h1)),
        ("d3_light_strength", f(s1)),
        ("d3_light_color", c1),
        ("d3_light2_angle", f(a2)),
        ("d3_light2_height", f(h2)),
        ("d3_light2_strength", f(s2)),
        ("d3_light2_color", c2),
        ("d3_ambient", f(ambient)),
    ])
}

/// A light that comes from one direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Where it comes from around the screen, degrees clockwise from the top.
    pub angle: f32,
    /// How far it is raised off the screen toward the viewer, degrees (0 grazes, 90 is head on).
    pub height: f32,
    /// 1 = full strength.
    pub strength: f32,
    /// sRGB-encoded.
    pub color: [f32; 4],
}

/// Letter-by-letter animation at one time: where each letter starts, and how far along the way
/// from there to its resting place the title is. Keyframing [`Self::progress`] plays it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LetterMotion {
    /// 0 every letter at its start … 1 every letter at rest.
    pub progress: f32,
    /// Start offset: right, down, away from the viewer (layer pixels).
    pub from: [f32; 3],
    /// Start rotation: tilt, swivel, spin in the screen plane (degrees; whole turns count).
    pub turn: [f32; 3],
    /// Start size, 1 = its own.
    pub scale: f32,
    /// Start opacity, 0 … 1.
    pub opacity: f32,
    /// 0 all letters move together … 1 one after another.
    pub stagger: f32,
    /// Index into [`ORDER_OPTS`].
    pub order: u32,
    /// Index into [`EASE_OPTS`].
    pub ease: u32,
    /// Each letter starts up to this far from the start offset, its own way (layer pixels).
    pub scatter: f32,
    /// … and turned up to this much, its own way (degrees).
    pub scatter_turn: f32,
}

/// Whether any of these layers is 3D text at some time.
pub fn is_3d(effects: &[EffectInstance]) -> bool {
    effects.iter().any(|e| {
        e.effect == super::TEXT_LAYER
            && e.params.get(THREE_D).is_some_and(|p| p.value.as_bool() == Some(true) || p.keyframes.iter().any(|k| k.value.as_bool() == Some(true)))
    })
}

/// The 3D settings of a text layer at one time. Lengths are layer pixels, colours sRGB-encoded.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreeD {
    /// How far the letters reach back from their front faces.
    pub depth: f32,
    /// Index into [`BEVEL_OPTS`].
    pub bevel: u32,
    pub bevel_size: f32,
    /// Turn about the horizontal axis, degrees (positive tips the top away).
    pub tilt: f32,
    /// Turn about the vertical axis, degrees (positive moves the right side away).
    pub swivel: f32,
    /// Vertical field of view of the camera over the whole frame, degrees (0 = no perspective).
    pub perspective: f32,
    /// Where the viewer looks from, as an offset from the middle of the frame in fractions of its
    /// width and height.
    pub view: [f32; 2],
    /// The whole title moved away from the viewer (negative: toward), layer pixels.
    pub distance: f32,
    pub letters: LetterMotion,
    pub front: [f32; 4],
    pub bevel_color: [f32; 4],
    pub side: [f32; 4],
    /// 0 polished … 1 matt.
    pub roughness: f32,
    /// Strength of the highlights, 0 … 1.
    pub shine: f32,
    /// How much the surfaces mirror their surroundings like metal, 0 … 1.
    pub metal: f32,
    /// Index into [`TEXTURE_OPTS`] (0: none).
    pub texture: u32,
    /// How much of the surface colour the texture replaces, 0 … 1.
    pub texture_amount: f32,
    /// The texture's size: 1 = one picture across the whole text block.
    pub texture_scale: f32,
    pub lights: [Light; 2],
    /// Light from everywhere, 1 = full strength.
    pub ambient: f32,
    /// The frame the title is laid out on: the camera looks at its middle.
    pub frame: [u32; 2],
}

const G: &str = "3D Text";
const A: &str = "3D Animation";

fn angle(id: &'static str, label: &'static str, def: f64) -> ParamDef {
    p(id, label, ParamKind::Angle, ParamValue::Float(def), true, G)
}

fn angle_in(id: &'static str, label: &'static str, group: &'static str) -> ParamDef {
    p(id, label, ParamKind::Angle, ParamValue::Float(0.0), true, group)
}

fn percent_in(id: &'static str, label: &'static str, def: f64, max: f64, group: &'static str) -> ParamDef {
    fl(id, label, def, (0.0, max), (0.0, 100.0), "%", group)
}

/// The 3D parameters of a text layer.
pub(super) fn params() -> Vec<ParamDef> {
    let percent = |id, label, def, max| fl(id, label, def, (0.0, max), (0.0, 100.0), "%", G);
    vec![
        bo(THREE_D, "3D", false, G),
        fl("d3_depth", "Extrusion Depth", 30.0, (0.0, 2000.0), (0.0, 200.0), "", G),
        chc("d3_bevel", "Bevel Style", BEVEL_OPTS, 1, G),
        fl("d3_bevel_size", "Bevel Size", 2.5, (0.0, 200.0), (0.0, 20.0), "", G),
        angle("d3_tilt", "Tilt", 0.0),
        angle("d3_swivel", "Swivel", 0.0),
        fl("d3_perspective", "Perspective", 40.0, (0.0, 120.0), (0.0, 90.0), "°", G),
        fl("d3_view_x", "View Point X", 0.0, (-500.0, 500.0), (-100.0, 100.0), "%", G),
        // from a little below, so the thickness shows as soon as 3D is switched on
        fl("d3_view_y", "View Point Y", 90.0, (-500.0, 500.0), (-100.0, 100.0), "%", G),
        fl("d3_distance", "Distance", 0.0, (-10_000.0, 10_000.0), (-1000.0, 2000.0), "", G),
        co("d3_front_color", "Front Color", [0.72, 0.68, 0.60, 1.0], G),
        co("d3_bevel_color", "Bevel Color", [0.80, 0.76, 0.68, 1.0], G),
        co("d3_side_color", "Side Color", [0.46, 0.42, 0.36, 1.0], G),
        percent("d3_roughness", "Roughness", 65.0, 100.0),
        percent("d3_shine", "Shine", 25.0, 100.0),
        percent("d3_metal", "Metal", 0.0, 100.0),
        chc("d3_texture", "Texture", TEXTURE_OPTS, 0, G),
        percent("d3_texture_amount", "Texture Amount", 100.0, 100.0),
        fl("d3_texture_scale", "Texture Scale", 100.0, (1.0, 1000.0), (10.0, 400.0), "%", G),
        angle("d3_light_angle", "Light Angle", 320.0),
        fl("d3_light_height", "Light Height", 40.0, (-90.0, 90.0), (0.0, 90.0), "°", G),
        percent("d3_light_strength", "Light Intensity", 100.0, 1000.0),
        co("d3_light_color", "Light Color", [1.0, 0.96, 0.90, 1.0], G),
        angle("d3_light2_angle", "Light 2 Angle", 110.0),
        fl("d3_light2_height", "Light 2 Height", 20.0, (-90.0, 90.0), (0.0, 90.0), "°", G),
        percent("d3_light2_strength", "Light 2 Intensity", 40.0, 1000.0),
        co("d3_light2_color", "Light 2 Color", [0.72, 0.80, 1.0, 1.0], G),
        percent("d3_ambient", "Ambient Light", 30.0, 1000.0),
        fl("d3_progress", "Letter Progress", 100.0, (0.0, 100.0), (0.0, 100.0), "%", A),
        fl("d3_from_x", "Letter Start X", 0.0, (-10_000.0, 10_000.0), (-1000.0, 1000.0), "", A),
        fl("d3_from_y", "Letter Start Y", 0.0, (-10_000.0, 10_000.0), (-1000.0, 1000.0), "", A),
        fl("d3_from_z", "Letter Start Distance", 0.0, (-10_000.0, 10_000.0), (-1500.0, 1500.0), "", A),
        angle_in("d3_from_tilt", "Letter Start Tilt", A),
        angle_in("d3_from_swivel", "Letter Start Swivel", A),
        angle_in("d3_from_spin", "Letter Start Spin", A),
        fl("d3_from_scale", "Letter Start Scale", 100.0, (0.0, 1000.0), (0.0, 300.0), "%", A),
        percent_in("d3_from_opacity", "Letter Start Opacity", 100.0, 100.0, A),
        percent_in("d3_stagger", "Letter Stagger", 50.0, 100.0, A),
        chc("d3_order", "Letter Order", ORDER_OPTS, 0, A),
        chc("d3_ease", "Letter Easing", EASE_OPTS, 1, A),
        fl("d3_scatter", "Letter Scatter", 0.0, (0.0, 10_000.0), (0.0, 1000.0), "", A),
        fl("d3_scatter_turn", "Letter Scatter Turn", 0.0, (0.0, 3600.0), (0.0, 360.0), "°", A),
    ]
}

/// The 3D settings of `e` at `t`, when its switch is on. Values from a stored project are held to
/// the parameters' ranges.
pub(super) fn eval(e: &EffectInstance, t: Tick, frame: (u32, u32)) -> Option<Box<ThreeD>> {
    if !bb(e, THREE_D, t) {
        return None;
    }
    // clamped as stored (f64), so a huge finite value stays finite
    let num = |id: &str, lo: f64, hi: f64| -> f32 {
        let v = val(e, id, t).as_f64().unwrap_or(0.0);
        if v.is_finite() { v.clamp(lo, hi) as f32 } else { 0.0 }
    };
    let turn = |id: &str| -> f32 {
        let v = val(e, id, t).as_f64().unwrap_or(0.0);
        if v.is_finite() { (v % 360.0) as f32 } else { 0.0 }
    };
    let color = |id: &str| cc(e, id, t).map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 });
    let light = |angle: &str, height: &str, strength: &str, c: &str| Light {
        angle: turn(angle),
        height: num(height, -90.0, 90.0),
        strength: num(strength, 0.0, 1000.0) / 100.0,
        color: color(c),
    };
    Some(Box::new(ThreeD {
        depth: num("d3_depth", 0.0, 2000.0),
        bevel: ch(e, "d3_bevel", t).min(BEVEL_OPTS.len() as u32 - 1),
        bevel_size: num("d3_bevel_size", 0.0, 200.0),
        tilt: turn("d3_tilt"),
        swivel: turn("d3_swivel"),
        perspective: num("d3_perspective", 0.0, 120.0),
        view: [num("d3_view_x", -500.0, 500.0) / 100.0, num("d3_view_y", -500.0, 500.0) / 100.0],
        distance: num("d3_distance", -10_000.0, 10_000.0),
        letters: LetterMotion {
            progress: num("d3_progress", 0.0, 100.0) / 100.0,
            from: [num("d3_from_x", -10_000.0, 10_000.0), num("d3_from_y", -10_000.0, 10_000.0), num("d3_from_z", -10_000.0, 10_000.0)],
            turn: [num("d3_from_tilt", -36_000.0, 36_000.0), num("d3_from_swivel", -36_000.0, 36_000.0), num("d3_from_spin", -36_000.0, 36_000.0)],
            scale: num("d3_from_scale", 0.0, 1000.0) / 100.0,
            opacity: num("d3_from_opacity", 0.0, 100.0) / 100.0,
            stagger: num("d3_stagger", 0.0, 100.0) / 100.0,
            order: ch(e, "d3_order", t).min(ORDER_OPTS.len() as u32 - 1),
            ease: ch(e, "d3_ease", t).min(EASE_OPTS.len() as u32 - 1),
            scatter: num("d3_scatter", 0.0, 10_000.0),
            scatter_turn: num("d3_scatter_turn", 0.0, 3600.0),
        },
        front: color("d3_front_color"),
        bevel_color: color("d3_bevel_color"),
        side: color("d3_side_color"),
        roughness: num("d3_roughness", 0.0, 100.0) / 100.0,
        shine: num("d3_shine", 0.0, 100.0) / 100.0,
        metal: num("d3_metal", 0.0, 100.0) / 100.0,
        texture: ch(e, "d3_texture", t).min(TEXTURE_OPTS.len() as u32 - 1),
        texture_amount: num("d3_texture_amount", 0.0, 100.0) / 100.0,
        texture_scale: num("d3_texture_scale", 1.0, 1000.0) / 100.0,
        lights: [
            light("d3_light_angle", "d3_light_height", "d3_light_strength", "d3_light_color"),
            light("d3_light2_angle", "d3_light2_height", "d3_light2_strength", "d3_light2_color"),
        ],
        ambient: num("d3_ambient", 0.0, 1000.0) / 100.0,
        frame: [frame.0, frame.1],
    }))
}

#[cfg(test)]
mod tests {
    use filmcraft_geom::Vec2;

    use super::*;
    use crate::graphic::{eval_layer, new_text_layer};
    use crate::keyframe::Param;

    fn set(e: &mut EffectInstance, id: &str, v: ParamValue) {
        e.params.insert(id.into(), Param::new(v));
    }

    #[test]
    fn three_d_is_off_by_default_and_old_layers_stay_flat() {
        let mut e = new_text_layer("A", Vec2::new(10.0, 10.0), 100.0);
        assert!(eval_layer(&e, Tick::ZERO, (1920, 1080)).unwrap().three_d.is_none());
        // a layer saved before the parameters existed
        e.params.retain(|k, _| k != THREE_D && !k.starts_with(PREFIX));
        assert!(eval_layer(&e, Tick::ZERO, (1920, 1080)).unwrap().three_d.is_none());
        // switching only the switch on gives every default
        set(&mut e, THREE_D, ParamValue::Bool(true));
        let d = eval_layer(&e, Tick::ZERO, (1920, 1080)).unwrap().three_d.unwrap();
        assert_eq!((d.depth, d.bevel, d.perspective), (30.0, 1, 40.0));
        assert_eq!(d.frame, [1920, 1080]);
        assert_eq!(d.lights[0].strength, 1.0);
    }

    #[test]
    fn every_look_lighting_and_template_names_real_settings() {
        let e = new_text_layer("A", Vec2::new(10.0, 10.0), 100.0);
        let def = crate::find_effect(crate::graphic::TEXT_LAYER).unwrap();
        for (id, _) in LOOKS {
            for (p, _) in look(id).unwrap() {
                assert!(def.param(p).is_some() && e.params.contains_key(p), "{id}: {p}");
            }
        }
        for (id, _) in LIGHTINGS {
            for (p, _) in lighting(id).unwrap() {
                assert!(def.param(p).is_some(), "{id}: {p}");
            }
        }
        for t in TEMPLATES {
            assert!(look(t.look).is_some() && lighting(t.lighting).is_some(), "{}", t.id);
        }
        // the textures the looks name exist
        assert_eq!(look("rust").unwrap().iter().find(|(p, _)| *p == "d3_texture").map(|(_, v)| v.clone()), Some(ParamValue::Choice(1)));
        assert_eq!(texture("Weathered Rustic Wood"), 20);
        assert!(look("nope").is_none() && lighting("nope").is_none());
    }

    #[test]
    fn hostile_three_d_values_are_held_to_their_ranges() {
        let mut e = new_text_layer("A", Vec2::new(10.0, 10.0), 100.0);
        set(&mut e, THREE_D, ParamValue::Bool(true));
        set(&mut e, "d3_depth", ParamValue::Float(f64::MAX));
        set(&mut e, "d3_bevel", ParamValue::Choice(99));
        set(&mut e, "d3_tilt", ParamValue::Float(f64::INFINITY));
        set(&mut e, "d3_view_x", ParamValue::Float(f64::NAN));
        set(&mut e, "d3_front_color", ParamValue::Color([f32::NAN, 7.0, -1.0, 1.0]));
        set(&mut e, "d3_texture", ParamValue::Choice(u32::MAX));
        set(&mut e, "d3_texture_scale", ParamValue::Float(0.0));
        let d = eval_layer(&e, Tick::ZERO, (1920, 1080)).unwrap().three_d.unwrap();
        assert_eq!((d.depth, d.bevel, d.tilt, d.view[0]), (2000.0, 3, 0.0, 0.0));
        assert_eq!((d.texture, d.texture_scale), (TEXTURE_OPTS.len() as u32 - 1, 0.01));
        assert_eq!(d.front, [0.0, 1.0, 0.0, 1.0]);
    }
}
