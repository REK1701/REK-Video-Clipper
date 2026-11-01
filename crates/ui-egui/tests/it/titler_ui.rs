//! Headless UI test of the Legacy Title Designer: a new title shows its text in the Text field, an existing title picked on
//! the Timeline shows its text too, and double-clicking a title on the Timeline opens the designer on it.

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

    fn exec(&mut self, cmd: &str, params: Value) -> Value {
        self.call("engine.execute", json!({"command": cmd, "params": params}))
    }

    fn elements(&mut self, prefix: &str) -> Vec<(String, String)> {
        let v = self.call("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().map(|e| (e["id"].as_str().unwrap_or("").to_string(), e["label"].as_str().unwrap_or("").to_string())).collect()
    }

    fn label_of(&mut self, id: &str) -> Option<String> {
        self.elements(id).into_iter().find(|(i, _)| i == id).map(|(_, l)| l)
    }
}

#[test]
fn a_new_title_shows_its_text_in_the_designer() {
    let mut d = Driver::demo();
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    let shown = d.elements("titler.");
    assert!(shown.iter().any(|(i, _)| i == "titler.save"), "the designer is open: {shown:?}");
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Your Title"), "the Text field holds the new title's text: {shown:?}");
}

#[test]
fn adding_text_to_a_title_selects_it_and_shows_its_text() {
    let mut d = Driver::demo();
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.frames(6);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("New text"), "{:?}", d.elements("titler."));
}

#[test]
fn a_title_picked_on_the_timeline_shows_its_text_when_the_designer_opens() {
    let mut d = Driver::demo();
    d.exec("graphics.newText", json!({"text": "Hello there", "seconds": 4}));
    d.frames(3);
    // pick something else, then the title again, as a click on the Timeline does
    let clip = d.exec("graphics.newText", json!({"text": "Second", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Second"), "{:?}", d.elements("titler."));
}

#[test]
fn a_title_opened_with_nothing_picked_in_it_starts_on_its_text() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Fresh from the file", "seconds": 4}))["clip"].as_u64().unwrap();
    // as after opening a saved project: the title is picked, no object in it is
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": []}));
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Fresh from the file"), "{:?}", d.elements("titler."));
}

#[test]
fn double_clicking_a_title_on_the_timeline_opens_the_designer_on_it() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Double me", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": []}));
    // nothing picked, the playhead elsewhere, the designer closed
    d.exec("timeline.select", json!({"clips": []}));
    d.exec("playhead.set", json!({"seconds": 0.0}));
    d.frames(4);
    assert!(d.label_of("titler.save").is_none());
    // where the title is drawn, from the Timeline's own clip element: the track above the others may be scrolled off, so
    // wheel the tracks until its whole row shows
    let id = format!("timeline.clip.{clip}");
    let rect = |d: &mut Driver| {
        let el = d.call("ui.elements", json!({"prefix": id.clone()}));
        el.as_array().unwrap().iter().find(|e| e["id"] == json!(id)).map(|e| e["rect"].clone())
    };
    let mut r = rect(&mut d).expect("the title is drawn");
    for _ in 0..30 {
        if r[3].as_f64().unwrap_or(0.0) > 20.0 {
            break;
        }
        d.call("ui.scroll", json!({"x": 900, "y": 860, "dx": 0, "dy": 30}));
        d.frames(3);
        r = rect(&mut d).expect("the title is drawn");
    }
    let (x, y) = (r[0].as_f64().unwrap() + r[2].as_f64().unwrap() / 2.0, r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.0);
    d.call("ui.click", json!({"x": x, "y": y, "count": 2}));
    d.frames(8);
    assert!(d.label_of("titler.save").is_some(), "the designer opened: {:?}", d.elements("titler."));
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Double me"));
}

#[test]
fn a_title_on_a_switched_off_track_says_so_and_can_be_shown() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Hidden", "seconds": 4}))["clip"].as_u64().unwrap();
    let track = {
        let s = d.harness.state().session.active_sequence().unwrap().clone();
        s.video_tracks.iter().find(|t| t.items.iter().any(|i| i.id.0 == clip)).unwrap().id.0
    };
    d.exec("timeline.setTrack", json!({"track": track, "enabled": false}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    assert!(d.label_of("titler.showTitle").is_some(), "the designer says the title is hidden: {:?}", d.elements("titler."));
    d.call("ui.click", json!({"id": "titler.showTitle"}));
    d.frames(6);
    assert!(d.label_of("titler.showTitle").is_none(), "and the notice goes once the track is on");
    let on = d.harness.state().session.active_sequence().unwrap().video_tracks.iter().find(|t| t.id.0 == track).unwrap().enabled;
    assert!(on, "the track was switched on");
}

/// The designer edits a title as authored: moving it with the clip's Motion on the Timeline (or fading it) changes where it sits
/// in the film, never the place of its objects or its handles in the designer.
#[test]
fn moving_the_title_on_the_timeline_does_not_move_it_in_the_designer() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Steady", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(8);
    let handle = |d: &mut Driver| {
        let el = d.call("ui.elements", json!({"prefix": format!("program.layer.{clip}.0.handle.0")}));
        el.as_array().and_then(|a| a.first()).map(|e| e["rect"].clone()).unwrap_or(Value::Null)
    };
    let before = handle(&mut d);
    assert!(!before.is_null(), "the text's handles are on the designer's picture");
    // move, scale and fade the title as a whole, the way Effect Controls ▸ Motion and Opacity do
    d.exec("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "scale", "value": 40.0}));
    d.exec("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "rotation", "value": 25.0}));
    d.exec("effects.setParam", json!({"clip": clip, "effect": "opacity", "param": "opacity", "value": 30.0}));
    d.frames(8);
    assert_eq!(handle(&mut d), before, "the designer still shows the title where it was laid out");
}

/// On the Timeline a title is one layer like any other: Effect Controls lists Motion, Opacity and Time Remapping (and effects
/// added to it), not its text and shape settings, which belong to the Title Designer.
#[test]
fn effect_controls_does_not_list_a_titles_text_and_shape_settings() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Not here", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("graphics.newShape", json!({"clip": clip, "shape": "rectangle"}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.frames(6);
    d.call("ui.click", json!({"id": "panel.tab.EffectControls"}));
    d.frames(6);
    let ids: Vec<String> = d.elements("effectControls.").into_iter().map(|(i, _)| i).collect();
    for standard in ["effectControls.effect.motion", "effectControls.effect.opacity"] {
        assert!(ids.iter().any(|i| i == standard), "{standard} is listed: {ids:?}");
    }
    assert!(ids.iter().all(|i| !i.contains("graphic_")), "a title's text and shape layers are not in Effect Controls: {ids:?}");
}

/// On the Program monitor a title is one layer like any other: there are no boxes to grab for the text and shapes inside it, and
/// dragging the picture moves the title by its Motion, leaving its objects exactly where the Title Designer laid them out.
#[test]
fn dragging_a_title_on_the_program_monitor_moves_the_layer_not_its_objects() {
    let mut d = Driver::demo();
    // the title starts at the playhead and lasts 6 seconds
    d.exec("playhead.set", json!({"seconds": 1.0}));
    let clip = d.exec("graphics.newText", json!({"text": "One layer", "seconds": 6}))["clip"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.exec("playhead.set", json!({"seconds": 1.0}));
    d.frames(8);
    assert!(d.elements("program.layer.").is_empty(), "no object boxes for the title's text on the Program monitor");
    let objects = |d: &mut Driver| {
        let s = &d.harness.state().session;
        let it = s.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.clone();
        let layer = it.effects.iter().find(|e| e.effect == "graphic_text").unwrap().clone();
        let motion = it.effects.iter().find(|e| e.effect == "motion").unwrap().clone();
        (layer, motion)
    };
    // (half size, so the box has room around it and its middle is not the anchor point)
    d.exec("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "scale", "value": 50.0}));
    d.frames(4);
    let (layer_before, motion_before) = objects(&mut d);
    let pic = d.call("ui.elements", json!({"prefix": "program.picture"}));
    let r = pic.as_array().unwrap().iter().find(|e| e["id"] == json!("program.picture")).expect("the Program picture")["rect"].clone();
    let (cx, cy) = (r[0].as_f64().unwrap() + r[2].as_f64().unwrap() / 2.0, r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.0);
    // as for any clip, a double-click on its picture brings up the box with its Motion handles; dragging inside it moves the clip
    d.call("ui.click", json!({"x": cx, "y": cy, "count": 2}));
    d.frames(4);
    let b = d.call("ui.elements", json!({"prefix": "program.transform.box"}))[0]["rect"].clone();
    let (bx, by) = (b[0].as_f64().unwrap() + b[2].as_f64().unwrap() * 0.3, b[1].as_f64().unwrap() + b[3].as_f64().unwrap() * 0.3);
    d.call("ui.drag", json!({"from": {"x": bx, "y": by}, "to": {"x": bx + 40.0, "y": by + 20.0}, "steps": 6}));
    d.frames(6);
    let (layer_after, motion_after) = objects(&mut d);
    assert_eq!(layer_after, layer_before, "the objects inside the title did not move");
    assert_ne!(motion_after, motion_before, "the title moved as a layer, by its Motion");
}

/// Two text objects in one title: returns the clip and the layers' screen rectangles are looked up by automation id.
fn two_objects(d: &mut Driver) -> u64 {
    let clip = d.exec("graphics.newText", json!({"text": "Left one", "seconds": 4, "position": [400, 300]}))["clip"].as_u64().unwrap();
    d.exec("graphics.newText", json!({"clip": clip, "text": "Right one", "position": [1300, 700]}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(8);
    clip
}

fn left_edges(d: &mut Driver, clip: u64) -> Vec<f64> {
    let l = d.exec("graphics.list", json!({"clip": clip}));
    l["layers"].as_array().unwrap().iter().map(|x| x["quad"].as_array().unwrap().iter().map(|p| p[0].as_f64().unwrap()).fold(f64::MAX, f64::min)).collect()
}

#[test]
fn the_left_of_the_designer_aligns_and_centers_the_picked_objects() {
    let mut d = Driver::demo();
    let clip = two_objects(&mut d);
    for id in ["titler.align.left", "titler.center.horizontal", "titler.distribute.left", "titler.align.bottom"] {
        assert!(d.label_of(id).is_some(), "{id} is on the left of the designer");
    }
    // one object picked: Align and Center are there, Distribute waits for three
    let before = left_edges(&mut d, clip);
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1]}));
    d.frames(3);
    d.call("ui.click", json!({"id": "titler.align.left"}));
    d.frames(3);
    let after = left_edges(&mut d, clip);
    assert_ne!(before, after);
    assert!((after[0] - after[1]).abs() < 0.01, "both objects start at the same left edge: {after:?}");
    // Center puts them in the middle of the picture
    d.call("ui.click", json!({"id": "titler.center.horizontal"}));
    d.frames(3);
    let canvas_w = f64::from(d.harness.state().session.active_sequence().unwrap().settings.width);
    let l = d.exec("graphics.list", json!({"clip": clip}));
    let q = l["layers"][0]["quad"].as_array().unwrap().clone();
    let (x0, x1) = (q.iter().map(|p| p[0].as_f64().unwrap()).fold(f64::MAX, f64::min), q.iter().map(|p| p[0].as_f64().unwrap()).fold(f64::MIN, f64::max));
    assert!(((x0 + x1) / 2.0 - canvas_w / 2.0).abs() < 0.5, "centred: {x0}..{x1} of {canvas_w}");
}

#[test]
fn a_right_click_on_an_object_duplicates_deletes_and_arranges_it() {
    let mut d = Driver::demo();
    let clip = two_objects(&mut d);
    let count = |d: &mut Driver| d.exec("graphics.list", json!({"clip": clip}))["layers"].as_array().unwrap().len();
    assert_eq!(count(&mut d), 2);
    d.call("ui.click", json!({"id": format!("program.layer.{clip}.0"), "button": "right"}));
    d.frames(4);
    d.call("ui.click", json!({"id": "titler.menu.duplicate"}));
    d.frames(4);
    assert_eq!(count(&mut d), 3, "Duplicate");
    d.call("ui.click", json!({"id": format!("program.layer.{clip}.0"), "button": "right"}));
    d.frames(4);
    d.call("ui.click", json!({"id": "titler.menu.delete"}));
    d.frames(4);
    assert_eq!(count(&mut d), 2, "Delete");
    // Arrange ▸ Bring to Front puts the picked object on top (the last layer)
    d.call("ui.click", json!({"id": format!("program.layer.{clip}.0"), "button": "right"}));
    d.frames(4);
    d.call("ui.click", json!({"id": "titler.menu.arrange"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "titler.menu.arrange.front"}));
    d.frames(4);
    assert_eq!(d.harness.state().session.state.graphic_layers, vec![1], "the picked object went to the front");
}

#[test]
fn delete_and_ctrl_d_work_on_the_picked_object() {
    let mut d = Driver::demo();
    let clip = two_objects(&mut d);
    let count = |d: &mut Driver| d.exec("graphics.list", json!({"clip": clip}))["layers"].as_array().unwrap().len();
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": [0]}));
    d.frames(3);
    d.call("ui.key", json!({"key": "Ctrl+D"}));
    d.frames(3);
    assert_eq!(count(&mut d), 3, "Ctrl+D duplicates");
    d.call("ui.key", json!({"key": "Delete"}));
    d.frames(3);
    assert_eq!(count(&mut d), 2, "Delete removes the picked object");
}

/// The title's name and Save to project sit in the top section of the designer, above the picture.
#[test]
fn the_name_and_save_button_are_in_the_top_section() {
    let mut d = Driver::demo();
    let clip = two_objects(&mut d);
    let _ = clip;
    let y = |d: &mut Driver, id: &str| {
        let el = d.call("ui.elements", json!({"prefix": id}));
        el.as_array().unwrap().iter().find(|e| e["id"] == json!(id)).unwrap_or_else(|| panic!("no {id}"))["rect"][1].as_f64().unwrap()
    };
    let (name, save, picture, styles) =
        (y(&mut d, "titler.name"), y(&mut d, "titler.save"), y(&mut d, "titler.picture"), y(&mut d, "titler.style.Plain white"));
    assert!(name < picture && save < picture, "name {name} and save {save} are above the picture {picture}");
    assert!(styles > picture, "the title styles are still along the bottom");
}

/// The eye on the designer's picture hides the Timeline's picture behind the title.
#[test]
fn the_eye_hides_the_timeline_picture_behind_the_title() {
    let mut d = Driver::demo();
    two_objects(&mut d);
    assert!(d.label_of("titler.backdrop").is_some(), "the eye is on the picture");
    assert!(!d.harness.state().rek.titler.backdrop_hidden, "the Timeline's picture is behind the title to begin with");
    d.call("ui.click", json!({"id": "titler.backdrop"}));
    d.frames(8);
    assert!(d.harness.state().rek.titler.backdrop_hidden, "the eye is shut");
    // the title is still there to edit, on its own
    assert!(d.label_of("program.layer.900012.0").is_some() || !d.elements("program.layer.").is_empty());
    d.call("ui.click", json!({"id": "titler.backdrop"}));
    d.frames(4);
    assert!(!d.harness.state().rek.titler.backdrop_hidden);
}

/// A double-click on a title in the Project panel opens the designer on it: on its clip on the Timeline, or on one placed at
/// the playhead when there is none.
#[test]
fn double_clicking_a_title_in_the_bin_opens_the_designer_on_it() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "In the bin", "seconds": 3}))["clip"].as_u64().unwrap();
    let item = d.exec("graphics.upgradeToSourceGraphic", json!({"clip": clip}))["item"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": []}));
    d.frames(6);
    assert!(d.label_of("titler.save").is_none(), "the designer starts closed");
    assert!(d.label_of(&format!("project.item.{item}")).is_some(), "the title is in the Project panel");
    d.call("ui.click", json!({"id": format!("project.item.{item}"), "count": 2}));
    d.frames(8);
    assert!(d.label_of("titler.save").is_some(), "the designer opened: {:?}", d.elements("titler."));
    assert_eq!(d.label_of("titler.text").as_deref(), Some("In the bin"));
    assert_eq!(d.call("ui.inspect", json!({}))["selection"], json!([clip]), "on the title's clip");

    // with no clip of it in the sequence, one is placed at the playhead
    d.harness.state_mut().rek.titler.open = false;
    d.exec("timeline.delete", json!({"clip": clip}));
    d.frames(6);
    let clips_of = |d: &mut Driver| {
        let q = d.harness.state().session.active_sequence().unwrap().clone();
        q.video_tracks.iter().flat_map(|t| t.items.iter()).filter(|c| c.item.0 == item).count()
    };
    assert_eq!(clips_of(&mut d), 0);
    d.call("ui.click", json!({"id": format!("project.item.{item}"), "count": 2}));
    d.frames(8);
    assert_eq!(clips_of(&mut d), 1, "a clip of the title was placed to edit it");
    assert!(d.label_of("titler.save").is_some());
}
