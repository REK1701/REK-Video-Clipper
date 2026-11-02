//! The Transcript tab names its target: the sequence, a clip picked in the Project panel, or several clips, follows what was
//! picked last, and the Auto / Clip / Sequence switch pins it. What it shows and what Transcribe does are that target.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::ItemId;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use filmcraft_ui_egui::dock::PanelKind;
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
    fn label(&mut self, id: &str) -> String {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        v.as_array().unwrap().iter().find(|e| e["id"] == id).and_then(|e| e["label"].as_str().map(str::to_string)).unwrap_or_default()
    }
    fn has(&mut self, id: &str) -> bool {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        v.as_array().unwrap().iter().any(|e| e["id"] == id)
    }
    /// What the last click in `panel` leaves as the thing picked last.
    fn focus(&mut self, panel: PanelKind) {
        self.harness.state_mut().ui.focused = panel;
        self.frames(2);
    }
    /// Two clips of the bin that are not on the Timeline's audio tracks, with a transcript each (made as an agent without a speech
    /// model would).
    fn two_loose_clips(&mut self) -> [ItemId; 2] {
        let s = &self.harness.state().session;
        let on_timeline: Vec<ItemId> = s.active_sequence().unwrap().audio_tracks.iter().flat_map(|t| t.items.iter().map(|i| i.item)).collect();
        let loose: Vec<ItemId> = s
            .project
            .items
            .iter()
            .filter(|(id, it)| it.as_media().is_some_and(|m| m.info.has_audio()) && !on_timeline.contains(id))
            .map(|(id, _)| *id)
            .take(2)
            .collect();
        assert_eq!(loose.len(), 2, "the demo has bin clips that are not on the Timeline");
        for (k, id) in loose.iter().enumerate() {
            let words: Vec<Value> = ["Loose", "clip", "talking"].iter().enumerate().map(|(i, w)| json!({"text": w, "start": (i as i64 + 1) * 254_016_000_000i64 / 2, "end": (i as i64 + 1) * 254_016_000_000i64 / 2 + 100_000_000_000i64, "speaker": 0})).collect();
            let _ = k;
            self.exec("transcript.set", json!({"item": id.0, "transcript": {"language": "en", "words": words}}));
        }
        [loose[0], loose[1]]
    }
}

fn open_transcript_tab(d: &mut Driver) {
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
}

#[test]
fn the_tab_follows_what_was_picked_last_and_the_switch_pins_it() {
    let mut d = Driver::demo();
    open_transcript_tab(&mut d);
    // nothing picked: the sequence, named
    d.focus(PanelKind::Timeline);
    assert!(d.label("text.scope.target").starts_with("Sequence:"), "{}", d.label("text.scope.target"));
    assert!(d.has("text.scope.auto") && d.has("text.scope.clip") && d.has("text.scope.sequence"));

    // a clip picked in the Project panel: the tab is about that clip, and says it has a transcript
    let [a, b] = d.two_loose_clips();
    d.exec("project.select", json!({"items": [a.0]}));
    d.focus(PanelKind::Project);
    let name_a = d.harness.state().session.project.item(a).unwrap().name.clone();
    let line = d.label("text.scope.target");
    assert!(line.starts_with("Clip:") && line.contains(&name_a) && line.contains("3 words"), "{line}");
    assert_eq!(d.label("text.scope.transcribe"), "Re-transcribe", "it already has one");
    assert!(d.has("rek.transcript.search"), "and its words are shown");

    // the Timeline picked again: back to the sequence
    d.focus(PanelKind::Timeline);
    assert!(d.label("text.scope.target").starts_with("Sequence:"));
    // pinned to Clip, it stays on the clip whatever is focused
    d.ok("ui.click", json!({"id": "text.scope.clip"}));
    d.frames(2);
    assert!(d.label("text.scope.target").starts_with("Clip:"));
    d.ok("ui.click", json!({"id": "text.scope.auto"}));

    // two clips picked: a list, one row each, with a way into a transcript and back
    d.exec("project.select", json!({"items": [a.0, b.0]}));
    d.focus(PanelKind::Project);
    assert!(d.label("text.scope.target").contains("2 clips picked"), "{}", d.label("text.scope.target"));
    assert!(d.has(&format!("text.scope.clip.{}", a.0)) && d.has(&format!("text.scope.clip.{}", b.0)));
    d.ok("ui.click", json!({"id": format!("text.scope.view.{}", b.0)}));
    d.frames(2);
    assert!(d.label("text.scope.target").starts_with("Clip:"), "{}", d.label("text.scope.target"));
    assert!(d.has("text.scope.all"), "a way back to the list");
    d.ok("ui.click", json!({"id": "text.scope.all"}));
    d.frames(2);
    assert!(d.label("text.scope.target").contains("2 clips picked"));

    // a clip with no transcript: Transcribe says so
    let q = d.harness.state().session.active_sequence().unwrap().audio_tracks[0].items[0].item;
    d.exec("project.select", json!({"items": [q.0]}));
    d.focus(PanelKind::Project);
    assert!(d.label("text.scope.target").contains("not transcribed"), "{}", d.label("text.scope.target"));
    assert_ne!(d.label("text.scope.transcribe"), "Re-transcribe");
}

/// The Source monitor is where a clip is read too: with a clip open there and picked last, it is the target.
#[test]
fn the_clip_open_in_the_source_monitor_is_the_target_when_it_was_picked_last() {
    let mut d = Driver::demo();
    open_transcript_tab(&mut d);
    let [a, _] = d.two_loose_clips();
    d.exec("source.open", json!({"item": a.0}));
    // (opening a clip brings the Source monitor forward: the Text panel is brought back beside it)
    d.exec("window.panel.Text", json!({}));
    d.focus(PanelKind::Source);
    let line = d.label("text.scope.target");
    assert!(line.starts_with("Clip:") && line.contains("3 words"), "{line}");
}

/// Right-click a clip in the Project panel ▸ Show Transcript: the Transcript tab is about that clip.
#[test]
fn the_project_panels_clip_menu_shows_the_clips_transcript() {
    let mut d = Driver::demo();
    open_transcript_tab(&mut d);
    let [a, _] = d.two_loose_clips();
    let bin = loose_bin(&mut d, a);
    d.ok("ui.menu.invoke", json!({"id": "projectPanel.openBin", "params": {"bin": bin, "how": "inPlace"}}));
    d.exec("project.view.set", json!({"view": "list"}));
    d.frames(3);
    let row = format!("project.item.{}", a.0);
    let v = d.ok("ui.elements", json!({"prefix": &row}));
    let e = v.as_array().unwrap().iter().find(|e| e["id"] == row.as_str()).unwrap_or_else(|| panic!("no {row} in {v}")).clone();
    let r: Vec<f64> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    d.ok("ui.click", json!({"x": r[0] + 20.0, "y": r[1] + r[3] / 2.0, "button": "right"}));
    d.frames(3);
    assert!(d.has("project.menu.transcribe") && d.has("project.menu.showTranscript"));
    d.ok("ui.click", json!({"id": "project.menu.showTranscript"}));
    d.frames(3);
    let line = d.label("text.scope.target");
    let name = d.harness.state().session.project.item(a).unwrap().name.clone();
    assert!(line.starts_with("Clip:") && line.contains(&name) && line.contains("3 words"), "{line}");
}

/// The bin that holds `item`.
fn loose_bin(d: &mut Driver, item: ItemId) -> u64 {
    fn find(b: &filmcraft_project::Bin, item: ItemId) -> Option<u64> {
        b.children.iter().find_map(|c| match c {
            filmcraft_project::BinEntry::Item(i) if *i == item => Some(b.id.0),
            filmcraft_project::BinEntry::Bin(sub) => find(sub, item),
            _ => None,
        })
    }
    find(&d.harness.state().session.project.root, item).expect("the clip is in a bin")
}
