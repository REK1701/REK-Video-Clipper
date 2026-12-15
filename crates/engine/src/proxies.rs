//! Proxies and ingest (Clip ▸ Proxy ▸ Create / Attach / Reconnect Full Resolution, Toggle Proxies,
//! Project Settings ▸ Ingest Settings).
//!
//! - **Create.** A background job transcodes each clip with our own encoders (ProRes 422 Proxy /
//!   LT or H.264 at ¼ or ½ size, audio included) and attaches the results when it finishes
//!   ([`poll`] applies finished jobs; the frontend calls it every frame through
//!   `Session::poll_persistence`).
//! - **Attach.** A proxy must have the original's duration (±1 frame) and frame rate; its frame
//!   size and aspect may differ.
//! - **Toggle.** `media.toggleProxies` flips Preferences ▸ Media ▸ Enable proxies; the media pool
//!   then hands proxies to monitors and playback. Export always uses full resolution.
//! - **Ingest.** With ingest enabled, `file.import` copies (verified by fingerprint), transcodes
//!   and/or creates proxies.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use filmcraft_export::{ExportSettings, Format, GpuRendering, HardwareEncoding, Progress, Report};
use filmcraft_media::{MediaKind, SharedSource};
use filmcraft_project::{IngestAction, ItemId, ItemKind, MediaClip, MediaRef, Project, SequenceSettings, TrackKind};
use filmcraft_time::{Tick, TimeRange};
use serde::Serialize;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, always, bad, bool_p, str_p, u64_p};
use crate::{EngineError, Result, Session};

/// A proxy / transcode preset.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    #[serde(skip)]
    pub format: Format,
    /// Frame size relative to the original.
    pub scale: f32,
    /// ProRes flavour (`proxy`, `lt`, `hq`) for ProRes presets.
    pub prores: &'static str,
    pub extension: &'static str,
    /// Offered for proxies (else only for transcodes).
    pub proxy: bool,
    /// H.264 bitrate relative to the standard one (1.0); ProRes has a fixed rate per flavour.
    pub bitrate_scale: f32,
}

const fn preset_of(
    id: &'static str,
    label: &'static str,
    format: Format,
    scale: f32,
    prores: &'static str,
    extension: &'static str,
    proxy: bool,
    bitrate_scale: f32,
) -> Preset {
    Preset { id, label, format, scale, prores, extension, proxy, bitrate_scale }
}

pub const PRESETS: &[Preset] = &[
    preset_of("prores_proxy_quarter", "ProRes 422 Proxy, ¼ size", Format::ProRes, 0.25, "proxy", "mov", true, 1.0),
    preset_of("prores_proxy_half", "ProRes 422 Proxy, ½ size", Format::ProRes, 0.5, "proxy", "mov", true, 1.0),
    preset_of("prores_lt_quarter", "ProRes 422 LT, ¼ size", Format::ProRes, 0.25, "lt", "mov", true, 1.0),
    preset_of("prores_lt_half", "ProRes 422 LT, ½ size", Format::ProRes, 0.5, "lt", "mov", true, 1.0),
    preset_of("h264_quarter", "H.264, ¼ size", Format::H264, 0.25, "", "mp4", true, 1.0),
    preset_of("h264_half", "H.264, ½ size", Format::H264, 0.5, "", "mp4", true, 1.0),
    preset_of("h264_quarter_low", "H.264, ¼ size, low bitrate", Format::H264, 0.25, "", "mp4", true, 0.5),
    preset_of("h264_quarter_high", "H.264, ¼ size, high bitrate", Format::H264, 0.25, "", "mp4", true, 2.0),
    preset_of("h264_half_low", "H.264, ½ size, low bitrate", Format::H264, 0.5, "", "mp4", true, 0.5),
    preset_of("h264_half_high", "H.264, ½ size, high bitrate", Format::H264, 0.5, "", "mp4", true, 2.0),
    preset_of("prores_lt", "ProRes 422 LT (full size)", Format::ProRes, 1.0, "lt", "mov", false, 1.0),
    preset_of("prores_hq", "ProRes 422 HQ (full size)", Format::ProRes, 1.0, "hq", "mov", false, 1.0),
    preset_of("h264", "H.264 (full size)", Format::H264, 1.0, "", "mp4", false, 1.0),
];

/// The preset Auto Proxy makes proxies with: Preferences ▸ Media ▸ Auto Proxy (type, size and, for
/// H.264, quality). An unknown value falls back to the lightweight default.
pub fn auto_preset(m: &crate::autosave::MediaPrefs) -> &'static Preset {
    let half = m.auto_proxy_size == "half";
    let id = match (m.auto_proxy_type.as_str(), half, m.auto_proxy_quality.as_str()) {
        ("proresProxy", false, _) => "prores_proxy_quarter",
        ("proresProxy", true, _) => "prores_proxy_half",
        ("proresLt", false, _) => "prores_lt_quarter",
        ("proresLt", true, _) => "prores_lt_half",
        (_, false, "low") => "h264_quarter_low",
        (_, false, "high") => "h264_quarter_high",
        (_, true, "low") => "h264_half_low",
        (_, true, "high") => "h264_half_high",
        (_, false, _) => "h264_quarter",
        (_, true, _) => "h264_half",
    };
    preset(id).unwrap_or(&PRESETS[0])
}

pub const DEFAULT_PROXY_PRESET: &str = "prores_proxy_quarter";
pub const DEFAULT_TRANSCODE_PRESET: &str = "prores_lt";

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// What to do with a finished job's outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnDone {
    /// Attach outputs as proxies.
    AttachProxies,
    /// Point the clips at the outputs (ingest transcode).
    ReplaceMedia,
    /// Nothing (the job's own result is the product, e.g. Project Manager).
    Nothing,
}

/// A media job whose outputs still have to be applied to the project.
pub struct PendingJob {
    pub job: u64,
    pub on_done: OnDone,
    /// The items the job works on (Auto Proxy leaves those alone).
    pub items: Vec<ItemId>,
    /// (item, output path) for each finished output.
    pub outputs: Arc<Mutex<Vec<(ItemId, String)>>>,
}

/// Transcode `range` (whole media when None) of one media clip to `out` with `preset`, blocking.
/// `progress.total` is the caller's; this adds one per frame to `progress.done`.
pub fn transcode(
    clip: &MediaClip,
    name: &str,
    src: SharedSource,
    range: Option<TimeRange>,
    out: &str,
    preset: &Preset,
    progress: &Progress,
) -> std::result::Result<Report, String> {
    transcode_with_file(clip, name, src, range, Dest { path: out, file: None }, preset, progress)
}

/// Output path, plus the already-open file to write into when the caller holds one.
struct Dest<'a> {
    path: &'a str,
    file: Option<Arc<std::fs::File>>,
}

fn transcode_with_file(
    clip: &MediaClip,
    name: &str,
    src: SharedSource,
    range: Option<TimeRange>,
    dest: Dest<'_>,
    preset: &Preset,
    progress: &Progress,
) -> std::result::Result<Report, String> {
    let Dest { path: out, file: output_file } = dest;
    let info = &clip.info;
    let rate = clip.frame_rate();
    let mut st = SequenceSettings::default();
    if let Some(v) = &info.video {
        st.width = v.width;
        st.height = v.height;
        // pixels in = pixels out: the sequence has the clip's pixel aspect, so nothing is stretched
        st.par = clip.pixel_aspect();
    }
    st.frame_rate = rate;
    st.sample_rate = info.audio().map_or(48_000, |a| a.sample_rate.max(8000));
    let mut p = Project::new("transcode");
    let mut c = clip.clone();
    c.offline = false;
    c.proxy = None;
    let item = p.add_item(name, filmcraft_project::Label::Iris, ItemKind::Media(c), None);
    let has_v = info.video.is_some();
    let has_a = info.has_audio();
    let seq = p.new_sequence("transcode", st, usize::from(has_v), usize::from(has_a), None);
    let range = range.unwrap_or(TimeRange { start: Tick::ZERO, duration: info.duration });
    let mut placed = Vec::new();
    if has_v && let Some(ti) = p.make_track_item(item, TrackKind::Video, Tick::ZERO, range, rate) {
        placed.push((TrackKind::Video, ti));
    }
    if has_a && let Some(ti) = p.make_track_item(item, TrackKind::Audio, Tick::ZERO, range, rate) {
        placed.push((TrackKind::Audio, ti));
    }
    let q = p.sequence_mut(seq).ok_or("no sequence")?;
    for (k, ti) in placed {
        let t = if k == TrackKind::Video { &mut q.video_tracks[0] } else { &mut q.audio_tracks[0] };
        t.items.push(ti);
    }
    let format = if has_v { preset.format } else { Format::Wav };
    let settings = ExportSettings {
        format,
        path: out.to_string(),
        scale: preset.scale,
        include_audio: has_a,
        quality: 85,
        bitrate_kbps: (((info.video.as_ref().map_or(1920 * 1080, |v| v.width * v.height) as f64 * (preset.scale * preset.scale) as f64) / 200.0).max(800.0)
            * f64::from(preset.bitrate_scale)) as u32,
        part_of_batch: true,
        prores_profile: preset.prores.to_string(),
        output_file,
        // a proxy is a working copy, not a delivery: the graphics card scales it (and, for H.264, encodes it); the
        // CPU renderer and encoder stay the fallback where there is no card
        gpu_rendering: GpuRendering::Auto,
        hardware_encoding: HardwareEncoding::Auto,
        ..Default::default()
    };
    let project = Arc::new(p);
    let provider = move |id: ItemId| (id == item).then(|| src.clone());
    filmcraft_export::export(&project, seq, &settings, &provider, progress).map_err(|e| e.to_string())
}

/// An output created exclusively while choosing its name. Unless kept after a successful
/// transcode, dropping it removes only that file (including on a cancelled or rejected job).
struct ReservedOutput {
    path: PathBuf,
    file: Option<Arc<std::fs::File>>,
    keep: bool,
}

impl ReservedOutput {
    fn path(&self) -> &Path {
        &self.path
    }

    fn file(&self) -> Option<Arc<std::fs::File>> {
        self.file.clone()
    }

    fn preserve(&mut self) {
        self.keep = true;
    }
}

impl Drop for ReservedOutput {
    fn drop(&mut self) {
        if !self.keep {
            // Release our handle before removal, which is required on Windows.
            self.file.take();
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Reserve a numbered output name without following a later replacement of its pathname.
fn reserve_unique_path(dir: &Path, stem: &str, suffix: &str, ext: &str, taken: &[String]) -> Result<ReservedOutput> {
    std::fs::create_dir_all(dir).map_err(|e| EngineError::Other(format!("{}: {e}", dir.display())))?;
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}{suffix}.{ext}") } else { format!("{stem}{suffix} {n}.{ext}") };
        let path = dir.join(name);
        if taken.contains(&path.to_string_lossy().into_owned()) {
            n += 1;
            continue;
        }
        match std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
            Ok(file) => {
                return Ok(ReservedOutput { path, file: Some(Arc::new(file)), keep: false });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(EngineError::Other(format!("{}: {e}", path.display()))),
        }
    }
}

/// Frames a transcode of `clip` will write (for progress totals).
pub fn frame_count(clip: &MediaClip, range: Option<TimeRange>) -> u64 {
    let rate = clip.frame_rate();
    let d = range.map_or(clip.info.duration, |r| r.duration);
    if clip.info.video.is_none() { 1 } else { rate.frame_at(d).max(1) as u64 }
}

/// `<dir>/<stem><suffix>.<ext>`, numbered when the name is taken.
pub fn unique_path(dir: &Path, stem: &str, suffix: &str, ext: &str, taken: &[String]) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}{suffix}.{ext}") } else { format!("{stem}{suffix} {n}.{ext}") };
        let p = dir.join(name);
        if !p.exists() && !taken.contains(&p.to_string_lossy().into_owned()) {
            return p;
        }
        n += 1;
    }
}

pub fn media_path(p: &Project, item: ItemId) -> Option<(MediaClip, String, String)> {
    let it = p.item(item)?;
    let m = it.as_media()?;
    match &m.media {
        MediaRef::File { path } => Some((m.clone(), path.clone(), it.name.clone())),
        MediaRef::Generator(_) => None,
    }
}

pub(crate) fn items_param(s: &Session, p: &Value) -> Vec<ItemId> {
    match p.get("items").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).map(ItemId).collect(),
        None => u64_p(p, "item").map(|i| vec![ItemId(i)]).unwrap_or_else(|| s.state.project_selection.clone()),
    }
}

/// Start a background transcode job over `work` (item, output path, preset). Returns the job id.
/// What to say about the files a media job could not do, naming the first few.
fn failure_summary(failed: &[String], total: usize) -> Option<String> {
    const NAMED: usize = 5;
    if failed.is_empty() {
        return None;
    }
    let mut text = format!("{} of {total} file(s) could not be done: {}", failed.len(), failed.iter().take(NAMED).cloned().collect::<Vec<_>>().join("; "));
    if failed.len() > NAMED {
        text.push_str(&format!("; and {} more", failed.len() - NAMED));
    }
    Some(text)
}

fn start_job(s: &mut Session, label: String, work: Vec<(ItemId, ReservedOutput, &'static Preset)>, on_done: OnDone, wait: bool) -> Result<u64> {
    let mut tasks = Vec::new();
    let mut total = 0;
    let items: Vec<ItemId> = work.iter().map(|w| w.0).collect();
    for (item, output, pr) in work {
        let (clip, _, name) = media_path(&s.project, item).ok_or_else(|| bad("media.createProxies", format!("item {} is not file media", item.0)))?;
        total += frame_count(&clip, None);
        tasks.push((item, clip, name, output, pr));
    }
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let job = crate::Job { id, label, progress: Default::default(), result: Default::default() };
    job.progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
    let outputs: Arc<Mutex<Vec<(ItemId, String)>>> = Arc::default();
    let (prog, res, outs) = (job.progress.clone(), job.result.clone(), outputs.clone());
    // Media jobs run one after another, in the order they were started (#1831); the browser has no
    // threads to wait on, and runs each job where it is started.
    #[cfg(not(target_arch = "wasm32"))]
    let ticket = {
        let ahead = crate::media_queue::MEDIA_JOBS.ahead();
        if ahead > 0 {
            *job.progress.status.lock().unwrap_or_else(|e| e.into_inner()) = format!("Waiting for {ahead} earlier job{}", if ahead == 1 { "" } else { "s" });
        }
        crate::media_queue::MEDIA_JOBS.ticket()
    };
    let (pool, project, services) = (s.media.clone(), s.project.clone(), s.services.clone());
    let run = move || {
        // a job cancelled while it waits raises the same flag the loop below checks
        #[cfg(not(target_arch = "wasm32"))]
        ticket.wait(&prog.cancel);
        let t0 = web_time::Instant::now();
        let mut bytes = 0;
        let mut cancelled = false;
        // files that could not be done, with why: one bad file does not stop the others
        let mut failed: Vec<String> = Vec::new();
        let n = tasks.len();
        for (k, (item, clip, name, mut output, pr)) in tasks.into_iter().enumerate() {
            if prog.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = format!("{name} ({} of {n})", k + 1);
            let out = output.path().to_string_lossy().into_owned();
            // its own copy of the file, opened here rather than on the main thread, so the
            // monitors keep their decoder and opening hundreds of files does not stop the app
            let Some(src) = pool.own_source(&project, item, &*services).or_else(|| pool.full_res_source(&project, item, &*services)) else {
                failed.push(format!("{name}: cannot be opened"));
                continue;
            };
            // a file that does not open, or frames that do not decode, render as the offline slate:
            // a proxy of that would be worse than none
            if let Some(o) = pool.offline_status(item) {
                failed.push(format!("{name}: {}", o.error));
                continue;
            }
            match transcode_with_file(&clip, &name, src, None, Dest { path: &out, file: output.file() }, pr, &prog) {
                Ok(r) => match pool.offline_status(item) {
                    Some(o) => failed.push(format!("{name}: {}", o.error)),
                    None => {
                        bytes += r.bytes;
                        output.preserve();
                        outs.lock().unwrap_or_else(|e| e.into_inner()).push((item, out));
                    }
                },
                Err(_) if prog.cancel.load(std::sync::atomic::Ordering::Relaxed) => {
                    cancelled = true;
                    break;
                }
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
        let err = if cancelled { Some("cancelled".to_string()) } else { failure_summary(&failed, n) };
        let secs = t0.elapsed().as_secs_f64();
        let frames = prog.done.load(std::sync::atomic::Ordering::Relaxed);
        let r = match err {
            Some(e) => {
                *prog.error.lock().unwrap_or_else(|x| x.into_inner()) = Some(e.clone());
                Err(e)
            }
            None => Ok(Report { path: String::new(), frames, seconds: secs, bytes, render_fps: frames as f64 / secs.max(1e-6), extra_files: Vec::new() }),
        };
        *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = match &r {
            Ok(_) => format!("Done in {secs:.1}s"),
            Err(e) => e.clone(),
        };
        prog.finished.store(true, std::sync::atomic::Ordering::Release);
        *res.lock().unwrap_or_else(|x| x.into_inner()) = Some(r);
    };
    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    s.media_jobs.push(PendingJob { job: id, on_done, items, outputs });
    if wait || cfg!(target_arch = "wasm32") {
        run();
        poll(s);
    } else {
        std::thread::Builder::new().name("filmcraft-proxies".into()).spawn(run).map_err(|e| EngineError::Other(e.to_string()))?;
    }
    Ok(id)
}

/// Apply the outputs of finished media jobs (attach proxies, switch to transcodes).
pub fn poll(s: &mut Session) {
    use std::sync::atomic::Ordering;
    let mut index = 0;
    while let Some(pj) = s.media_jobs.get(index) {
        let (id, on_done) = (pj.job, pj.on_done);
        let job = s.jobs.iter().find(|j| j.id == id);
        // read before the outputs are taken, so none written in between is left behind
        let finished = job.is_none_or(|j| j.progress.finished.load(Ordering::Acquire));
        let error = job.filter(|_| finished).and_then(|j| j.progress.error.lock().unwrap_or_else(|e| e.into_inner()).clone());
        // a proxy is attached as soon as it is made; replacing media waits for the whole job
        let outs =
            if finished || on_done == OnDone::AttachProxies { std::mem::take(&mut *pj.outputs.lock().unwrap_or_else(|e| e.into_inner())) } else { Vec::new() };
        if finished {
            s.media_jobs.remove(index);
        } else {
            index += 1;
        }
        if let Some(e) = error.filter(|e| e != "cancelled") {
            s.error_toast("job", e);
        }
        if outs.is_empty() {
            continue;
        }
        let r = match on_done {
            OnDone::AttachProxies => attach_made(s, id, &outs),
            OnDone::ReplaceMedia => replace_media(s, &outs),
            OnDone::Nothing => Ok(()),
        };
        if let Err(e) = r {
            s.error_toast("job", e.to_string());
        }
    }
}

/// Attach what a proxy job has made so far. The job's attachments share one undo step while nothing else is edited in
/// between; a proxy that fails the check is reported and the others are still attached.
fn attach_made(s: &mut Session, job: u64, pairs: &[(ItemId, String)]) -> Result<()> {
    let mut good = Vec::new();
    for (i, p) in pairs {
        match check_proxy(s, *i, p) {
            Ok(()) => good.push((*i, p.clone())),
            Err(e) => s.error_toast("proxy", e.to_string()),
        }
    }
    if good.is_empty() {
        return Ok(());
    }
    s.edit_merged("Attach Proxies", &format!("proxy-job-{job}"), |proj, _| {
        for (i, p) in &good {
            if let Some(m) = proj.item_mut(*i).and_then(|it| it.as_media_mut()) {
                m.proxy = Some(MediaRef::File { path: p.clone() });
            }
        }
        Ok(())
    })
}

/// Check a proxy file against its clip: duration within one frame, same frame rate.
fn check_proxy(s: &Session, item: ItemId, path: &str) -> Result<()> {
    let (clip, _, name) = media_path(&s.project, item).ok_or_else(|| bad("media.attachProxies", format!("item {} is not file media", item.0)))?;
    let src = s.media.open_file(path, &*s.services).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    let pi = src.info();
    let fd = clip.info.frame_rate().frame_duration();
    if (pi.duration - clip.info.duration).0.abs() > fd.0 {
        return Err(EngineError::Other(format!(
            "{}: the proxy is {:.3}s long but {name} is {:.3}s",
            Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            pi.duration.seconds(),
            clip.info.duration.seconds()
        )));
    }
    if let (Some(a), Some(b)) = (&pi.video, &clip.info.video)
        && a.frame_rate != b.frame_rate
    {
        return Err(EngineError::Other(format!("the proxy runs at {} fps but {name} at {} fps", a.frame_rate.label(), b.frame_rate.label())));
    }
    if pi.video.is_none() && clip.info.video.is_some() {
        return Err(EngineError::Other("the proxy has no video".into()));
    }
    Ok(())
}

/// Attach proxies (checked unless `force`). One undo step.
pub fn attach(s: &mut Session, pairs: &[(ItemId, String)], force: bool) -> Result<Value> {
    if !force {
        for (i, p) in pairs {
            check_proxy(s, *i, p)?;
        }
    }
    let pairs = pairs.to_vec();
    s.edit("Attach Proxies", |proj, _| {
        for (i, p) in &pairs {
            if let Some(m) = proj.item_mut(*i).and_then(|it| it.as_media_mut()) {
                m.proxy = Some(MediaRef::File { path: p.clone() });
            }
        }
        Ok(())
    })?;
    Ok(json!({"attached": pairs.iter().map(|(i, p)| json!({"item": i.0, "path": p})).collect::<Vec<_>>()}))
}

fn replace_media(s: &mut Session, outs: &[(ItemId, String)]) -> Result<()> {
    for (i, p) in outs {
        let q = json!({"item": i.0, "path": p, "force": true, "relinkOthers": false});
        crate::relink::relink(s, &q)?;
    }
    Ok(())
}

/// Where proxies of `media` go: the chosen folder, else `<media dir>/Proxies`.
pub fn proxy_dir(media: &str, dest: Option<&str>) -> PathBuf {
    match dest {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => Path::new(media).parent().unwrap_or(Path::new(".")).join("Proxies"),
    }
}

/// Where new proxies go when the caller names no folder: Project Settings ▸ Scratch Disks ▸ Captured and Generated,
/// else (`None`) next to the media. `nextToMedia` asks for the latter, as Auto Proxy does.
fn destination(s: &Session, p: &Value) -> Option<String> {
    let next_to_media = bool_p(p, "nextToMedia").unwrap_or(false);
    str_p(p, "destination").filter(|d| !d.is_empty()).map(str::to_string).or_else(|| {
        if next_to_media {
            return None;
        }
        crate::project_tools::trusted_scratch(s.project.settings.scratch.captured.as_deref(), s.path.as_deref(), &s.prefs.auto_save.scratch_folders)
            .map(|d| d.join("Proxies").to_string_lossy().into_owned())
    })
}

/// The clip name a proxy file was made from, if the file is named the way proxies are made here:
/// `<name>_Proxy.mp4` / `.mov`, or `<name>_Proxy 2.…` when that was taken.
fn proxied_name(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("mp4") && !ext.eq_ignore_ascii_case("mov") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let stem = match stem.rsplit_once(' ') {
        Some((head, n)) if n.parse::<u32>().is_ok() && head.ends_with("_Proxy") => head,
        _ => stem,
    };
    stem.strip_suffix("_Proxy").map(str::to_lowercase)
}

/// A path as it is compared: the same file written with other case or slashes is one file on Windows.
fn path_key(path: &str) -> String {
    if cfg!(windows) { path.replace('/', "\\").to_lowercase() } else { path.to_string() }
}

/// A media file's folder and name without extension: what its proxies are called after.
fn source_key(media: &str) -> (String, String) {
    let p = Path::new(media);
    let dir = p.parent().map(|d| path_key(&d.to_string_lossy())).unwrap_or_default();
    (dir, p.file_stem().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default())
}

/// The proxy files in `dir`, by the clip name they were made from.
fn proxy_files_in(dir: &Path) -> std::collections::HashMap<String, Vec<PathBuf>> {
    let mut found: std::collections::HashMap<String, Vec<PathBuf>> = Default::default();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten().take(100_000) {
        let path = entry.path();
        if let Some(name) = proxied_name(&path) {
            found.entry(name).or_default().push(path);
        }
    }
    found
}

/// A proxy of `item` that is already on disk and fits what would be made now: the same kind of file and picture size,
/// and the clip's length and frame rate. The newest, when there are several.
fn existing_proxy(s: &Session, item: ItemId, pr: &Preset, dest: Option<&str>) -> Option<String> {
    let (clip, path, _) = media_path(&s.project, item)?;
    let video = clip.info.video.as_ref()?;
    let file = s.media.follow(&path).ok()?;
    let key = source_key(&file);
    // two videos that differ only in their extension would share proxy names: neither takes one over
    // (a sound file of the same name has no proxies)
    let shared = s.project.items.iter().any(|(&id, it)| {
        id != item && it.as_media().is_some_and(|m| m.info.video.is_some() && matches!(&m.media, MediaRef::File { path: other } if source_key(other) == key))
    });
    if shared {
        return None;
    }
    let want = (video.width as f32 * pr.scale, video.height as f32 * pr.scale);
    let mut files = proxy_files_in(&proxy_dir(&file, dest)).remove(&key.1).unwrap_or_default();
    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(pr.extension)));
    files.sort_by_key(|f| std::cmp::Reverse(f.metadata().and_then(|m| m.modified()).ok()));
    files.into_iter().take(8).map(|f| f.to_string_lossy().into_owned()).find(|candidate| {
        let fits = s
            .media
            .open_file(candidate, &*s.services)
            .is_ok_and(|src| src.info().video.as_ref().is_some_and(|v| (v.width as f32 - want.0).abs() <= 4.0 && (v.height as f32 - want.1).abs() <= 4.0));
        fits && check_proxy(s, item, candidate).is_ok()
    })
}

/// What deleting the proxies of some clips would do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProxyRemoval {
    /// Clips with a proxy attached.
    pub items: Vec<ItemId>,
    /// The attached proxy files that can be deleted.
    pub files: Vec<PathBuf>,
    /// The size of `files`.
    pub bytes: u64,
    /// Proxy files left on disk under these clips' names but attached to nothing: replaced or detached ones, or ones
    /// another program made. Deleted only when asked for by name.
    pub unattached: Vec<PathBuf>,
    /// The size of `unattached`.
    pub unattached_bytes: u64,
    /// Attached files that stay on disk: not named like a proxy made here, or still used by another clip.
    pub kept: Vec<PathBuf>,
    /// Left out: a proxy job is encoding them now.
    pub encoding: usize,
}

/// The proxies of `items` (subclips count as the clip they were made from). Only files named like proxies are ever
/// listed for deletion, never a clip's own file: a project file is not trusted to name what gets deleted.
pub fn proxy_removal(s: &Session, items: &[ItemId]) -> ProxyRemoval {
    let busy = being_proxied(s);
    let mut out = ProxyRemoval::default();
    let mut chosen = std::collections::BTreeSet::new();
    for &id in items {
        let Some((media, m, _)) = s.project.resolve_media(id) else { continue };
        if !matches!(m.media, MediaRef::File { .. }) {
            continue;
        }
        if busy.contains(&media) {
            out.encoding += 1;
        } else {
            chosen.insert(media);
        }
    }
    // what the clips that are not chosen still need
    let mut originals = std::collections::HashSet::new();
    let mut their_proxies = std::collections::HashSet::new();
    let mut their_names = std::collections::HashSet::new();
    for (id, it) in s.project.items.iter() {
        let Some(m) = it.as_media() else { continue };
        if let MediaRef::File { path } = &m.media {
            originals.insert(path_key(path));
            // (a sound file of the same name, as recorded beside a take, has no proxies to claim)
            if !chosen.contains(id) && m.info.video.is_some() {
                their_names.insert(source_key(path));
            }
        }
        if !chosen.contains(id)
            && let Some(MediaRef::File { path }) = &m.proxy
        {
            their_proxies.insert(path_key(path));
        }
    }
    let deletable = |file: &Path| {
        let text = file.to_string_lossy();
        proxied_name(file).is_some()
            && !originals.contains(&path_key(&text))
            && !their_proxies.contains(&path_key(&text))
            && s.media.follow(&text).is_ok()
            && std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file())
    };
    let mut folders: std::collections::HashMap<PathBuf, std::collections::HashMap<String, Vec<PathBuf>>> = Default::default();
    let mut listed = std::collections::HashSet::new();
    let mut leftovers = Vec::new();
    for &id in &chosen {
        let Some(m) = s.project.item(id).and_then(|i| i.as_media()) else { continue };
        let MediaRef::File { path } = &m.media else { continue };
        let attached = match &m.proxy {
            Some(MediaRef::File { path }) => Some(PathBuf::from(path)),
            _ => None,
        };
        if m.proxy.is_some() {
            out.items.push(id);
        }
        if let Some(a) = &attached {
            if deletable(a) {
                if listed.insert(path_key(&a.to_string_lossy())) {
                    out.bytes = out.bytes.saturating_add(a.metadata().map_or(0, |m| m.len()));
                    out.files.push(a.clone());
                }
            } else if a.exists() {
                out.kept.push(a.clone());
            }
        }
        // others left on disk for this clip: replaced ones, or made and never attached
        let mut others = Vec::new();
        let key = source_key(path);
        if !their_names.contains(&key) {
            let next_to_media = proxy_dir(path, None);
            let beside_attached = attached.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            for dir in std::iter::once(next_to_media).chain(beside_attached) {
                let found = folders.entry(dir.clone()).or_insert_with(|| proxy_files_in(&dir));
                others.extend(found.get(&key.1).into_iter().flatten().filter(|f| deletable(f)).cloned());
            }
        }
        leftovers.extend(others);
    }
    // after every attached file is listed, so a file one clip uses is never counted as another's leftover
    for f in leftovers {
        if listed.insert(path_key(&f.to_string_lossy())) {
            out.unattached_bytes = out.unattached_bytes.saturating_add(f.metadata().map_or(0, |m| m.len()));
            out.unattached.push(f);
        }
    }
    out
}

/// Detach the proxies of `items` (one undo step) and delete the files asked for by `p`: `files` (default true) the
/// attached ones, `unattached` (default false) the others under the same names. Undo brings the links back but not
/// deleted files.
fn remove_proxies(s: &mut Session, items: &[ItemId], p: &Value) -> Result<Value> {
    let found = proxy_removal(s, items);
    let attached_files = if bool_p(p, "files").unwrap_or(true) { found.files.as_slice() } else { &[] };
    let other_files = if bool_p(p, "unattached").unwrap_or(false) { found.unattached.as_slice() } else { &[] };
    if found.items.is_empty() && other_files.is_empty() {
        let why = if found.encoding > 0 { "the proxies are still being made (cancel that job first)" } else { "there are no proxies to delete" };
        return Err(EngineError::Other(why.into()));
    }
    if !found.items.is_empty() {
        s.edit("Delete Proxies", |proj, _| {
            for i in &found.items {
                if let Some(m) = proj.item_mut(*i).and_then(|it| it.as_media_mut()) {
                    m.proxy = None;
                }
            }
            Ok(())
        })?;
    }
    // Auto Proxy would otherwise make them again at once
    if s.auto_proxy_tried.0 != s.document_epoch {
        s.auto_proxy_tried = (s.document_epoch, Default::default());
    }
    for &id in items {
        if let Some((media, _, _)) = s.project.resolve_media(id) {
            s.auto_proxy_tried.1.insert(media);
            // close the readers before the files go
            s.media.remove(media);
        }
    }
    let (mut deleted, mut bytes) = (0usize, 0u64);
    let mut failed = Vec::new();
    let mut folders = std::collections::BTreeSet::new();
    if !attached_files.is_empty() || !other_files.is_empty() {
        for file in attached_files.iter().chain(other_files) {
            let size = file.metadata().map_or(0, |m| m.len());
            match std::fs::remove_file(file) {
                Ok(()) => {
                    deleted += 1;
                    bytes = bytes.saturating_add(size);
                    folders.extend(file.parent().filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Proxies"))).map(Path::to_path_buf));
                }
                Err(e) => failed.push(format!("{}: {e}", file.display())),
            }
        }
        // only an empty folder is removed
        for dir in folders {
            let _ = std::fs::remove_dir(dir);
        }
    }
    if let Some(first) = failed.first() {
        s.error_toast("proxy", format!("{} proxy file(s) could not be deleted. {first}", failed.len()));
    }
    Ok(json!({"detached": found.items.len(), "deleted": deleted, "bytes": bytes, "kept": found.kept, "failed": failed, "encoding": found.encoding}))
}

/// `media.deleteProxies {items?, files?, unattached?}`.
fn delete_for_items(s: &mut Session, p: &Value) -> Result<Value> {
    let items = items_param(s, p);
    remove_proxies(s, &items, p)
}

/// `sequence.deleteProxies {sequence?, files?, unattached?}`: the proxies of the videos on one timeline. They belong to the clips,
/// so other timelines using the same clips lose them too.
fn delete_for_timeline(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sequence.deleteProxies";
    let seq = u64_p(p, "sequence").map(ItemId).or(s.state.active_sequence).ok_or_else(|| bad(CMD, "no timeline is open"))?;
    if s.project.sequence(seq).is_none() {
        return Err(bad(CMD, format!("item {} is not a sequence", seq.0)));
    }
    let items = timeline_media(s, seq);
    remove_proxies(s, &items, p)
}

/// `media.createProxies {items?, preset?, destination?, wait?}`.
pub fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let pr = preset(str_p(p, "preset").unwrap_or(DEFAULT_PROXY_PRESET)).ok_or_else(|| bad("media.createProxies", "unknown preset (see media.proxyPresets)"))?;
    let items = items_param(s, p);
    let dest = destination(s, p);
    let mut work = Vec::new();
    let mut taken = Vec::new();
    let mut skipped = Vec::new();
    for i in items {
        let Some((clip, path, name)) = media_path(&s.project, i) else {
            skipped.push(json!({"item": i.0, "reason": "not file media"}));
            continue;
        };
        if !matches!(clip.info.kind, MediaKind::Movie) || clip.info.video.is_none() {
            skipped.push(json!({"item": i.0, "reason": format!("{name} has no video to proxy")}));
            continue;
        }
        if clip.offline || s.media.offline_status(i).is_some() {
            skipped.push(json!({"item": i.0, "reason": format!("{name} is offline; link it first")}));
            continue;
        }
        let path = match s.media.follow(&path) {
            Ok(file) => file,
            Err(why) => {
                skipped.push(json!({"item": i.0, "reason": format!("{path} is not opened: {why}")}));
                continue;
            }
        };
        let stem = Path::new(&path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
        let output = reserve_unique_path(&proxy_dir(&path, dest.as_deref()), &stem, "_Proxy", pr.extension, &taken)?;
        let out = output.path().to_string_lossy().into_owned();
        taken.push(out.clone());
        work.push((i, output, pr));
    }
    if work.is_empty() {
        return Err(EngineError::Other(format!("nothing to proxy: {}", skipped.iter().filter_map(|v| v["reason"].as_str()).collect::<Vec<_>>().join("; "))));
    }
    let outputs: Vec<Value> = work.iter().map(|(i, o, _)| json!({"item": i.0, "path": o.path()})).collect();
    let n = work.len();
    let label = format!("Create Proxies ({n} clip{})", if n == 1 { "" } else { "s" });
    let attach = bool_p(p, "attach").unwrap_or(true);
    let job = start_job(s, label, work, if attach { OnDone::AttachProxies } else { OnDone::Nothing }, bool_p(p, "wait").unwrap_or(false))?;
    Ok(json!({"job": job, "preset": pr.id, "outputs": outputs, "skipped": skipped}))
}

/// The video files a timeline uses (Sequence ▸ Create Proxies): what is on its video tracks, nested sequences followed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TimelineVideos {
    /// Files with no proxy yet.
    pub without_proxy: Vec<ItemId>,
    /// Files that already have one attached.
    pub with_proxy: Vec<ItemId>,
    /// Left out: a proxy job is encoding them now.
    pub encoding: usize,
    /// Left out: offline.
    pub offline: usize,
    /// Left out: it has transparency (an overlay), which no proxy format here keeps.
    pub transparent: usize,
}

impl TimelineVideos {
    /// How many video files the timeline uses.
    pub fn total(&self) -> usize {
        self.without_proxy.len() + self.with_proxy.len() + self.encoding + self.offline + self.transparent
    }
}

/// Whether the picture is shown with transparency. A proxy (ProRes 422 or H.264) would drop it, and an overlay would
/// then cover what is under it.
fn shows_alpha(m: &MediaClip) -> bool {
    !m.interpret.ignore_alpha && m.info.video.as_ref().is_some_and(|v| v.has_alpha)
}

/// The media items a timeline's video uses (what is on its video tracks, nested sequences followed).
pub fn timeline_media(s: &Session, seq: ItemId) -> Vec<ItemId> {
    let mut media = std::collections::BTreeSet::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = vec![seq];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(q) = s.project.sequence(id) else { continue };
        for clip in q.video_tracks.iter().flat_map(|t| &t.items) {
            if s.project.sequence(clip.item).is_some() {
                stack.push(clip.item);
            } else if let Some((m, _, _)) = s.project.resolve_media(clip.item) {
                media.insert(m);
            }
        }
    }
    media.into_iter().collect()
}

/// Clips a proxy job is working on now.
fn being_proxied(s: &Session) -> std::collections::HashSet<ItemId> {
    s.media_jobs.iter().filter(|j| j.on_done == OnDone::AttachProxies).flat_map(|j| j.items.iter().copied()).collect()
}

/// The clip has a proxy attached and its file is there: a link to a file that was deleted is no proxy.
fn has_proxy_file(s: &Session, m: &MediaClip) -> bool {
    match &m.proxy {
        Some(MediaRef::File { path }) => cfg!(target_arch = "wasm32") || s.media.follow(path).is_ok_and(|f| Path::new(&f).is_file()),
        Some(MediaRef::Generator(_)) => true,
        None => false,
    }
}

pub fn timeline_videos(s: &Session, seq: ItemId) -> TimelineVideos {
    let busy = being_proxied(s);
    let mut found = TimelineVideos::default();
    for id in timeline_media(s, seq) {
        let Some(m) = s.project.item(id).and_then(|i| i.as_media()) else { continue };
        if !matches!(m.media, MediaRef::File { .. }) || m.info.kind != MediaKind::Movie || m.info.video.is_none() {
            continue;
        }
        if m.offline || s.media.offline_status(id).is_some() {
            found.offline += 1;
        } else if busy.contains(&id) {
            found.encoding += 1;
        } else if has_proxy_file(s, m) {
            found.with_proxy.push(id);
        } else if shows_alpha(m) {
            found.transparent += 1;
        } else {
            found.without_proxy.push(id);
        }
    }
    found
}

/// `sequence.createProxies {sequence?, preset?, destination?, replace?, wait?}`: proxies of the videos on one timeline.
/// Files that already have a proxy are left alone unless `replace` is true (the old proxy file stays on disk), and a
/// fitting proxy file found on disk is attached instead of encoding the clip again.
pub fn create_for_timeline(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sequence.createProxies";
    let seq = u64_p(p, "sequence").map(ItemId).or(s.state.active_sequence).ok_or_else(|| bad(CMD, "no timeline is open"))?;
    if s.project.sequence(seq).is_none() {
        return Err(bad(CMD, format!("item {} is not a sequence", seq.0)));
    }
    let pr = match str_p(p, "preset") {
        Some(id) => preset(id).filter(|pr| pr.proxy).ok_or_else(|| bad(CMD, "unknown preset (see media.proxyPresets)"))?,
        None => auto_preset(&s.prefs.media),
    };
    let videos = timeline_videos(s, seq);
    if videos.total() == 0 {
        return Err(EngineError::Other("there are no video files on this timeline".into()));
    }
    let replace = bool_p(p, "replace").unwrap_or(false);
    let mut items: Vec<u64> = videos.without_proxy.iter().map(|i| i.0).collect();
    if replace {
        items.extend(videos.with_proxy.iter().map(|i| i.0));
    }
    let kept = if replace { 0 } else { videos.with_proxy.len() };
    let mut out = json!({"job": null, "preset": pr.id, "outputs": [], "reused": 0, "keptExisting": kept, "encoding": videos.encoding, "offline": videos.offline, "transparent": videos.transparent});
    if items.is_empty() {
        return Ok(out);
    }
    // a clip whose proxy file is already on disk (made before, never attached or since detached) is not encoded again
    if !replace {
        let dest = destination(s, p);
        let reuse: Vec<(ItemId, String)> = items.iter().filter_map(|&i| Some((ItemId(i), existing_proxy(s, ItemId(i), pr, dest.as_deref())?))).collect();
        if !reuse.is_empty() {
            attach(s, &reuse, false)?;
            items.retain(|i| !reuse.iter().any(|(r, _)| r.0 == *i));
            out["reused"] = json!(reuse.len());
        }
    }
    if !items.is_empty() {
        let made = create(s, &json!({"items": items, "preset": pr.id, "destination": str_p(p, "destination"), "wait": bool_p(p, "wait").unwrap_or(false)}))?;
        out["job"] = made["job"].clone();
        out["outputs"] = made["outputs"].clone();
    }
    // so monitors and playback read the proxies as they appear, as Auto Proxy does
    if !s.prefs.media.enable_proxies {
        let mut next = s.prefs.clone();
        next.media.enable_proxies = true;
        s.set_prefs(next).map_err(|e| EngineError::Other(format!("saving preferences: {e}")))?;
    }
    Ok(out)
}

/// Auto Proxy: a proxy for every video file of the project that has none, made in the background one
/// batch at a time (new batches wait for the running proxy job). Called every frame through
/// [`Session::poll_persistence`], so files imported later and projects opened later are covered;
/// returns the batch's job id. Each item is tried once per switching-on (`auto_proxy_tried`), so a
/// file that cannot be proxied does not retry every frame.
///
/// A proxy that an earlier session already made (`Proxies/<name>_Proxy.<ext>`, valid for the clip) is
/// attached instead of encoded again.
pub fn auto_sweep(s: &mut Session) -> Option<u64> {
    if !s.prefs.media.auto_proxy || !s.media_jobs.is_empty() {
        return None;
    }
    let pr = auto_preset(&s.prefs.media);
    if s.auto_proxy_tried.0 != s.document_epoch {
        s.auto_proxy_tried = (s.document_epoch, Default::default());
    }
    let mut found: Vec<(ItemId, String)> = Vec::new();
    for (&id, item) in &s.project.items {
        if s.auto_proxy_tried.1.contains(&id) {
            continue;
        }
        let Some(m) = item.as_media() else { continue };
        let MediaRef::File { path } = &m.media else { continue };
        if m.proxy.is_some() || m.info.kind != MediaKind::Movie || m.info.video.is_none() || m.offline || s.media.offline_status(id).is_some() || shows_alpha(m)
        {
            continue;
        }
        // proxies are not proxied
        let p = Path::new(path);
        let in_proxies = p.parent().and_then(Path::file_name).is_some_and(|d| d.eq_ignore_ascii_case("Proxies"));
        let proxy_name = p.file_stem().is_some_and(|n| n.to_string_lossy().ends_with("_Proxy"));
        if in_proxies && proxy_name {
            continue;
        }
        found.push((id, path.clone()));
    }
    if found.is_empty() {
        return None;
    }
    found.sort_by_key(|f| f.0);
    let mut make = Vec::new();
    let mut reuse = Vec::new();
    for (id, path) in found {
        s.auto_proxy_tried.1.insert(id);
        let Ok(file) = s.media.follow(&path) else { continue };
        let stem = Path::new(&file).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let existing = proxy_dir(&file, None).join(format!("{stem}_Proxy.{}", pr.extension));
        let existing = existing.to_string_lossy().into_owned();
        if Path::new(&existing).is_file() && check_proxy(s, id, &existing).is_ok() {
            reuse.push((id, existing));
        } else {
            make.push(id.0);
        }
    }
    if !reuse.is_empty()
        && let Err(e) = attach(s, &reuse, false)
    {
        s.error_toast("proxy", e.to_string());
    }
    if make.is_empty() {
        return None;
    }
    let p = json!({"items": make, "preset": pr.id, "nextToMedia": true});
    match create(s, &p) {
        Ok(v) => v["job"].as_u64(),
        Err(e) => {
            s.error_toast("proxy", format!("Auto Proxy: {e}"));
            None
        }
    }
}

/// Copy to a new file, numbering collisions without replacing another take. Open the input
/// first and create the output exclusively, so a failed read or a competing copy cannot replace
/// an existing destination. Relink only after the copy's identity has been checked.
fn copy_for_ingest(s: &mut Session, item: ItemId, path: &str, dir: &Path) -> Result<String> {
    let source = Path::new(path);
    let name = source.file_name().ok_or_else(|| bad("ingest", "source has no file name"))?;
    let mut input = std::fs::File::open(source).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    std::fs::create_dir_all(dir).map_err(|e| EngineError::Other(format!("{}: {e}", dir.display())))?;
    let mut number = 1u64;
    let (out, mut output) = loop {
        let mut next = if number == 1 { name.to_os_string() } else { source.file_stem().unwrap_or(name).to_os_string() };
        if number != 1 {
            next.push(format!(" {number}"));
            if let Some(extension) = source.extension() {
                next.push(".");
                next.push(extension);
            }
        }
        let out = dir.join(next);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&out) {
            Ok(output) => break (out, output),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                number = number.checked_add(1).ok_or_else(|| bad("ingest", "no unused destination name"))?;
            }
            Err(e) => return Err(EngineError::Other(format!("{}: {e}", out.display()))),
        }
    };
    let copied = std::io::copy(&mut input, &mut output).and_then(|_| output.set_permissions(input.metadata()?.permissions()));
    drop(output);
    let out_s = out.to_string_lossy().into_owned();
    let linked = copied.map_err(|e| EngineError::Other(format!("copying {path}: {e}"))).and_then(|_| {
        let a = crate::relink::identity_of(&*s.services, path).map_err(|e| EngineError::Other(e.to_string()))?;
        let b = crate::relink::identity_of(&*s.services, &out_s).map_err(|e| EngineError::Other(e.to_string()))?;
        if a != b {
            return Err(EngineError::Other(format!("the copy of {} doesn't match the original", name.to_string_lossy())));
        }
        // The generated suffix may change the name; every other relink check still applies.
        crate::relink::relink(s, &json!({"item": item.0, "path": out_s, "relinkOthers": false, "match": {"fileName": false}}))?;
        Ok(())
    });
    if let Err(error) = linked {
        // Only this operation's exclusively created file can be removed on failure.
        if let Err(cleanup) = std::fs::remove_file(&out) {
            return Err(EngineError::Other(format!("{error}; removing incomplete copy {}: {cleanup}", out.display())));
        }
        return Err(error);
    }
    Ok(out_s)
}

/// Ingest freshly imported items per the project's ingest settings.
pub fn ingest(s: &mut Session, items: &[ItemId]) -> Result<Value> {
    let ing = s.project.settings.ingest.clone();
    if !ing.enabled || items.is_empty() {
        return Ok(Value::Null);
    }
    // Ingest settings travel in a project file. A destination only becomes active after this
    // machine has chosen it, or when it is safely inside the project folder.
    let destination = ing
        .destination
        .as_deref()
        .filter(|d| !d.is_empty())
        .and_then(|d| crate::project_tools::trusted_scratch(Some(d), s.path.as_deref(), &s.prefs.auto_save.scratch_folders));
    if ing.destination.as_deref().is_some_and(|d| !d.is_empty()) && destination.is_none() {
        s.toast("Ingest: ignoring an untrusted project destination; choose it locally in Ingest Settings to enable copying.");
        return Ok(json!({"skipped": "untrusted ingest destination"}));
    }
    let mut copied = Vec::new();
    let copy = matches!(ing.action, IngestAction::Copy | IngestAction::CopyAndCreateProxies);
    if copy {
        for &i in items {
            let Some((_, path, _)) = media_path(&s.project, i) else { continue };
            let dir = match &destination {
                Some(d) => d.clone(),
                _ => Path::new(&path).parent().unwrap_or(Path::new(".")).join("Ingested Media"),
            };
            if Path::new(&path).file_name().is_some_and(|name| Path::new(&path) == dir.join(name)) {
                continue;
            }
            let out_s = copy_for_ingest(s, i, &path, &dir)?;
            copied.push(json!({"item": i.0, "path": out_s}));
        }
    }
    let mut job = Value::Null;
    match ing.action {
        IngestAction::CreateProxies | IngestAction::CopyAndCreateProxies => {
            let p = json!({"items": items.iter().map(|i| i.0).collect::<Vec<_>>(), "preset": if ing.preset.is_empty() { DEFAULT_PROXY_PRESET } else { ing.preset.as_str() }, "destination": destination.as_ref().map(|d| d.to_string_lossy().into_owned())});
            if items.iter().any(|i| s.project.item(*i).and_then(|x| x.as_media()).is_some_and(|m| m.info.video.is_some() && m.info.kind == MediaKind::Movie)) {
                job = create(s, &p)?;
            }
        }
        IngestAction::Transcode => {
            let pr =
                preset(if ing.preset.is_empty() { DEFAULT_TRANSCODE_PRESET } else { ing.preset.as_str() }).ok_or_else(|| bad("ingest", "unknown preset"))?;
            let mut work = Vec::new();
            let mut taken = Vec::new();
            for &i in items {
                let Some((clip, path, name)) = media_path(&s.project, i) else { continue };
                if clip.info.video.is_none() {
                    continue;
                }
                let dir = match &destination {
                    Some(d) => d.clone(),
                    _ => Path::new(&path).parent().unwrap_or(Path::new(".")).join("Ingested Media"),
                };
                let stem = Path::new(&path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
                let output = reserve_unique_path(&dir, &stem, "", pr.extension, &taken)?;
                let out = output.path().to_string_lossy().into_owned();
                taken.push(out.clone());
                work.push((i, output, pr));
            }
            if !work.is_empty() {
                let id = start_job(s, format!("Ingest: transcode {} clip(s)", work.len()), work, OnDone::ReplaceMedia, false)?;
                job = json!({"job": id});
            }
        }
        IngestAction::Copy => {}
    }
    Ok(json!({"copied": copied, "job": job}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "media.createProxies",
            label: "Create Proxies…",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"items":[id]?,"preset":"prores_proxy_quarter|prores_proxy_half|prores_lt_half|h264_quarter|h264_half","destination":str?,"attach":bool=true,"wait":bool=false}"#,
            enabled: has_file_media,
            run: create,
            journal: true,
        },
        CommandSpec {
            id: "sequence.createProxies",
            label: "Create Proxies for Timeline…",
            menu: &["Sequence"],
            shortcut: None,
            params: r#"{"sequence":id?,"preset":str?,"destination":str?,"replace":bool=false,"wait":bool=false}"#,
            enabled: has_file_media,
            run: create_for_timeline,
            journal: true,
        },
        CommandSpec {
            id: "media.attachProxies",
            label: "Attach Proxies…",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"item":id,"path":str}|{"items":[id],"paths":[str]},"force":bool=false"#,
            enabled: has_file_media,
            run: |s, p| {
                let pairs: Vec<(ItemId, String)> = match (p.get("items").and_then(Value::as_array), p.get("paths").and_then(Value::as_array)) {
                    (Some(i), Some(ps)) => i.iter().zip(ps).filter_map(|(i, p)| Some((ItemId(i.as_u64()?), p.as_str()?.to_string()))).collect(),
                    _ => vec![(
                        u64_p(p, "item").map(ItemId).ok_or_else(|| bad("media.attachProxies", "need `item`"))?,
                        str_p(p, "path").ok_or_else(|| bad("media.attachProxies", "need `path`"))?.to_string(),
                    )],
                };
                attach(s, &pairs, bool_p(p, "force").unwrap_or(false))
            },
            journal: true,
        },
        CommandSpec {
            id: "media.detachProxies",
            label: "Detach Proxies",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"items":[id]?}"#,
            enabled: has_file_media,
            run: |s, p| {
                let items = items_param(s, p);
                let n = s.edit("Detach Proxies", |proj, _| {
                    let mut n = 0;
                    for i in &items {
                        if let Some(m) = proj.item_mut(*i).and_then(|it| it.as_media_mut())
                            && m.proxy.take().is_some()
                        {
                            n += 1;
                        }
                    }
                    Ok(n)
                })?;
                Ok(json!({"detached": n}))
            },
            journal: true,
        },
        CommandSpec {
            id: "media.deleteProxies",
            label: "Delete Proxies…",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"items":[id]?,"files":bool=true,"unattached":bool=false}"#,
            enabled: has_file_media,
            run: delete_for_items,
            journal: true,
        },
        CommandSpec {
            id: "sequence.deleteProxies",
            label: "Delete Proxies for Timeline…",
            menu: &["Sequence"],
            shortcut: None,
            params: r#"{"sequence":id?,"files":bool=true,"unattached":bool=false}"#,
            enabled: has_file_media,
            run: delete_for_timeline,
            journal: true,
        },
        CommandSpec {
            id: "media.reconnectFullRes",
            label: "Reconnect Full Resolution Media…",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"item":id,"path":str}"#,
            enabled: has_file_media,
            run: |s, p| {
                let item = u64_p(p, "item").map(ItemId).ok_or_else(|| bad("media.reconnectFullRes", "need `item`"))?;
                if s.project.item(item).and_then(|i| i.as_media()).is_none_or(|m| m.proxy.is_none()) {
                    return Err(EngineError::Other("the clip has no proxy attached".into()));
                }
                let mut q = p.clone();
                q["match"] = json!({"fileName": false, "extension": false});
                q["relinkOthers"] = json!(false);
                crate::relink::relink(s, &q)
            },
            journal: true,
        },
        CommandSpec {
            id: "media.toggleProxies",
            label: "Toggle Proxies",
            menu: &["View"],
            shortcut: None,
            params: r#"{"enabled":bool?}"#,
            enabled: always,
            run: |s, p| {
                let on = bool_p(p, "enabled").unwrap_or(!s.prefs.media.enable_proxies);
                let mut next = s.prefs.clone();
                next.media.enable_proxies = on;
                s.set_prefs(next).map_err(|e| EngineError::Other(format!("saving preferences: {e}")))?;
                let attached = s.project.items.values().filter(|i| i.as_media().is_some_and(|m| m.proxy.is_some())).count();
                Ok(json!({"enabled": on, "clipsWithProxies": attached}))
            },
            journal: false,
        },
        CommandSpec {
            id: "media.autoProxy",
            label: "Auto Proxy",
            menu: &["Clip", "Proxy"],
            shortcut: None,
            params: r#"{"enabled":bool?}"#,
            enabled: always,
            run: |s, p| {
                let on = bool_p(p, "enabled").unwrap_or(!s.prefs.media.auto_proxy);
                let mut next = s.prefs.clone();
                next.media.auto_proxy = on;
                if on {
                    // so monitors and playback read the proxies as they appear
                    next.media.enable_proxies = true;
                    s.auto_proxy_tried.1.clear();
                }
                s.set_prefs(next).map_err(|e| EngineError::Other(format!("saving preferences: {e}")))?;
                let job = if on { auto_sweep(s) } else { None };
                let preset = auto_preset(&s.prefs.media).id;
                Ok(json!({"enabled": on, "preset": preset, "job": job}))
            },
            journal: false,
        },
        CommandSpec {
            id: "media.proxyPresets",
            label: "Proxy Presets",
            menu: &[],
            shortcut: None,
            params: "{}",
            enabled: always,
            run: |_, _| Ok(serde_json::to_value(PRESETS).unwrap_or_default()),
            journal: false,
        },
        CommandSpec {
            id: "project.ingestSettings",
            label: "Ingest Settings…",
            menu: &[],
            shortcut: None,
            params: r#"{"enabled":bool?,"action":"copy|transcode|createProxies|copyAndCreateProxies"?,"destination":str?,"preset":str?}"#,
            enabled: always,
            run: |s, p| {
                let mut ing = s.project.settings.ingest.clone();
                if let Some(b) = bool_p(p, "enabled") {
                    ing.enabled = b;
                }
                if let Some(a) = p.get("action") {
                    ing.action = serde_json::from_value(a.clone()).map_err(|e| bad("project.ingestSettings", e.to_string()))?;
                }
                if let Some(d) = p.get("destination") {
                    ing.destination = d.as_str().filter(|d| !d.is_empty()).map(str::to_string);
                    if let Some(d) = ing.destination.as_ref() {
                        crate::project_tools::remember_scratch_folders(s, std::slice::from_ref(d));
                    }
                }
                if let Some(pr) = str_p(p, "preset") {
                    if !pr.is_empty() && preset(pr).is_none() {
                        return Err(bad("project.ingestSettings", format!("unknown preset `{pr}`")));
                    }
                    ing.preset = pr.to_string();
                }
                if ing != s.project.settings.ingest {
                    let v = ing.clone();
                    s.edit("Ingest Settings", |proj, _| {
                        proj.settings.ingest = v;
                        Ok(())
                    })?;
                }
                Ok(serde_json::to_value(&s.project.settings.ingest).unwrap_or_default())
            },
            journal: true,
        },
    ]
}

fn has_file_media(s: &Session) -> std::result::Result<(), String> {
    if s.project.items.values().any(|i| i.as_media().is_some_and(|m| matches!(m.media, MediaRef::File { .. }))) {
        Ok(())
    } else {
        Err("the project has no file-based media".into())
    }
}
