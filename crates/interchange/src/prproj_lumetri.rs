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
//! **HSL Secondary's key** (73) is 40 bytes: a flag byte (1 once a key colour has been picked, 0 for a fresh effect), then
//! hue, saturation and lightness, each three little-endian `f32` (centre, range, tolerance: fractions of the hue circle,
//! or of 0…1) and an enabled byte. The layout is the one Effect Craft documents (MIT / Apache); the projects seen here
//! only hold keys that were never picked, so a picked key has not been checked against a real Premiere project. The
//! range is taken as the half width and the tolerances as the softness. Our key has no upper saturation limit; the
//! import says so when a project sets one.

use filmcraft_geom::Vec2;
use filmcraft_project::{EffectInstance, Param, ParamValue};

/// `ParameterID`s of the binary parameters of Lumetri Color.
pub(crate) const RGB_CURVES: i64 = 39;
pub(crate) const HSL_SECONDARY: i64 = 73;
/// HSL Secondary's own on / off switch (a plain parameter).
pub(crate) const HSL_SWITCH: i64 = 68;
const WHEELS: i64 = 47;
const HUE_CURVES: [(i64, &str); 5] = [(42, "hue_vs_sat"), (106, "hue_vs_hue"), (108, "hue_vs_luma"), (110, "luma_vs_sat"), (112, "sat_vs_sat")];
const RGB_CURVE_IDS: [&str; 4] = ["curve_luma", "curve_red", "curve_green", "curve_blue"];

const CURVE_BYTES: usize = 520;
const MAX_POINTS: usize = 32;

/// What Premiere writes for an HSL Secondary nobody touched (only the tests compare against it).
#[cfg(test)]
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

/// What reading one binary parameter came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    Done,
    /// The data was not in a form that can be read; nothing was taken from it.
    Unreadable,
    /// Read, but part of it has no equivalent in our Color Grading (what).
    Partly(&'static str),
}

/// HSL Secondary's key: whether a colour was picked, then hue, saturation and lightness as (centre, range, tolerance, on).
struct HslKey {
    picked: bool,
    channels: [(f64, f64, f64, bool); 3],
}

fn f32_at(b: &[u8], o: usize) -> Option<f64> {
    let v = f32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?);
    v.is_finite().then_some(f64::from(v))
}

fn hsl_key(d: &[u8]) -> Option<HslKey> {
    if d.len() != 40 {
        return None;
    }
    let picked = match d.first()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let channel = |at: usize| -> Option<(f64, f64, f64, bool)> {
        let on = match d.get(at + 12)? {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some((f32_at(d, at)?, f32_at(d, at + 4)?, f32_at(d, at + 8)?, on))
    };
    Some(HslKey { picked, channels: [channel(1)?, channel(14)?, channel(27)?] })
}

/// Put a picked HSL key onto our HSL Secondary (which it also switches on).
fn apply_hsl_key(inst: &mut EffectInstance, k: &HslKey) -> Read {
    let [(hc, hr, ht, hon), (sc, sr, st, son), (lc, lr, lt, lon)] = k.channels;
    let pct = |v: f64| (v * 100.0).clamp(0.0, 100.0);
    set(inst, "hsl_on", ParamValue::Bool(true));
    set(inst, "hsl_hue", ParamValue::Float((hc * 360.0).rem_euclid(360.0)));
    set(inst, "hsl_hue_range", ParamValue::Float(if hon { (hr * 360.0).clamp(1.0, 180.0) } else { 180.0 }));
    set(inst, "hsl_sat_min", ParamValue::Float(if son { pct(sc - sr) } else { 0.0 }));
    set(inst, "hsl_luma_min", ParamValue::Float(if lon { pct(lc - lr) } else { 0.0 }));
    set(inst, "hsl_luma_max", ParamValue::Float(if lon { pct(lc + lr) } else { 100.0 }));
    // one softness for the whole key: the widest of the three tolerances
    let soft = [(hon, ht), (son, st), (lon, lt)].into_iter().filter(|(on, _)| *on).map(|(_, t)| pct(t)).fold(0.0, f64::max);
    set(inst, "hsl_soft", ParamValue::Float(soft));
    if son && pct(sc + sr) < 99.0 { Read::Partly("saturation upper limit") } else { Read::Done }
}

/// Apply the binary parameter `id` (its decoded `data`) to a Lumetri effect.
pub(crate) fn apply(inst: &mut EffectInstance, id: i64, data: &[u8]) -> Read {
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
        // a key that was never picked selects nothing: the HSL Secondary stays off
        return match hsl_key(data) {
            None => Read::Unreadable,
            Some(k) if k.picked => apply_hsl_key(inst, &k),
            Some(_) => Read::Done,
        };
    }
    Read::Done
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
        assert_eq!(apply(&mut e, RGB_CURVES, &data), Read::Done);
        assert_eq!(get(&e, "curve_luma"), ParamValue::Curve(vec![[0.0, 0.0], [0.5, 0.4], [1.0, 1.0]]));
        assert_eq!(get(&e, "curve_red"), before);
        assert_eq!(get(&e, "curve_green"), ParamValue::Curve(vec![[0.0, 0.1], [1.0, 1.0]]));
    }

    #[test]
    fn hue_curves_come_in_by_their_ids_and_an_empty_one_is_neutral() {
        let mut e = lumetri();
        let neutral = get(&e, "hue_vs_sat");
        assert_eq!(apply(&mut e, 42, &curve(1, &[])), Read::Done);
        assert_eq!(get(&e, "hue_vs_sat"), neutral);
        assert_eq!(apply(&mut e, 110, &curve(2, &[(0.8, 0.7), (0.2, 0.3)])), Read::Done);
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
        assert_eq!(apply(&mut e, WHEELS, &data), Read::Done);
        let ParamValue::Vec2(s) = get(&e, "wheel_shadows") else { panic!("a wheel") };
        assert!((s.x - 0.5).abs() < 1e-9 && s.y.abs() < 1e-9, "hue 0 is red, to the right: {s:?}");
        let ParamValue::Vec2(m) = get(&e, "wheel_midtones") else { panic!("a wheel") };
        assert!(m.x.abs() < 1e-9 && (m.y - 0.25).abs() < 1e-9);
        let ParamValue::Float(l) = get(&e, "wheel_midtones_l") else { panic!("a level") };
        assert!((l + 33.4).abs() < 1e-9, "{l}");
        assert_eq!(get(&e, "wheel_highlights"), get(&lumetri(), "wheel_highlights"), "no distance: untouched");
        // too short / non-finite: nothing happens, and nothing panics
        let mut e = lumetri();
        apply(&mut e, WHEELS, &data[..20]);
        apply(&mut e, WHEELS, &f64::NAN.to_le_bytes().repeat(12));
        apply(&mut e, RGB_CURVES, &[1, 2, 3]);
        assert_eq!(get(&e, "wheel_shadows"), get(&lumetri(), "wheel_shadows"));
    }

    /// An HSL key as Premiere writes it: flag, then (centre, range, tolerance, on) for hue, saturation and lightness.
    fn key(picked: bool, ch: [(f32, f32, f32, bool); 3]) -> Vec<u8> {
        let mut b = vec![u8::from(picked)];
        for (c, r, t, on) in ch {
            for v in [c, r, t] {
                b.extend(v.to_le_bytes());
            }
            b.push(u8::from(on));
        }
        assert_eq!(b.len(), 40);
        b
    }

    fn num(e: &EffectInstance, id: &str) -> f64 {
        match get(e, id) {
            ParamValue::Float(v) => v,
            other => panic!("{id}: {other:?}"),
        }
    }

    #[test]
    fn the_untouched_key_selects_nothing_and_leaves_hsl_secondary_off() {
        assert_eq!(&key(false, [(0.5, 0.0, 0.0, true); 3])[..], &HSL_DEFAULT[..], "the layout reproduces Premiere's own default");
        let mut e = lumetri();
        assert_eq!(apply(&mut e, HSL_SECONDARY, &HSL_DEFAULT), Read::Done);
        assert_eq!(get(&e, "hsl_on"), ParamValue::Bool(false));
        // a key that holds numbers but never had a colour picked still selects nothing
        let d = key(false, [(0.5, 0.0, 0.005, true), (0.5, 0.0, 0.0, true), (0.5, 0.0, 0.0, true)]);
        assert_eq!(apply(&mut e, HSL_SECONDARY, &d), Read::Done);
        assert_eq!(get(&e, "hsl_on"), ParamValue::Bool(false));
    }

    #[test]
    fn a_picked_key_becomes_our_hue_saturation_and_luma_limits() {
        let mut e = lumetri();
        // hue 201.6 degrees +-18, saturation 0.5 +-0.3, lightness 0.4 +-0.2, tolerance 0.1 on hue and 0.05 elsewhere
        let d = key(true, [(0.56, 0.05, 0.1, true), (0.5, 0.3, 0.05, true), (0.4, 0.2, 0.05, true)]);
        assert_eq!(apply(&mut e, HSL_SECONDARY, &d), Read::Partly("saturation upper limit"), "0.5 +- 0.3 stops at 80 %");
        assert_eq!(get(&e, "hsl_on"), ParamValue::Bool(true));
        assert!((num(&e, "hsl_hue") - 201.6).abs() < 0.01 && (num(&e, "hsl_hue_range") - 18.0).abs() < 0.01);
        assert!((num(&e, "hsl_sat_min") - 20.0).abs() < 0.01);
        assert!((num(&e, "hsl_luma_min") - 20.0).abs() < 0.01 && (num(&e, "hsl_luma_max") - 60.0).abs() < 0.01);
        assert!((num(&e, "hsl_soft") - 10.0).abs() < 0.01, "the widest tolerance: {}", num(&e, "hsl_soft"));
    }

    #[test]
    fn a_saturation_ceiling_is_reported_and_a_switched_off_band_is_open() {
        let mut e = lumetri();
        let d = key(true, [(0.1, 0.05, 0.0, false), (0.5, 0.2, 0.0, true), (0.5, 0.5, 0.0, false)]);
        assert_eq!(apply(&mut e, HSL_SECONDARY, &d), Read::Partly("saturation upper limit"));
        assert_eq!(num(&e, "hsl_hue_range"), 180.0, "hue switched off: every hue");
        assert_eq!((num(&e, "hsl_luma_min"), num(&e, "hsl_luma_max")), (0.0, 100.0), "luma switched off: every lightness");
    }

    #[test]
    fn a_damaged_key_is_unreadable_not_a_panic() {
        let mut e = lumetri();
        let before = get(&e, "hsl_hue");
        let mut bad_flag = key(true, [(0.5, 0.0, 0.0, true); 3]);
        bad_flag[13] = 7;
        for d in [vec![], vec![1u8; 39], vec![2u8; 40], key(true, [(f32::NAN, 0.0, 0.0, true); 3]), bad_flag] {
            assert_eq!(apply(&mut e, HSL_SECONDARY, &d), Read::Unreadable);
        }
        assert_eq!(get(&e, "hsl_hue"), before);
        assert_eq!(get(&e, "hsl_on"), ParamValue::Bool(false));
    }
}
