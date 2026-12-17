//! What the GPU needs to draw the transitions it can draw itself (everything else is drawn here, on
//! the CPU).
//!
//! The per-frame numbers (eases, centres, tap counts, mix weights) are worked out here with the same
//! helpers the CPU versions use; the GPU shader only does the per-pixel part. The formulas mirror
//! `lights.rs` (cross zoom, zoom blur, directional blur, flash), `motion.rs` (whip) and `grunge.rs`
//! (glitch): when one of those changes, change it here too. The GPU crate's tests draw every one of
//! them on both and compare.

use super::wipe::angle_dir;
use super::{Tx, bell, ease_in, ease_out, mid_mix, smoothstep, taps};
use crate::image::Image;
use filmcraft_project::EffectInstance;

/// A transition the GPU draws, with the numbers its shader needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuTransition {
    /// 1 whip, 2 cross zoom / zoom blur, 3 directional blur, 4 flash, 5 glitch.
    pub mode: u32,
    /// The mode's numbers (see each `match` arm); unused entries are 0.
    pub v: [f32; 12],
    /// The glitch's random seed (an integer; it does not fit a float exactly).
    pub seed: u32,
}

/// Whether the GPU draws transition `id` itself ([`gpu_transition`] returns `Some` for it).
pub fn is_gpu_transition(id: &str) -> bool {
    matches!(id, "whip" | "cross_zoom" | "zoom_blur" | "directional_blur_transition" | "flash" | "glitch")
}

/// The GPU draw of transition `e` at progress `p` on a `w`×`h` working image (`scale` as in
/// [`super::apply_scaled`]); `None` for a transition the GPU does not draw.
pub fn gpu_transition(e: &EffectInstance, p: f32, scale: f32, w: usize, h: usize) -> Option<GpuTransition> {
    let id = e.effect.as_str();
    if !is_gpu_transition(id) || w == 0 || h == 0 {
        return None;
    }
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    let none = Image::new(1, 1);
    let t = Tx { e, a: &none, b: &none, p, w, h, wf: w as f32, hf: h as f32, scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 } };
    let (wf, hf) = (t.wf, t.hf);
    let env = bell(p);
    let k = mid_mix(p);
    let mut v = [0.0f32; 12];
    let mode = match id {
        "whip" => {
            let (dx, dy) = t.dir();
            let travel = t.travel();
            // fast in the middle: a steep sigmoid normalised to 0..1
            let s = |u: f32| 1.0 / (1.0 + (-(u - 0.5) * 14.0).exp());
            let eased = (s(p) - s(0.0)) / (s(1.0) - s(0.0));
            let len = t.frac("blur") * env * travel * 0.18;
            // under 0.75 px the CPU draws the unblurred picture
            let (len, n) = if len < 0.75 { (0.0, 1) } else { (len, taps(len * 2.0)) };
            v[..8].copy_from_slice(&[dx, dy, travel, eased, len, n as f32, 0.0, 0.0]);
            1
        }
        "cross_zoom" | "zoom_blur" => {
            let (cx, cy) = t.center();
            let st = t.frac("strength");
            let zooms = id == "cross_zoom";
            let za = if zooms { 1.0 + 3.0 * st * ease_in((p / 0.5).min(1.0)) } else { 1.0 + 0.1 * st * ease_in(p) };
            let zb = if zooms { 1.0 + 3.0 * st * (1.0 - ease_out(((p - 0.5) / 0.5).clamp(0.0, 1.0))) } else { 1.0 + 0.1 * st * (1.0 - ease_out(p)) };
            let blur = st * env * 0.6;
            let n = taps(blur * wf.max(hf) * 0.5);
            v[..8].copy_from_slice(&[cx, cy, za, zb, blur, n as f32, k, 0.0]);
            2
        }
        "directional_blur_transition" => {
            let (dx, dy) = angle_dir(t.num("angle"));
            let len = t.px("blur") * env;
            let n = taps(len * 2.0);
            let shift = len * 0.5;
            v[..8].copy_from_slice(&[dx, dy, len, n as f32, shift, p, k, 0.0]);
            3
        }
        "flash" => {
            let col = t.color("color");
            let inten = t.frac("intensity").clamp(0.0, 1.0);
            let cut = smoothstep(0.45, 0.55, p);
            // a short flash centred on the cut
            let f = inten * (-((p - 0.5) / 0.12).powi(2)).exp() * smoothstep(0.0, 0.2, env);
            v[..8].copy_from_slice(&[col[0], col[1], col[2], f, cut, 0.0, 0.0, 0.0]);
            4
        }
        _ => {
            // glitch
            let amt = t.frac("amount");
            let frame = (p * 24.0).floor() as u32;
            let unit = t.unit().max(0.01);
            v[..8].copy_from_slice(&[amt, env, k, p, unit, frame as f32, 0.0, 0.0]);
            5
        }
    };
    // every number is finite: a hostile parameter draws as no blur rather than as a lost frame
    for x in &mut v {
        if !x.is_finite() {
            *x = 0.0;
        }
    }
    Some(GpuTransition { mode, v, seed: t.seed() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::ParamValue;

    #[test]
    fn only_the_transitions_the_gpu_draws_have_numbers() {
        for id in ["whip", "cross_zoom", "zoom_blur", "directional_blur_transition", "flash", "glitch"] {
            let e = filmcraft_project::find_effect(id).unwrap().instance();
            assert!(is_gpu_transition(id));
            assert!(gpu_transition(&e, 0.4, 1.0, 64, 36).is_some(), "{id}");
            assert!(gpu_transition(&e, 0.4, 1.0, 0, 36).is_none(), "{id} on an empty picture");
        }
        for id in ["cross_dissolve", "push", "iris", "film_roll", "lens_blur"] {
            let Some(def) = filmcraft_project::find_effect(id) else { continue };
            assert!(!is_gpu_transition(id));
            assert!(gpu_transition(&def.instance(), 0.4, 1.0, 64, 36).is_none(), "{id}");
        }
    }

    #[test]
    fn hostile_values_give_finite_numbers() {
        for id in ["whip", "cross_zoom", "zoom_blur", "directional_blur_transition", "flash", "glitch"] {
            let mut e = filmcraft_project::find_effect(id).unwrap().instance();
            for p in e.params.values_mut() {
                match &mut p.value {
                    ParamValue::Float(v) => *v = f64::NAN,
                    ParamValue::Vec2(v) => *v = filmcraft_geom::Vec2::new(f64::INFINITY, f64::NAN),
                    _ => {}
                }
            }
            for (p, scale) in [(f32::NAN, f32::NAN), (-3.0, 0.0), (0.5, f32::INFINITY), (0.5, 1.0)] {
                let t = gpu_transition(&e, p, scale, 64, 36).unwrap();
                assert!(t.v.iter().all(|v| v.is_finite()), "{id}: {:?}", t.v);
                // the tap count stays in the CPU's 1..=40
                if matches!(t.mode, 1..=3) {
                    let n = t.v[if t.mode == 3 { 3 } else { 5 }];
                    assert!((1.0..=40.0).contains(&n), "{id}: {n} taps");
                }
            }
        }
    }
}
