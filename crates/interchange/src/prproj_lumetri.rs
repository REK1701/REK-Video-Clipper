//! Lumetri Color's curves and colour wheels in a Premiere project.
//!
//! Premiere keeps them in binary parameters (`ArbVideoComponentParam`, `StartKeyframeValue`, base64; a blob that several
//! components share is written once and the others carry only its `BinaryHash`). What was read from real projects:
//!
//! * **RGB curves** (`ParameterID` 39): four 520-byte curves, luma then red, green and blue. A curve is an `i32` kind, a
//!   `u32` point count, then 32 slots of `f64` x, y in 0…1 (only `count` of them are points).
//! * **Hue vs Sat / Hue vs Hue / Hue vs Luma / Luma vs Sat / Sat vs Sat** (42, 106, 108, 110, 112): one such curve each,
//!   with no points while the curve is untouched.
//! * **Colour wheels** (47): four wheels of three `f64` (hue in degrees, brightness 0…1 with 0.5 neutral, distance from
//!   the centre 0…1): shadows, midtones, highlights, and a fourth Premiere keeps for itself.
//!
//! HSL Secondary (73) is a 40-byte record whose fields are not known well enough to read; it is reported when it is not the
//! untouched default.

use filmcraft_geom::Vec2;
use filmcraft_project::{EffectInstance, Param, ParamValue};

/// `ParameterID`s of the binary parameters of Lumetri Color.
pub(crate) const RGB_CURVES: i64 = 39;
pub(crate) const HSL_SECONDARY: i64 = 73;
const WHEELS: i64 = 47;
const HUE_CURVES: [(i64, &str); 5] = [(42, "hue_vs_sat"), (106, "hue_vs_hue"), (108, "hue_vs_luma"), (110, "luma_vs_sat"), (112, "sat_vs_sat")];
const RGB_CURVE_IDS: [&str; 4] = ["curve_luma", "curve_red", "curve_green", "curve_blue"];

const CURVE_BYTES: usize = 520;
const MAX_POINTS: usize = 32;

/// What Premiere writes for an HSL Secondary nobody touched.
const HSL_DEFAULT: [u8; 40] = [0, 0, 0, 0, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0, 1];

/// Whether `id` is one of the binary parameters read here (or reported).
pub(crate) fn is_blob(id: i64) -> bool {
    id == RGB_CURVES || id == WHEELS || id == HSL_SECONDARY || HUE_CURVES.iter().any(|(i, _)| *i == id)
}

fn f64_at(b: &[u8], o: usize) -> Option<f64> {
    let v = f64::from_le_bytes(b.get(o..o.checked_add(8)?)?.try_into().ok()?);
    v.is_finite().then_some(v)
}

/// The points of the 520-byte curve at `at` (sorted by x, inside 0…1).
fn curve_points(b: &[u8], at: usize) -> Option<Vec<[f32; 2]>> {
    let count = u32::from_le_bytes(b.get(at + 4..at + 8)?.try_into().ok()?) as usize;
    let mut pts = Vec::new();
    for i in 0..count.min(MAX_POINTS) {
        let (x, y) = (f64_at(b, at + 8 + 16 * i)?, f64_at(b, at + 16 + 16 * i)?);
        pts.push([x.clamp(0.0, 1.0) as f32, y.clamp(0.0, 1.0) as f32]);
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    Some(pts)
}

fn set(inst: &mut EffectInstance, id: &str, v: ParamValue) {
    if let Some(p) = inst.params.get_mut(id) {
        *p = Param::new(v);
    }
}

/// Apply the binary parameter `id` (its decoded `data`) to a Lumetri effect. Returns `false` for HSL Secondary that is
/// not the default (nothing is read from it).
pub(crate) fn apply(inst: &mut EffectInstance, id: i64, data: &[u8]) -> bool {
    if id == RGB_CURVES {
        for (k, name) in RGB_CURVE_IDS.iter().enumerate() {
            let Some(pts) = curve_points(data, k * CURVE_BYTES) else { break };
            // an untouched curve is the identity line: leave the effect's own default
            if pts.len() >= 2 && !(pts.len() == 2 && pts[0] == [0.0, 0.0] && pts[1] == [1.0, 1.0]) {
                set(inst, name, ParamValue::Curve(pts));
            }
        }
    } else if let Some((_, name)) = HUE_CURVES.iter().find(|(i, _)| *i == id) {
        // no points: the curve is untouched (flat at its neutral)
        if let Some(pts) = curve_points(data, 0).filter(|p| !p.is_empty()) {
            set(inst, name, ParamValue::Curve(pts));
        }
    } else if id == WHEELS {
        for (k, (wheel, light)) in
            [("wheel_shadows", "wheel_shadows_l"), ("wheel_midtones", "wheel_midtones_l"), ("wheel_highlights", "wheel_highlights_l")].into_iter().enumerate()
        {
            let at = k * 24;
            let (Some(hue), Some(bright), Some(dist)) = (f64_at(data, at), f64_at(data, at + 8), f64_at(data, at + 16)) else { break };
            let (h, d) = (hue.to_radians(), dist.clamp(0.0, 1.0));
            if d > 1e-6 {
                set(inst, wheel, ParamValue::Vec2(Vec2::new(d * h.cos(), d * h.sin())));
            }
            let l = ((bright - 0.5) * 200.0).clamp(-100.0, 100.0);
            if l.abs() > 1e-6 {
                set(inst, light, ParamValue::Float(l));
            }
        }
    } else if id == HSL_SECONDARY {
        return data == HSL_DEFAULT;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::find_effect;

    fn curve(kind: i32, pts: &[(f64, f64)]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(kind.to_le_bytes());
        b.extend((pts.len() as u32).to_le_bytes());
        for i in 0..MAX_POINTS {
            let (x, y) = pts.get(i).copied().unwrap_or((0.0, 0.0));
            b.extend(x.to_le_bytes());
            b.extend(y.to_le_bytes());
        }
        assert_eq!(b.len(), CURVE_BYTES);
        b
    }

    fn lumetri() -> EffectInstance {
        find_effect("lumetri").unwrap().instance()
    }

    fn get(e: &EffectInstance, id: &str) -> ParamValue {
        e.param(id).unwrap().value.clone()
    }

    #[test]
    fn rgb_curves_are_luma_red_green_blue_and_untouched_ones_stay_default() {
        let mut data = curve(0, &[(0.0, 0.0), (0.5, 0.4), (1.0, 1.0)]);
        data.extend(curve(0, &[(0.0, 0.0), (1.0, 1.0)]));
        data.extend(curve(0, &[(0.0, 0.1), (1.0, 1.0)]));
        data.extend(curve(0, &[(0.0, 0.0), (1.0, 1.0)]));
        let mut e = lumetri();
        let before = get(&e, "curve_red");
        assert!(apply(&mut e, RGB_CURVES, &data));
        assert_eq!(get(&e, "curve_luma"), ParamValue::Curve(vec![[0.0, 0.0], [0.5, 0.4], [1.0, 1.0]]));
        assert_eq!(get(&e, "curve_red"), before);
        assert_eq!(get(&e, "curve_green"), ParamValue::Curve(vec![[0.0, 0.1], [1.0, 1.0]]));
    }

    #[test]
    fn hue_curves_come_in_by_their_ids_and_an_empty_one_is_neutral() {
        let mut e = lumetri();
        let neutral = get(&e, "hue_vs_sat");
        assert!(apply(&mut e, 42, &curve(1, &[])));
        assert_eq!(get(&e, "hue_vs_sat"), neutral);
        assert!(apply(&mut e, 110, &curve(2, &[(0.8, 0.7), (0.2, 0.3)])));
        assert_eq!(get(&e, "luma_vs_sat"), ParamValue::Curve(vec![[0.2, 0.3], [0.8, 0.7]]), "sorted by x");
    }

    #[test]
    fn wheels_are_hue_brightness_and_distance_and_damaged_blobs_are_ignored() {
        let mut data = Vec::new();
        for (h, b, d) in [(0.0, 0.5, 0.5), (90.0, 0.333, 0.25), (0.0, 0.5, 0.0), (0.0, 0.5, 0.0)] {
            for v in [h, b, d] {
                data.extend(f64::to_le_bytes(v));
            }
        }
        let mut e = lumetri();
        assert!(apply(&mut e, WHEELS, &data));
        let ParamValue::Vec2(s) = get(&e, "wheel_shadows") else { panic!("a wheel") };
        assert!((s.x - 0.5).abs() < 1e-9 && s.y.abs() < 1e-9, "hue 0 is red, to the right: {s:?}");
        let ParamValue::Vec2(m) = get(&e, "wheel_midtones") else { panic!("a wheel") };
        assert!(m.x.abs() < 1e-9 && (m.y - 0.25).abs() < 1e-9);
        let ParamValue::Float(l) = get(&e, "wheel_midtones_l") else { panic!("a level") };
        assert!((l + 33.4).abs() < 1e-9, "{l}");
        assert_eq!(get(&e, "wheel_highlights"), get(&lumetri(), "wheel_highlights"), "no distance: untouched");
        // too short / non-finite: nothing happens, and nothing panics
        let mut e = lumetri();
        assert!(apply(&mut e, WHEELS, &data[..20]));
        assert!(apply(&mut e, WHEELS, &f64::NAN.to_le_bytes().repeat(12)));
        assert!(apply(&mut e, RGB_CURVES, &[1, 2, 3]));
        assert_eq!(get(&e, "wheel_shadows"), get(&lumetri(), "wheel_shadows"));
    }

    #[test]
    fn hsl_secondary_is_only_reported_when_it_is_not_the_default() {
        let mut e = lumetri();
        assert!(apply(&mut e, HSL_SECONDARY, &HSL_DEFAULT));
        let mut edited = HSL_DEFAULT;
        edited[10] = 0x55;
        assert!(!apply(&mut e, HSL_SECONDARY, &edited));
    }
}
