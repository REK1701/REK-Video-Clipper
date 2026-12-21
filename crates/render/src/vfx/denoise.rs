//! Denoise: a noise-aware 3-D non-local-means filter that works across time and space in one pass.
//!
//! Every pixel is rebuilt as a weighted mean of pixels whose surroundings look like its own: in the same frame (Spatial
//! Search) and in the frames before and after it (Temporal Frames). The search window does the motion matching, so
//! small movements are followed without a separate tracking step. A candidate's weight falls as its 7 x 7 surroundings
//! differ from the pixel's by more than the camera's noise explains, so detail that really is there (an edge, a lash, a
//! moving hand) has no similar partner and stays, while noise, which differs from frame to frame, averages away.
//!
//! The work runs in encoded Y'CbCr, where the noise of most cameras is closest to even. The noise level is measured from
//! the difference of two neighbouring frames (static parts dominate, so the median of the difference is the noise; a
//! high-pass measure would miss noise that is blotchy in space, as it is after in-camera noise reduction and
//! compression) unless the user sets it. Chroma follows luma: colour noise is averaged along the same matches as luma.
//!
//! The filter is tiled: each tile copies its pixels and the halo around them from every frame once, then runs every
//! candidate offset over data that stays in cache.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use super::*;

/// Core size of one tile in pixels.
const TILE: usize = 96;
/// Patch radius: a candidate is judged on its (2r+1)² surroundings.
const PATCH: i32 = 3;
/// Largest search radius any setting uses.
const MAX_SEARCH: i32 = 4;

/// Planar encoded Y'CbCr on a 0..255 scale (Cb and Cr centred on 0).
pub(crate) struct Planes {
    pub w: usize,
    pub h: usize,
    pub p: [Vec<f32>; 3],
}

impl Planes {
    pub(crate) fn from_image(img: &Image) -> Planes {
        let n = img.w * img.h;
        let mut p = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
        let [y, cb, cr] = &mut p;
        y.par_iter_mut().zip(cb.par_iter_mut()).zip(cr.par_iter_mut()).zip(img.px.par_chunks(4)).for_each(|(((y, cb), cr), px)| {
            let c = enc([px[0], px[1], px[2]]);
            let (yy, b, r) = to_ycc(c);
            *y = yy;
            *cb = b;
            *cr = r;
        });
        Planes { w: img.w, h: img.h, p }
    }

    /// The pixels back as linear colour; alpha comes from `alpha_from`.
    pub(crate) fn to_image(&self, alpha_from: &Image) -> Image {
        let mut out = Image::new(self.w, self.h);
        let [y, cb, cr] = &self.p;
        out.px.par_chunks_mut(4).enumerate().for_each(|(i, o)| {
            let c = dec(from_ycc(y[i], cb[i], cr[i]));
            o[0] = c[0];
            o[1] = c[1];
            o[2] = c[2];
            o[3] = alpha_from.px.get(i * 4 + 3).copied().unwrap_or(1.0);
        });
        out
    }
}

/// Encoded R'G'B' (0..1) to Y'CbCr (BT.709, full range) on a 0..255 scale.
#[inline]
fn to_ycc(c: [f32; 3]) -> (f32, f32, f32) {
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    ((y) * 255.0, (c[2] - y) * (255.0 / 1.8556), (c[0] - y) * (255.0 / 1.5748))
}

#[inline]
fn from_ycc(y: f32, cb: f32, cr: f32) -> [f32; 3] {
    let y = y / 255.0;
    let r = y + cr * (1.5748 / 255.0);
    let b = y + cb * (1.8556 / 255.0);
    let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
    [r, g, b]
}

/// What the filter is told.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    /// Squared filter strength: how far apart two surroundings may be (in noise units) and still count as alike.
    pub h2: f32,
    /// Noise standard deviation of Y, Cb and Cr, on the 0..255 scale.
    pub sigma: [f32; 3],
    /// Search radius in the frame being filtered (0 = none) and in each neighbouring frame (0 = the same spot only).
    pub search_here: i32,
    pub search_other: i32,
}

/// e^(-x) for x >= 0 without a library call, so the loops around it stay vectorised. Relative error under 1e-3, far below what a weight needs.
#[inline]
fn exp_neg(x: f32) -> f32 {
    // 2^(-x * log2 e): integer part by the exponent bits, fraction by a degree-4 polynomial
    let t = (-x * std::f32::consts::LOG2_E).max(-30.0);
    let n = t.floor();
    let f = t - n;
    let p = 1.0 + f * (std::f32::consts::LN_2 + f * (0.240_226_5 + f * (0.055_504_11 + f * 0.009_618_13)));
    f32::from_bits(p.to_bits().wrapping_add(((n as i32) << 23) as u32))
}

/// Filter `centre` using itself and `others` (the frames around it, any number). Planes of another size are ignored.
pub(crate) fn filter(centre: &Planes, others: &[&Planes], s: &Settings) -> Planes {
    let (w, h) = (centre.w, centre.h);
    let mut out = Planes { w, h, p: [vec![0.0; w * h], vec![0.0; w * h], vec![0.0; w * h]] };
    if w == 0 || h == 0 {
        return out;
    }
    let others: Vec<&Planes> = others.iter().copied().filter(|o| o.w == w && o.h == h).collect();
    let tiles_x = w.div_ceil(TILE);
    let tiles_y = h.div_ceil(TILE);
    let results: Vec<(usize, usize, [Vec<f32>; 3])> = (0..tiles_x * tiles_y)
        .into_par_iter()
        .map(|t| {
            let (tx, ty) = (t % tiles_x, t / tiles_x);
            let (x0, y0) = (tx * TILE, ty * TILE);
            (x0, y0, filter_tile(centre, &others, s, x0, y0, (w - x0).min(TILE), (h - y0).min(TILE)))
        })
        .collect();
    for (x0, y0, tile) in results {
        let tw = (w - x0).min(TILE);
        for k in 0..3 {
            for (row, src) in tile[k].chunks(tw).enumerate() {
                let o = (y0 + row) * w + x0;
                if let Some(dst) = out.p[k].get_mut(o..o + tw) {
                    dst.copy_from_slice(src);
                }
            }
        }
    }
    out
}

// ------------------------------------------------------------------ the graphics card's share

/// One frame's three planes (encoded Y'CbCr on the 0..255 scale, Cb and Cr centred on 0), borrowed.
#[derive(Clone, Copy)]
pub struct DenoiseFrame<'a> {
    pub y: &'a [f32],
    pub cb: &'a [f32],
    pub cr: &'a [f32],
}

/// Everything the filter needs, in plain numbers, for a backend that runs it somewhere other than here.
pub struct DenoiseRequest<'a> {
    pub w: usize,
    pub h: usize,
    /// Frame 0 is the one being filtered; the rest are its neighbours. All are `w` x `h`.
    pub frames: Vec<DenoiseFrame<'a>>,
    /// Squared filter strength.
    pub h2: f32,
    /// Noise standard deviation of Y, Cb and Cr.
    pub sigma: [f32; 3],
    /// Search radius in the frame itself and in each neighbouring frame.
    pub search_here: i32,
    pub search_other: i32,
}

/// Runs the filter on the graphics card. The renderer cannot reach the GPU crate (it sits above this one), so the GPU
/// crate installs one of these with [`set_denoise_backend`]; with none installed, or when it declines a request
/// (a picture larger than the card takes, a lost device), the filter runs here on the CPU.
pub trait DenoiseBackend: Send + Sync {
    /// The filtered Y, Cb and Cr planes of frame 0, or `None` to have the CPU do it.
    fn filter(&self, request: &DenoiseRequest) -> Option<[Vec<f32>; 3]>;
}

static BACKEND: std::sync::RwLock<Option<std::sync::Arc<dyn DenoiseBackend>>> = std::sync::RwLock::new(None);

/// Installs (or, with `None`, removes) the backend that [`denoise`] tries first.
pub fn set_denoise_backend(backend: Option<std::sync::Arc<dyn DenoiseBackend>>) {
    *BACKEND.write().unwrap_or_else(std::sync::PoisonError::into_inner) = backend;
}

/// The filter on the CPU: the reference every backend is held to.
pub fn denoise_reference(r: &DenoiseRequest) -> [Vec<f32>; 3] {
    let n = r.w * r.h;
    let planes = |f: &DenoiseFrame| Planes { w: r.w, h: r.h, p: [f.y.to_vec(), f.cb.to_vec(), f.cr.to_vec()] };
    let blank = || [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    let Some(first) = r.frames.first() else {
        return blank();
    };
    if [first.y.len(), first.cb.len(), first.cr.len()].iter().any(|l| *l != n) {
        return blank();
    }
    let centre = planes(first);
    let others: Vec<Planes> = r.frames.iter().skip(1).filter(|f| [f.y.len(), f.cb.len(), f.cr.len()].iter().all(|l| *l == n)).map(planes).collect();
    let refs: Vec<&Planes> = others.iter().collect();
    filter(&centre, &refs, &Settings { h2: r.h2, sigma: r.sigma, search_here: r.search_here, search_other: r.search_other }).p
}

/// [`filter`] on the installed backend when it takes the job, else on the CPU.
fn filter_best(centre: &Planes, others: &[&Planes], s: &Settings) -> Planes {
    let backend = BACKEND.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    if let Some(b) = backend {
        fn frame(p: &Planes) -> DenoiseFrame<'_> {
            DenoiseFrame { y: &p.p[0], cb: &p.p[1], cr: &p.p[2] }
        }
        let mut frames = vec![frame(centre)];
        frames.extend(others.iter().filter(|o| o.w == centre.w && o.h == centre.h).map(|o| frame(o)));
        let request = DenoiseRequest { w: centre.w, h: centre.h, frames, h2: s.h2, sigma: s.sigma, search_here: s.search_here, search_other: s.search_other };
        if let Some(p) = b.filter(&request) {
            let n = centre.w * centre.h;
            if p.iter().all(|v| v.len() == n) {
                return Planes { w: centre.w, h: centre.h, p };
            }
        }
    }
    filter(centre, others, s)
}

/// One frame's planes, a tile and its halo, copied with the picture's edge repeated outwards.
struct Local {
    p: [Vec<f32>; 3],
}

fn copy_local(src: &Planes, x0: usize, y0: usize, side_w: usize, side_h: usize, halo: usize) -> Local {
    let stride = side_w + 2 * halo;
    let rows = side_h + 2 * halo;
    let mut p = [vec![0.0f32; stride * rows], vec![0.0f32; stride * rows], vec![0.0f32; stride * rows]];
    let (w, h) = (src.w as isize, src.h as isize);
    for k in 0..3 {
        for r in 0..rows {
            let sy = (y0 as isize + r as isize - halo as isize).clamp(0, h - 1) as usize;
            let row = &src.p[k][sy * src.w..(sy + 1) * src.w];
            let dst = &mut p[k][r * stride..(r + 1) * stride];
            for (c, d) in dst.iter_mut().enumerate() {
                let sx = (x0 as isize + c as isize - halo as isize).clamp(0, w - 1) as usize;
                *d = row[sx];
            }
        }
    }
    Local { p }
}

fn filter_tile(centre: &Planes, others: &[&Planes], s: &Settings, x0: usize, y0: usize, tw: usize, th: usize) -> [Vec<f32>; 3] {
    let reach = s.search_here.max(s.search_other).clamp(0, MAX_SEARCH);
    let halo = (PATCH + reach) as usize;
    let stride = tw + 2 * halo;
    let c = copy_local(centre, x0, y0, tw, th, halo);
    let locals: Vec<Local> = others.iter().map(|o| copy_local(o, x0, y0, tw, th, halo)).collect();

    let inv = [1.0 / (s.sigma[0] * s.sigma[0]).max(1e-6), 1.0 / (s.sigma[1] * s.sigma[1]).max(1e-6), 1.0 / (s.sigma[2] * s.sigma[2]).max(1e-6)];
    let pw = (2 * PATCH + 1) as usize;
    let norm = 1.0 / ((pw * pw) as f32 * 3.0);
    let inv_h2 = 1.0 / s.h2.max(1e-6);
    // the squared normalised difference over the patch support (tile plus PATCH all round), then its row sums
    let sup_w = tw + 2 * PATCH as usize;
    let sup_h = th + 2 * PATCH as usize;
    let mut d = vec![0.0f32; sup_w * sup_h];
    let mut rows = vec![0.0f32; sup_h * tw];
    let mut num = [vec![0.0f32; tw * th], vec![0.0f32; tw * th], vec![0.0f32; tw * th]];
    let mut den = vec![0.0f32; tw * th];
    let mut wmax = vec![0.0f32; tw * th];

    let candidate = |f: &Local, dx: i32, dy: i32, d: &mut Vec<f32>, rows: &mut Vec<f32>| {
        // support pixel (sy, sx) is local row/column (sy + halo - PATCH, sx + halo - PATCH)
        for sy in 0..sup_h {
            let cy = sy + halo - PATCH as usize;
            let fy = (cy as i32 + dy) as usize;
            let drow = &mut d[sy * sup_w..(sy + 1) * sup_w];
            let (c0, c1, c2) = (
                &c.p[0][cy * stride + halo - PATCH as usize..],
                &c.p[1][cy * stride + halo - PATCH as usize..],
                &c.p[2][cy * stride + halo - PATCH as usize..],
            );
            let fx0 = (halo as i32 - PATCH + dx) as usize;
            let (f0, f1, f2) = (&f.p[0][fy * stride + fx0..], &f.p[1][fy * stride + fx0..], &f.p[2][fy * stride + fx0..]);
            for (x, o) in drow.iter_mut().enumerate() {
                let (a, b, e) = (c0[x] - f0[x], c1[x] - f1[x], c2[x] - f2[x]);
                *o = a * a * inv[0] + b * b * inv[1] + e * e * inv[2];
            }
        }
        // horizontal box sum over the patch width
        for sy in 0..sup_h {
            let drow = &d[sy * sup_w..(sy + 1) * sup_w];
            let orow = &mut rows[sy * tw..(sy + 1) * tw];
            let mut acc: f32 = drow[..pw].iter().sum();
            orow[0] = acc;
            for x in 1..tw {
                acc += drow[x + pw - 1] - drow[x - 1];
                orow[x] = acc;
            }
        }
    };

    let accumulate = |f: &Local, dx: i32, dy: i32, rows: &Vec<f32>, num: &mut [Vec<f32>; 3], den: &mut Vec<f32>, wmax: &mut Vec<f32>| {
        for y in 0..th {
            let mut col = vec![0.0f32; tw];
            for k in 0..pw {
                let r = &rows[(y + k) * tw..(y + k + 1) * tw];
                for (a, b) in col.iter_mut().zip(r) {
                    *a += *b;
                }
            }
            let fy = ((y + halo) as i32 + dy) as usize;
            let fx0 = (halo as i32 + dx) as usize;
            let (f0, f1, f2) = (&f.p[0][fy * stride + fx0..], &f.p[1][fy * stride + fx0..], &f.p[2][fy * stride + fx0..]);
            let base = y * tw;
            for x in 0..tw {
                // the mean over the patch and the three planes is 2 for pure noise
                let wt = exp_neg(((col[x] * norm) - 2.0).max(0.0) * inv_h2);
                num[0][base + x] += wt * f0[x];
                num[1][base + x] += wt * f1[x];
                num[2][base + x] += wt * f2[x];
                den[base + x] += wt;
                wmax[base + x] = wmax[base + x].max(wt);
            }
        }
    };

    // the frame itself: every spot but its own
    let rh = s.search_here.clamp(0, MAX_SEARCH);
    for dy in -rh..=rh {
        for dx in -rh..=rh {
            if dx == 0 && dy == 0 {
                continue;
            }
            candidate(&c, dx, dy, &mut d, &mut rows);
            accumulate(&c, dx, dy, &rows, &mut num, &mut den, &mut wmax);
        }
    }
    // the frames around it
    let ro = s.search_other.clamp(0, MAX_SEARCH);
    for f in &locals {
        for dy in -ro..=ro {
            for dx in -ro..=ro {
                candidate(f, dx, dy, &mut d, &mut rows);
                accumulate(f, dx, dy, &rows, &mut num, &mut den, &mut wmax);
            }
        }
    }

    // the pixel counts as much as its best match
    let mut out = [vec![0.0f32; tw * th], vec![0.0f32; tw * th], vec![0.0f32; tw * th]];
    for y in 0..th {
        for x in 0..tw {
            let i = y * tw + x;
            let li = (y + halo) * stride + x + halo;
            let wself = if den[i] <= 0.0 { 1.0 } else { wmax[i].max(1e-3) };
            let t = den[i] + wself;
            for k in 0..3 {
                out[k][i] = (num[k][i] + wself * c.p[k][li]) / t;
            }
        }
    }
    out
}

/// The standard deviation of the noise in `a`, from its difference with the neighbouring frame `b` (static areas
/// dominate a picture, so the median of the absolute difference is the noise, divided by sqrt 2 as two frames add).
pub(crate) fn noise_from_pair(a: &Planes, b: &Planes) -> [f32; 3] {
    let mut out = [0.3f32; 3];
    if a.w != b.w || a.h != b.h || a.p[0].is_empty() {
        return out;
    }
    for k in 0..3 {
        let mut v: Vec<f32> = a.p[k].iter().zip(&b.p[k]).step_by(3).map(|(x, y)| (x - y).abs()).collect();
        let mid = v.len() / 2;
        let (_, m, _) = v.select_nth_unstable_by(mid, |p, q| p.total_cmp(q));
        out[k] = (*m / (0.6745 * std::f32::consts::SQRT_2)).max(0.3);
    }
    out
}

/// Noise from a single frame when there is no neighbour: the median of a Laplacian-difference filter. It misses noise that
/// is blotchy in space, so it is only the fallback.
pub(crate) fn noise_from_frame(a: &Planes) -> [f32; 3] {
    let mut out = [0.3f32; 3];
    let (w, h) = (a.w, a.h);
    if w < 3 || h < 3 {
        return out;
    }
    for k in 0..3 {
        let p = &a.p[k];
        let mut v: Vec<f32> = Vec::with_capacity(w * h / 4);
        for y in (1..h - 1).step_by(2) {
            for x in (1..w - 1).step_by(2) {
                let i = y * w + x;
                let r =
                    p[i - w - 1] - 2.0 * p[i - w] + p[i - w + 1] - 2.0 * p[i - 1] + 4.0 * p[i] - 2.0 * p[i + 1] + p[i + w - 1] - 2.0 * p[i + w] + p[i + w + 1];
                v.push(r.abs());
            }
        }
        let mid = v.len() / 2;
        let (_, m, _) = v.select_nth_unstable_by(mid, |p, q| p.total_cmp(q));
        out[k] = (*m / (0.6745 * 6.0)).max(0.3);
    }
    out
}

// ------------------------------------------------------------------ the neighbour-frame cache

/// How long a cached frame is kept without being used.
const CACHE_LIFE: std::time::Duration = std::time::Duration::from_secs(4);
/// Most memory the cache may hold, and most frames.
const CACHE_BYTES: usize = 900 << 20;
const CACHE_FRAMES: usize = 16;

struct Entry {
    key: u64,
    planes: Arc<Planes>,
    last: Instant,
}

/// The converted neighbour frames of recent calls. Playing forward, the frames around the next picture are the frames
/// around this one, moved by one: with this cache only the newest has to be fetched and converted. The key (see
/// [`FxEnv::frame_key`]) names everything that decides a frame's pixels, and an entry is dropped a few seconds after its
/// last use, so a change the key can't see (the file under a clip) outlives only that long.
#[derive(Default)]
pub(crate) struct FrameCache {
    entries: Vec<Entry>,
    reaper: bool,
}

fn planes_bytes(p: &Planes) -> usize {
    p.w.saturating_mul(p.h).saturating_mul(12)
}

impl FrameCache {
    fn get(&mut self, key: u64, w: usize, h: usize, now: Instant) -> Option<Arc<Planes>> {
        let e = self.entries.iter_mut().find(|e| e.key == key && e.planes.w == w && e.planes.h == h)?;
        e.last = now;
        Some(e.planes.clone())
    }

    fn put(&mut self, key: u64, planes: Arc<Planes>, now: Instant) {
        if planes_bytes(&planes) > CACHE_BYTES {
            return;
        }
        self.entries.retain(|e| e.key != key);
        self.entries.push(Entry { key, planes, last: now });
        // the least recently used go first, but never the one just added
        while self.entries.len() > CACHE_FRAMES || self.entries.iter().map(|e| planes_bytes(&e.planes)).sum::<usize>() > CACHE_BYTES {
            let Some(oldest) = self.entries.iter().enumerate().rev().skip(1).min_by_key(|(_, e)| e.last).map(|(i, _)| i) else {
                break;
            };
            self.entries.remove(oldest);
        }
    }

    fn purge(&mut self, now: Instant) {
        self.entries.retain(|e| now.saturating_duration_since(e.last) < CACHE_LIFE);
    }
}

static CACHE: Mutex<FrameCache> = Mutex::new(FrameCache { entries: Vec::new(), reaper: false });
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

fn cache() -> std::sync::MutexGuard<'static, FrameCache> {
    CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// (hits, misses) of the neighbour-frame cache so far.
pub fn denoise_cache_stats() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// Empties the cache (after the media changed under it, and in tests).
pub fn clear_denoise_cache() {
    cache().entries.clear();
}

fn cache_get(key: u64, w: usize, h: usize) -> Option<Arc<Planes>> {
    let found = cache().get(key, w, h, Instant::now());
    if found.is_some() {
        HITS.fetch_add(1, Ordering::Relaxed);
    } else {
        MISSES.fetch_add(1, Ordering::Relaxed);
    }
    found
}

fn cache_put(key: u64, planes: Arc<Planes>) {
    let mut c = cache();
    c.put(key, planes, Instant::now());
    if !c.reaper {
        // a thread that lets go of old frames when nobody asks for them any more, and ends when none are left
        let started = std::thread::Builder::new().name("denoise-cache".into()).spawn(|| {
            loop {
                std::thread::sleep(CACHE_LIFE / 2);
                let mut c = cache();
                c.purge(Instant::now());
                if c.entries.is_empty() {
                    c.reaper = false;
                    return;
                }
            }
        });
        c.reaper = started.is_ok();
    }
}

// ------------------------------------------------------------------ the effect

/// How the effect's settings turn into search radii and frames.
pub(crate) fn temporal_frames(choice: u32) -> usize {
    (choice as usize).min(2)
}

pub(crate) fn search_radii(choice: u32) -> (i32, i32) {
    match choice {
        0 => (0, 1),
        1 => (2, 1),
        2 => (3, 2),
        _ => (4, 3),
    }
}

/// Filter strength squared for the Noise Reduction setting (0..100 %).
pub(crate) fn strength_h2(amount: f32) -> f32 {
    let a = (amount / 100.0).clamp(0.0, 1.0);
    0.02 + a * a * 1.2
}

pub fn denoise(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let amount = fv(e, "amount", cx).clamp(0.0, 100.0);
    if amount <= 0.0 || img.w == 0 || img.h == 0 {
        return;
    }
    let tr = temporal_frames(chv(e, "temporal"));
    let (here, other) = search_radii(chv(e, "spatial"));
    // nothing to compare against: only the current frame, and no search in it
    if tr == 0 && here == 0 {
        return;
    }
    let chroma = fv(e, "chroma", cx).clamp(0.0, 100.0) / 100.0;
    let grain = fv(e, "grain", cx).clamp(0.0, 100.0) / 100.0;
    let show = bv(e, "show_noise");

    // the frames around this one (a clip's first and last frames have fewer), from the cache when they are in it
    let mut planes_others: Vec<Arc<Planes>> = Vec::new();
    let mut first_pair: Option<usize> = None;
    // (inside the drawing of a neighbouring frame, only the frame in hand: see `in_neighbour_render`)
    let env = cx.env.filter(|_| !in_neighbour_render());
    if tr > 0
        && let Some(env) = env
    {
        let fps = env.frame_rate().max(1.0);
        for k in 1..=tr {
            for sign in [-1.0f64, 1.0] {
                let dt = sign * k as f64 / fps;
                let key = env.frame_key(dt, e);
                let cached = key.and_then(|key| cache_get(key, img.w, img.h));
                let planes = match cached {
                    Some(p) => p,
                    None => {
                        let Some(f) = env.frame(dt, e) else {
                            continue;
                        };
                        if f.w != img.w || f.h != img.h {
                            continue;
                        }
                        let p = Arc::new(Planes::from_image(&f));
                        // (a frame drawn while playback moved on may be unfinished)
                        if let Some(key) = key.filter(|_| !filmcraft_media::cancel::cancelled()) {
                            cache_put(key, p.clone());
                        }
                        p
                    }
                };
                if first_pair.is_none() {
                    first_pair = Some(planes_others.len());
                }
                planes_others.push(planes);
            }
        }
    }
    if planes_others.is_empty() && here == 0 {
        return;
    }
    let centre = Arc::new(Planes::from_image(img));
    // the next frame will want this one as a neighbour
    if let Some(env) = env
        && let Some(key) = env.frame_key(0.0, e)
        && !filmcraft_media::cancel::cancelled()
    {
        cache_put(key, centre.clone());
    }
    let sigma_y = if bv(e, "auto_level") {
        match first_pair {
            Some(i) => noise_from_pair(&centre, &planes_others[i]),
            None => noise_from_frame(&centre),
        }
    } else {
        let l = fv(e, "level", cx).clamp(0.1, 100.0);
        [l, l * 0.5, l * 0.5]
    };
    // a looser colour tolerance lets colour noise average over more of the matches luma found
    let tol = 1.0 + 3.0 * chroma;
    let settings = Settings {
        h2: strength_h2(amount),
        sigma: [sigma_y[0], sigma_y[1] * tol, sigma_y[2] * tol],
        search_here: here,
        search_other: if planes_others.is_empty() { 0 } else { other },
    };
    let refs: Vec<&Planes> = planes_others.iter().map(|p| &**p).collect();
    let mut out = filter_best(&centre, &refs, &settings);
    if show {
        // what was taken away, stretched: grey is nothing
        for k in 0..3 {
            for (o, c) in out.p[k].iter_mut().zip(&centre.p[k]) {
                *o = if k == 0 { 128.0 + (c - *o) * 8.0 } else { (c - *o) * 8.0 };
            }
        }
    } else if grain > 0.0 {
        for k in 0..3 {
            for (o, c) in out.p[k].iter_mut().zip(&centre.p[k]) {
                *o += (c - *o) * grain;
            }
        }
    }
    *img = out.to_image(img);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic noise of a given standard deviation (a small LCG, so tests need no generator).
    fn noise(seed: &mut u64) -> f32 {
        let mut s = 0.0;
        for _ in 0..12 {
            *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            s += ((*seed >> 33) as f32) / (1u64 << 31) as f32;
        }
        s - 6.0
    }

    fn flat(w: usize, h: usize, level: f32, sigma: f32, seed: u64) -> Planes {
        let mut s = seed;
        let n = w * h;
        let mut p = [vec![0.0; n], vec![0.0; n], vec![0.0; n]];
        for i in 0..n {
            p[0][i] = level + sigma * noise(&mut s);
            p[1][i] = sigma * 0.3 * noise(&mut s);
            p[2][i] = sigma * 0.3 * noise(&mut s);
        }
        Planes { w, h, p }
    }

    fn std_of(a: &[f32]) -> f32 {
        let m = a.iter().sum::<f32>() / a.len() as f32;
        (a.iter().map(|v| (v - m).powi(2)).sum::<f32>() / a.len() as f32).sqrt()
    }

    /// Planes that only claim a size: the cache goes by the claim, and a test needs no memory for it.
    fn claim(w: usize, h: usize) -> Arc<Planes> {
        Arc::new(Planes { w, h, p: [vec![], vec![], vec![]] })
    }

    #[test]
    fn cache_returns_what_was_put_and_only_for_the_same_size() {
        let (mut c, t) = (FrameCache::default(), Instant::now());
        c.put(7, claim(10, 10), t);
        assert!(c.get(7, 10, 10, t).is_some());
        assert!(c.get(7, 10, 11, t).is_none(), "another size is another picture");
        assert!(c.get(8, 10, 10, t).is_none());
        // putting a key again replaces it
        c.put(7, claim(20, 20), t);
        assert!(c.get(7, 10, 10, t).is_none() && c.get(7, 20, 20, t).is_some());
        assert_eq!(c.entries.len(), 1);
    }

    #[test]
    fn cache_drops_the_least_recently_used_when_full() {
        let (mut c, t0) = (FrameCache::default(), Instant::now());
        for k in 0..CACHE_FRAMES as u64 {
            c.put(k, claim(4, 4), t0 + std::time::Duration::from_millis(k));
        }
        // use the oldest, so the next oldest becomes the one to go
        assert!(c.get(0, 4, 4, t0 + std::time::Duration::from_secs(1)).is_some());
        c.put(100, claim(4, 4), t0 + std::time::Duration::from_secs(2));
        assert_eq!(c.entries.len(), CACHE_FRAMES);
        assert!(c.get(0, 4, 4, t0).is_some() && c.get(100, 4, 4, t0).is_some());
        assert!(c.get(1, 4, 4, t0).is_none(), "the least recently used went");
    }

    #[test]
    fn cache_stays_within_its_memory_and_keeps_the_newest() {
        let (mut c, t0) = (FrameCache::default(), Instant::now());
        // a 4K frame's planes are about 106 MB
        for k in 0..20u64 {
            c.put(k, claim(4096, 2160), t0 + std::time::Duration::from_millis(k));
            assert!(c.entries.iter().map(|e| planes_bytes(&e.planes)).sum::<usize>() <= CACHE_BYTES);
            assert!(c.get(k, 4096, 2160, t0).is_some(), "the one just added stays");
        }
        assert_eq!(c.entries.len(), CACHE_BYTES / planes_bytes(&claim(4096, 2160)));
        // a frame bigger than the whole cache is not kept
        c.put(999, claim(30_000, 30_000), t0);
        assert!(c.get(999, 30_000, 30_000, t0).is_none());
    }

    #[test]
    fn cache_forgets_frames_nobody_asked_for() {
        let (mut c, t0) = (FrameCache::default(), Instant::now());
        c.put(1, claim(4, 4), t0);
        c.put(2, claim(4, 4), t0 + CACHE_LIFE);
        c.purge(t0 + CACHE_LIFE + std::time::Duration::from_millis(1));
        assert!(c.get(1, 4, 4, t0).is_none(), "past its life");
        assert!(c.get(2, 4, 4, t0).is_some(), "still fresh");
    }

    #[test]
    fn exp_neg_matches_the_library() {
        for i in 0..400 {
            let x = i as f32 * 0.05;
            let (a, b) = (exp_neg(x), (-x).exp());
            assert!((a - b).abs() <= 1e-3 * b.max(1e-6) + 1e-9, "x={x}: {a} vs {b}");
        }
        assert!(exp_neg(1e6) >= 0.0 && exp_neg(1e6) < 1e-8);
        assert_eq!(exp_neg(0.0), 1.0);
    }

    #[test]
    fn colour_conversion_round_trips() {
        for c in [[0.1, 0.5, 0.9], [1.0, 0.0, 0.0], [0.2, 0.2, 0.2], [0.0, 1.0, 0.3]] {
            let (y, b, r) = to_ycc(c);
            let back = from_ycc(y, b, r);
            for k in 0..3 {
                assert!((back[k] - c[k]).abs() < 1e-4, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn noise_is_measured_from_two_frames() {
        let (w, h) = (96, 64);
        let a = flat(w, h, 100.0, 4.0, 1);
        let b = flat(w, h, 100.0, 4.0, 2);
        let s = noise_from_pair(&a, &b);
        assert!((s[0] - 4.0).abs() < 0.5, "measured {s:?}");
        // identical frames have no noise to measure: the floor
        assert_eq!(noise_from_pair(&a, &a)[0], 0.3);
    }

    #[test]
    fn noise_in_flat_areas_is_taken_out_across_frames_and_space() {
        let (w, h) = (128, 96);
        let c = flat(w, h, 90.0, 4.0, 3);
        let others: Vec<Planes> = (10..14).map(|s| flat(w, h, 90.0, 4.0, s)).collect();
        let refs: Vec<&Planes> = others.iter().collect();
        let s = Settings { h2: 0.45, sigma: [4.0, 1.2, 1.2], search_here: 3, search_other: 2 };
        let out = filter(&c, &refs, &s);
        let before = std_of(&c.p[0]);
        let after = std_of(&out.p[0]);
        assert!(after < before * 0.35, "luma noise {before} -> {after}");
        // the mean level is kept
        let mean = out.p[0].iter().sum::<f32>() / out.p[0].len() as f32;
        assert!((mean - 90.0).abs() < 0.5, "mean {mean}");
    }

    #[test]
    fn a_hard_edge_is_kept() {
        let (w, h) = (96, 64);
        let mut c = flat(w, h, 60.0, 3.0, 5);
        for y in 0..h {
            for x in w / 2..w {
                c.p[0][y * w + x] += 120.0;
            }
        }
        let s = Settings { h2: 0.45, sigma: [3.0, 1.0, 1.0], search_here: 3, search_other: 0 };
        let out = filter(&c, &[], &s);
        // a step of 120 stays almost a step: two pixels either side of the edge are close to their levels
        let row = &out.p[0][(h / 2) * w..(h / 2 + 1) * w];
        assert!((row[w / 2 - 2] - 60.0).abs() < 6.0, "left of the edge: {}", row[w / 2 - 2]);
        assert!((row[w / 2 + 1] - 180.0).abs() < 6.0, "right of the edge: {}", row[w / 2 + 1]);
    }

    #[test]
    fn a_moving_object_is_not_smeared_with_the_frames_before_it() {
        // a bright square jumps 40 px between frames: far outside the search, so the frames around it must not blend in
        let (w, h) = (160, 64);
        let mut c = flat(w, h, 50.0, 2.0, 7);
        let mut prev = flat(w, h, 50.0, 2.0, 8);
        let square = |p: &mut Planes, x0: usize| {
            for y in 20..44 {
                for x in x0..x0 + 24 {
                    p.p[0][y * w + x] += 150.0;
                }
            }
        };
        square(&mut c, 90);
        square(&mut prev, 50);
        let s = Settings { h2: 0.45, sigma: [2.0, 0.7, 0.7], search_here: 2, search_other: 2 };
        let out = filter(&c, &[&prev], &s);
        let inside = out.p[0][32 * w + 100];
        assert!((inside - 200.0).abs() < 8.0, "inside the square: {inside}");
        let where_it_was = out.p[0][32 * w + 60];
        assert!((where_it_was - 50.0).abs() < 8.0, "where the square was: {where_it_was}");
    }

    #[test]
    fn odd_sizes_and_missing_frames_are_safe() {
        let s = Settings { h2: 0.45, sigma: [2.0, 1.0, 1.0], search_here: 4, search_other: 3 };
        for (w, h) in [(1, 1), (3, 5), (97, 1), (1, 97), (100, 100)] {
            let c = flat(w, h, 80.0, 3.0, 9);
            let o = flat(w + 1, h, 80.0, 3.0, 10); // another size: ignored
            let out = filter(&c, &[&o], &s);
            assert_eq!((out.w, out.h), (w, h));
            assert!(out.p[0].iter().all(|v| v.is_finite()));
        }
        let empty = Planes { w: 0, h: 0, p: [vec![], vec![], vec![]] };
        assert_eq!(filter(&empty, &[], &s).p[0].len(), 0);
    }

    #[test]
    fn settings_map_to_search_and_strength() {
        assert_eq!(temporal_frames(0), 0);
        assert_eq!(temporal_frames(99), 2);
        assert_eq!(search_radii(0), (0, 1));
        assert_eq!(search_radii(77), (4, 3));
        assert!(strength_h2(0.0) < strength_h2(50.0) && strength_h2(50.0) < strength_h2(100.0));
        assert!(strength_h2(f32::NAN).is_finite() || strength_h2(f32::NAN).is_nan());
    }

    /// Timing of the CPU filter on a 1080p frame (run with `--ignored --nocapture`).
    #[test]
    #[ignore]
    fn timing_1080p() {
        let (w, h) = (1920, 1080);
        let c = flat(w, h, 90.0, 4.0, 3);
        let others: Vec<Planes> = (10..14).map(|s| flat(w, h, 90.0, 4.0, s)).collect();
        let refs: Vec<&Planes> = others.iter().collect();
        for (here, other) in [(0, 1), (2, 1), (3, 2), (4, 3)] {
            let s = Settings { h2: 0.45, sigma: [4.0, 1.2, 1.2], search_here: here, search_other: other };
            let t = std::time::Instant::now();
            let _ = filter(&c, &refs, &s);
            println!("search {here}/{other}: {:?}", t.elapsed());
        }
    }

    /// The real clip frames the exploration used (13 frames of 1920x1080 yuv444p16le in `DENOISE_RAW`): how much
    /// frame-to-frame and spatial noise is left in a flat dark area (run with `--ignored --nocapture`).
    #[test]
    #[ignore]
    fn real_footage_noise_left() {
        let Ok(path) = std::env::var("DENOISE_RAW") else { return };
        let Ok(bytes) = std::fs::read(path) else { return };
        let (w, h) = (1920usize, 1080usize);
        let fsz = w * h * 3 * 2;
        let frames: Vec<Planes> = (0..bytes.len() / fsz)
            .map(|f| {
                let mut p = [vec![0.0f32; w * h], vec![0.0f32; w * h], vec![0.0f32; w * h]];
                for k in 0..3 {
                    for i in 0..w * h {
                        let o = f * fsz + (k * w * h + i) * 2;
                        let v = u16::from_le_bytes([bytes[o], bytes[o + 1]]) as f32 / 257.0;
                        p[k][i] = if k == 0 { v } else { v - 128.0 };
                    }
                }
                Planes { w, h, p }
            })
            .collect();
        assert!(frames.len() >= 8);
        let region = |p: &Planes| -> Vec<f32> {
            let mut v = Vec::new();
            for y in 20..300 {
                for x in 1650..1900 {
                    v.push(p.p[0][y * w + x]);
                }
            }
            v
        };
        let rms_diff = |a: &[f32], b: &[f32]| (a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>() / a.len() as f32).sqrt();
        let spatial = |a: &[f32]| {
            // noise as the std of the difference to the 11x11 mean over the same area (flat area)
            let m = a.iter().sum::<f32>() / a.len() as f32;
            (a.iter().map(|v| (v - m).powi(2)).sum::<f32>() / a.len() as f32).sqrt()
        };
        let orig4 = region(&frames[4]);
        let orig5 = region(&frames[5]);
        println!("original: frame-to-frame {:.3}  spatial {:.3}", rms_diff(&orig4, &orig5), spatial(&orig4));
        let sigma = noise_from_pair(&frames[4], &frames[5]);
        println!("measured noise {sigma:?}");
        for (name, tr, here, other, h2) in
            [("temporal only", 2usize, 0, 1, 0.45f32), ("medium", 2, 3, 2, 0.45), ("strong", 2, 3, 2, 0.9), ("large", 2, 4, 3, 0.9)]
        {
            let run = |c: usize| {
                let refs: Vec<&Planes> = (c - tr..=c + tr).filter(|i| *i != c).map(|i| &frames[i]).collect();
                let s = Settings { h2, sigma, search_here: here, search_other: other };
                let t = std::time::Instant::now();
                let o = filter(&frames[c], &refs, &s);
                (o, t.elapsed())
            };
            let (a, ta) = run(4);
            let (b, _) = run(5);
            let (ra, rb) = (region(&a), region(&b));
            println!("{name}: frame-to-frame {:.3}  spatial {:.3}  ({:?} per frame)", rms_diff(&ra, &rb), spatial(&ra), ta);
        }
    }
}
