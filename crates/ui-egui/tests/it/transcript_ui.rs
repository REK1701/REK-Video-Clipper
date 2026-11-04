//! Headless UI test of the Text panel's Transcript tab: the Transcribe button, the word view,
//! clicking words (In/Out from the selection) and extracting the selected text.
//!
//! Set `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` to also render the window offscreen with wgpu and write
//! `transcript-*.png` there; without it no GPU is needed.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

/// Reproducible redraw cost for a long sequence transcript, with and without many search hits.
/// Run alone with `--ignored --nocapture`; timings are observations, not CI thresholds.
#[test]
#[ignore = "manual transcript performance measurement"]
fn long_transcript_redraw_benchmark() {
    let mut d = Driver::demo();
    let item = d.harness.state().session.active_sequence().unwrap().audio_tracks[0].items[0].item;
    let words: Vec<Value> = (0..10_000)
        .map(|i| {
            json!({"text": "hello", "start": filmcraft_time::Tick::from_seconds_f64(i as f64 * 0.4).0,
            "end": filmcraft_time::Tick::from_seconds_f64(i as f64 * 0.4 + 0.3).0, "speaker": (i / 40) % 2})
        })
        .collect();
    d.ok(
        "engine.execute",
        json!({"command": "transcript.set", "params": {"item": item.0,
        "transcript": {"language": "en", "speakers": [{"name": "First"}, {"name": "Second"}], "words": words}}}),
    );
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.harness.state_mut().ui.text_tab = "Transcript".into();
    // Extend only the synthetic fixture clip so all 10,000 words are actually laid out.
    let session = &mut d.harness.state_mut().session;
    let id = session.state.active_sequence.unwrap();
    let seq = std::sync::Arc::make_mut(&mut session.project).sequence_mut(id).unwrap();
    seq.audio_tracks[0].items.truncate(1);
    seq.audio_tracks[0].items[0].source_in = filmcraft_time::Tick::ZERO;
    seq.audio_tracks[0].items[0].duration = filmcraft_time::Tick::from_seconds_f64(4000.0);
    assert_eq!(filmcraft_engine::transcript::sequence_words(session).len(), 10_000);
    for query in ["", "hello"] {
        d.harness.state_mut().ui.transcript_search = query.into();
        d.frames(5);
        let mut times = Vec::new();
        for _ in 0..40 {
            let start = std::time::Instant::now();
            d.frames(1);
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!("transcript words=10000 query={query:?} p50_ms={:.3} p95_ms={:.3}", times[20], times[38]);
    }
}

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    snapshots: Option<std::path::PathBuf>,
}

impl Driver {
    fn demo() -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let snapshots = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").map(std::path::PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if snapshots.is_some() {
            b = b.wgpu();
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, snapshots };
        d.frames(4);
        d
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            let ctx = self.harness.ctx.clone();
            let mut raw = std::mem::take(self.harness.input_mut());
            eframe::App::raw_input_hook(self.harness.state_mut(), &ctx, &mut raw);
            *self.harness.input_mut() = raw;
            self.harness.step();
        }
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                assert_eq!(v["ok"], json!(true), "{method} {params} failed: {v}");
                return v["result"].clone();
            }
        }
        panic!("no reply to {method} {params}");
    }

    fn ids(&mut self, prefix: &str) -> Vec<String> {
        let v = self.ok("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().filter_map(|e| e["id"].as_str().map(str::to_string)).collect()
    }

    fn snapshot(&mut self, name: &str) {
        let Some(dir) = self.snapshots.clone() else { return };
        self.frames(2);
        match self.harness.render() {
            Ok(img) => {
                std::fs::create_dir_all(&dir).unwrap();
                img.save(dir.join(format!("transcript-{name}.png"))).unwrap();
            }
            Err(e) => eprintln!("snapshot {name} skipped: {e}"),
        }
    }
}

#[test]
fn transcript_tab_selects_and_extracts_words() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    assert_eq!(d.ids("text.scope.transcribe"), vec!["text.scope.transcribe".to_string()], "the bar offers Transcribe");

    // bring a transcript for the first A1 clip's media (as an agent without a speech model would)
    let mut probe = Session::default();
    probe.execute("file.openDemoProject", json!({})).unwrap();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words: Vec<Value> = ["Hello", "um", "there", "friend."]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": tk(0.5 + i as f64 * 0.5), "end": tk(0.9 + i as f64 * 0.5), "speaker": 0}))
        .collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
    let ids = d.ids("text.transcript.word.");
    assert_eq!(ids.len(), 4, "{ids:?}");
    d.snapshot("words");

    d.ok("ui.click", json!({"id": "text.transcript.word.1"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "text.transcript.extract"}));
    d.frames(3);
    let r = d.ok("engine.execute", json!({"command": "transcript.inspect", "params": {}}));
    let left: Vec<&str> = r["words"].as_array().unwrap().iter().filter_map(|w| w["text"].as_str()).collect();
    assert_eq!(left, ["Hello", "there", "friend."]);
    assert_eq!(d.ids("text.transcript.word.").len(), 3);
}

/// Captions from a transcript are one labelled button where the transcript is and one where the empty caption track is (they were an
/// icon among icons, and a track added to be filled stayed empty).
#[test]
fn captions_can_be_made_from_the_transcript_where_the_transcript_and_the_caption_track_are() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    // a sequence with no transcript and no caption track: the Captions tab offers to transcribe and make them
    d.ok("ui.click", json!({"id": "text.tab.Captions"}));
    d.frames(3);
    assert_eq!(d.ids("text.captions.generate").len(), 1, "offered with nothing yet");
    d.ok("engine.execute", json!({"command": "captions.newTrack", "params": {"name": "Subtitle"}}));
    d.frames(3);
    assert_eq!(d.ids("text.captions.generate").len(), 1, "offered on the empty track");

    let mut probe = Session::default();
    probe.execute("file.openDemoProject", json!({})).unwrap();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words: Vec<Value> = ["Hello", "there", "friend."]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": tk(0.5 + i as f64 * 0.5), "end": tk(0.9 + i as f64 * 0.5), "speaker": 0}))
        .collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(4);
    assert_eq!(d.ids("text.transcript.createCaptions").len(), 1, "a labelled button in the transcript");
    d.ok("ui.click", json!({"id": "text.transcript.createCaptions"}));
    d.frames(3);
    assert_eq!(d.harness.state().ui.clip_dialog.as_ref().map(|c| c.command.clone()), Some("transcript.createCaptions".to_string()));
    d.ok("engine.execute", json!({"command": "transcript.createCaptions", "params": {"maxChars": 42}}));
    d.frames(2);
    let q = d.harness.state().session.active_sequence().unwrap();
    let t = q.caption_tracks.iter().find(|t| t.name == "Subtitle").unwrap();
    assert!(!t.captions.is_empty(), "they landed on the track that was added");
}

/// "Transcribe from track": the picker is in the Captions tab and the Transcript tab, and the choice is the same in both.
#[test]
fn the_track_to_transcribe_is_chosen_from_a_dropdown_in_both_tabs() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Captions"}));
    d.frames(3);
    assert_eq!(d.ids("text.captions.transcribeTrack").len(), 1, "with no caption track");
    d.ok("engine.execute", json!({"command": "captions.newTrack", "params": {}}));
    d.frames(3);
    assert_eq!(d.ids("text.captions.transcribeTrack").len(), 1, "on the empty track");
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.track").len(), 1, "in the Transcript tab");
    let a2 = d.harness.state().session.active_sequence().unwrap().audio_tracks[1].id;
    d.ok("engine.execute", json!({"command": "transcript.setTrack", "params": {"track": a2.0}}));
    d.frames(3);
    let r = d.ok("engine.execute", json!({"command": "transcript.targets", "params": {"scope": "sequence"}}));
    assert_eq!(r["items"].as_array().unwrap().len(), 1, "{r}");
    d.ok("ui.click", json!({"id": "text.tab.Captions"}));
    d.frames(3);
    assert_eq!(d.ids("text.captions.transcribeTrack").len(), 1);
}

/// A transcript of four words for the first A1 clip's media, in the Transcript tab.
fn four_words(d: &mut Driver) -> (u64, Vec<&'static str>) {
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let mut probe = Session::default();
    probe.execute("file.openDemoProject", json!({})).unwrap();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words = ["Hello", "um", "there", "friend."];
    let list: Vec<Value> =
        words.iter().enumerate().map(|(i, w)| json!({"text": w, "start": tk(0.5 + i as f64 * 0.5), "end": tk(0.9 + i as f64 * 0.5), "speaker": 0})).collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": list}}}));
    d.frames(3);
    (a.item.0, words.to_vec())
}

fn texts(d: &mut Driver) -> Vec<String> {
    let r = d.ok("engine.execute", json!({"command": "transcript.inspect", "params": {}}));
    r["words"].as_array().unwrap().iter().filter_map(|w| w["text"].as_str().map(str::to_string)).collect()
}

/// Edit text: the transcript becomes one block of text to type in, like a document. Nothing is edited until
/// Done; Cancel leaves the words as they were; what is typed arrives whole, letter after letter.
#[test]
fn the_transcript_is_edited_like_a_document_in_edit_mode() {
    let mut d = Driver::demo();
    four_words(&mut d);
    // not editing: no text area, so nothing can be typed into the words by accident
    assert!(d.ids("text.transcript.editor").is_empty());
    d.ok("ui.click", json!({"id": "text.transcript.edit"}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.editor"), ["text.transcript.editor"], "the text area is there");
    assert_eq!(d.harness.state().ui.transcript_edit_text.as_deref(), Some("Hello um there friend."));
    assert!(d.ids("text.transcript.word.").is_empty(), "the words are text now");
    // the cursor is in the text: letters typed one at a time are all kept (a bug once kept only the last)
    for letter in ["X", "Y", "Z"] {
        d.ok("ui.type", json!({"text": letter}));
        d.frames(2);
    }
    let typed = d.harness.state().ui.transcript_edit_text.clone().unwrap();
    assert!(typed.contains("XYZ"), "all three letters stay: {typed:?}");
    // the transcript is untouched until Done
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "friend."]);
    d.ok("ui.click", json!({"id": "text.transcript.editCancel"}));
    d.frames(3);
    assert!(d.harness.state().ui.transcript_edit_text.is_none());
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "friend."], "Cancel changes nothing");
    assert_eq!(d.ids("text.transcript.word.").len(), 4, "the words are back");
    // edit for real: a corrected word, a deleted one, a new one
    d.ok("ui.click", json!({"id": "text.transcript.edit"}));
    d.frames(3);
    d.harness.state_mut().ui.transcript_edit_text = Some("Hello there their my friend.".into());
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.transcript.editDone"}));
    d.frames(3);
    assert_eq!(texts(&mut d), ["Hello", "there", "their", "my", "friend."]);
    assert!(d.harness.state().ui.transcript_edit_text.is_none(), "Done leaves edit mode");
    d.ok("engine.execute", json!({"command": "edit.undo", "params": {}}));
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "friend."], "one undo step");
}

/// Find and Replace over the words; Delete transcript removes them (and the tab says there is none).
#[test]
fn find_and_replace_and_delete_transcript() {
    let mut d = Driver::demo();
    four_words(&mut d);
    d.ok("ui.click", json!({"id": "text.transcript.find"}));
    d.ok("ui.type", json!({"text": "friend"}));
    d.ok("ui.click", json!({"id": "text.transcript.replace"}));
    d.ok("ui.type", json!({"text": "pal"}));
    d.ok("ui.click", json!({"id": "text.transcript.replaceAll"}));
    d.frames(3);
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "pal."]);
    d.ok("ui.click", json!({"id": "text.transcript.delete"}));
    d.frames(3);
    assert!(d.ids("text.transcript.word.").is_empty());
    assert!(d.harness.state().session.project.transcripts.is_empty(), "the transcript is gone");
    d.ok("engine.execute", json!({"command": "edit.undo", "params": {}}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.word.").len(), 4, "undo brings it back");
}

/// Edit text opens with the cursor on the word the list was at (the selected one), and Search finds the next match in
/// the text and selects it; Done takes the list to where the cursor was.
#[test]
fn edit_text_opens_where_you_were_and_search_finds_the_next_match() {
    let mut d = Driver::demo();
    four_words(&mut d);
    let editor = egui::Id::unique("transcript-text-editor");
    let selection = |d: &Driver| {
        egui::text_edit::TextEditState::load(&d.harness.ctx, editor).and_then(|st| st.cursor.char_range()).map(|r| {
            let [a, b] = r.sorted_cursors();
            (a.index.0, b.index.0)
        })
    };
    // "Hello um there friend.": the word clicked is "there", which starts at character 9
    d.ok("ui.click", json!({"id": "text.transcript.word.2"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "text.transcript.edit"}));
    d.frames(4);
    assert_eq!(selection(&d), Some((9, 9)), "the cursor is at the word that was selected");
    // Search: the next match is selected in the text
    d.ok("ui.click", json!({"id": "text.transcript.search"}));
    d.ok("ui.type", json!({"text": "friend"}));
    d.ok("ui.click", json!({"id": "text.transcript.searchNext"}));
    d.frames(4);
    assert_eq!(selection(&d), Some((15, 21)), "friend is selected");
    // Previous goes back round (the only match: itself)
    d.ok("ui.click", json!({"id": "text.transcript.searchPrevious"}));
    d.frames(4);
    assert_eq!(selection(&d), Some((15, 21)));
    // and the text is as it was: searching changes nothing
    assert_eq!(d.harness.state().ui.transcript_edit_text.as_deref(), Some("Hello um there friend."));
    d.ok("ui.click", json!({"id": "text.transcript.editCancel"}));
    d.frames(3);
    assert_eq!(d.harness.state().ui.transcript_scroll_to, None, "the list was scrolled to the cursor's word once it drew");
}

/// Search in the list: Next goes from match to match, and the current one is the one the list scrolls to.
#[test]
fn search_goes_from_match_to_match_in_the_list() {
    let mut d = Driver::demo();
    four_words(&mut d);
    d.ok("engine.execute", json!({"command": "transcript.replaceText", "params": {"find": "um", "replace": "there"}}));
    d.frames(3);
    assert_eq!(texts(&mut d), ["Hello", "there", "there", "friend."]);
    d.ok("ui.click", json!({"id": "text.transcript.search"}));
    d.ok("ui.type", json!({"text": "there"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.transcript.searchNext"}));
    d.frames(3);
    assert_eq!(d.harness.state().ui.transcript_search_at, Some(1));
    d.ok("ui.click", json!({"id": "text.transcript.searchNext"}));
    d.frames(3);
    assert_eq!(d.harness.state().ui.transcript_search_at, Some(1), "the two matches run together: one match");
    d.ok("ui.click", json!({"id": "text.transcript.searchPrevious"}));
    d.frames(3);
    assert_eq!(d.harness.state().ui.transcript_search_at, Some(1));
}

/// A word typed into a caption in the Captions tab is in the transcript too (the edit carries back).
#[test]
fn a_caption_edit_in_the_captions_tab_carries_back_to_the_transcript() {
    let mut d = Driver::demo();
    four_words(&mut d);
    d.ok("engine.execute", json!({"command": "transcript.createCaptions", "params": {"maxChars": 42}}));
    d.frames(2);
    let caption = d
        .harness
        .state()
        .session
        .active_sequence()
        .unwrap()
        .caption_tracks
        .iter()
        .find(|t| !t.is_scene_labels() && !t.captions.is_empty())
        .expect("a caption track")
        .captions[0]
        .id
        .0;
    d.ok("ui.click", json!({"id": "text.tab.Captions"}));
    d.frames(3);
    let field = format!("text.captions.{caption}.text");
    d.ok("ui.click", json!({"id": field}));
    d.ok("ui.key", json!({"key": "End"}));
    for letter in " pal".chars() {
        d.ok("ui.type", json!({"text": letter.to_string()}));
        d.frames(2);
    }
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "friend."], "the transcript follows when the edit is done, not letter by letter");
    // leaving the field (a click elsewhere in the tab) is the edit
    d.ok("ui.click", json!({"id": "text.captions.search"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let now = texts(&mut d);
    assert!(now.contains(&"pal".to_string()), "the word typed in the caption is in the transcript: {now:?}");
    assert_eq!(now.iter().filter(|w| w.as_str() == "friend.").count(), 1);
    // and one undo takes both back
    d.ok("engine.execute", json!({"command": "edit.undo", "params": {}}));
    assert_eq!(texts(&mut d), ["Hello", "um", "there", "friend."]);
}

/// A caption typed in and then left by going straight to another tab (the field is no longer drawn, so it never loses focus)
/// is still edited, and the transcript follows.
#[test]
fn leaving_the_captions_tab_commits_the_caption_being_typed() {
    let mut d = Driver::demo();
    four_words(&mut d);
    d.ok("engine.execute", json!({"command": "transcript.createCaptions", "params": {"maxChars": 42}}));
    d.frames(2);
    let caption = {
        let q = d.harness.state().session.active_sequence().unwrap();
        q.caption_tracks.iter().filter(|t| !t.is_scene_labels()).flat_map(|t| t.captions.iter()).next().expect("a caption").id.0
    };
    d.ok("ui.click", json!({"id": "text.tab.Captions"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": format!("text.captions.{caption}.text")}));
    d.ok("ui.key", json!({"key": "End"}));
    for letter in " pal".chars() {
        d.ok("ui.type", json!({"text": letter.to_string()}));
        d.frames(2);
    }
    // straight to the Transcript tab, with the caption still being typed in
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(4);
    let caption_text = d.harness.state().session.active_sequence().unwrap().find_caption(filmcraft_project::ClipId(caption)).map(|(_, c)| c.text.clone());
    assert!(caption_text.as_deref().is_some_and(|t| t.ends_with("pal")), "the caption was edited: {caption_text:?}");
    assert!(texts(&mut d).contains(&"pal".to_string()), "and the transcript has the word: {:?}", texts(&mut d));
}
