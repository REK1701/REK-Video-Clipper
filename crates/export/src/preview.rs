//! A small copy of a picture on its way to the encoder, for a host that wants to show where an
//! export has got to. Nothing is copied unless the host asks (`Progress::want_preview`), and the
//! copy is taken from a frame that has been rendered anyway.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use crate::Progress;

/// The box a preview is fitted into.
pub const PREVIEW_WIDTH: u32 = 320;
pub const PREVIEW_HEIGHT: u32 = 180;

/// A straight RGBA8 picture of `width` x `height`, opaque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Progress {
    /// Called by the export with a `width` x `height` frame: `rgba` for SDR, or for HDR the encoded
    /// R'G'B' floats in `hdr` (three per pixel). Does nothing unless a preview was asked for.
    pub(crate) fn offer_preview(&self, width: u32, height: u32, rgba: &[u8], hdr: &[f32]) {
        if !self.want_preview.swap(false, Ordering::Relaxed) {
            return;
        }
        if let Some(p) = shrink(width, height, rgba, hdr) {
            *self.preview.lock().unwrap_or_else(PoisonError::into_inner) = Some(p);
        }
    }
}

/// The frame reduced to fit the preview box (never enlarged). `None` when the buffer is not the size it says.
fn shrink(width: u32, height: u32, rgba: &[u8], hdr: &[f32]) -> Option<Preview> {
    let (w, h) = (u64::from(width), u64::from(height));
    let pixels = w.checked_mul(h).filter(|&n| n > 0)?;
    let sdr = rgba.len() as u64 >= pixels.checked_mul(4)?;
    if !sdr && (hdr.len() as u64) < pixels.checked_mul(3)? {
        return None;
    }
    // the larger of the two reductions fits both sides
    let (box_w, box_h) = (u64::from(PREVIEW_WIDTH), u64::from(PREVIEW_HEIGHT));
    let (out_w, out_h) = if w <= box_w && h <= box_h {
        (w, h)
    } else if w * box_h >= h * box_w {
        (box_w, (h * box_w / w).max(1))
    } else {
        ((w * box_h / h).max(1), box_h)
    };
    let mut out = Vec::with_capacity((out_w * out_h * 4) as usize);
    for y in 0..out_h {
        let sy = (2 * y + 1) * h / (2 * out_h);
        for x in 0..out_w {
            let at = (sy * w + (2 * x + 1) * w / (2 * out_w)) as usize;
            if sdr {
                out.extend_from_slice(rgba.get(at * 4..at * 4 + 3)?);
            } else {
                out.extend(hdr.get(at * 3..at * 3 + 3)?.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
            }
            out.push(255);
        }
    }
    Some(Preview { width: out_w as u32, height: out_h as u32, rgba: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_fitted_into_the_box_and_kept_in_shape() {
        let frame = [10u8, 20, 30, 0].repeat(1920 * 1080);
        let p = shrink(1920, 1080, &frame, &[]).unwrap();
        assert_eq!((p.width, p.height), (320, 180));
        assert_eq!(p.rgba.len(), 320 * 180 * 4);
        assert_eq!(&p.rgba[..4], &[10, 20, 30, 255]);
        let tall = shrink(1080, 1920, &frame, &[]).unwrap();
        assert_eq!((tall.width, tall.height), (101, 180));
        let small = shrink(64, 36, &frame, &[]).unwrap();
        assert_eq!((small.width, small.height), (64, 36));
    }

    #[test]
    fn an_hdr_frame_is_shown_and_a_short_buffer_is_refused() {
        let hdr = [1.5f32, 0.5, -1.0].repeat(16);
        let p = shrink(4, 4, &[], &hdr).unwrap();
        assert_eq!(&p.rgba[..4], &[255, 127, 0, 255]);
        assert_eq!(shrink(4, 4, &[0; 8], &[]), None);
        assert_eq!(shrink(0, 4, &[0; 8], &[]), None);
        assert_eq!(shrink(u32::MAX, u32::MAX, &[0; 8], &[]), None);
    }

    #[test]
    fn nothing_is_copied_unless_asked() {
        let prog = Progress::default();
        let frame = vec![0u8; 8 * 8 * 4];
        prog.offer_preview(8, 8, &frame, &[]);
        assert!(prog.preview.lock().unwrap().is_none());
        prog.want_preview.store(true, Ordering::Relaxed);
        prog.offer_preview(8, 8, &frame, &[]);
        assert!(prog.preview.lock().unwrap().is_some());
        assert!(!prog.want_preview.load(Ordering::Relaxed), "one picture per asking");
    }
}
