//! Framing: aspect-ratio bars and the timeline timecode, drawn over the finished picture of a sequence.
//!
//! A film shot in 16:9 and shown as 2.35:1 is framed with black bars; this stores them as data instead of as a
//! premade picture on a video track. Each [`FramingBar`] is a ratio (width / height) with a colour: wider than the
//! frame it makes bars above and below, narrower it makes bars at the sides. The bars are worked out from the size
//! of the output, so they are exact at any resolution. Several can be on at once; the widest bar on each side wins.
//!
//! The data is per sequence, shown in the Program monitor and, unless the export switches it off, baked into the
//! rendered picture. Nested sequences are not framed (only the sequence being shown or exported is).
//!
//! The timeline timecode ([`FramingTimecode`]) is drawn after the bars, so it can sit over them.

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

/// The smallest and largest ratio a bar can have (the frame must keep some picture).
pub const MIN_RATIO: f32 = 0.2;
pub const MAX_RATIO: f32 = 6.0;

fn yes() -> bool {
    true
}

/// One aspect-ratio bar set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FramingBar {
    pub id: u32,
    /// Shown in the UI (`2.35:1`).
    pub name: String,
    /// Width / height of the picture the bars leave open.
    pub ratio: f32,
    /// This bar set is drawn.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// sRGB + alpha.
    pub color: [u8; 4],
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

/// The timecode of the whole timeline, burned onto the picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FramingTimecode {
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
}

impl Default for FramingTimecode {
    fn default() -> Self {
        Self { enabled: false, position: TimecodePosition::default(), inside_bars: true, size: 28.0, color: [255, 255, 255, 255], background: false }
    }
}

/// The framing of a sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Framing {
    /// The eye of the framing track: off hides every bar and the timecode (monitor and export).
    pub visible: bool,
    pub bars: Vec<FramingBar>,
    pub timecode: FramingTimecode,
    /// The next bar id.
    pub next_id: u32,
}

impl Default for Framing {
    fn default() -> Self {
        Self { visible: true, bars: Vec::new(), timecode: FramingTimecode::default(), next_id: 1 }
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
    /// Nothing to store: no bars and no timecode (the eye does not matter then).
    pub fn is_empty(&self) -> bool {
        self.bars.is_empty() && !self.timecode.enabled
    }

    pub fn bar(&self, id: u32) -> Option<&FramingBar> {
        self.bars.iter().find(|b| b.id == id)
    }

    pub fn bar_mut(&mut self, id: u32) -> Option<&mut FramingBar> {
        self.bars.iter_mut().find(|b| b.id == id)
    }

    /// Add a bar set; `ratio` is clamped to [`MIN_RATIO`]..=[`MAX_RATIO`]. Returns its id.
    pub fn add(&mut self, name: &str, ratio: f32, color: [u8; 4]) -> u32 {
        let id = self.next_id.max(self.bars.iter().map(|b| b.id + 1).max().unwrap_or(1));
        self.next_id = id.saturating_add(1);
        let ratio = clamp_ratio(ratio);
        let name = if name.trim().is_empty() { ratio_name(ratio) } else { name.trim().to_string() };
        self.bars.push(FramingBar { id, name, ratio, enabled: true, color });
        id
    }

    /// The enabled bars (empty while the track's eye is off).
    pub fn active(&self) -> impl Iterator<Item = &FramingBar> {
        self.bars.iter().filter(move |b| self.visible && b.enabled)
    }

    /// The extent of the bars on a frame of `frame_ratio` (width / height): for each axis the widest bar.
    pub fn extent(&self, frame_ratio: f32) -> BarExtent {
        let mut e = BarExtent::default();
        for b in self.active() {
            let x = b.extent(frame_ratio);
            e.vertical = e.vertical.max(x.vertical);
            e.horizontal = e.horizontal.max(x.horizontal);
        }
        e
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

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[test]
    fn a_wide_bar_bars_above_and_below() {
        let mut f = Framing::default();
        f.add("", 2.35, BLACK);
        let e = f.extent(16.0 / 9.0);
        // 16:9 inside 2.35:1 leaves 75.7 % of the height, bars of 12.2 % each
        assert!((e.vertical - 0.1218).abs() < 0.001, "{e:?}");
        assert_eq!(e.horizontal, 0.0);
    }

    #[test]
    fn a_narrow_bar_bars_the_sides_and_the_widest_wins() {
        let mut f = Framing::default();
        f.add("", 1.0, BLACK);
        f.add("", 2.35, BLACK);
        f.add("", 1.85, BLACK);
        let e = f.extent(16.0 / 9.0);
        assert!((e.horizontal - 0.21875).abs() < 0.001, "1:1 in 16:9 leaves 56.25 % of the width: {e:?}");
        assert!((e.vertical - 0.1218).abs() < 0.001, "2.35 beats 1.85: {e:?}");
    }

    #[test]
    fn the_eye_and_the_switches_turn_bars_off() {
        let mut f = Framing::default();
        let a = f.add("", 2.35, BLACK);
        f.visible = false;
        assert_eq!(f.extent(16.0 / 9.0), BarExtent::default());
        f.visible = true;
        f.bar_mut(a).unwrap().enabled = false;
        assert_eq!(f.extent(16.0 / 9.0), BarExtent::default());
    }

    #[test]
    fn hostile_ratios_and_frames_are_harmless() {
        let mut f = Framing::default();
        f.add("", f32::NAN, BLACK);
        f.add("", 1.0e9, BLACK);
        f.add("", -3.0, BLACK);
        assert!(f.bars.iter().all(|b| (MIN_RATIO..=MAX_RATIO).contains(&b.ratio)));
        for fr in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(f.extent(fr), BarExtent::default());
        }
        let e = f.extent(16.0 / 9.0);
        assert!(e.vertical <= 0.49 && e.horizontal <= 0.49);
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
    fn ids_are_not_reused_and_the_file_round_trips() {
        let mut f = Framing::default();
        let a = f.add("Scope", 2.35, [10, 20, 30, 200]);
        let b = f.add("", 1.85, BLACK);
        f.bars.retain(|x| x.id != a);
        let c = f.add("", 2.0, BLACK);
        assert!(c > b);
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Framing>(&json).unwrap(), f);
        // an old file without the key, and one with only some of it
        assert_eq!(serde_json::from_str::<Framing>("{}").unwrap(), Framing::default());
    }
}
