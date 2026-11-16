//! Skin Smooth: a skin softener. It picks out skin by colour (a sampled tone, a tolerance and a softness make a matte),
//! smooths inside that matte with an edge-preserving filter (a guided filter on the picture's luma, so the edges of eyes, lips,
//! hair and clothes stay sharp while blotches and pores flatten), then gives back some of what smoothing took away: fine
//! texture (Preserve Detail), a crisper surface (Sharpen Texture) and the finest grain of the footage (Restore Noise). Skin
//! Yellow/Pink and Skin Color Unify move the colour of the skin only.
//!
//! The method is the usual one for beauty retouching (colour matte + guided filter + detail bands), written from scratch here.
//! Colour maths runs on sRGB-encoded straight colour, as for the keyers; HDR values outside the matte are left untouched.

use super::*;

/// BT.601 luma and the two chroma differences (scaled to about ±0.5) of an sRGB-encoded colour.
#[inline]
fn ycc(c: [f32; 3]) -> [f32; 3] {
    let y = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    [y, (c[2] - y) * 0.564, (c[0] - y) * 0.713]
}

#[inline]
fn from_ycc(c: [f32; 3]) -> [f32; 3] {
    let r = c[0] + c[2] / 0.713;
    let b = c[0] + c[1] / 0.564;
    let g = (c[0] - 0.299 * r - 0.114 * b) / 0.587;
    [r, g, b]
}

fn transpose(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0; src.len()];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = src[y * w + x];
        }
    }
    out
}

/// Mean over a `(2r+1)` square window (the window shrinks at the edges), rows first and then columns.
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let rows = |data: &[f32], w: usize, h: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; w * h];
        if w == 0 || h == 0 {
            return out;
        }
        out.par_chunks_mut(w).zip(data.par_chunks(w)).for_each(|(o, row)| {
            let mut sums = Vec::with_capacity(row.len() + 1);
            let mut acc = 0.0f64;
            sums.push(0.0f64);
            for &v in row {
                acc += v as f64;
                sums.push(acc);
            }
            for (i, slot) in o.iter_mut().enumerate() {
                let lo = i.saturating_sub(r);
                let hi = (i + r).min(row.len() - 1);
                *slot = ((sums[hi + 1] - sums[lo]) / (hi - lo + 1) as f64) as f32;
            }
        });
        out
    };
    let a = rows(src, w, h);
    let t = transpose(&a, w, h);
    let b = rows(&t, h, w);
    transpose(&b, h, w)
}

/// Average `s × s` blocks: the plane at `1/s` size.
fn down(src: &[f32], w: usize, h: usize, s: usize) -> (Vec<f32>, usize, usize) {
    let (w2, h2) = (w.div_ceil(s), h.div_ceil(s));
    let mut out = vec![0.0f32; w2 * h2];
    out.par_chunks_mut(w2).enumerate().for_each(|(y2, row)| {
        for (x2, slot) in row.iter_mut().enumerate() {
            let (x0, y0) = (x2 * s, y2 * s);
            let (x1, y1) = ((x0 + s).min(w), (y0 + s).min(h));
            let mut acc = 0.0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    acc += src[y * w + x];
                }
            }
            *slot = acc / ((x1 - x0) * (y1 - y0)).max(1) as f32;
        }
    });
    (out, w2, h2)
}

/// Bilinear enlargement of a `w2 × h2` plane to `w × h`.
fn up(src: &[f32], w2: usize, h2: usize, w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let (sx, sy) = (w2 as f32 / w as f32, h2 as f32 / h as f32);
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (h2 - 1) as f32);
        let (y0, ty) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(h2 - 1);
        for (x, slot) in row.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (w2 - 1) as f32);
            let (x0, tx) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(w2 - 1);
            let top = src[y0 * w2 + x0] * (1.0 - tx) + src[y0 * w2 + x1] * tx;
            let bottom = src[y1 * w2 + x0] * (1.0 - tx) + src[y1 * w2 + x1] * tx;
            *slot = top * (1.0 - ty) + bottom * ty;
        }
    });
    out
}

/// Guided filter (He, Sun, Tang): each channel is smoothed as a local linear function of the guide, so flat areas blur and
/// edges present in the guide stay. Large radii run on a reduced copy (the fast variant) to keep the cost bounded.
fn guided(guide: &[f32], channels: [&[f32]; 3], w: usize, h: usize, r: usize, eps: f32) -> [Vec<f32>; 3] {
    let s = (r / 4).clamp(1, 8);
    let (gi, w2, h2) = if s > 1 { down(guide, w, h, s) } else { (guide.to_vec(), w, h) };
    let r2 = (r / s).max(1);
    let mean_i = box_mean(&gi, w2, h2, r2);
    let sq: Vec<f32> = gi.iter().map(|v| v * v).collect();
    let mean_ii = box_mean(&sq, w2, h2, r2);
    let var: Vec<f32> = mean_ii.iter().zip(&mean_i).map(|(ii, i)| (ii - i * i).max(0.0)).collect();
    let one = |ch: &[f32]| -> Vec<f32> {
        let p = if s > 1 { down(ch, w, h, s).0 } else { ch.to_vec() };
        let mean_p = box_mean(&p, w2, h2, r2);
        let ip: Vec<f32> = gi.iter().zip(&p).map(|(i, p)| i * p).collect();
        let mean_ip = box_mean(&ip, w2, h2, r2);
        let a: Vec<f32> = (0..p.len()).map(|k| (mean_ip[k] - mean_i[k] * mean_p[k]) / (var[k] + eps)).collect();
        let b: Vec<f32> = (0..p.len()).map(|k| mean_p[k] - a[k] * mean_i[k]).collect();
        let (mean_a, mean_b) = (box_mean(&a, w2, h2, r2), box_mean(&b, w2, h2, r2));
        let (fa, fb) = if s > 1 { (up(&mean_a, w2, h2, w, h), up(&mean_b, w2, h2, w, h)) } else { (mean_a, mean_b) };
        (0..w * h).map(|k| (fa[k] * guide[k] + fb[k]).clamp(0.0, 1.0)).collect()
    };
    [one(channels[0]), one(channels[1]), one(channels[2])]
}

/// Skin Smooth.
pub fn skin_smooth(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 2 || h < 2 || img.px.len() != w * h * 4 {
        return;
    }
    let output = chv(e, "output");
    let strength = (fv(e, "strength", cx) / 100.0).clamp(0.0, 1.0);
    let amount = (fv(e, "smooth", cx) / 100.0).clamp(0.0, 1.0);
    let size = (fv(e, "smooth_size", cx) / 100.0).clamp(0.0, 1.0);
    let detail = (fv(e, "preserve_detail", cx) / 100.0).clamp(0.0, 1.0);
    let texture = (fv(e, "sharpen_texture", cx) / 100.0).clamp(0.0, 1.0);
    let noise = (fv(e, "restore_noise", cx) / 100.0).clamp(0.0, 1.0);
    let yellow_pink = (fv(e, "yellow_pink", cx) / 100.0).clamp(-1.0, 1.0);
    let unify = (fv(e, "color_unify", cx) / 100.0).clamp(0.0, 1.0);
    let limit = bv(e, "auto_color");

    // straight sRGB colour of every pixel (and whether the pixel has any picture at all)
    let enc_px: Vec<[f32; 3]> = img
        .px
        .par_chunks(4)
        .map(|p| if p[3] > 1e-6 { enc([(p[0] / p[3]).clamp(0.0, 1.0), (p[1] / p[3]).clamp(0.0, 1.0), (p[2] / p[3]).clamp(0.0, 1.0)]) } else { [0.0; 3] })
        .collect();
    let alpha: Vec<f32> = img.px.par_chunks(4).map(|p| p[3]).collect();

    // ---- the skin matte: chroma distance from the sampled tone, softened, with the very dark and the blown-out left out
    let sample = cv(e, "skin_sample", cx);
    let [_, cb0, cr0] = ycc([sample[0].clamp(0.0, 1.0), sample[1].clamp(0.0, 1.0), sample[2].clamp(0.0, 1.0)]);
    let tolerance = (fv(e, "tolerance", cx) / 100.0).clamp(0.0, 1.0);
    let offset = (fv(e, "offset", cx) / 100.0).clamp(-1.0, 1.0);
    let softness = (fv(e, "softness", cx) / 100.0).clamp(0.0, 1.0);
    let outer = (0.01 + 0.22 * (tolerance + 0.5 * offset).clamp(0.0, 1.2)).max(0.004);
    let inner = outer * (1.0 - 0.9 * softness);
    let mut matte: Vec<f32> = enc_px
        .par_iter()
        .zip(alpha.par_iter())
        .map(|(c, a)| {
            if *a <= 1e-6 {
                return 0.0;
            }
            let [y, cb, cr] = ycc(*c);
            let gate = smoothstep(0.03, 0.12, y) * (1.0 - smoothstep(0.93, 1.0, y));
            (1.0 - smoothstep(inner, outer, (cb - cb0).hypot(cr - cr0))) * gate
        })
        .collect();
    let blur = fv(e, "matte_blur", cx) / 100.0 * 0.006 * h as f32;
    if blur > 0.3 {
        matte = blur_plane(&matte, w, h, blur);
    }
    let any = matte.iter().any(|m| *m > 0.002);

    // ---- the debugging views
    if output != 0 {
        if output == 1 {
            img.px.par_chunks_mut(4).zip(matte.par_iter()).for_each(|(p, m)| {
                let a = p[3];
                let g = dec([*m; 3])[0] * a;
                p[0] = g;
                p[1] = g;
                p[2] = g;
            });
        } else {
            img.px.par_chunks_mut(4).zip(matte.par_iter().zip(enc_px.par_iter())).for_each(|(p, (m, c))| {
                let a = p[3];
                if a <= 1e-6 {
                    return;
                }
                let o = dec(lerp3(*c, [1.0, 0.25, 0.65], 0.6 * m));
                p[0] = o[0] * a;
                p[1] = o[1] * a;
                p[2] = o[2] * a;
            });
        }
        return;
    }
    if !any || strength <= 0.0 {
        return;
    }

    // ---- smoothing: guided filter on the luma
    let ys: Vec<f32> = enc_px.par_iter().map(|c| ycc(*c)[0]).collect();
    let planes: [Vec<f32>; 3] = [0, 1, 2].map(|k| enc_px.iter().map(|c| c[k]).collect());
    let radius = (((0.002 + 0.016 * size) * h as f32).round() as usize).max(1);
    let eps = (0.01 + 0.15 * amount).powi(2);
    let smooth = guided(&ys, [&planes[0], &planes[1], &planes[2]], w, h, radius, eps);
    // how much of the filtered picture is used: none at 0, all from 50 up (the filter itself gets stronger above that)
    let mix = (amount * 2.0).min(1.0);

    // luma bands of the original: the finest grain, and the pores and fine lines above it
    let fine_sigma = 0.9f32.max(0.7 * cx.px_scale);
    let band_sigma = (radius as f32 / 3.0).max(fine_sigma * 2.0);
    let fine = blur_plane(&ys, w, h, fine_sigma);
    let coarse = blur_plane(&ys, w, h, band_sigma);

    let mut out: Vec<[f32; 3]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let o = enc_px[i];
            let mut c = [o[0] + (smooth[0][i] - o[0]) * mix, o[1] + (smooth[1][i] - o[1]) * mix, o[2] + (smooth[2][i] - o[2]) * mix];
            // Preserve Detail gives back the band between the grain and the blotches, Restore Noise the grain itself
            let add = (fine[i] - coarse[i]) * detail * 0.9 + (ys[i] - fine[i]) * noise;
            for v in c.iter_mut() {
                *v += add * mix;
            }
            c
        })
        .collect();

    // Sharpen Texture: an unsharp mask of the result's luma
    if texture > 0.0 {
        let yo: Vec<f32> = out.par_iter().map(|c| ycc(*c)[0]).collect();
        let soft = blur_plane(&yo, w, h, (radius as f32 / 6.0).max(1.0));
        out.par_iter_mut().zip(yo.par_iter().zip(soft.par_iter())).for_each(|(c, (y, s))| {
            let add = (y - s) * texture * 1.2;
            for v in c.iter_mut() {
                *v += add;
            }
        });
    }

    // ---- skin colour: Yellow/Pink along the axis across the skin's own hue, Unify towards the sampled tone
    if yellow_pink != 0.0 || unify > 0.0 {
        let n = cb0.hypot(cr0);
        let pink = if n > 1e-3 { [cr0 / n, -cb0 / n] } else { [0.8, 0.6] };
        out.par_iter_mut().for_each(|c| {
            let [y, cb, cr] = ycc(*c);
            let mut d = [(cb0 - cb) * unify * 0.85 + pink[0] * yellow_pink * 0.05, (cr0 - cr) * unify * 0.85 + pink[1] * yellow_pink * 0.05];
            let len = d[0].hypot(d[1]);
            // Automatic Color Correct: the colour never moves more than a modest step, whatever the settings
            if limit && len > 0.04 {
                d = [d[0] / len * 0.04, d[1] / len * 0.04];
            }
            *c = from_ycc([y, cb + d[0], cr + d[1]]);
        });
    }

    // ---- put it back where the matte says (HDR outside the matte stays as it was)
    img.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
        let k = (matte[i] * strength).clamp(0.0, 1.0);
        let a = p[3];
        if k <= 1e-4 || a <= 1e-6 {
            return;
        }
        let o = enc_px[i];
        let c = [
            (o[0] + (out[i][0].clamp(0.0, 1.0) - o[0]) * k).clamp(0.0, 1.0),
            (o[1] + (out[i][1].clamp(0.0, 1.0) - o[1]) * k).clamp(0.0, 1.0),
            (o[2] + (out[i][2].clamp(0.0, 1.0) - o[2]) * k).clamp(0.0, 1.0),
        ];
        let l = dec(c);
        p[0] = l[0] * a;
        p[1] = l[1] * a;
        p[2] = l[2] * a;
    });
}
