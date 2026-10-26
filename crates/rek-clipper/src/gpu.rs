//! Which processor the local AI runs on: the graphics cards llama.cpp can see, and the choice of
//! one of them (or the CPU) that the user makes in the AI Transcript Scanner.
use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// A graphics card as `llama-server --list-devices` reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDevice {
    /// llama.cpp's id for it (`Vulkan1`); it can change when cards are added or removed.
    pub id: String,
    pub name: String,
    pub total_mb: u64,
    pub free_mb: u64,
}

/// Where the user wants the AI to run. A card is remembered by name, not by id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Placement {
    /// The card with the most free memory that the model fits in, else the CPU.
    #[default]
    Auto,
    Cpu,
    Device(String),
}

/// What a [`Placement`] comes to on this computer, for one model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Cpu,
    Gpu(GpuDevice),
}

impl Resolved {
    /// For the status line: "AMD Radeon RX 9060 XT" or "CPU".
    pub fn label(&self) -> String {
        match self {
            Resolved::Cpu => "CPU".into(),
            Resolved::Gpu(d) => d.name.clone(),
        }
    }
}

/// Parse the output of `llama-server --list-devices`:
/// `  Vulkan0: NVIDIA GeForce RTX 5060 (7895 MiB, 7127 MiB free)`.
pub fn parse_devices(text: &str) -> Vec<GpuDevice> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((id, rest)) = line.split_once(':') else { continue };
        let id = id.trim();
        // device ids look like `Vulkan0`, `CUDA1`, `ROCm0`; this skips every other line
        if id.is_empty() || id.contains(' ') || !id.chars().last().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let rest = rest.trim();
        let Some(open) = rest.rfind('(') else { continue };
        let Some(close) = rest.rfind(')') else { continue };
        if close < open {
            continue;
        }
        let name = rest[..open].trim().to_string();
        let mut nums = rest[open + 1..close].split(',').map(|p| p.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()));
        let total_mb = nums.next().flatten().unwrap_or(0);
        let free_mb = nums.next().flatten().unwrap_or(total_mb);
        if name.is_empty() {
            continue;
        }
        out.push(GpuDevice { id: id.to_string(), name, total_mb, free_mb });
    }
    out
}

/// The cards llama.cpp sees (empty when it cannot run, or after 20 seconds).
pub fn list_devices(server_exe: &Path) -> Vec<GpuDevice> {
    let Some(dir) = server_exe.parent() else { return Vec::new() };
    let mut c = Command::new(server_exe);
    c.arg("--list-devices").current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(c.output());
    });
    match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(Ok(o)) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push('\n');
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            parse_devices(&text)
        }
        _ => Vec::new(),
    }
}

/// Memory a model needs on the card beyond its file: the context (KV cache) and compute buffers.
const OVERHEAD_MB: u64 = 1500;

fn fits(d: &GpuDevice, model_mb: u64) -> bool {
    d.free_mb >= model_mb + model_mb / 10 + OVERHEAD_MB
}

/// Turn the user's choice into a card or the CPU, for a model of `model_mb`.
pub fn resolve(p: &Placement, devices: &[GpuDevice], model_mb: u64) -> Resolved {
    let auto = || {
        devices
            .iter()
            .filter(|d| fits(d, model_mb))
            .max_by_key(|d| d.free_mb)
            .map(|d| Resolved::Gpu(d.clone()))
            .unwrap_or(Resolved::Cpu)
    };
    match p {
        Placement::Cpu => Resolved::Cpu,
        Placement::Auto => auto(),
        // a card that was chosen is used as told; one that is gone falls back to Auto
        Placement::Device(name) => devices.iter().find(|d| &d.name == name).map(|d| Resolved::Gpu(d.clone())).unwrap_or_else(auto),
    }
}

/// How a model sits on a card, for the model list: "fits", "tight" or "too big".
pub fn fit_note(d: &GpuDevice, model_mb: u64) -> &'static str {
    if fits(d, model_mb) {
        "fits"
    } else if d.total_mb >= model_mb + OVERHEAD_MB / 2 {
        "tight"
    } else {
        "too big"
    }
}

// ------------------------------------------------------------------ saved choice

fn settings_file() -> std::path::PathBuf {
    paths::app_data_dir().join("ai-settings.json")
}

pub fn load_placement() -> Placement {
    std::fs::read_to_string(settings_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_placement(p: &Placement) {
    if let Ok(text) = serde_json::to_string_pretty(p) {
        let path = settings_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

// ------------------------------------------------------------------ editing / rendering card

fn video_file() -> std::path::PathBuf {
    paths::app_data_dir().join("video-gpu.json")
}

/// The graphics card (by name) chosen for editing and rendering; `None` is automatic.
pub fn load_video_adapter() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(video_file()).ok()?).ok()?;
    v.get("adapter").and_then(|a| a.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

pub fn save_video_adapter(name: Option<&str>) {
    let path = video_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let v = match name {
        Some(n) => serde_json::json!({ "adapter": n }),
        None => serde_json::json!({}),
    };
    let _ = std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Available devices:\n  Vulkan0: NVIDIA GeForce RTX 5060 (7895 MiB, 7127 MiB free)\n  Vulkan1: AMD Radeon RX 9060 XT (16304 MiB, 15414 MiB free)\n";

    fn two() -> Vec<GpuDevice> {
        parse_devices(SAMPLE)
    }

    #[test]
    fn parses_the_device_list() {
        let d = two();
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].id.as_str(), d[0].name.as_str(), d[0].total_mb, d[0].free_mb), ("Vulkan0", "NVIDIA GeForce RTX 5060", 7895, 7127));
        assert_eq!((d[1].id.as_str(), d[1].total_mb, d[1].free_mb), ("Vulkan1", 16304, 15414));
        assert!(parse_devices("").is_empty());
        assert!(parse_devices("load_backend: loaded RPC backend from x.dll\nAvailable devices:\n").is_empty());
    }

    #[test]
    fn auto_takes_the_card_with_the_most_free_memory_the_model_fits_in() {
        let d = two();
        assert_eq!(resolve(&Placement::Auto, &d, 5_000).label(), "AMD Radeon RX 9060 XT");
        // 7 GB does not fit the 8 GB card with its overhead, the 16 GB card still does
        assert_eq!(resolve(&Placement::Auto, &d, 7_100).label(), "AMD Radeon RX 9060 XT");
        // nothing fits: the CPU
        assert_eq!(resolve(&Placement::Auto, &d, 20_000), Resolved::Cpu);
        assert_eq!(resolve(&Placement::Auto, &[], 1_000), Resolved::Cpu);
    }

    #[test]
    fn a_chosen_card_is_used_even_when_tight_and_a_missing_one_falls_back() {
        let d = two();
        assert_eq!(resolve(&Placement::Device("NVIDIA GeForce RTX 5060".into()), &d, 7_000).label(), "NVIDIA GeForce RTX 5060");
        assert_eq!(resolve(&Placement::Device("Gone GPU".into()), &d, 5_000).label(), "AMD Radeon RX 9060 XT");
        assert_eq!(resolve(&Placement::Cpu, &d, 100), Resolved::Cpu);
    }

    #[test]
    fn fit_notes() {
        let d = two();
        assert_eq!(fit_note(&d[1], 5_000), "fits");
        assert_eq!(fit_note(&d[0], 7_000), "tight");
        assert_eq!(fit_note(&d[0], 12_000), "too big");
    }

    #[test]
    fn placement_round_trips() {
        for p in [Placement::Auto, Placement::Cpu, Placement::Device("AMD Radeon RX 9060 XT".into())] {
            let back: Placement = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
            assert_eq!(back, p);
        }
    }
}
