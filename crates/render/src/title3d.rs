//! 3D text: every glyph of a text layer becomes its own solid, which is turned, looked at through
//! a camera facing the middle of the frame, lit and drawn with a depth buffer. Flat text never
//! comes through here.
//!
//! This is the CPU reference renderer. At no turn the front faces lie on the layer plane, where
//! flat text would be, at the same size, so on-canvas editing lines up with them.
//!
//! In a letter animation each solid has a pose of its own (see [`motion`]); what reaches the
//! camera is cut off there.
//!
//! The existing drop shadow (cast by the letters' silhouette) and background box apply behind the
//! letters; fill and strokes belong to flat text and are not used. A character with a fill colour
//! of its own keeps it on its front face.

use filmcraft_color::srgb_to_linear;
use filmcraft_project::graphic::three_d::ThreeD;
use filmcraft_project::graphic::{LayerSpec, TextProps};
use filmcraft_text::raster::{Xform, apply, compose, fill_into, xform_scale};
use filmcraft_text::{Glyph, Layout, Mask, StrokeKind, mask, render};
use rayon::prelude::*;

use crate::graphic_clip::{LayerRaster, layer_matrix, text_layout, xform};
use crate::graphics::premul_linear;
use crate::image::Image;

mod mesh;
mod motion;
mod textures;
use mesh::{Bevel, Mesh, Surface};

/// Past this much text or outline detail the layer is drawn flat.
const MAX_LETTERS: usize = 2000;
const MAX_OUTLINE_POINTS: usize = 200_000;
/// Most points of one contour (finer ones are thinned out), which bounds the triangulation.
const MAX_CONTOUR_POINTS: usize = 1500;
/// The bevel is held under this fraction of the font size, past which thin strokes fold over.
const MAX_BEVEL_OF_SIZE: f64 = 0.035;
/// Output rows drawn at a time (bounds the supersampled buffers).
const BAND: usize = 24;
/// Nearest anything comes to the camera, as a share of its distance to the screen.
const NEAR: f64 = 0.1;

/// One glyph (or underline) as a solid, in layer space.
struct Letter {
    mesh: Mesh,
    /// The style run it was set in (0 = the layer's style).
    run: u16,
    /// What it turns and grows about in a letter animation.
    middle: [f64; 3],
    /// Its place among the letters, for the order they move in.
    place: usize,
}

/// The middle of a mesh's box.
fn middle_of(m: &Mesh) -> [f64; 3] {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in &m.positions {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    std::array::from_fn(|i| if lo[i] <= hi[i] { (f64::from(lo[i]) + f64::from(hi[i])) / 2.0 } else { 0.0 })
}

/// What [`raster`] made of a layer.
pub(crate) enum Drawn {
    /// Drawn as 3D (`None`: nothing of it is on the canvas).
    Done(Option<LayerRaster>),
    /// Too much to build as solids: draw the layer flat.
    TooBig,
}

/// A glyph's contours in layer pixels. `detail` is device pixels per layer pixel.
fn glyph_contours(g: &Glyph, detail: f32) -> Vec<Vec<[f64; 2]>> {
    let plain = Glyph { synth_bold: false, ..*g };
    let mut path = render::glyph_path(&plain, &[detail, 0.0, 0.0, detail, g.x * detail, g.y * detail]);
    if g.synth_bold {
        // faked bold moves each point along its edges: a repeated point (a contour that ends where
        // it began) has no direction and would be flung out as a spike, so repeats go first
        let same = |a: &(f32, f32), b: &(f32, f32)| (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05;
        for c in &mut path.contours {
            c.dedup_by(|a, b| same(a, b));
            while c.len() > 1 && c.first().zip(c.last()).is_some_and(|(a, b)| same(a, b)) {
                c.pop();
            }
        }
        path.embolden(g.size * render::SYNTH_BOLD * detail);
    }
    let k = f64::from(detail);
    path.contours
        .iter()
        .map(|c| {
            let mut c: Vec<[f64; 2]> = c.iter().map(|p| [f64::from(p.0) / k, f64::from(p.1) / k]).collect();
            if g.synth_bold {
                mesh::cut_small_loops(&mut c);
            }
            c
        })
        .collect()
}

fn solid(contours: Vec<Vec<[f64; 2]>>, detail: f32, points: &mut usize, bevel: Bevel, bevel_size: f64, depth: f64) -> Option<Mesh> {
    let near = 0.35 / f64::from(detail);
    let mut thinned = Vec::with_capacity(contours.len());
    for c in contours {
        let mut tol = 1.0;
        let mut s = mesh::simplify(&c, near, near * 0.2);
        while s.len() > MAX_CONTOUR_POINTS && tol < 1e6 {
            tol *= 2.0;
            s = mesh::simplify(&c, near * tol, near * 0.2 * tol);
        }
        *points = points.saturating_add(s.len());
        if *points > MAX_OUTLINE_POINTS {
            return None;
        }
        thinned.push(s);
    }
    let mut m = Mesh::default();
    for o in mesh::group_contours(thinned) {
        mesh::extrude(&mut m, &o, bevel, bevel_size, depth);
    }
    Some(m)
}

/// The solids of a layout, one per glyph so each can later be moved on its own.
fn letters(layout: &Layout, d: &ThreeD, detail: f32) -> Option<Vec<Letter>> {
    if layout.glyphs.len().saturating_add(layout.underlines.len()) > MAX_LETTERS {
        return None;
    }
    let bevel = Bevel::from_index(d.bevel);
    let depth = f64::from(d.depth);
    let bevel_for = |size: f32| f64::from(d.bevel_size).min(f64::from(size) * MAX_BEVEL_OF_SIZE);
    let mut points = 0;
    let mut out = Vec::with_capacity(layout.glyphs.len());
    for g in &layout.glyphs {
        let m = solid(glyph_contours(g, detail), detail, &mut points, bevel, bevel_for(g.size), depth)?;
        if !m.triangles.is_empty() {
            let (middle, place) = (middle_of(&m), out.len());
            out.push(Letter { mesh: m, run: g.run, middle, place });
        }
    }
    // an underline moves with the middle letter
    let halfway = out.len() / 2;
    let size = layout.glyphs.iter().map(|g| g.size).fold(0.0f32, f32::max);
    for (i, u) in layout.underlines.iter().enumerate() {
        let [x0, y0, x1, y1] = u.map(f64::from);
        let rect = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let m = solid(vec![rect], detail, &mut points, bevel, bevel_for(size).min((y1 - y0) * 0.3), depth)?;
        let middle = middle_of(&m);
        out.push(Letter { mesh: m, run: layout.underline_runs.get(i).copied().unwrap_or(0), middle, place: halfway });
    }
    Some(out)
}

/// Where the layer's points go: turned about the middle of the text block, placed by the layer's
/// own transform, then seen by the camera.
struct Camera {
    pivot: [f64; 3],
    tilt: (f64, f64),
    swivel: (f64, f64),
    /// Layer plane → frame.
    layer: filmcraft_geom::Affine,
    z_scale: f64,
    /// The whole title moved away from the viewer, layer pixels.
    away: f64,
    /// The point of the frame the camera faces.
    centre: [f64; 2],
    /// Distance from the camera to the screen plane (`None`: no perspective).
    distance: Option<f64>,
    /// Frame → device pixels.
    device: Xform,
}

/// A vertex ready to be drawn.
#[derive(Clone, Copy)]
struct Vertex {
    /// Device position.
    x: f32,
    y: f32,
    /// Larger is nearer; linear across the screen. With perspective it is 1 / w.
    near: f32,
    /// Position in frame space (z away from the viewer).
    p: [f32; 3],
    n: [f32; 3],
    /// Where on the texture it is.
    uv: [f32; 2],
}

impl Camera {
    fn turn(&self, v: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = v;
        let (st, ct) = self.tilt;
        let (y, z) = (y * ct + z * st, -y * st + z * ct);
        let (ss, cs) = self.swivel;
        let (x, z) = (x * cs - z * ss, x * ss + z * cs);
        [x, y, z]
    }

    /// A point of the layer (and its normal) in frame space, z away from the viewer.
    fn place(&self, pos: [f64; 3], normal: [f64; 3]) -> Placed {
        let rel: [f64; 3] = std::array::from_fn(|i| pos[i] - self.pivot[i]);
        let t = self.turn(rel);
        let (x, y, z) = (t[0] + self.pivot[0], t[1] + self.pivot[1], (t[2] + self.pivot[2] + self.away) * self.z_scale);
        let a = &self.layer;
        // normals go by the inverse transpose of the same transform
        let n = self.turn(normal);
        let det = a.a * a.d - a.b * a.c;
        let n = [(a.d * n[0] - a.b * n[1]) / det, (-a.c * n[0] + a.a * n[1]) / det, n[2] / self.z_scale];
        Placed { p: [a.a * x + a.c * y + a.e, a.b * x + a.d * y + a.f, z], n, uv: [0.0; 2] }
    }

    /// The least z that can be seen (`None`: no perspective, everything can).
    fn nearest(&self) -> Option<f64> {
        self.distance.map(|d| d * (NEAR - 1.0))
    }

    /// Through the camera onto the device.
    fn project(&self, q: &Placed) -> Option<Vertex> {
        let [fx, fy, z] = q.p;
        let (sx, sy, near) = match self.distance {
            Some(dist) => {
                let w = (dist + z) / dist;
                // at or behind the camera
                if w.is_nan() || w <= NEAR * 0.5 {
                    return None;
                }
                (self.centre[0] + (fx - self.centre[0]) / w, self.centre[1] + (fy - self.centre[1]) / w, 1.0 / w)
            }
            None => (fx, fy, -z),
        };
        let n = q.n;
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len <= 0.0 || !len.is_finite() {
            return None;
        }
        let (dx, dy) = apply(&self.device, sx as f32, sy as f32);
        (dx.is_finite() && dy.is_finite() && near.is_finite()).then_some(Vertex {
            x: dx,
            y: dy,
            near: near as f32,
            p: [fx as f32, fy as f32, z as f32],
            n: n.map(|v| (v / len) as f32),
            uv: q.uv.map(|v| v as f32),
        })
    }

    /// The part of a triangle that is not too near the camera, as a polygon.
    fn cut(&self, tri: [Placed; 3], least: f64) -> Vec<Placed> {
        let mut out = Vec::with_capacity(4);
        for i in 0..3 {
            let (a, b) = (tri[i], tri[(i + 1) % 3]);
            let (ina, inb) = (a.p[2] >= least, b.p[2] >= least);
            if ina {
                out.push(a);
            }
            if ina != inb {
                let u = ((least - a.p[2]) / (b.p[2] - a.p[2])).clamp(0.0, 1.0);
                let mix = |x: [f64; 3], y: [f64; 3]| std::array::from_fn(|k| x[k] + (y[k] - x[k]) * u);
                let uv = std::array::from_fn(|k| a.uv[k] + (b.uv[k] - a.uv[k]) * u);
                out.push(Placed { p: mix(a.p, b.p), n: mix(a.n, b.n), uv });
            }
        }
        out
    }
}

/// A point in frame space.
#[derive(Clone, Copy)]
struct Placed {
    p: [f64; 3],
    n: [f64; 3],
    uv: [f64; 2],
}

#[derive(Clone, Copy)]
struct Triangle {
    v: [Vertex; 3],
    /// Surface colour, linear.
    color: [f32; 3],
    /// 1 = solid.
    alpha: f32,
    /// How bright the texture is on this surface (the sides are darker).
    tex_shade: f32,
}

type V3 = [f32; 3];

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 1e-12 { a.map(|v| v / l) } else { [0.0, 0.0, -1.0] }
}

/// The lights, ready to shade with.
struct Lighting {
    /// (direction towards the light, linear colour × strength)
    lights: [(V3, V3); 2],
    ambient: f32,
    exponent: f32,
    /// Peak of the highlight.
    gloss: f32,
    /// Where the camera is (`None`: it looks straight along z).
    eye: Option<V3>,
    perspective: bool,
    /// How much the surfaces mirror the studio around them, 0 … 1.
    metal: f32,
    roughness: f32,
    /// The colour of the light the studio is lit with (linear).
    studio: V3,
    texture: Option<&'static textures::Texture>,
    texture_amount: f32,
}

/// How bright the studio around a 3D title is in direction `r` (y down, z away from the viewer): a
/// bright ceiling, a dark floor, a glowing horizon and two tall soft boxes either side. Rougher
/// surfaces see it more blurred.
fn studio(r: V3, roughness: f32) -> f32 {
    let up = (-r[1]).clamp(-1.0, 1.0);
    let side = r[0].atan2(-r[2]);
    let soft = 0.03 + 0.4 * roughness;
    let sky = 0.35 + 0.65 * up.max(0.0);
    let floor = 0.04 + 0.06 * (1.0 + up).max(0.0);
    let k = ((up + soft) / (2.0 * soft)).clamp(0.0, 1.0);
    let k = k * k * (3.0 - 2.0 * k);
    let mut v = floor + (sky - floor) * k;
    let width = 0.12 + 0.8 * roughness;
    v += 0.6 * (-(up / (0.08 + width * 0.5)).powi(2)).exp();
    if up > -0.15 {
        for at in [-0.9f32, 0.9] {
            v += 1.6 * (-((side - at) / width).powi(2)).exp();
        }
    }
    v.clamp(0.0, 3.0)
}

impl Lighting {
    fn new(d: &ThreeD, eye: Option<V3>) -> Self {
        let lights = d.lights.map(|l| {
            let (sa, ca) = l.angle.to_radians().sin_cos();
            let (sh, ch) = l.height.to_radians().sin_cos();
            // angle clockwise from the top of the screen (y down); height towards the viewer (-z)
            let dir = [sa * ch, -ca * ch, -sh];
            let c = [0, 1, 2].map(|i| srgb_to_linear(l.color[i]) * l.strength);
            (dir, c)
        });
        let exponent = 2.0f32.powf(1.0 + 10.0 * (1.0 - d.roughness));
        let gloss = d.shine * ((exponent + 8.0) / 32.0).min(4.0);
        // the studio is lit by the same lights: dim lights, dim reflections
        let mut studio = [d.ambient; 3];
        for (_, c) in &lights {
            for i in 0..3 {
                studio[i] += c[i] * 0.5;
            }
        }
        let texture = textures::get(d.texture).filter(|_| d.texture_amount > 0.0);
        Lighting {
            lights,
            ambient: d.ambient,
            exponent,
            gloss,
            perspective: eye.is_some(),
            eye,
            metal: d.metal.clamp(0.0, 1.0),
            roughness: d.roughness.clamp(0.0, 1.0),
            studio: studio.map(|v| v.clamp(0.0, 1.5)),
            texture,
            texture_amount: d.texture_amount.clamp(0.0, 1.0),
        }
    }

    /// The surface colour at texture point `uv`: the colour, with as much of the texture over it as asked.
    fn base(&self, color: V3, uv: [f32; 2], tex_shade: f32) -> V3 {
        let Some(tex) = self.texture else { return color };
        let c = tex.sample(uv[0], uv[1]);
        let a = self.texture_amount;
        std::array::from_fn(|i| color[i] * (1.0 - a) + c[i] * tex_shade * a)
    }

    fn shade(&self, base: V3, p: V3, n: V3) -> V3 {
        let view = match self.eye {
            Some(e) => unit([e[0] - p[0], e[1] - p[1], e[2] - p[2]]),
            None => [0.0, 0.0, -1.0],
        };
        let mut n = unit(n);
        // a surface seen from behind its normal is lit from the side we see
        if dot(n, view) < 0.0 {
            n = n.map(|v| -v);
        }
        // metal shows little colour of its own in the light; it mirrors, tinted by its colour
        let m = self.metal;
        let diffuse = 1.0 - 0.85 * m;
        let mut out = base.map(|c| c * self.ambient * diffuse);
        for (dir, color) in &self.lights {
            let lambert = dot(n, *dir).max(0.0);
            if lambert <= 0.0 {
                continue;
            }
            let half = unit([dir[0] + view[0], dir[1] + view[1], dir[2] + view[2]]);
            let spec = if self.gloss > 0.0 { self.gloss * dot(n, half).max(0.0).powf(self.exponent) } else { 0.0 };
            for i in 0..3 {
                let highlight = spec * (1.0 - m + m * base[i]);
                out[i] += (base[i] * diffuse + highlight) * color[i] * lambert;
            }
        }
        if m > 0.0 {
            // the direction the surface mirrors: the view reflected about the normal
            let back = [-view[0], -view[1], -view[2]];
            let k = 2.0 * dot(n, back);
            let r = [back[0] - k * n[0], back[1] - k * n[1], back[2] - k * n[2]];
            let env = studio(r, self.roughness);
            for i in 0..3 {
                out[i] += m * base[i] * env * self.studio[i];
            }
        }
        out.map(|v| v.clamp(0.0, 1.0))
    }
}

/// Barycentric weights of device point (x, y) in `t`.
fn weights(t: &Triangle, x: f32, y: f32) -> V3 {
    let [a, b, c] = &t.v;
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if area == 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let w1 = ((x - a.x) * (c.y - a.y) - (y - a.y) * (c.x - a.x)) / area;
    let w2 = ((b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x)) / area;
    [1.0 - w1 - w2, w1, w2]
}

/// Draw `tris` into premultiplied linear RGBA `px` of `w` pixels a row whose pixel (0, 0) is
/// device pixel `origin`, with `ss` × `ss` samples a pixel.
fn draw(px: &mut [f32], w: usize, origin: (i32, i32), ss: usize, tris: &[Triangle], light: &Lighting) {
    if w == 0 {
        return;
    }
    let h = px.len() / (4 * w);
    // which triangles reach each band
    let mut bands: Vec<Vec<u32>> = vec![Vec::new(); h.div_ceil(BAND)];
    for (i, t) in tris.iter().enumerate() {
        let lo = t.v.iter().map(|v| v.y).fold(f32::MAX, f32::min) - origin.1 as f32;
        let hi = t.v.iter().map(|v| v.y).fold(f32::MIN, f32::max) - origin.1 as f32;
        if hi < 0.0 || lo >= h as f32 {
            continue;
        }
        let (first, last) = (lo.max(0.0) as usize / BAND, (hi.max(0.0) as usize).min(h.saturating_sub(1)) / BAND);
        let Ok(i) = u32::try_from(i) else { break };
        for b in bands.iter_mut().take(last + 1).skip(first) {
            b.push(i);
        }
    }
    px.par_chunks_mut(4 * w * BAND).zip(bands.par_iter()).enumerate().for_each(|(band, (out, list))| {
        if list.is_empty() {
            return;
        }
        let rows = out.len() / (4 * w);
        let (sw, sh) = (w * ss, rows * ss);
        let step = 1.0 / ss as f32;
        let left = origin.0 as f32;
        let top = origin.1 as f32 + (band * BAND) as f32;
        let mut depth = vec![f32::NEG_INFINITY; sw * sh];
        let mut hit = vec![u32::MAX; sw * sh];
        // the nearest see-through surface of each sample (a fading letter), over the solid ones
        let faded = list.iter().any(|&i| tris.get(i as usize).is_some_and(|t| t.alpha < 1.0));
        let mut faded_depth = vec![f32::NEG_INFINITY; if faded { sw * sh } else { 0 }];
        let mut faded_hit = vec![u32::MAX; if faded { sw * sh } else { 0 }];
        for &i in list {
            let Some(t) = tris.get(i as usize) else { continue };
            // in sample units from the band's corner, sample centres at half integers
            let q = t.v.map(|v| (f64::from((v.x - left) * ss as f32), f64::from((v.y - top) * ss as f32)));
            let area = (q[1].0 - q[0].0) * (q[2].1 - q[0].1) - (q[1].1 - q[0].1) * (q[2].0 - q[0].0);
            if area.abs() < 1e-9 {
                continue;
            }
            let sign = area.signum();
            // edge i: a x + b y + c >= 0 inside
            let edges = [(q[0], q[1]), (q[1], q[2]), (q[2], q[0])].map(|(p0, p1)| {
                let a = (p0.1 - p1.1) * sign;
                let b = (p1.0 - p0.0) * sign;
                (a, b, -(a * p0.0 + b * p0.1))
            });
            // depth is linear across the triangle
            let dn = [f64::from(t.v[1].near - t.v[0].near), f64::from(t.v[2].near - t.v[0].near)];
            let gx = (dn[0] * (q[2].1 - q[0].1) - dn[1] * (q[1].1 - q[0].1)) / area;
            let gy = (dn[1] * (q[1].0 - q[0].0) - dn[0] * (q[2].0 - q[0].0)) / area;
            let y_lo = q.iter().map(|p| p.1).fold(f64::MAX, f64::min);
            let y_hi = q.iter().map(|p| p.1).fold(f64::MIN, f64::max);
            let y0 = (y_lo - 0.5).ceil().max(0.0) as usize;
            let y1 = ((y_hi - 0.5).floor() + 1.0).clamp(0.0, sh as f64) as usize;
            for sy in y0..y1 {
                let y = sy as f64 + 0.5;
                let (mut from, mut to) = (0.0f64, sw as f64);
                for (a, b, c) in edges {
                    // a hair of slack so neighbours leave no crack between them
                    let rest = b * y + c + 1e-6 * (a.abs() + b.abs());
                    if a > 1e-12 {
                        from = from.max(-rest / a);
                    } else if a < -1e-12 {
                        to = to.min(-rest / a);
                    } else if rest < 0.0 {
                        to = -1.0;
                    }
                }
                let x0 = (from - 0.5).ceil().max(0.0) as usize;
                let x1 = ((to - 0.5).floor() + 1.0).clamp(0.0, sw as f64) as usize;
                for sx in x0..x1 {
                    let near = (f64::from(t.v[0].near) + gx * (sx as f64 + 0.5 - q[0].0) + gy * (y - q[0].1)) as f32;
                    let k = sy * sw + sx;
                    let (at_depth, at_hit) = if t.alpha < 1.0 { (&mut faded_depth, &mut faded_hit) } else { (&mut depth, &mut hit) };
                    if let (Some(d), Some(h)) = (at_depth.get_mut(k), at_hit.get_mut(k))
                        && near > *d
                    {
                        *d = near;
                        *h = i;
                    }
                }
            }
        }
        // shade what is seen, then average the samples of each pixel
        let share = 1.0 / (ss * ss) as f32;
        // the colour of triangle `i` at device point (x, y), and how solid it is
        let seen = |i: u32, x: f32, y: f32| -> Option<(V3, f32)> {
            let t = tris.get(i as usize)?;
            let mut b = weights(t, x, y).map(|v| v.clamp(0.0, 1.0));
            if light.perspective {
                b = [b[0] * t.v[0].near, b[1] * t.v[1].near, b[2] * t.v[2].near];
            }
            let sum = (b[0] + b[1] + b[2]).max(1e-12);
            let mix = |f: fn(&Vertex) -> V3| -> V3 {
                let v = [f(&t.v[0]), f(&t.v[1]), f(&t.v[2])];
                [0, 1, 2].map(|c| (v[0][c] * b[0] + v[1][c] * b[1] + v[2][c] * b[2]) / sum)
            };
            let uv = [0, 1].map(|c| (t.v[0].uv[c] * b[0] + t.v[1].uv[c] * b[1] + t.v[2].uv[c] * b[2]) / sum);
            let base = light.base(t.color, uv, t.tex_shade);
            Some((light.shade(base, mix(|v| v.p), mix(|v| v.n)), t.alpha))
        };
        for sy in 0..sh {
            let y = top + (sy as f32 + 0.5) * step;
            for sx in 0..sw {
                let k = sy * sw + sx;
                let x = left + (sx as f32 + 0.5) * step;
                let mut sample = hit.get(k).and_then(|&i| seen(i, x, y)).map_or([0.0; 4], |(c, _)| [c[0], c[1], c[2], 1.0]);
                if faded
                    && faded_depth.get(k).zip(depth.get(k)).is_some_and(|(f, s)| f > s)
                    && let Some((c, a)) = faded_hit.get(k).and_then(|&i| seen(i, x, y))
                {
                    for (j, v) in sample.iter_mut().enumerate() {
                        *v = c.get(j).copied().unwrap_or(1.0) * a + *v * (1.0 - a);
                    }
                }
                if sample[3] <= 0.0 {
                    continue;
                }
                let at = ((sy / ss) * w + sx / ss) * 4;
                if let Some(p) = out.get_mut(at..at + 4) {
                    for (o, v) in p.iter_mut().zip(sample) {
                        *o += v * share;
                    }
                }
            }
        }
    });
}

fn over(dst: &mut [f32], src: &[f32]) {
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        let k = 1.0 - s[3];
        for i in 0..4 {
            d[i] = s[i] + d[i] * k;
        }
    }
}

fn over_color(px: &mut [f32], m: &Mask, c: [f32; 4]) {
    for (p, &a) in px.as_chunks_mut::<4>().0.iter_mut().zip(&m.a) {
        if a > 0.0 {
            let k = 1.0 - c[3] * a;
            for i in 0..4 {
                p[i] = c[i] * a + p[i] * k;
            }
        }
    }
}

/// Rasterise a 3D text layer with layer→device transform `m`, clipped to a `cw`×`ch` canvas.
pub(crate) fn raster(spec: &LayerSpec, text: &TextProps, d: &ThreeD, m: &Xform, cw: usize, ch: usize) -> Drawn {
    let nothing = Drawn::Done(None);
    let layout = text_layout(text);
    let scale = xform_scale(m);
    if (layout.glyphs.is_empty() && layout.underlines.is_empty()) || !scale.is_finite() || scale <= 1e-6 {
        return nothing;
    }
    let layer = layer_matrix(spec);
    let det = layer.a * layer.d - layer.b * layer.c;
    if !det.is_finite() || det.abs() <= 1e-12 {
        return nothing;
    }
    // frame → device = (layer → device) after (frame → layer)
    let back = [
        layer.d / det,
        -layer.b / det,
        -layer.c / det,
        layer.a / det,
        (layer.c * layer.f - layer.d * layer.e) / det,
        (layer.b * layer.e - layer.a * layer.f) / det,
    ];
    let device = compose(m, &back.map(|v| v as f32));
    let layer_scale = xform_scale(&xform(&layer));
    let detail = (scale).clamp(0.25, 8.0);
    let Some(letters) = letters(&layout, d, detail) else { return Drawn::TooBig };

    let (fw, fh) = (f64::from(d.frame[0].max(1)), f64::from(d.frame[1].max(1)));
    let centre = [fw * (0.5 + f64::from(d.view[0])), fh * (0.5 + f64::from(d.view[1]))];
    let half_fov = f64::from(d.perspective).to_radians() / 2.0;
    let distance = (d.perspective > 0.1).then(|| fh / 2.0 / half_fov.tan());
    let b = layout.bounds.map(f64::from);
    let camera = Camera {
        pivot: [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0, f64::from(d.depth) / 2.0],
        tilt: f64::from(d.tilt).to_radians().sin_cos(),
        swivel: f64::from(d.swivel).to_radians().sin_cos(),
        layer,
        z_scale: f64::from(layer_scale).max(1e-6),
        away: f64::from(d.distance),
        centre,
        distance,
        device,
    };

    // the texture lies over the whole text block, one picture across it at 100 %
    let tile = ((b[2] - b[0]).max(b[3] - b[1]).max(1.0) * f64::from(d.texture_scale)).max(1e-3);
    let uv_of = |p: [f64; 3], n: [f64; 3]| -> [f64; 2] {
        let (x, y, z) = ((p[0] - b[0]) / tile, (p[1] - b[1]) / tile, p[2] / tile);
        let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
        if az >= ax.max(ay) {
            [x, y]
        } else if ax > ay {
            [y, z]
        } else {
            [x, z]
        }
    };
    let linear = |c: [f32; 4]| [0, 1, 2].map(|i| srgb_to_linear(c[i]));
    let (front, bevel, side) = (linear(d.front), linear(d.bevel_color), linear(d.side));
    let mut tris: Vec<Triangle> = Vec::new();
    let count = letters.iter().map(|l| l.place + 1).max().unwrap_or(0);
    let least = camera.nearest();
    for letter in &letters {
        let own = usize::from(letter.run).checked_sub(1).and_then(|i| text.runs.get(i)).and_then(|(_, s)| s.fill).map(linear);
        let pose = motion::pose(&d.letters, letter.place, count);
        let alpha = pose.map_or(1.0, |p| p.opacity);
        if alpha <= 0.002 {
            continue;
        }
        let placed: Vec<Placed> = letter
            .mesh
            .positions
            .iter()
            .zip(&letter.mesh.normals)
            .map(|(p, n)| {
                let (mut p, mut n) = (p.map(f64::from), n.map(f64::from));
                // the texture stays on the letter as it moves
                let uv = uv_of(p, n);
                if let Some(pose) = &pose {
                    (p, n) = (pose.point(p, letter.middle), pose.rotate(n));
                }
                Placed { uv, ..camera.place(p, n) }
            })
            .collect();
        let verts: Vec<Option<Vertex>> = placed.iter().map(|q| camera.project(q)).collect();
        for (idx, surface) in &letter.mesh.triangles {
            let (color, tex_shade) = match surface {
                Surface::Front => (own.unwrap_or(front), 1.0),
                Surface::Bevel => (bevel, 0.92),
                Surface::Side | Surface::Back => (side, 0.7),
            };
            let idx = idx.map(|i| i as usize);
            let [Some(a), Some(b), Some(c)] = idx.map(|i| placed.get(i).copied()) else { continue };
            match least {
                // a letter flying past the camera: only what is still in front of it
                Some(least) if [a, b, c].iter().any(|q| q.p[2] < least) => {
                    let cut: Vec<Vertex> = camera.cut([a, b, c], least).iter().filter_map(|q| camera.project(q)).collect();
                    for pair in cut.windows(2).skip(1) {
                        if let (Some(&first), [second, third]) = (cut.first(), pair) {
                            tris.push(Triangle { v: [first, *second, *third], color, alpha, tex_shade });
                        }
                    }
                }
                _ => {
                    let [Some(a), Some(b), Some(c)] = idx.map(|i| verts.get(i).copied().flatten()) else { continue };
                    tris.push(Triangle { v: [a, b, c], color, alpha, tex_shade });
                }
            }
        }
    }
    if tris.is_empty() {
        return nothing;
    }

    // the room needed: the solids, the background box and the shadow, clipped to the canvas
    let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut grow = |x: f32, y: f32| bb = [bb[0].min(x), bb[1].min(y), bb[2].max(x), bb[3].max(y)];
    for t in &tris {
        t.v.iter().for_each(|v| grow(v.x, v.y));
    }
    let ap = &spec.appearance;
    let lb = layout.bounds;
    let background =
        ap.background.map(|(c, pad, r)| (filmcraft_text::Path::round_rect(lb[0] - pad, lb[1] - pad, lb[2] + pad, lb[3] + pad, r).transformed(m), c));
    if let Some((path, _)) = &background
        && let Some(p) = path.bounds()
    {
        grow(p.0, p.1);
        grow(p.2, p.3);
    }
    let mut margin = 1.0f32;
    let mut shadow_offset = (0.0f32, 0.0f32);
    if let Some(sh) = &ap.shadow {
        // the offset is in layer space, so it turns and scales with the layer
        shadow_offset = (m[0] * sh.offset.0 + m[2] * sh.offset.1, m[1] * sh.offset.0 + m[3] * sh.offset.1);
        let spread = (sh.size + sh.blur) * scale + 2.0;
        bb = [
            bb[0].min(bb[0] + shadow_offset.0 - spread),
            bb[1].min(bb[1] + shadow_offset.1 - spread),
            bb[2].max(bb[2] + shadow_offset.0 + spread),
            bb[3].max(bb[3] + shadow_offset.1 + spread),
        ];
        // keep enough room round the canvas for the blur to read what is just outside it
        margin = (sh.blur + sh.size) * scale + shadow_offset.0.abs().max(shadow_offset.1.abs()) + 2.0;
    }
    let x0 = (bb[0] - 1.0).floor().max(-margin) as i32;
    let y0 = (bb[1] - 1.0).floor().max(-margin) as i32;
    let x1 = (bb[2] + 1.0).ceil().min(cw as f32 + margin) as i32;
    let y1 = (bb[3] + 1.0).ceil().min(ch as f32 + margin) as i32;
    if x1 <= x0 || y1 <= y0 || x1 <= 0 || y1 <= 0 || x0 >= cw as i32 || y0 >= ch as i32 {
        return nothing;
    }
    let (w, h) = (x1.saturating_sub(x0) as usize, y1.saturating_sub(y0) as usize);
    let Some(area) = w.checked_mul(h).filter(|a| *a <= 64 << 20) else { return nothing };
    // fewer samples a pixel for very large pictures
    let samples = |s: usize| area.saturating_mul(s * s) <= 48 << 20;
    let ss = if samples(3) {
        3
    } else if samples(2) {
        2
    } else {
        1
    };

    let eye = distance.map(|dist| [centre[0] as f32, centre[1] as f32, -dist as f32]);
    let mut solids = vec![0.0f32; area * 4];
    draw(&mut solids, w, (x0, y0), ss, &tris, &Lighting::new(d, eye));

    let bg = background.map(|(path, c)| {
        let mut bm = Mask::new(w, h);
        fill_into(&path, &mut bm, -x0 as f32, -y0 as f32);
        (bm, c)
    });
    let mut px = vec![0.0f32; area * 4];
    if let Some(sh) = &ap.shadow {
        let mut u = Mask::new(w, h);
        u.a.iter_mut().zip(solids.as_chunks::<4>().0).for_each(|(a, p)| *a = p[3].min(1.0));
        if let Some((bm, _)) = &bg {
            u.max_with(bm);
        }
        if sh.size > 0.0 {
            u = mask::stroke(&u, sh.size * scale, StrokeKind::Outer);
        }
        let u = mask::offset(&u, shadow_offset.0.round() as i32, shadow_offset.1.round() as i32);
        let u = mask::blur(&u, sh.blur * scale / 3.0);
        over_color(&mut px, &u, premul_linear(sh.color));
    }
    if let Some((bm, c)) = &bg {
        over_color(&mut px, bm, premul_linear(*c));
    }
    over(&mut px, &solids);
    let op = spec.transform.opacity;
    if op < 1.0 {
        px.iter_mut().for_each(|v| *v *= op);
    }
    Drawn::Done(Some(LayerRaster { x: x0, y: y0, img: Image { w, h, px } }))
}

#[cfg(test)]
mod tests;
