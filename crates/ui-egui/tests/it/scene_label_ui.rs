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
    // the sections can be folded, as a clip's are: the Placement is then in view
    for section in ["motion", "opacity", "text"] {
        d.call("ui.click", json!({"id": format!("properties.scene.section.{section}")}));
        d.frames(2);
    }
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

/// The same Effect Controls as a clip's, for the timecode: a click on `TC` on the Timecode row picks it (no drop-down), and Motion, Opacity, Text and
/// Placement are there, with Position, Scale, Rotation and Opacity as numbers.
#[test]
fn the_timecode_is_picked_on_its_own_row_and_has_a_clips_controls() {
    let mut d = Driver::demo();
    assert!(!d.has("properties.timecode.scale"), "nothing of it is shown until it is picked");
    d.call("ui.click", json!({"id": "timeline.timecode.pick"}));
    d.frames(4);
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["enabled"], json!(true), "picking it turns it on");
    assert!(!d.has("timeline.framing.timecode"), "it is not on the Framing row any more");
    for id in [
        "properties.timecode.section.motion",
        "properties.timecode.position",
        "properties.timecode.scale",
        "properties.timecode.rotation",
        "properties.timecode.section.opacity",
        "properties.timecode.opacity",
        "properties.timecode.section.text",
        "properties.timecode.font",
        "properties.timecode.size",
        "properties.timecode.color",
        "properties.timecode.background",
        "properties.timecode.outline",
        "properties.timecode.section.placement",
        "properties.timecode.position.topLeft",
    ] {
        assert!(d.has(id), "{id} is in Effect Controls");
    }
    // a corner is picked from the row of choices there
    d.call("ui.click", json!({"id": "properties.timecode.position.topLeft"}));
    d.frames(3);
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["position"], json!("topLeft"));
    // a number is typed into like any other
    let r = d.call("ui.elements", json!({"prefix": "properties.timecode.scale"}))[0]["rect"].clone();
    let (x, y) = (r[0].as_f64().unwrap() + 20.0, r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.0);
    d.call("ui.click", json!({"x": x, "y": y}));
    d.frames(3);
    d.call("ui.key", json!({"key": "Ctrl+A"}));
    d.call("ui.type", json!({"text": "150"}));
    d.call("ui.key", json!({"key": "Enter"}));
    d.frames(4);
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["motion"]["scale"], json!(150.0));
    // the reset arrow of Motion puts it back
    d.call("ui.click", json!({"id": "properties.timecode.reset.motion"}));
    d.frames(3);
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["motion"]["scale"], json!(100.0));
    // picking a clip lets go of it
    d.exec("edit.selectAll", json!({}));
    d.frames(4);
    assert!(!d.has("properties.timecode.scale"), "a clip's own controls are shown instead");
}

/// A scene label has them too, where its text is edited.
#[test]
fn a_scene_label_has_motion_opacity_and_text_controls() {
    let mut d = Driver::demo();
    d.exec("playhead.set", json!({"seconds": 2.0}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane", "button": "right"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "timeline.sceneLane.menu.add"}));
    d.frames(4);
    for id in [
        "properties.caption.text",
        "properties.scene.section.motion",
        "properties.scene.position",
        "properties.scene.scale",
        "properties.scene.rotation",
        "properties.scene.opacity",
        "properties.scene.font",
        "properties.scene.size",
        "properties.scene.outline",
        "properties.scene.anchor.top",
    ] {
        assert!(d.has(id), "{id} is in Effect Controls");
    }
    // Opacity typed in goes to this label alone
    let r = d.call("ui.elements", json!({"prefix": "properties.scene.opacity"}))[0]["rect"].clone();
    let (x, y) = (r[0].as_f64().unwrap() + 20.0, r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.0);
    d.call("ui.click", json!({"x": x, "y": y}));
    d.frames(3);
    d.call("ui.key", json!({"key": "Ctrl+A"}));
    d.call("ui.type", json!({"text": "40"}));
    d.call("ui.key", json!({"key": "Enter"}));
    d.frames(4);
    let look = d.exec("captions.list", json!({}));
    let style = look["tracks"].as_array().unwrap().iter().find(|t| t["role"] == json!("sceneLabels")).unwrap()["captions"][0]["style"].clone();
    assert_eq!(style["opacity"], json!(40.0), "{style}");
    d.call("ui.click", json!({"id": "properties.scene.reset"}));
    d.frames(3);
}

/// The timecode is a track of its own under the Framing row: `TC` badge, its own eye and switch. The Framing eye does not touch it.
#[test]
fn the_timecode_has_a_row_of_its_own_with_its_own_eye_and_switch() {
    let mut d = Driver::demo();
    for id in ["timeline.framing.badge", "timeline.timecode.badge", "timeline.timecode.visible", "timeline.timecode.toggle", "timeline.timecode.pick"] {
        assert!(d.has(id), "{id}");
    }
    let rect = |d: &mut Driver, id: &str| -> [f32; 4] {
        let v = d.call("ui.elements", json!({"prefix": id}));
        let e = v.as_array().and_then(|a| a.iter().find(|e| e["id"] == id)).cloned().unwrap_or_else(|| panic!("no {id}: {v}"));
        let r: Vec<f32> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
        [r[0], r[1], r[2], r[3]]
    };
    let (framing, timecode) = (rect(&mut d, "timeline.framing.badge"), rect(&mut d, "timeline.timecode.badge"));
    assert!(timecode[1] > framing[1] + framing[3], "the Timecode row is under the Framing row");
    // the switch turns it on and off
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["enabled"], json!(false));
    d.call("ui.click", json!({"id": "timeline.timecode.toggle"}));
    d.frames(3);
    assert_eq!(d.exec("framing.inspect", json!({}))["timecode"]["enabled"], json!(true));
    // its eye hides it without switching it off; the Framing eye leaves it alone
    d.call("ui.click", json!({"id": "timeline.framing.visible"}));
    d.frames(3);
    let f = d.exec("framing.inspect", json!({}));
    assert_eq!((f["visible"].clone(), f["timecodeVisible"].clone()), (json!(false), json!(true)));
    d.call("ui.click", json!({"id": "timeline.timecode.visible"}));
    d.frames(3);
    let f = d.exec("framing.inspect", json!({}));
    assert_eq!((f["timecodeVisible"].clone(), f["timecode"]["enabled"].clone()), (json!(false), json!(true)));
}
