//! Opacity masks in a Premiere project.
//!
//! A mask is a sub-component (`SubComponents`, match name `AE.ADBE AEMask`) of the clip's Opacity component. Its parameters, by
//! index: 7 Mask Path, 8 Mask Feather (pixels), 9 Mask Opacity (%), 10 Mask Expansion (pixels), 11 Inverted (a boolean,
//! `ParameterID` 10); 12 to 14 (a small number, 0 and a value that differs per mask) are not known and are left alone.
//!
//! The path is a binary parameter (`ArbVideoComponentParam`, base64; each keyframe of an animated path carries its own copy
//! after its time). What was read from a real project (a feathered, inverted mask on a colour matte, and a hand-keyed one):
//!
//! * a 16-byte header: the bytes `2cin`, a `u32` 2 (the version), a `u32` 0 and the vertex count `n`;
//! * then `n` records of 32 bytes: a `u32` (1 for a smooth vertex, 0 for a corner), six `f32` and a `u32` 1: the vertex, its
//!   incoming handle and its outgoing handle, each an `x, y` pair **as a fraction of the clip's picture** (0 to 1, y down; a
//!   mask may leave the picture) and each handle as a point, not an offset from the vertex. A corner repeats the vertex as both
//!   handles.
//!
//! The header's third field was 0 in every mask seen; nothing says what it is, so every path is read as closed (the way our
//! masks are filled whether they are closed or not).

use filmcraft_geom::Vec2;
use filmcraft_project::{MaskPath, MaskVertex};

const MAGIC: &[u8; 4] = b"2cin";
const HEADER: usize = 16;
const RECORD: usize = 32;
/// More vertices than any hand-drawn mask has (a damaged file must not make a path large).
const MAX_VERTICES: usize = 10_000;

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

fn f32_at(b: &[u8], o: usize) -> Option<f64> {
    let v = f32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?);
    v.is_finite().then_some(f64::from(v))
}

/// The mask path in `b` (a decoded `Mask Path` value) for a picture of `w` by `h` pixels, in those pixels.
pub(crate) fn path_from_blob(b: &[u8], w: f64, h: f64) -> Option<MaskPath> {
    if b.get(..4)? != MAGIC || u32_at(b, 4)? != 2 || !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let n = u32_at(b, 12)? as usize;
    if n == 0 || n > MAX_VERTICES || b.len() < HEADER.checked_add(n.checked_mul(RECORD)?)? {
        return None;
    }
    let mut vertices = Vec::with_capacity(n);
    for i in 0..n {
        let at = HEADER + i * RECORD + 4;
        let f = |k: usize| f32_at(b, at + 4 * k);
        let (p, a, o) = (Vec2::new(f(0)? * w, f(1)? * h), Vec2::new(f(2)? * w, f(3)? * h), Vec2::new(f(4)? * w, f(5)? * h));
        let (t_in, t_out) = (Vec2::new(a.x - p.x, a.y - p.y), Vec2::new(o.x - p.x, o.y - p.y));
        // (a corner has both handles on its vertex)
        vertices.push(if t_in.x.abs() + t_in.y.abs() + t_out.x.abs() + t_out.y.abs() < 1e-9 { MaskVertex::corner(p) } else { MaskVertex { p, t_in, t_out } });
    }
    Some(MaskPath { vertices, closed: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blob of the shape Premiere writes: `(vertex, incoming handle, outgoing handle)` as fractions of the picture.
    pub(crate) fn blob(vertices: &[([f32; 2], [f32; 2], [f32; 2])]) -> Vec<u8> {
        let mut b = Vec::from(*MAGIC);
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&(vertices.len() as u32).to_le_bytes());
        for (v, i, o) in vertices {
            let corner = v == i && v == o;
            b.extend_from_slice(&u32::from(!corner).to_le_bytes());
            for f in [v[0], v[1], i[0], i[1], o[0], o[1]] {
                b.extend_from_slice(&f.to_le_bytes());
            }
            b.extend_from_slice(&1u32.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_path_is_scaled_to_the_picture_and_its_handles_become_offsets() {
        let b = blob(&[([0.5, 0.25], [0.55, 0.25], [0.45, 0.25]), ([1.0, 1.0], [1.0, 1.0], [1.0, 1.0]), ([0.0, 1.0], [0.0, 1.0], [0.0, 1.0])]);
        let p = path_from_blob(&b, 3840.0, 2160.0).expect("a path");
        assert!(p.closed);
        assert_eq!(p.vertices.len(), 3);
        let v = p.vertices[0];
        assert_eq!((v.p.x, v.p.y), (1920.0, 540.0));
        // the incoming handle is on the right of the vertex, the outgoing one on the left, 5 % of the width away
        assert!((v.t_in.x - 192.0).abs() < 0.01 && v.t_in.y.abs() < 1e-6, "{v:?}");
        assert!((v.t_out.x + 192.0).abs() < 0.01 && v.t_out.y.abs() < 1e-6, "{v:?}");
        assert!(p.vertices[1].is_corner() && p.vertices[2].is_corner());
        assert_eq!((p.vertices[1].p.x, p.vertices[1].p.y), (3840.0, 2160.0));
    }

    #[test]
    fn damaged_blobs_are_refused_not_panicked_on() {
        let good = blob(&[([0.1, 0.1], [0.1, 0.1], [0.1, 0.1]), ([0.9, 0.1], [0.9, 0.1], [0.9, 0.1]), ([0.5, 0.9], [0.5, 0.9], [0.5, 0.9])]);
        assert!(path_from_blob(&good, 100.0, 100.0).is_some());
        for cut in 0..good.len() {
            let _ = path_from_blob(&good[..cut], 100.0, 100.0);
        }
        assert!(path_from_blob(&good[..good.len() - 1], 100.0, 100.0).is_none(), "a record cut short");
        let mut wrong = good.clone();
        wrong[0] = b'x';
        assert!(path_from_blob(&wrong, 100.0, 100.0).is_none(), "not a mask path");
        let mut huge = good.clone();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(path_from_blob(&huge, 100.0, 100.0).is_none(), "a vertex count the data cannot hold");
        let mut nan = good.clone();
        nan[20..24].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(path_from_blob(&nan, 100.0, 100.0).is_none(), "a vertex that is not a number");
        assert!(path_from_blob(&good, 0.0, 100.0).is_none() && path_from_blob(&good, f64::NAN, 100.0).is_none());
    }
}
