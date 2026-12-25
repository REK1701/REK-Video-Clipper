//! One-call "download this video and its captions" job, used by both the editor's background worker
//! and the blocking agent command.
use crate::options::{self, DownloadOptions};
use crate::paths;
use crate::transcript::{self, Transcript};
use crate::ytdlp::{self, VideoInfo};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
pub struct Downloaded {
    /// The original MP4 in the project's Master Videos folder.
    pub file: PathBuf,
    pub info: VideoInfo,
    /// Parsed captions (word-level where YouTube provides it), if the video has any.
    pub transcript: Option<Transcript>,
    /// Why there is no transcript, when there is none.
    pub transcript_note: String,
}

fn find_existing(master: &Path, video_id: &str) -> Option<PathBuf> {
    let tag = format!("[{video_id}]");
    std::fs::read_dir(master)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "mp4") && p.file_name().is_some_and(|n| n.to_string_lossy().contains(&tag)))
}

/// Download the original MP4 (best quality, no conversion) into `master`, then the captions.
/// `on` receives (percent 0..100, message). Returns "cancelled" as the error when `cancel` is set.
pub fn fetch(
    url: &str,
    lang: &str,
    master: &Path,
    opts: &DownloadOptions,
    cancel: &Arc<AtomicBool>,
    on: &mut dyn FnMut(f64, &str),
) -> Result<Downloaded, String> {
    let exe = paths::ytdlp().ok_or("The downloader (yt-dlp) is missing from this installation.")?;
    let ffmpeg = paths::ffmpeg();
    on(0.0, "Reading video information...");
    let info = ytdlp::analyze_cancellable(&exe, url, cancel).map_err(|e| e.to_string())?;
    if info.is_live {
        return Err("This is a live stream. Wait until it has ended, then try again.".into());
    }
    let title = if info.title.chars().count() > 48 { format!("{}...", info.title.chars().take(48).collect::<String>()) } else { info.title.clone() };
    let file = match find_existing(master, &info.id).filter(|_| !opts.overwrite_existing) {
        Some(f) => {
            on(90.0, "Already downloaded - reusing the file in Master Videos.");
            f
        }
        None => {
            let ff_dir = ffmpeg.as_ref().and_then(|f| f.parent().map(|p| p.to_path_buf()));
            ytdlp::download(
                &exe,
                ff_dir.as_deref(),
                url,
                master,
                &opts.extra_args(),
                cancel,
                |p, overall, _eta| on(overall * 0.9, &format!("Downloading \"{title}\"  {:.1} MB/s", p.speed / 1_048_576.0)),
                |_| {},
            )
            .map_err(|e| e.to_string())?
        }
    };
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    on(93.0, "Getting captions...");
    let (transcript, mut note) = match fetch_transcript(&exe, &info, lang, master, cancel) {
        Ok(t) => (Some(t), String::new()),
        Err(e) if e == "cancelled" => return Err(e),
        Err(e) => (None, e),
    };
    // subtitle files and / or a subtitle track inside the MP4: the track the transcript comes from
    if opts.wants_subtitles() {
        on(95.0, "Saving subtitles...");
        match save_subtitles(&exe, ffmpeg.as_deref(), &info, lang, &file, opts, cancel) {
            Ok(()) => {}
            Err(e) if e == "cancelled" => return Err(e),
            Err(e) => {
                log::warn!("subtitles not saved: {e}");
                if note.is_empty() && transcript.is_none() {
                    note = format!("Subtitles: {e}");
                }
            }
        }
    }
    if opts.upload_date_as_created
        && let Err(e) = options::set_file_dates(&file, &info.upload_date)
    {
        log::info!("upload date not applied to {}: {e}", file.display());
    }
    // the transcript as a text file (real captions, or auto captions when those are included)
    if opts.save_transcript_text
        && let Some(t) = transcript.as_ref().filter(|t| opts.include_auto_captions || !t.source.contains("auto"))
    {
        let txt = file.with_extension("transcript.txt");
        if let Err(e) = std::fs::write(&txt, options::transcript_text(t)) {
            log::warn!("could not save {}: {e}", txt.display());
        }
    }
    on(100.0, "Done");
    Ok(Downloaded { file, info, transcript, transcript_note: note })
}

/// Language code of an ISO 639-2 tag ffmpeg writes into a subtitle track ("en" -> "eng").
fn iso639_2(lang: &str) -> &'static str {
    match lang.split(['-', '_']).next().unwrap_or("") {
        "en" => "eng",
        "es" => "spa",
        "fr" => "fre",
        "de" => "ger",
        "it" => "ita",
        "pt" => "por",
        "ru" => "rus",
        "ja" => "jpn",
        "ko" => "kor",
        "zh" => "chi",
        "ar" => "ara",
        "hi" => "hin",
        "nl" => "dut",
        "pl" => "pol",
        "tr" => "tur",
        _ => "und",
    }
}

/// Save the subtitles of the track the transcript uses next to the video and / or inside it.
fn save_subtitles(
    exe: &Path,
    ffmpeg: Option<&Path>,
    info: &VideoInfo,
    lang: &str,
    file: &Path,
    opts: &DownloadOptions,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let track = ytdlp::pick_caption(info, lang).ok_or("this video has no captions")?;
    if track.auto && !opts.include_auto_captions {
        return Err("it only has auto captions, and those are not included (see the options)".into());
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).ok_or("bad file name")?;
    let dir = file.parent().unwrap_or(Path::new("."));
    let ff_dir = ffmpeg.and_then(|f| f.parent());
    let srt = ytdlp::download_srt(exe, ff_dir, &info.url, &track, dir, &stem, cancel).map_err(|e| e.to_string())?;
    let mut result = Ok(());
    if opts.embed_subtitles {
        result = match ffmpeg {
            Some(ff) => embed_subtitles(ff, file, &srt, &track.lang, cancel),
            None => Err("ffmpeg is missing from this installation".to_string()),
        };
    }
    if !opts.save_subtitles {
        let _ = std::fs::remove_file(&srt);
    }
    result
}

/// Remux `srt` into `file` as a subtitle track (the video and sound are copied, not re-encoded).
fn embed_subtitles(ffmpeg: &Path, file: &Path, srt: &Path, lang: &str, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    // a video that already carries subtitles is left as it is
    if let Some(probe) = paths::ffprobe()
        && crate::subs::probe(&probe, file).map(|t| t.iter().any(|x| x.readable())).unwrap_or(false)
    {
        return Ok(());
    }
    let tmp = file.with_extension("embedding.mp4");
    let mut c = std::process::Command::new(ffmpeg);
    c.args(["-y", "-v", "error", "-i"]).arg(file).arg("-i").arg(srt);
    c.args(["-map", "0", "-map", "1:0", "-c", "copy", "-c:s", "mov_text"]).arg("-metadata:s:s:0").arg(format!("language={}", iso639_2(lang))).arg(&tmp);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    // run like the downloads, so that Cancel and quitting end it too
    let (ok, err) = ytdlp::run_streaming(c, cancel, |_| {}).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        match e {
            ytdlp::YtError::Cancelled => e.to_string(),
            ytdlp::YtError::Msg(m) => format!("could not run ffmpeg: {m}"),
        }
    })?;
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("ffmpeg could not embed the subtitles: {}", err.lines().last().unwrap_or("")));
    }
    std::fs::rename(&tmp, file).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not replace the video: {e}")
    })
}

fn fetch_transcript(exe: &Path, info: &VideoInfo, lang: &str, master: &Path, cancel: &Arc<AtomicBool>) -> Result<Transcript, String> {
    let track = ytdlp::pick_caption(info, lang).ok_or("this video has no captions")?;
    let tmp = master.join("_captions");
    let _ = std::fs::remove_dir_all(&tmp);
    let res = (|| {
        let path = ytdlp::download_captions(exe, &info.url, &track, &info.id, &tmp, cancel).map_err(|e| e.to_string())?;
        let txt = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let source = if track.auto { "youtube-auto-captions" } else { "youtube-captions" };
        transcript::parse_any(&name, &txt, &track.lang, source)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}
