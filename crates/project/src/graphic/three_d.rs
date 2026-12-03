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
    fn hostile_three_d_values_are_held_to_their_ranges() {
        let mut e = new_text_layer("A", Vec2::new(10.0, 10.0), 100.0);
        set(&mut e, THREE_D, ParamValue::Bool(true));
        set(&mut e, "d3_depth", ParamValue::Float(f64::MAX));
        set(&mut e, "d3_bevel", ParamValue::Choice(99));
        set(&mut e, "d3_tilt", ParamValue::Float(f64::INFINITY));
        set(&mut e, "d3_view_x", ParamValue::Float(f64::NAN));
        set(&mut e, "d3_front_color", ParamValue::Color([f32::NAN, 7.0, -1.0, 1.0]));
        let d = eval_layer(&e, Tick::ZERO, (1920, 1080)).unwrap().three_d.unwrap();
        assert_eq!((d.depth, d.bevel, d.tilt, d.view[0]), (2000.0, 3, 0.0, 0.0));
        assert_eq!(d.front, [0.0, 1.0, 0.0, 1.0]);
    }
}
