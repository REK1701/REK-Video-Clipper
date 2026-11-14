//! Title cards: full-screen cards for the key moments of a narration (a number with what it counts, a
//! two-line headline, one bold statement). They are built-in graphics templates, so a card is an
//! ordinary graphic clip whose text and colours are editable in Essential Graphics or in the Legacy
//! Title Designer; the Generate Title Cards command fills them from the transcript.
//!
//! A card has no animation of any kind: it appears and disappears like any other clip, and its elements
//! (backdrop, glows, text) can be animated by hand in Effect Controls ▸ Title Elements, as those of any
//! title. Every card is 4 seconds long as designed. Original designs in code (no image or font files);
//! Inter, the bundled font, in bold capitals.

use filmcraft_time::{TICKS_PER_SECOND, Tick};

use crate::effect::EffectInstance;
use crate::gtemplate::{GraphicsTemplate, TemplateControl, builtin, ctl, rgb, set, shape, text};
use crate::keyframe::ParamValue;

/// The category the cards are listed under.
pub const CATEGORY: &str = "Title Cards";

/// Template ids of the cards (what `graphics.cards.place` names).
pub const STAT: &str = "builtin:card-stat";
pub const HEADLINE: &str = "builtin:card-headline";
pub const STATEMENT: &str = "builtin:card-statement";

/// Length of a card as designed, in seconds.
const DESIGNED: i64 = 4;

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

/// The small credit in the top right corner (hidden unless the card is given a source).
fn credit(uid: u64) -> EffectInstance {
    let mut e = text(uid, "Source", "VIA SOURCE", (1860.0, 62.0), 34.0, "Medium");
    set(&mut e, "align", ParamValue::Choice(2));
    set(&mut e, "caps", ParamValue::Choice(1));
    set(&mut e, "tracking", ParamValue::Float(20.0));
    set(&mut e, "fill_color", rgb(0xb4bcc8));
    e.enabled = false;
    e
}

fn card(id: &str, name: &str, description: &str, layers: Vec<EffectInstance>, controls: Vec<TemplateControl>) -> GraphicsTemplate {
    let mut t = builtin(id, name, CATEGORY, description, DESIGNED, layers, controls);
    t.author = "REK Video Clipper".into();
    t.duration = Tick(DESIGNED * TICKS_PER_SECOND);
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
        let mut label = text(5, "Label", "WORLD BANK LOAN TO THE PROGRAM", (960.0, 700.0), 72.0, "Bold");
        heavy(&mut label, 0xffffff);
        set(&mut label, "tracking", ParamValue::Float(30.0));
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
        let mut bottom = text(5, "Line 2", "A RUSSIAN WARSHIP IS STRUCK", (960.0, 650.0), 104.0, "Bold");
        heavy(&mut bottom, 0xff3b24);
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
