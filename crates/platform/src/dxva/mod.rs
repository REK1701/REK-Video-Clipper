//! HEVC decoding on the GPU's own decoder through DXVA (Direct3D 11 video decoding), without the
//! Windows HEVC decoder MFT (the Microsoft "HEVC Video Extensions"), which is what the Media
//! Foundation backend needs. Any card that lists an HEVC decoder profile does the decoding.
//!
//! DXVA decoding is stateless: the application parses the stream and keeps the decoded picture
//! buffer, and the GPU decodes one picture's slice data at a time into a surface. [`hevc`] does the
//! host side with the software decoder's own parsers and DPB (`filmcraft_hevc`: POC, reference
//! picture sets, output order), exactly as [`crate::vaapi::hevc`] does for VA-API, so the two
//! decoders make the same decisions and output the same pictures in the same order. What the
//! hardware path does not take is an error, and the hybrid decoder then replays the run in software.
//!
//! This module holds the DXVA data structures (`DXVA_PicParams_HEVC`, `DXVA_Qmatrix_HEVC`,
//! `DXVA_Slice_HEVC_Short`), laid out byte by byte so no `unsafe` is needed to hand them over, and
//! the conversion from the parsed parameter sets. Safe code, compiled on every target so its logic
//! is tested everywhere; the Direct3D 11 calls are in `media_foundation::dxva`.

pub mod hevc;

use filmcraft_frame::VideoFrame;
use filmcraft_hevc::params::{Layout, Pps, ScalingList, Sps};
use filmcraft_hevc::slice::SliceHeader;

/// The hardware a front end ([`hevc::Front`]) drives: a fixed set of surfaces, picture decoding into
/// one of them, and reading one back.
pub trait Accel: Send {
    /// How many surfaces the decoder has (front ends refer to them by index).
    fn surface_count(&self) -> usize;
    /// Decode one picture into surface `target`: its parameters, the scaling lists when enabled, and
    /// its slice segments (NAL units as stored: header and emulation prevention included).
    fn decode(&mut self, target: usize, pic: &PicParams, qm: Option<&Qmatrix>, slices: &[Vec<u8>]) -> Result<(), String>;
    /// The picture in surface `index`, once decoded.
    fn read(&mut self, index: usize) -> Result<VideoFrame, String>;
}

/// `DXVA_PicParams_HEVC`: a picture's parameters. The two flag words are packed by the bit
/// positions of the structure's bit-fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PicParams {
    pub pic_width_in_min_cbs_y: u16,
    pub pic_height_in_min_cbs_y: u16,
    /// chroma_format_idc (2 bits), separate_colour_plane (1), bit_depth_luma_minus8 (3),
    /// bit_depth_chroma_minus8 (3), log2_max_pic_order_cnt_lsb_minus4 (4), NoPicReorderingFlag,
    /// NoBiPredFlag.
    pub format_and_sequence_info: u16,
    /// `CurrPic`: the surface's index (7 bits), the associated (long-term) flag in bit 7.
    pub curr_pic: u8,
    pub sps_max_dec_pic_buffering_minus1: u8,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pics_sps: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub num_delta_pocs_of_ref_rps_idx: u8,
    pub num_bits_for_short_term_rps_in_slice: u16,
    pub coding_param_tool_flags: u32,
    pub coding_setting_picture_property_flags: u32,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub diff_cu_qp_delta_depth: u8,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub curr_pic_order_cnt_val: i32,
    /// The reference pictures: surface index (7 bits) and the long-term flag (bit 7); `0xFF` unused.
    pub ref_pic_list: [u8; 15],
    pub pic_order_cnt_val_list: [i32; 15],
    /// Positions in `ref_pic_list` of the current picture's RPS (`0xFF` unused).
    pub ref_pic_set_st_curr_before: [u8; 8],
    pub ref_pic_set_st_curr_after: [u8; 8],
    pub ref_pic_set_lt_curr: [u8; 8],
    pub status_report_feedback_number: u32,
}

/// `sizeof(DXVA_PicParams_HEVC)`.
pub const PIC_PARAMS_SIZE: usize = 232;
/// An unused entry of the reference lists.
pub const INVALID_ENTRY: u8 = 0xFF;

impl PicParams {
    /// The structure as the driver reads it (little-endian, every field in order, the padding the
    /// C layout has written out as zeros).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(PIC_PARAMS_SIZE);
        b.extend_from_slice(&self.pic_width_in_min_cbs_y.to_le_bytes());
        b.extend_from_slice(&self.pic_height_in_min_cbs_y.to_le_bytes());
        b.extend_from_slice(&self.format_and_sequence_info.to_le_bytes());
        b.push(self.curr_pic);
        b.push(self.sps_max_dec_pic_buffering_minus1);
        b.push(self.log2_min_luma_coding_block_size_minus3);
        b.push(self.log2_diff_max_min_luma_coding_block_size);
        b.push(self.log2_min_transform_block_size_minus2);
        b.push(self.log2_diff_max_min_transform_block_size);
        b.push(self.max_transform_hierarchy_depth_inter);
        b.push(self.max_transform_hierarchy_depth_intra);
        b.push(self.num_short_term_ref_pic_sets);
        b.push(self.num_long_term_ref_pics_sps);
        b.push(self.num_ref_idx_l0_default_active_minus1);
        b.push(self.num_ref_idx_l1_default_active_minus1);
        b.push(self.init_qp_minus26 as u8);
        b.push(self.num_delta_pocs_of_ref_rps_idx);
        b.extend_from_slice(&self.num_bits_for_short_term_rps_in_slice.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes()); // ReservedBits2
        b.extend_from_slice(&self.coding_param_tool_flags.to_le_bytes());
        b.extend_from_slice(&self.coding_setting_picture_property_flags.to_le_bytes());
        b.push(self.pps_cb_qp_offset as u8);
        b.push(self.pps_cr_qp_offset as u8);
        b.push(self.num_tile_columns_minus1);
        b.push(self.num_tile_rows_minus1);
        for v in self.column_width_minus1 {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.row_height_minus1 {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.push(self.diff_cu_qp_delta_depth);
        b.push(self.pps_beta_offset_div2 as u8);
        b.push(self.pps_tc_offset_div2 as u8);
        b.push(self.log2_parallel_merge_level_minus2);
        b.extend_from_slice(&self.curr_pic_order_cnt_val.to_le_bytes());
        b.extend_from_slice(&self.ref_pic_list);
        b.push(0); // ReservedBits5
        for v in self.pic_order_cnt_val_list {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&self.ref_pic_set_st_curr_before);
        b.extend_from_slice(&self.ref_pic_set_st_curr_after);
        b.extend_from_slice(&self.ref_pic_set_lt_curr);
        b.extend_from_slice(&0u16.to_le_bytes()); // ReservedBits6
        b.extend_from_slice(&0u16.to_le_bytes()); // ReservedBits7
        b.extend_from_slice(&self.status_report_feedback_number.to_le_bytes());
        b
    }
}

/// `DXVA_Qmatrix_HEVC`: the scaling lists in the order they are coded (up-right diagonal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qmatrix {
    pub lists_4x4: [[u8; 16]; 6],
    pub lists_8x8: [[u8; 64]; 6],
    pub lists_16x16: [[u8; 64]; 6],
    pub lists_32x32: [[u8; 64]; 2],
    pub dc_16x16: [u8; 6],
    pub dc_32x32: [u8; 2],
}

/// `sizeof(DXVA_Qmatrix_HEVC)`.
pub const QMATRIX_SIZE: usize = 1000;

impl Qmatrix {
    /// The scaling lists in force (`list`, or the default lists).
    pub fn new(list: Option<&ScalingList>) -> Qmatrix {
        let defaults = ScalingList::default_lists();
        let l = list.unwrap_or(&defaults);
        let mut q = Qmatrix {
            lists_4x4: [[16; 16]; 6],
            lists_8x8: [[16; 64]; 6],
            lists_16x16: [[16; 64]; 6],
            lists_32x32: [[16; 64]; 2],
            dc_16x16: [16; 6],
            dc_32x32: [16; 2],
        };
        for m in 0..6 {
            for (o, v) in q.lists_4x4[m].iter_mut().zip(l.lists[0][m].iter()) {
                *o = *v;
            }
            q.lists_8x8[m] = l.lists[1][m];
            q.lists_16x16[m] = l.lists[2][m];
            q.dc_16x16[m] = l.dc[0][m];
        }
        // 32x32: matrixId 0 (intra) and 3 (inter) are the two that are coded
        for (i, m) in [0usize, 3].into_iter().enumerate() {
            q.lists_32x32[i] = l.lists[3][m];
            q.dc_32x32[i] = l.dc[1][m];
        }
        q
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(QMATRIX_SIZE);
        for l in &self.lists_4x4 {
            b.extend_from_slice(l);
        }
        for l in &self.lists_8x8 {
            b.extend_from_slice(l);
        }
        for l in &self.lists_16x16 {
            b.extend_from_slice(l);
        }
        for l in &self.lists_32x32 {
            b.extend_from_slice(l);
        }
        b.extend_from_slice(&self.dc_16x16);
        b.extend_from_slice(&self.dc_32x32);
        b
    }
}

/// `sizeof(DXVA_Slice_HEVC_Short)`.
pub const SLICE_SHORT_SIZE: usize = 12;

/// `DXVA_Slice_HEVC_Short`: where a slice segment's NAL unit (with its start code) is in the
/// bitstream buffer and how many bytes it takes there (padding included for the last one).
pub fn slice_short(location: u32, bytes: u32) -> [u8; SLICE_SHORT_SIZE] {
    let mut b = [0u8; SLICE_SHORT_SIZE];
    b[0..4].copy_from_slice(&location.to_le_bytes());
    b[4..8].copy_from_slice(&bytes.to_le_bytes());
    // wBadSliceChopping (0: the slice is whole) and two bytes of padding
    b
}

fn bit(on: bool, shift: u32) -> u32 {
    u32::from(on) << shift
}

fn u8_of(v: u32) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

fn i8_of(v: i32) -> i8 {
    i8::try_from(v).unwrap_or(0)
}

/// The picture parameters of a picture coded with `sps` / `pps` whose first slice segment is `sh`.
/// The current picture, its references and POCs, and `NoBiPredFlag` / `IntraPicFlag` (known only
/// once every slice was seen) are filled in by the caller.
pub fn picture_params(sps: &Sps, pps: &Pps, sh: &SliceHeader) -> Result<PicParams, String> {
    let narrow = |v: u32| u16::try_from(v).map_err(|_| "picture too large".to_string());
    let layout = Layout::new(sps, pps).map_err(|e| e.to_string())?;
    let mut column_width_minus1 = [0u16; 19];
    let mut row_height_minus1 = [0u16; 21];
    if pps.tiles_enabled {
        let sizes = |bd: &[u32], out: &mut [u16]| -> Result<(), String> {
            if bd.len().saturating_sub(1) > out.len() {
                return Err("that many tiles are not taken".into());
            }
            for (o, w) in out.iter_mut().zip(bd.windows(2)) {
                *o = u16::try_from(w[1].saturating_sub(w[0]).saturating_sub(1)).unwrap_or(0);
            }
            Ok(())
        };
        sizes(&layout.col_bd, &mut column_width_minus1)?;
        sizes(&layout.row_bd, &mut row_height_minus1)?;
    }
    let format_and_sequence_info = (sps.chroma_format_idc & 3)
        | bit(sps.separate_colour_plane, 2)
        | (sps.bit_depth_luma.saturating_sub(8) & 7) << 3
        | (sps.bit_depth_chroma.saturating_sub(8) & 7) << 6
        | (sps.log2_max_poc_lsb.saturating_sub(4) & 15) << 9
        | bit(sps.max_num_reorder == 0, 13);
    let tools = bit(sps.scaling_list_enabled, 0)
        | bit(sps.amp, 1)
        | bit(sps.sao, 2)
        | bit(sps.pcm, 3)
        | (sps.pcm_bit_depth_luma.saturating_sub(1) & 15) << 4
        | (sps.pcm_bit_depth_chroma.saturating_sub(1) & 15) << 8
        | (sps.log2_min_pcm.saturating_sub(3) & 3) << 12
        | (sps.log2_max_pcm.saturating_sub(sps.log2_min_pcm) & 3) << 14
        | bit(sps.pcm_loop_filter_disabled, 16)
        | bit(sps.long_term_refs_present, 17)
        | bit(sps.temporal_mvp, 18)
        | bit(sps.strong_intra_smoothing, 19)
        | bit(pps.dependent_slice_segments_enabled, 20)
        | bit(pps.output_flag_present, 21)
        | (pps.num_extra_slice_header_bits & 7) << 22
        | bit(pps.sign_data_hiding, 25)
        | bit(pps.cabac_init_present, 26);
    let setting = bit(pps.constrained_intra_pred, 0)
        | bit(pps.transform_skip, 1)
        | bit(pps.cu_qp_delta_enabled, 2)
        | bit(pps.slice_chroma_qp_offsets_present, 3)
        | bit(pps.weighted_pred, 4)
        | bit(pps.weighted_bipred, 5)
        | bit(pps.transquant_bypass, 6)
        | bit(pps.tiles_enabled, 7)
        | bit(pps.entropy_coding_sync, 8)
        | bit(pps.uniform_spacing, 9)
        | bit(pps.loop_filter_across_tiles, 10)
        | bit(pps.loop_filter_across_slices, 11)
        | bit(pps.deblocking_override_enabled, 12)
        | bit(pps.deblocking_disabled, 13)
        | bit(pps.lists_modification_present, 14)
        | bit(pps.slice_header_extension_present, 15)
        | bit(sh.nal.is_irap(), 16)
        | bit(sh.nal.is_idr(), 17);
    Ok(PicParams {
        pic_width_in_min_cbs_y: narrow(sps.width >> sps.log2_min_cb)?,
        pic_height_in_min_cbs_y: narrow(sps.height >> sps.log2_min_cb)?,
        format_and_sequence_info: u16::try_from(format_and_sequence_info).unwrap_or(0),
        sps_max_dec_pic_buffering_minus1: u8_of(sps.max_dec_pic_buffering.saturating_sub(1)),
        log2_min_luma_coding_block_size_minus3: u8_of(sps.log2_min_cb.saturating_sub(3)),
        log2_diff_max_min_luma_coding_block_size: u8_of(sps.log2_ctb.saturating_sub(sps.log2_min_cb)),
        log2_min_transform_block_size_minus2: u8_of(sps.log2_min_tb.saturating_sub(2)),
        log2_diff_max_min_transform_block_size: u8_of(sps.log2_max_tb.saturating_sub(sps.log2_min_tb)),
        max_transform_hierarchy_depth_inter: u8_of(sps.max_th_depth_inter),
        max_transform_hierarchy_depth_intra: u8_of(sps.max_th_depth_intra),
        num_short_term_ref_pic_sets: u8_of(u32::try_from(sps.st_rps.len()).unwrap_or(u32::MAX)),
        num_long_term_ref_pics_sps: u8_of(u32::try_from(sps.lt_ref_pics.len()).unwrap_or(u32::MAX)),
        num_ref_idx_l0_default_active_minus1: u8_of(pps.num_ref_idx_l0_default.saturating_sub(1)),
        num_ref_idx_l1_default_active_minus1: u8_of(pps.num_ref_idx_l1_default.saturating_sub(1)),
        init_qp_minus26: i8_of(pps.init_qp - 26),
        num_bits_for_short_term_rps_in_slice: u16::try_from(sh.st_rps_bits).unwrap_or(0),
        coding_param_tool_flags: tools,
        coding_setting_picture_property_flags: setting,
        pps_cb_qp_offset: i8_of(pps.cb_qp_offset),
        pps_cr_qp_offset: i8_of(pps.cr_qp_offset),
        num_tile_columns_minus1: u8_of(pps.num_tile_columns.saturating_sub(1)),
        num_tile_rows_minus1: u8_of(pps.num_tile_rows.saturating_sub(1)),
        column_width_minus1,
        row_height_minus1,
        diff_cu_qp_delta_depth: u8_of(pps.diff_cu_qp_delta_depth),
        pps_beta_offset_div2: i8_of(pps.beta_offset_div2),
        pps_tc_offset_div2: i8_of(pps.tc_offset_div2),
        log2_parallel_merge_level_minus2: u8_of(pps.log2_parallel_merge_level.saturating_sub(2)),
        ref_pic_list: [INVALID_ENTRY; 15],
        ref_pic_set_st_curr_before: [INVALID_ENTRY; 8],
        ref_pic_set_st_curr_after: [INVALID_ENTRY; 8],
        ref_pic_set_lt_curr: [INVALID_ENTRY; 8],
        ..PicParams::default()
    })
}

/// `NoBiPredFlag` of the format word.
pub const NO_BI_PRED_BIT: u16 = 1 << 14;
/// `IntraPicFlag` of the picture-property word.
pub const INTRA_PIC_BIT: u32 = 1 << 18;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_the_sizes_of_the_c_ones() {
        assert_eq!(PicParams::default().to_bytes().len(), PIC_PARAMS_SIZE);
        assert_eq!(Qmatrix::new(None).to_bytes().len(), QMATRIX_SIZE);
        assert_eq!(slice_short(0, 0).len(), SLICE_SHORT_SIZE);
    }

    #[test]
    fn fields_sit_at_the_offsets_of_the_c_structure() {
        let p = PicParams {
            pic_width_in_min_cbs_y: 0x0201,
            curr_pic: 0x66,
            init_qp_minus26: -3,
            coding_param_tool_flags: 0xAABBCCDD,
            coding_setting_picture_property_flags: 0x11223344,
            pps_cb_qp_offset: -1,
            curr_pic_order_cnt_val: -2,
            status_report_feedback_number: 7,
            ..PicParams::default()
        };
        let mut b = p.to_bytes();
        assert_eq!(b[0..2], [1, 2]);
        assert_eq!(b[6], 0x66, "CurrPic");
        assert_eq!(b[18], 0xFD, "init_qp_minus26");
        assert_eq!(b[24..28], 0xAABBCCDDu32.to_le_bytes(), "dwCodingParamToolFlags");
        assert_eq!(b[28..32], 0x11223344u32.to_le_bytes(), "dwCodingSettingPicturePropertyFlags");
        assert_eq!(b[32], 0xFF, "pps_cb_qp_offset");
        assert_eq!(b[36..38], [0, 0], "column_width_minus1");
        assert_eq!(b[116], 0, "diff_cu_qp_delta_depth");
        assert_eq!(b[120..124], (-2i32).to_le_bytes(), "CurrPicOrderCntVal");
        assert_eq!(b[228..232], 7u32.to_le_bytes(), "StatusReportFeedbackNumber");
        b.clear();
    }

    #[test]
    fn scaling_lists_keep_their_coded_order() {
        let mut l = ScalingList::default_lists();
        l.lists[1][2][5] = 99;
        l.lists[3][3][0] = 77;
        l.dc[0][1] = 33;
        let q = Qmatrix::new(Some(&l));
        assert_eq!(q.lists_8x8[2][5], 99);
        assert_eq!(q.lists_32x32[1][0], 77, "the inter 32x32 list is matrixId 3");
        assert_eq!(q.dc_16x16[1], 33);
        let bytes = q.to_bytes();
        assert_eq!(bytes[96 + 2 * 64 + 5], 99, "ucScalingLists1[2][5]");
    }
}
