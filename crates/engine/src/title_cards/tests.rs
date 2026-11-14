//! Tests of title cards: what the planner proposes from a transcript, and how the cards are placed.

use std::sync::Arc;

use filmcraft_edit::transcript::SeqWord;
use filmcraft_project::{ClipId, ItemId, Transcript, Word};
use filmcraft_speech::FixedTranscriber;
use filmcraft_time::Tick;
use serde_json::{Value, json};

use super::*;

fn sec(x: f64) -> Tick {
    Tick::from_seconds_f64(x)
}

/// Words of a narration, one every `0.4` seconds from `t0`, with the text split on spaces.
fn say(t0: f64, text: &str) -> Vec<SeqWord> {
    text.split_whitespace()
        .enumerate()
        .map(|(i, w)| SeqWord {
            text: w.to_string(),
            start: sec(t0 + i as f64 * 0.4),
            end: sec(t0 + i as f64 * 0.4 + 0.3),
            clip: ClipId(1),
            item: ItemId(1),
            index: i,
            track: 0,
            speaker: None,
            confidence: 1.0,
        })
        .collect()
}

fn plan(words: &[SeqWord]) -> Vec<CardPlan> {
    plan_cards(words, &PlanOptions::default())
}

#[test]
fn money_becomes_a_number_card_with_what_it_counts() {
    let words = say(10.0, "The World Bank lent $66 million to the program.");
    let cards = plan(&words);
    assert_eq!(cards.len(), 1, "{cards:?}");
    let c = &cards[0];
    assert_eq!((c.kind.as_str(), c.template.as_str()), ("stat", STAT));
    assert_eq!(c.values["number"], "$66 MILLION");
    assert_eq!(c.values["label"], "World Bank lent to the program", "no leading article, the words before and after");
    // it appears as the number is said, a moment early, and stays to the end of the sentence
    assert_eq!(c.start, words[4].start - sec(0.15));
    assert!(c.duration >= sec(2.6) && c.duration <= sec(5.0), "{:?}", c.duration);
    assert!(c.start + c.duration >= words.last().unwrap().end, "it stays while the sentence is said");
}

#[test]
fn numbers_are_found_in_their_usual_forms() {
    let one = |text: &str| plan(&say(0.0, text)).into_iter().next().map(|c| c.values["number"].clone());
    assert_eq!(one("It cost 66 million dollars to build the dam.").as_deref(), Some("$66 MILLION"), "currency after the number");
    assert_eq!(one("Unemployment rose by 40 percent last year.").as_deref(), Some("40%"));
    assert_eq!(one("Inflation hit 7.5% in March.").as_deref(), Some("7.5%"));
    assert_eq!(one("About 3,000 troops crossed the border today.").as_deref(), Some("3,000"));
    assert_eq!(one("It will take €2.5 billion to finish it.").as_deref(), Some("€2.5 BILLION"));
    // what is no card: a year, a small count, a number inside a long sentence of nothing in particular
    assert_eq!(one("It happened in 2019 and nobody noticed at all."), None, "a year");
    assert_eq!(one("There were 12 of them in the room that day."), None, "a small number");
}

#[test]
fn a_short_punchy_sentence_becomes_a_statement_card() {
    let words = say(30.0, "NATO jets scramble.");
    let cards = plan(&words);
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].kind.as_str(), cards[0].template.as_str()), ("statement", STATEMENT));
    assert_eq!(cards[0].values["text"], "NATO jets scramble", "without the full stop");
    assert_eq!(cards[0].start, words[0].start);
    assert!(cards[0].duration >= sec(1.8) && cards[0].duration <= sec(4.0));
    // not a statement: too long, a question, a filler, one word
    for text in ["The committee met on Tuesday to discuss the proposal at length.", "Did the jets scramble in time?", "And then it started.", "Stop."] {
        assert!(plan(&say(0.0, text)).is_empty(), "{text}");
    }
}

#[test]
fn abbreviations_do_not_end_a_sentence() {
    let cards = plan(&say(0.0, "The U.S. Navy lent Dr. Smith $5 million for the work."));
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0].values["number"], "$5 MILLION");
    assert!(cards[0].values["label"].contains("Navy lent Dr Smith"), "{}", cards[0].values["label"]);
}

#[test]
fn a_long_pause_ends_a_sentence_without_punctuation() {
    let mut words = say(0.0, "NATO jets scramble");
    words.extend(say(8.0, "Russia denies it"));
    let cards = plan(&words);
    assert_eq!(cards.len(), 2, "{cards:?}");
    assert_eq!(cards[1].values["text"], "Russia denies it");
}

#[test]
fn cards_keep_room_between_them_and_numbers_win() {
    // a statement right before a number card: they would overlap
    let mut words = say(0.0, "Banks fail.");
    words.extend(say(1.0, "The fund holds $9 billion in cash."));
    let cards = plan(&words);
    assert_eq!(cards.len(), 1, "only the number card: {cards:?}");
    assert_eq!(cards[0].kind, "stat");

    // far apart: both, in time order, never overlapping
    let mut words = say(0.0, "Banks fail.");
    words.extend(say(20.0, "The fund holds $9 billion in cash."));
    words.extend(say(40.0, "Markets fall."));
    let cards = plan(&words);
    assert_eq!(cards.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>(), ["statement", "stat", "statement"]);
    for w in cards.windows(2) {
        assert!(w[0].start + w[0].duration + PlanOptions::default().min_gap <= w[1].start, "{w:?}");
    }
}

#[test]
fn the_planner_obeys_its_options() {
    let mut words = say(0.0, "Banks fail.");
    words.extend(say(20.0, "The fund holds $9 billion in cash."));
    words.extend(say(40.0, "Markets fall."));
    let only = |kinds: &[&str], max: usize| {
        plan_cards(&words, &PlanOptions { max_cards: max, kinds: kinds.iter().map(|k| k.to_string()).collect(), ..Default::default() })
    };
    assert_eq!(only(&["stat"], 10).len(), 1);
    assert_eq!(only(&["statement"], 10).len(), 2);
    assert_eq!(only(&[], 2).len(), 2, "the most that were asked for");
    assert!(only(&[], 2).iter().any(|c| c.kind == "stat"), "the number card is kept first: {:?}", only(&[], 2));
    assert!(plan_cards(&[], &PlanOptions::default()).is_empty());
}

#[test]
fn hostile_words_never_panic() {
    let weird = ["", "$", "$$$", "%", "...", ".", "9".repeat(60).as_str(), "$,,,", "1.2.3.4", "€", "ÄÖÜ", "\u{0}", "99999999999999999999999 million"].join(" ");
    let mut words = say(0.0, &weird);
    words.extend(say(0.0, "ok"));
    let _ = plan(&words);
    // out of order and overlapping times
    let mut shuffled = say(5.0, "Banks fail.");
    shuffled.extend(say(0.0, "Markets fall."));
    let _ = plan(&shuffled);
}

// ---------------------------------------------------------------------------------- placing

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn card(template: &str, values: Value, start: f64, duration: f64) -> Value {
    json!({"template": template, "values": values, "start": sec(start).0, "duration": sec(duration).0})
}

fn clips_of(s: &Session, track: usize) -> Vec<TrackItem> {
    s.active_sequence().unwrap().video_tracks[track].items.clone()
}

/// The text of the layer called `name` in a card clip.
fn text_of(it: &TrackItem, name: &str) -> String {
    it.effects.iter().find(|e| e.params.get("name").and_then(|p| p.text_ref_at(Tick::ZERO)) == Some(name)).unwrap().params["text"]
        .text_ref_at(Tick::ZERO)
        .unwrap()
        .to_string()
}

fn size_of(it: &TrackItem, name: &str) -> f64 {
    it.effects.iter().find(|e| e.params.get("name").and_then(|p| p.text_ref_at(Tick::ZERO)) == Some(name)).unwrap().params["size"].value.as_f64().unwrap()
}

#[test]
fn cards_are_placed_on_a_title_cards_track_with_their_text() {
    let mut s = demo();
    let tracks = s.active_sequence().unwrap().video_tracks.len();
    let r = s
        .execute(
            "graphics.cards.place",
            json!({"cards": [
                card(STAT, json!({"number": "$66 MILLION", "label": "WORLD BANK LOAN"}), 700.0, 4.0),
                card(STATEMENT, json!({"text": "NATO JETS SCRAMBLE"}), 710.0, 3.0),
            ]}),
        )
        .unwrap();
    assert_eq!(r["skipped"], json!([]), "{r}");
    assert_eq!(r["placed"].as_array().unwrap().len(), 2);
    let q = s.active_sequence().unwrap();
    assert_eq!(q.video_tracks.len(), tracks + 1, "one track was added");
    let track = r["track"].as_u64().unwrap() as usize;
    assert_eq!(q.video_tracks[track].name, CARDS_TRACK);
    let clips = clips_of(&s, track);
    assert_eq!(clips.len(), 2);
    // (on the frame grid: within one frame of what was asked)
    let near = |a: Tick, b: Tick| (a.0 - b.0).abs() <= sec(0.05).0;
    assert!(near(clips[0].start, sec(700.0)) && near(clips[0].duration, sec(4.0)), "{:?}", (clips[0].start, clips[0].duration));
    assert!(near(clips[1].start, sec(710.0)) && near(clips[1].duration, sec(3.0)), "{:?}", (clips[1].start, clips[1].duration));
    assert_eq!(text_of(&clips[0], "Number"), "$66 MILLION");
    assert_eq!(text_of(&clips[0], "Label"), "WORLD BANK LOAN");
    assert_eq!(text_of(&clips[1], "Statement"), "NATO JETS SCRAMBLE");
    // a card has no animation: no keyframes and no responsive timing; it is a template, so its text and colours are editable
    let meta = clips[1].graphic.as_ref().unwrap();
    assert!(!meta.has_responsive_time() && meta.template.is_some());
    assert!(clips[1].effects.iter().all(|e| e.params.values().all(|p| !p.is_animated())), "no layer is animated");
    assert_eq!(s.state.selection, clips.iter().map(|c| c.id).collect::<Vec<_>>(), "the new cards are selected");

    // a second run uses the same track
    let r = s.execute("graphics.cards.place", json!({"cards": [card(STATEMENT, json!({"text": "MARKETS FALL"}), 720.0, 3.0)]})).unwrap();
    assert_eq!(r["track"].as_u64().unwrap() as usize, track);
    assert_eq!(s.active_sequence().unwrap().video_tracks.len(), tracks + 1);
    assert_eq!(clips_of(&s, track).len(), 3);
}

#[test]
fn placing_cards_is_one_undo_step() {
    let mut s = demo();
    let (tracks, json_before) = (s.active_sequence().unwrap().video_tracks.len(), s.project.to_json());
    s.execute(
        "graphics.cards.place",
        json!({"cards": [card(STAT, json!({"number": "40%"}), 700.0, 4.0), card(STATEMENT, json!({"text": "ALL GONE"}), 710.0, 3.0), card(HEADLINE, json!({}), 720.0, 3.0)]}),
    )
    .unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active_sequence().unwrap().video_tracks.len(), tracks, "the track and every card are gone");
    assert_eq!(s.project.to_json(), json_before);
    s.execute("edit.redo", json!({})).unwrap();
    let clips: usize = s.active_sequence().unwrap().video_tracks.iter().map(|t| t.items.len()).sum();
    assert!(clips >= 3, "redo brings the cards back: {clips} clips");
}

use filmcraft_project::gtemplate_cards::HEADLINE;

#[test]
fn cards_that_overlap_are_cut_short_or_skipped() {
    let mut s = demo();
    let r = s
        .execute(
            "graphics.cards.place",
            json!({"cards": [
                // out of order on purpose; the first is cut where the second starts
                card(STATEMENT, json!({"text": "SECOND"}), 703.0, 4.0),
                card(STATEMENT, json!({"text": "FIRST"}), 700.0, 5.0),
                // would be left under half a second by the next one
                card(STATEMENT, json!({"text": "THIRD"}), 710.0, 4.0),
                card(STATEMENT, json!({"text": "FOURTH"}), 710.2, 4.0),
            ]}),
        )
        .unwrap();
    let track = r["track"].as_u64().unwrap() as usize;
    let clips = clips_of(&s, track);
    let texts: Vec<String> = clips.iter().map(|c| text_of(c, "Statement")).collect();
    assert_eq!(texts, ["FIRST", "SECOND", "FOURTH"], "{r}");
    assert!((clips[0].duration.0 - sec(3.0).0).abs() <= sec(0.05).0, "FIRST ends where SECOND begins: {:?}", clips[0].duration);
    assert_eq!(r["skipped"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["skipped"][0]["reason"].as_str().unwrap().contains("overlap"));
}

#[test]
fn long_text_is_fitted_to_the_frame() {
    let mut s = demo();
    let width = f64::from(s.active_sequence().unwrap().settings.width);
    let long = "THE ADMINISTRATION ANNOUNCED SWEEPING NEW SANCTIONS AGAINST THE REGIME";
    let r = s
        .execute(
            "graphics.cards.place",
            json!({"cards": [card(STATEMENT, json!({"text": long}), 700.0, 4.0), card(STATEMENT, json!({"text": "SHORT"}), 710.0, 4.0)]}),
        )
        .unwrap();
    let track = r["track"].as_u64().unwrap() as usize;
    let clips = clips_of(&s, track);
    let designed = size_of(&clips[1], "Statement");
    assert!(size_of(&clips[0], "Statement") < designed, "the long line is smaller than a short one");
    assert!(text_of(&clips[0], "Statement").contains('\n'), "and broken in two: {}", text_of(&clips[0], "Statement"));
    // every enabled text is inside 90% of the frame's width, measured as it is drawn
    for c in &clips {
        let mid = c.source_time_at(c.start + Tick(c.duration.0 / 2));
        for (_, spec) in filmcraft_render::graphic_clip::item_layer_specs(
            c,
            mid,
            (s.active_sequence().unwrap().settings.width, s.active_sequence().unwrap().settings.height),
        ) {
            if matches!(spec.content, filmcraft_project::graphic::LayerContent::Text { .. }) {
                let b = filmcraft_render::graphic_clip::layer_bounds(&spec);
                assert!(b[2] - b[0] <= width * 0.9 + 1.0, "{} wide of {width}", b[2] - b[0]);
            }
        }
    }
}

#[test]
fn placing_refuses_what_it_cannot_place() {
    let mut s = demo();
    let clips = |s: &Session| s.active_sequence().unwrap().video_tracks.iter().map(|t| t.items.len()).sum::<usize>();
    let before = (clips(&s), s.active_sequence().unwrap().video_tracks.len());
    let many: Vec<Value> = (0..1001).map(|i| card(STATEMENT, json!({"text": "X"}), 700.0 + f64::from(i) * 5.0, 3.0)).collect();
    for (p, why) in [
        (json!({}), "no cards"),
        (json!({"cards": []}), "an empty list"),
        (json!({"cards": many}), "too many"),
        (json!({"cards": [{"values": {}, "start": 0}]}), "no template"),
        (json!({"cards": [card("builtin:no-such-card", json!({}), 700.0, 3.0)]}), "an unknown template"),
        (json!({"cards": [{"template": STAT, "start": -5}]}), "a negative start"),
        (json!({"cards": [{"template": STAT}]}), "no start"),
        (json!({"cards": [card(STAT, json!({"number": "x".repeat(401)}), 700.0, 3.0)]}), "a value that is too long"),
        (json!({"cards": [card(STAT, json!({"number": [1, 2]}), 700.0, 3.0)]}), "a value that is a list"),
        (json!({"cards": [card(STAT, json!("text"), 700.0, 3.0)]}), "values that are not an object"),
        (json!({"cards": [card(STAT, json!({"nope": "x"}), 700.0, 3.0)]}), "a control the card does not have"),
    ] {
        assert!(s.execute("graphics.cards.place", p).is_err(), "{why}");
        assert_eq!((clips(&s), s.active_sequence().unwrap().video_tracks.len()), before, "{why}: nothing was placed and no track was left behind");
    }
}

// ---------------------------------------------------------------------------------- from a transcript

/// The demo project with a transcript on its first A1 clip: a number sentence, then a short one.
fn with_transcript() -> Session {
    let mut s = demo();
    let q = s.active_sequence().unwrap();
    let a = &q.audio_tracks[0].items[0];
    let (item, sin) = (a.item, a.source_in);
    let mut t = Transcript { language: "en".into(), ..Default::default() };
    // quick speech, so that both sentences are said within the first clip, with a pause between them
    let mut at = 0.1;
    for text in "The World Bank lent $66 million to the program. NATO jets scramble.".split_whitespace() {
        t.words.push(Word::new(text, sin + sec(at), sin + sec(at + 0.14)));
        at += if text.ends_with('.') { 1.95 } else { 0.15 };
    }
    t.normalize();
    s.transcriber = Some(Arc::new(FixedTranscriber { transcript: t, id: "fixed".into() }));
    s.execute("transcript.generate", json!({"items": [item.0]})).unwrap();
    s
}

#[test]
fn the_plan_reads_the_sequence_transcript() {
    let mut s = with_transcript();
    let r = s.execute("graphics.cards.plan", json!({"gapSeconds": 0})).unwrap();
    let cards = r["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2, "{r}");
    assert_eq!(cards[0]["kind"], "stat");
    assert_eq!(cards[0]["values"]["number"], "$66 MILLION");
    assert_eq!(cards[1]["kind"], "statement");
    assert!(cards[0]["start"].as_i64().unwrap() < cards[1]["start"].as_i64().unwrap());
    assert!(r["message"].is_null());
    // a plan places nothing
    assert_eq!(s.active_sequence().unwrap().video_tracks.iter().flat_map(|t| &t.items).filter(|i| i.graphic.is_some()).count(), 0);

    // the plan goes straight into place
    let r = s.execute("graphics.cards.place", json!({"cards": cards})).unwrap();
    assert_eq!(r["placed"].as_array().unwrap().len(), 2, "{r}");
}

#[test]
fn generate_plans_and_places_in_one_step() {
    let mut s = with_transcript();
    let r = s.execute("graphics.cards.generate", json!({"gapSeconds": 0})).unwrap();
    assert_eq!(r["placed"].as_array().unwrap().len(), 2, "{r}");
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active_sequence().unwrap().video_tracks.iter().all(|t| t.name != CARDS_TRACK), "one undo takes it all back");
}

#[test]
fn without_a_transcript_there_is_nothing_to_plan() {
    let mut s = demo();
    let r = s.execute("graphics.cards.plan", json!({})).unwrap();
    assert_eq!(r["cards"], json!([]));
    assert!(r["message"].as_str().unwrap().contains("transcript"), "{r}");
    let r = s.execute("graphics.cards.generate", json!({})).unwrap();
    assert_eq!(r["placed"], json!([]));
    assert!(s.active_sequence().unwrap().video_tracks.iter().all(|t| t.name != CARDS_TRACK), "no empty track is left");
}

// ---------------------------------------------------------------------------------- a language model's cards

/// A narration of three sentences, 10 seconds apart: a figure, a place and an event, and a short one.
fn narration() -> Vec<SeqWord> {
    let mut w = say(0.0, "The World Bank lent $66 million to the program.");
    w.extend(say(10.0, "In the Baltic Sea a Russian warship was struck by a missile."));
    w.extend(say(20.0, "NATO jets scramble."));
    w
}

fn chunk() -> AiChunk {
    ai_chunks(&narration(), Density::KeyMoments).remove(0)
}

#[test]
fn the_prompt_numbers_every_sentence_with_its_time() {
    let chunks = ai_chunks(&narration(), Density::KeyMoments);
    assert_eq!(chunks.len(), 1);
    let c = &chunks[0];
    assert_eq!(c.lines.iter().map(|l| l.number).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(c.user.contains("1 [0:00] The World Bank lent $66 million to the program."), "{}", c.user);
    assert!(c.user.contains("2 [0:10] In the Baltic Sea"), "{}", c.user);
    assert!(c.user.contains("3 [0:20] NATO jets scramble."), "{}", c.user);
    for must in ["stat", "headline", "statement", "JSON", "never invent"] {
        assert!(c.user.contains(must), "the prompt says {must}");
    }
    assert!(c.system.contains("JSON only"));
    assert!(c.target_cards >= 1 && c.max_cards >= c.target_cards);
    assert!(ai_chunks(&[], Density::KeyMoments).is_empty());
}

#[test]
fn a_long_narration_is_asked_about_in_parts_that_cover_every_sentence() {
    let mut words = Vec::new();
    for i in 0..600 {
        words.extend(say(i as f64 * 6.0, "The committee met on Tuesday to discuss the long proposal at some length."));
    }
    let chunks = ai_chunks(&words, Density::KeyMoments);
    assert!(chunks.len() > 3, "{} parts", chunks.len());
    let numbers: Vec<usize> = chunks.iter().flat_map(|c| c.lines.iter().map(|l| l.number)).collect();
    assert_eq!(numbers, (1..=600).collect::<Vec<_>>(), "every sentence once, in order, numbered over the whole narration");
    for c in &chunks {
        assert!(c.user.len() < 14_000, "a part is no bigger than a model can be given: {}", c.user.len());
        assert!(c.target_cards >= 1 && c.max_cards > c.target_cards, "{} cards in a part", c.target_cards);
    }
}

#[test]
fn a_reply_becomes_cards_with_the_transcripts_times() {
    let c = chunk();
    let reply = r#"Here are my picks:
```json
{"cards": [
  {"line": 1, "kind": "stat", "number": "$66 MILLION", "label": "WORLD BANK LOAN TO THE PROGRAM"},
  {"line": 2, "kind": "headline", "line1": "THE BALTIC SEA", "line2": "A RUSSIAN WARSHIP IS STRUCK"},
  {"line": 3, "kind": "statement", "text": "NATO JETS SCRAMBLE"}
]}
```"#;
    let cards = parse_ai_reply(reply, &c);
    assert_eq!(cards.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>(), ["stat", "headline", "statement"]);
    assert_eq!(cards[0].template, STAT);
    assert_eq!(cards[0].values["number"], "$66 MILLION");
    assert_eq!(cards[0].values["label"], "WORLD BANK LOAN TO THE PROGRAM");
    assert_eq!(cards[1].template, filmcraft_project::gtemplate_cards::HEADLINE);
    assert_eq!((cards[1].values["line1"].as_str(), cards[1].values["line2"].as_str()), ("THE BALTIC SEA", "A RUSSIAN WARSHIP IS STRUCK"));
    assert_eq!(cards[2].template, STATEMENT);
    // times are the transcript's, never the model's: the number card starts as "$66" is said, the others with their sentence
    let n = narration();
    assert_eq!(cards[0].start, n[4].start - sec(0.15));
    assert_eq!(cards[1].start, c.lines[1].start);
    assert_eq!(cards[2].start, c.lines[2].start);
    assert_eq!(cards[0].text, "The World Bank lent $66 million to the program.");
    for card in &cards {
        assert!(card.duration >= sec(1.8) && card.duration <= sec(5.0), "{:?}", card.duration);
    }
}

#[test]
fn what_does_not_hold_up_is_left_out() {
    let c = chunk();
    let one = |item: &str| parse_ai_reply(&format!(r#"{{"cards":[{item}]}}"#), &c);
    assert_eq!(one(r#"{"line":1,"kind":"stat","number":"$66 MILLION"}"#).len(), 1, "a label is not required");
    assert_eq!(one(r#"{"line":"3","kind":"statement","text":"NATO JETS SCRAMBLE"}"#).len(), 1, "a line number written as text");
    assert_eq!(one(r#"{"line":3.0,"kind":"statement","text":"NATO JETS SCRAMBLE"}"#).len(), 1, "or as a float");
    for (item, why) in [
        (r#"{"line":9,"kind":"statement","text":"X Y"}"#, "a sentence that is not there"),
        (r#"{"line":0,"kind":"statement","text":"X Y"}"#, "line zero"),
        (r#"{"line":-1,"kind":"statement","text":"X Y"}"#, "a negative line"),
        (r#"{"kind":"statement","text":"X Y"}"#, "no line"),
        (r#"{"line":3,"kind":"poster","text":"X Y"}"#, "an unknown kind"),
        (r#"{"line":3,"text":"X Y"}"#, "no kind"),
        (r#"{"line":3,"kind":"statement"}"#, "no words"),
        (r#"{"line":3,"kind":"statement","text":"   "}"#, "blank words"),
        (r#"{"line":3,"kind":"statement","text":"THIS IS FAR TOO LONG FOR ANY CARD TO SHOW AT A READABLE SIZE"}"#, "words far too long"),
        (r#"{"line":3,"kind":"statement","text":["a","b"]}"#, "words that are a list"),
        (r#"{"line":2,"kind":"headline","line1":"THE BALTIC SEA"}"#, "a headline without its second line"),
        (r#"{"line":1,"kind":"stat","label":"WORLD BANK LOAN"}"#, "a figure card without a figure"),
        (r#"{"line":1,"kind":"stat","number":"$99 MILLION","label":"X"}"#, "a figure that is not in its sentence"),
        ("42", "an item that is not an object"),
        ("null", "an item that is null"),
    ] {
        assert!(one(item).is_empty(), "{why}: {item}");
    }
    // a sentence is used once; the first card for it stands
    let twice = parse_ai_reply(r#"{"cards":[{"line":3,"kind":"statement","text":"FIRST ONE"},{"line":3,"kind":"statement","text":"SECOND ONE"}]}"#, &c);
    assert_eq!(twice.len(), 1);
    assert_eq!(twice[0].values["text"], "FIRST ONE");
    // a spelled-out figure has no digits to compare: it stands
    let spelled = say(0.0, "The bank lent sixty six million dollars to the program.");
    let c2 = ai_chunks(&spelled, Density::KeyMoments).remove(0);
    assert_eq!(parse_ai_reply(r#"{"cards":[{"line":1,"kind":"stat","number":"$66 MILLION"}]}"#, &c2).len(), 1);
}

#[test]
fn replies_that_are_not_what_was_asked_for_give_no_cards() {
    let c = chunk();
    for reply in
        ["", "I could not find anything.", "{", "}{", "[[[[", r#"{"cards": "none"}"#, r#"{"cards": null}"#, r#"{"other": []}"#, "true", "[1,2,3]", "\u{0}\u{0}"]
    {
        assert!(parse_ai_reply(reply, &c).is_empty(), "{reply:?}");
    }
    // an array at the top is read as the list
    assert_eq!(parse_ai_reply(r#"[{"line":3,"kind":"statement","text":"NATO JETS SCRAMBLE"}]"#, &c).len(), 1);
    // a huge reply is bounded
    let many: Vec<String> = (0..5000).map(|_| r#"{"line":3,"kind":"statement","text":"A B"}"#.to_string()).collect();
    assert!(parse_ai_reply(&format!("[{}]", many.join(",")), &c).len() <= 1);
}

#[test]
fn the_models_cards_are_merged_like_the_rules_cards() {
    let c = chunk();
    let all = parse_ai_reply(
        r#"[{"line":1,"kind":"stat","number":"$66 MILLION","label":"WORLD BANK LOAN"},
            {"line":2,"kind":"headline","line1":"THE BALTIC SEA","line2":"A RUSSIAN WARSHIP IS STRUCK"},
            {"line":3,"kind":"statement","text":"NATO JETS SCRAMBLE"}]"#,
        &c,
    );
    let merged = merge_ai_plans(all.clone(), &PlanOptions::default());
    assert_eq!(merged.len(), 3);
    assert!(merged.windows(2).all(|w| w[0].start < w[1].start), "in time order");
    let stat_only = merge_ai_plans(all.clone(), &PlanOptions { kinds: vec!["stat".into()], ..Default::default() });
    assert_eq!(stat_only.len(), 1);
    assert_eq!(merge_ai_plans(all.clone(), &PlanOptions { max_cards: 2, ..Default::default() }).len(), 2);
    // two cards for the same moment: the figure wins
    let mut clash = all[0].clone();
    clash.kind = "statement".into();
    clash.template = STATEMENT.into();
    clash.values = BTreeMap::from([("text".to_string(), "SAME MOMENT".to_string())]);
    let merged = merge_ai_plans(vec![clash, all[0].clone()], &PlanOptions::default());
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].kind, "stat");
    // and what they make can be placed
    let mut s = demo();
    let list: Vec<Value> =
        all.iter().map(|c| json!({"template": c.template, "values": c.values, "start": sec(700.0 + c.start.seconds()).0, "duration": c.duration.0})).collect();
    let r = s.execute("graphics.cards.place", json!({"cards": list})).unwrap();
    assert_eq!(r["placed"].as_array().unwrap().len(), 3, "{r}");
}

// ---------------------------------------------------------------------------------- how many cards

/// An hour of narration: a sentence every 6 seconds.
fn an_hour() -> Vec<SeqWord> {
    (0..600).flat_map(|i| say(i as f64 * 6.0, "The committee met on Tuesday to discuss the long proposal at length.")).collect()
}

#[test]
fn the_density_sets_how_many_cards_a_part_is_asked_for_and_how_long_it_is() {
    let words = an_hour();
    let parts = |d| ai_chunks(&words, d);
    let (key, often, all) = (parts(Density::KeyMoments), parts(Density::Often), parts(Density::Throughout));
    assert!(key.len() < often.len() && often.len() < all.len(), "denser asks in shorter parts: {} {} {}", key.len(), often.len(), all.len());
    for (d, chunks) in [(Density::KeyMoments, &key), (Density::Often, &often), (Density::Throughout, &all)] {
        let total: usize = chunks.iter().map(|c| c.target_cards).sum();
        let want = (60.0 * d.per_minute()) as usize;
        assert!(total * 10 >= want * 8 && total * 10 <= want * 12 + 20, "{d:?}: asked for {total} cards over an hour, about {want} wanted");
        for c in chunks.iter() {
            assert!(c.target_cards <= 40 && c.max_cards >= c.target_cards);
            let seconds = (c.lines.last().unwrap().end - c.lines[0].start).seconds();
            assert!(seconds <= 20.0 / d.per_minute() * 60.0 + 7.0, "{d:?}: a part of {seconds} s");
            assert!(c.user.contains(&format!("about {} cards", c.target_cards)), "{d:?}: the prompt names the number: {}", c.user);
        }
    }
    // what each is told
    assert!(key[0].user.contains("nothing striking"));
    assert!(all[0].user.contains("every stretch of the narration"));
    assert!(all[0].user.contains("more than 12 seconds without one"));
    assert!(!all[0].user.contains("nothing striking"), "Throughout does not tell the model to skip things");
    // every sentence is in exactly one part, whatever the density
    for chunks in [&key, &often, &all] {
        let n: Vec<usize> = chunks.iter().flat_map(|c| c.lines.iter().map(|l| l.number)).collect();
        assert_eq!(n, (1..=600).collect::<Vec<_>>());
    }
}

#[test]
fn the_merge_options_follow_the_density_and_the_length_of_the_narration() {
    let minutes = |m: f64| sec(m * 60.0);
    let opts = Density::Throughout.plan_options(minutes(6.0));
    assert!(opts.fill, "Throughout fills out");
    assert!(opts.max_cards >= 60 && opts.max_cards <= 120, "room for about 10 a minute over 6 minutes: {}", opts.max_cards);
    assert!(!Density::Often.plan_options(minutes(6.0)).fill && !Density::KeyMoments.plan_options(minutes(6.0)).fill);
    assert!(Density::KeyMoments.plan_options(minutes(6.0)).max_cards < Density::Often.plan_options(minutes(6.0)).max_cards);
    // the least and the most
    assert_eq!(Density::KeyMoments.plan_options(Tick::ZERO).max_cards, 10);
    assert_eq!(Density::Throughout.plan_options(minutes(100_000.0)).max_cards, 1000);
    assert!(Density::Throughout.plan_options(Tick(-5)).max_cards >= 10, "a negative length is no length");
    assert_eq!(Density::default(), Density::Throughout);
    for d in Density::ALL {
        assert!(!d.label().is_empty() && !d.hint().is_empty());
    }
}

#[test]
fn filled_cards_stay_until_the_next_begins() {
    let card = |at: f64, dur: f64| CardPlan {
        kind: "statement".into(),
        template: STATEMENT.into(),
        values: BTreeMap::from([("text".to_string(), "X Y".to_string())]),
        start: sec(at),
        duration: sec(dur),
        text: String::new(),
    };
    let plans = vec![card(0.0, 2.0), card(5.0, 2.0), card(8.0, 2.0), card(40.0, 2.0)];
    let filled = merge_ai_plans(plans.clone(), &PlanOptions { fill: true, min_gap: sec(0.2), ..Default::default() });
    let d = |i: usize| filled[i].duration.seconds();
    assert!((d(0) - 4.8).abs() < 0.01, "to the next, less the gap: {}", d(0));
    assert!((d(1) - 2.8).abs() < 0.01, "{}", d(1));
    assert!((d(2) - 8.0).abs() < 0.01, "no more than 8 seconds when the next is far off: {}", d(2));
    assert!((d(3) - 2.0).abs() < 0.01, "the last is left as it was");
    // without fill nothing changes
    let plain = merge_ai_plans(plans, &PlanOptions { fill: false, min_gap: sec(0.2), ..Default::default() });
    assert!(plain.iter().all(|c| (c.duration.seconds() - 2.0).abs() < 0.01));
    // a card is never made shorter
    let long = merge_ai_plans(vec![card(0.0, 6.0), card(3.0, 2.0)], &PlanOptions { fill: true, min_gap: sec(5.0), max_cards: 10, kinds: vec![] });
    assert!(long.iter().all(|c| c.duration >= sec(2.0)));
}
