//! HEVC decoding on the GPU's own decoder (DXVA through Direct3D 11) as a [`VideoDecoder`], for
//! computers without the Windows HEVC decoder MFT (the Microsoft HEVC Video Extensions). The
//! parsing, the decoded picture buffer and the output order are [`crate::dxva::hevc`]'s; this module
//! creates the decoder and its surfaces on the shared Direct3D 11 device and submits one picture's
//! buffers (parameters, scaling lists, slice control, bitstream) at a time.
//!
//! The decoder works on whichever card the shared device is on (the chosen one), and on any card
//! that lists an HEVC decoder profile: nothing here is specific to one vendor.

use std::sync::Arc;
use std::time::Duration;

use filmcraft_bitstream::unescape_rbsp;
use filmcraft_codecs::hw::{NalCodec, NalStreamInfo};
use filmcraft_codecs::{CodecError, DecodedFrame, Result, VideoDecoder};
use filmcraft_frame::VideoFrame;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_TEX2D_VDOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VDOV_DIMENSION_TEXTURE2D, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
    D3D11_VIDEO_DECODER_BUFFER_DESC, D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
    D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, D3D11_VIDEO_DECODER_BUFFER_TYPE, D3D11_VIDEO_DECODER_CONFIG, D3D11_VIDEO_DECODER_DESC,
    D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC, D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDecoder,
    ID3D11VideoDecoderOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
use windows::core::{GUID, HRESULT, Interface};

/// `E_PENDING`: the driver is not ready yet, try again.
const E_PENDING: HRESULT = HRESULT(0x8000_000Au32 as i32);

use super::gpu::{Gpu, Readback, SurfaceFormat, ensure_com};
use super::mft;
use super::stream::plan_nal;
use crate::biplanar::{self, Geometry};
use crate::dxva::hevc::Front;
use crate::dxva::{Accel, PicParams, Qmatrix, slice_short};

/// `DXVA2_NoEncrypt`: the bitstream is not encrypted.
const NO_ENCRYPTION: GUID = GUID::from_u128(0x1b81bed0_a0c7_11d3_b984_00c04f2e73c5);
/// The bitstream buffer is padded to a multiple of this many bytes.
const BITSTREAM_ALIGNMENT: usize = 128;
/// The surfaces' size is rounded up to this (some decoders want whole CTBs, up to 128 samples).
const SURFACE_ALIGNMENT: u32 = 128;

/// A DXVA decoder with its surfaces.
pub struct Session {
    gpu: Arc<Gpu>,
    context: ID3D11VideoContext,
    decoder: ID3D11VideoDecoder,
    texture: ID3D11Texture2D,
    views: Vec<ID3D11VideoDecoderOutputView>,
    format: SurfaceFormat,
    geometry: Geometry,
    readback: Readback,
    /// Macroblocks (16x16) per picture, which the slice control buffer description carries.
    macroblocks: u32,
}

// SAFETY: the decoder, views and texture belong to the device `Gpu` makes thread-safe (created
// multithread-protected); a `Session` is used by one thread at a time (`&mut self`) and every use
// of the immediate context is behind the `Gpu` gate.
unsafe impl Send for Session {}

fn align(v: u32, to: u32) -> u32 {
    v.div_ceil(to).saturating_mul(to)
}

impl Session {
    fn new(gpu: Arc<Gpu>, profile: GUID, format: SurfaceFormat, size: (u32, u32), count: u32, geometry: Geometry) -> std::result::Result<Self, String> {
        let desc = D3D11_VIDEO_DECODER_DESC { Guid: profile, SampleWidth: size.0, SampleHeight: size.1, OutputFormat: format.dxgi() };
        let video = gpu.video();
        // SAFETY: plain COM calls on live interfaces with a valid descriptor; the configuration is
        // a plain struct the driver fills in.
        let config = unsafe {
            let n = video.GetVideoDecoderConfigCount(&desc).map_err(|e| format!("no decoder configurations: {e}"))?;
            let mut found = None;
            for i in 0..n {
                let mut c = D3D11_VIDEO_DECODER_CONFIG::default();
                if video.GetVideoDecoderConfig(&desc, i, &mut c).is_err() {
                    continue;
                }
                // the short slice format (the driver reads the slice headers itself), unencrypted
                if c.ConfigBitstreamRaw == 1 && c.guidConfigBitstreamEncryption == NO_ENCRYPTION {
                    found = Some(c);
                    break;
                }
            }
            found.ok_or("the decoder offers no short-slice-format configuration")?
        };
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: align(size.0, SURFACE_ALIGNMENT),
            Height: align(size.1, SURFACE_ALIGNMENT),
            MipLevels: 1,
            ArraySize: count,
            Format: format.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DECODER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: the descriptor is valid and the out-pointer refers to a live local.
        unsafe { gpu.device().CreateTexture2D(&texture_desc, None, Some(&mut texture)) }.map_err(|e| format!("cannot make the decoder surfaces: {e}"))?;
        let texture = texture.ok_or("Direct3D returned no surfaces")?;
        let mut views = Vec::with_capacity(count as usize);
        for slice in 0..count {
            let view_desc = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                DecodeProfile: profile,
                ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VDOV { ArraySlice: slice } },
            };
            let mut view = None;
            // SAFETY: the descriptor is valid, the resource is the live texture array, and the
            // out-pointer refers to a live local.
            unsafe { video.CreateVideoDecoderOutputView(&texture, &view_desc, Some(&mut view)) }
                .map_err(|e| format!("cannot make a decoder surface view: {e}"))?;
            views.push(view.ok_or("Direct3D returned no surface view")?);
        }
        // SAFETY: the descriptor and configuration are valid.
        let decoder = unsafe { video.CreateVideoDecoder(&desc, &config) }.map_err(|e| format!("cannot create the decoder: {e}"))?;
        let context: ID3D11VideoContext = gpu.context().cast().map_err(|e| format!("the device has no video context: {e}"))?;
        let macroblocks = align(size.0, 16) / 16 * (align(size.1, 16) / 16);
        Ok(Session { gpu, context, decoder, texture, views, format, geometry, readback: Readback::default(), macroblocks })
    }

    /// Copy `bytes` into the decoder's buffer of `kind`.
    fn put(&self, kind: D3D11_VIDEO_DECODER_BUFFER_TYPE, bytes: &[u8], what: &str) -> std::result::Result<(), String> {
        let (mut size, mut ptr) = (0u32, std::ptr::null_mut::<std::ffi::c_void>());
        // SAFETY: plain COM calls on live interfaces; `GetDecoderBuffer` hands out a writable block of
        // `size` bytes that stays valid until the matching `ReleaseDecoderBuffer`, and the copy
        // stays within `bytes.len() <= size`.
        unsafe {
            self.context.GetDecoderBuffer(&self.decoder, kind, &mut size, &mut ptr).map_err(|e| format!("no {what} buffer: {e}"))?;
            let fits = !ptr.is_null() && bytes.len() <= size as usize;
            if fits {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            }
            self.context.ReleaseDecoderBuffer(&self.decoder, kind).map_err(|e| format!("cannot release the {what} buffer: {e}"))?;
            if !fits {
                return Err(format!("the {what} ({} bytes) does not fit the decoder's buffer ({size} bytes)", bytes.len()));
            }
        }
        Ok(())
    }

    fn submit(&self, target: usize, pic: &PicParams, qm: Option<&Qmatrix>, slices: &[Vec<u8>]) -> std::result::Result<(), String> {
        // the bitstream: each slice segment behind a start code, padded to a whole number of blocks
        let mut stream: Vec<u8> = Vec::new();
        let mut control: Vec<u8> = Vec::new();
        let mut placed = Vec::with_capacity(slices.len());
        for nal in slices {
            let start = stream.len();
            stream.extend_from_slice(&[0, 0, 1]);
            stream.extend_from_slice(nal);
            placed.push((start, stream.len() - start));
        }
        let padding = (BITSTREAM_ALIGNMENT - stream.len() % BITSTREAM_ALIGNMENT) % BITSTREAM_ALIGNMENT;
        stream.resize(stream.len() + padding, 0);
        for (k, (start, len)) in placed.iter().enumerate() {
            let extra = if k + 1 == placed.len() { padding } else { 0 };
            let (start, len) =
                (u32::try_from(*start).map_err(|_| "slice too far in".to_string())?, u32::try_from(len + extra).map_err(|_| "slice too large".to_string())?);
            control.extend_from_slice(&slice_short(start, len));
        }
        let pic_bytes = pic.to_bytes();
        let qm_bytes = qm.map(Qmatrix::to_bytes);
        let size = |v: usize| u32::try_from(v).map_err(|_| "buffer too large".to_string());
        let view = self.views.get(target).ok_or("no such surface")?;
        self.begin(view)?;
        let result = (|| {
            self.put(D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, &pic_bytes, "picture parameters")?;
            if let Some(q) = &qm_bytes {
                self.put(D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, q, "scaling lists")?;
            }
            self.put(D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, &control, "slice control")?;
            self.put(D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, &stream, "bitstream")?;
            let mut descs = vec![D3D11_VIDEO_DECODER_BUFFER_DESC {
                BufferType: D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
                DataSize: size(pic_bytes.len())?,
                ..Default::default()
            }];
            if let Some(q) = &qm_bytes {
                descs.push(D3D11_VIDEO_DECODER_BUFFER_DESC {
                    BufferType: D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
                    DataSize: size(q.len())?,
                    ..Default::default()
                });
            }
            descs.push(D3D11_VIDEO_DECODER_BUFFER_DESC {
                BufferType: D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL,
                DataSize: size(control.len())?,
                NumMBsInBuffer: self.macroblocks,
                ..Default::default()
            });
            descs.push(D3D11_VIDEO_DECODER_BUFFER_DESC {
                BufferType: D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
                DataSize: size(stream.len())?,
                ..Default::default()
            });
            // SAFETY: plain COM call; the descriptors name buffers filled above.
            unsafe { self.context.SubmitDecoderBuffers(&self.decoder, &descs) }.map_err(|e| format!("the decoder refused the picture: {e}"))
        })();
        // SAFETY: plain COM call on a live interface, closing the frame begun above.
        let end = unsafe { self.context.DecoderEndFrame(&self.decoder) }.map_err(|e| format!("cannot finish the picture: {e}"));
        result?;
        end
    }

    /// Start a picture into `view` (the driver may ask to try again while it is busy).
    fn begin(&self, view: &ID3D11VideoDecoderOutputView) -> std::result::Result<(), String> {
        for _ in 0..200 {
            // SAFETY: plain COM call on live interfaces.
            match unsafe { self.context.DecoderBeginFrame(&self.decoder, view, 0, None) } {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == E_PENDING || e.code() == DXGI_ERROR_WAS_STILL_DRAWING => std::thread::sleep(Duration::from_millis(1)),
                Err(e) => return Err(format!("cannot begin the picture: {e}")),
            }
        }
        Err("the decoder stayed busy".into())
    }
}

impl Accel for Session {
    fn surface_count(&self) -> usize {
        self.views.len()
    }

    fn decode(&mut self, target: usize, pic: &PicParams, qm: Option<&Qmatrix>, slices: &[Vec<u8>]) -> std::result::Result<(), String> {
        ensure_com()?;
        let gpu = self.gpu.clone();
        let _gate = gpu.lock();
        let r = self.submit(target, pic, qm, slices);
        if r.is_err() {
            gpu.note_failure();
        }
        r
    }

    fn read(&mut self, index: usize) -> std::result::Result<VideoFrame, String> {
        let geometry = self.geometry;
        let index = u32::try_from(index).map_err(|_| "no such surface".to_string())?;
        self.readback.read_surface(&self.gpu, &self.texture, index, self.format, |b| biplanar::to_frame(b, &geometry))
    }
}

fn decode_err(e: impl std::fmt::Display) -> CodecError {
    CodecError::Decode(e.to_string())
}

/// A decoder for one HEVC stream on the GPU's DXVA decoder.
pub struct DxvaDecoder {
    front: Front<Session>,
    info: NalStreamInfo,
    name: String,
    fed: u64,
    fail_after: Option<u64>,
}

impl DxvaDecoder {
    /// A decoder for the stream `info` describes, or why the GPU's decoder does not take it (not
    /// HEVC Main / Main 10 4:2:0, no HEVC profile on the card, no short-slice configuration).
    pub fn new(info: NalStreamInfo) -> std::result::Result<Self, String> {
        if info.codec != NalCodec::Hevc {
            return Err("only HEVC is decoded this way".into());
        }
        let plan = plan_nal(&info)?;
        ensure_com()?;
        let api = mft::api()?;
        let gpu = Gpu::shared(api)?;
        gpu.supports(plan.profile, plan.format, plan.size)?;
        let sps_nal = info.parameter_sets.iter().find(|n| n.first().is_some_and(|&h| (h >> 1) & 0x3f == 33)).ok_or("no SPS")?;
        let sps = filmcraft_hevc::params::Sps::parse(&unescape_rbsp(sps_nal.get(2..).unwrap_or_default())).map_err(|e| e.to_string())?;
        sps.check_supported().map_err(|e| e.to_string())?;
        if sps.range_extension {
            return Err("HEVC range extensions are not taken".into());
        }
        // the DPB, the picture being decoded, and a few spare
        let count = sps.max_dec_pic_buffering.saturating_add(3).clamp(6, 20);
        let size = (sps.width, sps.height);
        let geometry = Geometry { crop: info.crop, bits: plan.format.bits(), color: info.color, par: info.par };
        let name = format!("DXVA HEVC ({})", gpu.name());
        let session = Session::new(gpu, plan.profile, plan.format, size, count, geometry)?;
        let front = Front::new(session, info.length_size, size, plan.format.bits(), &info.parameter_sets).map_err(|e| e.to_string())?;
        log::info!("hardware decoding: {name}");
        Ok(Self { front, info, name, fed: 0, fail_after: None })
    }

    /// Test hook: fail every decode call after the first `n` (a GPU lost mid-stream).
    pub fn fail_after(&mut self, n: u64) {
        self.fail_after = Some(n);
    }
}

impl VideoDecoder for DxvaDecoder {
    fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        self.fed += 1;
        if self.fail_after.is_some_and(|n| self.fed > n) {
            return Err(decode_err("DXVA decoder failed (test hook)"));
        }
        ensure_com().map_err(decode_err)?;
        self.front.decode(sample, pts)
    }

    fn flush(&mut self) -> Vec<DecodedFrame> {
        if ensure_com().is_err() {
            return Vec::new();
        }
        match self.front.flush() {
            Ok(out) => out,
            Err(e) => {
                log::warn!("{}: {e} while flushing", self.name);
                Vec::new()
            }
        }
    }

    fn reset(&mut self) {
        self.front.reset();
    }

    fn skip_before(&mut self, pts: Option<i64>) {
        self.front.skip_before(pts);
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn is_random_access(&self, sample: &[u8]) -> Option<bool> {
        self.info.is_random_access(sample)
    }

    fn is_disposable(&self, sample: &[u8]) -> bool {
        self.info.is_disposable(sample)
    }
}
