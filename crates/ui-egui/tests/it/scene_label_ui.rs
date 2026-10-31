//! Headless UI test of the Scene label row: always on the Timeline, a right-click adds a label at the playhead, a
//! right-click on a label deletes it, and the selected label is edited in the pane that normally holds Effect Controls.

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
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 1060.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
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

    fn exec(&mut self, cmd: &str, params: Value) -> Value {
        self.call("engine.execute", json!({"command": cmd, "params": params}))
    }

    fn has(&mut self, id: &str) -> bool {
        let v = self.call("ui.elements", json!({"prefix": id}));
        v.as_array().is_some_and(|a| a.iter().any(|e| e["id"] == json!(id)))
    }

    fn labels(&mut self) -> Vec<String> {
        let r = self.exec("captions.list", json!({}));
        r["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["role"] == json!("sceneLabels"))
            .flat_map(|t| t["captions"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap().to_string()))
            .collect()
    }
}

#[test]
fn the_scene_row_is_always_there_and_a_right_click_adds_and_deletes_labels() {
    let mut d = Driver::demo();
    // there from the start, with no scene label track behind it yet
    assert!(d.has("timeline.sceneLane"), "the Scene row is on every sequence");
    assert!(d.has("timeline.captionTrack.SC"));
    assert!(d.labels().is_empty());

    // right-click the row: Add Scene Label puts a label at the playhead
    d.exec("playhead.set", json!({"seconds": 2.0}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane", "button": "right"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane.menu.add"}));
    d.frames(4);
    assert_eq!(d.labels(), ["Scene 1"]);

    // the new label is selected and its editor fills the pane that holds Effect Controls
    assert!(d.has("properties.caption.text"), "the scene label editor is shown");

    // its look is edited there too: a place of its own, then back to the track's
    assert!(d.has("properties.scene.font") && d.has("properties.scene.color") && d.has("properties.scene.size"));
    d.call("ui.click", json!({"id": "properties.scene.anchor.bottom"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "properties.scene.align.left"}));
    d.frames(3);
    let look = d.exec("captions.list", json!({}));
    let style = look["tracks"].as_array().unwrap().iter().find(|t| t["role"] == json!("sceneLabels")).unwrap()["captions"][0]["style"].clone();
    assert_eq!((style["anchor"].clone(), style["align"].clone()), (json!("Bottom"), json!("Left")), "{style}");
    d.call("ui.click", json!({"id": "properties.scene.reset"}));
    d.frames(3);
    let look = d.exec("captions.list", json!({}));
    let style = look["tracks"].as_array().unwrap().iter().find(|t| t["role"] == json!("sceneLabels")).unwrap()["captions"][0]["style"].clone();
    assert_eq!(style, json!({}), "back to the track's look");
    let ids = d.call("ui.elements", json!({"prefix": "timeline.caption."}));
    let block =
        ids.as_array().unwrap().iter().find_map(|e| e["id"].as_str().filter(|i| i.matches('.').count() == 2).map(str::to_string)).expect("the label's block");

    // a second label further on, then delete the first from its right-click menu
    d.exec("playhead.set", json!({"seconds": 10.0}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane", "button": "right"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane.menu.add"}));
    d.frames(4);
    assert_eq!(d.labels(), ["Scene 1", "Scene 2"]);
    d.call("ui.click", json!({"id": block, "button": "right"}));
    d.frames(3);
    d.call("ui.click", json!({"id": format!("{block}.menu.delete")}));
    d.frames(4);
    assert_eq!(d.labels(), ["Scene 2"]);
    d.exec("edit.undo", json!({}));
    d.frames(3);
    assert_eq!(d.labels(), ["Scene 1", "Scene 2"], "deleting is one undo step");
}
