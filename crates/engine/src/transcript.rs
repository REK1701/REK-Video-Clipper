//! Text-based editing commands (`transcript.*`): the Text panel ▸ Transcript tab.
//!
//! Transcripts belong to media items (`Project::transcripts`, media time); the sequence transcript
//! is derived from them ([`filmcraft_edit::transcript::sequence_words`]). Words of the sequence
//! transcript are addressed by index (`from`, `to`, inclusive), as `transcript.inspect` lists them.
//!
//! Speech recognition goes through a [`Transcriber`]: [`Session::transcriber`] when a host or a
//! test installed one, else the Whisper model named by `model` from `<data dir>/models` (needs the
//! engine feature `whisper`; without it `transcript.generate` fails with a clear error, and agents
//! can still bring their own transcript with `transcript.set`).

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use filmcraft_edit as edit;
use filmcraft_edit::transcript::{self as tx, CaptionRules, SeqWord};
use filmcraft_project::{CaptionFormat, CaptionTrack, ItemId, ItemKind, TrackId, Transcript};
use filmcraft_speech::{Options, SpeechError, Transcriber};
use filmcraft_time::{TICKS_PER_SECOND, Tick, TimeRange};

use crate::commands::{CommandSpec, always, bad, bool_p, f64_p, has_seq, str_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;
type Enabled = fn(&Session) -> std::result::Result<(), String>;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, enabled: Enabled, run: Run, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled, run, journal }
}

/// Where downloaded speech models live (`<data dir>/models`).
pub fn models_dir() -> Option<std::path::PathBuf> {
    crate::autosave::default_data_dir().map(|d| d.join("models"))
}

/// Speech models that ship with the program: a `models` folder beside it (the installer puts one in the install
/// folder) or, in a dev build, the repo's `Installer Build Files\payload\models`. Used where they are, never copied.
pub fn bundled_models_dir() -> Option<std::path::PathBuf> {
    rek_clipper::paths::find_beside_exe("models").or_else(|| rek_clipper::paths::find_beside_exe("Installer Build Files/payload/models"))
}

/// The folder catalogue model `m` is loaded from: the user's models folder when it has it (a download or an earlier
/// install), else the bundled one, else the user's folder, where a download goes.
fn models_dir_for(m: &filmcraft_speech::models::ModelInfo) -> Option<std::path::PathBuf> {
    let user = models_dir();
    if user.as_ref().is_some_and(|d| filmcraft_speech::models::installed(d, m)) {
        return user;
    }
    bundled_models_dir().filter(|d| filmcraft_speech::models::installed(d, m)).or(user)
}

/// Whether this build can transcribe with Whisper (feature `whisper`).
pub fn speech_available() -> bool {
    filmcraft_speech::available()
}

/// The words of the active sequence's transcript.
pub fn sequence_words(s: &Session) -> Vec<SeqWord> {
    match s.active_sequence() {
        Some(q) => tx::track_words_in(q, &s.project.transcripts, &|i| s.project.sequence(i), chosen_track(s, &Value::Null)),
        None => Vec::new(),
    }
}

/// The words of the transcript of sequence `seq` as plain (text, start, end) in sequence seconds, for something that reads them
/// (the AI Transcript Scanner), from all its audio tracks whichever sequence is open. Empty when `seq` is no sequence or none of
/// its sound is transcribed.
pub fn scan_words(s: &Session, seq: ItemId) -> Vec<(String, f64, f64)> {
    let Some(q) = s.project.sequence(seq) else { return Vec::new() };
    tx::track_words_in(q, &s.project.transcripts, &|i| s.project.sequence(i), None)
        .into_iter()
        .map(|w| (w.text, w.start.seconds(), w.end.seconds().max(w.start.seconds())))
        .collect()
}

/// The first and last word (indices into the active sequence's transcript, as `transcript.select` takes them) that lie within
/// sequence seconds `from..to`: where a section found earlier is now, whatever was edited since. None when no word is there.
pub fn word_span(s: &Session, from: f64, to: f64) -> Option<(usize, usize)> {
    let words = sequence_words(s);
    let first = words.iter().position(|w| w.end.seconds() > from)?;
    let last = words.iter().rposition(|w| w.start.seconds() < to)?;
    (first <= last).then_some((first, last))
}

fn has_transcript(s: &Session) -> std::result::Result<(), String> {
    has_seq(s)?;
    if sequence_words(s).is_empty() { Err("the sequence has no transcript (Transcribe first)".into()) } else { Ok(()) }
}

fn has_transcripts(s: &Session) -> std::result::Result<(), String> {
    if s.project.transcripts.is_empty() { Err("there are no transcripts".into()) } else { Ok(()) }
}

/// Why speech-to-text can't run in this build (no installed transcriber, built without `whisper`).
pub(crate) const NO_SPEECH: &str =
    "speech-to-text is not available in this build (built without the `whisper` feature); import a transcript with transcript.set instead";

/// `transcript.generate` can run: a host installed a transcriber or the build has speech-to-text
/// (#97: it reported enabled and then always failed).
pub(crate) fn can_transcribe(s: &Session) -> std::result::Result<(), String> {
    if s.transcriber.is_some() || speech_available() { Ok(()) } else { Err(NO_SPEECH.into()) }
}

/// `transcript.downloadModel` can run: built with `speech-download` (#98).
fn can_download(_: &Session) -> std::result::Result<(), String> {
    if cfg!(feature = "speech-download") {
        Ok(())
    } else {
        Err("model downloads are not available in this build (built without the `speech-download` feature)".into())
    }
}

/// The audio track (its index in the active sequence) the transcript is of: `track` in `p` (an id; null: all), else the one chosen
/// with `transcript.setTrack`. None: every audio track.
pub fn chosen_track(s: &Session, p: &Value) -> Option<usize> {
    let q = s.active_sequence()?;
    let id = match p.get("track") {
        Some(Value::Null) => return None,
        Some(v) => TrackId(v.as_u64()?),
        None => s.state.transcript_track?,
    };
    q.audio_tracks.iter().position(|t| t.id == id)
}

/// The media item behind a project item (subclips resolve to their parent).
fn media_item(s: &Session, item: ItemId) -> Option<ItemId> {
    s.project.resolve_media(item).map(|(root, _, _)| root)
}

/// The media to transcribe for a project item: the media itself (subclips resolve to their parent); for a nested sequence the
/// media of the enabled clips on its audio tracks, the nests inside it likewise (a transcript belongs to the media, so the
/// words are there for every clip and every nest made of it).
fn media_items(s: &Session, item: ItemId, depth: usize, out: &mut Vec<ItemId>) {
    match s.project.sequence(item) {
        Some(q) if depth < 8 => {
            for it in q.audio_tracks.iter().flat_map(|t| t.items.iter()).filter(|it| it.enabled) {
                media_items(s, it.item, depth + 1, out);
            }
        }
        Some(_) => {}
        None => {
            if let Some(m) = media_item(s, item)
                && !out.contains(&m)
            {
                out.push(m);
            }
        }
    }
}

fn ids_p(p: &Value, k: &str) -> Option<Vec<ItemId>> {
    p.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(ItemId).collect())
}

/// Items to transcribe (nests become the media inside them): `items` / `item`; with `"scope": "sequence"` the media of the active sequence's enabled audio clips
/// (what is selected is left out of it); else the media of the clips selected on the Timeline, else the Project panel
/// selection, else the media of the active sequence's enabled audio clips. Subclips resolve to their media; duplicates are
/// removed.
fn targets(s: &Session, p: &Value) -> Vec<ItemId> {
    let sequence_audio = |s: &Session| -> Vec<ItemId> {
        let only = chosen_track(s, p);
        s.active_sequence()
            .map(|q| {
                q.audio_tracks
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| only.is_none_or(|o| o == *i))
                    .flat_map(|(_, t)| t.items.iter())
                    .filter(|it| it.enabled)
                    .map(|it| it.item)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut raw = ids_p(p, "items").or_else(|| u64_p(p, "item").map(|i| vec![ItemId(i)])).unwrap_or_default();
    if raw.is_empty() && str_p(p, "scope") == Some("sequence") {
        raw = sequence_audio(s);
    }
    if raw.is_empty()
        && let Some(q) = s.active_sequence()
    {
        raw = s.state.selection.iter().filter_map(|c| q.find_item(*c).map(|(_, it)| it.item)).collect();
    }
    if raw.is_empty() {
        raw = s.state.project_selection.clone();
    }
    if raw.is_empty() {
        raw = sequence_audio(s);
    }
    let mut out = Vec::new();
    for i in raw {
        media_items(s, i, 0, &mut out);
    }
    out
}

/// What `transcript.targets` says about one clip that a Transcribe press would transcribe.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetInfo {
    pub item: ItemId,
    pub name: String,
    /// Has sound to transcribe.
    pub audio: bool,
    /// The words of the transcript it has already, if it has one.
    pub words: Option<usize>,
}

/// The clips `transcript.generate` would transcribe for `p` (the same choice, so what is shown is what runs), with whether each has
/// sound and a transcript already.
pub fn describe_targets(s: &Session, p: &Value) -> Vec<TargetInfo> {
    targets(s, p)
        .into_iter()
        .map(|item| TargetInfo {
            item,
            name: s.project.item(item).map(|i| i.name.clone()).unwrap_or_default(),
            audio: item_audio_source(s, item).is_some(),
            words: s.project.transcripts.get(&item).map(|t| t.words.len()),
        })
        .collect()
}

fn targets_json(s: &mut Session, p: &Value) -> Result<Value> {
    let list = describe_targets(s, p);
    let scope = if str_p(p, "scope") == Some("sequence") {
        "sequence"
    } else if ids_p(p, "items").is_some() || u64_p(p, "item").is_some() {
        "items"
    } else if s.active_sequence().is_some_and(|q| s.state.selection.iter().any(|c| q.find_item(*c).is_some())) {
        "timelineSelection"
    } else if !s.state.project_selection.is_empty() {
        "projectSelection"
    } else {
        "sequence"
    };
    Ok(json!({
        "scope": scope,
        "track": chosen_track(s, p).and_then(|i| s.active_sequence().and_then(|q| q.audio_tracks.get(i)).map(|t| t.id.0)),
        "items": list.iter().map(|t| json!({"item": t.item.0, "name": t.name, "audio": t.audio, "words": t.words})).collect::<Vec<_>>(),
    }))
}

/// The audio of a media item, still to be read: its source and its length in 16 kHz samples (None: no audio).
type AudioSource = (filmcraft_media::SharedSource, usize);

pub(crate) fn item_audio_source(s: &Session, item: ItemId) -> Option<AudioSource> {
    let dur = match &s.project.item(item)?.kind {
        ItemKind::Media(m) => m.duration(),
        _ => return None,
    };
    let src = s.source(item)?;
    if !src.info().has_audio() {
        return None;
    }
    let len = dur.to_units_floor(filmcraft_speech::SAMPLE_RATE as i64).max(0) as usize;
    Some((src, len))
}

/// Seconds of audio read per call: one read of a whole film is a buffer of channels x length at the file's own rate, which for
/// a long recording is past the audio buffer limit (and gives no progress or way to stop while it reads).
const READ_SECONDS: usize = 60;

/// Mono 16 kHz audio of an item, read a minute at a time (a long film takes a while to read, so a job does this off the
/// interface thread). `progress` gets the fraction read and says whether to go on (false: stopped).
pub(crate) fn read_audio((src, len): &AudioSource, progress: &mut dyn FnMut(f32) -> bool) -> std::result::Result<Vec<f32>, String> {
    let rate = filmcraft_speech::SAMPLE_RATE;
    let chunk = READ_SECONDS * rate as usize;
    let mut mono: Vec<f32> = Vec::with_capacity(*len);
    while mono.len() < *len {
        if !progress(mono.len() as f32 / (*len).max(1) as f32) {
            return Err("stopped".into());
        }
        let n = chunk.min(*len - mono.len());
        let buf = src.audio(mono.len() as i64, n, rate).map_err(|e| format!("the audio can not be read: {e}"))?;
        mono.extend(filmcraft_speech::downmix(&buf.channels));
    }
    Ok(mono)
}

fn speech_err(e: SpeechError) -> EngineError {
    EngineError::Other(e.to_string())
}

/// The transcriber to use: the installed one, else the named catalogue model.
fn transcriber(s: &Session, p: &Value) -> Result<Arc<dyn Transcriber>> {
    if let Some(t) = &s.transcriber {
        return Ok(t.clone());
    }
    // Settings ▸ Media Analysis & Transcription ▸ Speech model; a model asked for by name is used as asked, the one
    // chosen in Settings gives way to one that is here when it is not
    let chosen = pick_model(str_p(p, "model"), &s.prefs.media_analysis.whisper_model, |id| {
        filmcraft_speech::models::find(id).is_some_and(|m| models_dir_for(m).is_some_and(|d| filmcraft_speech::models::installed(&d, m)))
    });
    let model = chosen.as_str();
    if filmcraft_speech::models::find(model).is_none() {
        return Err(speech_err(SpeechError::UnknownModel(model.into())));
    }
    if !filmcraft_speech::available() {
        return Err(EngineError::Other(NO_SPEECH.into()));
    }
    let info = filmcraft_speech::models::find(model).ok_or_else(|| speech_err(SpeechError::UnknownModel(model.into())))?;
    let dir = models_dir_for(info).ok_or_else(|| EngineError::Other("no data directory for speech models".into()))?;
    filmcraft_speech::load(&dir, model).map_err(speech_err)
}

/// The model to transcribe with: `asked` when the caller named one; else the Settings choice, or when that one is not
/// on this computer the best one that is (the default first), or the Settings choice again for the error to name.
pub(crate) fn pick_model(asked: Option<&str>, setting: &str, installed: impl Fn(&str) -> bool) -> String {
    if let Some(m) = asked {
        return m.to_string();
    }
    [setting, filmcraft_speech::models::DEFAULT_MODEL, "whisper-small", "whisper-base", "whisper-tiny"]
        .into_iter()
        .find(|m| installed(m))
        .unwrap_or(setting)
        .to_string()
}

/// Choose the audio track the transcript is of (`track`: its id; null or none: every audio track).
fn set_track(s: &mut Session, p: &Value) -> Result<Value> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let track = match p.get("track").filter(|v| !v.is_null()) {
        Some(v) => {
            let id = TrackId(v.as_u64().ok_or_else(|| bad("transcript.setTrack", "`track` is a track id"))?);
            if !q.audio_tracks.iter().any(|t| t.id == id) {
                return Err(bad("transcript.setTrack", "the sequence has no audio track with that id"));
            }
            Some(id)
        }
        None => None,
    };
    s.state.transcript_track = track;
    Ok(json!({"track": track.map(|t| t.0)}))
}

fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    let items = targets(s, p);
    if items.is_empty() {
        return Err(bad(
            "transcript.generate",
            "nothing to transcribe: select a clip that has audio on the Timeline, or open a sequence with audio (scripts: pass `items`)",
        ));
    }
    let t = transcriber(s, p)?;
    // Settings ▸ Media Analysis & Transcription: language (or auto-detect) and speaker labelling
    let ma = &s.prefs.media_analysis;
    let default_language = if ma.language_auto_detect { None } else { Some(ma.default_language.clone()) };
    let opts = Options {
        language: match str_p(p, "language") {
            Some(l) => Some(l).filter(|l| !l.is_empty() && *l != "auto").map(str::to_string),
            None => default_language,
        },
        diarize: bool_p(p, "diarize").unwrap_or(ma.speaker_labeling != "off"),
        max_speakers: u64_p(p, "maxSpeakers").map(|n| n.clamp(1, 32) as usize).unwrap_or(Options::default().max_speakers),
        // names and terms: the parameter, else Settings ▸ Media Analysis & Transcription
        prompt: Some(str_p(p, "vocabulary").map_or_else(|| ma.vocabulary.clone(), str::to_string)).filter(|v| !v.trim().is_empty()),
    };
    // `thenCaptions` (an object of `transcript.createCaptions` parameters, or true): make the captions of the sequence once the words are in
    let then = p
        .get("thenCaptions")
        .filter(|v| !v.is_null() && **v != json!(false))
        .map(|v| (s.state.active_sequence, if v.is_object() { v.clone() } else { json!({}) }));
    let mut work: Vec<(ItemId, String, AudioSource)> = Vec::new();
    let mut skipped = Vec::new();
    for item in items {
        let Some(audio) = item_audio_source(s, item) else {
            skipped.push(item.0);
            continue;
        };
        let name = s.project.item(item).map(|i| i.name.clone()).unwrap_or_default();
        work.push((item, name, audio));
    }
    if work.is_empty() {
        return Err(EngineError::Other("none of the clips has audio to transcribe".into()));
    }
    // The app asks for a background job (`background`), so the window stays alive and shows progress; scripts and
    // agents get the result in the reply.
    if bool_p(p, "background").unwrap_or(false) && !cfg!(target_arch = "wasm32") {
        return start_job(s, t, opts, work, skipped, then);
    }
    let mut done: Vec<(ItemId, Transcript)> = Vec::new();
    for (item, name, audio) in work {
        let audio = read_audio(&audio, &mut |_| true).map_err(|e| EngineError::Other(format!("{name}: {e}")))?;
        let mut tr = t.transcribe(&audio, &opts, &mut |_, _| true).map_err(speech_err)?;
        tr.normalize();
        done.push((item, tr));
    }
    let report: Vec<Value> = done
        .iter()
        .map(|(i, t)| json!({"item": i.0, "words": t.words.len(), "speakers": t.speakers.len(), "language": t.language, "source": t.source}))
        .collect();
    s.edit("Transcribe", move |pr, _| {
        for (i, t) in done {
            pr.transcripts.insert(i, Arc::new(t));
        }
        Ok(())
    })?;
    let captions = match then {
        Some((_, cp)) => Some(create_captions(s, &cp)?),
        None => None,
    };
    Ok(json!({"items": report, "skipped": skipped, "captions": captions}))
}

/// Progress units of one clip in a transcription job.
const UNITS: u64 = 1000;
/// The share of a clip's progress that reading its audio takes.
const READ_SHARE: f32 = 0.1;

/// Transcripts a background job is making; [`poll`] puts them into the project once the job is done.
pub struct PendingTranscripts {
    pub job: u64,
    /// Captions to make from the sequence that was open (and its `transcript.createCaptions` parameters) when the words are in.
    then: Option<(Option<ItemId>, Value)>,
    results: Arc<Mutex<Option<Vec<(ItemId, Transcript)>>>>,
}

/// Transcribe `work` (item, name, audio) in a background job that `jobs.list` and the status bar show, and that
/// the cancel button stops. The transcripts go into the project, as one undo step, when it is done.
fn start_job(
    s: &mut Session,
    t: Arc<dyn Transcriber>,
    opts: Options,
    work: Vec<(ItemId, String, AudioSource)>,
    skipped: Vec<u64>,
    then: Option<(Option<ItemId>, Value)>,
) -> Result<Value> {
    use std::sync::atomic::Ordering;
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let n = work.len();
    let label = format!("Transcribing ({n} clip{})", if n == 1 { "" } else { "s" });
    let job = crate::Job { id, label, progress: Default::default(), result: Default::default() };
    job.progress.total.store(n as u64 * UNITS, Ordering::Relaxed);
    let results: Arc<Mutex<Option<Vec<(ItemId, Transcript)>>>> = Arc::default();
    let (prog, res, out) = (job.progress.clone(), job.result.clone(), results.clone());
    let items: Vec<u64> = work.iter().map(|w| w.0.0).collect();
    let run = move || {
        let t0 = web_time::Instant::now();
        let mut done: Vec<(ItemId, Transcript)> = Vec::new();
        let mut err: Option<String> = None;
        for (k, (item, name, audio)) in work.into_iter().enumerate() {
            let base = k as u64 * UNITS;
            // reading the audio is the first tenth of a clip's progress, the speech-to-text the rest
            let audio = match read_audio(&audio, &mut |f| {
                prog.done.store(base + (f * READ_SHARE * UNITS as f32) as u64, Ordering::Relaxed);
                *prog.status.lock().unwrap_or_else(PoisonError::into_inner) = format!("{name}: reading the audio ({:.0}%)", f * 100.0);
                !prog.cancel.load(Ordering::Relaxed)
            }) {
                Ok(a) => a,
                Err(e) => {
                    err = Some(if e == "stopped" { e } else { format!("{name}: {e}") });
                    break;
                }
            };
            let r = t.transcribe(&audio, &opts, &mut |f, status| {
                prog.done.store(base + ((READ_SHARE + (1.0 - READ_SHARE) * f.clamp(0.0, 1.0)) * UNITS as f32) as u64, Ordering::Relaxed);
                *prog.status.lock().unwrap_or_else(PoisonError::into_inner) = format!("{name}: {status}");
                !prog.cancel.load(Ordering::Relaxed)
            });
            match r {
                Ok(mut tr) => {
                    tr.normalize();
                    done.push((item, tr));
                    prog.done.store(base + UNITS, Ordering::Relaxed);
                }
                Err(SpeechError::Cancelled) => {
                    err = Some("stopped".into());
                    break;
                }
                Err(e) => {
                    err = Some(format!("{name}: {e}"));
                    break;
                }
            }
        }
        let secs = t0.elapsed().as_secs_f64();
        let words: usize = done.iter().map(|(_, t)| t.words.len()).sum();
        *prog.status.lock().unwrap_or_else(PoisonError::into_inner) = match &err {
            Some(e) if e == "stopped" => "Stopped: nothing was changed".into(),
            Some(e) => e.clone(),
            None => format!("{words} words in {secs:.1} s"),
        };
        // a clip that failed leaves the ones before it; a stop leaves nothing
        if err.as_deref() != Some("stopped") && !done.is_empty() {
            *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
        }
        let r = match err {
            Some(e) => Err(e),
            None => {
                Ok(filmcraft_export::Report { path: String::new(), frames: words as u64, seconds: secs, bytes: 0, render_fps: 0.0, extra_files: Vec::new() })
            }
        };
        *res.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
        prog.finished.store(true, Ordering::Relaxed);
    };
    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    s.transcript_jobs.push(PendingTranscripts { job: id, then, results });
    std::thread::Builder::new().name("filmcraft-transcribe".into()).spawn(run).map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(json!({"job": id, "items": items, "skipped": skipped, "background": true}))
}

/// Put the transcripts of finished jobs into the project (one undo step each). Called once per UI frame from
/// [`Session::poll_persistence`].
pub fn poll(s: &mut Session) {
    use std::sync::atomic::Ordering;
    let mut i = 0;
    while i < s.transcript_jobs.len() {
        let job = s.jobs.iter().find(|j| j.id == s.transcript_jobs[i].job);
        if !job.is_none_or(|j| j.progress.finished.load(Ordering::Relaxed)) {
            i += 1;
            continue;
        }
        let cancelled = job.is_some_and(|j| j.progress.cancel.load(Ordering::Relaxed));
        let failed = job.and_then(|j| j.result.lock().unwrap_or_else(PoisonError::into_inner).clone()).and_then(|r| r.err());
        let pj = s.transcript_jobs.remove(i);
        if let Some(e) = failed.filter(|_| !cancelled) {
            s.error_toast("transcript.generate", format!("Transcribe: {e}"));
        }
        let Some(done) = pj.results.lock().unwrap_or_else(PoisonError::into_inner).take().filter(|d| !d.is_empty() && !cancelled) else { continue };
        let words: usize = done.iter().map(|(_, t)| t.words.len()).sum();
        let r = s.edit("Transcribe", move |pr, _| {
            for (i, t) in done {
                pr.transcripts.insert(i, Arc::new(t));
            }
            Ok(())
        });
        match r {
            Ok(()) => s.toast(format!("Transcribed {words} words")),
            Err(e) => {
                s.error_toast("transcript.generate", format!("Transcribe: {e}"));
                continue;
            }
        }
        // the captions asked for with it, if the sequence is still the one that was open
        if let Some((seq, cp)) = pj.then.filter(|(seq, _)| *seq == s.state.active_sequence) {
            let _ = seq;
            match create_captions(s, &cp) {
                Ok(r) => s.toast(format!("Created {} captions", r["captions"])),
                Err(e) => s.error_toast("transcript.createCaptions", format!("Create captions: {e}")),
            }
        }
    }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let item = u64_p(p, "item").map(ItemId).ok_or_else(|| bad("transcript.set", "`item` is required"))?;
    let item = media_item(s, item).ok_or_else(|| bad("transcript.set", "no such media item"))?;
    let v = p.get("transcript").cloned().ok_or_else(|| bad("transcript.set", "`transcript` is required"))?;
    let mut t: Transcript = serde_json::from_value(v).map_err(|e| bad("transcript.set", e.to_string()))?;
    if t.source.is_empty() {
        t.source = "imported".into();
    }
    t.normalize();
    t.check().map_err(|e| bad("transcript.set", e))?;
    let n = t.words.len();
    s.edit("Set Transcript", move |pr, _| {
        pr.transcripts.insert(item, Arc::new(t));
        Ok(())
    })?;
    Ok(json!({"item": item.0, "words": n}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let items: Vec<ItemId> = match ids_p(p, "items").or_else(|| u64_p(p, "item").map(|i| vec![ItemId(i)])) {
        Some(v) => v.into_iter().filter_map(|i| media_item(s, i)).collect(),
        None => s.project.transcripts.keys().copied().collect(),
    };
    let n = items.iter().filter(|i| s.project.transcripts.contains_key(i)).count();
    if n == 0 {
        return Err(EngineError::Other("no transcript to delete".into()));
    }
    s.edit("Delete Transcript", move |pr, _| {
        for i in items {
            pr.transcripts.remove(&i);
        }
        Ok(())
    })?;
    Ok(json!({"deleted": n}))
}

/// `transcript.editWord`: correct one word of a media item's transcript (an edit of the Text panel's
/// Transcript). Several words typed in its place share its time; nothing typed removes it. The words stay
/// where they are heard, so the captions made from them are made again by Create Captions.
fn edit_word(s: &mut Session, p: &Value) -> Result<Value> {
    let item = u64_p(p, "item")
        .map(ItemId)
        .and_then(|i| media_item(s, i))
        .ok_or_else(|| bad("transcript.editWord", "`item` must be a media item with a transcript"))?;
    let index = u64_p(p, "index").ok_or_else(|| bad("transcript.editWord", "`index` is required"))? as usize;
    let text = str_p(p, "text").ok_or_else(|| bad("transcript.editWord", "`text` is required"))?.to_string();
    let t = s.project.transcripts.get(&item).ok_or_else(|| bad("transcript.editWord", "the item has no transcript"))?;
    let old = t.words.get(index).ok_or_else(|| bad("transcript.editWord", format!("the transcript has {} words", t.words.len())))?.clone();
    let new_words: Vec<&str> = text.split_whitespace().collect();
    s.edit("Edit Transcript Word", |pr, _| {
        if let Some(t) = pr.transcripts.get_mut(&item).map(Arc::make_mut) {
            let span = i128::from(old.end.0) - i128::from(old.start.0);
            let k = new_words.len();
            let parts: Vec<filmcraft_project::Word> = new_words
                .iter()
                .enumerate()
                .map(|(j, w)| {
                    let at = |m: usize| Tick(old.start.0 + (span * m as i128 / k as i128) as i64);
                    filmcraft_project::Word { text: (*w).to_string(), start: at(j), end: at(j + 1), speaker: old.speaker, confidence: 1.0 }
                })
                .collect();
            t.words.splice(index..=index, parts);
        }
        Ok(())
    })?;
    Ok(json!({"item": item.0, "index": index, "words": new_words.len()}))
}

/// Replace `find` in `text`, as whole words unless `whole_word` is false; returns the new text and the
/// number of replacements.
fn replace_in_text(text: &str, find: &str, replacement: &str, match_case: bool, whole_word: bool) -> (String, usize) {
    let find = find.trim();
    if find.is_empty() {
        return (text.to_string(), 0);
    }
    let (hay, needle) = if match_case { (text.to_string(), find.to_string()) } else { (text.to_lowercase(), find.to_lowercase()) };
    // lower-casing can change the length (rare letters): then positions do not carry over
    if hay.len() != text.len() {
        return (text.to_string(), 0);
    }
    let (mut out, mut from, mut n) = (String::new(), 0, 0);
    while let Some(at) = hay[from..].find(&needle) {
        let (a, b) = (from + at, from + at + needle.len());
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        let whole = edge(text[..a].chars().next_back()) && edge(text[b..].chars().next());
        out.push_str(&text[from..a]);
        if whole || !whole_word {
            out.push_str(replacement);
            n += 1;
        } else {
            out.push_str(&text[a..b]);
        }
        from = b;
    }
    out.push_str(&text[from..]);
    (out, n)
}

/// `transcript.replaceText`: Find and Replace over the transcripts (the named `items`, else all) and, with
/// `captions`, the captions of the open sequence. One undo step.
fn replace_text(s: &mut Session, p: &Value) -> Result<Value> {
    let find = str_p(p, "find").filter(|f| !f.trim().is_empty()).ok_or_else(|| bad("transcript.replaceText", "`find` is required"))?.to_string();
    let replacement = str_p(p, "replace").unwrap_or("").to_string();
    let (match_case, whole_word) = (bool_p(p, "matchCase").unwrap_or(false), bool_p(p, "wholeWord").unwrap_or(true));
    let captions = bool_p(p, "captions").unwrap_or(true);
    let items: Vec<ItemId> = match ids_p(p, "items").or_else(|| u64_p(p, "item").map(|i| vec![ItemId(i)])) {
        Some(v) => v.into_iter().filter_map(|i| media_item(s, i)).collect(),
        None => s.project.transcripts.keys().copied().collect(),
    };
    let seq = s.state.active_sequence;
    // count first, on copies: nothing is edited (or put on the undo stack) when nothing matches
    let mut words = 0;
    for i in &items {
        if let Some(t) = s.project.transcripts.get(i) {
            words += (**t).clone().replace_words(&find, &replacement, match_case, whole_word);
        }
    }
    let mut in_captions = 0;
    if captions && let Some(q) = seq.and_then(|id| s.project.sequence(id)) {
        for track in q.caption_tracks.iter().filter(|t| !t.is_scene_labels()) {
            in_captions += track.captions.iter().map(|c| replace_in_text(&c.text, &find, &replacement, match_case, whole_word).1).sum::<usize>();
        }
    }
    if words + in_captions == 0 {
        return Err(EngineError::Other(format!("\"{find}\" was not found")));
    }
    s.edit("Replace Text", |pr, _| {
        for i in &items {
            if let Some(t) = pr.transcripts.get_mut(i).map(Arc::make_mut) {
                t.replace_words(&find, &replacement, match_case, whole_word);
            }
        }
        if captions && let Some(q) = seq.and_then(|id| pr.sequence_mut(id)) {
            for track in q.caption_tracks.iter_mut().filter(|t| !t.is_scene_labels()) {
                for c in &mut track.captions {
                    c.text = replace_in_text(&c.text, &find, &replacement, match_case, whole_word).0;
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({"words": words, "captions": in_captions}))
}

fn word_json(i: usize, w: &SeqWord) -> Value {
    json!({"i": i, "text": w.text, "start": w.start.0, "end": w.end.0, "speaker": w.speaker, "clip": w.clip.0, "item": w.item.0, "confidence": w.confidence})
}

fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    let words = sequence_words(s);
    let gap = Tick::from_seconds_f64(f64_p(p, "paragraphGapSeconds").unwrap_or(1.5));
    let paras: Vec<Value> = tx::paragraphs(&words, gap)
        .into_iter()
        .map(|r| {
            let text = words[r.clone()].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            json!({"from": r.start, "to": r.end - 1, "speaker": words[r.start].speaker, "start": words[r.start].start.0, "end": words[r.end - 1].end.0, "text": text})
        })
        .collect();
    let speakers: Vec<String> = {
        let mut v: Vec<String> = Vec::new();
        for w in &words {
            if let Some(n) = &w.speaker
                && !v.contains(n)
            {
                v.push(n.clone());
            }
        }
        v
    };
    let current = tx::word_at(&words, s.playhead());
    Ok(json!({
        "words": words.iter().enumerate().map(|(i, w)| word_json(i, w)).collect::<Vec<_>>(),
        "paragraphs": paras,
        "speakers": speakers,
        "current": current,
        "items": s.project.transcripts.iter().map(|(i, t)| json!({"item": i.0, "words": t.words.len(), "language": t.language, "source": t.source, "speakers": t.speakers.iter().map(|k| &k.name).collect::<Vec<_>>()})).collect::<Vec<_>>(),
    }))
}

fn search(s: &mut Session, p: &Value) -> Result<Value> {
    let q = str_p(p, "query").ok_or_else(|| bad("transcript.search", "`query` is required"))?;
    let words = sequence_words(s);
    let hits: Vec<Value> = tx::search(&words, q)
        .into_iter()
        .map(|r| json!({"from": r.start, "to": r.end - 1, "start": words[r.start].start.0, "end": words[r.end - 1].end.0}))
        .collect();
    Ok(json!({"matches": hits}))
}

/// Timeline range of the words `from..=to` (frame-snapped outward).
fn range_p(s: &Session, p: &Value, cmd: &str) -> Result<TimeRange> {
    let words = sequence_words(s);
    let from = u64_p(p, "from").ok_or_else(|| bad(cmd, "`from` (word index) is required"))? as usize;
    let to = u64_p(p, "to").map(|n| n as usize).unwrap_or(from);
    tx::word_range(&words, from, to, s.sequence_rate()).ok_or_else(|| bad(cmd, format!("word index out of range (the transcript has {} words)", words.len())))
}

fn range_json(r: TimeRange) -> Value {
    json!({"start": r.start.0, "end": r.end().0})
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let r = range_p(s, p, "transcript.select")?;
    let fd = s.sequence_rate().frame_duration();
    s.edit_sequence("Mark Transcript Selection", |q, _, _| {
        q.mark_in = Some(r.start);
        q.mark_out = Some(r.end() - fd);
        Ok(())
    })?;
    s.set_playhead(r.start);
    Ok(range_json(r))
}

fn extract_or_lift(s: &mut Session, p: &Value, extract: bool) -> Result<Value> {
    let cmd = if extract { "transcript.extract" } else { "transcript.lift" };
    let r = range_p(s, p, cmd)?;
    let tg = s.targeting().targeted;
    s.edit_sequence(if extract { "Extract Text" } else { "Lift Text" }, |q, ctx, _| {
        if extract {
            edit::extract(q, &tg, r, ctx);
        } else {
            edit::lift(q, &tg, r, ctx);
        }
        q.mark_in = None;
        q.mark_out = None;
        Ok(())
    })?;
    s.set_playhead(r.start);
    Ok(range_json(r))
}

fn rename_speaker(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_p(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad("transcript.renameSpeaker", "`name` is required"))?.to_string();
    let item = u64_p(p, "item").map(ItemId).and_then(|i| media_item(s, i));
    // `speaker`: the current name (every transcript), or an index (needs `item`)
    let (old_name, index) = match p.get("speaker") {
        Some(Value::String(n)) => (Some(n.clone()), None),
        Some(v) if v.is_u64() => (None, v.as_u64().map(|n| n as usize)),
        _ => return Err(bad("transcript.renameSpeaker", "`speaker` (name, or index with `item`) is required")),
    };
    if index.is_some() && item.is_none() {
        return Err(bad("transcript.renameSpeaker", "a speaker index needs `item`"));
    }
    let mut n = 0;
    let mut next = s.project.transcripts.clone();
    for (i, t) in next.iter_mut() {
        if item.is_some_and(|x| x != *i) {
            continue;
        }
        let tt = Arc::make_mut(t);
        for (k, sp) in tt.speakers.iter_mut().enumerate() {
            if old_name.as_ref().is_some_and(|o| *o == sp.name) || index == Some(k) {
                sp.name = name.clone();
                n += 1;
            }
        }
    }
    if n == 0 {
        return Err(EngineError::Other("no such speaker".into()));
    }
    s.edit("Rename Speaker", move |pr, _| {
        pr.transcripts = next;
        Ok(())
    })?;
    Ok(json!({"renamed": n}))
}

fn remove_ranges(s: &mut Session, label: &str, ranges: Vec<TimeRange>) -> Result<Value> {
    let n = ranges.len();
    if n == 0 {
        return Ok(json!({"removed": 0, "ticks": 0}));
    }
    let total = s.edit_sequence(label, |q, ctx, _| Ok(tx::ripple_delete_ranges(q, ranges, ctx)))?;
    Ok(json!({"removed": n, "ticks": total.0, "seconds": total.0 as f64 / TICKS_PER_SECOND as f64}))
}

fn remove_pauses(s: &mut Session, p: &Value) -> Result<Value> {
    let words = sequence_words(s);
    let min = Tick::from_seconds_f64(f64_p(p, "minSeconds").unwrap_or(1.0));
    let keep = Tick::from_seconds_f64(f64_p(p, "keepSeconds").unwrap_or(0.15));
    let ranges = tx::find_pauses(&words, min, keep, s.sequence_rate());
    remove_ranges(s, "Remove Pauses", ranges)
}

fn remove_fillers(s: &mut Session, p: &Value) -> Result<Value> {
    let words = sequence_words(s);
    let fillers: Vec<String> = match p.get("fillers").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        None => tx::DEFAULT_FILLERS.iter().map(|f| f.to_string()).collect(),
    };
    let hits = tx::find_fillers(&words, &fillers);
    let ranges = tx::filler_ranges(&words, &hits, s.sequence_rate());
    remove_ranges(s, "Remove Filler Words", ranges)
}

fn create_captions(s: &mut Session, p: &Value) -> Result<Value> {
    let words = sequence_words(s);
    let d = CaptionRules::default();
    let rules = CaptionRules {
        max_chars: u64_p(p, "maxChars").map(|n| n as usize).unwrap_or(d.max_chars),
        lines: u64_p(p, "lines").map(|n| n as usize).unwrap_or(d.lines),
        min_duration: f64_p(p, "minSeconds").map(Tick::from_seconds_f64).unwrap_or(d.min_duration),
        max_duration: f64_p(p, "maxSeconds").map(Tick::from_seconds_f64).unwrap_or(d.max_duration),
        gap_frames: p.get("gapFrames").and_then(Value::as_i64).unwrap_or(d.gap_frames),
        break_pause: d.break_pause,
    };
    let blocks = tx::caption_blocks(&words, &rules, s.sequence_rate());
    let format = str_p(p, "format").and_then(CaptionFormat::from_name).unwrap_or_default();
    let name = str_p(p, "name").unwrap_or("Transcript").to_string();
    let n = blocks.len();
    // The captions go on the track asked for (`track`), else the one a caption is selected on, else the first caption track
    // there is that has no captions yet (the one just added to be filled); a track that already has captions is never added to
    // or replaced: those, and no track at all, get a new track.
    let asked = u64_p(p, "track").map(TrackId);
    let target = s.active_sequence().and_then(|q| {
        let empty = |t: &&CaptionTrack| t.captions.is_empty() && !t.is_scene_labels();
        let chosen = asked
            .and_then(|id| q.caption_tracks.iter().find(|t| t.id == id))
            .or_else(|| s.state.caption_selection.first().and_then(|c| q.caption_tracks.iter().find(|t| t.caption(*c).is_some())));
        match chosen {
            Some(t) => Some(t).filter(empty),
            None => q.caption_tracks.iter().find(empty),
        }
        .map(|t| t.id)
    });
    let (tid, created) = s.edit_sequence("Create Captions", |q, ctx, st| {
        let captions = tx::blocks_to_captions(&blocks, ctx);
        st.caption_selection.clear();
        if let Some(t) = target.and_then(|id| q.caption_tracks.iter_mut().find(|t| t.id == id)) {
            t.captions = captions;
            return Ok((t.id, false));
        }
        let tid = TrackId(ctx.alloc());
        let mut t = CaptionTrack::new(tid, name, format);
        t.captions = captions;
        q.caption_tracks.insert(0, t);
        Ok((tid, true))
    })?;
    Ok(json!({"track": tid.0, "captions": n, "created": created}))
}

fn models(_: &mut Session, _: &Value) -> Result<Value> {
    let dir = models_dir();
    Ok(json!({
        "available": filmcraft_speech::available(),
        "default": filmcraft_speech::models::DEFAULT_MODEL,
        "dir": dir.as_ref().map(|d| d.to_string_lossy().to_string()),
        "models": filmcraft_speech::models::catalogue().iter().map(|m| json!({
            "id": m.id, "name": m.name, "multilingual": m.multilingual, "description": m.description,
            "license": m.license, "source": m.source, "size": m.size(),
            "installed": models_dir_for(m).is_some_and(|d| filmcraft_speech::models::installed(&d, m)),
            "bundled": bundled_models_dir().is_some_and(|d| filmcraft_speech::models::installed(&d, m)),
        })).collect::<Vec<_>>(),
    }))
}

/// Download a catalogue model into `<data dir>/models` (feature `speech-download`). Hosts show
/// the size, source and licence (`transcript.models`) and ask before running this.
fn download_model(_: &mut Session, p: &Value) -> Result<Value> {
    let id = str_p(p, "model").unwrap_or(filmcraft_speech::models::DEFAULT_MODEL);
    let m = filmcraft_speech::models::find(id).ok_or_else(|| speech_err(SpeechError::UnknownModel(id.into())))?;
    let dir = models_dir().ok_or_else(|| EngineError::Other("no data directory for speech models".into()))?;
    #[cfg(feature = "speech-download")]
    {
        filmcraft_speech::models::download(&dir, m, &mut |_, _, _| true).map_err(speech_err)?;
        Ok(json!({"model": m.id, "dir": filmcraft_speech::models::model_dir(&dir, m).to_string_lossy()}))
    }
    #[cfg(not(feature = "speech-download"))]
    {
        let _ = (m, dir);
        Err(EngineError::Other("model downloads are not available in this build (built without the `speech-download` feature)".into()))
    }
}

/// The sequence transcript as paragraphs for a document (a speaker, where it starts, the words).
fn document_paragraphs(s: &Session, speakers: bool, timecodes: bool) -> Vec<crate::transcript_doc::Para> {
    let words = sequence_words(s);
    let rate = s.sequence_rate();
    let df = s.active_sequence().is_some_and(|q| q.settings.drop_frame);
    tx::paragraphs(&words, Tick::from_seconds_f64(1.5))
        .into_iter()
        .filter_map(|r| {
            let first = words.get(r.start)?;
            let text = words.get(r.clone())?.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            Some(crate::transcript_doc::Para {
                speaker: if speakers { first.speaker.clone() } else { None },
                time: timecodes.then(|| filmcraft_time::format_time(first.start, rate, df, filmcraft_time::TimeDisplay::Timecode, 48_000)),
                text,
            })
        })
        .collect()
}

/// `transcript.export`: the sequence transcript as a text, Rich Text, Word `.doc` or Word `.docx` file.
fn export_document(s: &mut Session, p: &Value) -> Result<Value> {
    use crate::transcript_doc::{DocFormat, write};
    let path = str_p(p, "path").map(str::trim).filter(|x| !x.is_empty()).ok_or_else(|| bad("transcript.export", "need `path`"))?.to_string();
    let ext = std::path::Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("");
    let format = str_p(p, "format")
        .map(|f| DocFormat::from_name(f).ok_or_else(|| bad("transcript.export", "`format` is txt, doc, docx or rtf")))
        .transpose()?
        .or_else(|| DocFormat::from_name(ext))
        .unwrap_or(DocFormat::Docx);
    let paras = document_paragraphs(s, bool_p(p, "speakers").unwrap_or(true), bool_p(p, "timecodes").unwrap_or(true));
    if paras.is_empty() {
        return Err(bad("transcript.export", "the sequence has no transcript (Transcribe first)"));
    }
    let title =
        str_p(p, "title").map(str::to_string).or_else(|| s.state.active_sequence.and_then(|id| s.project.item(id)).map(|i| i.name.clone())).unwrap_or_default();
    let bytes = write(format, &title, &paras);
    s.services.write_file(&path, &bytes).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    Ok(json!({"path": path, "format": format.extension(), "paragraphs": paras.len(), "bytes": bytes.len()}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("transcript.targets", "Inspect Transcription Targets", &[], r#"{"items":[id]?,"scope":"sequence"?}"#, always, targets_json, false),
        spec("transcript.setTrack", "Choose the Track to Transcribe", &["Sequence", "Transcript"], r#"{"track":id|null}"#, has_seq, set_track, false),
        spec(
            "transcript.generate",
            "Transcribe…",
            &["Sequence", "Transcript"],
            r#"{"items":[id]?,"scope":"sequence"?,"track":id|null?,"thenCaptions":true|{track:n?,..}?,"model":"whisper-small"?,"language":"en|auto"?,"diarize":bool?,"maxSpeakers":n?,"vocabulary":"names and terms to spell as written"?}"#,
            can_transcribe,
            generate,
            true,
        ),
        spec(
            "transcript.set",
            "Import Transcript",
            &[],
            r#"{"item":id,"transcript":{"language":str,"speakers":[{"name":str}],"words":[{"text":str,"start":tick,"end":tick,"speaker":n?}]}}"#,
            always,
            set,
            true,
        ),
        spec(
            "transcript.export",
            "Transcript…",
            &["File", "Export"],
            r#"{"path":str,"format":"docx|doc|rtf|txt"? (default: from the extension),"speakers":bool=true,"timecodes":bool=true,"title":str?}"#,
            has_transcript,
            export_document,
            false,
        ),
        spec("transcript.delete", "Delete Transcript", &["Sequence", "Transcript"], r#"{"items":[id]?}"#, has_transcripts, delete, true),
        spec(
            "transcript.editWord",
            "Edit Transcript Word",
            &[],
            r#"{"item":id,"index":n,"text":str ("" removes the word; several words share its time)}"#,
            has_transcripts,
            edit_word,
            true,
        ),
        spec(
            "transcript.applyText",
            "Apply Edited Text",
            &[],
            r#"{"text":str (the whole transcript as text; only the words that differ are changed)}"#,
            has_transcript,
            crate::transcript_text::apply_text,
            true,
        ),
        spec(
            "transcript.replaceText",
            "Replace Text…",
            &["Sequence", "Transcript"],
            r#"{"find":str,"replace":str?,"matchCase":bool=false,"wholeWord":bool=true,"items":[id]?,"captions":bool=true}"#,
            always,
            replace_text,
            true,
        ),
        spec("transcript.inspect", "Inspect Transcript", &[], r#"{"paragraphGapSeconds":f?}"#, always, inspect, false),
        spec("transcript.search", "Search Transcript", &[], r#"{"query":str}"#, always, search, false),
        spec("transcript.models", "List Speech Models", &[], "{}", always, models, false),
        spec("transcript.downloadModel", "Download Speech Model", &[], r#"{"model":"whisper-small"?}"#, can_download, download_model, true),
        spec("transcript.select", "Mark Selected Text", &[], r#"{"from":word,"to":word?}"#, has_transcript, select, true),
        spec("transcript.extract", "Extract Selected Text", &[], r#"{"from":word,"to":word?}"#, has_transcript, |s, p| extract_or_lift(s, p, true), true),
        spec("transcript.lift", "Lift Selected Text", &[], r#"{"from":word,"to":word?}"#, has_transcript, |s, p| extract_or_lift(s, p, false), true),
        spec(
            "transcript.renameSpeaker",
            "Rename Speaker…",
            &[],
            r#"{"speaker":"Speaker 1"|index,"name":str,"item":id?}"#,
            has_transcripts,
            rename_speaker,
            true,
        ),
        spec(
            "transcript.removePauses",
            "Remove Pauses",
            &["Sequence", "Transcript"],
            r#"{"minSeconds":f?,"keepSeconds":f?}"#,
            has_transcript,
            remove_pauses,
            true,
        ),
        spec("transcript.removeFillers", "Remove Filler Words", &["Sequence", "Transcript"], r#"{"fillers":[str]?}"#, has_transcript, remove_fillers, true),
        spec(
            "transcript.createCaptions",
            "Create Captions from Transcript…",
            &["Sequence", "Transcript"],
            r#"{"track":n?,"maxChars":n?,"lines":1|2?,"minSeconds":f?,"maxSeconds":f?,"gapFrames":n?,"format":str?,"name":str?}"#,
            has_transcript,
            create_captions,
            true,
        ),
    ]
}
