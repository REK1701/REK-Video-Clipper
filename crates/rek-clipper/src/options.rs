//! "Additional Download Options", as in REK Video Downloader: what is saved besides the original MP4.
//! They are remembered between runs in `%APPDATA%\REK Video Clipper\download-options.json`.
use crate::paths;
use crate::transcript::Transcript;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DownloadOptions {
    /// Save the thumbnail as a JPEG next to the video.
    pub save_thumbnail: bool,
    /// Write the video's details into the file and as a `.info.json` next to it.
    pub write_metadata: bool,
    /// Give the file the video's upload date as its created / modified date.
    pub upload_date_as_created: bool,
    /// Save the subtitles as `.srt` files next to the video.
    pub save_subtitles: bool,
    /// Save the transcript as a text file next to the video.
    pub save_transcript_text: bool,
    /// Auto-generated captions count as subtitles for the saved files and the embedding.
    pub include_auto_captions: bool,
    /// Put the subtitles inside the MP4 as a subtitle track (the Source and Program monitors can show them).
    pub embed_subtitles: bool,
    /// Download again over a video that is already in the folder.
    pub overwrite_existing: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            save_thumbnail: false,
            write_metadata: false,
            upload_date_as_created: true,
            save_subtitles: false,
            save_transcript_text: false,
            include_auto_captions: false,
            embed_subtitles: true,
            overwrite_existing: false,
        }
    }
}

fn file() -> PathBuf {
    paths::app_data_dir().join("download-options.json")
}

impl DownloadOptions {
    pub fn load() -> Self {
        std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let path = file();
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, text);
        }
    }

    /// Whether any subtitle track is wanted from yt-dlp itself (saved files and / or embedded).
    pub fn wants_subtitles(&self) -> bool {
        self.save_subtitles || self.embed_subtitles
    }

    /// yt-dlp arguments for these options (added to the download command). Subtitles are not here:
    /// they are fetched and embedded afterwards for the one track the transcript comes from, so a
    /// refused subtitle download (YouTube limits those) can never fail the video download.
    pub fn extra_args(&self) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        let mut push = |s: &[&str]| a.extend(s.iter().map(|x| x.to_string()));
        if self.save_thumbnail {
            push(&["--write-thumbnail", "--convert-thumbnails", "jpg"]);
        }
        if self.write_metadata {
            push(&["--embed-metadata", "--write-info-json"]);
        }
        if self.overwrite_existing {
            push(&["--force-overwrites"]);
        }
        a
    }
}

/// Make `file`'s created and modified dates the video's upload date (`YYYYMMDD`, noon UTC).
pub fn set_file_dates(file: &Path, upload_date: &str) -> Result<(), String> {
    let d = upload_date.trim();
    if d.len() != 8 {
        return Err("no upload date".into());
    }
    let (y, m, day): (i32, u32, u32) =
        (d[0..4].parse().map_err(|_| "bad date")?, d[4..6].parse().map_err(|_| "bad date")?, d[6..8].parse().map_err(|_| "bad date")?);
    let secs = chrono::NaiveDate::from_ymd_opt(y, m, day).and_then(|x| x.and_hms_opt(12, 0, 0)).map(|x| x.and_utc().timestamp()).ok_or("bad date")?;
    let when = if secs >= 0 { std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64) } else { return Err("date before 1970".into()) };
    let f = std::fs::OpenOptions::new().write(true).open(file).map_err(|e| e.to_string())?;
    let times = std::fs::FileTimes::new().set_modified(when);
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(when)
    };
    f.set_times(times).map_err(|e| e.to_string())
}

/// The transcript as a plain text file: one line per caption line, with its start time.
pub fn transcript_text(t: &Transcript) -> String {
    let mut out = String::new();
    for s in &t.segments {
        let secs = s.s.max(0.0) as u64;
        out.push_str(&format!("[{}:{:02}:{:02}] {}\r\n", secs / 3600, (secs / 60) % 60, secs % 60, s.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_downloader() {
        let o = DownloadOptions::default();
        assert!(o.upload_date_as_created && o.embed_subtitles);
        assert!(!o.save_thumbnail && !o.write_metadata && !o.save_subtitles && !o.save_transcript_text && !o.include_auto_captions && !o.overwrite_existing);
        assert!(o.extra_args().is_empty(), "nothing extra is asked of the video download by default");
        assert!(o.wants_subtitles());
    }

    #[test]
    fn each_option_adds_its_flags() {
        let o = DownloadOptions { save_thumbnail: true, write_metadata: true, overwrite_existing: true, ..Default::default() };
        let a = o.extra_args().join(" ");
        for want in ["--write-thumbnail", "--convert-thumbnails jpg", "--embed-metadata", "--write-info-json", "--force-overwrites"] {
            assert!(a.contains(want), "{want} in {a}");
        }
        assert!(!a.contains("sub"), "subtitles are handled separately: {a}");
        assert!(!DownloadOptions { embed_subtitles: false, ..Default::default() }.wants_subtitles());
    }

    #[test]
    fn options_round_trip_and_tolerate_old_files() {
        let o = DownloadOptions { save_thumbnail: true, ..Default::default() };
        let back: DownloadOptions = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
        let partial: DownloadOptions = serde_json::from_str(r#"{"saveThumbnail":true}"#).unwrap();
        assert!(partial.save_thumbnail && partial.embed_subtitles, "missing fields take the defaults");
    }

    #[test]
    fn upload_date_sets_the_file_dates() {
        let p = std::env::temp_dir().join(format!("rekdate-{}.txt", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        set_file_dates(&p, "20200229").unwrap();
        let m = std::fs::metadata(&p).unwrap().modified().unwrap();
        let secs = m.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        assert_eq!(secs, 1_582_977_600, "2020-02-29 12:00 UTC");
        assert!(set_file_dates(&p, "nonsense").is_err());
        let _ = std::fs::remove_file(&p);
    }
}
