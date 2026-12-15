//! Whether a stream holds field pictures, told without decoding it: from its parameter sets and the first bytes of each
//! slice header. A reader asks this on opening, so that a stream with split fields is refused whole instead of failing
//! part way through.

use filmcraft_bitstream::{BitReader, annexb_nals, unescape_rbsp};

use crate::params::Sps;

/// Enough of a slice for its header up to `field_pic_flag`, emulation prevention bytes included.
const SLICE_HEAD: usize = 32;

/// How many access units are looked at for a parameter set before giving up.
const UNITS_FOR_A_PARAMETER_SET: usize = 32;

#[derive(Clone, Copy)]
struct SequenceFields {
    frame_mbs_only: bool,
    separate_colour_plane: bool,
    log2_max_frame_num: u32,
}

#[derive(Default)]
struct Scan {
    sps: [Option<SequenceFields>; 32],
    /// The sequence parameter set of each picture parameter set.
    pps: Vec<(u32, u32)>,
}

impl Scan {
    /// True when `unit` (one Annex B access unit) has a slice of a field picture.
    fn unit(&mut self, unit: &[u8]) -> bool {
        for nal in annexb_nals(unit) {
            let Some((&header, payload)) = nal.split_first() else { continue };
            match header & 0x1f {
                7 => {
                    if let Ok(sps) = Sps::parse(&unescape_rbsp(payload))
                        && let Some(slot) = self.sps.get_mut(sps.id as usize)
                    {
                        *slot = Some(SequenceFields {
                            frame_mbs_only: sps.frame_mbs_only,
                            separate_colour_plane: sps.separate_colour_plane,
                            log2_max_frame_num: sps.log2_max_frame_num,
                        });
                    }
                }
                8 => self.picture_set(payload),
                1 | 5 if self.field_slice(payload.get(..SLICE_HEAD).unwrap_or(payload)) == Some(true) => return true,
                _ => {}
            }
        }
        false
    }

    fn picture_set(&mut self, payload: &[u8]) {
        let rbsp = unescape_rbsp(payload.get(..SLICE_HEAD).unwrap_or(payload));
        let mut r = BitReader::new(&rbsp);
        if let (Ok(pps), Ok(sps)) = (r.read_ue(), r.read_ue())
            && pps < 256
        {
            self.pps.retain(|(p, _)| *p != pps);
            self.pps.push((pps, sps));
        }
    }

    fn field_slice(&self, payload: &[u8]) -> Option<bool> {
        let rbsp = unescape_rbsp(payload);
        let mut r = BitReader::new(&rbsp);
        let _first_mb = r.read_ue().ok()?;
        let _slice_type = r.read_ue().ok()?;
        let pps = r.read_ue().ok()?;
        let sps = self.pps.iter().find(|(p, _)| *p == pps)?.1;
        let sps = (*self.sps.get(sps as usize)?)?;
        if sps.frame_mbs_only {
            return Some(false);
        }
        if sps.separate_colour_plane {
            r.read_bits(2).ok()?;
        }
        r.read_bits(sps.log2_max_frame_num).ok()?;
        r.read_flag().ok()
    }
}

/// True when any of `units` (Annex B access units in decoding order) is a field picture. A stream whose parameter sets
/// allow frames only is settled by the first of them, so it is not read further.
pub fn any_field_picture<T: AsRef<[u8]>>(units: impl IntoIterator<Item = T>) -> bool {
    let mut scan = Scan::default();
    for (i, unit) in units.into_iter().enumerate() {
        if scan.unit(unit.as_ref()) {
            return true;
        }
        let mut seen = scan.sps.iter().flatten().peekable();
        let have_one = seen.peek().is_some();
        let may_hold_fields = seen.any(|s| !s.frame_mbs_only);
        if !may_hold_fields && (have_one || i >= UNITS_FOR_A_PARAMETER_SET) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use filmcraft_bitstream::BitWriter;

    use super::any_field_picture;

    fn nal(kind: u8, rbsp: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 1, 0x60 | kind];
        out.extend_from_slice(rbsp);
        out
    }

    fn parameter_sets(frame_mbs_only: bool) -> Vec<u8> {
        let mut s = BitWriter::new();
        s.write_bits(77, 8); // Main
        s.write_bits(0, 8);
        s.write_bits(40, 8);
        s.write_ue(0); // sps id
        s.write_ue(0); // log2_max_frame_num - 4
        s.write_ue(2); // pic_order_cnt_type
        s.write_ue(1); // max_num_ref_frames
        s.write_bit(false);
        s.write_ue(3);
        s.write_ue(1);
        s.write_bit(frame_mbs_only);
        if !frame_mbs_only {
            s.write_bit(false); // mb_adaptive_frame_field
        }
        s.write_bit(true); // direct_8x8_inference
        s.write_bit(false); // cropping
        s.write_bit(false); // vui
        s.rbsp_trailing();
        let mut p = BitWriter::new();
        p.write_ue(0);
        p.write_ue(0);
        p.rbsp_trailing();
        let mut out = nal(7, &s.finish());
        out.extend(nal(8, &p.finish()));
        out
    }

    fn slice(field: Option<bool>) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_ue(0); // first_mb
        w.write_ue(7); // I
        w.write_ue(0); // pps id
        w.write_bits(5, 4); // frame_num
        if let Some(field) = field {
            w.write_bit(field);
        }
        w.write_bits(0, 8);
        w.rbsp_trailing();
        nal(1, &w.finish())
    }

    /// Frame pictures in a stream that allows fields (AVCHD 30p) are not field pictures; one field picture anywhere
    /// later is found.
    #[test]
    fn a_field_picture_is_found_wherever_it_is() {
        let first = [parameter_sets(false), slice(Some(false))].concat();
        let frames = [first.clone(), slice(Some(false)), slice(Some(false))];
        assert!(!any_field_picture(&frames));
        let mixed = [first, slice(Some(false)), slice(Some(true)), slice(Some(false))];
        assert!(any_field_picture(&mixed));
    }

    /// A frame-only stream is settled by its first unit: nothing after it is read.
    #[test]
    fn a_frame_only_stream_is_not_read_through() {
        let mut read = 0;
        let units = std::iter::from_fn(|| {
            read += 1;
            Some([parameter_sets(true), slice(None)].concat())
        });
        assert!(!any_field_picture(units.take(100)));
        assert_eq!(read, 1);
    }

    #[test]
    fn broken_data_is_not_a_field_picture() {
        assert!(!any_field_picture([vec![0u8; 3], nal(7, &[0xff; 4]), nal(8, &[]), nal(1, &[0xff; 4]), nal(5, &[])]));
    }
}
