//! Video Denoise on the graphics card: the 3-D non-local-means filter of
//! [`filmcraft_render::vfx::denoise_reference`] as one WGSL compute shader.
//!
//! The renderer asks for it through [`filmcraft_render::vfx::DenoiseBackend`]; [`install`] puts one in place for a
//! device. The planes of the frame and its neighbours go up as layers of one texture, the shader filters in bands of
//! workgroup rows (each its own submission, so no single job runs long enough for the driver to give up on it), and the
//! filtered planes come back through a staging buffer. Anything the card can't take (a picture past its texture size, a
//! job past [`MEMORY_BUDGET`], a lost device) returns `None` and the CPU does that frame.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use filmcraft_render::vfx::{DenoiseBackend, DenoiseRequest, set_denoise_backend};
use rayon::prelude::*;

const TILE: u32 = 16;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Most video memory one job may use (frames, output and staging together).
pub const MEMORY_BUDGET: u64 = 2 << 30;
/// Most frames one job may use (the frame and two neighbours each side).
const MAX_FRAMES: usize = 5;
/// Layers of the frame texture: the frames of the job plus one, so that when playback moves on by a frame the one new
/// frame takes the layer of the frame that left and the other four are already there.
const CACHE_LAYERS: usize = MAX_FRAMES + 1;
/// Rows of the picture uploaded per copy.
const UPLOAD_ROWS: usize = 128;
/// How long the frame texture and buffers are kept (a few hundred MB at 4K) once nothing has used them.
const IDLE_RELEASE: std::time::Duration = std::time::Duration::from_secs(10);
/// Candidate evaluations (workgroups times candidates) per submission.
const WORK_PER_SUBMIT: u64 = 400_000;

/// Installs the GPU filter on `device` as the renderer's Video Denoise backend, replacing any earlier one.
///
/// Setting the environment variable `FILMCRAFT_DENOISE_CPU` keeps the filter on the CPU (to compare the two).
pub fn install(device: &wgpu::Device, queue: &wgpu::Queue) {
    if !GpuDenoise::supported(device) || std::env::var_os("FILMCRAFT_DENOISE_CPU").is_some() {
        return;
    }
    set_denoise_backend(Some(Arc::new(GpuDenoise::new(device, queue))));
}

/// What a job's textures and buffers are sized for; kept for the next frame of the same size.
struct Buffers {
    key: (usize, usize),
    /// What each layer of `frames` holds (a hash of its planes), and when it was last used.
    layers: [Option<u64>; CACHE_LAYERS],
    used: [u64; CACHE_LAYERS],
    clock: u64,
    last_used: std::time::Instant,
    frames: wgpu::Texture,
    frames_view: wgpu::TextureView,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    staging: wgpu::Buffer,
    row_bytes: usize,
}

pub struct GpuDenoise {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: OnceLock<Option<(wgpu::ComputePipeline, wgpu::BindGroupLayout)>>,
    buffers: Arc<Mutex<Option<Buffers>>>,
    /// Whether a thread is waiting to let go of the buffers.
    reaper: Arc<std::sync::atomic::AtomicBool>,
    idle_release: std::time::Duration,
    /// Frames sent to the card so far (stats and tests).
    pub uploaded_frames: std::sync::atomic::AtomicU64,
}

impl GpuDenoise {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        GpuDenoise {
            device: device.clone(),
            queue: queue.clone(),
            pipeline: OnceLock::new(),
            buffers: Arc::new(Mutex::new(None)),
            reaper: Arc::default(),
            idle_release: IDLE_RELEASE,
            uploaded_frames: Default::default(),
        }
    }

    /// Whether `device` can run the shader (compute with a 16 x 16 workgroup and 11 KB of shared memory).
    pub fn supported(device: &wgpu::Device) -> bool {
        let l = device.limits();
        l.max_compute_invocations_per_workgroup >= 256
            && l.max_compute_workgroup_size_x >= 16
            && l.max_compute_workgroup_size_y >= 16
            && l.max_compute_workgroup_storage_size >= 12 * 1024
            && l.max_storage_textures_per_shader_stage >= 1
            && l.max_texture_array_layers >= 2
    }

    fn pipeline(&self) -> Option<&(wgpu::ComputePipeline, wgpu::BindGroupLayout)> {
        self.pipeline
            .get_or_init(|| {
                let d = &self.device;
                let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("filmcraft-denoise"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("denoise.wgsl").into()),
                });
                let bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("denoise"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                                view_dimension: wgpu::TextureViewDimension::D2Array,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::StorageTexture {
                                access: wgpu::StorageTextureAccess::WriteOnly,
                                format: FORMAT,
                                view_dimension: wgpu::TextureViewDimension::D2,
                            },
                            count: None,
                        },
                    ],
                });
                let pl =
                    d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("denoise"), bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
                let pipeline = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("denoise"),
                    layout: Some(&pl),
                    module: &shader,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: None,
                });
                Some((pipeline, bgl))
            })
            .as_ref()
    }

    fn make_buffers(&self, w: usize, h: usize) -> Buffers {
        let d = &self.device;
        let size = |depth| wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: depth };
        let frames = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("denoise-frames"),
            size: size(CACHE_LAYERS as u32),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let frames_view = frames.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let out = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("denoise-out"),
            size: size(1),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());
        let row_bytes = (w * 16).div_ceil(256) * 256;
        let staging = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("denoise-staging"),
            size: (row_bytes * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Buffers {
            key: (w, h),
            layers: [None; CACHE_LAYERS],
            used: [0; CACHE_LAYERS],
            clock: 0,
            last_used: std::time::Instant::now(),
            frames,
            frames_view,
            out,
            out_view,
            staging,
            row_bytes,
        }
    }

    /// Bytes of video memory a job of this size needs.
    fn memory(w: usize, h: usize) -> u64 {
        // half-float layers, the f32 output and the f32 staging buffer
        let px = (w as u64).saturating_mul(h as u64);
        px.saturating_mul(8 * CACHE_LAYERS as u64 + 32)
    }

    fn run(&self, r: &DenoiseRequest) -> Option<[Vec<f32>; 3]> {
        use wgpu::util::DeviceExt;
        let (w, h) = (r.w, r.h);
        let layers = r.frames.len();
        let n = w.checked_mul(h)?;
        if w == 0 || h == 0 || layers == 0 || layers > MAX_FRAMES {
            return None;
        }
        if r.frames.iter().any(|f| f.y.len() != n || f.cb.len() != n || f.cr.len() != n) {
            return None;
        }
        let lim = self.device.limits();
        let side = w.max(h) as u64;
        if side > lim.max_texture_dimension_2d as u64
            || CACHE_LAYERS as u64 > lim.max_texture_array_layers as u64
            || Self::memory(w, h) > MEMORY_BUDGET
            || ((w * 16).div_ceil(256) * 256 * h) as u64 > lim.max_buffer_size
        {
            return None;
        }
        let (pipeline, bgl) = self.pipeline()?;
        let mut guard = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.as_ref().is_none_or(|b| b.key != (w, h)) {
            *guard = None; // free the old ones before the new ones are made
            *guard = Some(self.make_buffers(w, h));
        }
        let bufs = guard.as_mut()?;

        // Which layer holds which frame. A frame the texture already holds (matched by a hash of its planes) is not sent
        // again: playing forward, four of the five frames of a job were in the last one.
        let hashes: Vec<u64> = r.frames.iter().map(frame_hash).collect();
        bufs.clock += 1;
        bufs.last_used = std::time::Instant::now();
        let mut slot_of = vec![usize::MAX; layers];
        let mut pinned = [false; CACHE_LAYERS];
        for (i, hash) in hashes.iter().enumerate() {
            if let Some(s) = bufs.layers.iter().position(|l| *l == Some(*hash)) {
                slot_of[i] = s;
                pinned[s] = true;
                bufs.used[s] = bufs.clock;
            }
        }
        let mut to_send: Vec<(usize, usize)> = Vec::new();
        for i in 0..layers {
            if slot_of[i] != usize::MAX {
                continue;
            }
            // two frames with the same picture (a held frame) share a layer
            if let Some(j) = (0..i).find(|j| hashes[*j] == hashes[i]) {
                slot_of[i] = slot_of[j];
                continue;
            }
            // else the layer unused longest that this job doesn't need
            let s = (0..CACHE_LAYERS).filter(|s| !pinned[*s]).min_by_key(|s| (bufs.layers[*s].is_some(), bufs.used[*s]))?;
            pinned[s] = true;
            slot_of[i] = s;
            bufs.layers[s] = Some(hashes[i]);
            bufs.used[s] = bufs.clock;
            to_send.push((i, s));
        }
        self.uploaded_frames.fetch_add(to_send.len() as u64, std::sync::atomic::Ordering::Relaxed);
        let bufs = &*bufs;

        // upload: every frame is a layer (Y, Cb and Cr in xyz) as half floats. Half the bytes of f32, and the error (under 0.04 on
        // the 0..255 scale, 0.01 in the shadows) is far below the noise being removed. In blocks of rows, converted in parallel.
        let mut scratch = vec![0u8; UPLOAD_ROWS * w * 8];
        for &(frame, layer) in &to_send {
            let Some(f) = r.frames.get(frame) else {
                continue;
            };
            for y0 in (0..h).step_by(UPLOAD_ROWS) {
                let rows = UPLOAD_ROWS.min(h - y0);
                let Some(block) = scratch.get_mut(..rows * w * 8) else {
                    continue;
                };
                let base = y0 * w;
                block.par_chunks_mut(w * 8).enumerate().for_each(|(row, line)| {
                    let o = base + row * w;
                    for (x, px) in line.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                        let v = [f.y.get(o + x), f.cb.get(o + x), f.cr.get(o + x)].map(|v| v.copied().unwrap_or(0.0));
                        for (dst, val) in px.as_chunks_mut::<2>().0.iter_mut().zip([v[0], v[1], v[2], 1.0f32]) {
                            *dst = crate::f32_to_f16(val).to_le_bytes();
                        }
                    }
                });
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &bufs.frames,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y: y0 as u32, z: layer as u32 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    block,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((w * 8) as u32), rows_per_image: Some(rows as u32) },
                    wgpu::Extent3d { width: w as u32, height: rows as u32, depth_or_array_layers: 1 },
                );
            }
        }
        // the filter, in bands of workgroup rows
        let inv = |s: f32| 1.0 / (s * s).max(1e-6);
        let patch = 7.0f32 * 7.0 * 3.0;
        let candidates = {
            let rh = r.search_here.clamp(0, 4) as u64;
            let ro = r.search_other.clamp(0, 4) as u64;
            ((2 * rh + 1).pow(2) - 1) + (layers as u64 - 1) * (2 * ro + 1).pow(2)
        };
        let gx = (w as u32).div_ceil(TILE);
        let gy = (h as u32).div_ceil(TILE);
        let band = (WORK_PER_SUBMIT / (gx as u64 * candidates.max(1))).clamp(1, gy as u64) as u32;
        let mut y = 0u32;
        while y < gy {
            let rows = band.min(gy - y);
            let mut params = Vec::with_capacity(64);
            for v in [w as u32, h as u32, (layers - 1) as u32, y] {
                params.extend_from_slice(&v.to_le_bytes());
            }
            for v in [r.search_here.clamp(0, 4), r.search_other.clamp(0, 4), 0, 0] {
                params.extend_from_slice(&v.to_le_bytes());
            }
            for v in [inv(r.sigma[0]), inv(r.sigma[1]), inv(r.sigma[2]), 1.0 / patch] {
                params.extend_from_slice(&v.to_le_bytes());
            }
            for v in [1.0 / r.h2.max(1e-6), 0.0, 0.0, 0.0] {
                params.extend_from_slice(&v.to_le_bytes());
            }
            // which layer of the texture each frame of the job is in
            for k in 0..8 {
                let slot = slot_of.get(k).copied().filter(|s| *s < CACHE_LAYERS).unwrap_or(0);
                params.extend_from_slice(&(slot as u32).to_le_bytes());
            }
            let ub = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("denoise-params"),
                contents: &params,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("denoise"),
                layout: bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: ub.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&bufs.frames_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&bufs.out_view) },
                ],
            });
            let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("denoise") });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("denoise"), timestamp_writes: None });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(gx, rows, 1);
            }
            self.queue.submit([enc.finish()]);
            y += rows;
        }

        // read it back
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("denoise-read") });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &bufs.out, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &bufs.staging,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bufs.row_bytes as u32), rows_per_image: Some(h as u32) },
            },
            wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = bufs.staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(30)) }).ok()?;
        rx.recv().ok()?.ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut out = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
        let [oy, ocb, ocr] = &mut out;
        oy.par_chunks_mut(w).zip(ocb.par_chunks_mut(w)).zip(ocr.par_chunks_mut(w)).enumerate().for_each(|(row, ((y, cb), cr))| {
            let Some(line) = data.get(row * bufs.row_bytes..row * bufs.row_bytes + w * 16) else {
                return;
            };
            for ((px, y), (cb, cr)) in line.as_chunks::<16>().0.iter().zip(y.iter_mut()).zip(cb.iter_mut().zip(cr.iter_mut())) {
                let f = |i: usize| f32::from_le_bytes([px[i], px[i + 1], px[i + 2], px[i + 3]]);
                *y = f(0);
                *cb = f(4);
                *cr = f(8);
            }
        });
        drop(data);
        bufs.staging.unmap();
        drop(guard);
        self.watch_idle();
        Some(out)
    }

    /// Starts a thread that frees the buffers once they have been idle for [`IDLE_RELEASE`]; it ends when they are gone.
    fn watch_idle(&self) {
        use std::sync::atomic::Ordering;
        if self.reaper.swap(true, Ordering::SeqCst) {
            return;
        }
        let (buffers, flag, idle) = (self.buffers.clone(), self.reaper.clone(), self.idle_release);
        let started = std::thread::Builder::new().name("denoise-gpu-idle".into()).spawn(move || {
            loop {
                std::thread::sleep(idle / 2);
                let mut b = buffers.lock().unwrap_or_else(PoisonError::into_inner);
                if b.as_ref().is_none_or(|x| x.last_used.elapsed() >= idle) {
                    *b = None;
                    flag.store(false, Ordering::SeqCst);
                    return;
                }
            }
        });
        if started.is_err() {
            self.reaper.store(false, Ordering::SeqCst);
        }
    }
}

/// A 64-bit hash of a frame's three planes (every value, so two frames match only if they are the same picture).
fn frame_hash(f: &filmcraft_render::vfx::DenoiseFrame) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut total = (f.y.len() as u64).wrapping_mul(K);
    for (k, plane) in [f.y, f.cb, f.cr].into_iter().enumerate() {
        let parts: Vec<u64> = plane
            .par_chunks(1 << 15)
            .map(|c| {
                let mut a = 0x243F_6A88_85A3_08D3u64;
                for v in c {
                    a = (a ^ u64::from(v.to_bits())).wrapping_mul(K);
                    a ^= a >> 29;
                }
                a
            })
            .collect();
        for (i, p) in parts.into_iter().enumerate() {
            total = (total ^ p.wrapping_add((i as u64) << 3 | k as u64)).wrapping_mul(K);
            total ^= total >> 32;
        }
    }
    total
}

impl DenoiseBackend for GpuDenoise {
    fn filter(&self, request: &DenoiseRequest) -> Option<[Vec<f32>; 3]> {
        // a driver fault must never take the editor down: the frame is then done on the CPU
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(request))).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_render::vfx::{DenoiseFrame, denoise_reference};

    /// Deterministic noise with a spread of about one (an LCG, so the test needs no generator).
    fn noise(seed: &mut u64) -> f32 {
        let mut s = 0.0;
        for _ in 0..12 {
            *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            s += ((*seed >> 33) as f32) / (1u64 << 31) as f32;
        }
        s - 6.0
    }

    /// A picture with a hard edge and a gradient, plus noise: Y', Cb, Cr on the 0..255 scale.
    fn frame(w: usize, h: usize, seed: u64) -> [Vec<f32>; 3] {
        let mut s = seed;
        let n = w * h;
        let mut p = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let base = if x > w / 2 { 170.0 } else { 40.0 + y as f32 };
                p[0][i] = base + 4.0 * noise(&mut s);
                p[1][i] = -10.0 + 2.0 * noise(&mut s);
                p[2][i] = 15.0 + 2.0 * noise(&mut s);
            }
        }
        p
    }

    fn compare(w: usize, h: usize, neighbours: usize, here: i32, other: i32) {
        let Some((device, queue)) = crate::blend_tests::device() else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        if !GpuDenoise::supported(&device) {
            eprintln!("device cannot run the denoise shader: skipped");
            return;
        }
        let planes: Vec<[Vec<f32>; 3]> = (0..=neighbours).map(|k| frame(w, h, 7 + k as u64)).collect();
        let frames: Vec<DenoiseFrame> = planes.iter().map(|p| DenoiseFrame { y: &p[0], cb: &p[1], cr: &p[2] }).collect();
        let r = DenoiseRequest { w, h, frames, h2: 0.5, sigma: [4.0, 2.0, 2.0], search_here: here, search_other: other };
        let want = denoise_reference(&r);
        let got = GpuDenoise::new(&device, &queue).run(&r).expect("the GPU takes a small job");
        for k in 0..3 {
            let (mut worst, mut sum) = (0.0f32, 0.0f64);
            for (a, b) in want[k].iter().zip(&got[k]) {
                let d = (a - b).abs();
                worst = worst.max(d);
                sum += d as f64;
            }
            let mean = sum / want[k].len() as f64;
            // the CPU's exponential is a polynomial good to 1e-3, and sums run in another order: values on a 0..255 scale agree to a few hundredths
            assert!(worst < 0.5 && mean < 0.02, "{w}x{h} plane {k}: worst {worst}, mean {mean}");
        }
    }

    #[test]
    fn gpu_denoise_matches_the_cpu_with_neighbours() {
        compare(70, 45, 2, 2, 1);
    }

    #[test]
    fn gpu_denoise_matches_the_cpu_on_one_frame() {
        compare(33, 29, 0, 3, 0);
    }

    #[test]
    fn gpu_denoise_matches_the_cpu_with_wide_search() {
        compare(40, 40, 4, 3, 2);
    }

    fn close(want: &[Vec<f32>; 3], got: &[Vec<f32>; 3], what: &str) {
        for k in 0..3 {
            let worst = want[k].iter().zip(&got[k]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 0.5, "{what}: plane {k} worst {worst}");
        }
    }

    #[test]
    fn frames_already_on_the_card_are_not_sent_again() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        if !GpuDenoise::supported(&device) {
            return;
        }
        let g = GpuDenoise::new(&device, &queue);
        let (w, h) = (48, 36);
        let planes: Vec<[Vec<f32>; 3]> = (0..8).map(|k| frame(w, h, 100 + k)).collect();
        let request = |from: usize, count: usize| DenoiseRequest {
            w,
            h,
            frames: planes[from..from + count].iter().map(|p| DenoiseFrame { y: &p[0], cb: &p[1], cr: &p[2] }).collect(),
            h2: 0.5,
            sigma: [4.0, 2.0, 2.0],
            search_here: 1,
            search_other: 1,
        };
        let sent = || g.uploaded_frames.load(std::sync::atomic::Ordering::Relaxed);
        // playing forward: the first job sends five frames, each next one only the frame that came in
        for (step, expect) in [(0, 5), (1, 1), (2, 1), (3, 1)] {
            let before = sent();
            let r = request(step, 5);
            let got = g.run(&r).expect("the GPU takes it");
            close(&denoise_reference(&r), &got, &format!("step {step}"));
            assert_eq!(sent() - before, expect, "frames sent at step {step}");
        }
        // the same job again sends nothing, and a job at the clip's edge (fewer frames) is served from what is there
        let before = sent();
        let r = request(3, 5);
        close(&denoise_reference(&r), &g.run(&r).expect("again"), "repeat");
        let r = request(4, 3);
        close(&denoise_reference(&r), &g.run(&r).expect("edge"), "edge");
        assert_eq!(sent() - before, 0);
        // stepping back, to frames still held, costs nothing either; a jump costs only the frames not held
        let before = sent();
        let r = request(0, 5);
        close(&denoise_reference(&r), &g.run(&r).expect("jump"), "jump");
        assert!(sent() - before <= 5);
    }

    #[test]
    fn two_identical_frames_share_a_layer_and_the_result_is_right() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        if !GpuDenoise::supported(&device) {
            return;
        }
        let g = GpuDenoise::new(&device, &queue);
        let (w, h) = (40, 30);
        let a = frame(w, h, 1);
        let b = frame(w, h, 2);
        fn fr(p: &[Vec<f32>; 3]) -> DenoiseFrame<'_> {
            DenoiseFrame { y: &p[0], cb: &p[1], cr: &p[2] }
        }
        let r = DenoiseRequest { w, h, frames: vec![fr(&a), fr(&b), fr(&b), fr(&b), fr(&a)], h2: 0.5, sigma: [4.0, 2.0, 2.0], search_here: 1, search_other: 1 };
        close(&denoise_reference(&r), &g.run(&r).expect("takes it"), "held frames");
        assert_eq!(g.uploaded_frames.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    #[test]
    fn idle_buffers_are_let_go_and_the_next_job_still_works() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        if !GpuDenoise::supported(&device) {
            return;
        }
        let mut g = GpuDenoise::new(&device, &queue);
        g.idle_release = std::time::Duration::from_millis(300);
        let (w, h) = (32, 24);
        let a = frame(w, h, 5);
        fn fr(p: &[Vec<f32>; 3]) -> DenoiseFrame<'_> {
            DenoiseFrame { y: &p[0], cb: &p[1], cr: &p[2] }
        }
        let r = DenoiseRequest { w, h, frames: vec![fr(&a)], h2: 0.5, sigma: [4.0, 2.0, 2.0], search_here: 2, search_other: 0 };
        close(&denoise_reference(&r), &g.run(&r).expect("first"), "first");
        assert!(g.buffers.lock().unwrap_or_else(PoisonError::into_inner).is_some());
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert!(g.buffers.lock().unwrap_or_else(PoisonError::into_inner).is_none(), "buffers still held after the idle time");
        // the cache went with them, so the frame is sent again, and the result is right
        let before = g.uploaded_frames.load(std::sync::atomic::Ordering::Relaxed);
        close(&denoise_reference(&r), &g.run(&r).expect("after release"), "after release");
        assert_eq!(g.uploaded_frames.load(std::sync::atomic::Ordering::Relaxed) - before, 1);
    }

    #[test]
    fn a_job_of_more_frames_than_the_card_keeps_goes_back_to_the_cpu() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        let g = GpuDenoise::new(&device, &queue);
        let p = frame(8, 8, 3);
        let frames = (0..MAX_FRAMES + 1).map(|_| DenoiseFrame { y: &p[0], cb: &p[1], cr: &p[2] }).collect();
        assert!(g.filter(&DenoiseRequest { w: 8, h: 8, frames, h2: 1.0, sigma: [1.0; 3], search_here: 1, search_other: 1 }).is_none());
    }

    #[test]
    fn a_picture_the_card_cannot_hold_goes_back_to_the_cpu() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        let g = GpuDenoise::new(&device, &queue);
        let big = vec![0.0f32; 4];
        let f = DenoiseFrame { y: &big, cb: &big, cr: &big };
        // a size that is not what the planes hold, and an empty request
        assert!(g.filter(&DenoiseRequest { w: 100, h: 100, frames: vec![f], h2: 1.0, sigma: [1.0; 3], search_here: 1, search_other: 1 }).is_none());
        assert!(g.filter(&DenoiseRequest { w: 0, h: 0, frames: vec![], h2: 1.0, sigma: [1.0; 3], search_here: 1, search_other: 1 }).is_none());
        let huge = DenoiseRequest { w: 1 << 20, h: 1 << 20, frames: vec![f], h2: 1.0, sigma: [1.0; 3], search_here: 1, search_other: 1 };
        assert!(g.filter(&huge).is_none());
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use filmcraft_render::vfx::DenoiseFrame;

    /// `cargo test -p filmcraft-gpu --release --lib denoise::timing -- --ignored --nocapture`
    #[test]
    #[ignore = "timing on the machine's own GPU"]
    fn four_k_frame_times() {
        let Some((device, queue)) = crate::blend_tests::device() else {
            return;
        };
        let g = GpuDenoise::new(&device, &queue);
        let (w, h) = (4096usize, 2160usize);
        let planes: Vec<Vec<f32>> =
            (0..12usize).map(|k| (0..w * h).map(|i| (((i + k * 7919) * 2654435761usize) >> 7 & 255) as f32 * 0.05 + 60.0).collect()).collect();
        for (each_side, here, other, name) in
            [(1usize, 0, 1, "1 each side, small"), (1, 2, 1, "1 each side, medium"), (2, 3, 2, "2 each side, medium"), (2, 4, 3, "2 each side, large")]
        {
            let n = 2 * each_side + 1;
            let job = |from: usize| DenoiseRequest {
                w,
                h,
                frames: planes[from..from + n].iter().map(|p| DenoiseFrame { y: p, cb: p, cr: p }).collect(),
                h2: 0.5,
                sigma: [4.0, 2.0, 2.0],
                search_here: here,
                search_other: other,
            };
            let t = std::time::Instant::now();
            let _ = g.run(&job(0));
            let first = t.elapsed();
            let t = std::time::Instant::now();
            let steps = 4;
            for s in 1..=steps {
                let _ = g.run(&job(s));
            }
            eprintln!(
                "4K {name}: first {:.0} ms, playing on {:.0} ms a frame",
                first.as_secs_f64() * 1000.0,
                t.elapsed().as_secs_f64() * 1000.0 / steps as f64
            );
        }
    }
}
