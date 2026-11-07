//! Max Bitrate off (`RateControl::VbrUncapped`).

use crate::common::Yuv;
use filmcraft_h264enc::*;

/// Noisy blocks whose detail changes from frame to frame, so each frame costs a different number of bits.
fn busy_frame(w: usize, h: usize, i: usize) -> Yuv {
    let detail = 1 + (i * 7) % 5;
    let px = |x: usize, y: usize| ((x * 31 + y * 17 + i * 13) ^ (x * y / detail)) as u8;
    let y: Vec<u8> = (0..w * h).map(|k| px(k % w, k / w)).collect();
    Yuv { w, h, y, u: vec![128; w * h / 4], v: vec![128; w * h / 4] }
}

/// Max Bitrate off: `VbrUncapped` encodes without a VBV, so no frame is held back by the buffer limit that `Vbr { max_kbps }` applies.
#[test]
fn uncapped_vbr_encodes_and_never_holds_a_frame_to_a_buffer_limit() {
    let (w, h) = (320usize, 240usize);
    let sizes = |rate: RateControl| -> Vec<usize> {
        let mut c = EncoderConfig::new(w as u32, h as u32, 1, 1);
        c.bframes = 0;
        c.rate = rate;
        let mut enc = Encoder::new(c).unwrap();
        let mut sizes = Vec::new();
        for i in 0..24 {
            let f = busy_frame(w, h, i);
            sizes.extend(enc.encode(&f.frame(), i as i64).unwrap().iter().map(|p| p.data.len()));
        }
        sizes.extend(enc.flush().iter().map(|p| p.data.len()));
        sizes
    };
    let capped = sizes(RateControl::Vbr { target_kbps: 400, max_kbps: 450 });
    let free = sizes(RateControl::VbrUncapped { target_kbps: 400 });
    assert_eq!((capped.len(), free.len()), (24, 24));
    let (big_capped, big_free) = (capped.iter().max().copied().unwrap_or(0), free.iter().max().copied().unwrap_or(0));
    assert!(big_free >= big_capped, "uncapped largest frame {big_free} B, capped {big_capped} B");
    // the average still follows the target: 24 frames at 1 fps and 400 kbit/s is about 1.2 MB
    let total: usize = free.iter().sum();
    assert!((total as f64 * 8.0 / 24.0 / 1000.0 - 400.0).abs() < 400.0 * 0.5, "{total} bytes");
}
