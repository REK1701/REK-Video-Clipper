//! Locating bundled tools and the shared REK folders. Never uses a build-time path.
use std::path::{Path, PathBuf};

/// `rel` looked for in `start` and up to `levels` parents, nearest first.
pub fn find_upwards(start: &Path, rel: &str, levels: usize) -> Option<PathBuf> {
    let mut dir = Some(start);
    for _ in 0..=levels {
        let d = dir?;
        let c = d.join(rel);
        if c.exists() {
            return Some(c);
        }
        dir = d.parent();
    }
    None
}

/// `rel` beside the running program (installed app) or above it (dev build under `target\debug`).
pub fn find_beside_exe(rel: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    find_upwards(exe.parent()?, rel, 10)
}

/// `%APPDATA%\REK App Shared` (Roaming) -- shared by all REK programs.
pub fn shared_root() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("REK App Shared")
}

/// The folder every REK program looks in for local LLM files (.gguf).
pub fn shared_llm_dir() -> PathBuf {
    shared_root().join("LLM's")
}

/// Per-user settings folder for this app.
pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("REK Video Clipper")
}

/// Tool folder names under the install dir (or the repo's `Installer\payload` in a dev build).
pub fn tool(rel: &str) -> Option<PathBuf> {
    find_beside_exe(&format!("tools/{rel}")).or_else(|| find_beside_exe(&format!("Installer/payload/tools/{rel}")))
}

pub fn ffmpeg() -> Option<PathBuf> {
    tool("ffmpeg/ffmpeg.exe")
}
pub fn ffprobe() -> Option<PathBuf> {
    tool("ffmpeg/ffprobe.exe")
}
pub fn ytdlp() -> Option<PathBuf> {
    tool("yt-dlp/yt-dlp.exe")
}
pub fn llama_server() -> Option<PathBuf> {
    tool("llama-server/llama-server.exe")
}

/// Make `p` safe as a file name (Windows rules).
pub fn safe_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    out = out.trim().trim_end_matches('.').to_string();
    if out.is_empty() {
        out = "untitled".into();
    }
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect();
    }
    let upper = out.to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    if reserved.contains(&upper.as_str()) || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT"))) {
        out.push('_');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_names() {
        assert_eq!(safe_name("a/b:c?"), "a_b_c_");
        assert_eq!(safe_name("  "), "untitled");
        assert_eq!(safe_name("CON"), "CON_");
        assert_eq!(safe_name("end."), "end");
    }
    #[test]
    fn shared_dir_name() {
        assert!(shared_llm_dir().ends_with("REK App Shared/LLM's") || shared_llm_dir().to_string_lossy().ends_with("LLM's"));
    }
}
