//! Hardware H.264 / H.265 encoding through the video encoder MFTs of the graphics driver (AMD's
//! `AMDh264Encoder` / `AMDh265Encoder`, Intel Quick Sync, and so on): the card that does not have
//! NVENC encodes on its own hardware.
//!
//! The driver's encoders are asynchronous MFTs: they announce `METransformNeedInput` when they take
//! a picture and `METransformHaveOutput` when one is ready. [`Encoder`] turns that into a plain
//! call per picture: NV12 in, length-prefixed samples out (with the parameter sets split out for the
//! `avcC` / `hvcC`, as the NVENC backend does). B-frames are off, so output order is input order.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFTransform,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_EVENT_FLAG_NO_WAIT, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MFMediaType_Video, MFNominalRange_16_235, MFSampleExtension_CleanPoint, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264,
    MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, HRESULT, Interface};

use super::gpu::{device_for_vendor, ensure_com};
use super::mft::{MfApi, api, friendly_name};
use crate::nvenc::{Codec, annex_b_nals, annex_b_to_length_prefixed_for, nal_type};

/// How long the driver may take to answer before the export is ended with an error.
const TIMEOUT: Duration = Duration::from_secs(20);
/// How long the first picture waits for the encoder's parameter sets (when it did not give them up front).
const FIRST_OUTPUT: Duration = Duration::from_secs(3);

const EVENT_ERROR: u32 = 1;
const EVENT_NEED_INPUT: u32 = 601;
const EVENT_HAVE_OUTPUT: u32 = 602;
const EVENT_DRAIN_COMPLETE: u32 = 603;

/// What to encode (BT.709 limited-range 4:2:0, progressive, no B-frames).
#[derive(Clone, Debug)]
pub struct EncConfig {
    pub hevc: bool,
    pub width: u32,
    pub height: u32,
    pub fps: (u32, u32),
    pub bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
    pub cbr: bool,
    pub keyint: u32,
    /// H.264 `profile_idc` (66 / 77 / 100); H.265 is always Main.
    pub h264_profile: u32,
    /// H.264 level times ten (41 is 4.1).
    pub h264_level: Option<u32>,
    pub sar: Option<(u32, u32)>,
    /// Only encoders of this PCI vendor (0x1002 AMD, 0x8086 Intel) are used.
    pub vendor: u32,
}

/// One encoded picture.
pub struct Packet {
    /// Length-prefixed NAL units, without parameter sets.
    pub data: Vec<u8>,
    pub key: bool,
}

/// A hardware encoder MFT, set up for one stream.
pub struct Encoder {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    api: &'static MfApi,
    name: String,
    cfg: EncConfig,
    /// The card's Direct3D device and its manager, which the encoder works on (kept alive with it).
    _device: ID3D11Device,
    _manager: IMFDXGIDeviceManager,
    need_input: u32,
    ready: VecDeque<Packet>,
    provides: bool,
    out_size: u32,
    vps: Vec<u8>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    drained: bool,
}

// SAFETY: the driver's encoder MFTs are free-threaded COM objects (the export drives an encoder from
// one thread at a time, through `&mut`).
unsafe impl Send for Encoder {}

/// Whether the hardware of PCI vendor `vendor` has an encoder MFT for `hevc` (H.265) or H.264.
pub fn available(hevc: bool, vendor: u32) -> bool {
    if ensure_com().is_err() {
        return false;
    }
    let Ok(api) = api() else { return false };
    let subtype = if hevc { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
    api.encoders(subtype).is_ok_and(|list| list.iter().any(|a| vendor_of(a) == Some(vendor)))
}

/// The PCI vendor id of the hardware behind an encoder MFT (`VEN_1002`).
fn vendor_of(a: &IMFActivate) -> Option<u32> {
    use windows::Win32::Media::MediaFoundation::MFT_ENUM_HARDWARE_VENDOR_ID_Attribute;
    // SAFETY: a plain COM call; `GetAllocatedString` returns a CoTaskMem string that is freed after
    // it is copied.
    let text = unsafe {
        let mut s = windows::core::PWSTR::null();
        let mut len = 0u32;
        a.GetAllocatedString(&MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, &mut s, &mut len).ok()?;
        let text = s.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(s.0 as *const std::ffi::c_void));
        text?
    };
    let hex = text.to_ascii_uppercase();
    let hex = hex.strip_prefix("VEN_")?;
    u32::from_str_radix(hex.get(..4)?, 16).ok()
}

fn pack(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

impl Encoder {
    /// Open the first encoder MFT of `cfg.vendor` that takes the stream.
    pub fn new(cfg: &EncConfig) -> Result<Encoder, String> {
        ensure_com()?;
        let api = api()?;
        let subtype = if cfg.hevc { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
        let candidates: Vec<IMFActivate> = api.encoders(subtype)?.into_iter().filter(|a| vendor_of(a) == Some(cfg.vendor)).collect();
        if candidates.is_empty() {
            return Err(format!("no hardware {} encoder for vendor {:04x}", if cfg.hevc { "H.265" } else { "H.264" }, cfg.vendor));
        }
        let mut reasons = Vec::new();
        for a in &candidates {
            match Self::configure(api, a, cfg) {
                Ok(e) => return Ok(e),
                Err(why) => reasons.push(why),
            }
        }
        Err(reasons.join("; "))
    }

    fn configure(api: &'static MfApi, activate: &IMFActivate, cfg: &EncConfig) -> Result<Encoder, String> {
        let name = friendly_name(activate).unwrap_or_else(|| "an encoder MFT".into());
        let fail = |what: &str, e: windows::core::Error| format!("{name}: {what}: {e}");
        // SAFETY: plain COM calls on live interfaces.
        let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(|e| fail("cannot be created", e))?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let attrs = transform.GetAttributes().map_err(|e| fail("no attributes", e))?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
                return Err(format!("{name}: is not an asynchronous (hardware) encoder"));
            }
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).map_err(|e| fail("cannot be unlocked", e))?;
        }
        let events: IMFMediaEventGenerator = transform.cast().map_err(|e| fail("has no events", e))?;
        // the encoder runs on its own card's Direct3D device
        let (device, manager) = device_for_vendor(api, cfg.vendor)?;
        // SAFETY: a plain COM call; the message carries the manager pointer, which `_manager` keeps alive.
        unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }.map_err(|e| fail("refused the Direct3D device", e))?;

        // rate control and the picture structure: before the types, as the encoders expect
        if let Ok(codec) = transform.cast::<ICodecAPI>() {
            let set = |key: &GUID, value: u32, what: &str| {
                // SAFETY: a plain COM call; the key and the variant outlive it.
                if let Err(e) = unsafe { codec.SetValue(key, &VARIANT::from(value)) } {
                    log::info!("{name}: {what} was not accepted: {e}");
                }
            };
            // 0 CBR, 1 peak-constrained VBR
            set(&CODECAPI_AVEncCommonRateControlMode, if cfg.cbr { 0 } else { 1 }, "rate control");
            set(&CODECAPI_AVEncCommonMeanBitRate, cfg.bitrate_kbps.saturating_mul(1000), "bit rate");
            set(&CODECAPI_AVEncCommonMaxBitRate, cfg.max_bitrate_kbps.max(cfg.bitrate_kbps).saturating_mul(1000), "peak bit rate");
            set(&CODECAPI_AVEncMPVGOPSize, cfg.keyint.max(1), "key frame distance");
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0, "B-frame count");
            set(&CODECAPI_AVLowLatencyMode, 1, "low latency");
        }

        let output = api.media_type()?;
        let subtype = if cfg.hevc { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let io = |e: windows::core::Error| e.to_string();
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(io)?;
            output.SetGUID(&MF_MT_SUBTYPE, &subtype).map_err(io)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, cfg.bitrate_kbps.saturating_mul(1000)).map_err(io)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, pack(cfg.width, cfg.height)).map_err(io)?;
            output.SetUINT64(&MF_MT_FRAME_RATE, pack(cfg.fps.0, cfg.fps.1)).map_err(io)?;
            output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(io)?;
            let (sar_n, sar_d) = cfg.sar.filter(|(n, d)| *n > 0 && *d > 0).unwrap_or((1, 1));
            output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(sar_n, sar_d)).map_err(io)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, if cfg.hevc { 1 } else { cfg.h264_profile }).map_err(io)?;
            if let Some(level) = cfg.h264_level.filter(|_| !cfg.hevc) {
                output.SetUINT32(&MF_MT_MPEG2_LEVEL, level).map_err(io)?;
            }
            transform.SetOutputType(0, &output, 0).map_err(|e| fail("refused the output type", e))?;
        }
        Self::set_input_type(&transform, cfg, &name)?;

        // SAFETY: plain COM calls on live interfaces.
        let (provides, out_size) = unsafe {
            let info = transform.GetOutputStreamInfo(0).map_err(|e| fail("no output stream info", e))?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|e| fail("cannot begin streaming", e))?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|e| fail("cannot start", e))?;
            (info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0, info.cbSize)
        };
        let mut enc = Encoder {
            transform,
            events,
            api,
            name,
            cfg: cfg.clone(),
            _device: device,
            _manager: manager,
            need_input: 0,
            ready: VecDeque::new(),
            provides,
            out_size: out_size.max(1 << 20),
            vps: Vec::new(),
            sps: Vec::new(),
            pps: Vec::new(),
            drained: false,
        };
        enc.read_sequence_header();
        Ok(enc)
    }

    /// NV12 input (BT.709, limited range) at the output's size and rate.
    fn set_input_type(transform: &IMFTransform, cfg: &EncConfig, name: &str) -> Result<(), String> {
        for i in 0..64 {
            // SAFETY: plain COM calls on live interfaces.
            let t: IMFMediaType = match unsafe { transform.GetInputAvailableType(0, i) } {
                Ok(t) => t,
                Err(_) => break,
            };
            // SAFETY: plain COM calls on live interfaces.
            unsafe {
                if t.GetGUID(&MF_MT_SUBTYPE).ok() != Some(MFVideoFormat_NV12) {
                    continue;
                }
                let _ = t.SetUINT64(&MF_MT_FRAME_SIZE, pack(cfg.width, cfg.height));
                let _ = t.SetUINT64(&MF_MT_FRAME_RATE, pack(cfg.fps.0, cfg.fps.1));
                let _ = t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
                let _ = t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                let _ = t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                let _ = t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
                return transform.SetInputType(0, &t, 0).map_err(|e| format!("{name}: refused NV12 input: {e}"));
            }
        }
        Err(format!("{name}: takes no NV12 input"))
    }

    /// The parameter sets the encoder announces with its output type, when it does.
    fn read_sequence_header(&mut self) {
        // SAFETY: plain COM calls on live interfaces; `GetBlob` writes at most `size` bytes into the
        // buffer of that length.
        let header = unsafe {
            let Ok(t) = self.transform.GetOutputCurrentType(0) else { return };
            let Ok(size) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return };
            let mut blob = vec![0u8; size as usize];
            if t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None).is_err() {
                return;
            }
            blob
        };
        self.take_parameter_sets(&header);
    }

    fn codec(&self) -> Codec {
        if self.cfg.hevc { Codec::Hevc } else { Codec::H264 }
    }

    fn take_parameter_sets(&mut self, annex_b: &[u8]) {
        let codec = self.codec();
        for nal in annex_b_nals(annex_b) {
            let (slot, kind) = match (codec, nal_type(codec, nal)) {
                (Codec::H264, Some(7)) | (Codec::Hevc, Some(33)) => (&mut self.sps, 7),
                (Codec::H264, Some(8)) | (Codec::Hevc, Some(34)) => (&mut self.pps, 8),
                (Codec::Hevc, Some(32)) => (&mut self.vps, 32),
                _ => continue,
            };
            let _ = kind;
            if slot.is_empty() {
                *slot = nal.to_vec();
            }
        }
    }

    /// `(vps, sps, pps)` (VPS only for H.265), empty until the encoder has given them.
    pub fn parameter_sets(&self) -> (&[u8], &[u8], &[u8]) {
        (&self.vps, &self.sps, &self.pps)
    }

    pub fn has_parameter_sets(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty() && (!self.cfg.hevc || !self.vps.is_empty())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The next event of the encoder: `None` when `wait` is false and there is none.
    fn event(&self, wait: bool, limit: Duration) -> Result<Option<u32>, String> {
        let deadline = Instant::now() + limit;
        loop {
            // SAFETY: a plain COM call on a live interface.
            match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => {
                    // SAFETY: plain COM calls on a live interface.
                    let (kind, status) = unsafe { (event.GetType(), event.GetStatus().unwrap_or(HRESULT(0))) };
                    let kind = kind.map_err(|e| format!("{}: unreadable event: {e}", self.name))?;
                    if status.is_err() || kind == EVENT_ERROR {
                        return Err(format!("{}: the encoder reported an error ({status:?})", self.name));
                    }
                    return Ok(Some(kind));
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if !wait {
                        return Ok(None);
                    }
                    if Instant::now() >= deadline {
                        return Err(format!("{}: the encoder did not answer", self.name));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(format!("{}: events failed: {e}", self.name)),
            }
        }
    }

    fn handle(&mut self, kind: u32) -> Result<(), String> {
        match kind {
            EVENT_NEED_INPUT => self.need_input += 1,
            EVENT_HAVE_OUTPUT => self.collect()?,
            EVENT_DRAIN_COMPLETE => self.drained = true,
            _ => {}
        }
        Ok(())
    }

    /// Take the picture the encoder has ready.
    fn collect(&mut self) -> Result<(), String> {
        let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(None), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        if !self.provides {
            out[0].pSample = ManuallyDrop::new(Some(self.api.sample_of(&vec![0u8; self.out_size as usize], 0)?));
        }
        let mut status = 0u32;
        // SAFETY: `out` is one initialised descriptor and `status` a live local.
        let r = unsafe { self.transform.ProcessOutput(0, &mut out, &mut status) };
        // SAFETY: the descriptor's fields were initialised above and are only taken once; the encoder
        // may have filled them in even on failure, and dropping them releases the references.
        let (sample, _events) = unsafe { (ManuallyDrop::take(&mut out[0].pSample), ManuallyDrop::take(&mut out[0].pEvents)) };
        match r {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
            Err(e) => return Err(format!("{}: ProcessOutput failed: {e}", self.name)),
        }
        let sample = sample.ok_or_else(|| format!("{}: produced no sample", self.name))?;
        // SAFETY: plain COM calls on live interfaces; the lock gives `len` readable bytes until the
        // matching `Unlock`, and they are copied before it.
        let (bytes, clean) = unsafe {
            let buffer = sample.ConvertToContiguousBuffer().map_err(|e| format!("{}: unreadable output: {e}", self.name))?;
            let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
            buffer.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| format!("{}: cannot read the output: {e}", self.name))?;
            let bytes = if ptr.is_null() { Vec::new() } else { std::slice::from_raw_parts(ptr, len as usize).to_vec() };
            let _ = buffer.Unlock();
            (bytes, sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0)
        };
        self.take_parameter_sets(&bytes);
        let codec = self.codec();
        let idr = annex_b_nals(&bytes).into_iter().any(|n| match (codec, nal_type(codec, n)) {
            (Codec::H264, Some(t)) => t == 5,
            (Codec::Hevc, Some(t)) => (16..=21).contains(&t),
            _ => false,
        });
        let data = match annex_b_to_length_prefixed_for(codec, &bytes) {
            Ok(d) => d,
            // parameter sets alone (no picture): nothing to write
            Err(_) => return Ok(()),
        };
        // no B-frames: pictures come out in the order they went in
        self.ready.push_back(Packet { data, key: idr || clean });
        Ok(())
    }

    fn time_of(&self, index: i64) -> i64 {
        let (num, den) = (i128::from(self.cfg.fps.0.max(1)), i128::from(self.cfg.fps.1));
        i64::try_from(i128::from(index) * den * 10_000_000 / num).unwrap_or(i64::MAX)
    }

    /// Encode one NV12 picture (`width * height * 3 / 2` bytes); returns the pictures that came out.
    pub fn encode(&mut self, nv12: &[u8], index: i64) -> Result<Vec<Packet>, String> {
        ensure_com()?;
        let want = self.cfg.width as usize * self.cfg.height as usize * 3 / 2;
        if nv12.len() != want {
            return Err(format!("{}: a picture of {} bytes for an encoder that takes {want}", self.name, nv12.len()));
        }
        while self.need_input == 0 {
            if let Some(kind) = self.event(true, TIMEOUT)? {
                self.handle(kind)?;
            }
        }
        let sample = self.api.sample_of(nv12, self.time_of(index))?;
        let duration = self.time_of(index + 1) - self.time_of(index);
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let _ = sample.SetSampleDuration(duration);
            self.transform.ProcessInput(0, &sample, 0).map_err(|e| format!("{}: refused a picture: {e}", self.name))?;
        }
        self.need_input -= 1;
        while let Some(kind) = self.event(false, TIMEOUT)? {
            self.handle(kind)?;
        }
        // the first picture waits for the parameter sets (the file's codec record needs them)
        if !self.has_parameter_sets() {
            let deadline = Instant::now() + FIRST_OUTPUT;
            while !self.has_parameter_sets() && Instant::now() < deadline {
                match self.event(false, TIMEOUT)? {
                    Some(kind) => self.handle(kind)?,
                    None => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }
        Ok(self.ready.drain(..).collect())
    }

    /// Finish: the pictures the encoder was holding back.
    pub fn flush(&mut self) -> Result<Vec<Packet>, String> {
        ensure_com()?;
        // SAFETY: a plain COM call on a live interface.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }.map_err(|e| format!("{}: drain failed: {e}", self.name))?;
        self.drained = false;
        while !self.drained {
            if let Some(kind) = self.event(true, TIMEOUT)? {
                self.handle(kind)?;
            }
        }
        Ok(self.ready.drain(..).collect())
    }
}
