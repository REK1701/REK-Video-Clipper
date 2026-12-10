//! The built-in surface pictures of 3D text (the owner's own, in `assets/textures`), decoded the
//! first time each is used and kept for the life of the program.

use std::sync::OnceLock;

use filmcraft_color::srgb_to_linear;

/// The pictures in the order of `three_d::TEXTURE_OPTS` after "None".
const FILES: &[&[u8]] = &[
    include_bytes!("../../../../assets/textures/rusted-metal-1.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-2.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-3.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-4.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-5.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-6.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-7.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-8.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-9.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-10.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-11.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-12.jpg"),
    include_bytes!("../../../../assets/textures/rusted-metal-13.jpg"),
    include_bytes!("../../../../assets/textures/stainless-steel-1.jpg"),
    include_bytes!("../../../../assets/textures/stainless-steel-2.jpg"),
    include_bytes!("../../../../assets/textures/stainless-steel-3.jpg"),
    include_bytes!("../../../../assets/textures/stainless-steel-4.jpg"),
    include_bytes!("../../../../assets/textures/stainless-steel-5.jpg"),
    include_bytes!("../../../../assets/textures/weathered-amber-wood.jpg"),
    include_bytes!("../../../../assets/textures/weathered-rustic-wood.jpg"),
];

/// A decoded picture: sRGB bytes, three a pixel.
pub(super) struct Texture {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

/// sRGB byte → linear light.
fn linear_of(v: u8) -> f32 {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))[usize::from(v)]
}

/// Texture `index` of `TEXTURE_OPTS` (0 and unknown ones: none; one that will not decode: none).
pub(super) fn get(index: u32) -> Option<&'static Texture> {
    static CACHE: OnceLock<Vec<OnceLock<Option<Texture>>>> = OnceLock::new();
    let at = usize::try_from(index).ok()?.checked_sub(1)?;
    let bytes = FILES.get(at)?;
    let slots = CACHE.get_or_init(|| FILES.iter().map(|_| OnceLock::new()).collect());
    slots.get(at)?.get_or_init(|| decode(bytes)).as_ref()
}

fn decode(bytes: &[u8]) -> Option<Texture> {
    let r = filmcraft_media::still::decode_raster("texture.jpg", bytes).ok()?;
    let (w, h) = (usize::try_from(r.width).ok()?, usize::try_from(r.height).ok()?);
    if w == 0 || h == 0 || r.rgba.len() < w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let rgb = r.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    Some(Texture { w, h, rgb })
}

impl Texture {
    /// Height over width.
    pub(super) fn aspect(&self) -> f32 {
        self.h as f32 / self.w as f32
    }

    /// The linear colour at `(u, v)`, one picture a unit across and `aspect` units down, mirrored
    /// at every edge so neighbouring copies meet without a seam. Smoothed between pixels.
    pub(super) fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        let mirror = |t: f32| {
            let t = if t.is_finite() { t.rem_euclid(2.0) } else { 0.0 };
            if t > 1.0 { 2.0 - t } else { t }
        };
        let x = mirror(u) * (self.w - 1) as f32;
        let y = mirror(v / self.aspect()) * (self.h - 1) as f32;
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |x: usize, y: usize, c: usize| self.rgb.get((y * self.w + x) * 3 + c).copied().map_or(0.0, linear_of);
        std::array::from_fn(|c| {
            let top = px(x0, y0, c) * (1.0 - fx) + px(x1, y0, c) * fx;
            let bottom = px(x0, y1, c) * (1.0 - fx) + px(x1, y1, c) * fx;
            top * (1.0 - fy) + bottom * fy
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_texture_decodes_and_none_is_none() {
        assert!(get(0).is_none());
        assert!(get(u32::MAX).is_none());
        for i in 1..=FILES.len() as u32 {
            let t = get(i).unwrap_or_else(|| panic!("texture {i}"));
            assert!(t.w >= 512 && t.aspect() > 0.4 && t.aspect() < 1.0, "{i}");
            let c = t.sample(0.3, 0.2);
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        assert_eq!(FILES.len() + 1, filmcraft_project::graphic::three_d::TEXTURE_OPTS.len());
    }

    #[test]
    fn sampling_is_mirrored_and_safe_with_strange_coordinates() {
        let t = get(1).unwrap();
        // mirrored: just past an edge reads just inside it
        let (a, b) = (t.sample(0.98, 0.1), t.sample(1.02, 0.1));
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.05));
        for (u, v) in [(f32::NAN, 0.0), (f32::INFINITY, -1e30), (-7.3, 1e9)] {
            assert!(t.sample(u, v).iter().all(|c| c.is_finite()));
        }
    }
}
