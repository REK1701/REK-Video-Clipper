use std::sync::Arc;

use serde_json::json;

use crate::Session;
use filmcraft_project::{ItemId, Transcript, Word};
use filmcraft_speech::FixedTranscriber;
use filmcraft_time::Tick;

/// The demo project with a fake transcriber whose transcript fits the first A1 clip's media:
/// "Hello um world." (Speaker 1), a 1.2 s pause, "Second speaker here." (Speaker 2).
fn session() -> (Session, ItemId, Tick) {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let q = s.active_sequence().unwrap();
    let a = &q.audio_tracks[0].items[0];
    let (item, sin) = (a.item, a.source_in);
    let sec = |x: f64| sin + Tick::from_seconds_f64(x);
    let mut t = Transcript { language: "en".into(), ..Default::default() };
    for (text, a, b, sp) in
        [("Hello", 0.2, 0.5, 0), ("um", 0.6, 0.9, 0), ("world.", 1.0, 1.4, 0), ("Second", 2.6, 3.0, 1), ("speaker", 3.0, 3.5, 1), ("here.", 3.5, 4.0, 1)]
    {
        let mut w = Word::new(text, sec(a), sec(b));
        w.speaker = Some(sp);
        t.words.push(w);
    }
    t.normalize();
    s.transcriber = Some(Arc::new(FixedTranscriber { transcript: t, id: "fixed".into() }));
    let start = a_start(&s);
    (s, item, start)
}

fn a_start(s: &Session) -> Tick {
    s.active_sequence().unwrap().audio_tracks[0].items[0].start
}

fn words(s: &mut Session) -> Vec<String> {
    let r = s.execute("transcript.inspect", json!({})).unwrap();
    r["words"].as_array().unwrap().iter().map(|w| w["text"].as_str().unwrap().to_string()).collect()
}

#[test]
fn generate_inspect_search_and_rename() {
    let (mut s, item, start) = session();
    assert!(s.execute("transcript.select", json!({"from": 0})).is_err(), "disabled before transcribing");
    let r = s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    assert_eq!(r["items"][0]["words"], 6, "{r}");
    assert_eq!(r["items"][0]["source"], "fixed");
    assert_eq!(s.project.transcripts[&item].words.len(), 6);

    let r = s.execute("transcript.inspect", json!({})).unwrap();
    assert_eq!(words(&mut s), ["Hello", "um", "world.", "Second", "speaker", "here."]);
    assert_eq!(r["words"][0]["start"].as_i64().unwrap(), (start + Tick::from_seconds_f64(0.2)).0, "mapped to sequence time");
    assert_eq!(r["paragraphs"].as_array().unwrap().len(), 2, "speaker change splits paragraphs: {}", r["paragraphs"]);
    assert_eq!(r["speakers"], json!(["Speaker 1", "Speaker 2"]));

    let r = s.execute("transcript.search", json!({"query": "second spea"})).unwrap();
    assert_eq!(r["matches"], json!([{"from": 3, "to": 4, "start": r["matches"][0]["start"], "end": r["matches"][0]["end"]}]));

    s.execute("transcript.renameSpeaker", json!({"speaker": "Speaker 2", "name": "Ann"})).unwrap();
    let r = s.execute("transcript.inspect", json!({})).unwrap();
    assert_eq!(r["words"][3]["speaker"], "Ann");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.transcripts[&item].speakers[1].name, "Speaker 2");
    s.execute("transcript.renameSpeaker", json!({"speaker": 0, "item": item.0, "name": "Bo"})).unwrap();
    assert_eq!(s.project.transcripts[&item].speakers[0].name, "Bo");
    assert!(s.execute("transcript.renameSpeaker", json!({"speaker": "Nobody", "name": "X"})).is_err());

    // transcribing is one undo step
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.project.transcripts.is_empty());
}

#[test]
fn select_extract_and_lift_by_words() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let rate = s.sequence_rate();
    let before = s.active_sequence().unwrap().duration();

    let r = s.execute("transcript.select", json!({"from": 3, "to": 5})).unwrap();
    let (a, b) = (Tick(r["start"].as_i64().unwrap()), Tick(r["end"].as_i64().unwrap()));
    let q = s.active_sequence().unwrap();
    assert_eq!(q.mark_in, Some(a));
    assert_eq!(q.mark_out, Some(b - rate.frame_duration()), "Out is the last frame inside");
    assert_eq!(rate.snap(a), a, "frame aligned");
    assert_eq!(s.playhead(), a);

    // Extract "um": the sequence gets shorter by the word's frames and the word is gone
    let r = s.execute("transcript.extract", json!({"from": 1})).unwrap();
    let cut = Tick(r["end"].as_i64().unwrap()) - Tick(r["start"].as_i64().unwrap());
    assert!(cut > Tick::ZERO);
    assert_eq!(s.active_sequence().unwrap().duration(), before - cut);
    assert!(!words(&mut s).contains(&"um".to_string()), "{:?}", words(&mut s));
    s.active_sequence().unwrap().check().unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active_sequence().unwrap().duration(), before);

    // Lift leaves a gap: same duration, word gone
    s.execute("transcript.lift", json!({"from": 1, "to": 1})).unwrap();
    assert_eq!(s.active_sequence().unwrap().duration(), before);
    assert_eq!(words(&mut s), ["Hello", "world.", "Second", "speaker", "here."]);
    assert!(s.execute("transcript.extract", json!({"from": 99})).is_err());
}

#[test]
fn remove_fillers_pauses_and_create_captions() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let before = s.active_sequence().unwrap().duration();
    let r = s.execute("transcript.removeFillers", json!({})).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(!words(&mut s).contains(&"um".to_string()));
    let r = s.execute("transcript.removePauses", json!({"minSeconds": 1.0, "keepSeconds": 0.1})).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    let after = s.active_sequence().unwrap().duration();
    assert!(after < before - Tick::from_seconds_f64(1.0), "the pause and the filler are gone");
    assert_eq!(words(&mut s).len(), 5);
    s.active_sequence().unwrap().check().unwrap();

    let r = s.execute("transcript.createCaptions", json!({"maxChars": 32})).unwrap();
    assert_eq!(r["captions"], 2, "one caption per speaker: {r}");
    let q = s.active_sequence().unwrap();
    let tr = &q.caption_tracks[0];
    assert_eq!(tr.captions[0].text, "Hello world.");
    assert_eq!(tr.captions[1].speaker.as_deref(), Some("Speaker 2"));
    q.check().unwrap();
}

#[test]
fn set_delete_and_models() {
    let (mut s, item, _) = session();
    let t = json!({"language": "en", "words": [
        {"text": "b", "start": 2000, "end": 3000, "speaker": 1},
        {"text": "a", "start": 0, "end": 1000},
    ]});
    let r = s.execute("transcript.set", json!({"item": item.0, "transcript": t})).unwrap();
    assert_eq!(r["words"], 2);
    let tr = &s.project.transcripts[&item];
    assert_eq!(tr.words[0].text, "a", "normalized: sorted");
    assert_eq!(tr.speakers.len(), 2, "missing speaker labels added");
    assert_eq!(tr.source, "imported");
    assert!(s.execute("transcript.set", json!({"item": 999_999, "transcript": {}})).is_err());
    assert!(s.execute("transcript.set", json!({"item": item.0, "transcript": {"words": 3}})).is_err());

    // survives save/load
    let bytes = filmcraft_format::encode(&s.project, true);
    let back = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(back.project.transcripts[&item].words.len(), 2);

    s.execute("transcript.delete", json!({"items": [item.0]})).unwrap();
    assert!(s.project.transcripts.is_empty());
    assert!(s.execute("transcript.delete", json!({})).is_err());

    let m = s.execute("transcript.models", json!({})).unwrap();
    assert_eq!(m["available"], filmcraft_speech::available());
    assert!(m["models"].as_array().unwrap().iter().any(|x| x["id"] == "whisper-base"));
}

#[test]
fn generate_without_a_transcriber() {
    let (mut s, item, _) = session();
    s.transcriber = None;
    let e = s.execute("transcript.generate", json!({"items": [item.0], "model": "nope"})).unwrap_err().to_string();
    // a build without speech-to-text says that first: the command is disabled (#97)
    let why = if filmcraft_speech::available() { "unknown speech model" } else { "not available in this build" };
    assert!(e.contains(why), "{e}");
    if !filmcraft_speech::available() {
        assert!(!s.is_enabled("sequence.transcribe"), "Transcribe Sequence follows transcript.generate");
        let e = s.execute("transcript.generate", json!({"items": [item.0]})).unwrap_err().to_string();
        assert!(e.contains("whisper") && e.contains("not available"), "{e}");
        #[cfg(not(feature = "speech-download"))]
        assert!(s.execute("transcript.downloadModel", json!({})).unwrap_err().to_string().contains("not available"));
    }
    // defaults to the media of the open sequence's audio clips
    s.transcriber = Some(Arc::new(FixedTranscriber { transcript: Transcript::default(), id: "empty".into() }));
    assert!(s.is_enabled("sequence.transcribe"), "an installed recogniser enables Transcribe Sequence");
    let r = s.execute("transcript.generate", json!({})).unwrap();
    assert!(r["items"].as_array().unwrap().len() >= 2, "{r}");
}

/// Wait for the transcription jobs of `s` to be applied (the app does this once per frame).
fn apply_jobs(s: &mut Session) {
    for _ in 0..400 {
        s.poll_persistence();
        if s.transcript_jobs.is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the transcription job did not finish");
}

#[test]
fn a_background_transcription_is_a_job_that_ends_in_one_undo_step() {
    let (mut s, item, _) = session();
    let r = s.execute("transcript.generate", json!({"items": [item.0], "background": true})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    let job = r["job"].as_u64().unwrap();
    assert!(s.jobs.iter().any(|j| j.id == job && j.label.starts_with("Transcribing")), "the job is listed");
    apply_jobs(&mut s);
    assert_eq!(s.project.transcripts[&item].words.len(), 6);
    assert!(s.jobs.iter().find(|j| j.id == job).unwrap().progress.finished.load(std::sync::atomic::Ordering::Relaxed));
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.project.transcripts.is_empty(), "one undo step takes it out");
}

/// A recogniser that keeps going until it is told to stop.
struct Endless;

impl filmcraft_speech::Transcriber for Endless {
    fn id(&self) -> String {
        "endless".into()
    }
    fn transcribe(
        &self,
        _: &[f32],
        _: &filmcraft_speech::Options,
        progress: filmcraft_speech::ProgressFn,
    ) -> Result<Transcript, filmcraft_speech::SpeechError> {
        loop {
            if !progress(0.1, "Transcribing") {
                return Err(filmcraft_speech::SpeechError::Cancelled);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[test]
fn stopping_a_background_transcription_changes_nothing() {
    let (mut s, item, _) = session();
    s.transcriber = Some(Arc::new(Endless));
    let r = s.execute("transcript.generate", json!({"items": [item.0], "background": true})).unwrap();
    let job = r["job"].as_u64().unwrap();
    s.jobs.iter().find(|j| j.id == job).unwrap().progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    apply_jobs(&mut s);
    assert!(s.project.transcripts.is_empty());
    assert!(!s.history.can_undo(), "a stopped job leaves no undo step");
}

#[test]
fn the_clip_selected_on_the_timeline_is_the_one_transcribed() {
    let (mut s, item, _) = session();
    let q = s.active_sequence().unwrap();
    let all: std::collections::BTreeSet<_> = q.audio_tracks.iter().flat_map(|t| t.items.iter().map(|i| i.item)).collect();
    assert!(all.len() > 1, "the demo has more than one audio clip, or this proves nothing: {all:?}");
    s.state.selection = vec![q.audio_tracks[0].items[0].id];
    let r = s.execute("transcript.generate", json!({})).unwrap();
    assert_eq!(r["items"].as_array().unwrap().len(), 1, "only the selected clip's media: {r} of {all:?}");
    assert_eq!(r["items"][0]["item"], item.0);
}

#[test]
fn the_model_chosen_in_settings_gives_way_to_one_that_is_here() {
    use super::transcript::pick_model;
    let here = |ids: &'static [&'static str]| move |m: &str| ids.contains(&m);
    // the Settings choice, when it is here
    assert_eq!(pick_model(None, "whisper-base", here(&["whisper-base", "whisper-small"])), "whisper-base");
    // not here: the default (the one the installer ships), then the others
    assert_eq!(pick_model(None, "whisper-base", here(&["whisper-small"])), "whisper-small");
    assert_eq!(pick_model(None, "whisper-small", here(&["whisper-tiny"])), "whisper-tiny");
    // nothing here: the Settings choice stays, and the error names it
    assert_eq!(pick_model(None, "whisper-base", here(&[])), "whisper-base");
    // a model asked for by name is used as asked, here or not
    assert_eq!(pick_model(Some("whisper-tiny"), "whisper-small", here(&["whisper-small"])), "whisper-tiny");
}

/// A clip picked in the Project panel that is not on the Timeline at all is transcribed (with no clip selected on the Timeline): the
/// transcript is kept with the clip, so it is there when the clip is edited in.
#[test]
fn a_clip_selected_in_the_project_panel_is_transcribed_without_being_on_the_timeline() {
    let (mut s, _, _) = session();
    let samples = vec![0.1f32; 16_000 * 2];
    let wav = filmcraft_media::wav::write_wav16(&samples, 1, 16_000);
    let loose = crate::commands::import_bytes(&mut s, "loose.wav", Arc::from(wav), None).unwrap();
    assert!(!s.active_sequence().unwrap().audio_tracks.iter().flat_map(|t| &t.items).any(|i| i.item == loose), "not on the Timeline");
    s.execute("edit.deselectAll", json!({})).unwrap();
    s.execute("project.select", json!({"items": [loose.0]})).unwrap();
    assert!(s.state.selection.is_empty());
    let r = s.execute("transcript.generate", json!({})).unwrap();
    assert_eq!(r["items"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["items"][0]["item"], loose.0);
    assert!(s.project.transcripts.contains_key(&loose));
    // one undo step takes it away again
    s.execute("edit.undo", json!({})).unwrap();
    assert!(!s.project.transcripts.contains_key(&loose));
}

/// `transcript.targets` says what Transcribe would transcribe (the same choice), and `scope: "sequence"` is the sequence's audio
/// whatever is selected.
#[test]
fn transcript_targets_name_what_would_be_transcribed_and_the_sequence_scope_ignores_selections() {
    let (mut s, item, _) = session();
    let q = s.active_sequence().unwrap();
    let in_sequence: std::collections::BTreeSet<_> = q.audio_tracks.iter().flat_map(|t| t.items.iter().map(|i| i.item)).collect();
    let first_clip = q.audio_tracks[0].items[0].id;
    // nothing selected: the sequence
    let r = s.execute("transcript.targets", json!({})).unwrap();
    assert_eq!(r["scope"], "sequence");
    assert_eq!(r["items"].as_array().unwrap().len(), in_sequence.len());
    assert!(r["items"][0]["words"].is_null(), "not transcribed yet");
    assert_eq!(r["items"][0]["audio"], true);
    // a clip picked in the Project panel
    let samples = vec![0.1f32; 16_000];
    let wav = filmcraft_media::wav::write_wav16(&samples, 1, 16_000);
    let loose = crate::commands::import_bytes(&mut s, "loose.wav", Arc::from(wav), None).unwrap();
    s.execute("project.select", json!({"items": [loose.0]})).unwrap();
    let r = s.execute("transcript.targets", json!({})).unwrap();
    assert_eq!(
        (r["scope"].clone(), r["items"][0]["item"].clone(), r["items"][0]["name"].clone()),
        (json!("projectSelection"), json!(loose.0), json!("loose.wav"))
    );
    // a clip selected on the Timeline wins over it
    s.state.selection = vec![first_clip];
    let r = s.execute("transcript.targets", json!({})).unwrap();
    assert_eq!((r["scope"].clone(), r["items"][0]["item"].clone()), (json!("timelineSelection"), json!(item.0)));
    // the sequence scope is the whole sequence's audio, not the selection
    let r = s.execute("transcript.targets", json!({"scope": "sequence"})).unwrap();
    assert_eq!(r["scope"], "sequence");
    assert_eq!(r["items"].as_array().unwrap().len(), in_sequence.len());
    let done = s.execute("transcript.generate", json!({"scope": "sequence"})).unwrap();
    assert_eq!(done["items"].as_array().unwrap().len(), in_sequence.len(), "{done}");
    // and a transcript shows as its word count
    let r = s.execute("transcript.targets", json!({"items": [item.0]})).unwrap();
    assert_eq!((r["scope"].clone(), r["items"][0]["words"].clone()), (json!("items"), json!(6)));
}

/// A nest is not media: Transcribe on it (or on a sequence made of nests) transcribes the media inside it, where the transcript belongs.
#[test]
fn a_nest_is_transcribed_as_the_media_inside_it() {
    use filmcraft_project::TrackKind;
    let (mut s, item, _) = session();
    let v1: Vec<u64> = s.active_sequence().unwrap().tracks(TrackKind::Video)[0].items.iter().take(3).map(|c| c.id.0).collect();
    s.execute("timeline.select", json!({"clips": v1})).unwrap();
    let nest = ItemId(s.execute("sequence.makeSubsequence", json!({"name": "Nest"})).unwrap()["sequence"].as_u64().unwrap());
    let inside: Vec<ItemId> = s.project.sequence(nest).unwrap().audio_tracks.iter().flat_map(|t| t.items.iter().map(|i| i.item)).collect();
    assert!(!inside.is_empty() && inside.contains(&item), "the nest has sound from the media");
    let r = s.execute("transcript.targets", json!({"items": [nest.0]})).unwrap();
    let got: Vec<u64> = r["items"].as_array().unwrap().iter().map(|t| t["item"].as_u64().unwrap()).collect();
    assert!(got.contains(&item.0) && got.iter().all(|g| inside.iter().any(|i| i.0 == *g)), "the media in the nest, not the nest: {r}");
    assert!(r["items"].as_array().unwrap().iter().all(|t| t["audio"] == true));
    let r = s.execute("transcript.generate", json!({"items": [nest.0]})).unwrap();
    assert!(!r["items"].as_array().unwrap().is_empty(), "{r}");
    assert!(s.project.transcripts.contains_key(&item), "kept with the media");
    // a nest inside a nest, and a sequence of nests as the sequence scope
    let outer = ItemId(s.execute("file.newSequence", json!({"name": "Outer"})).unwrap()["sequence"].as_u64().unwrap());
    s.execute("sequence.open", json!({"item": outer.0})).unwrap();
    s.execute("timeline.place", json!({"item": nest.0, "seconds": 0.0})).unwrap();
    assert!(s.active_sequence().unwrap().audio_tracks.iter().flat_map(|t| &t.items).any(|i| i.item == nest), "placed as a nest");
    let r = s.execute("transcript.targets", json!({"scope": "sequence"})).unwrap();
    assert!(r["items"].as_array().unwrap().iter().any(|t| t["item"] == item.0), "{r}");
}

/// A long recording is read a minute at a time (one read of it all hit the audio buffer limit and was reported as "can not be read"),
/// and the read can be stopped.
#[test]
fn a_long_recording_is_read_in_pieces_end_to_end_and_the_read_can_be_stopped() {
    let (mut s, _, _) = session();
    let secs = 150usize;
    let samples: Vec<f32> = (0..16_000 * secs).map(|i| (i % 16_000) as f32 / 32_000.0).collect();
    let wav = filmcraft_media::wav::write_wav16(&samples, 1, 16_000);
    let loose = crate::commands::import_bytes(&mut s, "long.wav", Arc::from(wav), None).unwrap();
    let src = crate::transcript::item_audio_source(&s, loose).expect("has audio");
    let mut seen = Vec::new();
    let all = crate::transcript::read_audio(&src, &mut |f| {
        seen.push(f);
        true
    })
    .unwrap();
    assert_eq!(all.len(), 16_000 * secs);
    assert_eq!(seen.len(), 3, "150 s is three reads of a minute at most: {seen:?}");
    assert!(seen.windows(2).all(|w| w[0] < w[1]) && seen[0] == 0.0);
    for at in [0usize, 59_999, 60_000, 60_001, 120_000, 16_000 * secs - 1] {
        assert!((all[at] - samples[at]).abs() < 1e-3, "continuous at {at}: {} vs {}", all[at], samples[at]);
    }
    let mut n = 0;
    let stopped = crate::transcript::read_audio(&src, &mut |_| {
        n += 1;
        n < 2
    });
    assert_eq!(stopped.unwrap_err(), "stopped");
}

/// The captions made from a transcript go on the caption track that was added to be filled, not on a track of their own; a track
/// that already has captions is left as it is and the next ones get a new track.
#[test]
fn captions_from_the_transcript_land_on_the_empty_caption_track() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let mine = s.execute("captions.newTrack", json!({"name": "Subtitle"})).unwrap()["track"].as_u64().unwrap();
    let tracks = |s: &Session| s.active_sequence().unwrap().caption_tracks.len();
    let before = tracks(&s);
    let r = s.execute("transcript.createCaptions", json!({})).unwrap();
    assert_eq!((r["track"].as_u64(), r["created"].clone()), (Some(mine), json!(false)), "{r}");
    assert_eq!(tracks(&s), before, "no track was added");
    let q = s.active_sequence().unwrap();
    let t = q.caption_tracks.iter().find(|t| t.id.0 == mine).unwrap();
    assert!(!t.captions.is_empty() && t.name == "Subtitle");
    let n = t.captions.len();
    // it has captions now: the next go on a new track and these stay
    let r = s.execute("transcript.createCaptions", json!({"track": mine})).unwrap();
    assert_eq!(r["created"], true, "{r}");
    assert_eq!(tracks(&s), before + 1);
    assert_eq!(s.active_sequence().unwrap().caption_tracks.iter().find(|t| t.id.0 == mine).unwrap().captions.len(), n);
}

/// Transcribe and make the captions in one go, for a sequence nobody has transcribed yet: in the job, and straight.
#[test]
fn transcribing_can_make_the_captions_once_the_words_are_in() {
    let (mut s, item, _) = session();
    let mine = s.execute("captions.newTrack", json!({})).unwrap()["track"].as_u64().unwrap();
    let r = s.execute("transcript.generate", json!({"scope": "sequence", "background": true, "thenCaptions": {"maxChars": 42}})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    assert!(s.active_sequence().unwrap().caption_tracks.iter().all(|t| t.captions.is_empty()), "not before the words are in");
    apply_jobs(&mut s);
    assert!(s.project.transcripts.contains_key(&item));
    let t = s.active_sequence().unwrap().caption_tracks.iter().find(|t| t.id.0 == mine).unwrap();
    assert!(!t.captions.is_empty(), "the captions are on the track");
    // straight
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let r = s.execute("transcript.generate", json!({"scope": "sequence", "thenCaptions": true})).unwrap();
    assert!(r["captions"]["captions"].as_u64().unwrap() > 0, "{r}");
}

/// A sequence made of nests has the words of the media inside them: it reads, and makes captions, as the nest does.
#[test]
fn a_sequence_of_nests_has_the_transcript_of_the_media_in_them() {
    use filmcraft_project::TrackKind;
    let (mut s, item, _) = session();
    let v1: Vec<u64> = s.active_sequence().unwrap().tracks(TrackKind::Video)[0].items.iter().take(3).map(|c| c.id.0).collect();
    s.execute("timeline.select", json!({"clips": v1})).unwrap();
    let nest = ItemId(s.execute("sequence.makeSubsequence", json!({"name": "Nest"})).unwrap()["sequence"].as_u64().unwrap());
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    s.execute("sequence.open", json!({"item": nest.0})).unwrap();
    let inner = words(&mut s);
    assert!(!inner.is_empty(), "the nest itself has words");
    let outer = ItemId(s.execute("file.newSequence", json!({"name": "Outer"})).unwrap()["sequence"].as_u64().unwrap());
    s.execute("sequence.open", json!({"item": outer.0})).unwrap();
    s.execute("timeline.place", json!({"item": nest.0, "seconds": 0.0})).unwrap();
    assert!(s.active_sequence().unwrap().audio_tracks.iter().flat_map(|t| &t.items).any(|i| i.item == nest), "placed as a nest");
    assert_eq!(words(&mut s), inner, "the same words, heard through the nest");
    s.execute("captions.newTrack", json!({})).unwrap();
    let r = s.execute("transcript.createCaptions", json!({})).unwrap();
    assert!(r["captions"].as_u64().unwrap() > 0 && r["created"] == false, "{r}");
}

/// Transcribing, reading and captioning can be limited to one audio track: the other tracks' media is not transcribed, and what plays
/// over it on a track above does not take its words.
#[test]
fn the_transcript_can_be_of_one_audio_track() {
    let (mut s, item, _) = session();
    let (a1, a2, other) = {
        let q = s.active_sequence().unwrap();
        (q.audio_tracks[0].id, q.audio_tracks[1].id, q.audio_tracks[1].items[0].clone())
    };
    assert_ne!(other.item, item, "the second track has other media");
    let ids = |s: &mut Session, p: serde_json::Value| -> Vec<u64> {
        s.execute("transcript.targets", p).unwrap()["items"].as_array().unwrap().iter().map(|t| t["item"].as_u64().unwrap()).collect()
    };
    let all = ids(&mut s, json!({"scope": "sequence"}));
    assert!(all.contains(&item.0) && all.contains(&other.item.0));
    assert!(s.execute("transcript.setTrack", json!({"track": 99_999})).is_err(), "a track of this sequence");
    s.execute("transcript.setTrack", json!({"track": a2.0})).unwrap();
    assert_eq!(ids(&mut s, json!({"scope": "sequence"})), [other.item.0], "only the media on that track");
    assert_eq!(s.execute("transcript.targets", json!({})).unwrap()["track"], a2.0);
    s.execute("transcript.setTrack", json!({"track": a1.0})).unwrap();
    assert!(!ids(&mut s, json!({"scope": "sequence"})).contains(&other.item.0));
    s.execute("transcript.setTrack", json!({"track": null})).unwrap();
    assert_eq!(ids(&mut s, json!({"scope": "sequence"})), all);

    // words of both tracks at the same time: the one above takes them unless the one below is the track chosen
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let at = |x: f64| (other.source_in + Tick::from_seconds_f64(x)).0;
    let ws = json!([{"text": "Below", "start": at(0.2), "end": at(0.5), "speaker": 0}, {"text": "voice", "start": at(0.6), "end": at(0.9), "speaker": 0}]);
    s.execute("transcript.set", json!({"item": other.item.0, "transcript": {"language": "en", "words": ws}})).unwrap();
    assert!(!words(&mut s).contains(&"Below".to_string()), "heard under the first track's words: {:?}", words(&mut s));
    s.execute("transcript.setTrack", json!({"track": a2.0})).unwrap();
    assert_eq!(words(&mut s), ["Below", "voice"]);
    s.execute("captions.newTrack", json!({})).unwrap();
    s.execute("transcript.createCaptions", json!({})).unwrap();
    let text: Vec<String> = s.active_sequence().unwrap().caption_tracks.iter().flat_map(|t| t.captions.iter().map(|c| c.text.clone())).collect();
    assert_eq!(text.join(" "), "Below voice", "captions from that track alone");
    s.execute("transcript.setTrack", json!({"track": a1.0})).unwrap();
    assert!(!words(&mut s).contains(&"Below".to_string()));
}

/// Names and terms reach the recogniser: from the parameter, else from Settings ▸ Media Analysis &
/// Transcription, and not at all when both are empty.
#[test]
fn the_vocabulary_is_given_to_the_speech_model() {
    use filmcraft_speech::{Options, ProgressFn, SpeechError, Transcriber};
    use std::sync::Mutex;
    struct Recording(Arc<Mutex<Vec<Option<String>>>>);
    impl Transcriber for Recording {
        fn id(&self) -> String {
            "recording".into()
        }
        fn transcribe(&self, _audio: &[f32], opts: &Options, _progress: ProgressFn) -> Result<Transcript, SpeechError> {
            self.0.lock().unwrap().push(opts.prompt.clone());
            Ok(Transcript { language: "en".into(), ..Default::default() })
        }
    }
    let (mut s, item, _) = session();
    let seen = Arc::new(Mutex::new(Vec::new()));
    s.transcriber = Some(Arc::new(Recording(seen.clone())));
    let generate = |s: &mut Session, params: serde_json::Value| {
        let mut p = params;
        p["items"] = json!([item.0]);
        s.execute("transcript.generate", p).unwrap();
    };
    generate(&mut s, json!({}));
    generate(&mut s, json!({"vocabulary": "Nebuchadnezzar, Shadrach"}));
    s.execute("prefs.set", json!({"key": "mediaAnalysis.vocabulary", "value": "Gilead, Lyra"})).unwrap();
    generate(&mut s, json!({}));
    generate(&mut s, json!({"vocabulary": "  "}));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, [None, Some("Nebuchadnezzar, Shadrach".to_string()), Some("Gilead, Lyra".to_string()), None], "{seen:?}");
}

/// Correcting a word and Find and Replace: one undo step each, over the transcripts and the captions of
/// the open sequence, and nothing is edited when nothing is found.
#[test]
fn words_are_corrected_one_at_a_time_and_by_find_and_replace() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let before = s.project.transcripts[&item].clone();
    // "um" is the second word
    s.execute("transcript.editWord", json!({"item": item.0, "index": 1, "text": "umm"})).unwrap();
    assert_eq!(words(&mut s)[..3], ["Hello", "umm", "world."]);
    assert_eq!(s.project.transcripts[&item].words[1].confidence, 1.0);
    // several words share the old word's time; none removes it
    s.execute("transcript.editWord", json!({"item": item.0, "index": 1, "text": "well um"})).unwrap();
    let t = &s.project.transcripts[&item];
    assert_eq!(t.words.len(), 7);
    assert_eq!((t.words[1].start, t.words[2].end), (before.words[1].start, before.words[1].end));
    s.execute("transcript.editWord", json!({"item": item.0, "index": 1, "text": ""})).unwrap();
    assert_eq!(s.project.transcripts[&item].words.len(), 6);
    assert!(s.execute("transcript.editWord", json!({"item": item.0, "index": 99, "text": "x"})).is_err());
    // each was one undo step
    for _ in 0..3 {
        s.execute("edit.undo", json!({})).unwrap();
    }
    assert_eq!(s.project.transcripts[&item], before);

    // Find and Replace: words and the captions made from them
    s.execute("transcript.createCaptions", json!({})).unwrap();
    let caption_text = |s: &Session| {
        s.active_sequence().unwrap().caption_tracks.iter().flat_map(|t| t.captions.iter()).map(|c| c.text.clone()).collect::<Vec<_>>().join(" | ")
    };
    assert!(caption_text(&s).contains("Hello"), "{}", caption_text(&s));
    let r = s.execute("transcript.replaceText", json!({"find": "hello", "replace": "Howdy"})).unwrap();
    assert_eq!((r["words"].as_u64(), r["captions"].as_u64()), (Some(1), Some(1)), "{r}");
    assert_eq!(words(&mut s)[0], "Howdy");
    assert!(caption_text(&s).contains("Howdy") && !caption_text(&s).contains("Hello"), "{}", caption_text(&s));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(words(&mut s)[0], "Hello");
    assert!(caption_text(&s).contains("Hello"));
    // not found: an error, and nothing on the undo stack
    let depth = s.history.undo.len();
    assert!(s.execute("transcript.replaceText", json!({"find": "nothing like this", "replace": "x"})).is_err());
    assert_eq!(s.history.undo.len(), depth);
    // only the transcripts
    s.execute("transcript.replaceText", json!({"find": "Hello", "replace": "Hi", "captions": false, "matchCase": true})).unwrap();
    assert!(caption_text(&s).contains("Hello") && words(&mut s)[0] == "Hi");
}

/// Editing the transcript as text: only what differs changes, with the timing of the untouched words kept.
#[test]
fn the_transcript_is_edited_as_text() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let before = s.project.transcripts[&item].clone();
    let text = |s: &mut Session| words(s).join(" ");
    assert_eq!(text(&mut s), "Hello um world. Second speaker here.");
    // no change: nothing is edited, nothing is undoable
    let depth = s.history.undo.len();
    let r = s.execute("transcript.applyText", json!({"text": "Hello um world.\n\nSecond  speaker\nhere."})).unwrap();
    assert_eq!(r["changed"], 0, "white space is not a change: {r}");
    assert_eq!(s.history.undo.len(), depth);
    // one word corrected, one removed, one typed in, in one undo step
    let r = s.execute("transcript.applyText", json!({"text": "Hello world. Second speaker names here."})).unwrap();
    assert_eq!((r["replaced"].as_u64(), r["removed"].as_u64(), r["added"].as_u64()), (Some(0), Some(1), Some(1)), "{r}");
    assert_eq!(text(&mut s), "Hello world. Second speaker names here.");
    assert_eq!(s.history.undo.len(), depth + 1, "one undo step");
    // the words nobody touched keep their time and speaker
    let t = &s.project.transcripts[&item];
    let hello = |t: &filmcraft_project::Transcript, w: &str| t.words.iter().find(|x| x.text == w).cloned().unwrap();
    assert_eq!((hello(t, "Hello").start, hello(t, "Hello").end), (before.words[0].start, before.words[0].end));
    assert_eq!(hello(t, "Second").speaker, Some(1));
    // the word typed in sits between "speaker" and "here.", in time, and has a speaker
    let (names, a, b) = (hello(t, "names"), hello(t, "speaker"), hello(t, "here."));
    assert!(a.end <= names.start && names.end <= b.start + Tick(1) && names.start < names.end, "{a:?} {names:?} {b:?}");
    assert_eq!(names.speaker, Some(1));
    assert!(t.check().is_ok(), "{:?}", t.check());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.transcripts[&item], before);
    // a word replaced by two: they share its time; the whole text replaced from the start and the end
    s.execute("transcript.applyText", json!({"text": "Well hello. Hello um world. Second speaker here, friends and neighbours"})).unwrap();
    let t = s.project.transcripts[&item].clone();
    assert_eq!(t.text(), "Well hello. Hello um world. Second speaker here, friends and neighbours");
    assert!(t.check().is_ok(), "{:?}", t.check());
    assert!(t.words[0].start < t.words[2].start, "typed in at the start, before the first word");
    assert_eq!(t.words.last().unwrap().end, before.words.last().unwrap().end, "four words in the time of one: the last ends where it ended");
    // typed in after the last word: after it, in time
    s.execute("transcript.applyText", json!({"text": "Well hello. Hello um world. Second speaker here, friends and neighbours amen"})).unwrap();
    let t = s.project.transcripts[&item].clone();
    let (prev, last) = (&t.words[t.words.len() - 2], t.words.last().unwrap());
    assert_eq!(last.text, "amen");
    assert!(prev.end <= last.start && last.start < last.end && t.check().is_ok(), "{prev:?} {last:?}");
    // an empty text deletes the words (the transcript stays, with none)
    let r = s.execute("transcript.applyText", json!({"text": ""})).unwrap();
    assert_eq!(r["removed"], 12, "{r}");
    assert!(s.project.transcripts[&item].words.is_empty());
}

/// A caption edit goes back to the transcript: a corrected word, an added word, a removed one; in one undo step; not when the
/// caption is not what the transcript says, and not when the setting is off.
#[test]
fn caption_edits_are_carried_back_to_the_transcript() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    s.execute("transcript.createCaptions", json!({"maxChars": 20})).unwrap();
    let before = s.project.transcripts[&item].clone();
    let captions = |s: &Session| -> Vec<(u64, String)> {
        s.active_sequence().unwrap().caption_tracks.iter().flat_map(|t| t.captions.iter()).map(|c| (c.id.0, c.text.clone())).collect()
    };
    let (first_id, first_text) = captions(&s)[0].clone();
    assert!(first_text.contains("Hello"), "{first_text:?}");
    // a word corrected and a word added
    let edited = first_text.replace("um", "umm").replace("world.", "wide world.");
    let r = s.execute("captions.setText", json!({"caption": first_id, "text": edited})).unwrap();
    assert!(r["transcriptWords"].as_u64().is_some_and(|n| n >= 2), "{r}");
    let words_now = words(&mut s).join(" ");
    assert!(words_now.contains("umm") && words_now.contains("wide world."), "{words_now}");
    assert!(words_now.contains("Second speaker here."), "the other captions' words are as they were: {words_now}");
    assert!(s.project.transcripts[&item].check().is_ok());
    // the caption and the words are one undo step
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.transcripts[&item], before);
    assert_eq!(captions(&s)[0].1, first_text);
    // the setting off (or `transcript: false`): the caption alone
    s.execute("captions.setText", json!({"caption": first_id, "text": "Hello there", "transcript": false})).unwrap();
    assert_eq!(s.project.transcripts[&item], before);
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("prefs.set", json!({"key": "mediaAnalysis.captionsUpdateTranscript", "value": false})).unwrap();
    let r = s.execute("captions.setText", json!({"caption": first_id, "text": "Hello there"})).unwrap();
    assert_eq!(r, serde_json::Value::Null);
    assert_eq!(s.project.transcripts[&item], before);
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("prefs.set", json!({"key": "mediaAnalysis.captionsUpdateTranscript", "value": true})).unwrap();
    // a caption written by hand (it no longer says what the transcript says) is not carried back
    s.execute("captions.setText", json!({"caption": first_id, "text": "Totally different", "transcript": false})).unwrap();
    let r = s.execute("captions.setText", json!({"caption": first_id, "text": "Totally different words"})).unwrap();
    assert_eq!(r, serde_json::Value::Null, "{r}");
    assert_eq!(s.project.transcripts[&item], before);
}

/// Editing a caption's text in the Captions tab also edits the transcript words under it: a corrected word, a word
/// added, one removed. A caption that is not what the transcript says (hand-written, or in another language) is
/// edited alone, and the setting (or `transcript: false`) turns it off.
#[test]
fn a_caption_edit_carries_back_to_the_transcript() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    s.execute("transcript.createCaptions", json!({"maxChars": 20})).unwrap();
    let captions = |s: &Session| -> Vec<(filmcraft_project::ClipId, String)> {
        s.active_sequence().unwrap().caption_tracks.iter().flat_map(|t| t.captions.iter()).map(|c| (c.id, c.text.clone())).collect()
    };
    let before = s.project.transcripts[&item].clone();
    let (first, first_text) = captions(&s)[0].clone();
    assert!(first_text.starts_with("Hello"), "{first_text}");
    let depth = s.history.undo.len();

    // a corrected word: the caption and the transcript say it
    let r = s.execute("captions.setText", json!({"caption": first.0, "text": first_text.replace("um", "umm")})).unwrap();
    assert_eq!(r["transcriptWords"], 1, "one word changed: {r}");
    assert_eq!(words(&mut s)[..3], ["Hello", "umm", "world."]);
    assert_eq!(s.history.undo.len(), depth + 1, "one undo step for both");
    // the untouched words keep their time
    let t = &s.project.transcripts[&item];
    assert_eq!((t.words[0].start, t.words[0].end), (before.words[0].start, before.words[0].end));
    assert!(t.check().is_ok());

    // a word added in the caption is added to the transcript, in time after the word before it
    let edited = captions(&s)[0].1.clone();
    s.execute("captions.setText", json!({"caption": first.0, "text": format!("{edited} everyone")})).unwrap();
    let w = words(&mut s);
    assert_eq!(w[..4], ["Hello", "umm", "world.", "everyone"], "{w:?}");
    let t = &s.project.transcripts[&item];
    assert!(t.words[2].end <= t.words[3].start && t.words[3].start < t.words[3].end, "{:?}", &t.words[..5]);
    assert!(t.check().is_ok());

    // undo takes the caption and the transcript back together
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.transcripts[&item], before);
    assert_eq!(captions(&s)[0].1, first_text);

    // not for this edit: the parameter, then the setting
    s.execute("captions.setText", json!({"caption": first.0, "text": "Howdy um world.", "transcript": false})).unwrap();
    assert_eq!(s.project.transcripts[&item], before, "asked not to");
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("prefs.set", json!({"key": "mediaAnalysis.captionsUpdateTranscript", "value": false})).unwrap();
    s.execute("captions.setText", json!({"caption": first.0, "text": "Howdy um world."})).unwrap();
    assert_eq!(s.project.transcripts[&item], before, "the setting is off");
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("prefs.set", json!({"key": "mediaAnalysis.captionsUpdateTranscript", "value": true})).unwrap();

    // a caption that is not what the transcript says there is edited alone: here one changed by itself (another language)
    s.execute("captions.setText", json!({"caption": first.0, "text": "Bonjour tout le monde", "transcript": false})).unwrap();
    let r = s.execute("captions.setText", json!({"caption": first.0, "text": "Bonjour tout le monde, encore"})).unwrap();
    assert_eq!(r, serde_json::Value::Null, "the words under it were not these words: {r}");
    assert_eq!(s.project.transcripts[&item], before);
    assert_eq!(captions(&s)[0].1, "Bonjour tout le monde, encore");
}

/// A caption that already differs from the transcript (a word was corrected in it by hand, before captions followed the
/// transcript) still carries a new change back, to the words that still line up; a change in the part that does not is the
/// caption's alone.
#[test]
fn a_caption_that_has_drifted_from_the_transcript_still_carries_a_change_back() {
    let (mut s, item, _) = session();
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    s.execute("transcript.createCaptions", json!({"maxChars": 100})).unwrap();
    let caption = s.active_sequence().unwrap().caption_tracks.iter().flat_map(|t| t.captions.iter()).next().unwrap().clone();
    assert_eq!(caption.text.replace('\n', " "), "Hello um world.", "{caption:?}");
    let before = s.project.transcripts[&item].clone();
    // a word of the caption changed by hand, with the transcript left alone: the two differ now
    s.execute("captions.setText", json!({"caption": caption.id.0, "text": "Hello ummm world.", "transcript": false})).unwrap();
    assert_eq!(s.project.transcripts[&item], before);
    // a word added at the end: that is carried back, after "world."
    let r = s.execute("captions.setText", json!({"caption": caption.id.0, "text": "Hello ummm world. again"})).unwrap();
    assert_eq!(r["transcriptWords"], 1, "{r}");
    assert_eq!(words(&mut s).join(" "), "Hello um world. again Second speaker here.");
    // a correction of a word the transcript has no counterpart for ("ummm") is not made there
    let r = s.execute("captions.setText", json!({"caption": caption.id.0, "text": "Hello umm world. again"})).unwrap();
    assert_eq!(words(&mut s).join(" "), "Hello um world. again Second speaker here.", "{r}");
    // a word that does line up is carried: "world." becomes "wide world."
    s.execute("captions.setText", json!({"caption": caption.id.0, "text": "Hello umm wide world. again"})).unwrap();
    assert_eq!(words(&mut s).join(" "), "Hello um wide world. again Second speaker here.");
    assert!(s.project.transcripts[&item].check().is_ok());
}

/// Real sermon words (the first 140 of a transcription), laid out as captions the way the Create Captions command does, then
/// 150 random caption edits (a word replaced, one added, one removed, in a random caption): after each, the words of every
/// caption are the words the transcript has under it, and the transcript stays well formed.
#[test]
fn many_caption_edits_keep_the_captions_and_the_transcript_in_step() {
    const SERMON: &str = "they both had pieces that each other wanted. Or no, Josh had a piece that Lexi wanted. And so Josh is trying to barter with her. And so he starts to barter with her and he's like, here, I'll give you this, and if you give me this. And she said no. And then he'd say another thing. And she said no. And so Josh, he started to get a little bit of an edge to him So he's just started giving outrageous stuff. I'm like, dude, you're going to ruin the game given all of this away. And she still said no. And so Josh at one point stands up and he's like, how much more do I have to offer you to give me your property? Why won't you do it? And Lexi just sat there and she's";
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    // a stretch of media long enough for the words, with sound, on its own sequence
    let bars = s.execute("file.newBarsAndTone", json!({"seconds": 120.0})).unwrap()["item"].as_u64().unwrap();
    s.execute("file.newSequence", json!({"name": "Stress", "fromItem": bars})).unwrap();
    let words: Vec<serde_json::Value> = SERMON
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": Tick::from_seconds_f64(i as f64 * 0.42).0, "end": Tick::from_seconds_f64(i as f64 * 0.42 + 0.36).0, "speaker": 0}))
        .collect();
    s.execute("transcript.set", json!({"item": bars, "transcript": {"language": "en", "words": words}})).unwrap();
    s.execute("transcript.createCaptions", json!({})).unwrap();
    let item = ItemId(bars);
    let caption_ids = |s: &Session| -> Vec<(u64, String)> {
        s.active_sequence()
            .unwrap()
            .caption_tracks
            .iter()
            .filter(|t| !t.is_scene_labels())
            .flat_map(|t| t.captions.iter())
            .map(|c| (c.id.0, c.text.clone()))
            .collect()
    };
    let n_captions = caption_ids(&s).len();
    assert!(n_captions >= 6, "{n_captions} captions");
    let core = |t: &str| t.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    // every caption's words are the transcript's words under it
    let in_step = |s: &Session| {
        let q = s.active_sequence().unwrap();
        let all = crate::transcript::sequence_words(s);
        for c in q.caption_tracks.iter().filter(|t| !t.is_scene_labels()).flat_map(|t| t.captions.iter()) {
            let under: Vec<String> = all
                .iter()
                .filter(|w| {
                    let mid = Tick(w.start.0 + (w.end.0 - w.start.0) / 2);
                    mid >= c.start && mid < c.end()
                })
                .map(|w| core(&w.text))
                .filter(|t| !t.is_empty())
                .collect();
            let said: Vec<String> = c.text.split_whitespace().map(core).filter(|t| !t.is_empty()).collect();
            assert_eq!(said, under, "a caption and the words under it differ");
        }
    };
    in_step(&s);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for round in 0..150 {
        let captions = caption_ids(&s);
        let (id, text) = captions[next(captions.len())].clone();
        let mut tokens: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        if tokens.is_empty() {
            continue;
        }
        let at = next(tokens.len());
        match next(3) {
            0 => tokens[at] = format!("fixed{round}"),
            1 => tokens.insert(at, format!("added{round}")),
            _ => {
                if tokens.len() > 1 {
                    tokens.remove(at);
                }
            }
        }
        s.execute("captions.setText", json!({"caption": id, "text": tokens.join(" ")})).unwrap();
        in_step(&s);
        assert!(s.project.transcripts[&item].check().is_ok(), "round {round}: {:?}", s.project.transcripts[&item].check());
    }
    // the transcript has the new words
    assert!(s.project.transcripts[&item].text().contains("added") || s.project.transcripts[&item].text().contains("fixed"));
}

/// `transcript.export` writes the sequence transcript as docx, doc, rtf and txt: a heading per speaker paragraph with
/// where it starts, the words under it, and the options leave the speakers or the times out.
#[test]
fn the_transcript_exports_as_text_rich_text_and_word_documents() {
    let (mut s, item, _) = session();
    assert!(s.execute("transcript.export", json!({"path": "x.docx"})).is_err(), "nothing to export before Transcribe");
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let dir = std::env::temp_dir().join(format!("rek-transcript-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n).to_string_lossy().into_owned();

    let r = s.execute("transcript.export", json!({"path": path("t.txt"), "title": "Sermon"})).unwrap();
    assert_eq!((r["format"].as_str(), r["paragraphs"].as_u64()), (Some("txt"), Some(2)), "{r}");
    let txt = std::fs::read_to_string(path("t.txt")).unwrap();
    assert!(txt.starts_with("Sermon\r\n\r\n"), "{txt}");
    assert!(txt.contains("Hello um world.\r\n") && txt.contains("Second speaker here.\r\n"), "{txt}");
    assert!(txt.contains(":") && txt.contains("Speaker"), "a heading with where each starts: {txt}");

    // the options: no times, no speakers
    s.execute("transcript.export", json!({"path": path("plain.txt"), "title": "", "timecodes": false, "speakers": false})).unwrap();
    assert_eq!(std::fs::read_to_string(path("plain.txt")).unwrap(), "Hello um world.\r\n\r\nSecond speaker here.\r\n\r\n");

    // the other formats, by extension and by `format`
    for (name, format) in [("t.rtf", None), ("t.doc", None), ("t.docx", None), ("noext", Some("docx"))] {
        let mut p = json!({"path": path(name)});
        if let Some(f) = format {
            p["format"] = json!(f);
        }
        s.execute("transcript.export", p).unwrap();
    }
    let rtf = std::fs::read_to_string(path("t.rtf")).unwrap();
    assert!(rtf.starts_with(r"{\rtf1") && rtf.contains("Hello um world."), "{rtf}");
    assert_eq!(std::fs::read(path("t.doc")).unwrap(), std::fs::read(path("t.rtf")).unwrap(), "a .doc holds the Rich Text");
    for name in ["t.docx", "noext"] {
        let z = std::fs::read(path(name)).unwrap();
        assert_eq!(&z[..4], b"PK\x03\x04", "{name} is a zip");
    }
    assert!(s.execute("transcript.export", json!({"path": path("t.pdf"), "format": "pdf"})).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// What the AI Transcript Scanner reads of a sequence (sequence seconds), and where a section it found is in the transcript.
#[test]
fn a_sequences_words_can_be_scanned_and_a_section_found_again() {
    let (mut s, item, start) = session();
    let seq = s.state.active_sequence.unwrap();
    assert!(crate::transcript::scan_words(&s, seq).is_empty(), "nothing transcribed yet");
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    let words = crate::transcript::scan_words(&s, seq);
    assert_eq!(words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), ["Hello", "um", "world.", "Second", "speaker", "here."]);
    assert!((words[0].1 - (start + Tick::from_seconds_f64(0.2)).seconds()).abs() < 1e-6, "in sequence time, not the media's");
    assert!(words.iter().all(|w| w.2 >= w.1));
    assert!(crate::transcript::scan_words(&s, ItemId(u64::MAX)).is_empty(), "not a sequence");
    // a section of words is found by its times, and a part of a word counts as the word
    assert_eq!(crate::transcript::word_span(&s, words[3].1, words[5].2), Some((3, 5)));
    assert_eq!(crate::transcript::word_span(&s, words[3].1 + 0.01, words[3].2 - 0.01), Some((3, 3)));
    assert_eq!(crate::transcript::word_span(&s, words[5].2 + 5.0, words[5].2 + 6.0), None, "past the last word");
    // an edit changes what the scan reads, which is how a section found before it is known to be out of date
    s.execute("transcript.extract", json!({"from": 1})).unwrap();
    assert_ne!(crate::transcript::scan_words(&s, seq), words);
}
