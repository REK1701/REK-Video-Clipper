//! The adaptive hybrid transform of E-AC-3 (ATSC A/52 Annex E; ETSI TS 102 366 §E.2.4). For a
//! steady signal a channel (or the coupling or LFE channel) sends all six blocks of a syncframe at
//! once, transformed across the blocks by a DCT: each bin's six values are one vector looked up in
//! a table (small allocations) or six gain-adaptively quantized words (large ones). They are read
//! where the first block's mantissas would be; later blocks send none for that channel.

use std::sync::OnceLock;

use crate::aht_tables::VQ;
use crate::{Bits, Error, Result};

/// Exponent sets that can use it: channels 0-4, LFE (5) and coupling (6), as the decoder numbers them.
const SETS: usize = 7;

/// High efficiency bit allocation pointers (Table E.2.1).
pub(crate) const HEBAPTAB: [u8; 64] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 8, 8, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15, 15, 15, 16, 16, 16,
    16, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 18, 18, 19, 19, 19, 19, 19, 19, 19, 19, 19,
];

/// Index bits of the vector quantizers, hebap 1-7 (Table E.2.2).
const VQ_BITS: [u32; 7] = [2, 3, 4, 5, 7, 8, 9];
/// Mantissa bits of the scalar quantizers, hebap 8-19 (Table E.2.2).
const GAQ_BITS: [u32; 12] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];

/// Remapping constant a for a gain of 1, hebap 8-19 (Table E.2.6; b is zero).
const A1: [u16; 12] = [0x1249, 0x0889, 0x0421, 0x0208, 0x0102, 0x0081, 0x0040, 0x0020, 0x0010, 0x0008, 0x0002, 0x0000];
/// Large mantissas with a gain of 2, hebap 8-16: a, b for x ≥ 0 and b for x < 0.
const A2: [u16; 9] = [0xd555, 0xc925, 0xc444, 0xc211, 0xc104, 0xc081, 0xc040, 0xc020, 0xc010];
const B2_NEGATIVE: [u16; 9] = [0xeaab, 0xd249, 0xc889, 0xc421, 0xc208, 0xc102, 0xc081, 0xc040, 0xc020];
const B2: u16 = 0x4000;
/// The same with a gain of 4.
const A4: [u16; 9] = [0xedb7, 0xe666, 0xe319, 0xe186, 0xe0c2, 0xe060, 0xe030, 0xe018, 0xe00c];
const B4_NEGATIVE: [u16; 9] = [0xfb6e, 0xeccd, 0xe632, 0xe30c, 0xe183, 0xe0c1, 0xe060, 0xe030, 0xe018];
const B4: u16 = 0x2000;

/// A 16-bit two's complement fraction.
fn q15(v: u16) -> f32 {
    f32::from(v as i16) / 32768.0
}

/// A `len`-bit two's complement code as a fraction in [-1, 1).
fn fraction(code: u32, len: u32) -> f32 {
    if len == 0 || len > 16 {
        return 0.0;
    }
    let signed = (code << (32 - len)) as i32 >> (32 - len);
    signed as f32 / (1u32 << (len - 1)) as f32
}

/// y = x + a·x + b (§E.2.4.4.2).
fn remap(x: f32, a: u16, b_positive: u16, b_negative: u16) -> f32 {
    x + q15(a) * x + q15(if x < 0.0 { b_negative } else { b_positive })
}

/// One gain-adaptively quantized mantissa of allocation `hebap` (8-19) sent with gain 1, 2 or 4.
/// With a gain of 2 or 4 the most negative short code says that a long one follows.
fn gaq_mantissa(r: &mut Bits, hebap: u8, gain: u8) -> f32 {
    let i = usize::from(hebap.clamp(8, 19) - 8);
    let m = GAQ_BITS.get(i).copied().unwrap_or(16);
    let wide = |t: &[u16; 9]| t.get(i).copied().unwrap_or(0);
    match gain {
        2 | 4 if i < 9 => {
            let short = if gain == 2 { m - 1 } else { m - 2 };
            let code = r.read(short);
            if code != 1 << (short - 1) {
                return fraction(code, short) / f32::from(gain);
            }
            if gain == 2 {
                let x = fraction(r.read(m - 1), m - 1);
                remap(x, wide(&A2), B2, wide(&B2_NEGATIVE))
            } else {
                let x = fraction(r.read(m), m);
                remap(x, wide(&A4), B4, wide(&B4_NEGATIVE))
            }
        }
        _ => remap(fraction(r.read(m), m), A1.get(i).copied().unwrap_or(0), 0, 0),
    }
}

/// The inverse transform across the six blocks (§E.2.4.5):
/// C(m) = √2 Σ R(j) X(j) cos(j (2m + 1) π / 12), R(0) = 1/√2 and 1 otherwise.
fn idct(x: [f32; 6]) -> [f32; 6] {
    static COS: OnceLock<[[f32; 6]; 6]> = OnceLock::new();
    let cos = COS.get_or_init(|| {
        let mut t = [[0f32; 6]; 6];
        for (m, row) in t.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let r = if j == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *v = (std::f64::consts::SQRT_2 * r * ((j * (2 * m + 1)) as f64 * std::f64::consts::PI / 12.0).cos()) as f32;
            }
        }
        t
    });
    std::array::from_fn(|m| cos.get(m).map_or(0.0, |row| row.iter().zip(&x).map(|(c, v)| c * v).sum()))
}

/// The adaptive hybrid transform data of one syncframe.
pub(crate) struct Aht {
    /// Which sets use it.
    inu: [bool; SETS],
    /// Which of those have been read.
    read: [bool; SETS],
    /// Per set and bin, the six blocks' mantissas before the exponents; NaN where no bits were
    /// allocated (dithered like a zero-bit mantissa).
    values: Vec<[[f32; 6]; 256]>,
}

impl Aht {
    pub(crate) fn new(inu: [bool; SETS]) -> Aht {
        Aht { inu, read: [false; SETS], values: vec![[[f32::NAN; 6]; 256]; SETS] }
    }

    /// Whether exponent set `set` uses the transform.
    pub(crate) fn uses(&self, set: usize) -> bool {
        self.inu.get(set).copied().unwrap_or(false)
    }

    /// Bin `bin` of `set` in block `blk` (NaN: no bits).
    pub(crate) fn value(&self, set: usize, bin: usize, blk: usize) -> f32 {
        self.values.get(set).and_then(|s| s.get(bin)).and_then(|v| v.get(blk)).copied().unwrap_or(0.0)
    }

    /// Read the gains and mantissas of `set` for bins `start..end` (once per syncframe), with the
    /// high efficiency bit allocation `hebap`.
    pub(crate) fn read(&mut self, r: &mut Bits, set: usize, hebap: &[u8; 256], start: usize, end: usize) -> Result<()> {
        let (Some(done), Some(values)) = (self.read.get_mut(set), self.values.get_mut(set)) else { return Ok(()) };
        if std::mem::replace(done, true) {
            return Ok(());
        }
        let bins = start.min(256)..end.min(256);
        let bins_of = hebap.get(bins.clone()).unwrap_or_default();
        let mode = r.read(2);
        // allocations 8 up to (not including) this one have a gain word
        let limit: u8 = if mode < 2 { 12 } else { 17 };
        let gained = bins_of.iter().filter(|&&h| h > 7 && h < limit).count();
        let mut gains: Vec<u8> = Vec::with_capacity(gained + 2);
        match mode {
            1 | 2 => {
                let high = if mode == 1 { 2 } else { 4 };
                gains.extend((0..gained).map(|_| if r.bit() { high } else { 1 }));
            }
            3 => {
                // three gains to a 5-bit word
                for _ in 0..gained.div_ceil(3) {
                    let word = r.read(5) as u8;
                    if word > 26 {
                        return Err(Error::Invalid("gain word out of range"));
                    }
                    gains.extend([word / 9, word % 9 / 3, word % 3].map(|v| 1 << v));
                }
            }
            _ => {}
        }
        let mut gains = gains.into_iter();
        for (bin, &h) in bins.zip(bins_of) {
            let pre: [f32; 6] = match h {
                0 => {
                    if let Some(v) = values.get_mut(bin) {
                        *v = [f32::NAN; 6];
                    }
                    continue;
                }
                1..=7 => {
                    let i = usize::from(h - 1);
                    let index = r.read(VQ_BITS.get(i).copied().unwrap_or(0)) as usize;
                    let vector = VQ.get(i).and_then(|t| t.get(index)).copied().unwrap_or_default();
                    vector.map(q15)
                }
                _ => {
                    let gain = if h < limit && mode != 0 { gains.next().unwrap_or(1) } else { 1 };
                    std::array::from_fn(|_| gaq_mantissa(r, h, gain))
                }
            };
            if let Some(v) = values.get_mut(bin) {
                *v = idct(pre);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_tables_have_one_vector_per_index() {
        for (table, bits) in VQ.iter().zip(VQ_BITS) {
            assert_eq!(table.len(), 1 << bits);
        }
    }

    /// The remapping constants of Table E.2.6 give the evenly spaced points whose step sizes
    /// Table E.2.5 states.
    #[test]
    fn remapped_points_have_the_stated_steps() {
        for hebap in 8u8..=19 {
            let m = GAQ_BITS[usize::from(hebap - 8)];
            let check = |gain: u8, len: u32, want: f64| {
                if m > 12 {
                    return;
                }
                let mut points: Vec<f64> = (0..1u32 << len)
                    .map(|code| {
                        let x = fraction(code, len);
                        let i = usize::from(hebap - 8);
                        f64::from(match gain {
                            2 => remap(x, A2[i], B2, B2_NEGATIVE[i]),
                            4 => remap(x, A4[i], B4, B4_NEGATIVE[i]),
                            _ => remap(x, A1[i], 0, 0),
                        })
                    })
                    .collect();
                // (with a gain of 1 the most negative code is not used by the encoder)
                if gain == 1 {
                    points.remove(1 << (len - 1));
                }
                points.sort_by(f64::total_cmp);
                // a gain of 2 or 4 leaves a gap about zero for the short codes
                let gaps = points.windows(2).filter(|w| gain == 1 || w[0].signum() == w[1].signum()).map(|w| w[1] - w[0]);
                for gap in gaps {
                    assert!((gap - want).abs() < 2.5e-4, "hebap {hebap} gain {gain}: step {gap}, want {want}");
                }
            };
            let p = |e: u32| f64::from(2u32).powi(e as i32);
            check(1, m, 2.0 / (p(m) - 1.0));
            if hebap <= 16 {
                check(2, m - 1, 1.0 / (p(m - 1) - 1.0));
                check(4, m, 3.0 / (p(m + 1) - 2.0));
            }
        }
    }

    #[test]
    fn short_codes_are_divided_by_the_gain_and_the_escape_reads_a_long_one() {
        // hebap 8 has 3 bits. Gain 2: short codes of 2 bits (01 = 0.5, halved), 10 escapes to 2 bits.
        let data = [0b01_10_01_00u8];
        let mut r = Bits::new(&data);
        assert_eq!(gaq_mantissa(&mut r, 8, 2), 0.25);
        let long = gaq_mantissa(&mut r, 8, 2);
        assert!((long - 5.0 / 6.0).abs() < 1e-4, "{long}");
        // gain 1: all 3 bits, 011 = 0.75 → 6/7
        let data = [0b011_00000u8];
        assert!((gaq_mantissa(&mut Bits::new(&data), 8, 1) - 6.0 / 7.0).abs() < 1e-4);
    }

    #[test]
    fn a_level_value_is_the_same_in_every_block() {
        let level = idct([0.5, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(level.iter().all(|v| (v - 0.5).abs() < 1e-6), "{level:?}");
        // the first of the other basis functions runs from positive to negative
        let slope = idct([0.0, 0.5, 0.0, 0.0, 0.0, 0.0]);
        assert!(slope[0] > 0.65 && slope[5] < -0.65 && slope.windows(2).all(|w| w[0] > w[1]), "{slope:?}");
    }
}
