//! Subtitle and closed-caption tracks inside a video file.
//!
//! `probe` lists them with the bundled ffprobe; `extract` turns one into timed cues with the
//! bundled ffmpeg (text subtitle tracks directly, CEA-608/708 closed captions through ffmpeg's
//! `subcc` filter output). Picture-based subtitles (DVD, Blu-ray) are only listed: they have no text.
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A text subtitle stream (mov_text, SRT, ASS, WebVTT, ...).
    Text,
    /// CEA-608/708 closed captions carried inside the video stream.
    ClosedCaption,
    /// Pictures of text (DVD / Blu-ray subtitles): listed, but not readable as text.
    Image,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackInfo {
    /// Position among the file's subtitle streams (`-map 0:s:N`); 0 for closed captions.
    pub ordinal: usize,
    pub kind: Kind,
    pub codec: String,
    pub language: String,
    pub title: String,
}

impl TrackInfo {
    /// What the track is called in a menu: "English (subtitles)", "Closed captions", ...
    pub fn label(&self) -> String {
        let lang = match self.language.as_str() {
            "" | "und" => String::new(),
            "eng" | "en" => "English".into(),
            "spa" | "es" => "Spanish".into(),
            "fre" | "fra" | "fr" => "French".into(),
            "ger" | "deu" | "de" => "German".into(),
            other => other.to_string(),
        };
        let what = match self.kind {
            Kind::Text => "subtitles",
            Kind::ClosedCaption => "closed captions",
            Kind::Image => "picture subtitles",
        };
        let mut s = if lang.is_empty() { what.to_string() } else { format!("{lang} ({what})") };
        if !self.title.is_empty() && !s.contains(&self.title) {
            s = format!("{s} - {}", self.title);
        }
        s
    }
    pub fn readable(&self) -> bool {
        self.kind != Kind::Image
    }
}

/// One line of text shown from `start` to `end` (seconds of media time).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn hidden(c: &mut Command) {
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    #[cfg(not(windows))]
    let _ = c;
}

/// The tracks of the ffprobe JSON (`-show_entries stream=...`).
pub fn parse_probe(json: &str) -> Vec<TrackInfo> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut out = Vec::new();
    let mut ordinal = 0usize;
    let mut cc = false;
    for s in v["streams"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        match s["codec_type"].as_str() {
            Some("subtitle") => {
                let codec = s["codec_name"].as_str().unwrap_or("").to_string();
                let kind = if matches!(codec.as_str(), "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub" | "dvb_teletext") {
                    Kind::Image
                } else if matches!(codec.as_str(), "eia_608" | "cc_dec") {
                    Kind::ClosedCaption
                } else {
                    Kind::Text
                };
                out.push(TrackInfo {
                    ordinal,
                    kind,
                    codec,
                    language: s["tags"]["language"].as_str().unwrap_or("").to_string(),
                    title: s["tags"]["title"].as_str().unwrap_or("").to_string(),
                });
                ordinal += 1;
            }
            Some("video") if s["closed_captions"].as_i64() == Some(1) => cc = true,
            _ => {}
        }
    }
    if cc {
        out.push(TrackInfo { ordinal: 0, kind: Kind::ClosedCaption, codec: "cea608/708".into(), language: String::new(), title: String::new() });
    }
    out
}

/// The subtitle and closed-caption tracks of `file`.
pub fn probe(ffprobe: &Path, file: &Path) -> Result<Vec<TrackInfo>, String> {
    let mut c = Command::new(ffprobe);
    c.args(["-v", "error", "-show_entries", "stream=index,codec_type,codec_name,closed_captions:stream_tags=language,title", "-of", "json"])
        .arg(file)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    hidden(&mut c);
    let out = c.output().map_err(|e| format!("could not run ffprobe: {e}"))?;
    if !out.status.success() {
        return Err("ffprobe could not read the file".into());
    }
    Ok(parse_probe(&String::from_utf8_lossy(&out.stdout)))
}

/// `name` as the file name in `movie=<name>`: escaped for the filter's option parser ( ' :) and then
/// again for the filtergraph parser ( ' [ ] , ;), so any file name reaches ffmpeg whole.
fn escape_movie_name(name: &str) -> String {
    let mut option_level = String::new();
    for c in name.chars() {
        if matches!(c, '\\' | '\'' | ':') {
            option_level.push('\\');
        }
        option_level.push(c);
    }
    let mut graph_level = String::new();
    for c in option_level.chars() {
        if matches!(c, '\\' | '\'' | '[' | ']' | ',' | ';') {
            graph_level.push('\\');
        }
        graph_level.push(c);
    }
    graph_level
}

/// Read one track as cues. `cancel` stops ffmpeg (closed captions need the video decoded, which
/// takes a while on long files).
pub fn extract(ffmpeg: &Path, file: &Path, track: &TrackInfo, cancel: &Arc<AtomicBool>) -> Result<Vec<Cue>, String> {
    if !track.readable() {
        return Err("picture-based subtitles have no text to read".into());
    }
    let tmp = std::env::temp_dir().join(format!("rek-subs-{}-{}.srt", std::process::id(), track.ordinal));
    let _ = std::fs::remove_file(&tmp);
    let mut c = Command::new(ffmpeg);
    c.args(["-y", "-hide_banner", "-loglevel", "error"]);
    match (track.kind, track.codec.as_str()) {
        (Kind::ClosedCaption, "cea608/708") => {
            // the captions travel with the video frames: ffmpeg's movie source exposes them as a subtitle stream
            let dir = file.parent().unwrap_or(Path::new("."));
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            c.current_dir(dir).args(["-f", "lavfi", "-i"]).arg(format!("movie={}[out0+subcc]", escape_movie_name(&name))).args(["-map", "0:s:0"]);
        }
        _ => {
            c.arg("-i").arg(file).args(["-map", &format!("0:s:{}", track.ordinal)]);
        }
    }
    c.args(["-c:s", "srt", "-f", "srt"]).arg(&tmp).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    hidden(&mut c);
    let mut child = c.spawn().map_err(|e| format!("could not run ffmpeg: {e}"))?;
    let errs = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut s = String::new();
        if let Some(mut e) = errs {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&tmp);
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let stderr = err_thread.join().unwrap_or_default();
    let text = std::fs::read(&tmp).map(|b| String::from_utf8_lossy(&b).into_owned());
    let _ = std::fs::remove_file(&tmp);
    if !status.success() && text.as_ref().map_or(true, |t| t.trim().is_empty()) {
        return Err(format!("ffmpeg could not read the track: {}", stderr.lines().last().unwrap_or("unknown error")));
    }
    Ok(parse_srt(&text.map_err(|e| e.to_string())?))
}

fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Drop markup from a cue: `<i>`, `<font ...>`, `{\an8}`, and the common HTML entities.
fn clean(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut in_tag, mut in_brace) = (false, false);
    for ch in line.chars() {
        match ch {
            '<' if !in_brace => in_tag = true,
            '>' if in_tag => in_tag = false,
            '{' if !in_tag => in_brace = true,
            '}' if in_brace => in_brace = false,
            c if !in_tag && !in_brace => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&quot;", "\"").trim().to_string()
}

/// Parse SRT text into cues. Empty cues are dropped, and a cue that repeats the previous text right
/// after it (roll-up captions) extends it.
pub fn parse_srt(text: &str) -> Vec<Cue> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out: Vec<Cue> = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines().filter(|l| !l.trim().is_empty()).peekable();
        // skip the cue number
        while let Some(l) = lines.peek() {
            if l.contains("-->") {
                break;
            }
            lines.next();
        }
        let Some(timing) = lines.next() else { continue };
        let Some((a, b)) = timing.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (parse_time(a), parse_time(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let body: Vec<String> = lines.map(clean).filter(|l| !l.is_empty()).collect();
        if body.is_empty() || end <= start {
            continue;
        }
        let text = body.join("\n");
        if let Some(last) = out.last_mut()
            && last.text == text
            && (start - last.end).abs() < 0.05
        {
            last.end = end;
            continue;
        }
        out.push(Cue { start, end, text });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_is_parsed_and_cleaned() {
        let s = "1\r\n00:00:01,000 --> 00:00:03,500\r\n<i>Hello</i> &amp; welcome\r\n{\\an8}second line\r\n\r\n2\r\n00:00:04,000 --> 00:00:05,000\r\nBye\r\n\r\n3\r\n00:00:05,000 --> 00:00:06,000\r\nBye\r\n";
        let c = parse_srt(s);
        assert_eq!(c.len(), 2, "a repeated line extends the cue");
        assert_eq!(c[0].text, "Hello & welcome\nsecond line");
        assert!((c[0].start - 1.0).abs() < 1e-9 && (c[0].end - 3.5).abs() < 1e-9);
        assert!((c[1].end - 6.0).abs() < 1e-9);
    }

    #[test]
    fn bad_srt_is_not_a_crash() {
        assert!(parse_srt("").is_empty());
        assert!(parse_srt("garbage\n\nmore garbage -->").is_empty());
        assert!(parse_srt("1\n00:00:05,000 --> 00:00:01,000\nbackwards\n").is_empty());
    }

    #[test]
    fn probe_lists_subtitle_streams_and_closed_captions() {
        let j = r#"{"streams":[
          {"index":0,"codec_type":"video","codec_name":"h264","closed_captions":1},
          {"index":1,"codec_type":"audio","codec_name":"aac"},
          {"index":2,"codec_type":"subtitle","codec_name":"mov_text","tags":{"language":"eng","title":"SDH"}},
          {"index":3,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle","tags":{"language":"fre"}}]}"#;
        let t = parse_probe(j);
        assert_eq!(t.len(), 3);
        assert_eq!((t[0].ordinal, t[0].kind), (0, Kind::Text));
        assert_eq!(t[0].label(), "English (subtitles) - SDH");
        assert_eq!((t[1].ordinal, t[1].kind, t[1].readable()), (1, Kind::Image, false));
        assert_eq!(t[2].kind, Kind::ClosedCaption);
        assert!(parse_probe("not json").is_empty());
    }

    #[test]
    fn movie_file_names_are_escaped_for_both_parsers() {
        assert_eq!(escape_movie_name("a b.mp4"), "a b.mp4");
        // an apostrophe is escaped once for each parser: \\\'
        assert_eq!(escape_movie_name("it's.mp4"), r"it\\\'s.mp4");
        assert_eq!(escape_movie_name("a,b[1];c.mp4"), r"a\,b\[1\]\;c.mp4");
    }
}
