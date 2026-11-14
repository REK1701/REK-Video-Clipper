//! Headless UI test of Generate Title Cards: the window proposes cards from the transcript, a card can be left out or
//! reworded, and Add puts the chosen ones on a Title Cards track.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::{Transcript, Word};
use filmcraft_time::Tick;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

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
    assert!(d.label_of("cards.add").is_none(), "the window closed");
    assert!(d.harness.state().ui.status.contains("1 title cards"), "{}", d.harness.state().ui.status);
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
