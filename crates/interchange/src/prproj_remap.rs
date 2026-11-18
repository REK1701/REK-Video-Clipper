//! Time remapping (variable speed) in a Premiere project.
//!
//! A remapped clip's `Clip` element holds a `TimeRemapping` whose `Speed` parameter (a `TimeComponentParam`, despite the
//! name) is the remap curve: keyframes `time,value,code,…` where `time` is the clip's own (retimed) time in ticks, `value`
//! is the media time **in seconds** it shows, and `code` is the key's interpolation: 6 linear, and a 7 followed by an 8
//! marks a **speed ramp** between them. What was read from three clips of a real project (100 % for 12.4 s, a 0.69 s ramp
//! down to 25 %, then 25 % to the end of the footage; the last key's value was the footage's length): the ramp's media
//! distance is the mean of the speeds either side of it times its time, so a ramp is a linear change of speed. The clip's
//! `InPoint` and `OutPoint` are positions on the retimed time (their difference is the clip's length on the timeline).
//!
//! The curve becomes speed keys at media time (`filmcraft_project::speed_ramp`): one per constant segment (a hold) and
//! one at the start of each ramp, plus one at the end. A curve with a freeze or a reverse in it (a segment that does not
//! advance) cannot be one, and the clip is then left at its average speed.

use filmcraft_time::TICKS_PER_SECOND;

/// One key of the remap curve: the clip's retimed time (ticks), the media time it shows (ticks), and Premiere's interpolation code.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CurveKey {
    pub u: i64,
    pub s: f64,
    pub code: i64,
}

/// A speed key for our `time_remap` effect: media position (ticks), speed (%), and whether it holds until the next key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SpeedKey {
    pub s: i64,
    pub percent: f64,
    pub hold: bool,
}

/// What a remapped clip comes in as.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Remap {
    /// Media time of the clip's first and last frame (ticks).
    pub source_in: i64,
    pub source_out: i64,
    pub keys: Vec<SpeedKey>,
}

/// The most keys read from one curve.
const MAX_KEYS: usize = 4096;

/// The keys of a `Keyframes` text (`time,value,code,…;` per key), sorted by time.
pub(crate) fn parse(text: &str) -> Vec<CurveKey> {
    let mut keys: Vec<CurveKey> = text
        .split(';')
        .filter_map(|k| {
            let mut f = k.split(',');
            let u = f.next()?.trim().parse::<i64>().ok()?;
            let seconds = f.next()?.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
            let code = f.next().and_then(|c| c.trim().parse::<i64>().ok()).unwrap_or(6);
            Some(CurveKey { u, s: seconds * TICKS_PER_SECOND as f64, code })
        })
        .take(MAX_KEYS)
        .collect();
    keys.sort_by_key(|k| k.u);
    keys
}

/// The remap of the clip that plays the curve from retimed time `in_u` to `out_u`, or `None` when the curve is not one we can follow.
pub(crate) fn remap(curve: &[CurveKey], in_u: i64, out_u: i64) -> Option<Remap> {
    let n = curve.len();
    if n < 2 || out_u <= in_u {
        return None;
    }
    // the speed of each segment: it must move forward through the media
    let mut slope = Vec::with_capacity(n - 1);
    for w in curve.windows(2) {
        let (du, ds) = ((w[1].u - w[0].u) as f64, w[1].s - w[0].s);
        let m = ds / du;
        if du <= 0.0 || !m.is_finite() || m <= 1e-6 {
            return None;
        }
        slope.push(m);
    }
    // a ramp is a segment from a key coded 7 to one coded 8 whose neighbours are steady and whose media distance is the
    // mean of their speeds times its time (otherwise it is read as a steady segment, which still ends on the same frames)
    let ramp: Vec<bool> = (0..slope.len())
        .map(|j| {
            let (Some(before), Some(after)) = (j.checked_sub(1).and_then(|p| slope.get(p)), slope.get(j + 1)) else { return false };
            curve[j].code == 7 && curve[j + 1].code == 8 && (slope[j] - (before + after) / 2.0).abs() <= 0.02 * slope[j]
        })
        .collect();
    let seg_ramp = |j: usize| ramp.get(j).copied().unwrap_or(false);
    // the speed at the start of segment `j`, and the media time `x` ticks into it
    let start_speed = |j: usize| if seg_ramp(j) { slope[j - 1] } else { slope[j] };
    let at = |u: i64| -> f64 {
        let j = curve.partition_point(|k| k.u <= u).saturating_sub(1).min(slope.len() - 1);
        let x = (u - curve[j].u) as f64;
        if seg_ramp(j) {
            let (a, b) = (slope[j - 1], slope[j + 1]);
            let du = (curve[j + 1].u - curve[j].u) as f64;
            curve[j].s + a * x + (b - a) * x * x / (2.0 * du)
        } else {
            curve[j].s + slope[j] * x
        }
    };
    let mut keys: Vec<SpeedKey> =
        (0..slope.len()).map(|j| SpeedKey { s: curve[j].s.round() as i64, percent: start_speed(j) * 100.0, hold: !seg_ramp(j) }).collect();
    let last = slope.len() - 1;
    keys.push(SpeedKey { s: curve[n - 1].s.round() as i64, percent: slope[last] * 100.0, hold: true });
    Some(Remap { source_in: at(in_u).round() as i64, source_out: at(out_u).round() as i64, keys })
}

/// The media time (ticks) at retimed time `u` read straight off the curve between its keys (a freeze or a reverse included),
/// continuing the first and last segment past the ends. `None` for fewer than two keys.
pub(crate) fn media_at(curve: &[CurveKey], u: i64) -> Option<f64> {
    if curve.len() < 2 {
        return None;
    }
    let j = curve.partition_point(|k| k.u <= u).saturating_sub(1).min(curve.len() - 2);
    let (a, b) = (curve.get(j)?, curve.get(j + 1)?);
    let du = (b.u - a.u) as f64;
    let slope = if du > 0.0 { (b.s - a.s) / du } else { 0.0 };
    Some(a.s + slope * (u - a.u) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: f64 = TICKS_PER_SECOND as f64;

    /// The first remapped clip of the real project.
    const REAL: &str = "0,0.000000000000000000000000,6,0,0,0,0,0;3152948198400,12.412399999999999877786649,7,0,0,0,0,0;3328415795161,12.844133622982901954401314,8,0,0,0,0,0;9093954001498,18.518518510487528061503326,6,0,0,0,0,0;";

    #[test]
    fn the_curve_of_a_real_clip_is_a_steady_part_a_ramp_and_a_slow_part() {
        let c = parse(REAL);
        assert_eq!(c.len(), 4);
        let (in_u, out_u) = (2_958_007_852_800, 3_559_780_224_000);
        let r = remap(&c, in_u, out_u).expect("a remap");
        // the in point is 11.645 s in: still 100 % there, so the media time is the same
        assert!((r.source_in as f64 / SEC - 11.6451).abs() < 0.001, "{}", r.source_in as f64 / SEC);
        assert_eq!(r.keys.len(), 4);
        let pct: Vec<f64> = r.keys.iter().map(|k| (k.percent * 10.0).round() / 10.0).collect();
        assert_eq!(pct, vec![100.0, 100.0, 25.0, 25.0], "steady, the ramp's start, then slow");
        assert_eq!(r.keys.iter().map(|k| k.hold).collect::<Vec<_>>(), vec![true, false, true, true]);
        // the clip ends 0.91 s into the slow part
        let expect_out = c[2].s + 0.25 * ((out_u - c[2].u) as f64);
        assert!((r.source_out as f64 - expect_out).abs() < 2.0, "{} against {}", r.source_out as f64 / SEC, expect_out / SEC);
    }

    #[test]
    fn the_ramp_keys_play_back_to_the_same_media_as_the_curve() {
        use filmcraft_project::{RampKey, ramp_source};
        let c = parse(REAL);
        let (in_u, out_u) = (2_958_007_852_800i64, 3_559_780_224_000i64);
        let r = remap(&c, in_u, out_u).unwrap();
        let keys: Vec<RampKey> = r.keys.iter().map(|k| RampKey { s: k.s as f64, v: k.percent / 100.0, hold: k.hold }).collect();
        let end = ramp_source(&keys, r.source_in as f64, (out_u - in_u) as f64);
        assert!((end - r.source_out as f64).abs() < SEC * 0.002, "our engine ends at {} s, the curve at {} s", end / SEC, r.source_out as f64 / SEC);
        // and half way through
        let mid_u = (in_u + out_u) / 2;
        let mid = ramp_source(&keys, r.source_in as f64, (mid_u - in_u) as f64);
        let expected = remap(&c, in_u, mid_u).unwrap().source_out as f64;
        assert!((mid - expected).abs() < SEC * 0.002, "{} against {}", mid / SEC, expected / SEC);
    }

    #[test]
    fn a_curve_with_a_freeze_or_a_reverse_is_not_followed() {
        let key = |u: i64, s: f64| CurveKey { u, s: s * SEC, code: 6 };
        assert!(remap(&[key(0, 0.0), key(100, 5.0)], 0, 100).is_some());
        assert!(remap(&[key(0, 0.0), key(100, 5.0), key(200, 5.0)], 0, 100).is_none(), "a freeze");
        assert!(remap(&[key(0, 0.0), key(100, 5.0), key(200, 4.0)], 0, 100).is_none(), "a reverse");
        assert!(remap(&[key(0, 0.0)], 0, 100).is_none());
        assert!(remap(&[key(0, 0.0), key(100, 5.0)], 50, 50).is_none());
        assert!(remap(&[key(0, 0.0), key(0, 5.0)], 0, 100).is_none(), "two keys at one time");
    }

    #[test]
    fn steady_segments_are_a_speed_step_and_a_ramp_that_does_not_add_up_is_steady() {
        let key = |u: i64, s: f64, code: i64| CurveKey { u, s: s * SEC, code };
        // 100 % for 10 s, then 50 % for 10 s
        let r = remap(&[key(0, 0.0, 6), key(10 * SEC as i64, 10.0, 6), key(20 * SEC as i64, 15.0, 6)], 0, 20 * SEC as i64).unwrap();
        assert_eq!(r.keys.iter().map(|k| k.percent.round()).collect::<Vec<_>>(), vec![100.0, 50.0, 50.0]);
        assert!(r.keys.iter().all(|k| k.hold));
        assert_eq!(r.source_out, (15.0 * SEC) as i64);
        // a 7 to 8 pair whose distance is not the mean of its neighbours' speeds is read as steady
        let odd = [key(0, 0.0, 6), key(10 * SEC as i64, 10.0, 7), key(12 * SEC as i64, 20.0, 8), key(30 * SEC as i64, 30.0, 6)];
        let r = remap(&odd, 0, 30 * SEC as i64).unwrap();
        assert!(r.keys.iter().all(|k| k.hold));
    }

    #[test]
    fn damaged_text_gives_fewer_keys_not_a_panic() {
        assert!(parse("").is_empty());
        assert_eq!(parse("1,2,3;x,y;9,NaN,6;5,1.5,7").len(), 2);
        assert!(remap(&parse("1,2,3;x,y"), 0, 10).is_none());
    }

    #[test]
    fn media_time_is_read_off_the_curve_even_where_it_freezes_or_reverses() {
        let key = |u: i64, s: f64| CurveKey { u, s: s * SEC, code: 6 };
        let c = [key(0, 0.0), key(100, 5.0), key(200, 5.0), key(300, 2.0)];
        assert_eq!(media_at(&c, 50), Some(2.5 * SEC));
        assert_eq!(media_at(&c, 150), Some(5.0 * SEC));
        assert_eq!(media_at(&c, 250), Some(3.5 * SEC));
        assert_eq!(media_at(&c, 400), Some(-SEC), "the last segment goes on");
        assert_eq!(media_at(&c[..1], 0), None);
    }
}
