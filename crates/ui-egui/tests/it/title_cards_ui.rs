//! Headless UI test of Generate Title Cards: the window proposes cards from the transcript, a card can be left out or
//! reworded, and Add puts the chosen ones on a Title Cards track.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::{Transcript, Word};
use filmcraft_time::Tick;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use rek_clipper::llm::LlmServer;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    /// The demo project; with `speech`, a transcript of two sentences on its first A1 clip.
    fn demo(speech: bool) -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        if speech {
            let a = &session.active_sequence().unwrap().audio_tracks[0].items[0];
            let (item, sin) = (a.item, a.source_in);
            let sec = |x: f64| sin + Tick::from_seconds_f64(x);
            let mut t = Transcript { language: "en".into(), ..Default::default() };
            let mut at = 0.1;
            for text in "The World Bank lent $66 million to the program. NATO jets scramble.".split_whitespace() {
                t.words.push(Word::new(text, sec(at), sec(at + 0.09)));
                at += if text.ends_with('.') { 2.8 } else { 0.1 };
            }
            t.normalize();
            std::sync::Arc::make_mut(&mut session.project).transcripts.insert(item, std::sync::Arc::new(t));
        }
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 1208.0)).with_step_dt(1.0 / 60.0).with_max_steps(10_000).build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx };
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

    fn call(&mut self, method: &str, params: Value) -> Value {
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

    fn elements(&mut self, prefix: &str) -> Vec<(String, String)> {
        let v = self.call("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().map(|e| (e["id"].as_str().unwrap_or("").to_string(), e["label"].as_str().unwrap_or("").to_string())).collect()
    }

    fn label_of(&mut self, id: &str) -> Option<String> {
        self.elements(id).into_iter().find(|(i, _)| i == id).map(|(_, l)| l)
    }

    fn open_window(&mut self) {
        self.call("ui.menu.invoke", json!({"command": "rek.cards.dialog", "params": {}}));
        self.frames(6);
    }

    /// The clips on the Title Cards track, and their start times.
    fn cards(&mut self) -> Vec<filmcraft_project::TrackItem> {
        let q = self.harness.state().session.active_sequence().unwrap().clone();
        q.video_tracks.iter().find(|t| t.name == "Title Cards").map(|t| t.items.clone()).unwrap_or_default()
    }
}

#[test]
fn the_window_proposes_cards_from_the_transcript_and_adds_the_chosen_ones() {
    let mut d = Driver::demo(true);
    assert!(d.label_of("cards.add").is_none(), "closed to begin with");
    d.open_window();
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 2 cards"), "{:?}", d.elements("cards."));
    assert!(d.label_of("cards.row.0.number").is_some(), "the number card shows its wording: {:?}", d.elements("cards."));
    assert!(d.label_of("cards.row.1.text").is_some(), "the statement card too");
    assert!(d.cards().is_empty(), "nothing is placed by looking");

    // leave the statement out
    d.call("ui.click", json!({"id": "cards.row.1"}));
    d.frames(3);
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 1 card"));
    d.call("ui.click", json!({"id": "cards.add"}));
    d.frames(6);
    let cards = d.cards();
    assert_eq!(cards.len(), 1, "the one card that was chosen");
    let number = cards[0].effects.iter().find(|e| e.params.get("name").and_then(|p| p.text_ref_at(Tick::ZERO)) == Some("Number")).unwrap();
    assert_eq!(number.params["text"].text_ref_at(Tick::ZERO), Some("$66 MILLION"));
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 0 cards"), "the list is cleared, so the same cards are not added twice");
    assert!(d.harness.state().ui.status.contains("1 title cards"), "{}", d.harness.state().ui.status);
    assert!(d.label_of("cards.message").is_some_and(|m| m.contains("1 title cards")), "the tab says what was done");
}

#[test]
fn the_tab_has_the_same_model_controls_as_the_scanner() {
    let mut d = Driver::demo(true);
    d.harness.state_mut().rek.ai.use_no_models();
    d.open_window();
    assert_eq!(d.harness.state().ui.text_tab, "Title Cards");
    for id in ["rek.ai.model", "rek.ai.load", "rek.ai.models"] {
        assert!(d.label_of(id).is_some(), "{id} is under the cards: {:?}", d.elements("rek.ai."));
    }
    // and the scanner tab shows the very same controls (one choice for both)
    d.call("ui.click", json!({"id": "text.tab.AI Transcript Scanner"}));
    d.frames(4);
    for id in ["rek.ai.model", "rek.ai.load", "rek.ai.models"] {
        assert!(d.label_of(id).is_some(), "{id}");
    }
    assert!(d.label_of("cards.ai").is_none(), "the cards controls are on their own tab");
}

#[test]
fn without_a_transcript_the_window_says_what_to_do() {
    let mut d = Driver::demo(false);
    d.open_window();
    let msg = d.label_of("cards.message").expect("a message");
    assert!(msg.contains("transcript"), "{msg}");
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 0 cards"));
    assert!(d.cards().is_empty());
}

// ---------------------------------------------------------------------------------- the AI

/// A stand-in for llama-server: answers each chat request with the next of `replies` as `(status, assistant text)` (the last
/// one repeats), and keeps the request bodies.
fn mock_model(replies: Vec<(u16, String)>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let kept = bodies.clone();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let Ok(mut s) = stream else { break };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let (head, len) = loop {
                let k = s.read(&mut tmp).unwrap_or(0);
                if k == 0 {
                    break (buf.len(), 0);
                }
                buf.extend_from_slice(&tmp[..k]);
                if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let text = String::from_utf8_lossy(&buf[..at]).to_lowercase();
                    let len = text.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    break (at + 4, len);
                }
            };
            while buf.len() < head + len {
                let k = s.read(&mut tmp).unwrap_or(0);
                if k == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..k]);
            }
            kept.lock().unwrap().push(String::from_utf8_lossy(&buf[head.min(buf.len())..]).to_string());
            let (code, text) = replies[n.min(replies.len() - 1)].clone();
            let body = if code == 200 { json!({"choices": [{"message": {"content": text}}]}).to_string() } else { text };
            let reply = format!("HTTP/1.1 {code} Reply\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(reply.as_bytes());
        }
    });
    (port, bodies)
}

impl Driver {
    /// Frames until `done` says so (the model works on another thread).
    fn wait_for(&mut self, what: &str, done: impl Fn(&mut Driver) -> bool) {
        for _ in 0..400 {
            self.frames(3);
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("waited for {what}: {:?}", self.elements("cards."));
    }
}

#[test]
fn the_ai_chooses_the_cards_and_the_times_stay_the_transcripts() {
    let reply = json!({"cards": [
        {"line": 1, "kind": "stat", "number": "$66 MILLION", "label": "WORLD BANK LOAN TO THE PROGRAM"},
        {"line": 2, "kind": "statement", "text": "NATO JETS SCRAMBLE", "start": 99999}
    ]})
    .to_string();
    let (port, bodies) = mock_model(vec![(200, reply)]);
    let mut d = Driver::demo(true);
    d.harness.state_mut().rek.ai.set_server(LlmServer::external(port, "key"));
    d.open_window();
    assert_eq!(d.label_of("cards.source").as_deref(), Some("rules"));
    d.call("ui.click", json!({"id": "cards.ai"}));
    d.wait_for("the model's cards", |d| d.label_of("cards.source").as_deref() == Some("the AI model"));
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 2 cards"));

    // what the model was asked: the numbered sentences, as JSON was asked for
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one part of narration, one question");
    let q: Value = serde_json::from_str(&sent[0]).unwrap();
    let user = q["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("1 [0:00] The World Bank lent $66 million to the program."), "{user}");
    assert!(user.contains("2 [0:03] NATO jets scramble."), "{user}");
    assert_eq!(q["response_format"]["type"], "json_object");

    // add them: the model's words, the transcript's times
    let first_start = d.harness.state().session.active_sequence().unwrap().audio_tracks[0].items[0].start;
    d.call("ui.click", json!({"id": "cards.add"}));
    d.frames(6);
    let cards = d.cards();
    assert_eq!(cards.len(), 2);
    let text_of = |it: &filmcraft_project::TrackItem, name: &str| {
        it.effects
            .iter()
            .find(|e| e.params.get("name").and_then(|p| p.text_ref_at(Tick::ZERO)) == Some(name))
            .and_then(|e| e.params["text"].text_ref_at(Tick::ZERO))
            .map(str::to_string)
    };
    assert_eq!(text_of(&cards[0], "Label").as_deref(), Some("WORLD BANK LOAN TO THE PROGRAM"), "the model's label, not the rules'");
    assert_eq!(text_of(&cards[1], "Statement").as_deref(), Some("NATO JETS SCRAMBLE"));
    let seconds = |t: Tick| t.seconds();
    // "$66" is said 0.5 s into the clip: the card appears a moment before; the model's own `start` was ignored
    assert!((seconds(cards[0].start) - (seconds(first_start) + 0.35)).abs() < 0.1, "{}", seconds(cards[0].start));
    assert!(seconds(cards[1].start) < 10.0, "{}", seconds(cards[1].start));
}

#[test]
fn a_model_that_fails_leaves_the_rules_proposals_and_says_so() {
    let (port, _) = mock_model(vec![(500, "boom".to_string())]);
    let mut d = Driver::demo(true);
    d.harness.state_mut().rek.ai.set_server(LlmServer::external(port, "key"));
    d.open_window();
    d.call("ui.click", json!({"id": "cards.ai"}));
    d.wait_for("the error", |d| d.label_of("cards.message").is_some());
    let msg = d.label_of("cards.message").unwrap();
    assert!(msg.contains("500"), "{msg}");
    assert_eq!(d.label_of("cards.source").as_deref(), Some("rules"), "the list is still the rules'");
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 2 cards"));
    assert!(d.label_of("cards.ai").is_some(), "and it can be asked again");
}

#[test]
fn a_reply_with_nothing_usable_says_so_and_keeps_the_list() {
    let (port, _) = mock_model(vec![(200, "I could not find anything worth a card.".to_string())]);
    let mut d = Driver::demo(true);
    d.harness.state_mut().rek.ai.set_server(LlmServer::external(port, "key"));
    d.open_window();
    d.call("ui.click", json!({"id": "cards.ai"}));
    d.wait_for("the answer", |d| d.label_of("cards.message").is_some());
    assert!(d.label_of("cards.message").unwrap().contains("did not suggest"));
    assert_eq!(d.label_of("cards.source").as_deref(), Some("rules"));
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 2 cards"));
}

#[test]
fn without_a_model_the_ai_cannot_be_asked() {
    let mut d = Driver::demo(true);
    d.harness.state_mut().rek.ai.use_no_models();
    d.open_window();
    d.call("ui.click", json!({"id": "cards.ai"}));
    d.frames(6);
    assert!(d.label_of("cards.ai.stop").is_none(), "nothing started");
    assert_eq!(d.label_of("cards.source").as_deref(), Some("rules"));
    assert_eq!(d.label_of("cards.add").as_deref(), Some("Add 2 cards"), "the rules' cards are there to use");
}

#[test]
fn the_cards_setting_changes_what_the_model_is_asked_for() {
    use filmcraft_engine::title_cards::Density;
    let reply = json!({"cards": [{"line": 2, "kind": "statement", "text": "NATO JETS SCRAMBLE"}]}).to_string();
    let ask = |density: Option<Density>| -> String {
        let (port, bodies) = mock_model(vec![(200, reply.clone())]);
        let mut d = Driver::demo(true);
        d.harness.state_mut().rek.ai.set_server(LlmServer::external(port, "key"));
        if let Some(density) = density {
            d.harness.state_mut().rek.cards.set_density(density);
        }
        d.open_window();
        assert!(d.label_of("cards.density").is_some(), "the choice is in the window: {:?}", d.elements("cards."));
        d.call("ui.click", json!({"id": "cards.ai"}));
        d.wait_for("the answer", |d| d.label_of("cards.source").as_deref() == Some("the AI model"));
        let sent = bodies.lock().unwrap().clone();
        let q: Value = serde_json::from_str(&sent[0]).unwrap();
        q["messages"][1]["content"].as_str().unwrap().to_string()
    };
    // Throughout is what it starts as: a card for the whole narration
    let all = ask(None);
    assert!(all.contains("every stretch of the narration") && all.contains("nearly every one of the 2 sentences"), "{all}");
    assert!(!all.contains("nothing striking"));
    // Key moments asks only for the striking ones
    let key = ask(Some(Density::KeyMoments));
    assert!(key.contains("nothing striking") && !key.contains("every stretch"), "{key}");
}
