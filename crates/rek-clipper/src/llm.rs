//! Local AI: run `llama-server` (llama.cpp) on a GGUF from the shared REK LLM folder and use it to
//! find a section/story in a transcript.
//!
//! Timestamp safety: the model only ever sees numbered transcript lines and answers with LINE
//! NUMBERS. Times always come from the transcript's own measured word times, never from the model.
use crate::gpu::Resolved;
use crate::transcript::Transcript;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

// ------------------------------------------------------------------ models

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelFile {
    pub name: String,
    pub path: String,
    pub size_mb: u64,
}

/// Text models (`.gguf`, vision projectors excluded) in the shared LLM folder.
pub fn list_models(dir: &Path) -> Vec<ModelFile> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<ModelFile> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")))
        .filter(|e| !e.file_name().to_string_lossy().to_lowercase().contains("mmproj"))
        .map(|e| ModelFile {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path().to_string_lossy().into_owned(),
            size_mb: e.metadata().map(|m| m.len() / (1024 * 1024)).unwrap_or(0),
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn choice_file() -> std::path::PathBuf {
    crate::paths::app_data_dir().join("llm-model.json")
}

/// The model file name the user chose last, if any.
pub fn load_last_model() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(choice_file()).ok()?).ok()?;
    v.get("model").and_then(|m| m.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

/// Remember the model the user chose, so the next session starts with it.
pub fn save_last_model(name: &str) {
    let path = choice_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, serde_json::json!({ "model": name }).to_string());
}

/// The model to start with: the one chosen last time if it is still there, else [`default_model`].
pub fn starting_model<'a>(models: &'a [ModelFile], last: Option<&str>) -> Option<&'a ModelFile> {
    last.and_then(|n| models.iter().find(|m| m.name == n)).or_else(|| default_model(models))
}

/// The model to select when none was chosen yet (or the chosen one is gone): the Gemma-4 E4B file the user chose for this app if present,
/// else the first Gemma, else the first model.
pub fn default_model(models: &[ModelFile]) -> Option<&ModelFile> {
    let l = |m: &ModelFile| m.name.to_lowercase();
    models
        .iter()
        .find(|m| l(m).contains("gemma-4-e4b-uncensored"))
        .or_else(|| models.iter().find(|m| l(m).contains("gemma-4-e4b")))
        .or_else(|| models.iter().find(|m| l(m).contains("gemma")))
        .or_else(|| models.first())
}

// ------------------------------------------------------------------ server

pub struct LlmServer {
    child: Option<Child>,
    pub port: u16,
    pub key: String,
    pub model: String,
    pub n_ctx: u32,
    /// What it runs on: a card's name, or "CPU".
    pub device: String,
}

pub fn server_args(model: &str, n_ctx: u32, port: u16, key: &str, place: &Resolved) -> Vec<String> {
    let mut a: Vec<String> = ["-m", model, "-ngl", if matches!(place, Resolved::Gpu(_)) { "auto" } else { "0" }].map(String::from).to_vec();
    // name the one card to use (llama.cpp would otherwise spread the model over all of them); the
    // CPU choice keeps every card out of it
    a.push("--device".into());
    a.push(match place {
        Resolved::Gpu(d) => d.id.clone(),
        Resolved::Cpu => "none".into(),
    });
    a.extend(["-np", "1", "-c"].map(String::from));
    a.push(n_ctx.to_string());
    a.extend(["--host", "127.0.0.1", "--port"].map(String::from));
    a.push(port.to_string());
    a.extend(["--api-key".to_string(), key.to_string(), "--no-webui".to_string()]);
    a
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("no free port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut s = String::new();
    for i in 0..4u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(i);
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

fn healthy(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/health")).timeout(Duration::from_secs(2)).call().is_ok()
}

impl LlmServer {
    /// A server that somebody else runs (one started by hand, or a stand-in in a test): talked to, never started or stopped here.
    pub fn external(port: u16, key: &str) -> LlmServer {
        LlmServer { child: None, port, key: key.to_string(), model: String::new(), n_ctx: 0, device: "external".into() }
    }

    /// Start the server on `place` and wait until it is healthy. Falls back to the CPU if a card
    /// fails to start it.
    pub fn start(
        server_exe: &Path,
        model: &Path,
        n_ctx: u32,
        place: &Resolved,
        cancel: &Arc<AtomicBool>,
        mut status: impl FnMut(&str),
    ) -> Result<LlmServer, String> {
        if !server_exe.is_file() {
            return Err("The built-in AI engine (llama-server) is missing from this installation.".into());
        }
        if !model.is_file() {
            return Err(format!("The AI model file was not found:\n{}", model.display()));
        }
        let dir = server_exe.parent().ok_or("bad server path")?;
        let mut last_err = String::new();
        let attempts: Vec<Resolved> = if *place == Resolved::Cpu { vec![Resolved::Cpu] } else { vec![place.clone(), Resolved::Cpu] };
        for attempt in attempts {
            let port = free_port()?;
            let key = random_key();
            status(&format!("Starting the AI engine ({})...", attempt.label()));
            let mut c = Command::new(server_exe);
            c.args(server_args(&model.to_string_lossy(), n_ctx, port, &key, &attempt))
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            c.creation_flags(0x0800_0000);
            let child = c.spawn().map_err(|e| format!("could not start llama-server: {e}"))?;
            let mut srv = LlmServer { child: Some(child), port, key, model: model.to_string_lossy().into_owned(), n_ctx, device: attempt.label() };
            let t0 = Instant::now();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    srv.stop();
                    return Err("cancelled".into());
                }
                if healthy(port) {
                    return Ok(srv);
                }
                if let Some(ch) = srv.child.as_mut()
                    && let Ok(Some(st)) = ch.try_wait()
                {
                    last_err = format!("the AI engine exited early ({st})");
                    break;
                }
                if t0.elapsed() > Duration::from_secs(300) {
                    last_err = "the AI engine took too long to load the model".into();
                    srv.stop();
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            srv.stop();
        }
        Err(last_err)
    }

    pub fn stop(&mut self) {
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }

    /// One non-streaming chat completion; returns the assistant text.
    pub fn chat(&self, system: &str, user: &str, max_tokens: u32, json: bool) -> Result<String, String> {
        chat_at(self.port, &self.key, system, user, max_tokens, json)
    }
}

/// Chat completion against a running server (usable without holding the server object).
pub fn chat_at(port: u16, key: &str, system: &str, user: &str, max_tokens: u32, json: bool) -> Result<String, String> {
    let mut body = serde_json::json!({
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "temperature": 0.2,
        "max_tokens": max_tokens,
        "stream": false,
        "chat_template_kwargs": {"enable_thinking": false}
    });
    if json {
        body["response_format"] = serde_json::json!({"type": "json_object"});
    }
    let resp = ureq::post(&format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .set("Authorization", &format!("Bearer {key}"))
        .timeout(Duration::from_secs(900))
        .send_json(body)
        .map_err(|e| match e {
            ureq::Error::Status(c, r) => format!("AI engine error {c}: {}", r.into_string().unwrap_or_default().chars().take(300).collect::<String>()),
            e => format!("AI engine not reachable: {e}"),
        })?;
    let v: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
    v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(|s| s.to_string()).ok_or_else(|| "the AI engine returned no text".to_string())
}

impl Drop for LlmServer {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------------ section finding

#[derive(Clone, Debug)]
pub struct Chunk {
    /// first/last segment index (inclusive)
    pub first: usize,
    pub last: usize,
    pub text: String,
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Number the transcript lines and split into windows of at most `max_chars`, with ~12% overlap so a
/// story straddling a boundary is still seen whole in one window.
pub fn make_chunks(t: &Transcript, max_chars: usize) -> Vec<Chunk> {
    let lines: Vec<String> = t.segments.iter().enumerate().map(|(i, s)| format!("[{i} @{}] {}\n", clock(s.s), s.text)).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        let mut len = 0;
        while j < lines.len() && (len + lines[j].len() <= max_chars || j == i) {
            len += lines[j].len();
            j += 1;
        }
        out.push(Chunk { first: i, last: j - 1, text: lines[i..j].concat() });
        if j >= lines.len() {
            break;
        }
        let overlap = ((j - i) as f64 * 0.12).ceil() as usize;
        i = (j - overlap).max(i + 1);
    }
    out
}

pub const SYSTEM_FIND: &str = "You help a video editor locate a section of a conversation in a transcript. \
The transcript is a list of numbered lines like \"[12 @3:25] text\" (the number, then the time in the video). \
Find the place(s) that match the user's request. A section must cover the WHOLE conversation or story about the subject: \
start at the line where it is first introduced and end at the line where it wraps up, not just the single line that mentions it. \
Answer ONLY with JSON in this exact shape: \
{\"message\":\"one short friendly sentence for the editor\",\"matches\":[{\"start\":12,\"end\":19,\"title\":\"short title\",\"score\":8,\"reason\":\"one short sentence\"}]}. \
\"start\" and \"end\" are line NUMBERS from the transcript (inclusive). \"score\" is 1-10 for how well it matches. \
Give at most 3 matches, best first. If nothing in this part of the transcript matches, use an empty \"matches\" list. Never invent line numbers.";

pub fn find_user_prompt(request: &str, chunk: &Chunk, n_segments: usize) -> String {
    format!("Request: {}\n\nTranscript lines {}-{} of {} total:\n{}", request.trim(), chunk.first, chunk.last, n_segments.saturating_sub(1), chunk.text)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Match {
    /// segment indices (inclusive)
    pub start_seg: usize,
    pub end_seg: usize,
    /// word indices (inclusive), taken from the transcript
    pub first_word: usize,
    pub last_word: usize,
    /// seconds, measured from the transcript
    pub s: f64,
    pub e: f64,
    pub title: String,
    pub score: f64,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct RawMatch {
    #[serde(default)]
    start: serde_json::Value,
    #[serde(default)]
    end: serde_json::Value,
    #[serde(default)]
    title: String,
    #[serde(default)]
    score: serde_json::Value,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct RawReply {
    #[serde(default)]
    message: String,
    #[serde(default)]
    matches: Vec<RawMatch>,
}

fn as_usize(v: &serde_json::Value) -> Option<usize> {
    match v {
        serde_json::Value::Number(n) => n.as_u64().map(|x| x as usize).or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as usize)),
        serde_json::Value::String(s) => s.trim().trim_start_matches('[').split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok()),
        _ => None,
    }
}

fn as_f64(v: &serde_json::Value) -> f64 {
    match v {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(5.0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(5.0),
        _ => 5.0,
    }
}

/// Pull the JSON object out of a model reply (tolerates code fences / chatter).
pub fn extract_json(text: &str) -> Option<&str> {
    let a = text.find('{')?;
    let b = text.rfind('}')?;
    (b > a).then(|| &text[a..=b])
}

/// Parse one window's reply into validated matches. Line numbers outside the window are dropped.
pub fn parse_reply(reply: &str, chunk: &Chunk, t: &Transcript) -> (String, Vec<Match>) {
    let Some(js) = extract_json(reply) else { return (reply.trim().chars().take(300).collect(), vec![]) };
    let Ok(raw) = serde_json::from_str::<RawReply>(js) else { return (String::new(), vec![]) };
    let mut out = Vec::new();
    for m in raw.matches {
        let (Some(a), Some(b)) = (as_usize(&m.start), as_usize(&m.end)) else { continue };
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a < chunk.first || b > chunk.last || b >= t.segments.len() {
            continue;
        }
        let first_word = t.segments[a].first;
        let last_word = t.segments[b].last;
        let (s, e) = (t.segments[a].s, t.segments[b].e);
        out.push(Match {
            start_seg: a,
            end_seg: b,
            first_word,
            last_word,
            s,
            e,
            title: m.title.trim().chars().take(100).collect(),
            score: as_f64(&m.score).clamp(0.0, 10.0),
            reason: m.reason.trim().chars().take(300).collect(),
        });
    }
    (raw.message.trim().chars().take(300).collect(), out)
}

/// Combine window results: drop heavy overlaps (keep the higher score), best first, top `n`.
pub fn merge_matches(mut all: Vec<Match>, n: usize) -> Vec<Match> {
    all.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then((b.end_seg - b.start_seg).cmp(&(a.end_seg - a.start_seg))));
    let mut kept: Vec<Match> = Vec::new();
    for m in all {
        let dup = kept.iter().any(|k| {
            let lo = k.s.max(m.s);
            let hi = k.e.min(m.e);
            let inter = (hi - lo).max(0.0);
            let shorter = (k.e - k.s).min(m.e - m.s).max(0.001);
            inter / shorter > 0.5
        });
        if !dup {
            kept.push(m);
        }
        if kept.len() >= n {
            break;
        }
    }
    kept
}

/// Ask the model for the sections of `t` that match `request`. `on` receives (percent, message).
/// Returns the model's one-line message and the validated matches (best first, at most 5).
pub fn find_sections(
    port: u16,
    key: &str,
    t: &Transcript,
    request: &str,
    chunk_chars: usize,
    cancel: &Arc<AtomicBool>,
    on: &mut dyn FnMut(f64, &str),
) -> Result<(String, Vec<Match>), String> {
    if t.segments.is_empty() {
        return Err("This transcript is empty.".into());
    }
    let chunks = make_chunks(t, chunk_chars.clamp(2000, 400_000));
    let n = chunks.len();
    let mut all = Vec::new();
    let mut message = String::new();
    for (i, c) in chunks.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        on(5.0 + 90.0 * i as f64 / n as f64, &format!("Reading the transcript ({} of {})...", i + 1, n));
        let user = find_user_prompt(request, c, t.segments.len());
        // one retry: small models occasionally return unparsable text
        for _ in 0..2 {
            let reply = chat_at(port, key, SYSTEM_FIND, &user, 700, true)?;
            if extract_json(&reply).is_some() {
                let (msg, ms) = parse_reply(&reply, c, t);
                if message.is_empty() || !ms.is_empty() && !msg.is_empty() {
                    message = msg;
                }
                all.extend(ms);
                break;
            }
        }
    }
    let matches = merge_matches(all, 5);
    let message = if matches.is_empty() {
        "I could not find that in this video's transcript. Try describing it a different way.".to_string()
    } else if message.is_empty() {
        format!("I found {} possible section{}.", matches.len(), if matches.len() == 1 { "" } else { "s" })
    } else {
        message
    };
    Ok((message, matches))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Word;

    fn transcript(n_words: usize) -> Transcript {
        let words: Vec<Word> = (0..n_words).map(|i| Word { t: format!("word{i}"), s: i as f64, e: i as f64 + 0.9 }).collect();
        Transcript::from_words("en", "x", words)
    }

    #[test]
    fn the_model_chosen_last_time_is_the_one_started_with() {
        let file = |n: &str| ModelFile { name: n.into(), path: n.into(), size_mb: 1 };
        let models = [file("gemma-4-e4b-uncensored.gguf"), file("Qwen3.5-9B.gguf")];
        // no choice yet: the app's default
        assert_eq!(starting_model(&models, None).unwrap().name, "gemma-4-e4b-uncensored.gguf");
        // a choice made earlier wins over the default
        assert_eq!(starting_model(&models, Some("Qwen3.5-9B.gguf")).unwrap().name, "Qwen3.5-9B.gguf");
        // a model that was deleted since falls back to the default
        assert_eq!(starting_model(&models, Some("gone.gguf")).unwrap().name, "gemma-4-e4b-uncensored.gguf");
        assert!(starting_model(&[], Some("Qwen3.5-9B.gguf")).is_none());
    }

    #[test]
    fn chunks_cover_everything_with_overlap() {
        let t = transcript(400);
        let chunks = make_chunks(&t, 600);
        assert!(chunks.len() > 2);
        assert_eq!(chunks[0].first, 0);
        assert_eq!(chunks.last().unwrap().last, t.segments.len() - 1);
        for w in chunks.windows(2) {
            assert!(w[1].first <= w[0].last, "overlap");
            assert!(w[1].first > w[0].first, "progress");
        }
        assert!(chunks[0].text.starts_with("[0 @0:00]"));
    }

    #[test]
    fn reply_parsing_validates_indices_and_uses_transcript_times() {
        let t = transcript(100);
        let chunk = Chunk { first: 0, last: t.segments.len() - 1, text: String::new() };
        let reply = "Sure!\n```json\n{\"message\":\"Found it\",\"matches\":[{\"start\":1,\"end\":2,\"title\":\"A\",\"score\":9,\"reason\":\"r\"},{\"start\":\"[0]\",\"end\":999,\"title\":\"bad\"},{\"start\":3,\"end\":2,\"title\":\"swapped\",\"score\":\"4\"}]}\n```";
        let (msg, m) = parse_reply(reply, &chunk, &t);
        assert_eq!(msg, "Found it");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].start_seg, 1);
        assert_eq!(m[0].s, t.segments[1].s);
        assert_eq!(m[0].e, t.segments[2].e);
        assert_eq!(m[1].title, "swapped");
        assert_eq!((m[1].start_seg, m[1].end_seg), (2, 3));
        assert_eq!(m[1].score, 4.0);
        let (_, none) = parse_reply("I could not find that.", &chunk, &t);
        assert!(none.is_empty());
    }

    #[test]
    fn matches_outside_chunk_are_dropped_and_merge_dedupes() {
        let t = transcript(200);
        let chunk = Chunk { first: 2, last: 4, text: String::new() };
        let (_, m) = parse_reply("{\"matches\":[{\"start\":1,\"end\":3,\"score\":9},{\"start\":2,\"end\":4,\"score\":5}]}", &chunk, &t);
        assert_eq!(m.len(), 1);
        let mk = |a: usize, b: usize, sc: f64| Match {
            start_seg: a,
            end_seg: b,
            first_word: 0,
            last_word: 0,
            s: a as f64 * 10.0,
            e: b as f64 * 10.0 + 9.0,
            title: String::new(),
            score: sc,
            reason: String::new(),
        };
        let merged = merge_matches(vec![mk(0, 3, 6.0), mk(1, 3, 9.0), mk(8, 9, 7.0)], 5);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].score, 9.0);
        assert_eq!(merged[1].start_seg, 8);
    }

    #[test]
    fn model_listing_and_default() {
        let dir = std::env::temp_dir().join(format!("rekllm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["Qwen3.5-9B-Q4_K_M.gguf", "Gemma-4-E4B-Uncensored-HauhauCS-Aggressive-IQ3_M.gguf", "mmproj-gemma4.gguf", "notes.txt"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let m = list_models(&dir);
        assert_eq!(m.len(), 2);
        assert!(default_model(&m).unwrap().name.starts_with("Gemma-4-E4B-Uncensored"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn server_args_bind_localhost_with_key() {
        let card = crate::gpu::GpuDevice { id: "Vulkan1".into(), name: "AMD".into(), total_mb: 16000, free_mb: 15000 };
        let a = server_args("m.gguf", 16384, 5555, "k", &Resolved::Gpu(card));
        assert!(a.join(" ").contains("--device Vulkan1") && a.join(" ").contains("-ngl auto"));
        let j = a.join(" ");
        assert!(j.contains("--host 127.0.0.1") && j.contains("--api-key k") && j.contains("-ngl auto") && j.contains("-c 16384"));
        let cpu = server_args("m", 1, 1, "k", &Resolved::Cpu).join(" ");
        assert!(cpu.contains("-ngl 0") && cpu.contains("--device none"), "{cpu}");
    }
}
