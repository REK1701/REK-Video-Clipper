//! A search step in a clip's transcript scrolls to the words it selects, however far down the list they are.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn demo() -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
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
    fn exec(&mut self, cmd: &str, params: Value) -> Value {
        self.ok("engine.execute", json!({"command": cmd, "params": params}))
    }
    /// How often `word` is drawn where it can be seen.
    fn visible(&self, word: &str) -> usize {
        fn count(shape: &egui::Shape, clip: egui::Rect, word: &str) -> usize {
            match shape {
                egui::Shape::Vec(v) => v.iter().map(|s| count(s, clip, word)).sum(),
                egui::Shape::Text(t) => usize::from(t.galley.text() == word && clip.contains_rect(egui::Rect::from_min_size(t.pos, t.galley.size()))),
                _ => 0,
            }
        }
        self.harness.output().shapes.iter().map(|c| count(&c.shape, c.clip_rect, word)).sum()
    }
}

#[test]
fn next_scrolls_to_a_hit_far_down_a_long_transcript() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    // a long talk: 600 sentences of six words, one of them holding a word of its own near the end
    let clip = {
        let s = &d.harness.state().session;
        s.project.items.iter().find(|(_, it)| it.as_media().is_some_and(|m| m.info.has_audio())).map(|(id, _)| id.0).expect("a clip with sound")
    };
    const TICK: i64 = 254_016_000_000;
    let words: Vec<Value> = (0..3600)
        .map(|i| {
            let text = match i {
                3302 => "zebra.",
                _ if i % 6 == 5 => "there.",
                _ => "word",
            };
            json!({"text": text, "start": i * TICK / 4, "end": i * TICK / 4 + TICK / 5, "speaker": 0})
        })
        .collect();
    d.exec("transcript.set", json!({"item": clip, "transcript": {"language": "en", "words": words}}));
    d.exec("source.open", json!({"item": clip}));
    d.exec("window.panel.Text", json!({}));
    d.ok("ui.click", json!({"id": "text.scope.clip"}));
    d.frames(3);
    assert_eq!(d.visible("zebra."), 0, "it is far below the top of the list");

    d.ok("ui.click", json!({"id": "rek.transcript.search"}));
    d.ok("ui.type", json!({"text": "zebra"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "rek.transcript.next"}));
    d.frames(3);
    assert_eq!(d.visible("zebra."), 1, "Next selects the word, so the list must show it");
}
