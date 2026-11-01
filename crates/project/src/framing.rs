//! Framing: an aspect-ratio bar set and the timeline timecode, drawn over the finished picture of a sequence.
//!
//! A film shot in 16:9 and shown as 2.35:1 is framed with black bars; this stores them as data instead of as a
//! premade picture on a video track. The [`FramingBar`] is a ratio (width / height) with a colour and an on/off switch:
//! wider than the frame it makes bars above and below, narrower it makes bars at the sides. The bars are worked out
//! from the size of the output, so they are exact at any resolution. A sequence has one bar set at a time; changing the
//! ratio replaces it.
//!
//! The data is per sequence, shown in the Program monitor and, unless the export switches it off, baked into the
//! rendered picture. Nested sequences are not framed (only the sequence being shown or exported is).
//!
//! The timeline timecode ([`FramingTimecode`]) is a track of its own: drawn after the bars, so it can sit over them, with its
//! own eye.

use serde::{Deserialize, Serialize};

/// Ratios offered in the UI, as `(name, width / height)`.
pub const PRESETS: &[(&str, f32)] = &[
    ("1.33:1", 4.0 / 3.0),
    ("1.66:1", 5.0 / 3.0),
    ("1.85:1", 1.85),
    ("2.00:1", 2.0),
    ("2.20:1", 2.2),
    ("2.35:1", 2.35),
    ("2.39:1", 2.39),
    ("2.40:1", 2.4),
    ("2.76:1", 2.76),
    ("1:1", 1.0),
    ("4:5", 0.8),
    ("9:16", 9.0 / 16.0),
];

/// Colours offered next to the colour picker, as `(name, sRGB + alpha)`.
pub const COLORS: &[(&str, [u8; 4])] = &[
    ("Black", [0, 0, 0, 255]),
    ("Dark grey", [32, 32, 32, 255]),
    ("Grey", [128, 128, 128, 255]),
    ("White", [255, 255, 255, 255]),
    ("Black, half see-through", [0, 0, 0, 128]),
    ("Red", [200, 30, 30, 255]),
    ("Green", [30, 160, 60, 255]),
    ("Blue", [30, 80, 200, 255]),
];

/// The smallest and largest ratio a bar can have (the frame must keep some picture).
pub const MIN_RATIO: f32 = 0.2;
pub const MAX_RATIO: f32 = 6.0;

/// The aspect-ratio bar set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FramingBar {
    /// Width / height of the picture the bars leave open.
    pub ratio: f32,
    /// The bars are drawn.
    pub enabled: bool,
    /// sRGB + alpha.
    pub color: [u8; 4],
}

impl Default for FramingBar {
    /// 2.35:1 in black, switched off: the ratio the dropdown starts on.
    fn default() -> Self {
        Self { ratio: 2.35, enabled: false, color: [0, 0, 0, 255] }
    }
}

/// Where the timecode sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimecodePosition {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
}

impl TimecodePosition {
    /// The name the commands use (`topLeft` … `bottomRight`).
    pub fn name(self) -> &'static str {
        match self {
            Self::TopLeft => "topLeft",
            Self::TopCenter => "topCenter",
            Self::TopRight => "topRight",
            Self::BottomLeft => "bottomLeft",
            Self::BottomCenter => "bottomCenter",
            Self::BottomRight => "bottomRight",
        }
    }
    pub fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight)
    }
    /// 0 left, 1 centre, 2 right.
    pub fn column(self) -> u8 {
        match self {
            Self::TopLeft | Self::BottomLeft => 0,
            Self::TopCenter | Self::BottomCenter => 1,
            Self::TopRight | Self::BottomRight => 2,
        }
    }
}

/// What Motion and Opacity do to a clip, for a picture burned onto the frame (the timecode, a scene label): it is moved
/// off the place it is set at, scaled and turned about its middle, and faded. All neutral at the default.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OverlayMotion {
    /// Move from where it is placed, as a fraction of the frame: `[across / width, down / height]`.
    pub offset: [f32; 2],
    /// Percent of its size.
    pub scale: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// Percent.
    pub opacity: f32,
}

impl Default for OverlayMotion {
    fn default() -> Self {
        Self { offset: [0.0, 0.0], scale: 100.0, rotation: 0.0, opacity: 100.0 }
    }
}

impl OverlayMotion {
    pub const MAX_SCALE: f32 = 1000.0;
    pub const MAX_OFFSET: f32 = 2.0;

    /// The same with every number brought into a range that is safe to draw (project files are not trusted).
    pub fn checked(self) -> Self {
        let n = Self::default();
        let f = |v: f32, d: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        Self {
            offset: [f(self.offset[0], 0.0, -Self::MAX_OFFSET, Self::MAX_OFFSET), f(self.offset[1], 0.0, -Self::MAX_OFFSET, Self::MAX_OFFSET)],
            scale: f(self.scale, n.scale, 1.0, Self::MAX_SCALE),
            rotation: f(self.rotation, 0.0, -36000.0, 36000.0),
            opacity: f(self.opacity, n.opacity, 0.0, 100.0),
        }
    }

    /// Nothing is moved, scaled, turned or faded.
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
}

/// The timecode of the whole timeline, burned onto the picture. It is a track of its own on the Timeline (the Timecode
/// row, under the Framing row), with its own eye.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FramingTimecode {
    /// The eye of the Timecode track: off hides the timecode (monitor and export) without switching it off.
    pub visible: bool,
    pub enabled: bool,
    pub position: TimecodePosition,
    /// With bars on that side, centre the timecode in the bar instead of at the frame edge.
    pub inside_bars: bool,
    /// Size in pixels for a 1080-line frame (scaled with the frame height).
    pub size: f32,
    /// Text colour, sRGB + alpha.
    pub color: [u8; 4],
    /// A dark box behind the text.
    pub background: bool,
    /// Font family.
    pub font: String,
    /// Outline width in pixels at 1080 lines (0 = none).
    pub outline: f32,
    pub outline_color: [u8; 4],
    /// Position, scale, rotation and opacity, over the place `position` puts it.
    pub motion: OverlayMotion,
}

/// The font the timecode and the scene labels are drawn in unless another is picked.
pub const TIMECODE_FONT: &str = "Arial";
/// The size of the timecode and of the scene labels (pixels for a 1080-line frame) unless another is picked: the same for both,
/// so they sit side by side as a pair.
pub const OVERLAY_SIZE: f32 = 40.0;

impl Default for FramingTimecode {
    fn default() -> Self {
        Self {
            visible: true,
            enabled: false,
            // the scene label is bottom left, the timecode bottom right
            position: TimecodePosition::BottomRight,
            inside_bars: true,
            size: OVERLAY_SIZE,
            color: [255, 255, 255, 255],
            background: false,
            font: TIMECODE_FONT.into(),
            outline: 0.0,
            outline_color: [0, 0, 0, 255],
            motion: OverlayMotion::default(),
        }
    }
}

/// The framing of a sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Framing {
    /// The eye of the Framing track: off hides the bars (monitor and export). The timecode has an eye of its own.
    pub visible: bool,
    pub bar: FramingBar,
    pub timecode: FramingTimecode,
}

impl Default for Framing {
    fn default() -> Self {
        Self { visible: true, bar: FramingBar::default(), timecode: FramingTimecode::default() }
    }
}

/// How far the bars reach into a frame, each as a fraction of the frame's own size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BarExtent {
    /// Bar height above, and the same below, as a fraction of the frame height.
    pub vertical: f32,
    /// Bar width left, and the same right, as a fraction of the frame width.
    pub horizontal: f32,
}

impl Framing {
    /// Nothing to store: every setting is the default (the ratio and colour the user picked are kept even while the
    /// bars are off).
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The bars that are drawn (none while the track's eye is off or the bars are switched off).
    pub fn active(&self) -> Option<&FramingBar> {
        (self.visible && self.bar.enabled).then_some(&self.bar)
    }

    /// The extent of the bars on a frame of `frame_ratio` (width / height); none when they are not drawn.
    pub fn extent(&self, frame_ratio: f32) -> BarExtent {
        self.active().map(|b| b.extent(frame_ratio)).unwrap_or_default()
    }
}

impl FramingBar {
    /// How far this bar set reaches into a frame of `frame_ratio` (width / height), whether or not it is switched on. A
    /// bar wider than the frame bars above and below; a narrower one bars the sides.
    pub fn extent(&self, frame_ratio: f32) -> BarExtent {
        let mut e = BarExtent::default();
        if !frame_ratio.is_finite() || frame_ratio <= 0.0 || !self.ratio.is_finite() || self.ratio <= 0.0 {
            return e;
        }
        if self.ratio > frame_ratio {
            e.vertical = ((1.0 - frame_ratio / self.ratio) / 2.0).clamp(0.0, 0.49);
        } else if self.ratio < frame_ratio {
            e.horizontal = ((1.0 - self.ratio / frame_ratio) / 2.0).clamp(0.0, 0.49);
        }
        e
    }

    /// The name shown for the ratio (`2.35:1`).
    pub fn name(&self) -> String {
        ratio_name(self.ratio)
    }
}

pub fn clamp_ratio(r: f32) -> f32 {
    if r.is_finite() { r.clamp(MIN_RATIO, MAX_RATIO) } else { 16.0 / 9.0 }
}

/// `2.35:1` for a ratio, using the preset's own name when it is one.
pub fn ratio_name(r: f32) -> String {
    if let Some((n, _)) = PRESETS.iter().find(|(_, v)| (v - r).abs() < 0.0005) {
        return (*n).to_string();
    }
    format!("{r:.2}:1")
}

/// A ratio from text: `2.35`, `2.35:1`, `16:9`, `1.85 : 1`.
pub fn parse_ratio(s: &str) -> Option<f32> {
    let s = s.trim();
    if let Some((a, b)) = s.split_once(':') {
        let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
        return (b > 0.0 && a > 0.0).then_some(a / b).filter(|r| r.is_finite());
    }
    s.parse::<f32>().ok().filter(|r| r.is_finite() && *r > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(ratio: f32) -> Framing {
        Framing { bar: FramingBar { ratio, enabled: true, ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn a_wide_bar_bars_above_and_below() {
        let e = on(2.35).extent(16.0 / 9.0);
        // 16:9 inside 2.35:1 leaves 75.7 % of the height, bars of 12.2 % each
        assert!((e.vertical - 0.1218).abs() < 0.001, "{e:?}");
        assert_eq!(e.horizontal, 0.0);
    }

    #[test]
    fn a_narrow_bar_bars_the_sides() {
        let e = on(1.0).extent(16.0 / 9.0);
        assert!((e.horizontal - 0.21875).abs() < 0.001, "1:1 in 16:9 leaves 56.25 % of the width: {e:?}");
        assert_eq!(e.vertical, 0.0);
    }

    #[test]
    fn the_eye_and_the_switch_turn_the_bars_off() {
        let mut f = on(2.35);
        f.visible = false;
        assert_eq!(f.extent(16.0 / 9.0), BarExtent::default());
        f.visible = true;
        f.bar.enabled = false;
        assert_eq!(f.extent(16.0 / 9.0), BarExtent::default());
        assert!(f.active().is_none());
    }

    #[test]
    fn hostile_ratios_and_frames_are_harmless() {
        for r in [f32::NAN, f32::INFINITY, -3.0, 0.0, 1.0e9] {
            let e = FramingBar { ratio: r, enabled: true, ..Default::default() }.extent(16.0 / 9.0);
            assert!(e.vertical <= 0.49 && e.horizontal <= 0.49, "{r}: {e:?}");
        }
        assert_eq!(clamp_ratio(f32::NAN), 16.0 / 9.0);
        assert_eq!(clamp_ratio(1.0e9), MAX_RATIO);
        assert_eq!(clamp_ratio(-3.0), MIN_RATIO);
        for fr in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(on(2.35).extent(fr), BarExtent::default());
        }
    }

    #[test]
    fn ratios_have_names_and_parse() {
        assert_eq!(ratio_name(2.35), "2.35:1");
        assert_eq!(ratio_name(9.0 / 16.0), "9:16");
        assert_eq!(ratio_name(1.9), "1.90:1");
        assert_eq!(parse_ratio("2.35"), Some(2.35));
        assert_eq!(parse_ratio("2.35:1"), Some(2.35));
        assert!((parse_ratio("16:9").unwrap() - 16.0 / 9.0).abs() < 1e-6);
        assert_eq!(parse_ratio("0:1"), None);
        assert_eq!(parse_ratio("nope"), None);
    }

    #[test]
    fn the_default_is_nothing_and_a_chosen_ratio_is_kept_while_off() {
        assert!(Framing::default().is_empty());
        let mut f = Framing::default();
        f.bar.ratio = 1.85;
        assert!(!f.is_empty(), "the ratio picked while the bars are off is saved with the project");
    }

    #[test]
    fn the_file_round_trips_and_older_files_still_load() {
        let mut f = on(2.39);
        f.bar.color = [10, 20, 30, 200];
        f.timecode.enabled = true;
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Framing>(&json).unwrap(), f);
        assert_eq!(serde_json::from_str::<Framing>("{}").unwrap(), Framing::default());
        // an earlier version stored a list of bars: it is ignored, not an error
        let old = r#"{"visible":true,"bars":[{"id":1,"name":"2.35:1","ratio":2.35,"enabled":true,"color":[0,0,0,255]}],"nextId":2}"#;
        assert_eq!(serde_json::from_str::<Framing>(old).unwrap(), Framing::default());
    }
}
