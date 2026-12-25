//! yt-dlp driver: analyse a URL, direct-download the original MP4 at the highest quality YouTube
//! offers (no conversion), and fetch the captions as json3 for the transcript window.
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Direct download of the original files: best MP4 video + best M4A audio, merged into an MP4.
/// Falls back to the best of anything only when YouTube offers no MP4 pair for the video.
pub const FORMAT_SELECTOR: &str = "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b";

/// Highest resolution first, then frame rate; at equal resolution prefer H.264 (plays natively in the
/// editor with no preview copy). Above 1080p YouTube only offers VP9/AV1 and those are used as-is.
pub const SORT: &str = "res,fps,vcodec:h264,br";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CaptionTrack {
    pub lang: String,
    pub name: String,
    pub auto: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VideoInfo {
    pub id: String,
    pub title: String,
    pub uploader: String,
    pub duration: f64,
    pub thumbnail: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub best_label: String,
    pub is_live: bool,
    pub captions: Vec<CaptionTrack>,
    /// `YYYYMMDD`, or empty.
    #[serde(default)]
    pub upload_date: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    pub percent: f64,
    pub downloaded: f64,
    pub total: f64,
    pub speed: f64,
    pub eta: f64,
    pub frag_index: f64,
    pub frag_count: f64,
}

/// Turns yt-dlp's per-stream progress into one overall percentage (video stream, then audio stream)
/// and a time estimate. HLS downloads report fragments instead of byte totals.
pub struct Tracker {
    n_streams: usize,
    stream: usize,
    last_frac: f64,
    started: std::time::Instant,
}

impl Tracker {
    pub fn new() -> Tracker {
        Tracker { n_streams: 2, stream: 0, last_frac: 0.0, started: std::time::Instant::now() }
    }
    pub fn set_streams(&mut self, n: usize) {
        self.n_streams = n.clamp(1, 4);
    }
    /// (overall percent 0..100, eta seconds)
    pub fn update(&mut self, p: &Progress) -> (f64, f64) {
        let frac = if p.frag_count > 0.0 {
            (p.frag_index / p.frag_count).clamp(0.0, 1.0)
        } else if p.total > 0.0 {
            (p.downloaded / p.total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if frac + 0.3 < self.last_frac {
            self.stream += 1;
        }
        self.last_frac = frac;
        let overall = ((self.stream as f64 + frac) / self.n_streams as f64).clamp(0.0, 1.0) * 100.0;
        let el = self.started.elapsed().as_secs_f64();
        let eta = if overall > 2.0 { el * (100.0 - overall) / overall } else { f64::NAN };
        (overall, eta)
    }
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum YtError {
    #[error("{0}")]
    Msg(String),
    #[error("cancelled")]
    Cancelled,
}

pub fn valid_url(u: &str) -> bool {
    let u = u.trim();
    (u.starts_with("https://") || u.starts_with("http://")) && !u.contains(char::is_whitespace) && u.len() < 2048
}

fn base_command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.arg("--no-colors").arg("--no-warnings").arg("--no-playlist").arg("--encoding").arg("utf-8");
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c.env("PYTHONIOENCODING", "utf-8");
    c
}

/// ffmpeg's folder, so yt-dlp can merge video + audio streams.
fn with_ffmpeg(c: &mut Command, ffmpeg: Option<&Path>) {
    if let Some(f) = ffmpeg {
        c.arg("--ffmpeg-location").arg(f);
    }
}

pub fn analyze(exe: &Path, url: &str) -> Result<VideoInfo, YtError> {
    analyze_cancellable(exe, url, &Arc::new(AtomicBool::new(false)))
}

/// [`analyze`] as a step of a download, so that the download's Cancel ends it too.
pub fn analyze_cancellable(exe: &Path, url: &str, cancel: &Arc<AtomicBool>) -> Result<VideoInfo, YtError> {
    if !valid_url(url) {
        return Err(YtError::Msg("That does not look like a web address (it must start with https://).".into()));
    }
    let mut c = base_command(exe);
    c.arg("-J").arg("--skip-download").arg(url.trim());
    let mut json = String::new();
    // -J prints the whole answer as one line; warnings and errors never start with a brace
    let (ok, err) = run_streaming(c, cancel, |l| {
        if l.starts_with('{') {
            json = l.to_string();
        }
    })?;
    if !ok {
        return Err(YtError::Msg(last_error(&err)));
    }
    parse_info(&json, url)
}

pub fn last_error(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| l.contains("ERROR")).or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("yt-dlp failed");
    line.trim().trim_start_matches("ERROR:").trim().to_string()
}

pub fn parse_info(json: &str, url: &str) -> Result<VideoInfo, YtError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| YtError::Msg(format!("could not read video info: {e}")))?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mut info = VideoInfo {
        id: s("id"),
        title: s("title"),
        uploader: if !s("uploader").is_empty() { s("uploader") } else { s("channel") },
        duration: v.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.0),
        thumbnail: s("thumbnail"),
        url: v.get("webpage_url").and_then(|x| x.as_str()).unwrap_or(url).to_string(),
        is_live: v.get("is_live").and_then(|x| x.as_bool()).unwrap_or(false),
        upload_date: s("upload_date"),
        ..Default::default()
    };
    // best MP4 video stream = what the direct download will pick
    if let Some(fmts) = v.get("formats").and_then(|f| f.as_array()) {
        let mut best: Option<(u32, u32, f64)> = None;
        for f in fmts {
            let vc = f.get("vcodec").and_then(|x| x.as_str()).unwrap_or("none");
            if vc == "none" || f.get("ext").and_then(|x| x.as_str()) != Some("mp4") {
                continue;
            }
            let h = f.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let w = f.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let fps = f.get("fps").and_then(|x| x.as_f64()).unwrap_or(0.0);
            if best.is_none_or(|b| (h, fps as u32) > (b.1, b.2 as u32)) {
                best = Some((w, h, fps));
            }
        }
        if let Some((w, h, fps)) = best {
            info.width = w;
            info.height = h;
            info.fps = fps;
        }
    }
    if info.height == 0 {
        info.width = v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        info.height = v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        info.fps = v.get("fps").and_then(|x| x.as_f64()).unwrap_or(0.0);
    }
    info.best_label = if info.height > 0 {
        format!("{}p{} MP4", info.height, if info.fps > 31.0 { format!("{}", info.fps.round() as u32) } else { String::new() })
    } else {
        "best available".into()
    };
    for (key, auto) in [("subtitles", false), ("automatic_captions", true)] {
        if let Some(o) = v.get(key).and_then(|x| x.as_object()) {
            for (lang, arr) in o {
                if lang == "live_chat" {
                    continue;
                }
                let name = arr.as_array().and_then(|a| a.first()).and_then(|e| e.get("name")).and_then(|n| n.as_str()).unwrap_or(lang).to_string();
                info.captions.push(CaptionTrack { lang: lang.clone(), name, auto });
            }
        }
    }
    if info.id.is_empty() {
        return Err(YtError::Msg("yt-dlp returned no video id".into()));
    }
    Ok(info)
}

/// Best caption track to use: manual before automatic; the preferred language (or its regional
/// variants / "-orig" original-language auto track) first.
pub fn pick_caption(info: &VideoInfo, preferred: &str) -> Option<CaptionTrack> {
    let pref = preferred.to_lowercase();
    let score = |c: &CaptionTrack| -> i32 {
        let l = c.lang.to_lowercase();
        let lang_score = if l == pref {
            100
        } else if l.starts_with(&format!("{pref}-orig")) {
            // the spoken-language ASR track; plain "en" auto may be a machine translation
            if c.auto { 105 } else { 95 }
        } else if l.starts_with(&format!("{pref}-")) {
            80
        } else if l.ends_with("-orig") {
            60
        } else {
            0
        };
        if lang_score == 0 {
            return -1;
        }
        lang_score + if c.auto { 0 } else { 30 }
    };
    info.captions
        .iter()
        .filter(|c| score(c) >= 0)
        .max_by_key(|c| score(c))
        .cloned()
        .or_else(|| info.captions.iter().find(|c| !c.auto).cloned())
        .or_else(|| info.captions.first().cloned())
}

pub fn download_args(url: &str, dest_dir: &Path, extra: &[String]) -> Vec<String> {
    let mut a = vec![
        "-f".into(),
        FORMAT_SELECTOR.into(),
        "-S".into(),
        SORT.into(),
        "--merge-output-format".into(),
        "mp4".into(),
        "--windows-filenames".into(),
        "--no-mtime".into(),
        "--newline".into(),
        "--progress-template".into(),
        "download:RKP|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(progress.fragment_index)s|%(progress.fragment_count)s".into(),
        // --print makes yt-dlp quiet; --progress keeps the progress lines coming
        "--progress".into(),
        "--print".into(),
        "before_dl:RKS|%(format_id)s".into(),
        "--print".into(),
        "after_move:RKF|%(filepath)s".into(),
        "-P".into(),
        dest_dir.to_string_lossy().into_owned(),
        "-o".into(),
        "%(title).120B [%(id)s].%(ext)s".into(),
    ];
    a.extend(extra.iter().cloned());
    a.push(url.trim().into());
    a
}

pub fn parse_progress(line: &str) -> Option<Progress> {
    let rest = line.trim().strip_prefix("RKP|")?;
    let f: Vec<&str> = rest.split('|').collect();
    if f.len() < 5 {
        return None;
    }
    let num = |s: &str| s.trim().parse::<f64>().ok().filter(|x| x.is_finite());
    let downloaded = num(f[0]).unwrap_or(0.0);
    let total = num(f[1]).or_else(|| num(f[2])).unwrap_or(0.0);
    Some(Progress {
        percent: if total > 0.0 { (downloaded / total * 100.0).clamp(0.0, 100.0) } else { 0.0 },
        downloaded,
        total,
        speed: num(f[3]).unwrap_or(0.0),
        eta: num(f[4]).unwrap_or(0.0),
        frag_index: f.get(5).and_then(|x| num(x)).unwrap_or(0.0),
        frag_count: f.get(6).and_then(|x| num(x)).unwrap_or(0.0),
    })
}

/// The tools running for downloads, so that quitting the app can end them.
#[derive(Default)]
struct Tools {
    pids: Vec<u32>,
    /// The app is closing: nothing new may start.
    closing: bool,
}

static TOOLS: Mutex<Tools> = Mutex::new(Tools { pids: Vec::new(), closing: false });

/// Takes a tool off the list when its run ends, however it ends.
struct Listed<'a> {
    tools: &'a Mutex<Tools>,
    pid: u32,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner).pids.retain(|p| *p != self.pid);
    }
}

/// Ends `pid` and every program it started. The bundled yt-dlp.exe is a launcher that starts a second yt-dlp.exe to do
/// the work (which in turn starts ffmpeg), so ending only the launcher leaves the download running.
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let mut c = {
        // the full path: another taskkill.exe beside the app or on PATH must not be run instead
        let system = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("taskkill.exe"));
        let mut c = Command::new(system.unwrap_or_else(|| PathBuf::from("taskkill.exe")));
        c.args(["/T", "/F", "/PID"]).arg(pid.to_string()).creation_flags(0x0800_0000);
        c
    };
    // the tool leads its own process group (see `run_listed`), so the negative id reaches all it started
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("kill");
        c.args(["-s", "KILL", "--"]).arg(format!("-{pid}"));
        c
    };
    if let Err(e) = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status() {
        log::warn!("could not stop the download tool (process {pid}): {e}");
    }
}

fn stop_listed(tools: &Mutex<Tools>) {
    let mut t = tools.lock().unwrap_or_else(PoisonError::into_inner);
    t.closing = true;
    // the lock is held: no tool can leave the list (and free its process id) while it is being ended
    for &pid in &t.pids {
        kill_tree(pid);
    }
}

/// Call when the app quits: ends every download tool still running and lets no new one start.
pub fn stop_all() {
    stop_listed(&TOOLS);
}

/// Runs `cmd` to completion, calling `on_line` for every output line (stdout and stderr). Ends the
/// process, and everything it started, when `cancel` becomes true. Returns the exit status success and the stderr tail.
pub fn run_streaming(cmd: Command, cancel: &Arc<AtomicBool>, on_line: impl FnMut(&str)) -> Result<(bool, String), YtError> {
    run_listed(&TOOLS, cmd, cancel, on_line)
}

fn run_listed(tools: &Mutex<Tools>, mut cmd: Command, cancel: &Arc<AtomicBool>, mut on_line: impl FnMut(&str)) -> Result<(bool, String), YtError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let (mut child, _listed) = {
        let mut t = tools.lock().unwrap_or_else(PoisonError::into_inner);
        if t.closing || cancel.load(Ordering::Relaxed) {
            return Err(YtError::Cancelled);
        }
        let child = cmd.spawn().map_err(|e| YtError::Msg(format!("could not start the tool: {e}")))?;
        let pid = child.id();
        t.pids.push(pid);
        (child, Listed { tools, pid })
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
    let mut handles = Vec::new();
    if let Some(o) = stdout {
        let tx = tx.clone();
        handles.push(std::thread::spawn(move || {
            for l in BufReader::new(o).lines().map_while(Result::ok) {
                let _ = tx.send((false, l));
            }
        }));
    }
    if let Some(e) = stderr {
        let tx = tx.clone();
        handles.push(std::thread::spawn(move || {
            for l in BufReader::new(e).lines().map_while(Result::ok) {
                let _ = tx.send((true, l));
            }
        }));
    }
    drop(tx);
    let mut err_tail: Vec<String> = Vec::new();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(150)) {
            Ok((is_err, l)) => {
                if is_err {
                    err_tail.push(l.clone());
                    if err_tail.len() > 40 {
                        err_tail.remove(0);
                    }
                }
                on_line(&l);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if cancel.load(Ordering::Relaxed) {
            kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            return Err(YtError::Cancelled);
        }
    }
    for h in handles {
        let _ = h.join();
    }
    let status = child.wait().map_err(|e| YtError::Msg(e.to_string()))?;
    Ok((status.success(), err_tail.join("\n")))
}

/// Direct-download the original MP4. Returns the final file path.
pub fn download(
    exe: &Path,
    ffmpeg: Option<&Path>,
    url: &str,
    dest_dir: &Path,
    extra: &[String],
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(Progress, f64, f64),
    mut on_line: impl FnMut(&str),
) -> Result<PathBuf, YtError> {
    if !valid_url(url) {
        return Err(YtError::Msg("That does not look like a web address.".into()));
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| YtError::Msg(format!("cannot create {}: {e}", dest_dir.display())))?;
    let mut c = base_command(exe);
    with_ffmpeg(&mut c, ffmpeg);
    c.args(download_args(url, dest_dir, extra));
    let mut file: Option<PathBuf> = None;
    let mut tracker = Tracker::new();
    let (ok, err) = run_streaming(c, cancel, |l| {
        if let Some(p) = parse_progress(l) {
            let (overall, eta) = tracker.update(&p);
            on_progress(p, overall, eta);
        } else if let Some(s) = l.trim().strip_prefix("RKS|") {
            tracker.set_streams(s.split('-').next().unwrap_or("").split('+').count());
        } else if let Some(f) = l.trim().strip_prefix("RKF|") {
            file = Some(PathBuf::from(f.trim()));
        } else {
            on_line(l);
        }
    })?;
    if !ok {
        return Err(YtError::Msg(last_error(&err)));
    }
    let f = file.ok_or_else(|| YtError::Msg("download finished but the file could not be located".into()))?;
    if !f.is_file() {
        return Err(YtError::Msg(format!("expected file is missing: {}", f.display())));
    }
    Ok(f)
}

/// Save one caption track as an `.srt` named `<stem>.<lang>.srt` in `dest_dir` (only that track: never the
/// machine translations, which YouTube rate-limits). Returns its path.
pub fn download_srt(
    exe: &Path,
    ffmpeg: Option<&Path>,
    url: &str,
    track: &CaptionTrack,
    dest_dir: &Path,
    stem: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<PathBuf, YtError> {
    let mut c = base_command(exe);
    with_ffmpeg(&mut c, ffmpeg);
    c.args(["--skip-download", "--write-subs"]);
    if track.auto {
        c.arg("--write-auto-subs");
    }
    c.arg("--sub-langs").arg(&track.lang).args(["--convert-subs", "srt", "--windows-filenames"]).arg("-P").arg(dest_dir);
    // the stem is a title: a % in it must not be read as a template field
    c.arg("-o").arg(format!("{}.%(ext)s", stem.replace('%', "%%")));
    c.arg(url.trim());
    let (ok, err) = run_streaming(c, cancel, |_| {})?;
    if !ok {
        return Err(YtError::Msg(last_error(&err)));
    }
    let prefix = format!("{stem}.");
    std::fs::read_dir(dest_dir)
        .map_err(|e| YtError::Msg(e.to_string()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".srt")))
        .ok_or_else(|| YtError::Msg("YouTube did not give the subtitles".into()))
}

/// Fetch one caption track as json3 into `dest_dir` (named `<id>.<lang>.json3`). Returns its path.
pub fn download_captions(exe: &Path, url: &str, track: &CaptionTrack, video_id: &str, dest_dir: &Path, cancel: &Arc<AtomicBool>) -> Result<PathBuf, YtError> {
    std::fs::create_dir_all(dest_dir).map_err(|e| YtError::Msg(e.to_string()))?;
    let mut c = base_command(exe);
    c.args(["--skip-download", "--write-subs", "--write-auto-subs", "--sub-langs"]).arg(&track.lang);
    c.args(["--sub-format", "json3/vtt/srt"]).arg("-P").arg(dest_dir).arg("-o").arg(format!("{}.%(ext)s", crate::paths::safe_name(video_id)));
    c.arg(url.trim());
    let (ok, err) = run_streaming(c, cancel, |_| {})?;
    if !ok {
        return Err(YtError::Msg(last_error(&err)));
    }
    let prefix = format!("{}.", crate::paths::safe_name(video_id));
    let mut found: Vec<PathBuf> = std::fs::read_dir(dest_dir)
        .map_err(|e| YtError::Msg(e.to_string()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && (n.ends_with(".json3") || n.ends_with(".vtt") || n.ends_with(".srt")))
        })
        .collect();
    // json3 first (word-level timing), then vtt, then srt
    found.sort_by_key(|p| match p.extension().and_then(|e| e.to_str()) {
        Some("json3") => 0,
        Some("vtt") => 1,
        _ => 2,
    });
    found.into_iter().next().ok_or_else(|| YtError::Msg("no captions were available for this video".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_parses() {
        let p = parse_progress("RKP|500|1000|NA|2048.5|12").unwrap();
        assert_eq!(p.percent, 50.0);
        assert_eq!(p.speed, 2048.5);
        assert!(parse_progress("[download] 5%").is_none());
        let q = parse_progress("RKP|10|NA|100|NA|NA").unwrap();
        assert_eq!(q.total, 100.0);
        let h = parse_progress("RKP|1024|NA|99999|123.0|NA|40|367").unwrap();
        assert_eq!((h.frag_index, h.frag_count), (40.0, 367.0));
        let mut tr = Tracker::new();
        tr.set_streams(2);
        assert!((tr.update(&Progress { frag_index: 183.0, frag_count: 367.0, ..Default::default() }).0 - 24.9).abs() < 0.5);
        tr.update(&Progress { frag_index: 360.0, frag_count: 367.0, ..Default::default() });
        // second stream starts: progress continues past 50%
        assert!(tr.update(&Progress { frag_index: 10.0, frag_count: 100.0, ..Default::default() }).0 > 50.0);
    }

    #[test]
    fn url_validation() {
        assert!(valid_url("https://www.youtube.com/watch?v=abc"));
        assert!(!valid_url("ftp://x"));
        assert!(!valid_url("https://a b"));
        assert!(!valid_url("--exec calc"));
    }

    #[test]
    fn args_are_direct_mp4() {
        let a = download_args("https://youtu.be/x", Path::new("D:/p/Master Videos"), &[]);
        assert!(a.iter().any(|x| x == FORMAT_SELECTOR));
        assert!(a.windows(2).any(|w| w[0] == "--merge-output-format" && w[1] == "mp4"));
        assert!(!a.iter().any(|x| x.contains("recode") || x.contains("--postprocessor")));
        assert_eq!(a.last().unwrap(), "https://youtu.be/x");
    }

    /// Not a test by itself: the programs the two tests below start. The "launcher" starts a "worker" and waits for it, as
    /// the bundled yt-dlp.exe does; the worker keeps adding to a file while it lives.
    #[test]
    fn stand_in() {
        let (Ok(role), Some(beat)) = (std::env::var("RK_STAND_IN"), std::env::var_os("RK_BEAT")) else { return };
        if role == "launcher" {
            println!("launched");
            let _ = stand_in_command("worker", Path::new(&beat)).status();
        } else {
            // ends by itself, so a failing test leaves nothing behind for long
            for _ in 0..400 {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&beat) {
                    let _ = f.write_all(b".");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }

    fn stand_in_command(role: &str, beat: &Path) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "ytdlp::tests::stand_in", "--nocapture"]).env("RK_STAND_IN", role).env("RK_BEAT", beat);
        c
    }

    fn beats(p: &Path) -> u64 {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }

    fn wait_for_beats(p: &Path) {
        let start = std::time::Instant::now();
        while beats(p) < 3 {
            assert!(start.elapsed().as_secs() < 15, "the stand-in worker never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Whether the program writing `p` is still alive.
    fn still_beating(p: &Path) -> bool {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let before = beats(p);
        std::thread::sleep(std::time::Duration::from_millis(500));
        beats(p) != before
    }

    fn beat_file(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rek-clipper-{name}-{}.beat", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn cancel_ends_the_programs_the_tool_started_and_no_others() {
        let (ours, other) = (beat_file("cancel"), beat_file("bystander"));
        let mut bystander = stand_in_command("worker", &other).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (flag, beat) = (cancel.clone(), ours.clone());
        let run = std::thread::spawn(move || run_streaming(stand_in_command("launcher", &beat), &flag, |_| {}));
        wait_for_beats(&ours);
        wait_for_beats(&other);
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(run.join().unwrap(), Err(YtError::Cancelled)));
        let (worker_alive, bystander_alive) = (still_beating(&ours), still_beating(&other));
        let _ = bystander.kill();
        let _ = bystander.wait();
        assert!(!worker_alive, "the worker carried on after Cancel");
        assert!(bystander_alive, "Cancel ended a program the download did not start");
        let _ = std::fs::remove_file(&ours);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn quitting_ends_running_tools_and_starts_no_more() {
        let beat = beat_file("quit");
        // its own list: closing the app's list would cancel the other tests' tools
        let tools = Arc::new(Mutex::new(Tools::default()));
        let never = Arc::new(AtomicBool::new(false));
        let (list, flag, b) = (tools.clone(), never.clone(), beat.clone());
        let run = std::thread::spawn(move || run_listed(&list, stand_in_command("launcher", &b), &flag, |_| {}));
        wait_for_beats(&beat);
        stop_listed(&tools);
        let ended = run.join().unwrap();
        assert!(!still_beating(&beat), "the worker carried on after quitting");
        assert!(matches!(ended, Ok((false, _))), "the tool reads as having failed: {ended:?}");
        assert!(tools.lock().unwrap().pids.is_empty());
        assert!(matches!(run_listed(&tools, stand_in_command("launcher", &beat), &never, |_| {}), Err(YtError::Cancelled)));
        let _ = std::fs::remove_file(&beat);
    }

    #[test]
    fn info_and_caption_pick() {
        let j = r#"{"id":"abc","title":"T","uploader":"U","duration":61.5,"thumbnail":"http://x/t.jpg","webpage_url":"https://youtu.be/abc",
          "formats":[{"vcodec":"avc1","ext":"mp4","height":1080,"width":1920,"fps":30},{"vcodec":"av01","ext":"mp4","height":2160,"width":3840,"fps":60},{"vcodec":"vp9","ext":"webm","height":4320,"width":7680,"fps":60},{"vcodec":"none","ext":"m4a"}],
          "subtitles":{"en":[{"name":"English"}],"de":[{"name":"German"}]},"automatic_captions":{"en":[{"name":"English (auto)"}],"en-orig":[{"name":"English (Original)"}]}}"#;
        let i = parse_info(j, "x").unwrap();
        assert_eq!((i.width, i.height), (3840, 2160));
        assert_eq!(i.best_label, "2160p60 MP4");
        let c = pick_caption(&i, "en").unwrap();
        assert_eq!((c.lang.as_str(), c.auto), ("en", false));
        let mut i2 = i.clone();
        i2.captions.retain(|c| c.auto);
        assert_eq!(pick_caption(&i2, "en").unwrap().lang, "en-orig");
    }
}
