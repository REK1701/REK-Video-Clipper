//! Title cards: full-screen animated cards for the key moments of a narration (a number with what it
//! counts, a two-line headline, one bold statement). They are built-in graphics templates, so a card
//! is an ordinary graphic clip whose text and colours are editable in Essential Graphics or in the
//! Legacy Title Designer; the Generate Title Cards command fills them from the transcript.
//!
//! Every card is 4 seconds long as designed, with a 0.7 s intro and a 0.4 s outro that keep their
//! timing when the clip is made longer or shorter (Responsive Design - Time): the middle stretches.
//! Original designs in code (no image or font files); Inter, the bundled font, in bold capitals.

use filmcraft_geom::Vec2;
use filmcraft_time::{TICKS_PER_SECOND, Tick};

use crate::effect::EffectInstance;
use crate::graphic_design::GraphicMeta;
use crate::gtemplate::{GraphicsTemplate, TemplateControl, builtin, ctl, rgb, set, shape, text};
use crate::keyframe::{Interpolation, Keyframe, Param, ParamValue};

/// The category the cards are listed under.
pub const CATEGORY: &str = "Title Cards";

/// Template ids of the cards (what `graphics.cards.place` names).
pub const STAT: &str = "builtin:card-stat";
pub const HEADLINE: &str = "builtin:card-headline";
pub const STATEMENT: &str = "builtin:card-statement";

/// Length of a card as designed, and of its intro and outro.
const DESIGNED: f64 = 4.0;
const INTRO: f64 = 0.7;
const OUTRO: f64 = 0.4;

fn secs(s: f64) -> Tick {
    Tick::from_seconds_f64(s)
}

/// Put an animated parameter on a layer: `steady` is its value between the intro and the outro, `keys` the
/// (seconds, value, interpolation) of its keyframes.
fn anim(e: &mut EffectInstance, id: &str, steady: ParamValue, keys: &[(f64, ParamValue, Interpolation)]) {
    let mut p = Param::new(steady);
    p.keyframes = keys
        .iter()
        .map(|(t, v, i)| {
            let mut k = Keyframe::new(secs(*t), v.clone());
            k.interp = *i;
            k
        })
        .collect();
    e.params.insert(id.to_string(), p);
}

/// Fade in from `from` seconds to `to` seconds, and out over the outro.
fn fade(e: &mut EffectInstance, from: f64, to: f64) {
    use Interpolation::{EaseOut, Linear};
    let f = ParamValue::Float;
    anim(
        e,
        "opacity",
        f(100.0),
        &[(0.0, f(0.0), Linear), (from, f(0.0), Linear), (to, f(100.0), EaseOut), (DESIGNED - OUTRO, f(100.0), Linear), (DESIGNED, f(0.0), Linear)],
    );
}

/// A colour with alpha, from 0xRRGGBB and an opacity.
fn rgba(hex: u32, a: f32) -> [f32; 4] {
    let ParamValue::Color(mut c) = rgb(hex) else { return [0.0; 4] };
    c[3] = a;
    c
}

/// The dark backdrop the cards share: a deep blue-black ramp with a red glow in the lower left and a blue one at the
/// upper right. Layers 1 to 3 (uids), filling the frame.
fn backdrop() -> Vec<EffectInstance> {
    let (w, h) = (1920.0, 1080.0);
    let full = |uid: u64, name: &str, start: [f32; 4], end: [f32; 4], angle: f64| {
        let mut e = shape(uid, name, 0, (w / 2.0, h / 2.0), (w, h), 0x000000);
        set(&mut e, "fill_kind", ParamValue::Choice(1));
        set(&mut e, "gradient_start", ParamValue::Color(start));
        set(&mut e, "gradient_end", ParamValue::Color(end));
        set(&mut e, "gradient_angle", ParamValue::Float(angle));
        fade(&mut e, 0.0, 0.3);
        e
    };
    vec![
        full(1, "Background", rgba(0x03050a, 1.0), rgba(0x07101b, 1.0), 20.0),
        full(2, "Red glow", rgba(0x7a1410, 0.28), rgba(0x7a1410, 0.0), 315.0),
        full(3, "Blue glow", rgba(0x0b4f88, 0.24), rgba(0x0b4f88, 0.0), 140.0),
    ]
}

/// The look of a heavy headline: bold capitals, centred, a little tightening.
fn heavy(e: &mut EffectInstance, color: u32) {
    set(e, "font_style", ParamValue::Text("Bold".into()));
    set(e, "caps", ParamValue::Choice(1));
    set(e, "align", ParamValue::Choice(1));
    set(e, "tracking", ParamValue::Float(-6.0));
    set(e, "fill_color", rgb(color));
}

/// A soft glow around a layer: a shadow with no offset, in `color`.
fn glow(e: &mut EffectInstance, color: u32) {
    set(e, "shadow", ParamValue::Bool(true));
    set(e, "shadow_color", rgb(color));
    set(e, "shadow_opacity", ParamValue::Float(85.0));
    set(e, "shadow_distance", ParamValue::Float(0.0));
    set(e, "shadow_size", ParamValue::Float(4.0));
    set(e, "shadow_blur", ParamValue::Float(46.0));
}

/// The small credit in the top right corner (layer 6, hidden unless the card is given a source).
fn credit(uid: u64) -> EffectInstance {
    let mut e = text(uid, "Source", "VIA SOURCE", (1860.0, 62.0), 34.0, "Medium");
    set(&mut e, "align", ParamValue::Choice(2));
    set(&mut e, "caps", ParamValue::Choice(1));
    set(&mut e, "tracking", ParamValue::Float(20.0));
    set(&mut e, "fill_color", rgb(0xb4bcc8));
    fade(&mut e, 0.3, 0.7);
    e.enabled = false;
    e
}

/// Rise into place: from `dy` pixels below to where the layer sits, between `from` and `to` seconds.
fn rise(e: &mut EffectInstance, dy: f64, from: f64, to: f64) {
    use Interpolation::{EaseOut, Linear};
    let at = e.params.get("position").and_then(|p| p.value.as_vec2()).unwrap_or(Vec2::new(960.0, 540.0));
    let v = ParamValue::Vec2;
    anim(e, "position", v(at), &[(0.0, v(Vec2::new(at.x, at.y + dy)), Linear), (from, v(Vec2::new(at.x, at.y + dy)), Linear), (to, v(at), EaseOut)]);
}

/// Grow into place: from `from_pct` percent to 100.
fn pop(e: &mut EffectInstance, from_pct: f64, to: f64) {
    use Interpolation::{EaseOut, Linear};
    let f = ParamValue::Float;
    anim(e, "scale", f(100.0), &[(0.0, f(from_pct), Linear), (to, f(100.0), EaseOut), (DESIGNED - OUTRO, f(100.0), Linear), (DESIGNED, f(96.0), Linear)]);
}

fn card(id: &str, name: &str, description: &str, layers: Vec<EffectInstance>, controls: Vec<TemplateControl>) -> GraphicsTemplate {
    let mut t = builtin(id, name, CATEGORY, description, DESIGNED as i64, layers, controls);
    t.author = "REK Video Clipper".into();
    t.graphic = GraphicMeta {
        intro: secs(INTRO),
        outro: secs(OUTRO),
        design_in: Tick::ZERO,
        design_duration: Tick((DESIGNED * TICKS_PER_SECOND as f64) as i64),
        ..Default::default()
    };
    t
}

/// The built-in title cards.
pub fn cards() -> Vec<GraphicsTemplate> {
    let mut v = Vec::new();

    // A number with what it counts: the number big, glowing, in the accent colour; the label under it.
    {
        let mut layers = backdrop();
        let mut number = text(4, "Number", "$66 MILLION", (960.0, 500.0), 230.0, "Bold");
        heavy(&mut number, 0xffcc00);
        glow(&mut number, 0xff9d00);
        fade(&mut number, 0.0, 0.4);
        pop(&mut number, 82.0, 0.5);
        let mut label = text(5, "Label", "WORLD BANK LOAN TO THE PROGRAM", (960.0, 700.0), 72.0, "Bold");
        heavy(&mut label, 0xffffff);
        set(&mut label, "tracking", ParamValue::Float(30.0));
        fade(&mut label, 0.25, 0.7);
        rise(&mut label, 34.0, 0.25, 0.7);
        layers.extend([number, label, credit(6)]);
        v.push(card(
            "card-stat",
            "Title Card - Number",
            "A big glowing number with what it counts underneath.",
            layers,
            vec![
                ctl("number", "Number", 4, "text"),
                ctl("label", "Label", 5, "text"),
                ctl("source", "Source", 6, "text"),
                ctl("show_source", "Show Source", 6, "enabled"),
                ctl("number_color", "Number Color", 4, "fill_color"),
                ctl("glow_color", "Glow Color", 4, "shadow_color"),
                ctl("label_color", "Label Color", 5, "fill_color"),
                ctl("font", "Font", 4, "font"),
            ],
        ));
    }

    // Two lines: where or what in white, what happened in the accent colour.
    {
        let mut layers = backdrop();
        let mut top = text(4, "Line 1", "THE BALTIC SEA", (960.0, 450.0), 150.0, "Bold");
        heavy(&mut top, 0xffffff);
        fade(&mut top, 0.0, 0.4);
        rise(&mut top, 40.0, 0.0, 0.5);
        let mut bottom = text(5, "Line 2", "A RUSSIAN WARSHIP IS STRUCK", (960.0, 650.0), 104.0, "Bold");
        heavy(&mut bottom, 0xff3b24);
        fade(&mut bottom, 0.2, 0.65);
        rise(&mut bottom, 40.0, 0.2, 0.7);
        layers.extend([top, bottom, credit(6)]);
        v.push(card(
            "card-headline",
            "Title Card - Headline",
            "A white line over a second line in the accent colour.",
            layers,
            vec![
                ctl("line1", "Line 1", 4, "text"),
                ctl("line2", "Line 2", 5, "text"),
                ctl("source", "Source", 6, "text"),
                ctl("show_source", "Show Source", 6, "enabled"),
                ctl("line1_color", "Line 1 Color", 4, "fill_color"),
                ctl("line2_color", "Line 2 Color", 5, "fill_color"),
                ctl("font", "Font", 4, "font"),
            ],
        ));
    }

    // One bold line.
    {
        let mut layers = backdrop();
        let mut line = text(4, "Statement", "NATO JETS SCRAMBLE", (960.0, 600.0), 170.0, "Bold");
        heavy(&mut line, 0xffffff);
        fade(&mut line, 0.0, 0.45);
        pop(&mut line, 88.0, 0.55);
        layers.extend([line, credit(5)]);
        v.push(card(
            "card-statement",
            "Title Card - Statement",
            "One bold line across the screen.",
            layers,
            vec![
                ctl("text", "Text", 4, "text"),
                ctl("source", "Source", 5, "text"),
                ctl("show_source", "Show Source", 5, "enabled"),
                ctl("text_color", "Text Color", 4, "fill_color"),
                ctl("font", "Font", 4, "font"),
            ],
        ));
    }
    v
}
