//! Skin Smooth: a skin softener. It picks out skin by colour (a sampled tone, a tolerance and a softness make a matte),
//! smooths inside that matte with an edge-preserving filter (a guided filter on the picture's luma, so the edges of eyes, lips,
//! hair and clothes stay sharp while blotches and pores flatten), then gives back some of what smoothing took away: fine
//! texture (Preserve Detail), a crisper surface (Sharpen Texture) and the finest grain of the footage (Restore Noise). Skin
//! Yellow/Pink and Skin Color Unify move the colour of the skin only.
//!
//! The method is the usual one for beauty retouching (colour matte + guided filter + detail bands), written from scratch here.
//! Colour maths runs on sRGB-encoded straight colour, as for the keyers; HDR values outside the matte are left untouched.
//!
//! This is the CPU reference of [`filmcraft_render::gpufx::FxOp::SkinSmooth`]: the GPU (`OP_SKIN_*` in `fx.wgsl`) runs the same
//! passes, so every blur here is a box mean over a window that shrinks at the frame's edge (the shader's `OP_SKIN_BOX`), and the
//! per-pixel formulas are written the way the shader writes them.

use super::*;

/// An evaluated Skin Smooth.
#[derive(Clone, Debug, PartialEq)]
pub struct Skin {
    /// 0 = the result, 1 = Show Selection, 2 = Show Skin Overlay.
    pub output: u32,
    pub strength: f32,
    /// The share of the filtered picture used (0 at Skin Smooth 0, 1 from 50 up).
    pub mix: f32,
    /// The guided filter's regularisation and its box radius.
    pub eps: f32,
    pub radius: u32,
    /// Box radius that softens the matte, and the one of Sharpen Texture's blur (0 = none).
    pub matte_r: u32,
    pub tex_r: u32,
    pub detail: f32,
    pub texture: f32,
    pub noise: f32,
    pub yellow_pink: f32,
    pub unify: f32,
    pub limit: bool,
    /// The sampled skin tone's chroma, the matte's inner and outer chroma distance, and the Yellow/Pink axis.
    pub cb0: f32,
    pub cr0: f32,
    pub inner: f32,
    pub outer: f32,
    pub pink: [f32; 2],
}

impl Skin {
    /// Read the parameters of a Skin Smooth effect for a `w`×`h` working image.
    pub fn eval(e: &EffectInstance, cx: &FxCtx, h: usize) -> Skin {
        let g = |id: &str| (fv(e, id, cx) / 100.0).clamp(0.0, 1.0);
        let amount = g("smooth");
        let size = g("smooth_size");
        let sample = cv(e, "skin_sample", cx);
        let [_, cb0, cr0] = ycc([sample[0].clamp(0.0, 1.0), sample[1].clamp(0.0, 1.0), sample[2].clamp(0.0, 1.0)]);
        let tolerance = g("tolerance");
        let offset = (fv(e, "offset", cx) / 100.0).clamp(-1.0, 1.0);
        let softness = g("softness");
        let outer = (0.01 + 0.22 * (tolerance + 0.5 * offset).clamp(0.0, 1.2)).max(0.004);
        let radius = (((0.002 + 0.016 * size) * h as f32).round() as u32).clamp(1, 64);
        let n = cb0.hypot(cr0);
        Skin {
            output: chv(e, "output").min(2),
            strength: g("strength"),
            mix: (amount * 2.0).min(1.0),
            eps: (0.01 + 0.15 * amount).powi(2),
            radius,
            matte_r: ((g("matte_blur") * 0.009 * h as f32).round() as u32).min(64),
            tex_r: (radius / 4).clamp(1, 16),
            detail: g("preserve_detail"),
            texture: g("sharpen_texture"),
            noise: g("restore_noise"),
            yellow_pink: (fv(e, "yellow_pink", cx) / 100.0).clamp(-1.0, 1.0),
            unify: g("color_unify"),
            limit: bv(e, "auto_color"),
            cb0,
            cr0,
            inner: outer * (1.0 - 0.9 * softness),
            outer,
            pink: if n > 1e-3 { [cr0 / n, -cb0 / n] } else { [0.8, 0.6] },
        }
    }

    /// Whether the GPU can run it (finite numbers, a radius its box pass handles).
    pub fn gpu_ok(&self) -> bool {
        [self.strength, self.mix, self.eps, self.detail, self.texture, self.noise, self.yellow_pink, self.unify, self.cb0, self.cr0, self.inner, self.outer]
            .iter()
            .all(|v| v.is_finite())
            && self.pink.iter().all(|v| v.is_finite())
            && (1..=64).contains(&self.radius)
            && self.matte_r <= 64
    }
}

/// BT.601 luma and the two chroma differences (scaled to about ±0.5) of an sRGB-encoded colour.
#[inline]
pub fn ycc(c: [f32; 3]) -> [f32; 3] {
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
pub(crate) fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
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

/// The skin matte of one pixel from its encoded colour (0 outside the sampled tones, and for the very dark and the blown out).
#[inline]
fn matte_of(e: [f32; 3], p: &Skin) -> f32 {
    let [y, cb, cr] = ycc(e);
    let gate = smoothstep(0.03, 0.12, y) * (1.0 - smoothstep(0.93, 1.0, y));
    (1.0 - smoothstep(p.inner, p.outer, ((cb - p.cb0) * (cb - p.cb0) + (cr - p.cr0) * (cr - p.cr0)).sqrt())) * gate
}

/// Skin Smooth on `img`.
pub fn skin_smooth_apply(img: &mut Image, p: &Skin) {
    let (w, h) = (img.w, img.h);
    if w < 2 || h < 2 || img.px.len() != w * h * 4 {
        return;
    }
    let n = w * h;
    // straight sRGB colour of every pixel; pixels without picture count as zeros (and are left alone at the end)
    let enc_px: Vec<[f32; 3]> = img
        .px
        .par_chunks(4)
        .map(|q| if q[3] > 1e-6 { enc([(q[0] / q[3]).clamp(0.0, 1.0), (q[1] / q[3]).clamp(0.0, 1.0), (q[2] / q[3]).clamp(0.0, 1.0)]) } else { [0.0; 3] })
        .collect();
    let alpha: Vec<f32> = img.px.par_chunks(4).map(|q| q[3]).collect();

    // ---- the matte
    let mut matte: Vec<f32> = enc_px.par_iter().zip(alpha.par_iter()).map(|(c, a)| if *a > 1e-6 { matte_of(*c, p) } else { 0.0 }).collect();
    if p.matte_r > 0 {
        matte = box_mean(&matte, w, h, p.matte_r as usize);
    }

    // ---- the debugging views
    if p.output != 0 {
        img.px.par_chunks_mut(4).zip(matte.par_iter().zip(enc_px.par_iter())).for_each(|(q, (m, c))| {
            let a = q[3];
            if a <= 1e-6 {
                return;
            }
            let m = m.clamp(0.0, 1.0);
            let o = if p.output == 1 { dec([m; 3]) } else { dec(lerp3(*c, [1.0, 0.25, 0.65], 0.6 * m)) };
            q[0] = o[0] * a;
            q[1] = o[1] * a;
            q[2] = o[2] * a;
        });
        return;
    }
    if p.strength <= 0.0 {
        return;
    }

    // ---- the guided filter: smooth every channel as a local linear function of the luma
    let ys: Vec<f32> = enc_px.par_iter().map(|c| ycc(*c)[0]).collect();
    let plane = |f: &(dyn Fn(usize) -> f32 + Sync)| -> Vec<f32> { (0..n).into_par_iter().map(f).collect() };
    let r = p.radius as usize;
    let mean_i = box_mean(&ys, w, h, r);
    let mean_ii = box_mean(&plane(&|i| ys[i] * ys[i]), w, h, r);
    let mut mean_a: Vec<Vec<f32>> = Vec::with_capacity(3);
    let mut mean_b: Vec<Vec<f32>> = Vec::with_capacity(3);
    for k in 0..3 {
        let mean_p = box_mean(&plane(&|i| enc_px[i][k]), w, h, r);
        let mean_ip = box_mean(&plane(&|i| ys[i] * enc_px[i][k]), w, h, r);
        let a = plane(&|i| (mean_ip[i] - mean_i[i] * mean_p[i]) / ((mean_ii[i] - mean_i[i] * mean_i[i]).max(0.0) + p.eps));
        let b = plane(&|i| mean_p[i] - a[i] * mean_i[i]);
        mean_a.push(box_mean(&a, w, h, r));
        mean_b.push(box_mean(&b, w, h, r));
    }
    // the picture's luma at the filter's own scale, smoothed once more (the coarse band of Preserve Detail)
    let coarse = box_mean(&mean_i, w, h, r);
    // the finest scale: a 3×3 mean of the luma (the grain, and the band above it)
    let fine = box_mean(&ys, w, h, 1);

    let out: Vec<[f32; 3]> = (0..n)
        .into_par_iter()
        .map(|i| {
            // no picture, no result (the shader leaves such pixels at zero too, which the Sharpen Texture mean sees)
            if alpha[i] <= 1e-6 {
                return [0.0; 3];
            }
            let o = enc_px[i];
            let y = ys[i];
            let q = [
                (mean_a[0][i] * y + mean_b[0][i]).clamp(0.0, 1.0),
                (mean_a[1][i] * y + mean_b[1][i]).clamp(0.0, 1.0),
                (mean_a[2][i] * y + mean_b[2][i]).clamp(0.0, 1.0),
            ];
            let add = ((fine[i] - coarse[i]) * p.detail * 0.9 + (y - fine[i]) * p.noise) * p.mix;
            [o[0] + (q[0] - o[0]) * p.mix + add, o[1] + (q[1] - o[1]) * p.mix + add, o[2] + (q[2] - o[2]) * p.mix + add]
        })
        .collect();

    // Sharpen Texture: the result against its own box mean
    let soft: Vec<[f32; 3]> = if p.texture > 0.0 {
        let tr = p.tex_r as usize;
        let ch = |k: usize| box_mean(&plane(&|i| out[i][k]), w, h, tr);
        let (a, b, c) = (ch(0), ch(1), ch(2));
        (0..n).map(|i| [a[i], b[i], c[i]]).collect()
    } else {
        Vec::new()
    };

    // ---- skin colour, then back where the matte says (HDR outside the matte stays as it was)
    img.px.par_chunks_mut(4).enumerate().for_each(|(i, q)| {
        let a = q[3];
        let m = matte[i].clamp(0.0, 1.0);
        let k = (m * p.strength).clamp(0.0, 1.0);
        if a <= 1e-6 || k <= 1e-4 {
            return;
        }
        let mut r = out[i];
        if p.texture > 0.0 {
            let s = soft[i];
            let add = (ycc(r)[0] - ycc(s)[0]) * p.texture * 1.2;
            r = [r[0] + add, r[1] + add, r[2] + add];
        }
        if p.yellow_pink != 0.0 || p.unify > 0.0 {
            let [y, cb, cr] = ycc(r);
            let mut d = [(p.cb0 - cb) * p.unify * 0.85 + p.pink[0] * p.yellow_pink * 0.05, (p.cr0 - cr) * p.unify * 0.85 + p.pink[1] * p.yellow_pink * 0.05];
            let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
            // Automatic Color Correct: the colour never moves more than a modest step, whatever the settings
            if p.limit && len > 0.04 {
                d = [d[0] / len * 0.04, d[1] / len * 0.04];
            }
            r = from_ycc([y, cb + d[0], cr + d[1]]);
        }
        let o = enc_px[i];
        let c = [
            (o[0] + (r[0].clamp(0.0, 1.0) - o[0]) * k).clamp(0.0, 1.0),
            (o[1] + (r[1].clamp(0.0, 1.0) - o[1]) * k).clamp(0.0, 1.0),
            (o[2] + (r[2].clamp(0.0, 1.0) - o[2]) * k).clamp(0.0, 1.0),
        ];
        let l = dec(c);
        q[0] = l[0] * a;
        q[1] = l[1] * a;
        q[2] = l[2] * a;
    });
}
