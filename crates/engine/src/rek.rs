//! REK Video Clipper commands (`rek.*`): self-contained project folders, YouTube download with
//! captions as a transcript, and (later) the local AI section finder.
//!
//! The network and tool work lives in the `rek-clipper` crate; these commands only touch the
//! project. The editor's background worker downloads off-thread and then calls
//! `rek.youtube.addDownloaded`; agents can call the blocking `rek.youtube.download`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use rek_clipper::{paths, projectfs, ytdlp};

use filmcraft_project::ItemId;
use filmcraft_time::Tick;

use crate::commands::{CommandSpec, always, bad, f64_p, str_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, run: Run, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled: always, run, journal }
}

fn other(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

/// The REK project folder of the open project (the folder above "Project Files"), if it is one.
pub fn project_root(s: &Session) -> Option<PathBuf> {
    s.path.as_deref().and_then(|p| projectfs::root_of(Path::new(p)))
}

fn need_root(s: &Session, cmd: &str) -> Result<PathBuf> {
    project_root(s).ok_or_else(|| bad(cmd, "Open or create a REK project first (File > New > REK Project...): downloads go into its Master Videos folder."))
}

// ------------------------------------------------------------------ project folders

fn project_new(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_p(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad("rek.project.new", "need `name`"))?.to_string();
    let parent = str_p(p, "parent").ok_or_else(|| bad("rek.project.new", "need `parent` (the folder the project folder goes in)"))?;
    // folders that are already there (made first for the project) are used as they are; only the missing ones are made
    let projectfs::Created { root, file, existing } = projectfs::create_project_folders(Path::new(parent), &name).map_err(other)?;
    s.execute("file.newProject", json!({ "name": name }))?;
    s.execute("file.saveAs", json!({ "path": file.to_string_lossy() }))?;
    Ok(json!({
        "root": root.to_string_lossy(),
        "file": file.to_string_lossy(),
        "masterVideos": projectfs::master_dir(&root).to_string_lossy(),
        "finishedVideos": projectfs::finished_dir(&root).to_string_lossy(),
        "existing": existing,
    }))
}

fn project_info(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(match project_root(s) {
        Some(r) => {
            json!({ "root": r.to_string_lossy(), "masterVideos": projectfs::master_dir(&r).to_string_lossy(), "finishedVideos": projectfs::finished_dir(&r).to_string_lossy() })
        }
        None => Value::Null,
    })
}

/// After a project opens: when its media files are missing (the project folder was moved to another
/// drive), search the project folder for them by name and re-link. Returns how many were re-linked.
pub fn relink_in_project_folder(s: &mut Session) -> usize {
    let Some(root) = project_root(s) else { return 0 };
    if s.offline.missing.is_empty() {
        return 0;
    }
    let before = s.offline.missing.len();
    match crate::relink::auto_relink(s, &json!({ "folder": root.to_string_lossy() })) {
        Ok(_) => before.saturating_sub(s.offline.missing.len()),
        Err(e) => {
            log::warn!("relinking media inside the project folder failed: {e}");
            0
        }
    }
}

// ------------------------------------------------------------------ YouTube

fn youtube_analyze(_: &mut Session, p: &Value) -> Result<Value> {
    let url = str_p(p, "url").ok_or_else(|| bad("rek.youtube.analyze", "need `url`"))?;
    let exe = paths::ytdlp().ok_or_else(|| other("The downloader (yt-dlp) is missing from this installation."))?;
    let info = ytdlp::analyze(&exe, url).map_err(other)?;
    serde_json::to_value(info).map_err(other)
}

/// Import a downloaded file and attach its transcript (`transcript` is the `transcript.set` JSON).
fn add_downloaded(s: &mut Session, p: &Value) -> Result<Value> {
    let file = str_p(p, "file").ok_or_else(|| bad("rek.youtube.addDownloaded", "need `file`"))?.to_string();
    let r = s.execute("file.import", json!({ "paths": [file] }))?;
    let item = r
        .get("items")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_u64)
        .ok_or_else(|| other(format!("the video could not be imported: {}", r.get("errors").map(|e| e.to_string()).unwrap_or_default())))?;
    let mut words = 0usize;
    if let Some(t) = p.get("transcript").filter(|t| !t.is_null()) {
        let r = s.execute("transcript.set", json!({ "item": item, "transcript": t }))?;
        words = r.get("words").and_then(Value::as_u64).unwrap_or(0) as usize;
    }
    Ok(json!({ "item": item, "words": words }))
}

/// Blocking: download the video (original MP4) and captions, then add both to the project.
fn youtube_download(s: &mut Session, p: &Value) -> Result<Value> {
    let url = str_p(p, "url").ok_or_else(|| bad("rek.youtube.download", "need `url`"))?.to_string();
    let lang = str_p(p, "lang").unwrap_or("en").to_string();
    let root = need_root(s, "rek.youtube.download")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let d = rek_clipper::job::fetch(&url, &lang, &projectfs::master_dir(&root), &rek_clipper::options::DownloadOptions::load(), &cancel, &mut |_, _| {})
        .map_err(other)?;
    let t = d.transcript.as_ref().map(|t| t.to_engine_json());
    let added = add_downloaded(s, &json!({ "file": d.file.to_string_lossy(), "transcript": t }))?;
    Ok(json!({ "item": added["item"], "words": added["words"], "file": d.file.to_string_lossy(), "title": d.info.title, "transcriptNote": d.transcript_note }))
}

// ------------------------------------------------------------------ transcript -> timeline

/// Send a passage of the Source clip's transcript to the timeline: words `from`..=`to` (indices
/// into the clip transcript) become the Source In/Out marks (a little padding either side, snapped
/// to frames) and the range is placed. `mode`: `append` (end of the timeline, default),
/// `insert` / `overwrite` (at the playhead) or `marks` (only set In/Out).
fn transcript_send(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "rek.transcript.send";
    let item = u64_p(p, "item").map(ItemId).or(s.state.source_item).ok_or_else(|| bad(CMD, "open a video in the Source monitor first"))?;
    let (root, media_dur, rate) = {
        let (root, m, _) = s.project.resolve_media(item).ok_or_else(|| bad(CMD, "that item is not a video or audio clip"))?;
        (root, m.info.duration, m.frame_rate())
    };
    let tr = s.project.transcripts.get(&root).cloned().ok_or_else(|| bad(CMD, "this video has no transcript"))?;
    let from = u64_p(p, "from").ok_or_else(|| bad(CMD, "need `from` (a word index)"))? as usize;
    let to = u64_p(p, "to").map(|v| v as usize).unwrap_or(from);
    let (lo, hi) = (from.min(to), from.max(to));
    let (first, last) = match (tr.words.get(lo), tr.words.get(hi)) {
        (Some(a), Some(b)) => (a.start, b.end),
        _ => return Err(bad(CMD, "that selection is outside the transcript")),
    };
    let pad_before = f64_p(p, "padBefore").unwrap_or(0.10).clamp(0.0, 10.0);
    let pad_after = f64_p(p, "padAfter").unwrap_or(0.25).clamp(0.0, 10.0);
    let frame = rate.frame_duration();
    // In rounds down to a frame, Out rounds up, and the clip is at least one frame long.
    let a_raw = (first - Tick::from_seconds_f64(pad_before)).max(Tick::ZERO);
    let a = rate.tick_of(rate.frame_at(a_raw));
    let b_raw = (last + Tick::from_seconds_f64(pad_after)).min(if media_dur.0 > 0 { media_dur } else { Tick::MAX });
    let mut b = rate.tick_of(rate.frame_at(b_raw));
    if b < b_raw {
        b += frame;
    }
    if media_dur.0 > 0 {
        b = b.min(media_dur);
    }
    if b < a + frame {
        b = a + frame;
    }
    s.execute("project.setMarks", json!({ "item": item.0, "in": a.0, "out": (b - frame).0 }))?;
    let mode = str_p(p, "mode").unwrap_or("append");
    let range = json!({ "in": a.seconds(), "out": b.seconds(), "words": hi - lo + 1 });
    if mode == "marks" {
        return Ok(json!({ "range": range }));
    }
    if s.active_sequence().is_none() {
        // the first clip creates the sequence (sized like the video) and is placed by its marks
        let r = s.execute("file.newSequenceFromClip", json!({ "items": [item.0] }))?;
        return Ok(json!({ "range": range, "sequence": r.get("sequence"), "clips": r.get("clips") }));
    }
    let at = match mode {
        "insert" | "overwrite" => s.playhead(),
        _ => s.active_sequence().map(|q| q.duration()).unwrap_or(Tick::ZERO),
    };
    let r = s.execute("timeline.place", json!({ "item": item.0, "time": at.0, "sourceIn": a.0, "duration": (b - a).0, "insert": mode == "insert" }))?;
    Ok(json!({ "range": range, "placed": r }))
}

// ------------------------------------------------------------------ scrub proxies

/// Run ffmpeg once for a scrub proxy: a small H.264 with a keyframe every 4 frames (so a scrub
/// decodes at most three frames) at the source's frame rate, the sound as AAC. Progress goes to
/// `prog.done` (frames, on top of `base`).
/// The H.264 encoders to try for a scrub proxy, in order: a graphics card's hardware encoder first (the card chosen
/// for rendering, else NVENC then AMF), then the software one. On 12 s of 4K ProRes the software encoder took 33 s
/// and either hardware encoder about 7 s.
fn proxy_encoders() -> Vec<&'static str> {
    let card = rek_clipper::gpu::load_video_adapter().unwrap_or_default().to_lowercase();
    let amd_first = card.contains("amd") || card.contains("radeon");
    if amd_first { vec!["h264_amf", "h264_nvenc", "libx264"] } else { vec!["h264_nvenc", "h264_amf", "libx264"] }
}

/// The ffmpeg arguments that make the short-GOP, no-B-frame stream a scrub proxy needs, for `encoder`.
fn proxy_encoder_args(encoder: &str) -> Vec<&'static str> {
    match encoder {
        "h264_nvenc" => vec!["-c:v", "h264_nvenc", "-preset", "p1", "-tune", "ll", "-rc", "vbr", "-cq", "27", "-g", "4", "-bf", "0", "-pix_fmt", "yuv420p"],
        "h264_amf" => vec![
            "-c:v",
            "h264_amf",
            "-usage",
            "ultralowlatency",
            "-quality",
            "speed",
            "-rc",
            "cqp",
            "-qp_i",
            "27",
            "-qp_p",
            "27",
            "-g",
            "4",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ],
        _ => vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "27", "-g", "4", "-bf", "0", "-tune", "fastdecode", "-pix_fmt", "yuv420p"],
    }
}

/// Make the proxy with the first encoder that works (a card without the encoder, or a driver that refuses it,
/// falls through to the next); only a cancel or the last encoder's failure is an error.
fn run_ffmpeg_proxy(ffmpeg: &Path, input: &str, output: &str, base: u64, prog: &filmcraft_export::Progress) -> std::result::Result<(), String> {
    let encoders = proxy_encoders();
    let mut last = String::from("no encoder");
    for (i, enc) in encoders.iter().enumerate() {
        match run_ffmpeg_proxy_with(ffmpeg, input, output, base, prog, enc) {
            Ok(()) => return Ok(()),
            Err(e) if e == "cancelled" => return Err(e),
            Err(e) => {
                log::warn!("proxy encoder {enc} failed ({e}){}", if i + 1 < encoders.len() { ", trying the next" } else { "" });
                let _ = std::fs::remove_file(output);
                prog.done.store(base, std::sync::atomic::Ordering::Relaxed);
                last = e;
            }
        }
    }
    Err(last)
}

fn run_ffmpeg_proxy_with(
    ffmpeg: &Path,
    input: &str,
    output: &str,
    base: u64,
    prog: &filmcraft_export::Progress,
    encoder: &str,
) -> std::result::Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};
    use std::sync::atomic::Ordering;
    let mut c = Command::new(ffmpeg);
    c.args(["-y", "-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:1", "-i", input, "-map", "0:v:0", "-map", "0:a:0?"])
        .args(["-vf", "scale=w='if(gt(iw,ih),min(960,iw),-2)':h='if(gt(iw,ih),-2,min(960,ih))'"])
        .args(["-fps_mode", "passthrough"])
        .args(proxy_encoder_args(encoder))
        .args(["-c:a", "aac", "-b:a", "128k", "-f", "mp4", output])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut child = c.spawn().map_err(|e| format!("could not start ffmpeg: {e}"))?;
    let mut err = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(std::result::Result::ok) {
            if prog.cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("cancelled".into());
            }
            if let Some(n) = line.strip_prefix("frame=").and_then(|v| v.trim().parse::<u64>().ok()) {
                prog.done.store(base + n, Ordering::Relaxed);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let stderr = err_thread.join().unwrap_or_default();
    if status.success() { Ok(()) } else { Err(format!("ffmpeg failed: {}", stderr.lines().last().unwrap_or("unknown error"))) }
}

/// `rek.proxy.make {items?, minWidth?, force?, wait?}`: a fast scrub proxy for each video clip
/// without one (next to the media, in `Proxies`), attached when it is done, and proxies turned on.
/// Scrubbing a 4K 60 fps long-GOP file decodes a whole GOP per frame; the proxy makes it real time.
/// Export always uses the full-resolution media.
fn proxy_make(s: &mut Session, p: &Value) -> Result<Value> {
    use crate::proxies::{OnDone, PendingJob, frame_count, items_param, media_path, proxy_dir, unique_path};
    use std::sync::atomic::Ordering;
    const CMD: &str = "rek.proxy.make";
    let ffmpeg = paths::ffmpeg().ok_or_else(|| bad(CMD, "ffmpeg is missing from this installation"))?;
    let min_width = u64_p(p, "minWidth").unwrap_or(0) as u32;
    let force = p.get("force").and_then(Value::as_bool).unwrap_or(false);
    let wait = p.get("wait").and_then(Value::as_bool).unwrap_or(false);
    let mut work: Vec<(ItemId, String, String, String, u64)> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for item in items_param(s, p) {
        let Some((clip, path, name)) = media_path(&s.project, item) else { continue };
        let Some(v) = clip.info.video.as_ref() else {
            skipped.push(json!({"item": item.0, "reason": "no video"}));
            continue;
        };
        if v.width.max(v.height) <= min_width {
            skipped.push(json!({"item": item.0, "reason": "small enough to scrub as it is"}));
            continue;
        }
        if clip.proxy.is_some() && !force {
            skipped.push(json!({"item": item.0, "reason": "already has a proxy"}));
            continue;
        }
        let Ok(file) = s.media.follow(&path) else {
            skipped.push(json!({"item": item.0, "reason": "the file is not available"}));
            continue;
        };
        let stem = Path::new(&file).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
        let out = unique_path(&proxy_dir(&file, None), &stem, "_Proxy", "mp4", &taken);
        taken.push(out.to_string_lossy().into_owned());
        work.push((item, file, out.to_string_lossy().into_owned(), name, frame_count(&clip, None)));
    }
    if work.is_empty() {
        return Err(bad(CMD, format!("nothing to do: {}", skipped.iter().filter_map(|v| v["reason"].as_str()).collect::<Vec<_>>().join("; "))));
    }
    for (_, _, out, _, _) in &work {
        if let Some(dir) = Path::new(out).parent() {
            std::fs::create_dir_all(dir).map_err(other)?;
        }
    }
    let total: u64 = work.iter().map(|w| w.4).sum();
    let job_items: Vec<ItemId> = work.iter().map(|w| w.0).collect();
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let n = work.len();
    let job =
        crate::Job { id, label: format!("Scrub proxy ({n} clip{})", if n == 1 { "" } else { "s" }), progress: Default::default(), result: Default::default() };
    job.progress.total.store(total, Ordering::Relaxed);
    let outputs: Arc<std::sync::Mutex<Vec<(ItemId, String)>>> = Arc::default();
    let (prog, res, outs) = (job.progress.clone(), job.result.clone(), outputs.clone());
    let outputs_json: Vec<Value> = work.iter().map(|w| json!({"item": w.0 .0, "path": w.2})).collect();
    let run = move || {
        let t0 = web_time::Instant::now();
        let mut err: Option<String> = None;
        let mut base = 0u64;
        let mut bytes = 0u64;
        for (k, (item, input, output, name, frames)) in work.into_iter().enumerate() {
            if prog.cancel.load(Ordering::Relaxed) {
                err = Some("cancelled".into());
                break;
            }
            *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = format!("{name} ({} of {n})", k + 1);
            let part = format!("{output}.part");
            match run_ffmpeg_proxy(&ffmpeg, &input, &part, base, &prog) {
                Ok(()) => match std::fs::rename(&part, &output) {
                    Ok(()) => {
                        bytes += std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
                        outs.lock().unwrap_or_else(|e| e.into_inner()).push((item, output));
                    }
                    Err(e) => {
                        err = Some(format!("{name}: {e}"));
                        break;
                    }
                },
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    err = Some(if e == "cancelled" { e } else { format!("{name}: {e}") });
                    break;
                }
            }
            base += frames;
            prog.done.store(base, Ordering::Relaxed);
        }
        let secs = t0.elapsed().as_secs_f64();
        let frames = prog.done.load(Ordering::Relaxed);
        let r = match err {
            Some(e) => {
                *prog.error.lock().unwrap_or_else(|x| x.into_inner()) = Some(e.clone());
                Err(e)
            }
            None => Ok(filmcraft_export::Report {
                path: String::new(),
                frames,
                seconds: secs,
                bytes,
                render_fps: frames as f64 / secs.max(1e-6),
                extra_files: Vec::new(),
            }),
        };
        *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = match &r {
            Ok(_) => format!("Done in {secs:.1}s"),
            Err(e) => e.clone(),
        };
        prog.finished.store(true, Ordering::Relaxed);
        *res.lock().unwrap_or_else(|x| x.into_inner()) = Some(r);
    };
    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    s.media_jobs.push(PendingJob { job: id, on_done: OnDone::AttachProxies, items: job_items, outputs });
    // proxies on, so the monitors and playback use them as soon as they are attached
    let mut next = s.prefs.clone();
    next.media.enable_proxies = true;
    let _ = s.set_prefs(next);
    if wait || cfg!(target_arch = "wasm32") {
        run();
        crate::proxies::poll(s);
    } else {
        std::thread::Builder::new().name("rek-proxy".into()).spawn(run).map_err(other)?;
    }
    Ok(json!({"job": id, "outputs": outputs_json, "skipped": skipped}))
}

// ------------------------------------------------------------------ embedded captions

/// The media file of `item` and its media root id (the item transcripts and captions hang on).
fn caption_file(s: &Session, p: &Value, cmd: &str) -> Result<(ItemId, std::path::PathBuf)> {
    let item = u64_p(p, "item").map(ItemId).or(s.state.source_item).ok_or_else(|| bad(cmd, "open a video in the Source monitor first"))?;
    let (root, _, _) = s.project.resolve_media(item).ok_or_else(|| bad(cmd, "that item is not a video or audio clip"))?;
    let (_, path, _) = crate::proxies::media_path(&s.project, root).ok_or_else(|| bad(cmd, "that clip is not a file"))?;
    let file = s.media.follow(&path).map_err(|_| bad(cmd, "the file is not available"))?;
    Ok((root, std::path::PathBuf::from(file)))
}

/// `rek.captions.scan {item?}`: the subtitle and closed-caption tracks inside the file.
fn captions_scan(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "rek.captions.scan";
    let (root, file) = caption_file(s, p, CMD)?;
    let ffprobe = paths::ffprobe().ok_or_else(|| bad(CMD, "ffprobe is missing from this installation"))?;
    let tracks = rek_clipper::subs::probe(&ffprobe, &file).map_err(other)?;
    let loaded = s.project.source_captions.get(&root).map_or(0, |c| c.tracks.len());
    let list: Vec<Value> = tracks.iter().map(|t| json!({"ordinal": t.ordinal, "kind": t.kind, "codec": t.codec, "language": t.language, "title": t.title, "label": t.label(), "readable": t.readable()})).collect();
    Ok(json!({"item": root.0, "tracks": list, "loaded": loaded}))
}

/// Words for a transcript from caption cues: each cue's words spread evenly over its time.
fn words_from_cues(cues: &[filmcraft_project::SourceCue]) -> Vec<Value> {
    let mut words = Vec::new();
    for c in cues {
        let parts: Vec<&str> = c.text.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let span = (c.end.0 - c.start.0).max(1);
        let n = parts.len() as i64;
        for (i, w) in parts.iter().enumerate() {
            let a = c.start.0 + span * i as i64 / n;
            let b = c.start.0 + span * (i as i64 + 1) / n;
            words.push(json!({"text": w, "start": a, "end": b.max(a + 1)}));
        }
    }
    words
}

/// `rek.captions.set {item, tracks:[{label,language,kind,cues:[{start,end,text}]}], transcript?}`:
/// keep these tracks (cue times in seconds of media time) on the media item. With \`transcript\`
/// (default true) the first track also becomes the item's transcript when it has none.
fn captions_set(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "rek.captions.set";
    let item = u64_p(p, "item").map(ItemId).ok_or_else(|| bad(CMD, "need `item`"))?;
    let (root, _, _) = s.project.resolve_media(item).ok_or_else(|| bad(CMD, "that item is not a video or audio clip"))?;
    let mut tracks = Vec::new();
    for t in p.get("tracks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let cues: Vec<filmcraft_project::SourceCue> = t
            .get("cues")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter_map(|c| {
                let (a, b) = (c.get("start")?.as_f64()?, c.get("end")?.as_f64()?);
                let text = c.get("text")?.as_str()?.to_string();
                (b > a && a.is_finite() && b.is_finite() && !text.trim().is_empty()).then(|| filmcraft_project::SourceCue {
                    start: Tick::from_seconds_f64(a.max(0.0)),
                    end: Tick::from_seconds_f64(b),
                    text,
                })
            })
            .collect();
        if cues.is_empty() {
            continue;
        }
        tracks.push(filmcraft_project::SourceCaptionTrack {
            label: t.get("label").and_then(Value::as_str).unwrap_or("Captions").to_string(),
            language: t.get("language").and_then(Value::as_str).unwrap_or("").to_string(),
            kind: t.get("kind").and_then(Value::as_str).unwrap_or("text").to_string(),
            cues,
        });
    }
    if tracks.is_empty() {
        return Err(bad(CMD, "no readable captions in that data"));
    }
    let n = tracks.len();
    let words = words_from_cues(&tracks[0].cues);
    let first_label = tracks[0].label.clone();
    s.edit("Read Embedded Captions", move |pr, _| {
        pr.source_captions.insert(root, Arc::new(filmcraft_project::SourceCaptions { tracks }));
        Ok(())
    })?;
    let mut transcript = false;
    if p.get("transcript").and_then(Value::as_bool).unwrap_or(true) && !s.project.transcripts.contains_key(&root) && !words.is_empty() {
        let tr = json!({"language": "und", "source": format!("embedded: {first_label}"), "speakers": [], "words": words});
        transcript = s.execute("transcript.set", json!({"item": root.0, "transcript": tr})).is_ok();
    }
    Ok(json!({"item": root.0, "tracks": n, "transcript": transcript}))
}

/// `rek.captions.load {item?, track?}`: scan, read every readable track (or the one at index
/// `track` of the scan), and keep them (blocking: closed captions need the whole video decoded).
fn captions_load(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "rek.captions.load";
    let (root, file) = caption_file(s, p, CMD)?;
    let (ffprobe, ffmpeg) = (paths::ffprobe().ok_or_else(|| bad(CMD, "ffprobe is missing"))?, paths::ffmpeg().ok_or_else(|| bad(CMD, "ffmpeg is missing"))?);
    let all = rek_clipper::subs::probe(&ffprobe, &file).map_err(other)?;
    let want: Vec<&rek_clipper::subs::TrackInfo> = match u64_p(p, "track") {
        Some(i) => all.get(i as usize).into_iter().collect(),
        None => all.iter().filter(|t| t.readable()).collect(),
    };
    if want.is_empty() {
        return Err(bad(CMD, if all.is_empty() { "this video has no embedded subtitles or captions" } else { "those tracks are pictures, not text" }));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut tracks = Vec::new();
    for t in want {
        let cues = rek_clipper::subs::extract(&ffmpeg, &file, t, &cancel).map_err(other)?;
        let cues: Vec<Value> = cues.iter().map(|c| json!({"start": c.start, "end": c.end, "text": c.text})).collect();
        tracks.push(json!({"label": t.label(), "language": t.language, "kind": t.kind, "cues": cues}));
    }
    captions_set(s, &json!({"item": root.0, "tracks": tracks, "transcript": p.get("transcript").cloned().unwrap_or(json!(true))}))
}

/// `rek.captions.clear {item?}`: forget the embedded captions read for the item.
fn captions_clear(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "rek.captions.clear";
    let item = u64_p(p, "item").map(ItemId).or(s.state.source_item).ok_or_else(|| bad(CMD, "open a video in the Source monitor first"))?;
    let (root, _, _) = s.project.resolve_media(item).ok_or_else(|| bad(CMD, "that item is not a video or audio clip"))?;
    s.edit("Clear Embedded Captions", move |pr, _| {
        pr.source_captions.remove(&root);
        Ok(())
    })?;
    Ok(json!({"item": root.0}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("rek.project.new", "REK Project…", &[], r#"{"name":str,"parent":str}"#, project_new, true),
        spec("rek.project.info", "REK project folders", &[], "{}", project_info, false),
        spec("rek.youtube.analyze", "Look up a YouTube video", &[], r#"{"url":str}"#, youtube_analyze, false),
        spec("rek.youtube.addDownloaded", "Add a downloaded video", &[], r#"{"file":str,"transcript":transcriptJson?}"#, add_downloaded, true),
        spec(
            "rek.transcript.send",
            "Send transcript passage to the timeline",
            &[],
            r#"{"from":word,"to":word?,"mode":"append|insert|overwrite|marks"="append","item":id?,"padBefore":f64=0.10,"padAfter":f64=0.25}"#,
            transcript_send,
            true,
        ),
        spec(
            "rek.proxy.make",
            "Fast Scrub Proxy",
            &["Clip", "Proxy"],
            r#"{"items":[id]?,"minWidth":px=0,"force":bool=false,"wait":bool=false}"#,
            proxy_make,
            true,
        ),
        spec("rek.captions.scan", "Scan for embedded captions", &[], r#"{"item":id?}"#, captions_scan, false),
        spec(
            "rek.captions.set",
            "Keep embedded captions",
            &[],
            r#"{"item":id,"tracks":[{"label":str,"language":str,"kind":str,"cues":[{"start":secs,"end":secs,"text":str}]}],"transcript":bool=true}"#,
            captions_set,
            true,
        ),
        spec(
            "rek.captions.load",
            "Read Embedded Captions",
            &["Clip", "Captions"],
            r#"{"item":id?,"track":n?,"transcript":bool=true}  (blocking)"#,
            captions_load,
            true,
        ),
        spec("rek.captions.clear", "Clear Embedded Captions", &["Clip", "Captions"], r#"{"item":id?}"#, captions_clear, true),
        spec("rek.youtube.download", "Download from YouTube", &[], r#"{"url":str,"lang":str="en"}  (blocking)"#, youtube_download, true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder made first for the project, with the project's folders and a video already in it, is used as it is.
    #[test]
    fn a_new_project_uses_the_folders_that_are_already_there() {
        let dir = std::env::temp_dir().join(format!("rek-newproj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mine = dir.join("Sermon");
        std::fs::create_dir_all(mine.join("Master Videos")).unwrap();
        std::fs::write(mine.join("Master Videos").join("cam1.mp4"), b"x").unwrap();
        std::fs::create_dir_all(mine.join("Finished Videos")).unwrap();
        let mut s = Session::default();
        let r = s.execute("rek.project.new", json!({ "name": "Sermon", "parent": dir.to_string_lossy() })).unwrap();
        assert_eq!(r["existing"], json!(["Master Videos", "Finished Videos"]));
        assert_eq!(std::path::Path::new(r["root"].as_str().unwrap()), mine);
        assert!(mine.join("Project Files").is_dir() && mine.join("Master Videos").join("cam1.mp4").exists());
        assert!(s.path.as_deref().is_some_and(|p| p.ends_with("Sermon.fcproj")), "the project was saved in it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_project_makes_the_folders_and_saves_inside_project_files() {
        let mut s = Session::default();
        let parent = std::env::temp_dir().join(format!("rekeng-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).unwrap();
        let r = s.execute("rek.project.new", json!({ "name": "Demo Show", "parent": parent.to_string_lossy() })).unwrap();
        let root = PathBuf::from(r["root"].as_str().unwrap());
        assert!(root.join("Master Videos").is_dir() && root.join("Finished Videos").is_dir());
        let saved = PathBuf::from(r["file"].as_str().unwrap());
        assert!(saved.is_file(), "project saved at {saved:?}");
        assert_eq!(project_root(&s).as_deref(), Some(root.as_path()));
        // downloads need a REK project: a plain project is refused with a clear message
        let mut plain = Session::default();
        assert!(plain.execute("rek.youtube.download", json!({ "url": "https://youtu.be/x" })).is_err());
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn a_transcript_passage_is_marked_and_placed_on_the_timeline() {
        let mut s = Session::default();
        let dir = std::env::temp_dir().join(format!("rekeng3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("long.wav");
        let secs = 20u32;
        let n = 48_000u32 * secs;
        let mut data = Vec::new();
        data.extend(b"RIFF");
        data.extend((36 + n * 2).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(48_000u32.to_le_bytes());
        data.extend((48_000u32 * 2).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((n * 2).to_le_bytes());
        data.extend(std::iter::repeat_n(0u8, (n * 2) as usize));
        std::fs::write(&wav, data).unwrap();
        // one word per second: w0 at 0 s ... w19 at 19 s
        let events: Vec<String> = (0..20).map(|i| format!(r#"{{"tStartMs":{},"dDurationMs":900,"segs":[{{"utf8":"w{i}"}}]}}"#, i * 1000)).collect();
        let t = rek_clipper::transcript::parse_json3(&format!(r#"{{"events":[{}]}}"#, events.join(",")), "en", "test").unwrap();
        let r = s.execute("rek.youtube.addDownloaded", json!({ "file": wav.to_string_lossy(), "transcript": t.to_engine_json() })).unwrap();
        let item = r["item"].as_u64().unwrap();
        s.execute("source.open", json!({ "item": item })).unwrap();
        // words 5..=7 = 5.0 s .. 7.9 s; padding 0.1 before / 0.25 after
        let r = s.execute("rek.transcript.send", json!({ "from": 5, "to": 7 })).unwrap();
        let (i, o) = (r["range"]["in"].as_f64().unwrap(), r["range"]["out"].as_f64().unwrap());
        assert!((i - 4.9).abs() < 0.1 && (o - 8.15).abs() < 0.1, "range {i}..{o}");
        assert!(s.active_sequence().is_some(), "the first send creates the sequence");
        let d1 = s.active_sequence().unwrap().duration().seconds();
        assert!((d1 - (o - i)).abs() < 0.1, "first clip placed: {d1}");
        // a second passage is appended after the first
        s.execute("rek.transcript.send", json!({ "from": 12, "to": 13 })).unwrap();
        let d2 = s.active_sequence().unwrap().duration().seconds();
        assert!(d2 > d1 + 1.5, "appended: {d1} -> {d2}");
        assert!(s.execute("rek.transcript.send", json!({ "from": 500 })).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn captions_become_a_transcript_on_the_imported_item() {
        // exercised through the commands the editor uses; the media file is a tiny generated WAV
        let mut s = Session::default();
        let dir = std::env::temp_dir().join(format!("rekeng2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("clip.wav");
        let mut data = Vec::new();
        let n = 48_000u32;
        data.extend(b"RIFF");
        data.extend((36 + n * 2).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(48_000u32.to_le_bytes());
        data.extend((48_000u32 * 2).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((n * 2).to_le_bytes());
        data.extend(std::iter::repeat_n(0u8, (n * 2) as usize));
        std::fs::write(&wav, data).unwrap();
        let t =
            rek_clipper::transcript::parse_json3(r#"{"events":[{"tStartMs":100,"dDurationMs":800,"segs":[{"utf8":"hello world"}]}]}"#, "en", "test").unwrap();
        let r = s.execute("rek.youtube.addDownloaded", json!({ "file": wav.to_string_lossy(), "transcript": t.to_engine_json() })).unwrap();
        assert_eq!(r["words"], 2);
        let item = filmcraft_project::ItemId(r["item"].as_u64().unwrap());
        assert_eq!(s.project.transcripts.get(&item).map(|t| t.words.len()), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A subtitle track inside an MP4 is found, read, kept on the item and becomes its transcript.
    #[test]
    fn embedded_subtitle_tracks_are_read_into_the_project() {
        let Some(ffmpeg) = paths::ffmpeg() else { return };
        let dir = std::env::temp_dir().join(format!("rekcc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srt = dir.join("s.srt");
        std::fs::write(
            &srt,
            "1
00:00:00,500 --> 00:00:01,500
Hello there

2
00:00:02,000 --> 00:00:03,000
Second <i>line</i>
",
        )
        .unwrap();
        let mp4 = dir.join("with subs.mp4");
        let st = std::process::Command::new(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=c=blue:s=160x120:d=4:r=10", "-i"])
            .arg(&srt)
            .args(["-map", "0:v", "-map", "1:0", "-c:v", "libx264", "-c:s", "mov_text", "-metadata:s:s:0", "language=eng"])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(st.success());
        let mut s = Session::default();
        let r = s.execute("file.import", json!({"paths": [mp4.to_string_lossy()]})).unwrap();
        let item = r["items"][0].as_u64().unwrap();
        let scan = s.execute("rek.captions.scan", json!({"item": item})).unwrap();
        assert_eq!(scan["tracks"].as_array().unwrap().len(), 1, "{scan}");
        assert_eq!(scan["tracks"][0]["label"], "English (subtitles)");
        s.execute("rek.captions.load", json!({"item": item})).unwrap();
        let sc = s.project.source_captions.get(&ItemId(item)).expect("captions kept");
        assert_eq!(sc.tracks[0].cues.len(), 2);
        assert_eq!(sc.tracks[0].cues[1].text, "Second line");
        assert!(sc.tracks[0].cue_at(Tick::from_seconds_f64(1.0)).is_some());
        assert!(sc.tracks[0].cue_at(Tick::from_seconds_f64(1.7)).is_none(), "between cues nothing shows");
        let tr = s.project.transcripts.get(&ItemId(item)).expect("transcript made from the captions");
        assert_eq!(tr.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["Hello", "there", "Second", "line"]);
        s.execute("rek.captions.clear", json!({"item": item})).unwrap();
        assert!(s.project.source_captions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
