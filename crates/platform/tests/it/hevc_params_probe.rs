//! Prints what the parameter sets of a camera HEVC file declare (`REK_TEST_422_FILE`): chroma format,
//! bit depth, tools. A diagnostic for deciding what the software decoder has to do; it asserts nothing
//! about the file. Reads only the file's `moov` box (these files are gigabytes).

use std::io::{Read, Seek, SeekFrom};

use filmcraft_bitstream::unescape_rbsp;
use filmcraft_hevc::params::{Pps, Sps};

fn moov(path: &str) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let mut size = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let mut head = 8u64;
        if size == 1 {
            f.read_exact(&mut h[8..16]).ok()?;
            size = u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]);
            head = 16;
        }
        if size == 0 {
            size = len - pos;
        }
        if &h[4..8] == b"moov" {
            let mut v = vec![0u8; (size - head) as usize];
            f.read_exact(&mut v).ok()?;
            return Some(v);
        }
        pos += size.max(8);
    }
    None
}

#[test]
fn print_the_parameter_sets_of_a_camera_file() {
    let Ok(path) = std::env::var("REK_TEST_422_FILE") else {
        eprintln!("SKIPPED: REK_TEST_422_FILE is not set");
        return;
    };
    let moov = moov(&path).expect("a moov box");
    let at = moov.windows(4).position(|w| w == b"hvcC").expect("an hvcC box");
    let rec = &moov[at + 4..];
    let arrays = rec[22] as usize;
    let mut p = 23;
    for _ in 0..arrays {
        let ty = rec[p] & 0x3f;
        let n = u16::from_be_bytes([rec[p + 1], rec[p + 2]]) as usize;
        p += 3;
        for _ in 0..n {
            let l = u16::from_be_bytes([rec[p], rec[p + 1]]) as usize;
            let nal = &rec[p + 2..p + 2 + l];
            p += 2 + l;
            match ty {
                33 => {
                    let s = Sps::parse(&unescape_rbsp(&nal[2..])).expect("an SPS");
                    eprintln!(
                        "SPS: profile_idc {} chroma {} bits {}/{} {}x{} ctb {} min_cb {} tb {}..{} pcm {} amp {} sao {} scaling {} strong_intra {} rext {:?} ext_flags {:#x} reorder {} dpb {}",
                        s.ptl.profile_idc,
                        s.chroma_format_idc,
                        s.bit_depth_luma,
                        s.bit_depth_chroma,
                        s.width,
                        s.height,
                        1 << s.log2_ctb,
                        1 << s.log2_min_cb,
                        1 << s.log2_min_tb,
                        1 << s.log2_max_tb,
                        s.pcm,
                        s.amp,
                        s.sao,
                        s.scaling_list_enabled,
                        s.strong_intra_smoothing,
                        s.rext,
                        s.extension_flags,
                        s.max_num_reorder,
                        s.max_dec_pic_buffering
                    );
                }
                34 => {
                    let s = Pps::parse(&unescape_rbsp(&nal[2..])).expect("a PPS");
                    eprintln!(
                        "PPS: transform_skip {} cu_qp_delta {} cb/cr offsets {}/{} tiles {} wpp {} sign_hiding {} transquant_bypass {} weighted {}/{} rext {:?}",
                        s.transform_skip,
                        s.cu_qp_delta_enabled,
                        s.cb_qp_offset,
                        s.cr_qp_offset,
                        s.tiles_enabled,
                        s.entropy_coding_sync,
                        s.sign_data_hiding,
                        s.transquant_bypass,
                        s.weighted_pred,
                        s.weighted_bipred,
                        s.rext
                    );
                }
                _ => {}
            }
        }
    }
}
