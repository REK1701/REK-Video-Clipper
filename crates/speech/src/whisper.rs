//! Whisper speech recognition in pure Rust (candle, CPU).
//!
//! Transcription follows the procedure described with the model, on windows of up to 30 seconds:
//!
//! 0. The clip is cut into windows at its quietest moments, so no word is split ([`plan_windows`]),
//!    and several windows are decoded together ([`BATCH`]): the decoder's time per token is mostly
//!    fixed per operation, so four windows cost little more than one.
//! 1. The whole clip's log-mel spectrogram is computed once ([`crate::mel`]), padded with 30 s of
//!    silence. Each window's 3000 frames are encoded (a short window is padded with silence).
//! 2. **Language**: unless given, the first window's decoder logits after `<|startoftranscript|>`
//!    are compared over the language tokens and the most likely language is used.
//! 3. **Decoding** is greedy with timestamp tokens: the first token must be a timestamp (≤ 1 s),
//!    timestamps come in pairs and never go backwards, timestamps win whenever their summed
//!    probability beats the best text token, and special tokens are suppressed. Windows whose
//!    `<|nospeech|>` probability exceeds 0.6 while the text is improbable are skipped. A loop
//!    guard stops a window that keeps repeating itself.
//! 4. The whole decoded text of the window is kept (the window ends in a pause).
//! 5. **Word timestamps**: the window's text tokens are run once more through the decoder
//!    (`<|notimestamps|>` prompt) and the cross-attention logits of the model's alignment heads
//!    (`generation_config.json`; default: every head of the second half of the decoder) are
//!    softmaxed over the window's audio frames, standardised per token, median-filtered (width 7)
//!    and averaged; dynamic time warping through the negated matrix gives each token's start frame
//!    (20 ms resolution). Tokens are grouped into words at spaces, punctuation joins its word.
//!
//! 6. Word bounds are tightened past silent frames ([`crate::vad`]), so pauses stay pauses.
//!
//! Optional speaker labelling runs afterwards ([`crate::diarize`]).

mod align;
mod model;
pub mod tokenizer;

use std::path::Path;
use std::sync::Mutex;

use candle_core::Tensor;
use filmcraft_project::{Transcript, Word};

use crate::{Options, ProgressFn, SpeechError, Transcriber, sample_tick};
use model::{Config, Model};
use tokenizer::Tokenizer;

/// Mel frames per window (30 s).
const N_FRAMES: usize = 3000;
const SAMPLES_PER_FRAME: usize = crate::mel::HOP;
const MAX_TOKENS: usize = 224;
/// More than the total alignment heads in any published Whisper architecture.
const MAX_ALIGNMENT_HEADS: usize = 4_096;

/// Windows decoded together. More is faster per window until the memory they hold (about 170 MB each
/// in the small model, and the encoder's attention while it runs) starts to matter.
const BATCH: usize = 4;
/// Most tokens of a prompt: with the three that start the transcript and up to 224 sampled, the
/// decoder's 448 positions are never reached.
const MAX_PROMPT_TOKENS: usize = 150;
/// A window is cut at the quietest moment between this many frames (20 s) and a full window.
const MIN_WINDOW_FRAMES: usize = 2_000;
/// The quiet moment is judged over this many frames (0.3 s).
const QUIET_SPAN: usize = 30;

/// A window with fewer voiced 10 ms frames than this (0.3 s) is not decoded: there is nothing in it to say.
const MIN_VOICED_FRAMES: usize = 30;

/// What Whisper writes for sound that is not speech: nothing readable, a note, or a tag in brackets (`[Music]`,
/// `(applause)`, `*laughs*`, `♪ ♪`; a longer line between notes is sung words, and stays), or the credit line it learned from subtitle files.
fn non_speech_text(said: &str) -> bool {
    let t = said.trim();
    if !t.chars().any(char::is_alphanumeric) {
        return true;
    }
    let lower = t.to_lowercase();
    if lower.contains("amara.org") || lower.starts_with("subtitles by") || lower.starts_with("captions by") || lower.starts_with("subtitled by") {
        return true;
    }
    let tagged =
        |open: char, close: char| t.len() > 1 && t.starts_with(open) && t.ends_with(close) && t.matches(open).count() == if open == close { 2 } else { 1 };
    tagged('[', ']') || tagged('(', ')') || tagged('*', '*') || tagged('{', '}') || (t.contains('♪') && t.split_whitespace().filter(|w| *w != "♪").count() <= 3)
}

/// A line Whisper writes over silence and music because it ended so many of the videos it learned from. It is said
/// for real now and then, so it is dropped only where the evidence for speech is weak (see [`weak_speech`]).
fn stock_phrase(said: &str) -> bool {
    const PHRASES: &[&str] = &[
        "you",
        "thank you",
        "thanks",
        "thank you very much",
        "thanks for watching",
        "thank you for watching",
        "thank you so much for watching",
        "please subscribe",
        "bye",
        "bye bye",
        "goodbye",
        "the end",
        "see you next time",
        "see you in the next video",
        "okay",
        "ok",
        "yeah",
        "so",
        "oh",
        "uh",
        "um",
        "hmm",
        "mm",
        "mhm",
        "i'm sorry",
    ];
    let norm: String = said
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    PHRASES.contains(&norm.as_str())
}

/// The window's decoding gives little reason to believe someone spoke: the model put some of its weight on no speech,
/// or was unsure of every word, or little of the window is voiced.
fn weak_speech(no_speech: f32, avg_logprob: f32, voiced: usize, len: usize) -> bool {
    no_speech > 0.25 || avg_logprob < -0.6 || voiced * 4 < len
}

/// One stretch of the clip decoded as a window: `len` mel frames (10 ms each) from `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    start: usize,
    len: usize,
}

/// Cut `content_frames` of audio into windows of at most 30 s. A window that does not reach the end
/// is cut at the quietest 0.3 s (average level, from `db`, the 10 ms levels of the audio) in its last
/// ten seconds, so the cut falls in a pause and no word is split: the windows are then independent,
/// and can be decoded together.
fn plan_windows(db: &[f32], content_frames: usize) -> Vec<Window> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < content_frames {
        let left = content_frames - start;
        if left <= N_FRAMES {
            out.push(Window { start, len: left });
            break;
        }
        // the quietest stretch whose middle lies in [start + MIN_WINDOW_FRAMES, start + N_FRAMES]
        let (mut best, mut best_level) = (start + N_FRAMES, f32::INFINITY);
        for mid in (start + MIN_WINDOW_FRAMES)..=(start + N_FRAMES) {
            let a = mid.saturating_sub(QUIET_SPAN / 2);
            let b = (a + QUIET_SPAN).min(db.len());
            if a >= b {
                continue;
            }
            let level = db[a..b].iter().sum::<f32>() / (b - a) as f32;
            // later wins a tie: the longer window
            if level <= best_level {
                (best, best_level) = (mid, level);
            }
        }
        out.push(Window { start, len: best - start });
        start = best;
    }
    out
}

fn merr(e: candle_core::Error) -> SpeechError {
    SpeechError::Model(e.to_string())
}

pub struct Whisper {
    id: String,
    model: Mutex<Model>,
    tok: Tokenizer,
    alignment_heads: Vec<(usize, usize)>,
    suppress: Vec<u32>,
    begin_suppress: Vec<u32>,
}

impl Whisper {
    /// Load a model directory (`config.json`, `generation_config.json`, `tokenizer.json`,
    /// `model.safetensors`).
    pub fn load(dir: &Path, id: &str) -> Result<Self, SpeechError> {
        let read = |n: &str| std::fs::read(dir.join(n)).map_err(|e| SpeechError::Model(format!("{}: {e}", dir.join(n).display())));
        let cfg: Config = serde_json::from_slice(&read("config.json")?).map_err(|e| SpeechError::Model(format!("config.json: {e}")))?;
        let gen_cfg: serde_json::Value = serde_json::from_slice(&read("generation_config.json")?).unwrap_or_default();
        let tok = Tokenizer::from_json(&String::from_utf8_lossy(&read("tokenizer.json")?))?;
        let weights = read("model.safetensors")?;
        let alignment_heads = alignment_heads(&cfg, &gen_cfg)?;
        let mut suppress: Vec<u32> =
            gen_cfg["suppress_tokens"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|v| v as u32)).collect()).unwrap_or_default();
        suppress.extend(tok.non_text_specials());
        suppress.sort_unstable();
        suppress.dedup();
        let begin_suppress = gen_cfg["begin_suppress_tokens"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_u64().map(|v| v as u32)).collect())
            .unwrap_or_else(|| vec![220, tok.eot]);
        let model = Model::load(cfg, weights).map_err(merr)?;
        Ok(Self { id: id.to_string(), model: Mutex::new(model), tok, alignment_heads, suppress, begin_suppress })
    }

    pub fn languages(&self) -> Vec<String> {
        self.tok.languages.iter().map(|l| l.0.clone()).collect()
    }

    /// The window's mel frames, 3000 of them: the window's own `len` frames, then silence.
    fn window_mel(mel: &[f32], silence: &[f32], n_mels: usize, frames: usize, w: Window) -> Vec<f32> {
        let mut out = vec![0f32; n_mels * N_FRAMES];
        for m in 0..n_mels {
            let row = &mut out[m * N_FRAMES..(m + 1) * N_FRAMES];
            let n = w.len.min(N_FRAMES).min(frames.saturating_sub(w.start));
            row[..n].copy_from_slice(&mel[m * frames + w.start..m * frames + w.start + n]);
            row[n..].fill(silence.get(m).copied().unwrap_or(0.0));
        }
        out
    }

    fn detect_language(&self, m: &mut Model, xa: &Tensor) -> Result<String, SpeechError> {
        m.decoder.reset();
        let (logits, _) = m.decoder.forward(&[self.tok.sot], xa, false, None).map_err(merr)?;
        let l = Model::last_logits(&logits).map_err(merr)?;
        let best = self.tok.languages.iter().max_by(|a, b| l[a.1 as usize].total_cmp(&l[b.1 as usize])).map(|x| x.0.clone());
        Ok(best.unwrap_or_else(|| "en".into()))
    }

    /// Apply the timestamp rules and suppression to `logits` for the next token after `seq`
    /// (sampled tokens of this window, prompt excluded).
    fn constrain(&self, logits: &mut [f32], seq: &[u32], max_ts: Option<u32>) {
        let tb = self.tok.timestamp_begin as usize;
        let ninf = f32::NEG_INFINITY;
        for &s in &self.suppress {
            if let Some(v) = logits.get_mut(s as usize) {
                *v = ninf;
            }
        }
        if seq.is_empty() {
            for &s in &self.begin_suppress {
                if let Some(v) = logits.get_mut(s as usize) {
                    *v = ninf;
                }
            }
        }
        let last_ts = seq.last().is_some_and(|&t| self.tok.is_timestamp(t));
        let penult_ts = seq.len() < 2 || self.tok.is_timestamp(seq[seq.len() - 2]);
        if last_ts {
            if penult_ts {
                logits[tb..].iter_mut().for_each(|v| *v = ninf);
            } else {
                logits[..self.tok.eot as usize].iter_mut().for_each(|v| *v = ninf);
            }
        }
        if let Some(&last) = seq.iter().rev().find(|&&t| self.tok.is_timestamp(t)) {
            let lim = (if last_ts && !penult_ts { last } else { last + 1 } as usize).min(logits.len());
            logits[tb..lim].iter_mut().for_each(|v| *v = ninf);
        }
        if seq.is_empty() {
            logits[..tb].iter_mut().for_each(|v| *v = ninf);
            if let Some(m) = max_ts {
                let cut = (tb + m as usize + 1).min(logits.len());
                logits[cut..].iter_mut().for_each(|v| *v = ninf);
            }
        }
        // timestamps win when their total probability beats every text token
        let max = logits.iter().copied().fold(ninf, f32::max);
        if max.is_finite() {
            let lse = |s: &[f32]| -> f32 {
                let m = s.iter().copied().fold(ninf, f32::max);
                if !m.is_finite() {
                    return ninf;
                }
                m + s.iter().map(|v| (v - m).exp()).sum::<f32>().ln()
            };
            let ts = lse(&logits[tb..]);
            let best_text = logits[..tb].iter().copied().fold(ninf, f32::max);
            if ts > best_text {
                logits[..tb].iter_mut().for_each(|v| *v = ninf);
            }
        }
    }

    /// Greedy decode of `b` windows together (`xa` is their audio, (b, frames, d)). Returns, for each,
    /// the sampled tokens (no prompt, no end-of-text), the mean log-probability and the no-speech
    /// probability. A window that has ended keeps its place in the batch with a filler token, so every
    /// step is the same shape. `alive` is asked every few steps and stops the decoding when false.
    fn decode_batch(
        &self,
        m: &mut Model,
        xa: &Tensor,
        prompt: &[u32],
        sot_at: usize,
        b: usize,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<(Vec<u32>, f32, f32)>, SpeechError> {
        m.decoder.reset();
        let ids: Vec<u32> = (0..b).flat_map(|_| prompt.iter().copied()).collect();
        let ids = Tensor::from_vec(ids, (b, prompt.len()), &m.device).map_err(merr)?;
        let (logits, _) = m.decoder.forward_ids(&ids, xa, true, None).map_err(merr)?;
        let mut seqs: Vec<Vec<u32>> = vec![Vec::new(); b];
        let mut no_speech = vec![0f32; b];
        let mut cur: Vec<Vec<f32>> = Vec::with_capacity(b);
        for (i, ns) in no_speech.iter_mut().enumerate() {
            // no-speech probability from the start-of-transcript position
            let first = Model::logits_at(&logits, i, sot_at).map_err(merr)?;
            *ns = self.tok.no_speech.map(|t| softmax_at(&first, t as usize)).unwrap_or(0.0);
            cur.push(Model::logits_at(&logits, i, prompt.len() - 1).map_err(merr)?);
        }
        let mut sum_lp = vec![0f32; b];
        let mut done = vec![false; b];
        for step in 0..MAX_TOKENS.min(m.cfg.max_target_positions / 2) {
            if step % 8 == 0 && !alive() {
                return Err(SpeechError::Cancelled);
            }
            let mut next = vec![self.tok.eot; b];
            for i in 0..b {
                if done[i] {
                    continue;
                }
                let lp = log_softmax(&cur[i]);
                self.constrain(&mut cur[i], &seqs[i], Some(50));
                let token = argmax(&cur[i]);
                sum_lp[i] += lp[token as usize];
                if token == self.tok.eot {
                    done[i] = true;
                    continue;
                }
                seqs[i].push(token);
                next[i] = token;
                if repeating(&seqs[i], self.tok.timestamp_begin) {
                    done[i] = true;
                }
            }
            if done.iter().all(|d| *d) {
                break;
            }
            let ids = Tensor::from_vec(next, (b, 1), &m.device).map_err(merr)?;
            let (logits, _) = m.decoder.forward_ids(&ids, xa, true, None).map_err(merr)?;
            for (i, c) in cur.iter_mut().enumerate() {
                if !done[i] {
                    *c = Model::logits_at(&logits, i, 0).map_err(merr)?;
                }
            }
        }
        Ok(seqs.into_iter().zip(sum_lp).zip(no_speech).map(|((seq, lp), ns)| (seq.clone(), lp / (seq.len() + 1) as f32, ns)).collect())
    }
}

fn alignment_heads(cfg: &Config, generation: &serde_json::Value) -> Result<Vec<(usize, usize)>, SpeechError> {
    let bad = |message: &str| SpeechError::Model(format!("generation_config.json: {message}"));
    if let Some(values) = generation["alignment_heads"].as_array().filter(|values| !values.is_empty()) {
        if values.len() > MAX_ALIGNMENT_HEADS {
            return Err(bad("too many alignment heads"));
        }
        return values
            .iter()
            .map(|pair| {
                let layer =
                    pair.get(0).and_then(serde_json::Value::as_u64).and_then(|v| usize::try_from(v).ok()).ok_or_else(|| bad("invalid alignment head"))?;
                let head =
                    pair.get(1).and_then(serde_json::Value::as_u64).and_then(|v| usize::try_from(v).ok()).ok_or_else(|| bad("invalid alignment head"))?;
                if layer >= cfg.decoder_layers || head >= cfg.decoder_attention_heads {
                    return Err(bad("alignment head is outside the decoder architecture"));
                }
                Ok((layer, head))
            })
            .collect();
    }
    let first_layer = cfg.decoder_layers / 2;
    let count = cfg.decoder_layers.saturating_sub(first_layer).checked_mul(cfg.decoder_attention_heads).ok_or_else(|| bad("alignment-head count overflow"))?;
    if count > MAX_ALIGNMENT_HEADS {
        return Err(bad("alignment-head fallback is too large"));
    }
    Ok((first_layer..cfg.decoder_layers).flat_map(|layer| (0..cfg.decoder_attention_heads).map(move |head| (layer, head))).collect())
}

fn softmax_at(x: &[f32], i: usize) -> f32 {
    let m = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let s: f32 = x.iter().map(|v| (v - m).exp()).sum();
    x.get(i).map(|v| (v - m).exp() / s).unwrap_or(0.0)
}

fn log_softmax(x: &[f32]) -> Vec<f32> {
    let m = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let lse = m + x.iter().map(|v| (v - m).exp()).sum::<f32>().ln();
    x.iter().map(|v| v - lse).collect()
}

fn argmax(x: &[f32]) -> u32 {
    let mut best = 0;
    for (i, v) in x.iter().enumerate() {
        if *v > x[best] {
            best = i;
        }
    }
    best as u32
}

/// The tail of `seq` (text tokens) repeats a short pattern many times: a decoding loop.
fn repeating(seq: &[u32], tb: u32) -> bool {
    let text: Vec<u32> = seq.iter().copied().filter(|&t| t < tb).collect();
    for n in 1..=8 {
        let reps = if n == 1 { 12 } else { 5 };
        if text.len() < n * reps {
            continue;
        }
        let tail = &text[text.len() - n * reps..];
        if (1..reps).all(|r| tail[r * n..(r + 1) * n] == tail[..n]) {
            return true;
        }
    }
    false
}

impl Transcriber for Whisper {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn transcribe(&self, audio: &[f32], opts: &Options, progress: ProgressFn) -> Result<Transcript, SpeechError> {
        let mut m = self.model.lock().unwrap_or_else(|e| e.into_inner());
        let n_mels = m.cfg.num_mel_bins;
        let content_frames = audio.len() / SAMPLES_PER_FRAME;
        let mut padded = audio.to_vec();
        padded.extend(std::iter::repeat_n(0.0, N_FRAMES * SAMPLES_PER_FRAME));
        if !progress(0.0, "Analysing audio") {
            return Err(SpeechError::Cancelled);
        }
        let trace = std::env::var_os("FILMCRAFT_SPEECH_TRACE").is_some();
        let clock = std::time::Instant::now();
        let (frames, mel) = crate::mel::log_mel(&padded, n_mels);
        if trace {
            eprintln!("mel {:.3}s", clock.elapsed().as_secs_f64());
        }
        let mut language = opts.language.clone().filter(|l| !l.is_empty() && l != "auto");
        if language.as_deref().is_some_and(|l| self.tok.multilingual() && self.tok.language_token(l).is_none()) {
            return Err(SpeechError::Model(format!("the model does not know the language `{}`", language.unwrap_or_default())));
        }
        let mut words: Vec<Word> = Vec::new();
        let db = crate::vad::frame_db(audio);
        let windows = plan_windows(&db, content_frames);
        // a window with nothing voiced in it is not decoded (Whisper would write "you" for it): it counts as done
        let level = crate::vad::voiced_level(&db);
        let voiced_in = |w: &Window| crate::vad::voiced_frames(&db, level, w.start, w.len);
        let mut done_frames: usize = windows.iter().filter(|w| voiced_in(w) < MIN_VOICED_FRAMES).map(|w| w.len).sum();
        let windows: Vec<Window> = windows.into_iter().filter(|w| voiced_in(w) >= MIN_VOICED_FRAMES).collect();
        // the log-mel value of silence in every bin, from the padding at the end
        let silence: Vec<f32> = (0..n_mels).map(|m| mel.get(m * frames + frames.saturating_sub(1)).copied().unwrap_or(0.0)).collect();
        let batch = std::env::var("FILMCRAFT_SPEECH_BATCH").ok().and_then(|v| v.parse::<usize>().ok()).filter(|b| *b > 0).unwrap_or(BATCH);
        for group in windows.chunks(batch) {
            let frac = done_frames as f32 / content_frames.max(1) as f32;
            if !progress(frac * 0.95, &format!("Transcribing {:.0}%", frac * 100.0)) {
                return Err(SpeechError::Cancelled);
            }
            let b = group.len();
            let mut input = Vec::with_capacity(b * n_mels * N_FRAMES);
            for w in group {
                input.extend(Self::window_mel(&mel, &silence, n_mels, frames, *w));
            }
            let x = Tensor::from_vec(input, (b, n_mels, N_FRAMES), &m.device).map_err(merr)?;
            let xa = m.encoder.forward(&x).map_err(merr)?;
            if trace {
                eprintln!("encode {b} windows {:.3}s", clock.elapsed().as_secs_f64());
            }
            // the prompt text, as what came before: <|startofprev|> and its tokens ahead of the usual start
            let mut prompt = Vec::new();
            if let (Some(text), Some(prev)) = (opts.prompt.as_deref().filter(|t| !t.trim().is_empty()), self.tok.start_of_prev) {
                let ids = self.tok.encode(text, MAX_PROMPT_TOKENS);
                if !ids.is_empty() {
                    prompt.push(prev);
                    prompt.extend(ids);
                }
            }
            let sot_at = prompt.len();
            prompt.push(self.tok.sot);
            if self.tok.multilingual() {
                if language.is_none() {
                    // from the first window
                    language = Some(self.detect_language(&mut m, &xa.narrow(0, 0, 1).map_err(merr)?)?);
                }
                let lang = language.as_deref().unwrap_or("en");
                prompt.push(self.tok.language_token(lang).unwrap_or(self.tok.sot + 1));
                prompt.push(self.tok.transcribe);
            }
            let mut alive = || progress(frac * 0.95, "Transcribing");
            let decoded = self.decode_batch(&mut m, &xa, &prompt, sot_at, b, &mut alive)?;
            if trace {
                eprintln!("decode {:?} tokens {:.3}s", decoded.iter().map(|d| d.0.len()).collect::<Vec<_>>(), clock.elapsed().as_secs_f64());
            }
            for (i, (w, (toks, avg_lp, no_speech))) in group.iter().zip(decoded).enumerate() {
                let text: Vec<u32> = toks.iter().copied().filter(|&t| t < self.tok.eot).collect();
                // nothing was said: the model's own no-speech call, a sound tag or note, or a stock line over a weak window
                let said = tokenizer::group_words(&self.tok, &text).into_iter().map(|g| g.0).collect::<Vec<_>>().join(" ");
                let weak = weak_speech(no_speech, avg_lp, voiced_in(w), w.len);
                let skip = (no_speech > 0.6 && avg_lp < -1.0) || non_speech_text(&said) || (weak && stock_phrase(&said));
                if !skip && !text.is_empty() {
                    let mut aprompt = prompt.clone();
                    aprompt.push(self.tok.no_timestamps);
                    let xa_i = xa.narrow(0, i, 1).map_err(merr)?;
                    let times = align::align(&mut m, &xa_i, &aprompt, &text, self.tok.eot, &self.alignment_heads, w.len).map_err(merr)?;
                    let offset = w.start * SAMPLES_PER_FRAME;
                    let limit = (w.start + w.len) * SAMPLES_PER_FRAME;
                    for (wtext, r) in tokenizer::group_words(&self.tok, &text) {
                        let (s, e) = (times[r.start].0, times[r.end - 1].1);
                        let a = (offset + s * SAMPLES_PER_FRAME).min(limit);
                        let b = (offset + e * SAMPLES_PER_FRAME).min(limit).max(a);
                        words.push(Word::new(wtext, sample_tick(a as i64), sample_tick(b as i64)));
                    }
                }
                done_frames += w.len;
            }
            if trace {
                eprintln!("align {:.3}s", clock.elapsed().as_secs_f64());
            }
        }
        let mut t = Transcript { language: language.unwrap_or_else(|| "en".into()), source: self.id.clone(), speakers: Vec::new(), words };
        t.normalize();
        // what is left sitting on silence (inside a window that did have speech) is not speech
        crate::vad::drop_unvoiced(audio, &mut t.words);
        crate::vad::tighten_words(audio, &mut t.words);
        if opts.diarize && !t.words.is_empty() {
            if !progress(0.96, "Labelling speakers") {
                return Err(SpeechError::Cancelled);
            }
            let p = crate::diarize::Params { max_speakers: opts.max_speakers, ..Default::default() };
            crate::diarize::diarize(audio, &mut t, &p);
        }
        progress(1.0, "Done");
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(layers: usize, heads: usize) -> Config {
        Config {
            num_mel_bins: 80,
            d_model: 384,
            encoder_layers: 4,
            encoder_attention_heads: 6,
            decoder_layers: layers,
            decoder_attention_heads: heads,
            max_source_positions: 1_500,
            max_target_positions: 448,
            vocab_size: 51_865,
        }
    }

    #[test]
    fn fallback_alignment_heads_are_bounded_before_collection() {
        let error = alignment_heads(&config(usize::MAX, usize::MAX), &serde_json::Value::Null).unwrap_err();
        assert!(error.to_string().contains("alignment-head"));
        assert_eq!(alignment_heads(&config(4, 6), &serde_json::Value::Null).unwrap().len(), 12);
    }

    /// 10 ms levels of speech at -20 dB with a pause (-80 dB) of `pause` frames at each place in `pauses`.
    fn levels(total: usize, pauses: &[(usize, usize)]) -> Vec<f32> {
        let mut db = vec![-20.0; total];
        for &(at, n) in pauses {
            db[at..at + n].fill(-80.0);
        }
        db
    }

    #[test]
    fn windows_are_cut_in_the_pauses() {
        // 80 s of speech with a pause at 24 s and one at 52 s
        let db = levels(8_000, &[(2_400, 40), (5_200, 40)]);
        let w = plan_windows(&db, 8_000);
        let first_cut = w[0].start + w[0].len;
        assert!((2_400..=2_440).contains(&first_cut), "the first cut is inside the pause at 24 s: {w:?}");
        // the windows follow each other and cover everything, none longer than 30 s
        assert_eq!(w.iter().map(|w| w.len).sum::<usize>(), 8_000);
        assert!(w.windows(2).all(|p| p[0].start + p[0].len == p[1].start));
        assert!(w.iter().all(|w| (1..=N_FRAMES).contains(&w.len)), "{w:?}");
        // the second window ends in the second pause
        assert!((5_200..=5_240).contains(&(w[1].start + w[1].len)), "{w:?}");
    }

    #[test]
    fn windows_without_a_pause_are_full_and_a_short_clip_is_one_window() {
        let db = levels(9_000, &[]);
        let w = plan_windows(&db, 9_000);
        assert!(w.iter().all(|w| w.len <= N_FRAMES) && w.iter().map(|w| w.len).sum::<usize>() == 9_000, "{w:?}");
        assert_eq!(plan_windows(&levels(2_999, &[]), 2_999), vec![Window { start: 0, len: 2_999 }]);
        assert_eq!(plan_windows(&levels(3_000, &[]), 3_000), vec![Window { start: 0, len: 3_000 }]);
        assert!(plan_windows(&[], 0).is_empty());
    }

    #[test]
    fn a_short_window_is_padded_with_silence_not_the_next_audio() {
        let (n_mels, frames) = (2, 4_000);
        // bin 0 is 1.0 everywhere, bin 1 is 2.0; silence is -1 / -2
        let mut mel = vec![1.0f32; frames];
        mel.extend(vec![2.0f32; frames]);
        let w = Whisper::window_mel(&mel, &[-1.0, -2.0], n_mels, frames, Window { start: 100, len: 500 });
        assert_eq!(w.len(), n_mels * N_FRAMES);
        assert_eq!((w[0], w[499], w[500], w[N_FRAMES - 1]), (1.0, 1.0, -1.0, -1.0));
        assert_eq!((w[N_FRAMES], w[N_FRAMES + 499], w[N_FRAMES + 500]), (2.0, 2.0, -2.0));
    }

    #[test]
    fn sound_tags_notes_and_credits_are_not_speech() {
        for t in ["", "  ", "♪", "♪ la la ♪", "[Music]", "(applause)", "*laughs*", "...", "Subtitles by the Amara.org community", "Captions by Jo"] {
            assert!(non_speech_text(t), "{t:?}");
        }
        for t in
            ["♪ Amazing grace how sweet the sound ♪", "Hello there.", "He said (quietly) hello.", "[sic] is what he wrote, and", "I like music ♪ a lot", "42"]
        {
            assert!(!non_speech_text(t), "{t:?}");
        }
    }

    #[test]
    fn stock_lines_are_found_whatever_their_punctuation() {
        for t in ["you", "You.", " Thank you. ", "Thanks for watching!", "Bye-bye.", "Okay?"] {
            assert!(stock_phrase(t), "{t:?}");
        }
        assert!(stock_phrase("bye bye") && stock_phrase("Bye-bye."));
        for t in ["you know what", "thank you for the offering", "", "Okay, so we start with Genesis"] {
            assert!(!stock_phrase(t), "{t:?}");
        }
    }

    #[test]
    fn weak_speech_is_a_low_voiced_share_or_an_unsure_model() {
        assert!(weak_speech(0.5, -0.2, 300, 300), "the model leans to no speech");
        assert!(weak_speech(0.05, -0.9, 300, 300), "unsure of every word");
        assert!(weak_speech(0.05, -0.2, 20, 300), "almost nothing voiced");
        assert!(!weak_speech(0.05, -0.2, 200, 300), "a good, voiced window");
    }

    #[test]
    fn repetition_guard() {
        let tb = 1000;
        assert!(repeating(&[5; 12], tb));
        assert!(!repeating(&[5, 5, 5, 6, 7, 8], tb));
        let mut s = Vec::new();
        for _ in 0..5 {
            s.extend([1, 2, 3]);
        }
        assert!(repeating(&s, tb));
        assert!(!repeating(&[1, 2, 3, 4, 5, 6, 7], tb));
    }
}
