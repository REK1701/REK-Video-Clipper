//! The host side of DXVA HEVC decoding, like [`crate::vaapi::hevc`]: the software decoder's own
//! parsers (`filmcraft_hevc::params`, `slice`) and decoded picture buffer (`filmcraft_hevc::dpb`: POC,
//! reference picture sets, reference lists, output order) drive a stateless hardware decoder, so
//! both decoders make the same decisions and output the same pictures in the same order, RASL
//! pictures of a CRA the run starts at left out as in software.
//!
//! What the hardware path does not take is an error, so the hybrid decoder replays the run in
//! software: missing reference pictures (the software decoder conceals them), more than 15
//! reference frames or 8 pictures in a reference picture set, stream changes the surfaces were not
//! made for, range extensions.
//!
//! Safe code; compiled on every target so its logic is tested everywhere.

use std::sync::Arc;

use filmcraft_bitstream::{length_prefixed_nals, unescape_rbsp};
use filmcraft_codecs::{CodecError, DecodedFrame, Result};
use filmcraft_hevc::dpb::{Dpb, Marking, Output, OutputMeta, PocState, Ref, RefPicSet};
use filmcraft_hevc::params::{Pps, Sps};
use filmcraft_hevc::slice::{NalHeader, SliceHeader, nal_type};

use super::{Accel, INTRA_PIC_BIT, INVALID_ENTRY, NO_BI_PRED_BIT, PicParams, Qmatrix, picture_params};

/// A picture in the DPB: its surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub index: usize,
}

/// A reference picture that was never decoded (8.3.3): not handed to the hardware.
const MISSING: usize = usize::MAX;

/// The picture whose slice segments are being collected.
struct Pending {
    target: usize,
    sps: Arc<Sps>,
    pps: Arc<Pps>,
    first: SliceHeader,
    /// The latest independent slice segment's header (dependent ones continue it).
    last: SliceHeader,
    pic: PicParams,
    poc: i32,
    output: bool,
    meta: Arc<OutputMeta>,
    slices: Vec<Vec<u8>>,
    all_intra: bool,
    any_b: bool,
}

/// HEVC front end of a stateless hardware decoder (see the module docs).
pub struct Front<A: Accel> {
    accel: A,
    length_size: usize,
    /// Coded size (luma samples) and bit depth the surfaces were made for.
    size: (u32, u32),
    bits: u32,
    spss: Vec<Option<Arc<Sps>>>,
    ppss: Vec<Option<Arc<Pps>>>,
    dpb: Dpb<Surface>,
    poc_state: PocState,
    active_sps: Option<Arc<Sps>>,
    pending: Option<Pending>,
    first_picture: bool,
    skip_rasl: bool,
    after_eos: bool,
    /// Pictures presented before this are not read back ([`filmcraft_codecs::VideoDecoder::skip_before`]).
    floor: Option<i64>,
}

fn decode_err(e: impl std::fmt::Display) -> CodecError {
    CodecError::Decode(e.to_string())
}

fn unsupported(what: &str) -> CodecError {
    CodecError::Decode(format!("the hardware decoder does not take {what}"))
}

impl<A: Accel> Front<A> {
    /// A front end for samples with `length_size`-byte NAL length prefixes whose sample entry
    /// carried `parameter_sets` (VPS / SPS / PPS NAL units), decoding into `accel`'s surfaces of
    /// `size` luma samples and `bits` bits.
    pub fn new(accel: A, length_size: usize, size: (u32, u32), bits: u32, parameter_sets: &[Vec<u8>]) -> Result<Self> {
        let mut f = Self {
            accel,
            length_size,
            size,
            bits,
            spss: vec![None; 16],
            ppss: vec![None; 64],
            dpb: Dpb::default(),
            poc_state: PocState::default(),
            active_sps: None,
            pending: None,
            first_picture: true,
            skip_rasl: false,
            after_eos: false,
            floor: None,
        };
        let mut frames = Vec::new();
        for nal in parameter_sets {
            f.handle_nal(nal, 0, &mut frames)?;
        }
        Ok(f)
    }

    pub fn accel(&self) -> &A {
        &self.accel
    }

    /// Decode one access unit; pictures that left the DPB come back in output order.
    pub fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        let nals = length_prefixed_nals(sample, self.length_size).map_err(decode_err)?;
        let mut frames = Vec::new();
        for nal in nals {
            self.handle_nal(nal, pts, &mut frames)?;
        }
        self.submit_pending(&mut frames)?;
        Ok(frames)
    }

    /// Output every picture still held for reordering; what follows starts like a new stream
    /// (a CRA's RASL pictures are left out), as in software.
    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>> {
        let mut frames = Vec::new();
        self.submit_pending(&mut frames)?;
        let mut outs = Vec::new();
        self.dpb.flush(&mut outs);
        self.read_out(outs, &mut frames)?;
        self.first_picture = true;
        Ok(frames)
    }

    /// See [`filmcraft_codecs::VideoDecoder::skip_before`].
    pub fn skip_before(&mut self, pts: Option<i64>) {
        self.floor = pts;
    }

    /// Forget every picture (after a seek).
    pub fn reset(&mut self) {
        self.dpb = Dpb::default();
        self.poc_state = PocState::default();
        self.active_sps = None;
        self.pending = None;
        self.first_picture = true;
        self.skip_rasl = false;
        self.after_eos = false;
    }

    /// Read back the pictures the DPB output, right away: a surface leaving the DPB is reused.
    fn read_out(&mut self, outs: Vec<Output<Surface>>, frames: &mut Vec<DecodedFrame>) -> Result<()> {
        let big = u64::from(self.size.0) * u64::from(self.size.1) >= crate::SKIP_FROM_PIXELS;
        for o in outs {
            // a picture nobody wants stays in the GPU: copying it out is most of what a 4K picture costs
            if big && self.floor.is_some_and(|f| o.meta.pts < f) {
                continue;
            }
            let frame = self.accel.read(o.frame.index).map_err(decode_err)?;
            frames.push(DecodedFrame { pts: o.meta.pts, frame, draft: false });
        }
        Ok(())
    }

    fn handle_nal(&mut self, nal: &[u8], pts: i64, frames: &mut Vec<DecodedFrame>) -> Result<()> {
        if nal.len() < 2 {
            return Ok(());
        }
        let hdr = NalHeader::parse(nal).map_err(decode_err)?;
        if hdr.layer_id != 0 {
            return Ok(());
        }
        let rbsp = || unescape_rbsp(nal.get(2..).unwrap_or_default());
        match hdr.nal_type {
            nal_type::SPS => {
                let sps = Sps::parse(&rbsp()).map_err(decode_err)?;
                let slot = self.spss.get_mut(sps.id as usize).ok_or_else(|| decode_err("SPS id out of range"))?;
                *slot = Some(Arc::new(sps));
            }
            nal_type::PPS => {
                let pps = Pps::parse(&rbsp()).map_err(decode_err)?;
                let slot = self.ppss.get_mut(pps.id as usize).ok_or_else(|| decode_err("PPS id out of range"))?;
                *slot = Some(Arc::new(pps));
            }
            nal_type::EOS | nal_type::EOB => {
                self.submit_pending(frames)?;
                self.after_eos = true;
            }
            0..=9 | 16..=21 => self.handle_slice(nal, hdr, pts, frames)?,
            // VPS, AUD, SEI, filler, reserved: nothing to decode
            _ => {}
        }
        Ok(())
    }

    fn handle_slice(&mut self, nal: &[u8], hdr: NalHeader, pts: i64, frames: &mut Vec<DecodedFrame>) -> Result<()> {
        let rbsp = unescape_rbsp(nal.get(2..).unwrap_or_default());
        let first = rbsp.first().is_some_and(|b| b & 0x80 != 0);
        if first {
            self.submit_pending(frames)?;
        }
        if hdr.is_rasl() && (self.skip_rasl || self.first_picture) {
            return Ok(());
        }
        let (ppss, spss) = (&self.ppss, &self.spss);
        let prev = self.pending.as_ref().map(|p| &p.last);
        let (sh, pps, sps) = SliceHeader::parse(
            &rbsp,
            hdr,
            |id| {
                let missing = |what: String| filmcraft_hevc::Error::MissingParameterSet(what);
                let pps = ppss.get(id as usize).and_then(Option::as_ref).ok_or_else(|| missing(format!("PPS {id}")))?;
                let sps = spss.get(pps.sps_id as usize).and_then(Option::as_ref).ok_or_else(|| missing(format!("SPS {}", pps.sps_id)))?;
                Ok((pps.clone(), sps.clone()))
            },
            prev,
        )
        .map_err(decode_err)?;
        sps.check_supported().map_err(decode_err)?;
        pps.check_supported().map_err(decode_err)?;
        if first {
            self.start_picture(&sh, &sps, &pps, pts, frames)?;
        }
        let Some(p) = self.pending.as_mut() else { return Err(decode_err("slice segment without the first slice of its picture")) };
        if !Arc::ptr_eq(&p.pps, &pps) {
            return Err(decode_err("PPS changed within a picture"));
        }
        if !sh.dependent {
            p.last = sh.clone();
        }
        p.all_intra &= sh.is_intra();
        p.any_b |= sh.is_b();
        p.slices.push(nal.to_vec());
        Ok(())
    }

    fn start_picture(&mut self, sh: &SliceHeader, sps: &Arc<Sps>, pps: &Arc<Pps>, pts: i64, frames: &mut Vec<DecodedFrame>) -> Result<()> {
        if !sh.first_slice_segment_in_pic || sh.dependent {
            return Err(decode_err("invalid first slice segment"));
        }
        if (sps.width, sps.height) != self.size || sps.bit_depth_luma != self.bits || sps.bit_depth_chroma != self.bits || sps.chroma_format_idc != 1 {
            return Err(unsupported("a picture size or format change"));
        }
        if sps.max_dec_pic_buffering as usize >= self.accel.surface_count() {
            return Err(unsupported("a DPB larger than the decoder's surfaces"));
        }
        let hdr = sh.nal;
        let changed = self.active_sps.as_ref().is_some_and(|a| a.log2_ctb != sps.log2_ctb);
        let mut outs = Vec::new();
        if changed {
            self.dpb.flush(&mut outs);
        }
        self.active_sps = Some(sps.clone());
        self.dpb.max_dec_pic_buffering = sps.max_dec_pic_buffering as usize;
        self.dpb.max_num_reorder = sps.max_num_reorder as usize;
        self.dpb.max_latency = if sps.max_latency_increase_plus1 != 0 { sps.max_num_reorder + sps.max_latency_increase_plus1 - 1 } else { 0 };
        let irap_no_rasl = hdr.is_irap() && (hdr.is_idr() || hdr.is_bla() || self.first_picture || self.after_eos);
        if hdr.is_irap() {
            self.skip_rasl = irap_no_rasl;
        }
        let max_lsb = sps.max_poc_lsb();
        let poc = self.poc_state.compute(sh, max_lsb, irap_no_rasl);
        let mut make_missing = |_| Surface { index: MISSING };
        let rps = self.dpb.apply_rps(sh, poc, max_lsb, irap_no_rasl, &mut make_missing).map_err(decode_err)?;
        if [&rps.st_curr_before, &rps.st_curr_after, &rps.lt_curr].iter().any(|l| l.iter().any(|r| r.frame.index == MISSING)) {
            // the software decoder conceals them with mid-gray pictures
            return Err(unsupported("missing reference pictures"));
        }
        if irap_no_rasl && !self.first_picture {
            if sh.no_output_of_prior_pics && hdr.is_idr() {
                self.dpb.clear();
            } else {
                self.dpb.flush(&mut outs);
            }
        } else {
            self.dpb.bump_before_decode(&mut outs);
        }
        self.read_out(outs, frames)?;
        let target =
            (0..self.accel.surface_count()).find(|&i| !self.dpb.entries.iter().any(|e| e.frame.index == i)).ok_or_else(|| decode_err("no free surface"))?;
        let mut pic = picture_params(sps, pps, sh).map_err(decode_err)?;
        pic.curr_pic = u8::try_from(target).map_err(|_| decode_err("surface index out of range"))?;
        pic.curr_pic_order_cnt_val = poc;
        self.fill_references(&mut pic, &rps)?;
        let output = sh.pic_output && !(hdr.is_rasl() && self.skip_rasl);
        let meta = Arc::new(output_meta(sps, pts, hdr.is_irap()));
        self.pending = Some(Pending {
            target,
            sps: sps.clone(),
            pps: pps.clone(),
            first: sh.clone(),
            last: sh.clone(),
            pic,
            poc,
            output,
            meta,
            slices: Vec::new(),
            all_intra: true,
            any_b: false,
        });
        self.first_picture = false;
        self.after_eos = false;
        Ok(())
    }

    /// The reference frames of `pic`: every picture the RPS kept (with its POC and long-term
    /// flag), and the three parts of the current picture's RPS as positions in that list.
    fn fill_references(&self, pic: &mut PicParams, rps: &RefPicSet<Surface>) -> Result<()> {
        let refs: Vec<_> = self.dpb.entries.iter().filter(|e| e.marking != Marking::Unused).collect();
        if refs.len() > pic.ref_pic_list.len() {
            return Err(unsupported("more than 15 reference frames"));
        }
        for (i, e) in refs.iter().enumerate() {
            let index = u8::try_from(e.frame.index).map_err(|_| decode_err("surface index out of range"))?;
            let long = if e.marking == Marking::Long { 0x80 } else { 0 };
            if let (Some(slot), Some(poc)) = (pic.ref_pic_list.get_mut(i), pic.pic_order_cnt_val_list.get_mut(i)) {
                *slot = index | long;
                *poc = e.poc;
            }
        }
        let positions = |list: &[Ref<Surface>], out: &mut [u8; 8]| -> Result<()> {
            if list.len() > out.len() {
                return Err(unsupported("more than 8 pictures in a reference picture set"));
            }
            for (o, r) in out.iter_mut().zip(list) {
                let at = refs.iter().position(|e| e.frame.index == r.frame.index).ok_or_else(|| decode_err("a reference picture is not in the DPB"))?;
                *o = u8::try_from(at).unwrap_or(INVALID_ENTRY);
            }
            Ok(())
        };
        positions(&rps.st_curr_before, &mut pic.ref_pic_set_st_curr_before)?;
        positions(&rps.st_curr_after, &mut pic.ref_pic_set_st_curr_after)?;
        positions(&rps.lt_curr, &mut pic.ref_pic_set_lt_curr)
    }

    /// Decode the collected picture, then insert it into the DPB.
    fn submit_pending(&mut self, frames: &mut Vec<DecodedFrame>) -> Result<()> {
        let Some(mut p) = self.pending.take() else { return Ok(()) };
        if p.slices.is_empty() {
            return Err(decode_err("a picture without slices"));
        }
        if p.all_intra {
            p.pic.coding_setting_picture_property_flags |= INTRA_PIC_BIT;
        }
        if !p.any_b {
            p.pic.format_and_sequence_info |= NO_BI_PRED_BIT;
        }
        let qm = if p.sps.scaling_list_enabled { Some(Qmatrix::new(p.pps.scaling_list.as_ref().or(p.sps.scaling_list.as_ref()))) } else { None };
        self.accel.decode(p.target, &p.pic, qm.as_ref(), &p.slices).map_err(decode_err)?;
        self.poc_state.update(&p.first, p.poc);
        let mut outs = Vec::new();
        self.dpb.insert(Surface { index: p.target }, p.poc, p.output, p.meta, &mut outs);
        self.read_out(outs, frames)
    }
}

fn output_meta(sps: &Sps, pts: i64, key: bool) -> OutputMeta {
    let vui = sps.vui.clone().unwrap_or_default();
    OutputMeta {
        pts,
        key,
        crop: sps.crop_rect(),
        full_range: vui.full_range,
        colour_primaries: vui.colour_primaries,
        transfer_characteristics: vui.transfer_characteristics,
        matrix_coefficients: vui.matrix_coefficients,
        sar: vui.sar,
        bit_depth: sps.bit_depth_luma,
        draft: false,
    }
}
