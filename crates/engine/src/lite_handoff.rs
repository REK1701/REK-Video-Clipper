//! Send to REK Media Converter Lite: the Clipper side of the hand-off contract
//! (`G:\Programs\REK Media Converter Lite\docs\clipper-handoff-spec.md`, schema `rek.handoff/1`).
//!
//! Clipper writes a job file into Lite's inbox and Lite (open now or later) queues it; Lite never starts it by
//! itself, the user presses Start there. Lite reports back in `status\<id>.status.json`.
//!
//! ```text
//! %LOCALAPPDATA%\REK\HandOff\Lite\          (override: REK_HANDOFF_DIR, as in Lite)
//!     inbox\    <id>.rekjob.json            (+ <id>.project.json, the snapshot, for a timeline)
//!     status\   <id>.status.json            written by Lite
//!     archive\                              Lite moves accepted files here
//! ```
//!
//! - `media.sendToLite`: one media file (a project item, or any file) with the chosen export settings and an optional
//!   trim in seconds. Lite encodes it with ffmpeg.
//! - `export.sendToLite`: a sequence with a snapshot of the project as it is now (unsaved edits included), so later
//!   edits cannot change a queued render. Lite renders it with this program's own exporter.
//! - `openLite: true` on either send also opens the installed Media Converter Lite (unless its running file is fresh), so the job is waiting
//!   in its Queue when its window appears; the result's `lite` says `started`, `alreadyOpen`, `notInstalled` or `failed`.
//! - `export.lite.status`: the jobs sent in this session, with what Lite last reported for each.
//!
//! The settings are this program's own [`ExportSettings`] serialized as they already are (camelCase at the top, snake_case
//! inside `audio` and `effects`), so there is nothing to translate on this side. Files are written atomically (`.tmp`,
//! then rename) and a snapshot is always written before the job file that names it.

use std::collections::BTreeSet;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use filmcraft_export::ExportSettings;
use filmcraft_project::{ItemId, MediaRef, Project};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, Run, always, bad, bool_p, f64_p, has_seq, str_p, u64_p};
use crate::export_tools::{expand_home, output_path_for_name, range_param, sequence_param, settings_from_params};
use crate::{EngineError, Result, Session};

pub const JOB_SCHEMA: &str = "rek.handoff/1";
pub const JOB_SUFFIX: &str = ".rekjob.json";
pub const STATUS_SUFFIX: &str = ".status.json";

/// A job this session handed over (kept in the session, not in the project).
#[derive(Clone, Debug)]
pub struct Sent {
    pub id: String,
    pub label: String,
    /// `"file"` or `"sequence"`.
    pub kind: &'static str,
    pub created_at: String,
    /// The requested output file.
    pub path: String,
}

/// `%LOCALAPPDATA%\REK\HandOff\Lite`, or `REK_HANDOFF_DIR` when that is set (tests, and Lite uses the same override).
pub fn handoff_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("REK_HANDOFF_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(crate::temp_dir);
    base.join("REK").join("HandOff").join("Lite")
}

/// The hand-off folder this session writes to: `Session::lite_root` when set (tests), else [`handoff_root`].
pub fn root_of(s: &Session) -> PathBuf {
    s.lite_root.clone().unwrap_or_else(handoff_root)
}

pub fn inbox_dir(root: &Path) -> PathBuf {
    root.join("inbox")
}

pub fn status_dir(root: &Path) -> PathBuf {
    root.join("status")
}

/// A random version-4 UUID, lowercase and hyphenated. The 128 bits come from the operating system through the
/// randomly keyed hasher the standard library gives every process, mixed with the clock and a counter.
pub fn new_job_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let state = std::collections::hash_map::RandomState::new();
    let word = |salt: u64| {
        let mut h = state.build_hasher();
        h.write_u64(salt);
        h.write_u128(nanos);
        h.write_u64(n);
        h.finish()
    };
    let (a, b) = (word(1), word(2));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_be_bytes());
    bytes[8..].copy_from_slice(&b.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let h: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", h[0..4].concat(), h[4..6].concat(), h[6..8].concat(), h[8..10].concat(), h[10..16].concat())
}

/// Write `bytes` to `dir\name` so a reader never sees half of it: into `name.tmp` first, then a rename.
fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The files of a project that the sequence `seq` plays (nests and sub-clips followed), as `(item, path)` for the ones that
/// are files on disk. Generated media (bars, titles) and media marked offline are not files and are left out.
pub fn sequence_media_files(project: &Project, seq: ItemId) -> Vec<(ItemId, String)> {
    let mut media = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![seq];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(s) = project.sequence(id) else { continue };
        for track in s.video_tracks.iter().chain(s.audio_tracks.iter()) {
            for ti in &track.items {
                if project.sequence(ti.item).is_some() {
                    stack.push(ti.item);
                } else if let Some((m, _, _)) = project.resolve_media(ti.item) {
                    media.insert(m);
                }
            }
        }
    }
    media
        .into_iter()
        .filter_map(|m| match &project.item(m)?.as_media()?.media {
            MediaRef::File { path } => Some((m, path.clone())),
            _ => None,
        })
        .collect()
}

/// What stops a timeline from rendering somewhere else: media that is not at an absolute path, or not there at all.
/// Lite would fail the job with the same list; saying so here saves the round trip.
fn media_problems(project: &Project, seq: ItemId) -> Vec<String> {
    let mut out = Vec::new();
    for (_, path) in sequence_media_files(project, seq) {
        let p = Path::new(&path);
        if !p.is_absolute() {
            out.push(format!("{path} (not an absolute path)"));
        } else if !p.is_file() {
            out.push(format!("{path} (not found)"));
        }
    }
    out
}

fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
    chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or_default(), 0).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn envelope(id: &str, created_at: &str, source: Value, outputs: Vec<Value>) -> Value {
    json!({
        "schema": JOB_SCHEMA,
        "id": id,
        "createdAt": created_at,
        "producer": {"app": "REK Video Clipper", "version": env!("CARGO_PKG_VERSION")},
        "source": source,
        "outputs": outputs,
        // Lite never starts a job on its own; this only says what Clipper asked for
        "options": {"startImmediately": false, "onConflict": "autoRename"},
    })
}

fn settings_value(settings: &ExportSettings, cmd: &str) -> Result<Value> {
    serde_json::to_value(settings).map_err(|e| bad(cmd, format!("settings: {e}")))
}

fn write_job(root: &Path, id: &str, job: &Value) -> Result<PathBuf> {
    let inbox = inbox_dir(root);
    let bytes = serde_json::to_vec_pretty(job).map_err(|e| EngineError::Other(e.to_string()))?;
    write_atomic(&inbox, &format!("{id}{JOB_SUFFIX}"), &bytes).map_err(|e| EngineError::Other(format!("{}: {e}", inbox.display())))?;
    Ok(inbox.join(format!("{id}{JOB_SUFFIX}")))
}

fn stem_of(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `export.sendToLite`: the active (or `sequence`) sequence, with its settings, as a timeline job.
fn send_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "export.sendToLite";
    let seq = sequence_param(s, p, cmd)?;
    let (preset, mut settings) = settings_from_params(s, p, cmd)?;
    if !filmcraft_export::available(settings.format) {
        return Err(EngineError::Other(format!("{} export is not available (no encoder registered)", settings.format.label())));
    }
    let project = s.project.clone();
    let problems = media_problems(&project, seq);
    if !problems.is_empty() {
        return Err(bad(cmd, format!("Media Converter Lite could not find the media this sequence plays: {}", problems.join("; "))));
    }
    let (range, warnings) = range_param(s, &project, seq, p.get("range"), p, cmd)?;
    settings.range = range;
    let name = project.item(seq).map(|i| i.name.clone()).unwrap_or_else(|| "Sequence".into());
    settings.path = output_path_for_name(s, p, &name, &settings);
    let id = new_job_id();
    let created = now_utc();
    let root = root_of(s);
    let snapshot = format!("{id}.project.json");
    let label = str_p(p, "label").map(str::to_string).or_else(|| preset.as_ref().map(|x| x.name.clone())).unwrap_or_else(|| name.clone());
    let job = envelope(
        &id,
        &created,
        json!({"kind": "sequence", "projectFile": snapshot, "sequenceId": seq.0}),
        vec![json!({"label": label, "settings": settings_value(&settings, cmd)?})],
    );
    // the snapshot first: Lite must never see a job whose project is missing
    let inbox = inbox_dir(&root);
    write_atomic(&inbox, &snapshot, project.to_json().as_bytes()).map_err(|e| EngineError::Other(format!("{}: {e}", inbox.display())))?;
    let job_file = match write_job(&root, &id, &job) {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_file(inbox.join(&snapshot));
            return Err(e);
        }
    };
    s.lite_sent.push(Sent { id: id.clone(), label: format!("{name}: {label}"), kind: "sequence", created_at: created, path: settings.path.clone() });
    let mut out = json!({"id": id, "kind": "sequence", "path": settings.path, "jobFile": job_file, "snapshot": inbox.join(&snapshot), "warnings": warnings});
    if let Some(open) = open_after_send(s, p) {
        out["lite"] = json!(open.as_str());
    }
    Ok(out)
}

/// `media.sendToLite`: one file (the `item` of the project's, else `source`) as a flat-file job.
fn send_file(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "media.sendToLite";
    let source = match (u64_p(p, "item"), str_p(p, "source")) {
        (Some(id), _) => {
            let it = s.project.item(ItemId(id)).ok_or_else(|| bad(cmd, format!("no item {id}")))?;
            let clip = it.as_media().ok_or_else(|| bad(cmd, format!("`{}` is not a media item", it.name)))?;
            match &clip.media {
                MediaRef::File { path } if !clip.offline => path.clone(),
                MediaRef::File { .. } => return Err(bad(cmd, format!("`{}` is offline", it.name))),
                _ => return Err(bad(cmd, format!("`{}` is not a file on disk", it.name))),
            }
        }
        (None, Some(src)) => expand_home(src),
        (None, None) => return Err(bad(cmd, "need `item` (a media item) or `source` (a file)")),
    };
    let source_path = std::path::absolute(&source).map_err(|e| bad(cmd, format!("{source}: {e}")))?;
    if !source_path.is_file() {
        return Err(bad(cmd, format!("source file not found: {}", source_path.display())));
    }
    let (preset, mut settings) = settings_from_params(s, p, cmd)?;
    if !filmcraft_export::available(settings.format) {
        return Err(EngineError::Other(format!("{} export is not available (no encoder registered)", settings.format.label())));
    }
    // a file job is trimmed by the top-level `trim`; the sequence range does not apply
    settings.range = None;
    let trim = match (f64_p(p, "startSeconds"), f64_p(p, "endSeconds")) {
        (None, None) => None,
        (a, b) => {
            let (a, b) = (a.unwrap_or(0.0), b);
            if !a.is_finite() || a < 0.0 || b.is_some_and(|b| !b.is_finite() || b <= a) {
                return Err(bad(cmd, "trim: startSeconds must be 0 or more and endSeconds after it"));
            }
            Some(match b {
                Some(b) => json!({"startSeconds": a, "endSeconds": b}),
                None => json!({"startSeconds": a}),
            })
        }
    };
    let stem = stem_of(&source_path.to_string_lossy());
    settings.path = output_path_for_name(s, p, &stem, &settings);
    let out = std::path::absolute(&settings.path).unwrap_or_else(|_| PathBuf::from(&settings.path));
    if out == source_path {
        return Err(bad(cmd, "the output would overwrite the source file: choose another folder or name"));
    }
    let id = new_job_id();
    let created = now_utc();
    let root = root_of(s);
    let label =
        str_p(p, "label").map(str::to_string).or_else(|| preset.as_ref().map(|x| x.name.clone())).unwrap_or_else(|| settings.format.label().to_string());
    let mut job =
        envelope(&id, &created, json!({"kind": "file", "path": source_path}), vec![json!({"label": label, "settings": settings_value(&settings, cmd)?})]);
    if let Some(t) = trim {
        job["trim"] = t;
    }
    let job_file = write_job(&root, &id, &job)?;
    let shown = source_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    s.lite_sent.push(Sent { id: id.clone(), label: format!("{shown}: {label}"), kind: "file", created_at: created, path: settings.path.clone() });
    let mut out = json!({"id": id, "kind": "file", "source": source_path, "path": settings.path, "jobFile": job_file});
    if let Some(open) = open_after_send(s, p) {
        out["lite"] = json!(open.as_str());
    }
    Ok(out)
}

/// What Lite last wrote for job `id` (None until it has picked the job up).
pub fn read_status(root: &Path, id: &str) -> Option<Value> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    let text = std::fs::read_to_string(status_dir(root).join(format!("{id}{STATUS_SUFFIX}"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// A job's state once Lite has reported on it; `"sent"` while its job file is still in the inbox, `"waiting"` once Lite
/// moved it to its archive but has not reported.
pub fn state_of(root: &Path, id: &str, status: Option<&Value>) -> String {
    if let Some(st) = status.and_then(|v| v["state"].as_str()) {
        return st.to_string();
    }
    if inbox_dir(root).join(format!("{id}{JOB_SUFFIX}")).is_file() { "sent".into() } else { "waiting".into() }
}

fn status(s: &mut Session, p: &Value) -> Result<Value> {
    let root = root_of(s);
    let only = str_p(p, "id");
    let jobs: Vec<Value> = s
        .lite_sent
        .iter()
        .filter(|j| only.is_none_or(|id| j.id == id))
        .map(|j| {
            let st = read_status(&root, &j.id);
            json!({"id": j.id, "label": j.label, "kind": j.kind, "sentAt": j.created_at, "path": j.path, "state": state_of(&root, &j.id, st.as_ref()), "status": st})
        })
        .collect();
    if let Some(id) = only
        && jobs.is_empty()
    {
        // not sent from this session (or before a restart): still readable
        let st = read_status(&root, id);
        if st.is_some() {
            return Ok(json!({"inbox": inbox_dir(&root), "jobs": [{"id": id, "state": state_of(&root, id, st.as_ref()), "status": st}]}));
        }
    }
    Ok(json!({"inbox": inbox_dir(&root), "jobs": jobs}))
}

/// The jobs sent in this session that Lite has not finished with, so a window can keep refreshing while any is open.
pub fn any_open(s: &Session) -> bool {
    let root = root_of(s);
    s.lite_sent.iter().any(|j| {
        let st = read_status(&root, &j.id);
        !matches!(state_of(&root, &j.id, st.as_ref()).as_str(), "done" | "failed" | "canceled" | "rejected")
    })
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    fn spec(id: &'static str, label: &'static str, params: &'static str, enabled: fn(&Session) -> std::result::Result<(), String>, run: Run) -> CommandSpec {
        CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal: false }
    }
    vec![
        spec(
            "export.sendToLite",
            "Send Sequence to Media Converter Lite",
            r#"{…settings params,"path":str|dir?,"sequence":id?,"range":range?,"label":str?,"openLite":bool?}"#,
            has_seq,
            send_sequence,
        ),
        spec(
            "media.sendToLite",
            "Send File to Media Converter Lite",
            r#"{"item":id?|"source":str?,"startSeconds":num?,"endSeconds":num?,"label":str?,"openLite":bool?,…settings params,"path":str|dir?}"#,
            always,
            send_file,
        ),
        spec("export.lite.status", "Media Converter Lite Jobs", r#"{"id":str?}"#, always, status),
    ]
}

// ---- opening Media Converter Lite -----------------------------------------------------------------------------------------

/// The name of Lite's program file as its installer writes it.
pub const LITE_EXE: &str = "REK Media Converter Lite.exe";

/// What opening Lite came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiteOpen {
    /// Lite was not running and has been started; it scans its inbox as it starts.
    Started,
    /// Lite is already running; it picks the job up on its next scan.
    AlreadyOpen,
    /// No installed Lite was found (the job waits in its inbox).
    NotInstalled,
    /// Lite is installed but could not be started.
    Failed,
}

impl LiteOpen {
    pub fn as_str(self) -> &'static str {
        match self {
            LiteOpen::Started => "started",
            LiteOpen::AlreadyOpen => "alreadyOpen",
            LiteOpen::NotInstalled => "notInstalled",
            LiteOpen::Failed => "failed",
        }
    }
}

/// The file Lite rewrites every couple of seconds while it is open, in the hand-off folder. It is how this program tells that Lite
/// is running: by looking at the file's time, not by starting a helper program or asking Windows for the list of processes.
pub const RUNNING_FILE: &str = "lite-running.json";

/// How old the running file may be before Lite counts as closed (it is rewritten about every 2 seconds).
const RUNNING_FRESH: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether Lite has said it is open lately (see [`RUNNING_FILE`]).
pub fn lite_running(root: &Path) -> bool {
    let Ok(modified) = std::fs::metadata(root.join(RUNNING_FILE)).and_then(|m| m.modified()) else { return false };
    match modified.elapsed() {
        Ok(age) => age < RUNNING_FRESH,
        Err(_) => true, // stamped a moment ahead of this clock
    }
}

/// Lite's program: `REK_LITE_EXE` when set (tests, or a Lite kept somewhere else), else the installed one. The installer always puts
/// it in `Program Files\REK Media Converter Lite`; an older per-user install under `%LOCALAPPDATA%\Programs` is also found.
pub fn lite_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("REK_LITE_EXE").filter(|p| !p.is_empty()).map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    let mut places: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432"] {
        if let Some(d) = std::env::var_os(var).filter(|d| !d.is_empty()) {
            places.push(PathBuf::from(d).join("REK Media Converter Lite").join(LITE_EXE));
        }
    }
    if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()) {
        places.push(PathBuf::from(d).join("Programs").join("REK Media Converter Lite").join(LITE_EXE));
    }
    places.into_iter().find(|p| p.is_file())
}

/// Starts `exe` unless Lite has said it is already open (see [`lite_running`]).
pub fn open_exe(exe: &Path, root: &Path) -> LiteOpen {
    if lite_running(root) {
        return LiteOpen::AlreadyOpen;
    }
    let mut c = std::process::Command::new(exe);
    if let Some(dir) = exe.parent() {
        c.current_dir(dir);
    }
    match c.spawn() {
        Ok(_) => LiteOpen::Started,
        Err(_) => LiteOpen::Failed,
    }
}

/// Opens the installed Media Converter Lite (see [`LiteOpen`]); `root` is the hand-off folder.
pub fn open_lite(root: &Path) -> LiteOpen {
    match lite_exe() {
        Some(exe) => open_exe(&exe, root),
        None => LiteOpen::NotInstalled,
    }
}

/// What the person is told after a send, given what [`open_lite`] came to (`""` when Lite was not asked to open).
pub fn lite_note(open: &str) -> &'static str {
    match open {
        "started" => "Opening Media Converter Lite: the job is in its Queue; press Start there.",
        "alreadyOpen" => "The job is in Media Converter Lite's Queue; press Start there.",
        "notInstalled" => "Media Converter Lite is not installed on this computer. The job waits in its inbox until it is opened.",
        "failed" => "Media Converter Lite could not be started. The job waits in its inbox until it is opened.",
        _ => "",
    }
}

/// The `openLite` flag of the send commands: the person's own clicks open Lite; scripts and tests do not unless they ask.
fn open_after_send(s: &Session, p: &Value) -> Option<LiteOpen> {
    // a session with its own hand-off folder (tests) never starts a real program
    (bool_p(p, "openLite") == Some(true) && s.lite_root.is_none()).then(|| open_lite(&root_of(s)))
}
