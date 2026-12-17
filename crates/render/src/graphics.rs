//! Text and vector graphics drawn with `filmcraft-text`: the Timecode / Clip Name burn-ins and
//! (see below) graphic clips' text and shape layers.

use std::sync::Arc;

use filmcraft_color::srgb_to_linear;
use filmcraft_geom::Vec2;
use filmcraft_text::{Align, Layout, Mask, ParagraphStyle, TextStyle, layout, render};
use rayon::prelude::*;

use crate::image::Image;

/// Effect text is metadata-controlled; do not let its measured bounds allocate an unbounded mask.
const MAX_BURN_TEXT_PIXELS: usize = 16 << 20;

fn bounded_raster_size(w: f32, h: f32) -> Option<(usize, usize)> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (w, h) = (w.ceil() as usize, h.ceil() as usize);
    (w.checked_mul(h)? <= MAX_BURN_TEXT_PIXELS).then_some((w, h))
}

/// sRGB-encoded straight colour (0..1) → premultiplied linear.
pub fn premul_linear(c: [f32; 4]) -> [f32; 4] {
    let a = c[3].clamp(0.0, 1.0);
    [srgb_to_linear(c[0]) * a, srgb_to_linear(c[1]) * a, srgb_to_linear(c[2]) * a, a]
}

/// Blend two sRGB straight colours in linear light, then premultiply. `t` is 0 at `start`.
pub fn premul_linear_lerp(start: [f32; 4], end: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    let s = [srgb_to_linear(start[0]), srgb_to_linear(start[1]), srgb_to_linear(start[2]), start[3].clamp(0.0, 1.0)];
    let e = [srgb_to_linear(end[0]), srgb_to_linear(end[1]), srgb_to_linear(end[2]), end[3].clamp(0.0, 1.0)];
    let a = s[3] * (1.0 - t) + e[3] * t;
    [(s[0] * (1.0 - t) + e[0] * t) * a, (s[1] * (1.0 - t) + e[1] * t) * a, (s[2] * (1.0 - t) + e[2] * t) * a, a]
}

/// Composite `color` (premultiplied linear) through coverage `m` placed at (`x0`, `y0`), scaled by
/// `opacity`, over `img`.
pub fn paint_mask(img: &mut Image, m: &Mask, x0: i32, y0: i32, color: [f32; 4], opacity: f32) {
    if m.w == 0 || m.h == 0 || color[3] <= 0.0 || opacity <= 0.0 {
        return;
    }
    let w = img.w;
    let ys = y0.max(0) as usize..((y0 + m.h as i32).min(img.h as i32)).max(0) as usize;
    if ys.is_empty() {
        return;
    }
    let xs = x0.max(0)..(x0 + m.w as i32).min(w as i32);
    if xs.is_empty() {
        return;
    }
    let rows = &mut img.px[ys.start * w * 4..ys.end * w * 4];
    rows.par_chunks_mut(w * 4).enumerate().for_each(|(ry, row)| {
        let my = (ys.start + ry) as i32 - y0;
        let mrow = &m.a[my as usize * m.w..(my as usize + 1) * m.w];
        for x in xs.clone() {
            let cov = mrow[(x - x0) as usize] * opacity;
            if cov <= 0.0 {
                continue;
            }
            let p = &mut row[x as usize * 4..x as usize * 4 + 4];
            let k = 1.0 - color[3] * cov;
            for c in 0..4 {
                p[c] = color[c] * cov + p[c] * k;
            }
        }
    });
}

/// Draw `text` centred on `pos` (layer pixels) at `px` pixels in white over a black box of
/// `box_alpha` (the Timecode and Clip Name effects).
pub fn burn_text(img: &mut Image, text: &str, family: &str, pos: Vec2, px: f32, box_alpha: f32) {
    burn_text_colored(img, text, family, pos, px, [1.0; 4], box_alpha);
}

/// The layout of burned-in text. Every digit takes the same room (that of the widest of the ten), so a running
/// timecode holds still: many fonts give "1" less room than "0", or pull "11" closer together, and a line centred on
/// its own width would then shift from one frame to the next. Text without digits is set as usual.
fn burn_layout(text: &str, family: &str, px: f32) -> Arc<Layout> {
    let para = ParagraphStyle { align: Align::Center, ..Default::default() };
    let mut st = TextStyle { family: family.into(), style: "Regular".into(), size: px, ..Default::default() };
    if !text.bytes().any(|b| b.is_ascii_digit()) {
        return layout(text, &st, &para);
    }
    st.kerning = false;
    // (a copy to move the glyphs in: the laid-out text itself is shared)
    let mut l = (*layout(text, &st, &para)).clone();
    let digits = layout("0123456789", &st, &para);
    if digits.glyphs.len() != 10 || l.lines.len() != 1 {
        return Arc::new(l);
    }
    // each glyph's room is the distance to the next one; the last one's ends where the line does
    let room = |xs: &[f32], k: usize, end: f32| xs.get(k + 1).copied().unwrap_or(end) - xs.get(k).copied().unwrap_or(end);
    let ten: Vec<f32> = digits.glyphs.iter().map(|g| g.x).collect();
    let slot = (0..ten.len()).map(|k| room(&ten, k, digits.bounds[2])).fold(0.0f32, f32::max);
    let mut order: Vec<usize> = (0..l.glyphs.len()).collect();
    order.sort_by(|&a, &b| l.glyphs.get(a).map_or(0.0, |g| g.x).total_cmp(&l.glyphs.get(b).map_or(0.0, |g| g.x)));
    let xs: Vec<f32> = order.iter().filter_map(|&i| l.glyphs.get(i).map(|g| g.x)).collect();
    let [x0, y0, x1, y1] = l.bounds;
    let mut at = xs.first().copied().unwrap_or(x0);
    for (k, &i) in order.iter().enumerate() {
        let own = room(&xs, k, x1);
        let Some(g) = l.glyphs.get_mut(i) else { continue };
        if text.as_bytes().get(g.cluster).is_some_and(u8::is_ascii_digit) {
            g.x = at + (slot - own) / 2.0;
            at += slot;
        } else {
            g.x = at;
            at += own;
        }
    }
    // the line stays centred where it was
    let shift = (x0 + x1) / 2.0 - (x0 + at) / 2.0;
    for g in &mut l.glyphs {
        g.x += shift;
    }
    l.bounds = [x0 + shift, y0, at + shift, y1];
    Arc::new(l)
}

/// The width and height `text` takes at `px` pixels in `family`, as [`burn_text_colored`] draws it (without its box's
/// padding); `None` for empty text or a size that cannot be drawn.
pub fn measure_text(text: &str, family: &str, px: f32) -> Option<(f32, f32)> {
    if text.is_empty() || !px.is_finite() || px <= 0.0 {
        return None;
    }
    let l = burn_layout(text, family, px);
    let vm = filmcraft_text::fonts::face(filmcraft_text::resolve(family, "Regular").face).metrics(px);
    let (w, h) = (l.bounds[2] - l.bounds[0], vm.cap_height + vm.descent * 0.6);
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// [`burn_text`] in a colour (sRGB, straight, 0..1 with alpha) over a black box of `box_alpha` (0 = no box).
pub fn burn_text_colored(img: &mut Image, text: &str, family: &str, pos: Vec2, px: f32, color: [f32; 4], box_alpha: f32) {
    if text.is_empty() || !pos.x.is_finite() || !pos.y.is_finite() || !px.is_finite() || px <= 0.0 {
        return;
    }
    let l = burn_layout(text, family, px);
    let vm = filmcraft_text::fonts::face(filmcraft_text::resolve(family, "Regular").face).metrics(px);
    // centre the cap height on pos
    let (bx, by) = (pos.x as f32, pos.y as f32 + vm.cap_height / 2.0);
    let pad = px * 0.25;
    let b = l.bounds;
    let boxp = filmcraft_text::Path::rect(bx + b[0] - pad, by - vm.cap_height - pad, bx + b[2] + pad, by + vm.descent * 0.6 + pad);
    if let Some(bb) = boxp.bounds() {
        let (x0, y0) = (bb.0.floor() as i32, bb.1.floor() as i32);
        if let Some((w, h)) = bounded_raster_size(bb.2 - x0 as f32, bb.3 - y0 as f32) {
            let m = filmcraft_text::raster::fill(&boxp, w, h, -x0 as f32, -y0 as f32);
            if box_alpha > 0.0 {
                paint_mask(img, &m, x0, y0, [0.0, 0.0, 0.0, 1.0], box_alpha);
            }
        }
    }
    let bounds = l.bounds;
    if bounded_raster_size(bounds[2] - bounds[0], bounds[3] - bounds[1]).is_none() {
        return;
    }
    let (m, x0, y0) = render::rasterize(&l, &render::at(bx, by.round()));
    paint_mask(img, &m, x0, y0, premul_linear(color), 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running timecode must not move: same width and same place for its separators on every frame, in a font whose
    /// digits differ in width.
    #[test]
    fn a_running_timecode_holds_still() {
        let frames = (0..1500u32).map(|n| format!("00:{:02}:{:02}:{:02}", n / 1440, (n / 24) % 60, n % 24));
        for family in [filmcraft_text::fonts::DEFAULT_FAMILY, "Arial", "Impact", "Georgia"] {
            let at_rest = |text: &str| {
                let l = burn_layout(text, family, 45.0);
                let colons: Vec<i64> = l.glyphs.iter().filter(|g| text.as_bytes().get(g.cluster) == Some(&b':')).map(|g| (g.x * 16.0).round() as i64).collect();
                (measure_text(text, family, 45.0).map(|(w, h)| ((w * 16.0).round() as i64, (h * 16.0).round() as i64)), colons)
            };
            let first = at_rest("00:00:00:00");
            for text in frames.clone() {
                assert_eq!(at_rest(&text), first, "{family}: {text} moved");
            }
        }
    }

    #[test]
    fn burn_in_raster_budget_rejects_huge_and_non_finite_bounds() {
        assert_eq!(bounded_raster_size(4096.0, 4096.0), Some((4096, 4096)));
        assert_eq!(bounded_raster_size(4097.0, 4096.0), None);
        assert_eq!(bounded_raster_size(f32::INFINITY, 1.0), None);
    }
}
