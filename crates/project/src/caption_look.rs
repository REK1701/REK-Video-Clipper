//! Caption looks: a named set of the style choices that make captions look the way they do (font, size, colours, the box
//! behind the text, the outline, and where it sits), applied to a caption track in one step. A few come with the program
//! ([`built_in_looks`]); the ones a user saves are kept by the engine (`captions.saveLook`).
//!
//! A look does not carry how a track sits against the Framing bars or its Motion: those belong to the sequence, not the
//! look.

use serde::{Deserialize, Serialize};

use crate::{CaptionAlign, CaptionAnchor, CaptionStyle};

/// A named caption look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CaptionLook {
    pub name: String,
    pub font: String,
    pub size: f32,
    pub color: [u8; 4],
    pub background: bool,
    pub background_color: [u8; 4],
    pub outline: f32,
    pub outline_color: [u8; 4],
    pub line_spacing: f32,
    /// Where it sits: unset leaves the track's alignment, anchor or distance from the edge as they are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<CaptionAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<CaptionAnchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margin: Option<f32>,
}

impl Default for CaptionLook {
    fn default() -> Self {
        Self::from_style("Classic", &CaptionStyle::default())
    }
}

impl CaptionLook {
    /// The look a track has now, under `name` (its place included).
    pub fn from_style(name: &str, s: &CaptionStyle) -> Self {
        Self {
            name: name.to_string(),
            font: s.font.clone(),
            size: s.size,
            color: s.color,
            background: s.background,
            background_color: s.background_color,
            outline: s.outline,
            outline_color: s.outline_color,
            line_spacing: s.line_spacing,
            align: Some(s.align),
            anchor: Some(s.anchor),
            margin: Some(s.margin),
        }
    }

    /// Put the look on `style`. Everything else (the Framing choice, Motion, the colours of speakers) stays as it is.
    pub fn apply_to(&self, style: &mut CaptionStyle) {
        style.font = self.font.clone();
        style.size = self.size.clamp(4.0, 400.0);
        style.color = self.color;
        style.background = self.background;
        style.background_color = self.background_color;
        style.outline = self.outline.clamp(0.0, 40.0);
        style.outline_color = self.outline_color;
        style.line_spacing = self.line_spacing.clamp(0.8, 4.0);
        if let Some(a) = self.align {
            style.align = a;
        }
        if let Some(a) = self.anchor {
            style.anchor = a;
        }
        if let Some(m) = self.margin {
            style.margin = m.clamp(0.0, 0.45);
        }
    }

    /// The same name, the way two names are compared (case and spaces at the ends do not make a different look).
    pub fn same_name(&self, other: &str) -> bool {
        self.name.trim().eq_ignore_ascii_case(other.trim())
    }
}

fn look(name: &str, f: impl FnOnce(&mut CaptionLook)) -> CaptionLook {
    let mut l = CaptionLook { name: name.to_string(), ..CaptionLook::from_style(name, &CaptionStyle::default()) };
    f(&mut l);
    l
}

/// The looks that come with the program, in the order they are offered.
pub fn built_in_looks() -> Vec<CaptionLook> {
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    vec![
        // white on a dark box, bottom centre: what a new caption track has
        look("Classic", |_| {}),
        // no box: white with a dark edge, the look of most films' subtitles
        look("Clean Outline", |l| {
            l.background = false;
            l.outline = 3.0;
            l.outline_color = BLACK;
        }),
        // yellow subtitles
        look("Yellow Subtitle", |l| {
            l.color = [255, 226, 0, 255];
            l.background = false;
            l.outline = 3.0;
            l.outline_color = BLACK;
            l.size = 52.0;
        }),
        // a quiet box, a little smaller
        look("Soft Box", |l| {
            l.size = 46.0;
            l.background_color = [0, 0, 0, 140];
            l.color = [244, 244, 244, 255];
        }),
        // black on white: the strongest contrast on any picture
        look("High Contrast", |l| {
            l.color = BLACK;
            l.background_color = [255, 255, 255, 235];
        }),
        // small and light, high in the lower part of the frame
        look("Cinema", |l| {
            l.font = "Noto Serif".into();
            l.size = 42.0;
            l.color = [240, 240, 240, 255];
            l.background = false;
            l.outline = 2.0;
            l.outline_color = [0, 0, 0, 220];
            l.line_spacing = 1.2;
            l.margin = Some(0.1);
        }),
        // a name-and-title style: left, on a blue box
        look("Lower Third", |l| {
            l.size = 44.0;
            l.background_color = [14, 58, 128, 225];
            l.align = Some(CaptionAlign::Left);
            l.margin = Some(0.1);
        }),
        // warm light text on a dark box, for talks
        look("Warm Talk", |l| {
            l.color = [250, 222, 160, 255];
            l.background_color = [24, 18, 12, 205];
            l.size = 52.0;
        }),
        // big, bold and in the middle: for short clips watched on a phone
        look("Big Social", |l| {
            l.size = 84.0;
            l.background = false;
            l.outline = 6.0;
            l.outline_color = BLACK;
            l.color = WHITE;
            l.line_spacing = 1.1;
            l.anchor = Some(CaptionAnchor::Middle);
            l.margin = Some(0.0);
        }),
        // at the top, out of the way of lower thirds
        look("Top Banner", |l| {
            l.anchor = Some(CaptionAnchor::Top);
            l.margin = Some(0.06);
            l.size = 46.0;
            l.background_color = [0, 0, 0, 170];
        }),
    ]
}

/// The look called `name` among the built-in ones.
pub fn find_built_in_look(name: &str) -> Option<CaptionLook> {
    built_in_looks().into_iter().find(|l| l.same_name(name))
}

/// Colours that tell speakers apart on a dark box and over a picture, in the order they are given out.
pub const SPEAKER_COLORS: [[u8; 4]; 8] = [
    [255, 255, 255, 255], // white
    [255, 226, 0, 255],   // yellow
    [102, 214, 255, 255], // sky blue
    [128, 235, 128, 255], // green
    [255, 160, 90, 255],  // orange
    [255, 140, 200, 255], // pink
    [190, 160, 255, 255], // violet
    [120, 240, 215, 255], // teal
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_looks_have_distinct_names_and_sensible_values() {
        let looks = built_in_looks();
        assert!(looks.len() >= 8);
        for (i, l) in looks.iter().enumerate() {
            assert!(!l.name.trim().is_empty());
            assert!(looks[..i].iter().all(|o| !o.same_name(&l.name)), "{} twice", l.name);
            assert!((16.0..=120.0).contains(&l.size) && (0.0..=12.0).contains(&l.outline) && (0.8..=2.0).contains(&l.line_spacing), "{}", l.name);
            assert!(l.background || l.outline > 0.0, "{} would be hard to read without a box or an outline", l.name);
        }
    }

    #[test]
    fn the_classic_look_is_what_a_new_track_has() {
        let mut s = CaptionStyle { size: 99.0, color: [1, 2, 3, 4], ..CaptionStyle::default() };
        find_built_in_look("classic").unwrap().apply_to(&mut s);
        assert_eq!(s, CaptionStyle::default());
    }

    #[test]
    fn applying_a_look_keeps_the_framing_motion_and_speaker_colours() {
        let mut s = CaptionStyle { framing: crate::CaptionFraming::InsideBars, ..CaptionStyle::default() };
        s.motion.opacity = 50.0;
        s.speaker_colors.insert("Dan".into(), [1, 2, 3, 255]);
        let before = s.clone();
        find_built_in_look("Big Social").unwrap().apply_to(&mut s);
        assert_eq!((s.framing, s.motion, s.speaker_colors.clone()), (before.framing, before.motion, before.speaker_colors));
        assert_eq!((s.size, s.anchor, s.background), (84.0, CaptionAnchor::Middle, false));
    }

    #[test]
    fn a_look_taken_from_a_style_gives_it_back_and_survives_json() {
        let s = CaptionStyle { size: 61.0, outline: 2.5, align: CaptionAlign::Right, margin: 0.2, ..CaptionStyle::default() };
        let l = CaptionLook::from_style("Mine", &s);
        let back: CaptionLook = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        let mut t = CaptionStyle::default();
        back.apply_to(&mut t);
        assert_eq!(t, s);
    }

    #[test]
    fn hostile_numbers_are_clamped() {
        let l = CaptionLook { size: f32::NAN.max(1e9), outline: -5.0, line_spacing: 1e9, margin: Some(7.0), ..CaptionLook::default() };
        let mut s = CaptionStyle::default();
        l.apply_to(&mut s);
        assert!((4.0..=400.0).contains(&s.size) && s.outline == 0.0 && s.line_spacing == 4.0 && s.margin == 0.45);
    }

    #[test]
    fn speaker_colours_are_distinct() {
        for (i, c) in SPEAKER_COLORS.iter().enumerate() {
            assert!(SPEAKER_COLORS[..i].iter().all(|o| o != c));
        }
    }
}
