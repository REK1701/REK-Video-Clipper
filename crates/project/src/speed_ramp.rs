//! Speed ramps: a clip whose `time_remap` effect has a keyed `speed`.
//!
//! The keys sit at **media time** (like every other effect key, so they stay with the footage when the clip is trimmed or
//! moved) and give the speed in % there. Between two keys the speed changes **linearly over the time the clip plays**
//! (Premiere's speed ramp), or, when the first key is a Hold, stays at that key's speed until the next. Before the first
//! key and after the last the speed stays at that key's.
//!
//! A ramp from `a` to `b` over media `s0..s1` takes `2 * (s1 - s0) / (a + b)` of timeline time (the mean speed times the
//! time covers the distance), and the speed at media position `s` inside it follows `v² = a² + (b² - a²) * (s - s0) / (s1 - s0)`,
//! so the position at any timeline time inside it has a closed form. Speeds must be above zero and finite; a ramp with a
//! freeze or a reverse in it is not one (the clip then plays at its average speed).

use super::*;

/// One key of a ramp: media position (ticks), speed (1.0 = 100 %), and whether the speed holds until the next key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RampKey {
    pub s: f64,
    pub v: f64,
    pub hold: bool,
}

/// Media position (ticks) reached `r` ticks of timeline time after standing at `s0`, for ramp keys sorted by position.
/// `keys` must not be empty and every speed must be above zero.
pub fn ramp_source(keys: &[RampKey], s0: f64, r: f64) -> f64 {
    let Some(last) = keys.last() else { return s0 };
    let (mut s, mut left) = (s0, r.max(0.0));
    let mut i = keys.partition_point(|k| k.s <= s);
    // every pass crosses one key, so this ends after at most `keys.len() + 1` passes
    loop {
        let Some(next) = keys.get(i) else { return s + last.v * left };
        let (sa, va, vb) = match i.checked_sub(1).and_then(|p| keys.get(p)) {
            Some(prev) => (prev.s, prev.v, if prev.hold { prev.v } else { next.v }),
            None => (s, next.v, next.v),
        };
        let span = (next.s - sa).max(1e-9);
        let now = (va * va + (vb * vb - va * va) * ((s - sa) / span).clamp(0.0, 1.0)).sqrt();
        let to_next = if now + vb > 0.0 { 2.0 * (next.s - s) / (now + vb) } else { f64::INFINITY };
        if left <= to_next {
            return if to_next.is_finite() && to_next > 0.0 { s + now * left + (vb - now) * left * left / (2.0 * to_next) } else { s + now * left };
        }
        left -= to_next;
        s = next.s;
        i += 1;
    }
}

impl TrackItem {
    /// The speed ramp of this clip, when its `time_remap` effect is on and keys at least two speeds above zero.
    pub fn speed_ramp(&self) -> Option<Vec<RampKey>> {
        if self.reverse {
            return None;
        }
        let fx = self.effect("time_remap").filter(|e| e.enabled)?;
        let p = fx.param("speed").filter(|p| p.keyframes.len() >= 2)?;
        let mut keys = Vec::with_capacity(p.keyframes.len());
        for k in &p.keyframes {
            let ParamValue::Float(pct) = k.value else { return None };
            let v = pct.abs() / 100.0;
            if !v.is_finite() || v <= 0.0 {
                return None;
            }
            keys.push(RampKey { s: k.time.0 as f64, v, hold: k.interp == Interpolation::Hold });
        }
        keys.sort_by(|a, b| a.s.total_cmp(&b.s));
        Some(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[(f64, f64, bool)]) -> Vec<RampKey> {
        v.iter().map(|&(s, v, hold)| RampKey { s, v, hold }).collect()
    }

    #[test]
    fn a_steady_speed_is_a_straight_line() {
        let k = keys(&[(0.0, 2.0, true), (1000.0, 2.0, true)]);
        assert_eq!(ramp_source(&k, 100.0, 50.0), 200.0);
        assert_eq!(ramp_source(&k, 100.0, 5000.0), 100.0 + 2.0 * 5000.0, "past the last key the speed stays");
        assert_eq!(ramp_source(&k, 100.0, 0.0), 100.0);
    }

    #[test]
    fn a_ramp_takes_the_mean_speed_times_the_time_to_cover_its_distance() {
        // 100 % down to 25 % over 1000 media ticks: 2 * 1000 / 1.25 = 1600 ticks of timeline time
        let k = keys(&[(0.0, 1.0, false), (1000.0, 0.25, true)]);
        assert!((ramp_source(&k, 0.0, 1600.0) - 1000.0).abs() < 1e-6);
        // and the speed is 1 at the start, so a little time moves about that far, and 0.25 at the end
        assert!((ramp_source(&k, 0.0, 1.0) - 1.0).abs() < 1e-3);
        let (a, b) = (ramp_source(&k, 0.0, 1599.0), ramp_source(&k, 0.0, 1600.0));
        assert!((b - a - 0.25).abs() < 1e-3, "the speed at the end of the ramp: {}", b - a);
        // starting part-way along (media 500, where v^2 = 1 - 0.9375 * 0.5)
        let v: f64 = (1.0_f64 - 0.9375 * 0.5).sqrt();
        assert!((ramp_source(&k, 500.0, 1.0) - 500.0 - v).abs() < 1e-3);
    }

    #[test]
    fn premieres_ramp_from_a_real_project_lands_on_its_keys() {
        // 100 % to 25 % between media 12.4124 s and 12.844 s (the keys' ticks), then 25 %: the retimed time of the ramp
        // is 0.6907 s, and a clip that starts 0.767 s before it ends 1.0 s into the 25 % part
        let t = |s: f64| s * 254_016_000_000.0;
        let k = keys(&[(0.0, 1.0, true), (t(12.4124), 1.0, false), (t(12.844_133_622_982_9), 0.25, true)]);
        let ramp_secs: f64 = 2.0 * (12.844_133_622_982_9 - 12.4124) / 1.25;
        assert!((ramp_secs - 0.6907).abs() < 0.001, "{ramp_secs}");
        let end_of_ramp = ramp_source(&k, t(12.4124), t(ramp_secs));
        assert!((end_of_ramp - t(12.844_133_622_982_9)).abs() < 1.0, "{end_of_ramp}");
        let later = ramp_source(&k, t(12.4124), t(ramp_secs + 1.0));
        assert!((later - t(12.844_133_622_982_9 + 0.25)).abs() < 1.0);
    }

    #[test]
    fn a_hold_key_is_a_step_and_a_ramp_key_before_a_hold_key_ramps_to_it() {
        let k = keys(&[(0.0, 1.0, true), (100.0, 3.0, true), (200.0, 3.0, true)]);
        // 100 ticks at 1x takes 100, then 3x: 150 ticks of timeline time is 50 + 100 ... = 100 + 3 * 50
        assert_eq!(ramp_source(&k, 0.0, 150.0), 250.0);
    }

    #[test]
    fn it_cannot_loop_or_panic_on_odd_keys() {
        assert_eq!(ramp_source(&[], 5.0, 10.0), 5.0);
        let one = keys(&[(10.0, 2.0, false)]);
        assert_eq!(ramp_source(&one, 0.0, 4.0), 8.0);
        let same = keys(&[(10.0, 1.0, false), (10.0, 2.0, false), (10.0, 3.0, true)]);
        assert!(ramp_source(&same, 0.0, 100.0).is_finite());
        assert!(ramp_source(&same, 0.0, -5.0).is_finite());
        let nan = keys(&[(0.0, 1.0, false), (f64::NAN, 1.0, false)]);
        let _ = ramp_source(&nan, 0.0, 10.0);
    }

    #[test]
    fn a_clip_with_a_ramp_plays_its_media_through_the_ramp_and_without_one_at_its_speed() {
        let mut it = item_with_speed_keys(&[(0, 100.0), (1000, 100.0), (1500, 25.0)]);
        it.effects[0].params.get_mut("speed").unwrap().keyframes[1].interp = Interpolation::Linear;
        let at = |it: &TrackItem, t: i64| it.source_time_at(Tick(1000 + t)).0;
        assert_eq!(at(&it, 0), 0);
        assert_eq!(at(&it, 500), 500, "100 % up to the first key");
        // 1000..1500 media at 100 % to 25 %: 2 * 500 / 1.25 = 800 ticks
        assert!((at(&it, 1000 + 800) - 1500).abs() <= 1);
        assert!((at(&it, 1000 + 800 + 400) - 1600).abs() <= 1, "then 25 %");
        assert_eq!(it.source_out(), it.source_time_at(it.end()), "the end is on the ramp too");
        // reversed, or with the effect switched off, it is the plain speed
        let mut plain = it.clone();
        plain.effects[0].enabled = false;
        plain.speed = 2.0;
        assert_eq!(plain.source_time_at(Tick(1000 + 100)).0, 200);
        plain.effects[0].enabled = true;
        plain.reverse = true;
        assert_eq!(plain.speed_ramp(), None);
    }

    #[test]
    fn speeds_that_are_zero_or_not_numbers_are_not_a_ramp() {
        for bad in [0.0, f64::NAN, f64::INFINITY] {
            assert_eq!(item_with_speed_keys(&[(0, 100.0), (10, bad)]).speed_ramp(), None);
        }
        assert_eq!(item_with_speed_keys(&[(0, 100.0)]).speed_ramp(), None, "one key is not a ramp");
        assert!(item_with_speed_keys(&[(10, 50.0), (0, 100.0)]).speed_ramp().is_some_and(|k| k[0].s == 0.0), "sorted by position");
    }

    fn item_with_speed_keys(pcts: &[(i64, f64)]) -> TrackItem {
        let mut it = test_item();
        let def = find_effect("time_remap").expect("time remap");
        let mut fx = def.instance();
        let mut p = Param::new(ParamValue::Float(100.0));
        for (t, v) in pcts {
            p.keyframes.push(Keyframe::new(Tick(*t), ParamValue::Float(*v)));
        }
        fx.params.insert("speed".into(), p);
        it.effects.push(fx);
        it
    }

    fn test_item() -> TrackItem {
        TrackItem {
            id: ClipId(1),
            item: ItemId(1),
            name: String::new(),
            label: Label::Iris,
            custom_label_color: None,
            start: Tick(1000),
            duration: Tick(4000),
            source_in: Tick(0),
            speed: 1.0,
            reverse: false,
            enabled: true,
            link: None,
            group: None,
            effects: Vec::new(),
            markers: Vec::new(),
            gain_db: 0.0,
            frame_hold: None,
            scale_to_frame: false,
            essential: None,
            multicam: None,
            time_interpolation: Default::default(),
            maintain_pitch: false,
            hold_filters: false,
            field_options: None,
            source_channels: Vec::new(),
            audio_stream: 0,
            graphic: None,
        }
    }
}
