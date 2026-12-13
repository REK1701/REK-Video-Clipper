//! The graphics driver's hardware H.264 / H.265 encoder (AMD, Intel) as an Export encoder.
//!
//! [`factory`] is registered in front of the NVENC one and takes an export only when the card chosen
//! for editing and rendering is not an NVIDIA one (or, with the automatic choice, when the computer
//! has no NVIDIA card): NVENC keeps what it did before. What the encoder cannot do (HDR, two-pass,
//! CRF, interlaced, MXF, sizes...) is declined the way the NVENC backend declines it, so the software
//! encoder (H.264) or the other hardware encoder takes the export.

use filmcraft_export::{EncodedPacket, EncoderFrame, ExportError, ExportSettings, Format, HardwareEncoding, Result, VideoEncoder};
use filmcraft_isobmff::{AvcConfig, SampleEntry};
use filmcraft_time::FrameRate;

use super::encoder::{EncConfig, Encoder, Packet};
use crate::nvenc::Profile;

const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;
const NVIDIA: u32 = 0x10de;
const MICROSOFT: u32 = 0x1414;

/// The PCI vendor whose encoder takes the export: that of the chosen card (`chosen`, by name) when it is
/// an AMD or Intel one; with no usable choice, the vendor of the first card when the computer has no
/// NVIDIA card. `None`: NVENC's turn (or the software encoder's).
pub fn choose_vendor(chosen: Option<&str>, cards: &[(String, u32)]) -> Option<u32> {
    let hardware: Vec<&(String, u32)> = cards.iter().filter(|(_, v)| *v != MICROSOFT).collect();
    let wanted = chosen.map(|c| c.trim().to_ascii_lowercase()).filter(|c| !c.is_empty());
    let found = wanted.as_deref().and_then(|w| hardware.iter().find(|(n, _)| n.to_ascii_lowercase().contains(w) || w.contains(&n.to_ascii_lowercase())));
    let vendor = match found {
        Some((_, v)) => *v,
        None if hardware.iter().any(|(_, v)| *v == NVIDIA) => return None,
        None => hardware.first()?.1,
    };
    matches!(vendor, AMD | INTEL).then_some(vendor)
}

/// [`choose_vendor`] for this computer and the user's choice.
fn target() -> Option<u32> {
    let cards: Vec<(String, u32)> = crate::gpu_usage::adapters().iter().map(|a| (a.name.clone(), a.vendor_id)).collect();
    choose_vendor(super::gpu::preferred_name().as_deref(), &cards)
}

/// Whether the chosen card has an H.265 hardware encoder (Export > H.265 is available through it).
pub fn hevc_available() -> bool {
    target().is_some_and(|vendor| super::encoder::available(true, vendor))
}

struct MfExportEncoder {
    enc: Encoder,
    w: u32,
    h: u32,
    rate: FrameRate,
    hevc: bool,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    nv12: Vec<u8>,
}

impl MfExportEncoder {
    fn packets(&self, ps: Vec<Packet>) -> Vec<EncodedPacket> {
        let duration = u32::try_from(self.rate.den).unwrap_or(u32::MAX);
        ps.into_iter().map(|p| EncodedPacket { data: p.data, key: p.key, duration, composition_offset: 0 }).collect()
    }
}

impl VideoEncoder for MfExportEncoder {
    fn sample_entry(&self) -> SampleEntry {
        let (vps, sps, pps) = self.enc.parameter_sets();
        let (w, h) = (u16::try_from(self.w).unwrap_or(u16::MAX), u16::try_from(self.h).unwrap_or(u16::MAX));
        if self.hevc {
            let config = crate::nvenc::hevc::hevc_config(vps, sps, pps, (self.w, self.h), 8).unwrap_or_default();
            SampleEntry::hevc(config, w, h)
        } else {
            SampleEntry::avc(AvcConfig::new(vec![sps.to_vec()], vec![pps.to_vec()], 4), w, h)
        }
    }

    fn timescale(&self) -> u32 {
        u32::try_from(self.rate.num).unwrap_or(u32::MAX)
    }

    fn encode(&mut self, f: &EncoderFrame) -> Result<Vec<EncodedPacket>> {
        if f.width != self.w || f.height != self.h || f.hdr.is_some() {
            return Err(ExportError::Encode(format!("{}: a {}x{} picture for a {}x{} encoder", self.enc.name(), f.width, f.height, self.w, self.h)));
        }
        let (w, h) = (self.w as usize, self.h as usize);
        filmcraft_export::timed(filmcraft_export::Stage::Convert, || {
            filmcraft_export::rgba_to_yuv420_8(f.rgba, w, h, &mut self.y, &mut self.u, &mut self.v);
            // NV12: the luma plane, then the chroma planes interleaved
            self.nv12.clear();
            self.nv12.extend_from_slice(&self.y);
            for (u, v) in self.u.iter().zip(&self.v) {
                self.nv12.push(*u);
                self.nv12.push(*v);
            }
        });
        let index = i64::try_from(f.index).unwrap_or(i64::MAX);
        let hint = if self.hevc { "" } else { " (turn Export > Hardware encoding off to use the software encoder)" };
        let ps = self.enc.encode(&self.nv12, index).map_err(|e| ExportError::Encode(format!("{e}{hint}")))?;
        if !self.enc.has_parameter_sets() && ps.is_empty() && f.index == 0 {
            return Err(ExportError::Encode(format!("{}: the encoder did not report its parameter sets{hint}", self.enc.name())));
        }
        filmcraft_export::note_hw_encode_frame();
        Ok(self.packets(ps))
    }

    fn flush(&mut self) -> Result<Vec<EncodedPacket>> {
        let ps = self.enc.flush().map_err(ExportError::Encode)?;
        Ok(self.packets(ps))
    }
}

/// The Export encoder factory (see the module documentation).
pub fn factory(format: Format, w: u32, h: u32, rate: FrameRate, s: &ExportSettings) -> Option<Result<Box<dyn VideoEncoder>>> {
    let hevc = format == Format::Hevc;
    if !hevc && (format != Format::H264 || s.hardware_encoding != HardwareEncoding::Auto) {
        return None;
    }
    let vendor = target()?;
    let declined = |why: &str| {
        log::info!("hardware encoding on this card declined: {why}");
        None
    };
    let cfg = match crate::nvenc::export::config(format, w, h, rate, s) {
        Ok(c) if c.profile == Profile::HevcMain10 => return declined("10-bit (HDR) H.265"),
        Ok(c) => c,
        Err(why) => return declined(&why),
    };
    // only NVENC is asked to make two passes by itself: here the software encoder takes them
    if cfg.two_pass {
        return declined("two-pass VBR");
    }
    let enc_cfg = EncConfig {
        hevc,
        width: w,
        height: h,
        fps: cfg.fps,
        bitrate_kbps: cfg.bitrate_kbps,
        max_bitrate_kbps: cfg.max_bitrate_kbps,
        cbr: cfg.cbr,
        keyint: cfg.keyint,
        h264_profile: match cfg.profile {
            Profile::Baseline => 66,
            Profile::Main => 77,
            _ => 100,
        },
        h264_level: cfg.level.map(u32::from),
        sar: cfg.sar,
        vendor,
    };
    match Encoder::new(&enc_cfg) {
        Ok(enc) => {
            log::info!("hardware encoding on {}", enc.name());
            filmcraft_export::note_hw_encode_session();
            Some(Ok(Box::new(MfExportEncoder { enc, w, h, rate, hevc, y: Vec::new(), u: Vec::new(), v: Vec::new(), nv12: Vec::new() })))
        }
        Err(why) => declined(&why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(list: &[(&str, u32)]) -> Vec<(String, u32)> {
        list.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    #[test]
    fn the_encoder_follows_the_chosen_card() {
        let both = cards(&[("NVIDIA GeForce RTX 5060", NVIDIA), ("AMD Radeon RX 9060 XT", AMD), ("Microsoft Basic Render Driver", MICROSOFT)]);
        // the AMD card chosen: its encoder; the NVIDIA one chosen or the automatic choice: NVENC as before
        assert_eq!(choose_vendor(Some("AMD Radeon RX 9060 XT"), &both), Some(AMD));
        assert_eq!(choose_vendor(Some("NVIDIA GeForce RTX 5060"), &both), None);
        assert_eq!(choose_vendor(None, &both), None);
        // a name the driver spells differently still finds the card
        assert_eq!(choose_vendor(Some("AMD Radeon RX 9060 XT"), &cards(&[("AMD Radeon RX 9060 XT Graphics", AMD), ("X", NVIDIA)])), Some(AMD));
        // only an AMD or Intel card: automatic uses it
        assert_eq!(choose_vendor(None, &cards(&[("AMD Radeon RX 9060 XT", AMD), ("Microsoft Basic Render Driver", MICROSOFT)])), Some(AMD));
        assert_eq!(choose_vendor(None, &cards(&[("Intel(R) Arc A380", INTEL)])), Some(INTEL));
        // a card that was chosen but is not there: the automatic rule
        assert_eq!(choose_vendor(Some("Gone"), &both), None);
        // nothing known
        assert_eq!(choose_vendor(None, &[]), None);
    }

    #[test]
    fn unsupported_requests_never_open_the_driver() {
        let s = ExportSettings { hardware_encoding: HardwareEncoding::Off, ..Default::default() };
        assert!(factory(Format::H264, 640, 360, FrameRate::FPS_24, &s).is_none());
        assert!(factory(Format::ProRes, 640, 360, FrameRate::FPS_24, &s).is_none());
    }
}
