//! Caption layout and burn-in.
//!
//! [`overlay`] lays out the caption showing on a track at a time with the track's
//! [`CaptionStyle`] (size relative to a 1080-line frame, colour, background box, outline,
//! alignment, anchor and margin; WebVTT `line:N%` and `align:` cue settings override the style)
//! and rasterises it into a small premultiplied linear-light RGBA [`Overlay`] positioned in the
//! frame. Renderers composite overlays over the finished picture.

use filmcraft_color::srgb_to_linear;
use filmcraft_project::{Caption, CaptionAlign, CaptionAnchor, CaptionFraming, CaptionStyle, CaptionTrack, Framing, Sequence};
use filmcraft_time::Tick;

use filmcraft_text::{ParagraphStyle, TextStyle, layout, render};

/// Caption overlays are transient render resources, not source images. Keep one cue from
/// materialising an unbounded mask or RGBA buffer.
const MAX_OVERLAY_PIXELS: usize = 16 << 20;
const MAX_CAPTION_SIZE_1080: f32 = 256.0;
const MAX_OUTLINE_RADIUS: f32 = 64.0;

/// A rendered caption: premultiplied linear-light RGBA f32 pixels at `(x, y)` in the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Overlay {
    /// Composite over a premultiplied RGBA f32 canvas of `cw`×`ch` pixels.
    pub fn composite_onto(&self, canvas: &mut [f32], cw: usize, ch: usize) {
        for y in 0..self.h {
            let cy = self.y + y as i32;
            if cy < 0 || cy >= ch as i32 {
                continue;
            }
            for x in 0..self.w {
                let cx = self.x + x as i32;
                if cx < 0 || cx >= cw as i32 {
                    continue;
                }
                let s = &self.px[(y * self.w + x) * 4..(y * self.w + x) * 4 + 4];
                if s[3] <= 0.0 {
                    continue;
                }
                let i = (cy as usize * cw + cx as usize) * 4;
                let k = 1.0 - s[3];
                for c in 0..4 {
                    canvas[i + c] = s[c] + canvas[i + c] * k;
                }
            }
        }
    }
}

/// `o` moved, scaled, turned and faded by `m` on a `w`×`h` frame: Motion and Opacity for a burned-in picture. The offset
/// moves it from where it was placed; scale and rotation are about its middle. A neutral `m` returns `o` as it was. A
/// picture that would grow past [`MAX_OVERLAY_PIXELS`] is left unscaled rather than allocated.
pub fn apply_motion(mut o: Overlay, m: &filmcraft_project::OverlayMotion, w: usize, h: usize) -> Overlay {
    let m = m.checked();
    if m.is_neutral() {
        return o;
    }
    let (dx, dy) = ((m.offset[0] * w as f32).round() as i32, (m.offset[1] * h as f32).round() as i32);
    let fade = m.opacity / 100.0;
    if (m.scale - 100.0).abs() < 1e-3 && m.rotation.rem_euclid(360.0).abs() < 1e-3 {
        o.x = o.x.saturating_add(dx);
        o.y = o.y.saturating_add(dy);
        if fade < 1.0 {
            o.px.iter_mut().for_each(|v| *v *= fade);
        }
        return o;
    }
    let s = m.scale / 100.0;
    let (sin, cos) = m.rotation.to_radians().sin_cos();
    let (ow, oh) = (o.w as f32, o.h as f32);
    // the box that holds the turned, scaled picture
    // (a hair under, so a quarter turn's float noise does not add a pixel)
    let bw = ((ow * cos.abs() + oh * sin.abs()) * s - 1e-3).ceil().max(1.0);
    let bh = ((ow * sin.abs() + oh * cos.abs()) * s - 1e-3).ceil().max(1.0);
    if (bw as usize).saturating_mul(bh as usize) > MAX_OVERLAY_PIXELS || o.w == 0 || o.h == 0 {
        o.x = o.x.saturating_add(dx);
        o.y = o.y.saturating_add(dy);
        return o;
    }
    let (nw, nh) = (bw as usize, bh as usize);
    // the middle stays where it was (plus the offset)
    let (cx, cy) = (o.x as f32 + ow / 2.0 + dx as f32, o.y as f32 + oh / 2.0 + dy as f32);
    let mut px = vec![0.0f32; nw * nh * 4];
    let (hw, hh) = (nw as f32 / 2.0, nh as f32 / 2.0);
    for y in 0..nh {
        for x in 0..nw {
            // this pixel's centre, in the picture's own pixels (undo the scale, then the turn)
            let (rx, ry) = ((x as f32 + 0.5 - hw) / s, (y as f32 + 0.5 - hh) / s);
            let (sx, sy) = (rx * cos + ry * sin + ow / 2.0 - 0.5, -rx * sin + ry * cos + oh / 2.0 - 0.5);
            if sx < -1.0 || sy < -1.0 || sx > ow || sy > oh {
                continue;
            }
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let at = |ix: f32, iy: f32, c: usize| -> f32 {
                if ix < 0.0 || iy < 0.0 || ix >= ow || iy >= oh { 0.0 } else { o.px.get((iy as usize * o.w + ix as usize) * 4 + c).copied().unwrap_or(0.0) }
            };
            for c in 0..4 {
                let v = at(x0, y0, c) * (1.0 - fx) * (1.0 - fy)
                    + at(x0 + 1.0, y0, c) * fx * (1.0 - fy)
                    + at(x0, y0 + 1.0, c) * (1.0 - fx) * fy
                    + at(x0 + 1.0, y0 + 1.0, c) * fx * fy;
                px[(y * nw + x) * 4 + c] = v * fade;
            }
        }
    }
    Overlay { x: (cx - hw).round() as i32, y: (cy - hh).round() as i32, w: nw, h: nh, px }
}

/// The caption face: the track's font family (Inter when empty or not installed) in SemiBold at `px`.
fn caption_style(font: &str, px: f32) -> TextStyle {
    let family = if font.trim().is_empty() { filmcraft_text::fonts::DEFAULT_FAMILY } else { font.trim() };
    TextStyle { family: family.into(), style: "SemiBold".into(), size: px, ..Default::default() }
}

fn lin(c: [u8; 4]) -> [f32; 4] {
    let a = c[3] as f32 / 255.0;
    [srgb_to_linear(c[0] as f32 / 255.0) * a, srgb_to_linear(c[1] as f32 / 255.0) * a, srgb_to_linear(c[2] as f32 / 255.0) * a, a]
}

/// Word-wrap one line to `max_w` pixels.
fn wrap(line: &str, ts: &TextStyle, max_w: f32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && filmcraft_text::measure(&cand, ts) > max_w {
            out.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = cand;
        }
    }
    out.push(cur);
    out
}

/// Placement overrides from WebVTT cue settings.
fn vtt_overrides(settings: &str) -> (Option<f32>, Option<CaptionAlign>) {
    let mut line = None;
    let mut align = None;
    for kv in settings.split_whitespace() {
        let Some((k, v)) = kv.split_once(':') else { continue };
        match k {
            "line" => {
                let v = v.split(',').next().unwrap_or("");
                if let Some(p) = v.strip_suffix('%').and_then(|p| p.parse::<f32>().ok()) {
                    line = Some((p / 100.0).clamp(0.0, 1.0));
                }
            }
            "align" => {
                align = match v {
                    "start" | "left" => Some(CaptionAlign::Left),
                    "end" | "right" => Some(CaptionAlign::Right),
                    "center" | "middle" => Some(CaptionAlign::Center),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    (line, align)
}

/// Lay out and rasterise one caption for a `w`×`h` frame.
pub fn render_caption(c: &Caption, style: &CaptionStyle, w: usize, h: usize) -> Option<Overlay> {
    if w == 0 || h == 0 {
        return None;
    }
    let scale = h as f32 / 1080.0;
    let px = (style.size.clamp(4.0, MAX_CAPTION_SIZE_1080) * scale).clamp(4.0, (h as f32).max(4.0));
    let max_w = w as f32 * 0.9;
    let ts = caption_style(&style.font, px);
    let mut lines: Vec<String> = Vec::new();
    // (speaker names are metadata; like Premiere, they are not burned in)
    for l in c.plain_lines() {
        lines.extend(wrap(l.trim(), &ts, max_w));
    }
    lines.retain(|l| !l.is_empty());
    if lines.is_empty() {
        return None;
    }
    let vm = filmcraft_text::fonts::face(filmcraft_text::resolve(&ts.family, &ts.style).face).metrics(px);
    let (asc, desc) = (vm.ascent, vm.descent);
    let lh = px * style.line_spacing.clamp(0.8, 4.0);
    let pad_x = (px * 0.3).round();
    let block_h = lh * lines.len() as f32;
    let (line_override, align_override) = vtt_overrides(&c.settings);
    let align = align_override.unwrap_or(style.align);
    let margin = style.margin.clamp(0.0, 0.45) * h as f32;
    let top = match (line_override, style.anchor) {
        (Some(f), _) => (f * h as f32).min(h as f32 - block_h),
        (None, CaptionAnchor::Top) => margin,
        (None, CaptionAnchor::Middle) => (h as f32 - block_h) / 2.0,
        (None, CaptionAnchor::Bottom) => h as f32 - margin - block_h,
    }
    .max(0.0)
    .round();
    let side = w as f32 * 0.05;
    let widths: Vec<f32> = lines.iter().map(|l| filmcraft_text::measure(l, &ts)).collect();
    let xs: Vec<f32> = widths
        .iter()
        .map(|&lw| match align {
            CaptionAlign::Left => side + pad_x,
            CaptionAlign::Right => w as f32 - side - pad_x - lw,
            CaptionAlign::Center => (w as f32 - lw) / 2.0,
        })
        .collect();
    let outline = (style.outline * scale).clamp(0.0, MAX_OUTLINE_RADIUS);
    let grow = outline.ceil() + 1.0;
    let bx0 = xs.iter().zip(&widths).map(|(x, _)| x - pad_x - grow).fold(f32::MAX, f32::min).floor();
    let bx1 = xs.iter().zip(&widths).map(|(x, lw)| x + lw + pad_x + grow).fold(f32::MIN, f32::max).ceil();
    let by0 = (top - grow).floor();
    let by1 = (top + block_h + grow).ceil();
    // Text can be wider than the frame (an unbroken imported WebVTT word, for example). Raster
    // only the visible intersection; `draw` receives the original coordinates and clips into it.
    let (left, top) = (bx0.clamp(0.0, w as f32), by0.clamp(0.0, h as f32));
    let (right, bottom) = (bx1.clamp(0.0, w as f32), by1.clamp(0.0, h as f32));
    if right <= left || bottom <= top {
        return None;
    }
    let (ox, oy) = (left as i32, top as i32);
    let (ow, oh) = ((right - left) as usize, (bottom - top) as usize);
    if ow.checked_mul(oh).is_none_or(|pixels| pixels > MAX_OVERLAY_PIXELS) {
        return None;
    }
    let mut cover = vec![0.0f32; ow * oh];
    let mut bg = vec![0.0f32; ow * oh];
    for (i, line) in lines.iter().enumerate() {
        let lt = top + lh * i as f32;
        if style.background && style.background_color[3] > 0 {
            let (x0, x1) = (xs[i] - pad_x, xs[i] + widths[i] + pad_x);
            let (y0, y1) = (lt, lt + lh);
            for y in (y0.floor() as i32).max(oy)..(y1.ceil() as i32).min(oy + oh as i32) {
                let fy = ((y as f32 + 1.0).min(y1) - (y as f32).max(y0)).clamp(0.0, 1.0);
                for x in (x0.floor() as i32).max(ox)..(x1.ceil() as i32).min(ox + ow as i32) {
                    let fx = ((x as f32 + 1.0).min(x1) - (x as f32).max(x0)).clamp(0.0, 1.0);
                    let j = (y - oy) as usize * ow + (x - ox) as usize;
                    bg[j] = (bg[j] + fx * fy).min(1.0);
                }
            }
        }
        let baseline = lt + (lh - (asc + desc)) / 2.0 + asc;
        let l = layout(line, &ts, &ParagraphStyle::default());
        let mut m = filmcraft_text::Mask { w: ow, h: oh, a: std::mem::take(&mut cover) };
        render::draw(&l, &render::at(xs[i], baseline.round()), &mut m, (ox, oy));
        cover = m.a;
    }
    let stroke = if outline > 0.0 { dilate(&cover, ow, oh, outline) } else { Vec::new() };
    let (tc, bc, oc) = (lin(style.color), lin(style.background_color), lin(style.outline_color));
    let mut out = vec![0.0f32; ow * oh * 4];
    for j in 0..ow * oh {
        let mut p = [0.0f32; 4];
        let over = |p: &mut [f32; 4], c: [f32; 4], a: f32| {
            if a > 0.0 {
                for k in 0..4 {
                    p[k] = c[k] * a + p[k] * (1.0 - c[3] * a);
                }
            }
        };
        over(&mut p, bc, bg[j]);
        if !stroke.is_empty() {
            over(&mut p, oc, stroke[j]);
        }
        over(&mut p, tc, cover[j]);
        out[j * 4..j * 4 + 4].copy_from_slice(&p);
    }
    Some(Overlay { x: ox, y: oy, w: ow, h: oh, px: out })
}

/// Max-filter a coverage mask with a disc of radius `r`.
fn dilate(m: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let ri = r.ceil() as i32;
    let mut offs = Vec::new();
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= r + 0.5 {
                offs.push((dx, dy, (r + 0.5 - d).clamp(0.0, 1.0)));
            }
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut v = 0.0f32;
            for &(dx, dy, wgt) in &offs {
                let (sx, sy) = (x + dx, y + dy);
                if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                    v = v.max(m[sy as usize * w + sx as usize] * wgt);
                }
            }
            out[y as usize * w + x as usize] = v;
        }
    }
    out
}

/// The overlay for a caption track at timeline time `t` (None when nothing shows).
pub fn track_overlay(track: &CaptionTrack, t: Tick, w: usize, h: usize) -> Option<Overlay> {
    let (o, style) = placed_overlay(track, t, w, h)?;
    Some(apply_motion(o, &style.motion, w, h))
}

/// The caption where its anchor and margin put it, with the style it was drawn in (before Motion and Opacity).
fn placed_overlay(track: &CaptionTrack, t: Tick, w: usize, h: usize) -> Option<(Overlay, CaptionStyle)> {
    if !track.enabled {
        return None;
    }
    let c = track.caption_at(t)?;
    let mut style = c.style.apply(&track.style);
    // the speaker's colour, unless the caption has a colour of its own
    if c.style.color.is_none() {
        style.color = track.style.color_for(c.speaker.as_deref());
    }
    render_caption(c, &style, w, h).map(|o| (o, style))
}

/// [`track_overlay`] placed against the sequence's Framing bars when the track's style asks for it
/// ([`CaptionFraming`]): centred in the bar on the anchored side, or just above it. Middle-anchored captions, a style
/// that is `Free`, a hidden Framing track and a frame the bars do not reach all leave the captions where the anchor
/// and margin put them.
pub fn track_overlay_framed(track: &CaptionTrack, t: Tick, w: usize, h: usize, framing: &Framing) -> Option<Overlay> {
    // the caption's own look over the track's decides where it sits against the bars
    let (mut o, style) = placed_overlay(track, t, w, h)?;
    if style.framing == CaptionFraming::Free || w == 0 || h == 0 {
        return Some(apply_motion(o, &style.motion, w, h));
    }
    let bar = (framing.extent(w as f32 / h as f32).vertical * h as f32).round() as i32;
    if bar <= 0 {
        return Some(apply_motion(o, &style.motion, w, h));
    }
    let (frame_h, oh) = (h as i32, o.h as i32);
    // a small gap between the captions and the bar's edge
    let gap = (h as f32 * 0.02).round() as i32;
    let y = match (style.anchor, style.framing) {
        (CaptionAnchor::Bottom, CaptionFraming::InsideBars) => frame_h - bar + (bar - oh) / 2,
        (CaptionAnchor::Bottom, CaptionFraming::AboveBars) => frame_h - bar - gap - oh,
        (CaptionAnchor::Top, CaptionFraming::InsideBars) => (bar - oh) / 2,
        (CaptionAnchor::Top, CaptionFraming::AboveBars) => bar + gap,
        _ => o.y,
    };
    o.y = y.clamp(0, (frame_h - oh).max(0));
    Some(apply_motion(o, &style.motion, w, h))
}

/// Overlays of every visible caption track of a sequence at `t`, bottom track first: the scene labels, or the captions.
/// The two kinds are drawn apart: scene labels with the Framing bars and timecode, captions on top of those.
pub fn sequence_overlays(seq: &Sequence, t: Tick, w: usize, h: usize, scene_labels: bool) -> Vec<Overlay> {
    seq.caption_tracks.iter().rev().filter(|tr| tr.is_scene_labels() == scene_labels).filter_map(|tr| track_overlay_framed(tr, t, w, h, &seq.framing)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{CaptionFormat, ClipId, TrackId};

    fn cap(text: &str) -> Caption {
        Caption {
            id: ClipId(1),
            start: Tick(0),
            duration: Tick(100),
            text: text.into(),
            speaker: None,
            cue_id: None,
            settings: String::new(),
            style: Default::default(),
        }
    }

    /// A 40x20 opaque white bar at (100, 50) on a 400x300 frame.
    fn bar() -> Overlay {
        Overlay { x: 100, y: 50, w: 40, h: 20, px: vec![1.0; 40 * 20 * 4] }
    }

    #[test]
    fn motion_moves_scales_turns_and_fades_a_picture_about_its_middle() {
        use filmcraft_project::OverlayMotion as M;
        let mid = |o: &Overlay| (o.x as f32 + o.w as f32 / 2.0, o.y as f32 + o.h as f32 / 2.0);
        // nothing set: the picture as it was
        assert_eq!(apply_motion(bar(), &M::default(), 400, 300), bar());
        // moved by a share of the frame
        let moved = apply_motion(bar(), &M { offset: [0.25, -0.1], ..M::default() }, 400, 300);
        assert_eq!((moved.x, moved.y, moved.w, moved.h), (200, 20, 40, 20));
        // twice the size, the same middle
        let big = apply_motion(bar(), &M { scale: 200.0, ..M::default() }, 400, 300);
        assert_eq!((big.w, big.h), (80, 40));
        assert_eq!(mid(&big), mid(&bar()));
        // a quarter turn swaps width and height about the middle, and what was there stays solid
        let turned = apply_motion(bar(), &M { rotation: 90.0, ..M::default() }, 400, 300);
        assert_eq!((turned.w, turned.h), (20, 40));
        assert_eq!(mid(&turned), mid(&bar()));
        let solid = turned.px.chunks(4).filter(|p| p[3] > 0.99).count();
        assert!(solid >= 20 * 40 - 40, "{solid} of {} solid", 20 * 40);
        // faded: every channel of the premultiplied picture
        let faded = apply_motion(bar(), &M { opacity: 25.0, ..M::default() }, 400, 300);
        assert!(faded.px.iter().all(|v| (*v - 0.25).abs() < 1e-6));
    }

    #[test]
    fn hostile_motion_cannot_make_a_huge_or_empty_picture() {
        use filmcraft_project::OverlayMotion as M;
        for m in [
            M { scale: f32::INFINITY, ..M::default() },
            M { scale: f32::NAN, rotation: f32::NAN, ..M::default() },
            M { scale: 1.0e30, rotation: 33.0, ..M::default() },
            M { offset: [f32::NAN, f32::INFINITY], ..M::default() },
            M { opacity: -4.0, ..M::default() },
        ] {
            let o = apply_motion(bar(), &m, 400, 300);
            assert!(o.w * o.h <= MAX_OVERLAY_PIXELS && o.px.len() == o.w * o.h * 4, "{m:?}: {}x{}", o.w, o.h);
            assert!(o.px.iter().all(|v| v.is_finite()), "{m:?}");
        }
        // an empty picture stays empty
        let none = Overlay { x: 0, y: 0, w: 0, h: 0, px: Vec::new() };
        let o = apply_motion(none, &M { rotation: 30.0, scale: 150.0, ..M::default() }, 100, 100);
        assert_eq!(o.px.len(), o.w * o.h * 4);
    }

    #[test]
    fn bottom_centre_with_box() {
        let st = CaptionStyle::default();
        let o = render_caption(&cap("Hello world"), &st, 1920, 1080).unwrap();
        // centred horizontally, in the lower part of the frame
        let cx = o.x as f32 + o.w as f32 / 2.0;
        assert!((cx - 960.0).abs() < 4.0, "centre {cx}");
        assert!(o.y > 800 && (o.y as usize + o.h) < 1080, "y {} h {}", o.y, o.h);
        // white text pixels exist and the box is dark translucent
        let mut white = 0;
        let mut boxy = 0;
        for p in o.px.chunks(4) {
            if p[3] > 0.99 && p[0] > 0.9 {
                white += 1;
            } else if p[3] > 0.7 && p[0] < 0.01 {
                boxy += 1;
            }
        }
        assert!(white > 500, "{white}");
        assert!(boxy > 1000, "{boxy}");
    }

    #[test]
    fn top_anchor_and_vtt_line() {
        let st = CaptionStyle { anchor: CaptionAnchor::Top, ..Default::default() };
        let o = render_caption(&cap("Top"), &st, 1280, 720).unwrap();
        assert!(o.y < 100);
        let mut c = cap("Line");
        c.settings = "line:50% align:start".into();
        let o = render_caption(&c, &CaptionStyle::default(), 1280, 720).unwrap();
        assert!((o.y - 360).abs() < 4, "{}", o.y);
        assert!(o.x < 120, "{}", o.x);
    }

    #[test]
    fn margin_is_a_fraction_of_frame_height() {
        // #1542: on a portrait sequence, a bottom-anchored caption with margin 0.31 sits with
        // its bottom edge 0.31 of the frame height above the bottom; the top anchor mirrors it.
        let st = CaptionStyle { anchor: CaptionAnchor::Bottom, margin: 0.31, size: 78.0, ..Default::default() };
        let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
        // the overlay pads the content by the outline grow (the default outline is 0, so by 1 px)
        let bottom = (o.y as usize + o.h) as f32;
        let expected = 1920.0 - 0.31 * 1920.0;
        assert!((bottom - expected).abs() <= 2.0, "bottom edge {bottom}, expected {expected}");
        let st = CaptionStyle { anchor: CaptionAnchor::Top, margin: 0.31, size: 78.0, ..Default::default() };
        let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
        assert!((o.y as f32 - 0.31 * 1920.0).abs() <= 2.0, "top edge {}, expected {}", o.y, 0.31 * 1920.0);
        // margin 0 and the 0.45 clamp stay inside the frame
        for margin in [0.0, 0.31, 0.45, 9.0] {
            let st = CaptionStyle { anchor: CaptionAnchor::Bottom, margin, size: 78.0, ..Default::default() };
            let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
            // the outline-grow padding plus ceil rounding may reach 2 px past the edge; the
            // composite clips it
            assert!(o.y >= 0 && o.y as usize + o.h <= 1922, "margin {margin}: y {} h {}", o.y, o.h);
        }
    }

    #[test]
    fn wraps_and_composites() {
        let long = "word ".repeat(60);
        let o = render_caption(&cap(&long), &CaptionStyle::default(), 640, 360).unwrap();
        assert!(o.w <= 640 && o.h > 40, "{}x{}", o.w, o.h);
        let mut canvas = vec![0.0f32; 640 * 360 * 4];
        o.composite_onto(&mut canvas, 640, 360);
        assert!(canvas.chunks(4).any(|p| p[0] > 0.9));
    }

    #[test]
    fn overlay_is_clipped_to_the_frame_for_an_unbroken_word() {
        let o = render_caption(&cap(&"W".repeat(10_000)), &CaptionStyle::default(), 640, 360).unwrap();
        assert!(o.x >= 0 && o.y >= 0);
        assert!(o.w <= 640 && o.h <= 360, "{}x{}", o.w, o.h);
        assert!(o.w.checked_mul(o.h).unwrap() <= MAX_OVERLAY_PIXELS);
    }

    #[test]
    fn hostile_outline_is_bounded() {
        let st = CaptionStyle { outline: 1_000_000.0, ..Default::default() };
        let o = render_caption(&cap("Safe"), &st, 640, 360).unwrap();
        assert!(o.w <= 640 && o.h <= 360, "{}x{}", o.w, o.h);
    }

    #[test]
    fn outline_draws_around_text() {
        let st = CaptionStyle { background: false, outline: 4.0, outline_color: [255, 0, 0, 255], ..Default::default() };
        let o = render_caption(&cap("O"), &st, 1920, 1080).unwrap();
        assert!(o.px.chunks(4).any(|p| p[0] > 0.9 && p[1] < 0.05 && p[3] > 0.9), "red outline pixels");
    }

    #[test]
    fn a_speakers_captions_are_drawn_in_the_speakers_colour() {
        let mut track = CaptionTrack::new(filmcraft_project::TrackId(1), "S".into(), filmcraft_project::CaptionFormat::Subtitle);
        track.style = CaptionStyle { background: false, color: [255, 255, 255, 255], ..Default::default() };
        track.style.speaker_colors.insert("Dan".into(), [255, 0, 0, 255]);
        let mut c = cap("Hello");
        c.speaker = Some("Dan".into());
        let (start, at) = (c.start, c.start);
        track.captions.push(c.clone());
        let red = |o: &Overlay| o.px.chunks(4).any(|p| p[0] > 0.9 && p[1] < 0.05 && p[2] < 0.05 && p[3] > 0.9);
        let white = |o: &Overlay| o.px.chunks(4).any(|p| p[0] > 0.9 && p[1] > 0.9 && p[2] > 0.9 && p[3] > 0.9);
        let o = track_overlay(&track, at, 1920, 1080).unwrap();
        assert!(red(&o) && !white(&o), "Dan is red");
        // another speaker, and none, keep the track's colour
        track.captions[0].speaker = Some("Ann".into());
        assert!(white(&track_overlay(&track, start, 1920, 1080).unwrap()));
        track.captions[0].speaker = None;
        assert!(white(&track_overlay(&track, start, 1920, 1080).unwrap()));
        // a colour of the caption's own wins over the speaker's
        track.captions[0].speaker = Some("Dan".into());
        track.captions[0].style.color = Some([0, 255, 0, 255]);
        let o = track_overlay(&track, start, 1920, 1080).unwrap();
        assert!(o.px.chunks(4).any(|p| p[1] > 0.9 && p[0] < 0.05 && p[3] > 0.9) && !red(&o));
    }

    #[test]
    fn track_font_is_used() {
        // the style's font used to be ignored (always Inter)
        let inter = render_caption(&cap("Hello world"), &CaptionStyle::default(), 1920, 1080).unwrap();
        let serif = CaptionStyle { font: "Noto Serif".into(), ..Default::default() };
        let serif = render_caption(&cap("Hello world"), &serif, 1920, 1080).unwrap();
        assert_ne!((inter.w, &inter.px), (serif.w, &serif.px), "Noto Serif renders like Inter");
        let mono = CaptionStyle { font: "jetbrains mono".into(), ..Default::default() };
        let mono = render_caption(&cap("Hello world"), &mono, 1920, 1080).unwrap();
        assert_ne!((inter.w, &inter.px), (mono.w, &mono.px), "JetBrains Mono renders like Inter");
    }

    #[test]
    fn unknown_or_empty_font_falls_back_to_inter() {
        let inter = render_caption(&cap("Hello"), &CaptionStyle::default(), 1280, 720).unwrap();
        for font in ["", "  ", "No Such Font 123"] {
            let st = CaptionStyle { font: font.into(), ..Default::default() };
            assert_eq!(render_caption(&cap("Hello"), &st, 1280, 720), Some(inter.clone()), "font {font:?}");
        }
    }

    #[test]
    fn hidden_track_draws_nothing() {
        let mut t = CaptionTrack::new(TrackId(1), "S".into(), CaptionFormat::Subtitle);
        t.captions.push(cap("x"));
        assert!(track_overlay(&t, Tick(5), 100, 100).is_some());
        t.enabled = false;
        assert!(track_overlay(&t, Tick(5), 100, 100).is_none());
    }
}

#[cfg(test)]
mod framing_tests {
    use super::*;
    use filmcraft_project::{CaptionFormat, ClipId, FramingBar, TrackId};
    use filmcraft_time::Tick;

    fn track(style: CaptionStyle) -> CaptionTrack {
        let mut t = CaptionTrack::new(TrackId(1), "Subtitle".into(), CaptionFormat::Subtitle);
        t.style = style;
        t.captions.push(Caption {
            id: ClipId(2),
            start: Tick(0),
            duration: Tick(1000),
            text: "Under the bars".into(),
            speaker: None,
            cue_id: None,
            settings: String::new(),
            style: Default::default(),
        });
        t
    }

    fn framing() -> Framing {
        Framing { bar: FramingBar { ratio: 2.35, enabled: true, color: [0, 0, 0, 255] }, ..Default::default() }
    }

    const W: usize = 1920;
    const H: usize = 1080;

    /// The bar height of 2.35:1 on 1920x1080.
    fn bar() -> i32 {
        (framing().extent(W as f32 / H as f32).vertical * H as f32).round() as i32
    }

    #[test]
    fn inside_the_bar_the_caption_is_centred_in_the_bottom_bar() {
        let st = CaptionStyle { framing: CaptionFraming::InsideBars, ..Default::default() };
        let o = track_overlay_framed(&track(st), Tick(0), W, H, &framing()).unwrap();
        let bar_top = H as i32 - bar();
        assert!(o.y >= bar_top, "starts inside the bar: y {} bar {}", o.y, bar_top);
        assert!(o.y + o.h as i32 <= H as i32, "ends inside the frame");
        let centre = o.y + o.h as i32 / 2;
        assert!((centre - (bar_top + bar() / 2)).abs() <= 2, "centred: {centre}");
    }

    #[test]
    fn above_the_bars_the_caption_ends_just_over_the_bar() {
        let st = CaptionStyle { framing: CaptionFraming::AboveBars, ..Default::default() };
        let o = track_overlay_framed(&track(st), Tick(0), W, H, &framing()).unwrap();
        let end = o.y + o.h as i32;
        assert!(end <= H as i32 - bar(), "above the bar: ends {end}, bar starts {}", H as i32 - bar());
        assert!(end >= H as i32 - bar() - 40, "just above it, not far up: ends {end}");
    }

    #[test]
    fn a_top_anchor_uses_the_top_bar() {
        let inside = CaptionStyle { anchor: CaptionAnchor::Top, framing: CaptionFraming::InsideBars, ..Default::default() };
        let o = track_overlay_framed(&track(inside), Tick(0), W, H, &framing()).unwrap();
        assert!(o.y + o.h as i32 <= bar(), "inside the top bar: y {} h {}", o.y, o.h);
        let above = CaptionStyle { anchor: CaptionAnchor::Top, framing: CaptionFraming::AboveBars, ..Default::default() };
        let o = track_overlay_framed(&track(above), Tick(0), W, H, &framing()).unwrap();
        assert!(o.y >= bar(), "below the top bar: y {}", o.y);
    }

    #[test]
    fn without_bars_or_with_free_placement_nothing_moves() {
        for (style, f) in [
            (CaptionStyle::default(), framing()),
            (CaptionStyle { framing: CaptionFraming::InsideBars, ..Default::default() }, Framing::default()),
            (CaptionStyle { framing: CaptionFraming::AboveBars, anchor: CaptionAnchor::Middle, ..Default::default() }, framing()),
        ] {
            let plain = track_overlay(&track(style.clone()), Tick(0), W, H).unwrap();
            let o = track_overlay_framed(&track(style), Tick(0), W, H, &f).unwrap();
            assert_eq!(o.y, plain.y);
        }
        let plain = track_overlay(&track(CaptionStyle::default()), Tick(0), W, H).unwrap();
        // the Framing track's eye off: the bars are not there, so neither is the placement
        let mut hidden = framing();
        hidden.visible = false;
        let st = CaptionStyle { framing: CaptionFraming::AboveBars, ..Default::default() };
        assert_eq!(track_overlay_framed(&track(st), Tick(0), W, H, &hidden).unwrap().y, plain.y);
    }

    #[test]
    fn hostile_sizes_stay_inside_the_frame() {
        for (w, h) in [(1usize, 1usize), (3, 2), (50, 400), (640, 360)] {
            for placement in [CaptionFraming::InsideBars, CaptionFraming::AboveBars] {
                let st = CaptionStyle { framing: placement, ..Default::default() };
                if let Some(o) = track_overlay_framed(&track(st), Tick(0), w, h, &framing()) {
                    assert!(o.y >= 0 && o.y as usize + o.h <= h.max(o.h), "{w}x{h}: y {} h {}", o.y, o.h);
                }
            }
        }
    }
}
