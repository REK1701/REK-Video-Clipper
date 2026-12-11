//! Premiere's audio effects, translated to ours.
//!
//! An audio effect in a Premiere project (an `AudioFilterComponent`) keeps its settings as **normalised numbers**: each
//! parameter's `CurrentValue` is a fraction of the setting's own range (0 to 1), not the value in the unit the name
//! shows. Nothing in the project says what the range is, so a value is turned into ours from what the user's own
//! projects show (the Survivors project's 1 500 Graphic Equalizers, 250 Surround Reverbs, 170 Hard Limiters and so on):
//!
//! * a **percentage** setting is the fraction itself (0.4 is 40 %);
//! * the **legacy EQ's gains** step by exactly 0.0025 and sit on 0.5 when flat, which is 0.1 dB steps over a ±20 dB
//!   slider, and its frequencies come out as round numbers (300, 260, 280, 250, 9 800 Hz) when scaled by 19 800
//!   (the mid bands by 19 980);
//! * the **Graphic Equalizer** bands step by 1/385 (Range 0.39) or 1/280 (Range 0.29), which are 0.1 dB steps over 38.5
//!   and 28 dB, so a band is `(v − 0.5)` times a span that grows with its Range setting;
//! * the **Hard Limiter**'s Input Boost moves 1/75 per dB (a clip at 0.70667 beside the others at 0.69333 is +1 dB), and
//!   its Maximum Amplitude sits at 0.99 for the default −0.1 dB;
//! * a setting whose range could not be worked out (the limiter's look-ahead and release time, which every clip of the
//!   project leaves at their defaults) is the default scaled by how far the value is from the default's own number.
//!
//! These are estimates (the report says so): they put a setting where the user left it to within the accuracy of the
//! inferred range, and keep the effect on, so the sound is close and the settings are there to adjust.

/// How a Premiere number becomes the value of one of our parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Conv {
    /// The fraction as a percentage.
    Percent,
    /// `lo + v × (hi − lo)`.
    Span(f64, f64),
    /// Decibels: `(v − zero) × span`.
    Db { zero: f64, span: f64 },
    /// Hertz: `v × scale`.
    Hz(f64),
    /// A value only the default of is known: `to × v / at`.
    FromDefault { at: f64, to: f64 },
    /// An on/off switch.
    Flag,
    /// The whole semitones of a pitch shift stored as a fraction of ±12 semitones.
    Semitones,
    /// What is left of that shift in cents.
    Cents,
    /// A bandwidth in octaves (a fraction of 11) as the Q of a peaking filter.
    OctavesToQ,
}

/// A converted value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Applied {
    Float(f64),
    Bool(bool),
}

impl Conv {
    pub(crate) fn apply(self, v: f64) -> Applied {
        Applied::Float(match self {
            Conv::Flag => return Applied::Bool(v >= 0.5),
            Conv::Percent => v * 100.0,
            Conv::Span(lo, hi) => lo + v * (hi - lo),
            Conv::Db { zero, span } => (v - zero) * span,
            Conv::Hz(scale) => v * scale,
            Conv::FromDefault { at, to } => {
                if at.abs() < 1e-12 {
                    to
                } else {
                    to * v / at
                }
            }
            Conv::Semitones => ((v - 0.5) * 24.0).round(),
            Conv::Cents => {
                let total = (v - 0.5) * 24.0;
                (total - total.round()) * 100.0
            }
            Conv::OctavesToQ => {
                let octaves = (v * 11.0).max(0.05);
                let two_n = 2f64.powf(octaves);
                two_n.sqrt() / (two_n - 1.0)
            }
        })
    }
}

/// One setting: the name of Premiere's parameter, the id of ours and how one becomes the other.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rule {
    pub from: &'static str,
    pub to: &'static str,
    pub conv: Conv,
}

const fn rule(from: &'static str, to: &'static str, conv: Conv) -> Rule {
    Rule { from, to, conv }
}

/// How faithfully an effect's settings come across.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Quality {
    /// The effect has no settings to translate.
    Exact,
    /// The settings are translated (estimated from the user's projects).
    Estimated,
    /// Premiere's effect is a different one from ours with the same job; the settings are carried by meaning.
    Similar,
    /// The effect is added with its default settings: its numbers could not be read.
    DefaultsOnly,
}

/// What to do with one Premiere audio effect.
#[derive(Debug)]
pub(crate) struct Plan {
    /// The id of our effect.
    pub ours: &'static str,
    pub rules: Vec<Rule>,
    pub quality: Quality,
}

fn plan_of(ours: &'static str, quality: Quality, rules: Vec<Rule>) -> Plan {
    Plan { ours, rules, quality }
}

/// The span in dB of a Graphic Equalizer's sliders for its Range setting (a clip at 0.2911 steps 0.1 dB over 28 dB and one at
/// 0.3924 over 38.5 dB; the span is taken to grow in a straight line between them).
fn graphic_span(range: Option<f64>) -> f64 {
    let range = range.unwrap_or(0.3924);
    (28.0 + (range - 0.29114) * 103.6).clamp(6.0, 96.0)
}

const BAND_NAMES: [&str; 10] =
    ["EQ Band 1", "EQ Band 2", "EQ Band 3", "EQ Band 4", "EQ Band 5", "EQ Band 6", "EQ Band 7", "EQ Band 8", "EQ Band 9", "EQ Band 10"];
const BAND_IDS: [&str; 10] = ["b1", "b2", "b3", "b4", "b5", "b6", "b7", "b8", "b9", "b10"];

/// The plan for the Premiere audio effect shown as `display`; `get` reads one of its parameters' (first) value by name.
/// `None`: there is no effect of ours to stand in for it.
pub(crate) fn plan(display: &str, get: &dyn Fn(&str) -> Option<f64>) -> Option<Plan> {
    use Conv::{Db, FromDefault, Percent, Span};
    Some(match display {
        "Graphic Equalizer (10 Bands)" => {
            let span = graphic_span(get("Range"));
            let mut rules: Vec<Rule> = BAND_NAMES.iter().zip(BAND_IDS).map(|(n, id)| rule(n, id, Db { zero: 0.5, span })).collect();
            rules.push(rule("Gain", "gain", Db { zero: 0.5, span: 32.0 }));
            plan_of("graphic_eq", Quality::Estimated, rules)
        }
        "Studio Reverb" => plan_of(
            "studio_reverb",
            Quality::Estimated,
            vec![
                rule("Room Size", "room", Percent),
                rule("Decay", "decay", Percent),
                rule("Damping", "damping", Percent),
                rule("Dry Output Level", "dry", Percent),
                rule("Wet Output Level", "wet", Percent),
            ],
        ),
        "Surround Reverb" => {
            let mix = get("Mix");
            // The ranges below are the ones Premiere's own Surround Reverb window shows (read off it by the user): Room Size,
            // Damping LF and HF 10 to 100 %, Pre-Delay 0 to 100 ms, Front and Surround Width 0 to 300 %, the balances
            // ±100 %, Gain ±18 dB. A stored Damping HF of 0.7 is the 73 % the window shows, and a Gain of 0.6944 is +7 dB.
            // The input levels' 100 % is stored as 0.564, so their range is taken to run to 177.3 %.
            let mut rules = vec![
                rule("Center Input Gain", "center_input", Span(0.0, 177.3)),
                rule("LFE Input Gain", "lfe_input", Span(0.0, 177.3)),
                rule("Room Size", "room_size", Span(10.0, 100.0)),
                rule("Damping LF", "damping_lf", Span(10.0, 100.0)),
                rule("Damping HF", "damping", Span(10.0, 100.0)),
                rule("Pre-Delay", "predelay", Span(0.0, 100.0)),
                rule("Front Width", "width", Span(0.0, 300.0)),
                rule("Surround Width", "surround_width", Span(0.0, 300.0)),
                rule("Center Wet Level", "center_wet", Percent),
                rule("Left Right Balance", "lr_balance", Span(-100.0, 100.0)),
                rule("Front Back Balance", "fb_balance", Span(-100.0, 100.0)),
                rule("Gain", "gain", Span(-18.0, 18.0)),
                rule("Mix", "wet", Percent),
            ];
            if mix.is_some() {
                // Premiere's Mix is the share of wet signal: the dry share is what is left
                rules.push(rule("Mix", "dry", Db { zero: 1.0, span: -100.0 }));
            }
            plan_of("surround_reverb", Quality::Estimated, rules)
        }
        "DeNoise" => plan_of("denoise", Quality::Estimated, vec![rule("Amount", "amount", Percent)]),
        // a different algorithm with the same job (it learns the noise and takes it out); its strength carries across
        "Adaptive Noise Reduction" => plan_of("denoise", Quality::Similar, vec![rule("Reduce Noise By", "amount", Percent)]),
        "Hard Limiter" => plan_of(
            "hard_limiter",
            Quality::Estimated,
            vec![
                rule("Maximum Amplitude", "max", Db { zero: 1.0, span: 10.0 }),
                rule("Input Boost", "boost", Db { zero: 0.693_333_33, span: 75.0 }),
                rule("Look-Ahead Time", "lookahead", FromDefault { at: 0.133_333, to: 7.0 }),
                rule("Release Time", "release", FromDefault { at: 0.375, to: 100.0 }),
            ],
        ),
        // Premiere's classic EQ: a low shelf, three bells and a high shelf, each with gain in ±20 dB
        "EQ" => plan_of(
            "parametric_eq",
            Quality::Estimated,
            vec![
                rule("OutputGain", "master_gain", Db { zero: 0.5, span: 40.0 }),
                rule("LowOnOff", "low_on", Conv::Flag),
                rule("LowFreq", "low_freq", Conv::Hz(19_800.0)),
                rule("LowGain", "low_gain", Db { zero: 0.5, span: 40.0 }),
                rule("Mid1OnOff", "b1_on", Conv::Flag),
                rule("Mid1Freq", "b1_freq", Conv::Hz(19_980.0)),
                rule("Mid1Gain", "b1_gain", Db { zero: 0.5, span: 40.0 }),
                rule("Mid1Q", "b1_q", Conv::OctavesToQ),
                rule("Mid2OnOff", "b2_on", Conv::Flag),
                rule("Mid2Freq", "b2_freq", Conv::Hz(19_980.0)),
                rule("Mid2Gain", "b2_gain", Db { zero: 0.5, span: 40.0 }),
                rule("Mid2Q", "b2_q", Conv::OctavesToQ),
                rule("Mid3OnOff", "mid_on", Conv::Flag),
                rule("Mid3Freq", "mid_freq", Conv::Hz(19_980.0)),
                rule("Mid3Gain", "mid_gain", Db { zero: 0.5, span: 40.0 }),
                rule("Mid3Q", "mid_q", Conv::OctavesToQ),
                rule("HighOnOff", "high_on", Conv::Flag),
                rule("HighFreq", "high_freq", Conv::Hz(19_800.0)),
                rule("HighGain", "high_gain", Db { zero: 0.5, span: 40.0 }),
            ],
        ),
        "Pitch Shifter" => plan_of(
            "pitch_shifter",
            Quality::Estimated,
            vec![rule("Transpose Ratio", "semitones", Conv::Semitones), rule("Transpose Ratio", "cents", Conv::Cents)],
        ),
        "Fill Left with Right" => plan_of("fill_left", Quality::Exact, Vec::new()),
        "Fill Right with Left" => plan_of("fill_right", Quality::Exact, Vec::new()),
        // these two are stored with values that are not settings (every clip of the project holds the same
        // out-of-range numbers), so they come in on their defaults
        "DeHummer" => plan_of("dehummer", Quality::DefaultsOnly, Vec::new()),
        "Parametric Equalizer" => plan_of("parametric_eq", Quality::DefaultsOnly, Vec::new()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(a: Applied) -> f64 {
        match a {
            Applied::Float(v) => v,
            Applied::Bool(b) => f64::from(u8::from(b)),
        }
    }

    #[test]
    fn the_limiters_boost_moves_one_db_per_75th() {
        let boost = Conv::Db { zero: 0.693_333_33, span: 75.0 };
        assert!(f(boost.apply(0.693_333_33)).abs() < 1e-6);
        assert!((f(boost.apply(0.706_667)) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_default_limiter_ceiling_is_a_tenth_of_a_db_down() {
        assert!((f(Conv::Db { zero: 1.0, span: 10.0 }.apply(0.99)) + 0.1).abs() < 1e-6);
    }

    #[test]
    fn the_equalizer_flat_is_zero_db_and_its_span_grows_with_range() {
        assert!(f(Conv::Db { zero: 0.5, span: graphic_span(Some(0.3924)) }.apply(0.5)).abs() < 1e-9);
        assert!((graphic_span(Some(0.29114)) - 28.0).abs() < 1e-3);
        assert!((graphic_span(Some(0.39241)) - 38.5).abs() < 0.05);
    }

    #[test]
    fn a_pitch_of_minus_five_and_a_bit_is_split_into_semitones_and_cents() {
        let v = 0.5 + (-4.953) / 24.0;
        assert_eq!(f(Conv::Semitones.apply(v)), -5.0);
        assert!((f(Conv::Cents.apply(v)) - 4.7).abs() < 0.1);
    }

    #[test]
    fn the_classic_eq_frequencies_come_out_round() {
        assert!((f(Conv::Hz(19_800.0).apply(0.015_151_515_6)) - 300.0).abs() < 0.01);
        assert!((f(Conv::Hz(19_980.0).apply(0.009_009_009_2)) - 180.0).abs() < 0.01);
    }

    #[test]
    fn a_surround_reverbs_dry_is_what_the_mix_leaves() {
        let p = plan("Surround Reverb", &|n| (n == "Mix").then_some(0.12)).unwrap();
        let dry = p.rules.iter().find(|r| r.to == "dry").unwrap();
        assert!((f(dry.conv.apply(0.12)) - 88.0).abs() < 1e-9);
    }

    #[test]
    fn a_surround_reverbs_stored_values_are_the_numbers_premieres_window_shows() {
        // read off Premiere's window: Damping LF 70 %, Damping HF 73 %, Front Width 100 %, Gain +7 dB, Pre-Delay 23 ms
        let p = plan("Surround Reverb", &|_| Some(0.5)).unwrap();
        let get = |to: &str, v: f64| f(p.rules.iter().find(|r| r.to == to).unwrap().conv.apply(v));
        assert!((get("damping_lf", 0.666_666_68) - 70.0).abs() < 1e-3);
        assert!((get("damping", 0.7) - 73.0).abs() < 1e-3);
        assert!((get("width", 0.333_333_34) - 100.0).abs() < 1e-3);
        assert!((get("gain", 0.694_444_4) - 7.0).abs() < 1e-3);
        assert!((get("predelay", 0.23) - 23.0).abs() < 1e-9);
        assert!((get("center_input", 0.563_953_5) - 100.0).abs() < 0.1);
    }

    #[test]
    fn every_target_is_an_effect_and_parameter_of_ours() {
        for display in [
            "Graphic Equalizer (10 Bands)",
            "Studio Reverb",
            "Surround Reverb",
            "DeNoise",
            "Adaptive Noise Reduction",
            "Hard Limiter",
            "EQ",
            "Pitch Shifter",
            "Fill Left with Right",
            "Fill Right with Left",
            "DeHummer",
            "Parametric Equalizer",
        ] {
            let p = plan(display, &|_| Some(0.3)).unwrap();
            let def = filmcraft_project::find_effect(p.ours).unwrap_or_else(|| panic!("{display}: no effect {}", p.ours));
            for r in &p.rules {
                assert!(def.param(r.to).is_some(), "{display}: {} has no parameter {}", p.ours, r.to);
            }
        }
    }

    #[test]
    fn an_effect_nobody_knows_has_no_plan() {
        assert!(plan("Some Plugin", &|_| None).is_none());
    }
}
