//! Solid letters from flat outlines: contours are sorted into outlines and holes, then given
//! depth, a bevel and triangulated caps.
//!
//! The extrusion (`extrude`, its bevel profiles, mitred rings and normals) and the
//! hole-bridging ear-clip triangulation (`triangulate` and its helpers) are adapted from
//! EffectCraft 0.26.0, `crates/model/src/extrude.rs` and `triangulate.rs`,
//! Copyright (c) 2026 ArtCraft Team and the EffectCraft contributors, MIT OR Apache-2.0.
//! Changed here: outlines are told from holes by the direction they wind (font outlines may
//! overlap), meshes keep each triangle's surface, and input sizes are capped.
//!
//! The EffectCraft code is used under the MIT License:
//!
//! Copyright (c) 2026 ArtCraft Team and the EffectCraft contributors
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//! and associated documentation files (the "Software"), to deal in the Software without
//! restriction, including without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
//! Software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or
//! substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//! BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//! NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//!
//! A mesh is in layer space (x right, y down): the front face lies on z = 0 facing the viewer
//! (-z) and the back face at z = depth.

type P = [f64; 2];

/// Most contours of one glyph that are made solid (the smallest are left out past this).
const MAX_CONTOURS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Front,
    Bevel,
    Side,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bevel {
    None,
    Angular,
    Concave,
    Convex,
}

impl Bevel {
    pub fn from_index(i: u32) -> Self {
        match i {
            1 => Bevel::Angular,
            2 => Bevel::Concave,
            3 => Bevel::Convex,
            _ => Bevel::None,
        }
    }
    /// (inset fraction 1 → 0, depth fraction 0 → 1) along the profile at `t` in 0..1.
    fn profile(self, t: f64) -> (f64, f64) {
        let th = t * std::f64::consts::FRAC_PI_2;
        match self {
            Bevel::None | Bevel::Angular => (1.0 - t, t),
            // quarter circle bulging out towards the outline corner
            Bevel::Convex => (1.0 - th.sin(), 1.0 - th.cos()),
            // quarter circle scooped in
            Bevel::Concave => (th.cos(), th.sin()),
        }
    }
    fn steps(self) -> usize {
        match self {
            Bevel::None => 0,
            Bevel::Angular => 1,
            _ => 6,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub triangles: Vec<([u32; 3], Surface)>,
}

impl Mesh {
    fn vertex(&mut self, pos: [f64; 3], n: [f64; 3]) -> u32 {
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
        self.positions.push([pos[0] as f32, pos[1] as f32, pos[2] as f32]);
        self.normals.push([(n[0] / l) as f32, (n[1] / l) as f32, (n[2] / l) as f32]);
        u32::try_from(self.positions.len() - 1).unwrap_or(u32::MAX)
    }
}

/// An outer contour with its holes.
#[derive(Debug)]
pub(super) struct Outline {
    pub outer: Vec<P>,
    pub holes: Vec<Vec<P>>,
}

/// Twice the signed area (positive = counter-clockwise in a y-up frame).
fn signed_area(c: &[P]) -> f64 {
    let n = c.len();
    c.iter().zip(c.iter().cycle().skip(1)).take(n).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum()
}

fn point_in(p: P, c: &[P]) -> bool {
    let mut inside = false;
    let Some(mut b) = c.last().copied() else { return false };
    for &a in c {
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        b = a;
    }
    inside
}

/// Drop points that add nothing: closer than `near` to the one before, or within `flat` of the
/// line through their neighbours. Non-finite points go too.
pub(super) fn simplify(c: &[P], near: f64, flat: f64) -> Vec<P> {
    let mut out: Vec<P> = Vec::with_capacity(c.len());
    for &p in c.iter().filter(|p| p[0].is_finite() && p[1].is_finite()) {
        if out.last().is_none_or(|q| (p[0] - q[0]).hypot(p[1] - q[1]) > near) {
            out.push(p);
        }
    }
    while out.len() > 1
        && let (Some(a), Some(b)) = (out.first(), out.last())
        && (a[0] - b[0]).hypot(a[1] - b[1]) <= near
    {
        out.pop();
    }
    let n = out.len();
    if n < 4 {
        return out;
    }
    let mut kept: Vec<P> = Vec::with_capacity(n);
    for (i, &p) in out.iter().enumerate() {
        let Some(&prev) = kept.last().or(out.last()) else { continue };
        let Some(&next) = out.get((i + 1) % n) else { continue };
        let (dx, dy) = (next[0] - prev[0], next[1] - prev[1]);
        let len = dx.hypot(dy);
        let off = if len > 1e-12 { ((p[0] - prev[0]) * dy - (p[1] - prev[1]) * dx).abs() / len } else { f64::INFINITY };
        // only between its neighbours: the tip of a spike stays
        let between = (p[0] - prev[0]) * dx + (p[1] - prev[1]) * dy > 0.0 && (next[0] - p[0]) * dx + (next[1] - p[1]) * dy > 0.0;
        if off > flat || !between {
            kept.push(p);
        }
    }
    kept
}

/// Cut out the little loops a contour makes where it crosses itself within a few points (faked
/// bold folds inner corners over). A flat fill hides them; solids and bevels would not.
pub(super) fn cut_small_loops(c: &mut Vec<P>) {
    const REACH: usize = 24;
    let mut i = 0;
    while i + 3 < c.len() {
        // the furthest crossing within reach, so nested loops go together
        let hit = (2..=REACH.min(c.len() - i - 2)).rev().find_map(|k| {
            let (&a, &b, &p, &q) = (c.get(i)?, c.get(i + 1)?, c.get(i + k)?, c.get(i + k + 1)?);
            if !crosses(a, b, p, q) {
                return None;
            }
            let (r, s) = ([b[0] - a[0], b[1] - a[1]], [q[0] - p[0], q[1] - p[1]]);
            let den = r[0] * s[1] - r[1] * s[0];
            let t = ((p[0] - a[0]) * s[1] - (p[1] - a[1]) * s[0]) / den;
            Some((i + k, [a[0] + r[0] * t, a[1] + r[1] * t]))
        });
        if let Some((j, x)) = hit
            && x[0].is_finite()
            && x[1].is_finite()
        {
            c.splice(i + 1..=j, [x]);
        }
        i += 1;
    }
}

/// Sort closed contours into outlines and their holes. Outlines wind the way the largest contour
/// does and holes the other way, so parts of a letter that overlap stay solid.
pub(super) fn group_contours(mut cs: Vec<Vec<P>>) -> Vec<Outline> {
    cs.retain(|c| c.len() >= 3 && signed_area(c).abs() > 1e-9);
    cs.sort_by(|a, b| signed_area(b).abs().total_cmp(&signed_area(a).abs()));
    cs.truncate(MAX_CONTOURS);
    let Some(winding) = cs.first().map(|c| signed_area(c) > 0.0) else { return Vec::new() };
    let mut out: Vec<Outline> = Vec::new();
    let mut holes: Vec<Vec<P>> = Vec::new();
    for c in cs {
        if (signed_area(&c) > 0.0) == winding {
            out.push(Outline { outer: c, holes: Vec::new() });
        } else {
            holes.push(c);
        }
    }
    for h in holes {
        let Some(&first) = h.first() else { continue };
        // the smallest outline round it (they are in falling order of area)
        match out.iter().rposition(|o| point_in(first, &o.outer)) {
            Some(i) => {
                if let Some(o) = out.get_mut(i) {
                    o.holes.push(h);
                }
            }
            // a contour that winds backwards with nothing round it is an outline of its own
            None => out.push(Outline { outer: h, holes: Vec::new() }),
        }
    }
    out
}

struct Contour {
    pts: Vec<P>,
    /// Outward unit normal of edge i (pts[i] → pts[i+1]).
    edge_n: Vec<P>,
    /// Mitre offset per vertex (outward, length ≥ 1).
    miter: Vec<P>,
    /// Smooth-shaded vertex (shallow corner).
    smooth: Vec<bool>,
}

fn contour(mut pts: Vec<P>, outer: bool) -> Contour {
    // Outer counter-clockwise (in x/y), holes clockwise: the outward normal is (dy, -dx).
    if (signed_area(&pts) > 0.0) != outer {
        pts.reverse();
    }
    let edge_n: Vec<P> = pts
        .iter()
        .zip(pts.iter().cycle().skip(1))
        .map(|(a, b)| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = dx.hypot(dy).max(1e-12);
            [dy / l, -dx / l]
        })
        .collect();
    let mut miter = Vec::with_capacity(pts.len());
    let mut smooth = Vec::with_capacity(pts.len());
    for (n0, n1) in edge_n.iter().cycle().skip(edge_n.len().saturating_sub(1)).zip(&edge_n) {
        let d = n0[0] * n1[0] + n0[1] * n1[1];
        let s = [n0[0] + n1[0], n0[1] + n1[1]];
        let k = 1.0 + d;
        miter.push(if k < 0.25 {
            // very sharp corner: limit the mitre
            let l = s[0].hypot(s[1]).max(1e-12);
            [s[0] / l * 2.8, s[1] / l * 2.8]
        } else {
            [s[0] / k, s[1] / k]
        });
        smooth.push(d > 0.82); // under about 35 degrees
    }
    Contour { pts, edge_n, miter, smooth }
}

/// Rings of a contour: (inset, z) from the front face to the back face.
fn rings(style: Bevel, bevel: f64, depth: f64) -> Vec<(f64, f64)> {
    let b = bevel.clamp(0.0, depth * 0.5);
    let steps = if b > 1e-9 { style.steps() } else { 0 };
    if steps == 0 {
        return vec![(0.0, 0.0), (0.0, depth)];
    }
    let front: Vec<(f64, f64)> = (0..=steps)
        .map(|k| {
            let (f, g) = style.profile(k as f64 / steps as f64);
            (b * f, b * g)
        })
        .collect();
    let mut out = front.clone();
    for (i, z) in front.into_iter().rev() {
        // no second ring where the walls would have no height
        if out.last().is_none_or(|l| (l.1 - (depth - z)).abs() > 1e-9 || (l.0 - i).abs() > 1e-9) {
            out.push((i, depth - z));
        }
    }
    out
}

/// Most points of an outline with its holes whose bevel is fitted to it; past this it has none.
const MAX_BEVEL_POINTS: usize = 4000;

/// Whether segments a-b and c-d cross (touching does not count).
fn crosses(a: P, b: P, c: P, d: P) -> bool {
    cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0
}

/// How far each point of each contour can be inset, at most `bevel`, without the front face
/// folding over itself: thin strokes and tight curves get a narrower bevel than the rest of the
/// letter. `None` when no bevel can be fitted.
fn fitted(cs: &[Contour], bevel: f64) -> Option<Vec<Vec<f64>>> {
    if cs.iter().map(|c| c.pts.len()).sum::<usize>() > MAX_BEVEL_POINTS {
        return None;
    }
    // every edge as (contour, index of its first point, ends)
    let edges: Vec<(usize, usize, P, P)> =
        cs.iter().enumerate().flat_map(|(ci, c)| c.pts.iter().zip(c.pts.iter().cycle().skip(1)).enumerate().map(move |(i, (&a, &b))| (ci, i, a, b))).collect();
    let mut limits: Vec<Vec<f64>> = Vec::with_capacity(cs.len());
    for (ci, c) in cs.iter().enumerate() {
        let n = c.pts.len();
        let raw: Vec<f64> = c
            .pts
            .iter()
            .zip(&c.miter)
            .enumerate()
            .map(|(i, (&v, &m))| {
                let mut limit = bevel;
                // no more than half way (less a little) to the edge opposite
                let d = [-m[0], -m[1]];
                for &(cj, j, a, b) in &edges {
                    if cj == ci && (j == i || (j + 1) % n == i) {
                        continue;
                    }
                    let e = [b[0] - a[0], b[1] - a[1]];
                    let den = d[0] * e[1] - d[1] * e[0];
                    if den.abs() < 1e-12 {
                        continue;
                    }
                    let w = [a[0] - v[0], a[1] - v[1]];
                    let t = (w[0] * e[1] - w[1] * e[0]) / den;
                    let u = (w[0] * d[1] - w[1] * d[0]) / den;
                    if t > 1e-9 && (0.0..=1.0).contains(&u) {
                        limit = limit.min(t * 0.45);
                    }
                }
                // and not past where an edge beside it would turn back on itself (curve radius)
                for (from, to) in [((i + n - 1) % n, i), (i, (i + 1) % n)] {
                    let (Some(p), Some(q), Some(mp), Some(mq)) = (c.pts.get(from), c.pts.get(to), c.miter.get(from), c.miter.get(to)) else { continue };
                    let e = [q[0] - p[0], q[1] - p[1]];
                    let k = (mq[0] - mp[0]) * e[0] + (mq[1] - mp[1]) * e[1];
                    if k > 1e-12 {
                        limit = limit.min(0.8 * (e[0] * e[0] + e[1] * e[1]) / k);
                    }
                }
                limit.max(0.0)
            })
            .collect();
        // change width gently: each point takes the least of those near it
        limits.push((0..n).map(|i| (0..5).filter_map(|k| raw.get((i + n * 2 + k - 2) % n)).copied().fold(bevel, f64::min)).collect());
    }
    // narrow any part that still crosses
    for _ in 0..8 {
        let moved: Vec<Vec<P>> =
            cs.iter().zip(&limits).map(|(c, l)| c.pts.iter().zip(&c.miter).zip(l).map(|((q, m), &d)| [q[0] - m[0] * d, q[1] - m[1] * d]).collect()).collect();
        let ring: Vec<(usize, usize, P, P)> =
            moved.iter().enumerate().flat_map(|(ci, c)| c.iter().zip(c.iter().cycle().skip(1)).enumerate().map(move |(i, (&a, &b))| (ci, i, a, b))).collect();
        let mut bad: Vec<(usize, usize)> = Vec::new();
        for (x, &(ci, i, a, b)) in ring.iter().enumerate() {
            let (lx, hx) = (a[0].min(b[0]), a[0].max(b[0]));
            for &(cj, j, c, d) in ring.iter().skip(x + 1) {
                if c[0].min(d[0]) <= hx && c[0].max(d[0]) >= lx && crosses(a, b, c, d) {
                    bad.extend([(ci, i), (ci, i + 1), (cj, j), (cj, j + 1)]);
                }
            }
        }
        if bad.is_empty() {
            return Some(limits);
        }
        bad.sort_unstable();
        bad.dedup();
        for (ci, i) in bad {
            if let Some(l) = limits.get_mut(ci) {
                let n = l.len().max(1);
                if let Some(d) = l.get_mut(i % n) {
                    *d *= 0.5;
                }
            }
        }
    }
    None
}

/// Add the solid made from `outline` to `mesh`.
pub(super) fn extrude(mesh: &mut Mesh, outline: &Outline, style: Bevel, bevel: f64, depth: f64) {
    let depth = depth.max(1e-2);
    let mut cs = vec![contour(outline.outer.clone(), true)];
    cs.extend(outline.holes.iter().map(|h| contour(h.clone(), false)));
    let mut rs = rings(style, bevel, depth);
    let widest = rs.iter().map(|r| r.0).fold(0.0, f64::max);
    let limits = if widest > 0.0 { fitted(&cs, widest) } else { None };
    if widest > 0.0 && limits.is_none() {
        rs = rings(Bevel::None, 0.0, depth);
    }
    let curved = matches!(style, Bevel::Concave | Bevel::Convex);
    // positions per contour per ring
    let ring_pos: Vec<Vec<Vec<[f64; 3]>>> = cs
        .iter()
        .enumerate()
        .map(|(ci, c)| {
            let fit = limits.as_ref().and_then(|l| l.get(ci));
            rs.iter()
                .map(|&(inset, z)| {
                    c.pts
                        .iter()
                        .zip(&c.miter)
                        .enumerate()
                        .map(|(i, (q, m))| {
                            // this ring's share of the bevel, of what fits at this point
                            let d = fit.and_then(|f| f.get(i)).map_or(0.0, |&f| if widest > 0.0 { inset / widest * f } else { 0.0 });
                            [q[0] - m[0] * d, q[1] - m[1] * d, z]
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let is_wall = |k: usize| matches!((rs.get(k), rs.get(k + 1)), (Some(a), Some(b)) if (a.0 - b.0).abs() < 1e-12);
    // profile normal (outward weight, z weight) of ring segment k
    let seg_n = |k: usize| -> Option<(f64, f64)> {
        let (&(i0, z0), &(i1, z1)) = (rs.get(k)?, rs.get(k + 1)?);
        let (di, dz) = (i1 - i0, z1 - z0);
        let l = di.hypot(dz).max(1e-12);
        Some((dz / l, di / l))
    };
    // walls and bevels
    for (c, rp) in cs.iter().zip(&ring_pos) {
        let n = c.pts.len();
        for (k, (lower, upper)) in rp.iter().zip(rp.iter().skip(1)).enumerate() {
            let wall = is_wall(k);
            let Some(base) = seg_n(k) else { continue };
            // curved bevels: average with the neighbouring bevel segment at a shared ring
            let blend = |other: Option<usize>| match other.and_then(|o| seg_n(o).map(|s| (o, s))) {
                Some((o, s)) if curved && !wall && !is_wall(o) => (base.0 + s.0, base.1 + s.1),
                _ => base,
            };
            let (pa, pb) = (blend(k.checked_sub(1)), blend(Some(k + 1)));
            for i in 0..n {
                let j = (i + 1) % n;
                let Some(&en) = c.edge_n.get(i) else { continue };
                let vertex_normal = |v: usize| -> P {
                    match (c.smooth.get(v), c.miter.get(v)) {
                        (Some(true), Some(m)) => {
                            let l = m[0].hypot(m[1]).max(1e-12);
                            [m[0] / l, m[1] / l]
                        }
                        _ => en,
                    }
                };
                let (ni, nj) = (vertex_normal(i), vertex_normal(j));
                let nrm = |xy: P, pr: (f64, f64)| [xy[0] * pr.0, xy[1] * pr.0, pr.1];
                let (Some(&li), Some(&lj), Some(&uj), Some(&ui)) = (lower.get(i), lower.get(j), upper.get(j), upper.get(i)) else { continue };
                let ai = mesh.vertex(li, nrm(ni, pa));
                let aj = mesh.vertex(lj, nrm(nj, pa));
                let bj = mesh.vertex(uj, nrm(nj, pb));
                let bi = mesh.vertex(ui, nrm(ni, pb));
                let surface = if wall { Surface::Side } else { Surface::Bevel };
                mesh.triangles.push(([ai, aj, bj], surface));
                mesh.triangles.push(([ai, bj, bi], surface));
            }
        }
    }
    // caps
    let flat = |q: &[f64; 3]| [q[0], q[1]];
    let outer: Vec<P> = ring_pos.first().and_then(|r| r.first()).map(|r| r.iter().map(flat).collect()).unwrap_or_default();
    let holes: Vec<Vec<P>> = ring_pos.iter().skip(1).filter_map(|r| r.first()).map(|r| r.iter().map(flat).collect()).collect();
    let tris = triangulate(&outer, &holes);
    for (front, nz) in [(true, -1.0), (false, 1.0)] {
        let base = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
        for rp in &ring_pos {
            let ring = if front { rp.first() } else { rp.last() };
            for &q in ring.into_iter().flatten() {
                mesh.vertex(q, [0.0, 0.0, nz]);
            }
        }
        let surface = if front { Surface::Front } else { Surface::Back };
        for t in &tris {
            let [a, b, c] = t.map(|i| base.saturating_add(u32::try_from(i).unwrap_or(u32::MAX)));
            mesh.triangles.push((if front { [a, c, b] } else { [a, b, c] }, surface));
        }
    }
}

fn cross(o: P, a: P, b: P) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn in_triangle(p: P, a: P, b: P, c: P) -> bool {
    cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
}

/// Point `i`, which every index made here is within range of.
fn at(pts: &[P], i: usize) -> P {
    pts.get(i).copied().unwrap_or([0.0; 2])
}

/// Triangulate an outer contour with holes. Contours are closed polylines (last point not
/// repeated). Returns triangles as indices into the contours concatenated in order (`outer`,
/// then `holes`), counter-clockwise (y up).
pub(super) fn triangulate(outer: &[P], holes: &[Vec<P>]) -> Vec<[usize; 3]> {
    if outer.len() < 3 {
        return Vec::new();
    }
    let mut pts: Vec<P> = outer.to_vec();
    for h in holes {
        pts.extend_from_slice(h);
    }
    // ring of indices, outer counter-clockwise
    let mut ring: Vec<usize> = (0..outer.len()).collect();
    if signed_area(outer) < 0.0 {
        ring.reverse();
    }
    // holes clockwise, rightmost first
    let mut hs: Vec<Vec<usize>> = Vec::new();
    let mut off = outer.len();
    for h in holes {
        let mut r: Vec<usize> = (off..off + h.len()).collect();
        off += h.len();
        if h.len() < 3 {
            continue;
        }
        if signed_area(h) > 0.0 {
            r.reverse();
        }
        hs.push(r);
    }
    let rightmost = |r: &[usize]| r.iter().map(|&i| at(&pts, i)[0]).fold(f64::NEG_INFINITY, f64::max);
    hs.sort_by(|a, b| rightmost(b).total_cmp(&rightmost(a)));
    for h in hs {
        bridge(&pts, &mut ring, &h);
    }
    ear_clip(&pts, ring)
}

/// Join hole `h` into `ring` through a bridge from the hole's rightmost vertex.
fn bridge(pts: &[P], ring: &mut Vec<usize>, h: &[usize]) {
    let Some((hk, &m)) = h.iter().enumerate().max_by(|a, b| at(pts, *a.1)[0].total_cmp(&at(pts, *b.1)[0])) else { return };
    let mp = at(pts, m);
    let n = ring.len();
    let node = |ring: &[usize], k: usize| ring.get(k % n.max(1)).copied().unwrap_or(0);
    // nearest ring edge hit by the ray +x from M
    let mut best: Option<(f64, usize)> = None;
    for i in 0..n {
        let (a, b) = (at(pts, node(ring, i)), at(pts, node(ring, i + 1)));
        if (a[1] > mp[1]) == (b[1] > mp[1]) && a[1] != mp[1] && b[1] != mp[1] {
            continue;
        }
        if a[1] == b[1] {
            continue;
        }
        let t = (mp[1] - a[1]) / (b[1] - a[1]);
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        let x = a[0] + t * (b[0] - a[0]);
        if x >= mp[0] && best.is_none_or(|(bx, _)| x < bx) {
            best = Some((x, i));
        }
    }
    let Some((x, i)) = best else { return };
    let (a, b) = (node(ring, i), node(ring, i + 1));
    // candidate: the edge end with the larger x
    let mut cand = if at(pts, a)[0] > at(pts, b)[0] { (i, a) } else { ((i + 1) % n, b) };
    let ip = [x, mp[1]];
    // reflex ring vertices inside triangle (M, I, P) block the view: take the one at the
    // smallest angle to the ray (closest on ties)
    let pp = at(pts, cand.1);
    let (t0, t1, t2) = if cross(mp, ip, pp) >= 0.0 { (mp, ip, pp) } else { (mp, pp, ip) };
    let mut best_angle = f64::INFINITY;
    for k in 0..n {
        let v = node(ring, k);
        if v == cand.1 {
            continue;
        }
        let q = at(pts, v);
        let reflex = cross(at(pts, node(ring, k + n - 1)), q, at(pts, node(ring, k + 1))) <= 0.0;
        if reflex && in_triangle(q, t0, t1, t2) {
            let angle = (q[1] - mp[1]).abs().atan2(q[0] - mp[0]);
            let d = (q[0] - mp[0]).hypot(q[1] - mp[1]);
            let cd = (at(pts, cand.1)[0] - mp[0]).hypot(at(pts, cand.1)[1] - mp[1]);
            if angle < best_angle || (angle == best_angle && d < cd) {
                best_angle = angle;
                cand = (k, v);
            }
        }
    }
    let k = cand.0;
    // ring up to k, the hole from M round to M, ring[k] again, the rest
    let mut out = Vec::with_capacity(n + h.len() + 2);
    out.extend(ring.iter().take(k + 1).copied());
    out.extend(h.iter().cycle().skip(hk).take(h.len() + 1).copied());
    out.extend(ring.iter().skip(k).copied());
    *ring = out;
}

fn ear_clip(pts: &[P], mut ring: Vec<usize>) -> Vec<[usize; 3]> {
    let mut tris = Vec::new();
    let mut guard = 0usize;
    let mut i = 0usize;
    while ring.len() > 3 {
        let n = ring.len();
        let ii = i % n;
        let node = |k: usize| ring.get(k % n).copied().unwrap_or(0);
        let (a, b, c) = (node(ii + n - 1), node(ii), node(ii + 1));
        if guard > 2 * n {
            // no ear found (degenerate or self-crossing input): clip anyway to finish
            tris.push([a, b, c]);
            ring.remove(ii);
            guard = 0;
            continue;
        }
        let (pa, pb, pc) = (at(pts, a), at(pts, b), at(pts, c));
        let cr = cross(pa, pb, pc);
        let scale = 1.0 + pa[0].abs() + pa[1].abs() + pc[0].abs() + pc[1].abs();
        // a straight-through vertex is clipped as a zero-area triangle (every contour edge stays,
        // so caps meet walls)
        let straight = cr.abs() <= 1e-12 * scale * scale && (pa[0] - pb[0]) * (pc[0] - pb[0]) + (pa[1] - pb[1]) * (pc[1] - pb[1]) <= 0.0;
        let convex = cr > 0.0 && !straight;
        let mut ear = convex || straight;
        if convex {
            ear = !ring.iter().any(|&v| {
                let q = at(pts, v);
                // bridged duplicates share positions with the ear's corners
                v != a && v != b && v != c && q != pa && q != pb && q != pc && in_triangle(q, pa, pb, pc)
            });
        }
        if ear {
            tris.push([a, b, c]);
            ring.remove(ii);
            guard = 0;
            i = ii.saturating_sub(1);
        } else {
            i = ii + 1;
            guard += 1;
        }
    }
    if let [a, b, c] = ring[..] {
        tris.push([a, b, c]);
    }
    tris
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Vec<P> {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    fn area(tris: &[[usize; 3]], pts: &[P]) -> f64 {
        tris.iter().map(|t| cross(at(pts, t[0]), at(pts, t[1]), at(pts, t[2])).abs() / 2.0).sum()
    }

    #[test]
    fn a_hole_winds_the_other_way_and_overlapping_parts_stay_solid() {
        let outer = square(0.0, 0.0, 10.0);
        let mut hole = square(3.0, 3.0, 4.0);
        hole.reverse();
        let g = group_contours(vec![hole.clone(), outer.clone()]);
        assert_eq!((g.len(), g[0].holes.len()), (1, 1));
        let mut pts = outer.clone();
        pts.extend(hole.clone());
        let t = triangulate(&g[0].outer, &g[0].holes);
        assert!((area(&t, &pts) - 84.0).abs() < 1e-6, "{}", area(&t, &pts));
        // a part that overlaps and winds the same way is not a hole
        let g = group_contours(vec![outer, square(2.0, 2.0, 3.0)]);
        assert_eq!(g.len(), 2);
        assert!(g.iter().all(|o| o.holes.is_empty()));
    }

    #[test]
    fn extrusion_has_every_surface_and_keeps_its_depth() {
        let o = Outline { outer: square(0.0, 0.0, 20.0), holes: Vec::new() };
        for style in [Bevel::None, Bevel::Angular, Bevel::Concave, Bevel::Convex] {
            let mut m = Mesh::default();
            extrude(&mut m, &o, style, 2.0, 12.0);
            let has = |s| m.triangles.iter().any(|t| t.1 == s);
            assert!(has(Surface::Front) && has(Surface::Back) && has(Surface::Side), "{style:?}");
            assert_eq!(has(Surface::Bevel), style != Bevel::None, "{style:?}");
            let z = m.positions.iter().map(|p| p[2]);
            assert_eq!((z.clone().fold(f32::MAX, f32::min), z.fold(f32::MIN, f32::max)), (0.0, 12.0), "{style:?}");
            assert!(m.triangles.iter().all(|t| t.0.iter().all(|&i| (i as usize) < m.positions.len())));
        }
    }

    #[test]
    fn a_bevel_wider_than_the_stroke_is_narrowed_to_fit() {
        // a frame 3 wide asked for a bevel of 10
        let mut hole = square(3.0, 3.0, 24.0);
        hole.reverse();
        let o = Outline { outer: square(0.0, 0.0, 30.0), holes: vec![hole] };
        let mut m = Mesh::default();
        extrude(&mut m, &o, Bevel::Angular, 10.0, 40.0);
        assert!(m.triangles.iter().any(|t| t.1 == Surface::Bevel));
        let front: f64 = m
            .triangles
            .iter()
            .filter(|t| t.1 == Surface::Front)
            .map(|t| {
                let p = t.0.map(|i| [f64::from(m.positions[i as usize][0]), f64::from(m.positions[i as usize][1])]);
                cross(p[0], p[1], p[2]).abs() / 2.0
            })
            .sum();
        // still a frame: something left of the face, and the hole not filled in
        assert!(front > 5.0 && front < 30.0 * 30.0 - 24.0 * 24.0, "{front}");
    }

    #[test]
    fn a_fold_in_a_contour_is_cut_out() {
        // a square whose top right corner overshoots and loops back
        let mut c = vec![[0.0, 0.0], [11.0, 0.0], [11.0, 1.0], [10.0, -1.0], [10.0, 10.0], [0.0, 10.0]];
        cut_small_loops(&mut c);
        assert_eq!(c.len(), 4, "{c:?}");
        assert!(c.iter().all(|p| p[0] <= 10.0 + 1e-9), "{c:?}");
    }

    #[test]
    fn broken_outlines_do_not_panic() {
        let nan = vec![[f64::NAN, 0.0], [1.0, f64::INFINITY], [0.0, 0.0]];
        assert!(simplify(&nan, 0.1, 0.01).len() < 3);
        let bow_tie = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0], [5.0, 5.0]];
        let line = vec![[0.0, 0.0], [5.0, 0.0], [9.0, 0.0]];
        for c in [bow_tie, line, vec![[1.0, 1.0]; 8], Vec::new()] {
            for o in group_contours(vec![c.clone(), c.clone()]) {
                extrude(&mut Mesh::default(), &o, Bevel::Convex, 100.0, 1.0);
            }
            triangulate(&c, std::slice::from_ref(&c));
        }
    }
}
