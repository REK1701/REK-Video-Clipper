//! The GPU effect stage: standard effects of a plan layer ([`LayerFx`]) run in WGSL (`fx.wgsl`).
//!
//! A layer with effects is first drawn from its source (YUV planes or RGBA, through the
//! compositor's own `fs` shader, so decoding is the same as for a plain layer) into a working
//! texture of the size the CPU decodes it at; each [`FxOp`] then runs as compute passes that
//! ping-pong between two working textures (three for Unsharp Mask, which keeps the original);
//! the last one is drawn into the accumulator with the layer's matrix, opacity and blend mode
//! like any RGBA layer. Working textures are `Rgba32Float` (the CPU reference's precision) and
//! pooled per size; layers without effects never touch any of this.
//!
//! Box blurs (Gaussian Blur, Camera Blur, the blur inside Unsharp / Sharpen) run per pixel for
//! radii up to [`BOX_PER_PIXEL_MAX`] and as a running sum per row / column above, so a huge
//! radius costs O(1) per pixel like on the CPU (radii are capped by `gaussian_boxes`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use filmcraft_color::Lut;
use filmcraft_render::effects::CURVE_N;
use filmcraft_render::gpufx::FxOp;
use filmcraft_render::plan::LayerFx;

/// Working texture format.
pub(crate) const FX_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Box radii up to this many pixels are summed per output pixel; larger ones as a running sum.
pub const BOX_PER_PIXEL_MAX: u32 = 32;

const OP_BRIGHTNESS_CONTRAST: u32 = 1;
const OP_PROC_AMP: u32 = 2;
const OP_TINT: u32 = 3;
const OP_BLACK_WHITE: u32 = 4;
const OP_COLOR_BALANCE: u32 = 5;
const OP_LEAVE_COLOR: u32 = 6;
const OP_CHANGE_TO_COLOR: u32 = 7;
const OP_COLOR_PASS: u32 = 8;
const OP_GAMMA: u32 = 9;
const OP_LEVELS: u32 = 10;
const OP_EXTRACT: u32 = 11;
const OP_INVERT: u32 = 12;
const OP_INVERT_ALPHA: u32 = 13;
const OP_POSTERIZE: u32 = 14;
const OP_ASC_CDL: u32 = 15;
const OP_CHANNEL_MIX: u32 = 16;
const OP_COLOR_REPLACE: u32 = 17;
const OP_ALPHA_ADJUST: u32 = 18;
const OP_VIGNETTE: u32 = 19;
const OP_BOX: u32 = 20;
const OP_DIRECTIONAL: u32 = 22;
const OP_UNSHARP: u32 = 23;
const OP_CROP: u32 = 24;
const OP_RESAMPLE: u32 = 25;
const OP_HFLIP: u32 = 26;
const OP_VFLIP: u32 = 27;
const OP_MIRROR: u32 = 28;
const OP_OFFSET: u32 = 29;
const OP_VIDEO_LIMITER: u32 = 30;
const OP_LUMETRI: u32 = 31;
const OP_BOKEH_DOWN: u32 = 32;
const OP_BOKEH_BOOST: u32 = 33;
const OP_BOKEH: u32 = 34;
const OP_BOKEH_UP: u32 = 35;
const OP_THREE_WAY: u32 = 36;
const OP_GRAIN: u32 = 37;
const OP_SKIN_PREP_A: u32 = 38;
const OP_SKIN_PREP_B: u32 = 39;
const OP_SKIN_COEF: u32 = 40;
const OP_SKIN_BOX: u32 = 42;
const OP_SKIN_MATTE: u32 = 43;
const OP_SKIN_COMPOSE: u32 = 44;
const OP_SKIN_FINAL: u32 = 45;
const OP_LUMETRI_ADV: u32 = 46;
const OP_HSL_KEY: u32 = 47;
const OP_HSL_APPLY: u32 = 48;

type Target = (wgpu::Texture, wgpu::TextureView);

pub(crate) struct FxStage {
    px: wgpu::ComputePipeline,
    run: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    /// Draws a layer's source into a working texture (`composite.wgsl` `fs`, no blending).
    source: wgpu::RenderPipeline,
    pool: HashMap<(u32, u32), Vec<Target>>,
    /// The 3D LUT textures made so far (a LUT used by several layers and frames is uploaded once): the LUT is kept with its
    /// texture so a later LUT cannot take its address.
    luts: Vec<(Arc<Lut>, wgpu::TextureView)>,
    used: HashSet<(u32, u32)>,
    /// Nesting of [`hold`](Self::hold): while above 0, `begin_frame` / `end_frame` keep the pooled textures.
    held: u32,
}

/// One compute pass of a job.
struct Dispatch {
    run: bool,
    bg: wgpu::BindGroup,
    groups: (u32, u32),
}

/// The recorded work of one layer's effects (bind groups made; recorded into the frame's encoder
/// right before the layer is drawn, so layers can share pooled textures).
pub(crate) struct FxJob {
    source_bg: wgpu::BindGroup,
    source_target: wgpu::TextureView,
    dispatches: Vec<Dispatch>,
    /// The texture holding the result.
    pub(crate) result: wgpu::TextureView,
    pub(crate) result_texture: wgpu::Texture,
}

/// One pass before texture routing: entry point, op code, integer and float parameters.
struct Step {
    run: bool,
    code: u32,
    i1: [u32; 4],
    p: [f32; 32],
    /// Unsharp combine: reads the blurred image and the original.
    combine: bool,
    /// A blur pass of Unsharp Mask (the original stays untouched until the combine).
    unsharp_blur: bool,
    /// Bokeh Blur's gather: its kernel (`filmcraft_render::vfx::bokeh_kernel`), read as the aux
    /// texture.
    kernel: Vec<(i32, i32, f32)>,
    /// A Color Grading's curve tables ([`CURVE_ROWS`] rows of [`CURVE_N`] entries), read as the aux texture.
    table: Vec<f32>,
    /// A 3D LUT ([`lut_texture`]), read as the aux2 texture.
    lut: Option<Arc<Lut>>,
    /// Explicit texture routing (Skin Smooth); `None`: the ping-pong of the other passes.
    route: Option<Route>,
}

/// Rows of a Color Grading's curve table: Luma, Red, Green, Blue, then Hue vs Sat, Hue vs Hue, Hue vs Luma, Luma vs Sat, Sat vs Sat.
const CURVE_ROWS: usize = 9;

/// A 3D LUT as the shader reads it: nodes per side, slabs per row of the texture, and the input domain.
struct LutGeom {
    size: u32,
    cols: u32,
    dmin: [f32; 3],
    dmax: [f32; 3],
}

/// Slabs (blue planes) per row of a `size`-node LUT texture: the texture stays 4096 texels wide at most.
fn lut_cols(size: usize) -> usize {
    (4096 / size.max(1)).clamp(1, size.max(1))
}

fn lut_geom(lut: &Lut) -> Option<LutGeom> {
    let c = lut.cube.as_ref()?;
    Some(LutGeom { size: c.size as u32, cols: lut_cols(c.size) as u32, dmin: c.domain_min, dmax: c.domain_max })
}

/// The LUT's nodes as an `Rgba32Float` texture: node (r, g, b) at x = r + (b % cols) · size, y = g + (b / cols) · size.
fn lut_texture(device: &wgpu::Device, queue: &wgpu::Queue, lut: &Lut) -> Option<wgpu::TextureView> {
    let c = lut.cube.as_ref()?;
    let n = c.size;
    let cols = lut_cols(n);
    let (w, h) = (n * cols, n * n.div_ceil(cols));
    if c.data.len() != n * n * n || w > device.limits().max_texture_dimension_2d as usize || h > device.limits().max_texture_dimension_2d as usize {
        return None;
    }
    let mut texels = vec![0f32; w * h * 4];
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let (x, y) = (r + (b % cols) * n, g + (b / cols) * n);
                let v = c.data.get(r + g * n + b * n * n)?;
                texels.get_mut((y * w + x) * 4..(y * w + x) * 4 + 3)?.copy_from_slice(v);
            }
        }
    }
    Some(rgba32f_texture(device, queue, "filmcraft-fx-lut", w as u32, h as u32, &texels))
}

/// An `Rgba32Float` texture of `w`×`h` texels (4 floats each).
fn rgba32f_texture(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, w: u32, h: u32, texels: &[f32]) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = texels.iter().flat_map(|v| v.to_le_bytes()).collect();
    queue.write_texture(t.as_image_copy(), &bytes, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 16), rows_per_image: Some(h) }, size);
    t.create_view(&Default::default())
}

/// The curve tables as a texture of [`CURVE_N`]×[`CURVE_ROWS`] texels (the value in the red channel).
fn curve_texture(device: &wgpu::Device, queue: &wgpu::Queue, table: &[f32]) -> wgpu::TextureView {
    let mut texels = vec![0f32; CURVE_N * CURVE_ROWS * 4];
    for (t, v) in texels.as_chunks_mut::<4>().0.iter_mut().zip(table) {
        t[0] = *v;
    }
    rgba32f_texture(device, queue, "filmcraft-fx-curves", CURVE_N as u32, CURVE_ROWS as u32, &texels)
}

/// Where a routed pass reads and writes: slots of the op, slot 0 being the image the op starts from and the others scratch
/// textures (mapped to pool textures by [`FxStage::job`]).
#[derive(Clone, Copy)]
struct Route {
    /// The textures bound as `src`, `aux`, `aux2`, `aux3`.
    ins: [usize; 4],
    dst: usize,
    /// The first pass of its op: the slots are mapped here.
    first: bool,
    /// The last pass: this slot holds the op's result.
    result: Option<usize>,
}

fn step(code: u32, i1: [u32; 4], p: &[f32]) -> Step {
    let mut q = [0.0; 32];
    for (d, s) in q.iter_mut().zip(p) {
        *d = *s;
    }
    Step { run: false, code, i1, p: q, combine: false, unsharp_blur: false, kernel: Vec::new(), table: Vec::new(), lut: None, route: None }
}

/// A pass of Skin Smooth: `ins` are the slots read (`src`, `aux`, `aux2`, `aux3`), `dst` the slot written.
fn routed(code: u32, i1: [u32; 4], p: &[f32], ins: [usize; 4], dst: usize) -> Step {
    let mut s = step(code, i1, p);
    s.route = Some(Route { ins, dst, first: false, result: None });
    s
}

/// The passes of Skin Smooth (`filmcraft_render::vfx::retouch::skin_smooth_apply` pass by pass). Slots: 0 the picture, 1 and 2 the
/// guided filter's sums (then scratch), 3 and 4 its coefficients, 5 the matte.
fn skin_steps(sk: &filmcraft_render::vfx::retouch::Skin) -> Vec<Step> {
    let mut v: Vec<Step> = Vec::new();
    let boxed = |v: &mut Vec<Step>, r: u32, from: usize, tmp: usize, to: usize| {
        v.push(routed(OP_SKIN_BOX, [r, 0, 0, 0], &[], [from, 0, 0, 0], tmp));
        v.push(routed(OP_SKIN_BOX, [r, 1, 0, 0], &[], [tmp, 0, 0, 0], to));
    };
    let matte_p = [sk.cb0, sk.cr0, sk.inner, sk.outer];
    let final_p = [sk.strength, sk.texture, sk.yellow_pink, sk.unify, sk.cb0, sk.cr0, sk.pink[0], sk.pink[1]];
    let final_i = [sk.output, sk.limit as u32, 0, 0];
    let result = if sk.output != 0 {
        v.push(routed(OP_SKIN_MATTE, [0; 4], &matte_p, [0; 4], 1));
        let mut m = 1;
        if sk.matte_r > 0 {
            boxed(&mut v, sk.matte_r, 1, 2, 3);
            m = 3;
        }
        v.push(routed(OP_SKIN_FINAL, final_i, &final_p, [0, 0, 0, m], 2));
        2
    } else {
        let r = sk.radius;
        v.push(routed(OP_SKIN_PREP_A, [0; 4], &[], [0; 4], 1));
        v.push(routed(OP_SKIN_PREP_B, [0; 4], &[], [0; 4], 2));
        boxed(&mut v, r, 1, 3, 1);
        boxed(&mut v, r, 2, 3, 2);
        v.push(routed(OP_SKIN_COEF, [0; 4], &[sk.eps], [1, 2, 0, 0], 3));
        v.push(routed(OP_SKIN_COEF, [1, 0, 0, 0], &[sk.eps], [1, 2, 0, 0], 4));
        boxed(&mut v, r, 3, 2, 3);
        boxed(&mut v, r, 4, 2, 4);
        v.push(routed(OP_SKIN_MATTE, [0; 4], &matte_p, [0; 4], 5));
        let mut m = 5;
        if sk.matte_r > 0 {
            boxed(&mut v, sk.matte_r, 5, 2, 1);
            m = 1;
        }
        v.push(routed(OP_SKIN_COMPOSE, [0; 4], &[sk.mix, sk.detail, sk.noise], [0, 3, 4, 0], 2));
        let mut soft = 2;
        if sk.texture > 0.0 {
            boxed(&mut v, sk.tex_r, 2, 3, 4);
            soft = 4;
        }
        v.push(routed(OP_SKIN_FINAL, final_i, &final_p, [0, 2, soft, m], 3));
        3
    };
    if let Some(Route { first, .. }) = v.first_mut().and_then(|s| s.route.as_mut()) {
        *first = true;
    }
    if let Some(r) = v.last_mut().and_then(|s| s.route.as_mut()) {
        r.result = Some(result);
    }
    v
}

/// Texels a row of a kernel texture holds.
const KERNEL_ROW: usize = 64;

/// Bokeh Blur's kernel as a texture: entry `k` at (`k` % [`KERNEL_ROW`], `k` / [`KERNEL_ROW`]),
/// (dx, dy, weight, 0). At most 2500 entries: 40 rows.
fn kernel_texture(device: &wgpu::Device, queue: &wgpu::Queue, kernel: &[(i32, i32, f32)]) -> wgpu::TextureView {
    let rows = kernel.len().div_ceil(KERNEL_ROW).max(1);
    let mut texels = vec![0f32; rows * KERNEL_ROW * 4];
    for (t, &(dx, dy, wt)) in texels.as_chunks_mut::<4>().0.iter_mut().zip(kernel) {
        *t = [dx as f32, dy as f32, wt, 0.0];
    }
    let size = wgpu::Extent3d { width: KERNEL_ROW as u32, height: rows as u32, depth_or_array_layers: 1 };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("filmcraft-fx-kernel"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = texels.iter().flat_map(|v| v.to_le_bytes()).collect();
    queue.write_texture(
        t.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((KERNEL_ROW * 16) as u32), rows_per_image: Some(rows as u32) },
        size,
    );
    t.create_view(&Default::default())
}

/// Box passes along x (vertical = false) or y for the radii (radius 0 is a no-op on the CPU).
fn boxes(radii: &[u32], vertical: bool, repeat: bool, out: &mut Vec<Step>) {
    for &r in radii.iter().filter(|r| **r > 0) {
        let mut s = step(OP_BOX, [r, repeat as u32, vertical as u32, 0], &[]);
        s.run = r > BOX_PER_PIXEL_MAX;
        out.push(s);
    }
}

/// The passes of an op on a `w`×`h` working image (empty: no-op). Unsharp's blur passes come
/// first, then the combine.
fn steps(op: &FxOp, w: u32, h: u32) -> Vec<Step> {
    let mut out = Vec::new();
    match op {
        FxOp::BrightnessContrast { br, co } => out.push(step(OP_BRIGHTNESS_CONTRAST, [0; 4], &[*br, *co])),
        FxOp::ProcAmp { br, co, hue, sat } => out.push(step(OP_PROC_AMP, [0; 4], &[*br, *co, *hue, *sat])),
        FxOp::Tint { black, white, amount } => {
            out.push(step(OP_TINT, [0; 4], &[black[0], black[1], black[2], *amount, white[0], white[1], white[2]]));
        }
        FxOp::BlackWhite => out.push(step(OP_BLACK_WHITE, [0; 4], &[])),
        FxOp::ColorBalance { sh, md, hi, preserve } => {
            out.push(step(OP_COLOR_BALANCE, [*preserve as u32, 0, 0, 0], &[sh[0], sh[1], sh[2], 0.0, md[0], md[1], md[2], 0.0, hi[0], hi[1], hi[2]]))
        }
        FxOp::ThreeWay { sh, md, hi, range, sat } => out.push(step(
            OP_THREE_WAY,
            [op.is_identity_three_way() as u32, 0, 0, 0],
            &[sh[0], sh[1], sh[2], sh[3], md[0], md[1], md[2], md[3], hi[0], hi[1], hi[2], hi[3], range[0], range[1], range[2], range[3], *sat],
        )),
        FxOp::LeaveColor { amount, key_hue, tol, soft } => out.push(step(OP_LEAVE_COLOR, [0; 4], &[*amount, *key_hue, *tol, *soft])),
        FxOp::ChangeToColor { from_hue, to_hue, tol, soft } => out.push(step(OP_CHANGE_TO_COLOR, [0; 4], &[*from_hue, *to_hue, *tol, *soft])),
        FxOp::ColorPass { key, sim, reverse } => out.push(step(OP_COLOR_PASS, [*reverse as u32, 0, 0, 0], &[key[0], key[1], key[2], *sim])),
        FxOp::Gamma { g } => out.push(step(OP_GAMMA, [0; 4], &[*g])),
        FxOp::Levels { ib, iw, ob, ow, g } => out.push(step(OP_LEVELS, [0; 4], &[*ib, *iw, *ob, *ow, *g])),
        FxOp::Extract { lo, hi, soft, invert } => out.push(step(OP_EXTRACT, [*invert as u32, 0, 0, 0], &[*lo, *hi, *soft])),
        FxOp::Invert { channel: 4, blend } => out.push(step(OP_INVERT_ALPHA, [0; 4], &[*blend])),
        FxOp::Invert { channel, blend } => out.push(step(OP_INVERT, [*channel, 0, 0, 0], &[*blend])),
        FxOp::Posterize { n } => out.push(step(OP_POSTERIZE, [0; 4], &[*n])),
        FxOp::Gaussian { rx, ry, repeat } => {
            boxes(rx, false, *repeat, &mut out);
            boxes(ry, true, *repeat, &mut out);
        }
        FxOp::DirectionalBlur { dx, dy, steps } => {
            if *steps >= 2 {
                out.push(step(OP_DIRECTIONAL, [*steps, 0, 0, 0], &[*dx, *dy]));
            }
        }
        FxOp::Bokeh { levels, boost, threshold, sides, rot, rr, rings } => {
            if *rings > 0 {
                // `vfx::bokeh` on the top-left part of the working textures: each halving writes
                // the half-size image there, the boost and the gather work in place, and the
                // last pass scales it back up to the whole image.
                let (mut ww, mut wh) = (w, h);
                for _ in 0..*levels {
                    out.push(step(OP_BOKEH_DOWN, [ww, wh, 0, 0], &[]));
                    (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
                }
                if *boost > 0.0 {
                    out.push(step(OP_BOKEH_BOOST, [ww, wh, 0, 0], &[*boost, *threshold]));
                }
                let kernel = filmcraft_render::vfx::bokeh_kernel(*sides, *rot, *rr, *rings);
                let mut gather = step(OP_BOKEH, [ww, wh, kernel.len() as u32, 0], &[]);
                gather.kernel = kernel;
                out.push(gather);
                if *levels > 0 {
                    // `Image::transformed` by scale(w / ww, h / wh): its inverse, in f64 as there
                    let m = filmcraft_geom::Affine::scale(w as f64 / ww as f64, h as f64 / wh as f64);
                    if let Some(inv) = m.inverse() {
                        out.push(step(OP_BOKEH_UP, [ww, wh, 0, 0], &[inv.a as f32, inv.d as f32, inv.e as f32, inv.f as f32]));
                    }
                }
            }
        }
        FxOp::FilmGrain(g) => out.push(step(
            OP_GRAIN,
            [g.frame, g.seed, g.grey_only as u32, 0],
            &[g.amount, g.cell, g.cell2, g.w1, g.w2, g.norm, g.color, 0.0, g.resp[0], g.resp[1], g.resp[2]],
        )),
        FxOp::SkinSmooth(sk) => out.extend(skin_steps(sk)),
        FxOp::Unsharp { rx, ry, amount, threshold } => {
            boxes(rx, false, true, &mut out);
            boxes(ry, true, true, &mut out);
            for s in &mut out {
                s.unsharp_blur = true;
            }
            let mut s = step(OP_UNSHARP, [0; 4], &[*amount, *threshold]);
            s.combine = true;
            out.push(s);
        }
        FxOp::Crop { x0, x1, y0, y1, feather } => out.push(step(OP_CROP, [0; 4], &[*x0, *x1, *y0, *y1, *feather])),
        FxOp::Resample(r) => {
            let op = if (r.opacity - 1.0).abs() < 1e-6 { 1.0 } else { r.opacity };
            match &r.inv {
                Some(m) => out.push(step(OP_RESAMPLE, r.rect, &[m.a as f32, m.b as f32, m.c as f32, m.d as f32, m.e as f32, m.f as f32, op, 1.0])),
                None => out.push(step(OP_RESAMPLE, [0; 4], &[0.0; 8])),
            }
        }
        FxOp::HFlip => out.push(step(OP_HFLIP, [0; 4], &[])),
        FxOp::VFlip => out.push(step(OP_VFLIP, [0; 4], &[])),
        FxOp::Mirror { cx, cy, nx, ny } => out.push(step(OP_MIRROR, [0; 4], &[*cx, *cy, *nx, *ny])),
        FxOp::Offset { dx, dy, blend } => out.push(step(OP_OFFSET, [0; 4], &[*dx, *dy, *blend])),
        FxOp::AscCdl { slope: s, offset: o, power: p, sat } => {
            out.push(step(OP_ASC_CDL, [0; 4], &[s[0], s[1], s[2], *sat, o[0], o[1], o[2], 0.0, p[0], p[1], p[2]]));
        }
        FxOp::ChannelMix { m } => {
            let p: Vec<f32> = m.iter().flatten().copied().collect();
            out.push(step(OP_CHANNEL_MIX, [0; 4], &p));
        }
        FxOp::ColorReplace { sim, solid, target: t, replace: r, replace_hsl: h } => {
            out.push(step(OP_COLOR_REPLACE, [*solid as u32, 0, 0, 0], &[t[0], t[1], t[2], *sim, r[0], r[1], r[2], 0.0, h[0], h[1], h[2]]))
        }
        FxOp::AlphaAdjust { opacity, ignore, invert, mask_only } => {
            out.push(step(OP_ALPHA_ADJUST, [*ignore as u32, *invert as u32, *mask_only as u32, 0], &[*opacity]));
        }
        FxOp::Vignette { amount, midpoint, roundness, feather, target } => {
            if amount.abs() >= 1e-5 {
                out.push(step(OP_VIGNETTE, [0; 4], &[*amount, *midpoint, *roundness, *feather, target[0], target[1], target[2]]));
            }
        }
        FxOp::VideoLimiter { max, comp, axis, warn, warning_color } => {
            out.push(step(OP_VIDEO_LIMITER, [*axis, *warn as u32, 0, 0], &[*max, *comp, warning_color[0], warning_color[1], warning_color[2]]));
        }
        FxOp::Lumetri {
            gains,
            exposure,
            contrast,
            hl,
            sh,
            wh,
            bl,
            sat,
            creative_on,
            faded,
            vib,
            st,
            ht,
            vignette_on,
            va,
            vmid,
            vround,
            vfeather,
            aspect,
            tint_balance,
            input_lut,
            adv,
            hsl,
            sharpen,
            sharpen_rx,
            sharpen_ry,
            ..
        } => {
            let ge = [gains[0] * exposure, gains[1] * exposure, gains[2] * exposure];
            let b0 = -bl * 0.15;
            let w0 = 1.0 - wh * 0.15;
            let sh_k = sh * 0.35;
            let hl_k = hl * 0.35;
            let vround_aspect = filmcraft_render::gpufx::lumetri_vignette_aspect(*aspect, *vround);
            let st_k = [(st[0] - 0.5) * 0.3, (st[1] - 0.5) * 0.3, (st[2] - 0.5) * 0.3];
            let ht_k = [(ht[0] - 0.5) * 0.3, (ht[1] - 0.5) * 0.3, (ht[2] - 0.5) * 0.3];

            let mut p = [0.0f32; 32];
            p[..24].copy_from_slice(&[
                ge[0],
                ge[1],
                ge[2],
                b0,
                w0,
                sh_k,
                hl_k,
                *contrast,
                *faded,
                *sat,
                *vib,
                *va,
                *vmid,
                *vfeather,
                vround_aspect,
                *tint_balance,
                st_k[0],
                st_k[1],
                st_k[2],
                0.0,
                ht_k[0],
                ht_k[1],
                ht_k[2],
                0.0,
            ]);
            // the Input LUT, applied first: its table in the aux2 texture, its size and layout in the integers, its domain in p6 / p7
            let geom = input_lut.as_deref().and_then(lut_geom);
            if let Some(g) = &geom {
                p[24..27].copy_from_slice(&g.dmin);
                p[28..31].copy_from_slice(&g.dmax);
            }
            let mut lumetri =
                step(OP_LUMETRI, [*creative_on as u32, *vignette_on as u32, geom.as_ref().map_or(0, |g| g.size), geom.as_ref().map_or(0, |g| g.cols)], &p);
            lumetri.lut = geom.is_some().then(|| input_lut.clone()).flatten();
            out.push(lumetri);
            // Look, Wheels and Curves: one pass over the graded picture
            if let Some(a) = adv {
                let mut mask = 0u32;
                let mut table = Vec::with_capacity(CURVE_ROWS * CURVE_N);
                for (i, t) in a.curves.iter().chain(&a.hue).enumerate() {
                    match t {
                        Some(t) => {
                            mask |= 1 << i;
                            table.extend_from_slice(t);
                        }
                        None => table.resize(table.len() + CURVE_N, 0.0),
                    }
                }
                let mut p = [0.0f32; 32];
                p[0] = a.look_k;
                if let Some(w) = &a.wheels {
                    p[1] = 1.0;
                    p[4..8].copy_from_slice(&[w.ws[0], w.ws[1], w.ws[2], w.ls]);
                    p[8..12].copy_from_slice(&[w.wm[0], w.wm[1], w.wm[2], w.lm]);
                    p[12..16].copy_from_slice(&[w.wh[0], w.wh[1], w.wh[2], w.lh]);
                }
                let look = a.look_lut.as_deref().and_then(lut_geom);
                if let Some(g) = &look {
                    p[24..27].copy_from_slice(&g.dmin);
                    p[28..31].copy_from_slice(&g.dmax);
                }
                let mut s = step(OP_LUMETRI_ADV, [mask, a.look, look.as_ref().map_or(0, |g| g.size), look.as_ref().map_or(0, |g| g.cols)], &p);
                if mask != 0 {
                    s.table = table;
                }
                s.lut = look.is_some().then(|| a.look_lut.clone()).flatten();
                out.push(s);
            }
            // HSL Secondary: the key (kept in a texture of its own while it blurs, the picture waiting as the aux image), then the correction
            if let Some(h) = hsl {
                let mut key = step(OP_HSL_KEY, [0; 4], &[h.hc, h.hr, h.smin, h.lmin, h.lmax, h.soft]);
                key.unsharp_blur = true;
                out.push(key);
                let radii = h.blur_radii();
                let first = out.len();
                boxes(&radii, false, true, &mut out);
                boxes(&radii, true, true, &mut out);
                for s in &mut out[first..] {
                    s.unsharp_blur = true;
                }
                let mut fin = step(OP_HSL_APPLY, [h.show_mask, 0, 0, 0], &[h.hshift, h.hsat, h.htemp, h.htint]);
                fin.combine = true;
                out.push(fin);
            }
            // Sharpen: the grade's last step, an unsharp mask of the graded image
            if sharpen.abs() > 1e-3 {
                out.extend(steps(&FxOp::Unsharp { rx: sharpen_rx.clone(), ry: sharpen_ry.clone(), amount: *sharpen, threshold: 0.0 }, w, h));
            }
        }
    }
    out
}

impl FxStage {
    /// Whether `device` can run the stage: compute shaders with 16×16 workgroups and a storage
    /// texture (WebGL2-class devices can't; they render effects on the CPU).
    pub(crate) fn supported(device: &wgpu::Device) -> bool {
        let l = device.limits();
        l.max_storage_textures_per_shader_stage >= 1
            && l.max_compute_invocations_per_workgroup >= 256
            && l.max_compute_workgroup_size_x >= 64
            && l.max_compute_workgroup_size_y >= 16
            && l.max_compute_workgroups_per_dimension >= 1
    }

    pub(crate) fn new(device: &wgpu::Device, composite: &wgpu::ShaderModule, layer_bgl: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("filmcraft-fx"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fx.wgsl").into()),
        });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                tex(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: FX_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                tex(3),
                tex(4),
                tex(5),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("fx"), bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let compute = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("fx"),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let spl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-source"),
            bind_group_layouts: &[Some(layer_bgl)],
            immediate_size: 0,
        });
        let source = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fx-source"),
            layout: Some(&spl),
            vertex: wgpu::VertexState { module: composite, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: composite,
                entry_point: Some("fs_fx_source"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FX_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { px: compute("fx_px"), run: compute("fx_run"), bgl, source, pool: HashMap::new(), luts: Vec::new(), used: HashSet::new(), held: 0 }
    }

    /// The texture of `lut`, made (and cached) on first use; `None` when it does not fit the device.
    fn lut_view(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, lut: &Arc<Lut>) -> Option<wgpu::TextureView> {
        if let Some((_, v)) = self.luts.iter().find(|(l, _)| Arc::ptr_eq(l, lut)) {
            return Some(v.clone());
        }
        let v = lut_texture(device, queue, lut)?;
        if self.luts.len() >= 8 {
            self.luts.remove(0);
        }
        self.luts.push((lut.clone(), v.clone()));
        Some(v)
    }

    /// Start a frame: pooled textures of sizes no layer uses by [`end_frame`](Self::end_frame)
    /// are released then. Frames nest (a composite of several steps is one frame around the
    /// layers of each step): the pool is trimmed when the outermost one ends.
    pub(crate) fn begin_frame(&mut self) {
        if self.held == 0 {
            self.used.clear();
        }
    }

    pub(crate) fn end_frame(&mut self) {
        if self.held == 0 {
            let used = &self.used;
            self.pool.retain(|k, _| used.contains(k));
        }
    }

    /// Keep the pooled textures across several `begin_frame` / `end_frame` pairs (the steps of one composite):
    /// an adjustment layer's full-frame textures would otherwise be released by the next run of layers and made
    /// again for the next adjustment layer and the next frame. Pair with [`release`](Self::release).
    pub(crate) fn hold(&mut self) {
        if self.held == 0 {
            self.used.clear();
        }
        self.held += 1;
    }

    pub(crate) fn release(&mut self) {
        self.held = self.held.saturating_sub(1);
        self.end_frame();
    }

    /// No working textures held.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        self.pool.is_empty()
    }

    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32), n: usize) -> Vec<Target> {
        self.used.insert(size);
        let v = self.pool.entry(size).or_default();
        while v.len() < n {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("filmcraft-fx"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FX_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = t.create_view(&Default::default());
            v.push((t, view));
        }
        v.iter().take(n).cloned().collect()
    }

    /// Prepare the passes of `fx`, whose source draw uses `source_bg` (a layer bind group whose
    /// uniforms map the frame onto the working image). None when the working image does not fit
    /// in a texture (the layer is then drawn without its effects — never larger than the source
    /// frame, which would not have uploaded either).
    pub(crate) fn job(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fx: &LayerFx,
        source_bg: wgpu::BindGroup,
        dummy: &wgpu::TextureView,
    ) -> Option<FxJob> {
        let (w, h) = (fx.size.0.max(1), fx.size.1.max(1));
        let max = device.limits().max_texture_dimension_2d;
        if w > max || h > max {
            return None;
        }
        let all: Vec<Step> = fx.ops.iter().flat_map(|op| steps(op, w, h)).collect();
        let n = if all.iter().any(|s| s.combine) { 3 } else { 2 };
        // routed passes (Skin Smooth) need a scratch texture for every slot they use
        let n = all.iter().filter_map(|s| s.route).map(|r| 1 + r.dst.max(r.ins.into_iter().max().unwrap_or(0))).max().map_or(n, |m| m.max(n));
        let targets = self.targets(device, (w, h), n);
        let views: Vec<wgpu::TextureView> = targets.iter().map(|t| t.1.clone()).collect();
        let mut dispatches = Vec::with_capacity(all.len());
        let mut cur = 0usize;
        // Unsharp: the image its blur started from (kept while its blur passes run)
        let mut orig: Option<usize> = None;
        // the pool textures of the slots of the routed op being recorded (slot 0 is where it began)
        let mut phys: Vec<usize> = Vec::new();
        for s in &all {
            if let Some(rt) = s.route {
                if rt.first {
                    phys = std::iter::once(cur).chain((0..n).filter(|k| *k != cur)).collect();
                }
                let view = |slot: usize| -> Option<&wgpu::TextureView> { views.get(*phys.get(slot)?) };
                let mut bytes = Vec::with_capacity(128);
                for v in [s.code, w, h, 0].iter().chain(&s.i1) {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
                for v in &s.p {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("fx-u"),
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&buf, 0, &bytes);
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fx"),
                    layout: &self.bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view(rt.ins[0])?) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(view(rt.dst)?) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(view(rt.ins[1])?) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(view(rt.ins[2])?) },
                        wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(view(rt.ins[3])?) },
                    ],
                });
                dispatches.push(Dispatch { run: false, bg, groups: (w.div_ceil(16), h.div_ceil(16)) });
                if let Some(res) = rt.result {
                    cur = *phys.get(res)?;
                }
                continue;
            }
            // (an Unsharp without blur passes, radius 0, combines the original with itself)
            if (s.unsharp_blur || s.combine) && orig.is_none() {
                orig = Some(cur);
            }
            let keep = if s.unsharp_blur || s.combine { orig } else { None };
            let dst = (0..n).find(|k| *k != cur && Some(*k) != keep)?;
            let kernel = (!s.kernel.is_empty()).then(|| kernel_texture(device, queue, &s.kernel));
            let curves = (!s.table.is_empty()).then(|| curve_texture(device, queue, &s.table));
            let lut = match &s.lut {
                // a LUT the stage cannot hold (a texture past the device's limits): the layer is drawn without its effects
                Some(l) => Some(self.lut_view(device, queue, l)?),
                None => None,
            };
            let aux = match (s.combine, orig, kernel.as_ref().or(curves.as_ref())) {
                (true, Some(o), _) => views.get(o)?,
                (_, _, Some(k)) => k,
                _ => dummy,
            };
            let aux2 = lut.as_ref().unwrap_or(dummy);
            let mut bytes = Vec::with_capacity(128);
            for v in [s.code, w, h, 0].iter().chain(&s.i1) {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for v in &s.p {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("fx-u"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, &bytes);
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("fx"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(views.get(cur)?) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(views.get(dst)?) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(aux) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(aux2) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(dummy) },
                ],
            });
            let groups = if s.run {
                let lines = if s.i1[2] != 0 { w } else { h };
                (lines.div_ceil(64), 1)
            } else {
                (w.div_ceil(16), h.div_ceil(16))
            };
            dispatches.push(Dispatch { run: s.run, bg, groups });
            cur = dst;
            if s.combine {
                orig = None;
            }
        }
        Some(FxJob {
            source_bg,
            source_target: views.first()?.clone(),
            dispatches,
            result: views.get(cur)?.clone(),
            result_texture: targets.get(cur)?.0.clone(),
        })
    }

    /// Record a job (source draw, then its compute passes) into `enc`.
    pub(crate) fn record(&self, enc: &mut wgpu::CommandEncoder, job: &FxJob) {
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fx-source"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &job.source_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.source);
            pass.set_bind_group(0, &job.source_bg, &[]);
            pass.draw(0..6, 0..1);
        }
        if job.dispatches.is_empty() {
            return;
        }
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("fx"), timestamp_writes: None });
        for d in &job.dispatches {
            pass.set_pipeline(if d.run { &self.run } else { &self.px });
            pass.set_bind_group(0, &d.bg, &[]);
            pass.dispatch_workgroups(d.groups.0, d.groups.1, 1);
        }
    }
}
