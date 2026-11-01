//! The Framing track drawn over the picture: aspect-ratio bars and the timeline timecode (`filmcraft_project::framing`).
//!
//! Bars are plain fills ([`PictureOverlay::Fill`]): the CPU paints them straight into the canvas. A GPU plan needs a
//! picture per bar (a one-pixel layer stretched over the rectangle fades towards its edges), so it gets one the size
//! of the bar, kept between frames ([`fill_frame`]). The timecode is a small raster ([`PictureOverlay::Raster`]).
//!
//! The order over the picture is: bars, then the timecode, then the captions, so the timecode can sit on a bar and
//! the captions on both.

use filmcraft_captions::burn::Overlay;
use filmcraft_frame::VideoFrame;
use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::{Framing, FramingBar, Sequence, TimecodePosition};
use filmcraft_time::{Tick, TimeDisplay, format_time};
use std::sync::Arc;

use crate::graphics::{burn_text_colored, measure_text, premul_linear};
use crate::image::Image;
use crate::plan::PlanLayer;
use crate::{Blend, RenderOptions};

/// Something drawn over the finished picture.
#[derive(Clone, Debug, PartialEq)]
pub enum PictureOverlay {
    /// A picture placed at `(x, y)` (premultiplied linear RGBA).
    Raster(Overlay),
    /// A rectangle of one colour (premultiplied linear RGBA).
    Fill { x: i32, y: i32, w: usize, h: usize, color: [f32; 4] },
}

impl PictureOverlay {
    /// Composite over a premultiplied RGBA f32 canvas of `cw`×`ch` pixels.
    pub fn composite_onto(&self, canvas: &mut [f32], cw: usize, ch: usize) {
        match self {
            Self::Raster(o) => o.composite_onto(canvas, cw, ch),
            Self::Fill { x, y, w, h, color } => {
                let (x0, y0) = ((*x).clamp(0, cw as i32) as usize, (*y).clamp(0, ch as i32) as usize);
                let x1 = (*x as i64 + *w as i64).clamp(0, cw as i64) as usize;
                let y1 = (*y as i64 + *h as i64).clamp(0, ch as i64) as usize;
                let k = 1.0 - color[3];
                for row in y0..y1 {
                    let Some(line) = canvas.get_mut((row * cw + x0) * 4..(row * cw + x1) * 4) else { continue };
                    for p in line.as_chunks_mut::<4>().0 {
                        for (v, c) in p.iter_mut().zip(color) {
                            *v = c + *v * k;
                        }
                    }
                }
            }
        }
    }

    /// As a layer of a GPU frame plan.
    pub fn plan_layer(&self) -> PlanLayer {
        match self {
            Self::Raster(o) => PlanLayer::new(
                Arc::new(VideoFrame::rgba_f32(o.w as u32, o.h as u32, o.px.clone())),
                Affine::translate(o.x as f64, o.y as f64),
                1.0,
                Blend::Normal,
            ),
            Self::Fill { x, y, w, h, color } => PlanLayer::new(fill_frame(*w, *h, *color), Affine::translate(*x as f64, *y as f64), 1.0, Blend::Normal),
        }
    }
}

/// A `w`×`h` picture of one colour. The last few are kept: a bar is the same picture on every frame of a playback or an
/// export, so it is built once and the GPU sees the same frame again.
fn fill_frame(w: usize, h: usize, color: [f32; 4]) -> Arc<VideoFrame> {
    static KEPT: std::sync::Mutex<Vec<((usize, usize, [u32; 4]), Arc<VideoFrame>)>> = std::sync::Mutex::new(Vec::new());
    let key = (w, h, color.map(f32::to_bits));
    let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, f)) = kept.iter().find(|(k, _)| *k == key) {
        return Arc::clone(f);
    }
    let px: Vec<f32> = (0..w.saturating_mul(h)).flat_map(|_| color).collect();
    let frame = Arc::new(VideoFrame::rgba_f32(w as u32, h as u32, px));
    if kept.len() >= 12 {
        kept.remove(0);
    }
    kept.push((key, Arc::clone(&frame)));
    frame
}

/// What to draw over the picture at `t` on a `w`×`h` frame: the framing and the scene labels (when `opts.framing`), then the captions (when
/// `opts.captions`). A nested sequence is drawn with both set, so its own bars and timecode are part of its picture (the
/// outer sequence's come on top) whether or not the render leaves the outer sequence's framing out.
pub fn picture_overlays(seq: &Sequence, t: Tick, w: usize, h: usize, opts: RenderOptions) -> Vec<PictureOverlay> {
    let mut v = Vec::new();
    if opts.framing {
        v.extend(framing_overlays(seq, t, w, h));
        // the scene labels are part of the framing: over the bars and the timecode
        v.extend(crate::scene_label_overlays(seq, t, w, h).into_iter().map(PictureOverlay::Raster));
    }
    if opts.captions {
        v.extend(crate::caption_overlays(seq, t, w, h).into_iter().map(PictureOverlay::Raster));
    }
    v
}

/// The bars, then the timecode.
pub fn framing_overlays(seq: &Sequence, t: Tick, w: usize, h: usize) -> Vec<PictureOverlay> {
    let f = &seq.framing;
    if w == 0 || h == 0 {
        return Vec::new();
    }
    // the bars have the Framing track's eye, the timecode its own
    let mut v = if f.visible { bar_overlays(f, w, h) } else { Vec::new() };
    if f.timecode.enabled
        && f.timecode.visible
        && let Some(o) = timecode_overlay(seq, t, w, h)
    {
        v.push(PictureOverlay::Raster(o));
    }
    v
}

/// The rectangles of one bar set on a `w`×`h` frame: `(x, y, w, h)`.
pub fn bar_rects(bar: &FramingBar, w: usize, h: usize) -> Vec<(i32, i32, usize, usize)> {
    let e = bar.extent(w as f32 / h.max(1) as f32);
    let mut r = Vec::new();
    // at least one pixel of picture is always left
    let bh = ((h as f32 * e.vertical).round() as usize).min(h.saturating_sub(1) / 2);
    let bw = ((w as f32 * e.horizontal).round() as usize).min(w.saturating_sub(1) / 2);
    if bh > 0 {
        r.push((0, 0, w, bh));
        r.push((0, (h - bh) as i32, w, bh));
    }
    if bw > 0 {
        // the sides stop at the top and bottom bars of the same set (there are none: one axis is nonzero)
        r.push((0, 0, bw, h));
        r.push(((w - bw) as i32, 0, bw, h));
    }
    r
}

fn bar_overlays(f: &Framing, w: usize, h: usize) -> Vec<PictureOverlay> {
    let mut v = Vec::new();
    if let Some(bar) = f.active() {
        let c = [bar.color[0] as f32 / 255.0, bar.color[1] as f32 / 255.0, bar.color[2] as f32 / 255.0, bar.color[3] as f32 / 255.0];
        let color = premul_linear(c);
        if color[3] > 0.0 {
            for (x, y, rw, rh) in bar_rects(bar, w, h) {
                v.push(PictureOverlay::Fill { x, y, w: rw, h: rh, color });
            }
        }
    }
    v
}

/// The sequence timecode at `t` (the first frame shows the sequence's start timecode).
pub fn timeline_timecode(seq: &Sequence, t: Tick) -> String {
    let shifted = Tick(t.0.saturating_add(seq.settings.frame_rate.frame_duration().0.saturating_mul(seq.start_timecode)));
    format_time(shifted, seq.settings.frame_rate, seq.settings.drop_frame, TimeDisplay::Timecode, seq.settings.sample_rate as i64)
}

/// The timecode as a small picture placed on the frame by `framing.timecode`.
pub fn timecode_overlay(seq: &Sequence, t: Tick, w: usize, h: usize) -> Option<Overlay> {
    let tc = &seq.framing.timecode;
    let px = (tc.size.clamp(6.0, 300.0) * h as f32 / 1080.0).max(6.0);
    let text = timeline_timecode(seq, t);
    let font = if tc.font.trim().is_empty() { filmcraft_project::TIMECODE_FONT } else { tc.font.trim() };
    let (tw, th) = measure_text(&text, font, px)?;
    // room for the outline around the text
    let ring = (tc.outline.clamp(0.0, 40.0) * h as f32 / 1080.0).round();
    let pad = px * 0.35 + ring;
    let (iw, ih) = ((tw + 2.0 * pad).ceil() as usize + 2, (th + 2.0 * pad).ceil() as usize + 2);
    if iw == 0 || ih == 0 || iw.saturating_mul(ih) > 4 << 20 {
        return None;
    }
    let mut img = Image::new(iw, ih);
    let color = [tc.color[0] as f32 / 255.0, tc.color[1] as f32 / 255.0, tc.color[2] as f32 / 255.0, tc.color[3] as f32 / 255.0];
    let mid = Vec2::new(iw as f64 / 2.0, ih as f64 / 2.0);
    // the box first (a clear colour paints no text), then the outline as the text in its colour all round, then the text
    if tc.background {
        burn_text_colored(&mut img, &text, font, mid, px, [0.0; 4], 0.8);
    }
    if ring >= 1.0 {
        let oc = tc.outline_color;
        let oc = [oc[0] as f32 / 255.0, oc[1] as f32 / 255.0, oc[2] as f32 / 255.0, oc[3] as f32 / 255.0];
        for k in 0..16 {
            let a = k as f64 / 16.0 * std::f64::consts::TAU;
            burn_text_colored(&mut img, &text, font, Vec2::new(mid.x + a.cos() * ring as f64, mid.y + a.sin() * ring as f64), px, oc, 0.0);
        }
    }
    burn_text_colored(&mut img, &text, font, mid, px, color, 0.0);
    // where on the frame
    let e = seq.framing.extent(w as f32 / h.max(1) as f32);
    let edge = (h as f32 * 0.02).round() as i32;
    let bar_h = (h as f32 * e.vertical).round() as i32;
    // (the same five percent of the width in from the side that a scene label has, so the pair sit level)
    let side = (w as f32 * e.horizontal).round() as i32 + (w as f32 * 0.05).round() as i32;
    let x = match tc.position.column() {
        0 => side,
        1 => (w as i32 - iw as i32) / 2,
        _ => w as i32 - iw as i32 - side,
    };
    let y = if tc.position.is_top() {
        if tc.inside_bars && bar_h > 0 { (bar_h - ih as i32) / 2 } else { edge + bar_h * i32::from(!tc.inside_bars) }
    } else if tc.inside_bars && bar_h > 0 {
        h as i32 - bar_h + (bar_h - ih as i32) / 2
    } else {
        h as i32 - ih as i32 - edge - bar_h * i32::from(!tc.inside_bars)
    };
    Some(filmcraft_captions::burn::apply_motion(Overlay { x, y, w: iw, h: ih, px: img.px }, &tc.motion, w, h))
}

/// Where the middle of the timecode is on a `w`×`h` frame, as `[x, y]` pixels, whether or not it is switched on.
pub fn timecode_centre(seq: &Sequence, w: usize, h: usize) -> Option<[f32; 2]> {
    let o = timecode_overlay(seq, Tick::ZERO, w, h)?;
    Some([o.x as f32 + o.w as f32 / 2.0, o.y as f32 + o.h as f32 / 2.0])
}

/// Whether a timecode position is on the top edge (re-exported for callers that only have this module).
pub fn is_top(p: TimecodePosition) -> bool {
    p.is_top()
}
