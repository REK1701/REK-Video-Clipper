//! Headless UI test of the Legacy Title Designer: a new title shows its text in the Text field, an existing title picked on
//! the Timeline shows its text too, and double-clicking a title on the Timeline opens the designer on it.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_time::Tick;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn demo() -> Self {
        Self::build(None)
    }

    /// The demo project with a data folder of its own, where the user's templates (title styles) are kept.
    fn with_data_dir(dir: &std::path::Path) -> Self {
        Self::build(Some(dir.join("prefs.json")))
    }

    fn build(prefs_path: Option<std::path::PathBuf>) -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        session.prefs_path = prefs_path;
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

/// Open the designer on a title clip of the Timeline, as a double-click on it does (the menu command makes a new title in a
/// private copy of the project instead).
fn open_on(d: &mut Driver, clip: u64) {
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.harness.state_mut().rek.titler.open = true;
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

/// Ctrl+Z and Ctrl+Shift+Z work in the designer on a new title (made in a private copy), and never undo past the title as it opened.
#[test]
fn undo_and_redo_work_in_the_designer_on_a_new_title() {
    let mut d = Driver::demo();
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.frames(6);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("New text"));
    d.call("ui.key", json!({"key": "Ctrl+Z"}));
    d.frames(6);
    // (the added text is gone, so nothing is picked and there is no Text field)
    assert_eq!(d.label_of("titler.text"), None, "undo took the added text away");
    assert!(d.label_of("titler.picture").is_some(), "the designer is still open on its title");
    d.call("ui.key", json!({"key": "Ctrl+Z"}));
    d.frames(6);
    assert!(d.label_of("titler.picture").is_some(), "a second undo does not remove the title itself (nothing to undo)");
    d.call("ui.key", json!({"key": "Ctrl+Shift+Z"}));
    d.frames(6);
    assert!(d.label_of("titler.picture").is_some(), "redo leaves the designer working");
}

/// On a title of the Timeline the keys undo the project's own steps.
#[test]
fn undo_works_in_the_designer_on_a_timeline_title() {
    let mut d = Driver::demo();
    let clip = two_objects(&mut d);
    let count = |d: &mut Driver| d.exec("graphics.list", json!({"clip": clip}))["layers"].as_array().unwrap().len();
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": [0]}));
    d.frames(3);
    d.call("ui.key", json!({"key": "Ctrl+D"}));
    d.frames(3);
    assert_eq!(count(&mut d), 3);
    d.call("ui.key", json!({"key": "Ctrl+Z"}));
    d.frames(3);
    assert_eq!(count(&mut d), 2, "Ctrl+Z undoes the duplicate");
    d.call("ui.key", json!({"key": "Ctrl+Y"}));
    d.frames(3);
    assert_eq!(count(&mut d), 3, "Ctrl+Y redoes it");
}

#[test]
fn a_title_picked_on_the_timeline_shows_its_text_when_the_designer_opens() {
    let mut d = Driver::demo();
    d.exec("graphics.newText", json!({"text": "Hello there", "seconds": 4}));
    d.frames(3);
    // pick something else, then the title again, as a click on the Timeline does
    let clip = d.exec("graphics.newText", json!({"text": "Second", "seconds": 4}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Second"), "{:?}", d.elements("titler."));
}

#[test]
fn a_title_opened_with_nothing_picked_in_it_starts_on_its_text() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Fresh from the file", "seconds": 4}))["clip"].as_u64().unwrap();
    // as after opening a saved project: the title is picked, no object in it is
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": []}));
    open_on(&mut d, clip);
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
    open_on(&mut d, clip);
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
    open_on(&mut d, clip);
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
/// added to it) for the title as a whole. Its text and shape elements are in a Title Elements bracket that is closed until it is
/// opened.
#[test]
fn effect_controls_keeps_a_titles_elements_in_a_closed_bracket() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Not here", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("graphics.newShape", json!({"clip": clip, "shape": "rectangle"}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.frames(6);
    d.call("ui.click", json!({"id": "panel.tab.EffectControls"}));
    d.frames(6);
    let ids: Vec<String> = d.elements("effectControls.").into_iter().map(|(i, _)| i).collect();
    for standard in ["effectControls.effect.motion", "effectControls.effect.opacity", "effectControls.titleElements"] {
        assert!(ids.iter().any(|i| i == standard), "{standard} is listed: {ids:?}");
    }
    assert_eq!(d.label_of("effectControls.titleElements").as_deref(), Some("Title Elements"));
    assert!(ids.iter().all(|i| !i.starts_with("effectControls.element.")), "the bracket is closed: {ids:?}");
    assert!(ids.iter().all(|i| !i.contains("graphic_")), "no effect of the title's layers is listed as one: {ids:?}");
}

/// The layers of the clip, as indices into its effects, back to front.
fn layer_indices(d: &mut Driver, clip: u64) -> Vec<usize> {
    let it = d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.clone();
    filmcraft_project::graphic::layer_indices(&it.effects)
}

/// Opening the bracket lists the elements (the front one first), each closed; opening one gives it Position, Scale, Rotation and
/// Opacity with a stopwatch each, which animates that element and nothing else.
#[test]
fn the_title_elements_bracket_animates_one_element_at_a_time() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Back", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("graphics.newText", json!({"clip": clip, "text": "Front"}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.click", json!({"id": "panel.tab.EffectControls"}));
    d.frames(6);
    let layers = layer_indices(&mut d, clip);
    assert_eq!(layers.len(), 2);
    d.call("ui.click", json!({"id": "effectControls.titleElements"}));
    d.frames(4);
    assert_eq!(d.label_of("effectControls.titleElements").as_deref(), Some("Title Elements"));
    let (back, front) = (layers[0], layers[1]);
    assert_eq!(d.label_of(&format!("effectControls.element.{front}")).as_deref(), Some("Front"));
    assert_eq!(d.label_of(&format!("effectControls.element.{back}")).as_deref(), Some("Back"));
    let ids: Vec<String> = d.elements("effectControls.element.").into_iter().map(|(i, _)| i).collect();
    assert!(ids.iter().all(|i| !i.ends_with(".stopwatch")), "each element is closed: {ids:?}");

    // open the front element: its four controls
    d.call("ui.click", json!({"id": format!("effectControls.element.{front}")}));
    d.frames(4);
    for p in ["position", "scale", "rotation", "opacity"] {
        let id = format!("effectControls.element.{front}.{p}.stopwatch");
        assert!(d.label_of(&id).is_some(), "{id}: {:?}", d.elements("effectControls.element."));
    }
    assert!(d.label_of(&format!("effectControls.element.{back}.opacity.stopwatch")).is_none(), "the other element is still closed");

    // animate its opacity: a keyframe at the playhead, on that element only
    d.call("ui.click", json!({"id": format!("effectControls.element.{front}.opacity.stopwatch")}));
    d.frames(4);
    let animated = |d: &mut Driver, e: usize| {
        let it = d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.clone();
        it.effects[e].params.get("opacity").is_some_and(|p| p.is_animated())
    };
    assert!(animated(&mut d, front), "the front element's opacity is animated");
    assert!(!animated(&mut d, back), "the back element's is not");
    let nav: Vec<String> = d.elements(&format!("effectControls.element.{front}.opacity.")).into_iter().map(|(i, _)| i).collect();
    assert!(nav.iter().any(|i| !i.ends_with(".stopwatch") && !i.ends_with(".reset")), "an animated element has its keyframe arrows: {nav:?}");
}

/// A title has no animation until one is given: a new card, made by hand or by Generate Title Cards, starts still, and shows its
/// elements in the bracket like any title.
#[test]
fn a_card_starts_still_and_lists_its_elements() {
    let mut d = Driver::demo();
    let start = Tick::from_seconds_f64(700.0).0;
    let r = d.exec(
        "graphics.cards.place",
        json!({"cards": [{"template": "builtin:card-stat", "values": {"number": "$66 MILLION", "label": "WORLD BANK LOAN"}, "start": start, "duration": Tick::from_seconds_f64(4.0).0}]}),
    );
    let clip = r["placed"][0]["clip"].as_u64().unwrap();
    let layers = layer_indices(&mut d, clip);
    assert_eq!(layers.len(), 6, "backdrop, two glows, number, label, source");
    let it = d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.clone();
    assert!(it.effects.iter().all(|e| e.params.values().all(|p| !p.is_animated())), "nothing animates by itself");
    d.exec("playhead.set", json!({"time": start}));
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.click", json!({"id": "panel.tab.EffectControls"}));
    d.frames(6);
    d.call("ui.click", json!({"id": "effectControls.titleElements"}));
    d.frames(4);
    let listed: Vec<(String, String)> = d.elements("effectControls.element.").into_iter().filter(|(i, _)| i.matches('.').count() == 2).collect();
    let names: Vec<&str> = listed.iter().map(|(_, l)| l.as_str()).collect();
    assert!(names.contains(&"Background") && names.contains(&"Label") && names.contains(&"Source"), "{names:?}");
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
    open_on(d, clip);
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

/// What the open Timeline and the project hold, to see that the designer left them alone.
fn timeline_and_project(d: &mut Driver) -> (usize, usize, u64, Vec<filmcraft_project::ClipId>) {
    let s = &d.harness.state().session;
    let q = s.active_sequence().unwrap();
    (q.video_tracks.iter().map(|t| t.items.len()).sum(), s.project.items.len(), s.revision, s.state.selection.clone())
}

/// The Legacy Title Designer makes its title in a private copy of the project: choosing it puts nothing on the open sequence,
/// adds nothing to the project and changes nothing the editor can undo.
#[test]
fn the_menu_opens_a_new_title_without_touching_the_open_sequence() {
    let mut d = Driver::demo();
    let before = timeline_and_project(&mut d);
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(10);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Your Title"), "a new title is open: {:?}", d.elements("titler."));
    assert_eq!(timeline_and_project(&mut d), before, "no clip, no item, no edit, no selection on the real project");
    // working in the designer leaves it that way too
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.call("ui.click", json!({"id": "titler.template.Lower third"}));
    d.frames(8);
    assert_eq!(timeline_and_project(&mut d), before, "editing in the designer does not touch the real project");
}

/// Save to project puts the title in the Project panel (and only there); saving again writes later changes back to it.
#[test]
fn save_to_project_puts_the_title_in_the_bin_and_not_on_the_timeline() {
    let mut d = Driver::demo();
    let (clips, items, _, selection) = timeline_and_project(&mut d);
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(10);
    assert_eq!(d.label_of("titler.save").as_deref(), Some("Save to project"));
    d.call("ui.click", json!({"id": "titler.save"}));
    d.frames(6);
    let (clips_after, items_after, _, selection_after) = timeline_and_project(&mut d);
    assert_eq!(clips_after, clips, "no clip was placed");
    assert_eq!(selection_after, selection);
    assert_eq!(items_after, items + 1, "one title in the Project panel");
    let titles: Vec<_> = d.harness.state().session.project.source_graphics.keys().copied().collect();
    assert_eq!(titles.len(), 1);
    assert_eq!(d.harness.state().session.project.source_graphics[&titles[0]].layers.len(), 1);
    assert_eq!(d.label_of("titler.save").as_deref(), Some("Save changes"), "the designer now edits the saved title");

    // another object, saved: the same title in the Project panel has it, and still no clip
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.frames(4);
    assert_eq!(d.harness.state().session.project.source_graphics[&titles[0]].layers.len(), 1, "not saved until it is asked for");
    d.call("ui.click", json!({"id": "titler.save"}));
    d.frames(6);
    assert_eq!(d.harness.state().session.project.source_graphics[&titles[0]].layers.len(), 2);
    assert_eq!(d.harness.state().session.project.items.len(), items_after, "the same item, not a second one");
    assert_eq!(timeline_and_project(&mut d).0, clips);
}

/// Closing the designer on a new title that was changed and not saved asks first; Discard drops it.
#[test]
fn an_unsaved_new_title_asks_before_it_is_given_up() {
    let mut d = Driver::demo();
    let before = timeline_and_project(&mut d);
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(8);
    // nothing changed yet: opening another title just replaces it
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.frames(4);
    // asking for the designer again is a way to ask for it to close on this title
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    assert!(d.label_of("titler.discard").is_some(), "asked: {:?}", d.elements("titler."));
    d.call("ui.click", json!({"id": "titler.keepEditing"}));
    d.frames(4);
    assert!(d.label_of("titler.discard").is_none());
    assert!(d.label_of("titler.save").is_some(), "still open");
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(6);
    d.call("ui.click", json!({"id": "titler.discard"}));
    d.frames(8);
    assert!(d.label_of("titler.save").is_none(), "closed");
    assert_eq!(timeline_and_project(&mut d), before, "nothing was kept");
}

/// A double-click on a title in the Project panel opens the designer on it alone: nothing is placed on the open sequence, what is
/// changed goes back to the title, and the clips of it on a Timeline follow.
#[test]
fn double_clicking_a_title_in_the_bin_opens_only_the_designer() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "In the bin", "seconds": 3}))["clip"].as_u64().unwrap();
    let item = d.exec("graphics.upgradeToSourceGraphic", json!({"clip": clip}))["item"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": []}));
    d.frames(6);
    assert!(d.label_of("titler.save").is_none(), "the designer starts closed");
    assert!(d.label_of(&format!("project.item.{item}")).is_some(), "the title is in the Project panel");
    let before = timeline_and_project(&mut d);
    d.call("ui.click", json!({"id": format!("project.item.{item}"), "count": 2}));
    d.frames(10);
    assert!(d.label_of("titler.save").is_some(), "the designer opened: {:?}", d.elements("titler."));
    assert_eq!(d.label_of("titler.text").as_deref(), Some("In the bin"));
    assert_eq!(d.label_of("titler.save").as_deref(), Some("Save changes"), "it is the saved title");
    assert_eq!(timeline_and_project(&mut d), before, "nothing was placed, picked or edited on the open sequence");

    // a change made in the designer goes back to the title when it closes, and the clip of it on the Timeline follows
    d.call("ui.click", json!({"id": "titler.addText"}));
    d.frames(4);
    assert_eq!(d.harness.state().session.project.source_graphics[&filmcraft_project::ItemId(item)].layers.len(), 1, "not before");
    d.harness.state_mut().rek.titler.open = false;
    d.frames(6);
    let s = &d.harness.state().session;
    assert_eq!(s.project.source_graphics[&filmcraft_project::ItemId(item)].layers.len(), 2, "the title has the new object");
    let layers =
        s.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.effects.iter().filter(|e| e.effect.starts_with("graphic_")).count();
    assert_eq!(layers, 2, "and so does its clip on the Timeline");

    // with no clip of it in the sequence, none is placed
    d.exec("timeline.delete", json!({"clip": clip}));
    d.frames(6);
    let clips = timeline_and_project(&mut d).0;
    d.call("ui.click", json!({"id": format!("project.item.{item}"), "count": 2}));
    d.frames(8);
    assert!(d.label_of("titler.save").is_some());
    assert_eq!(timeline_and_project(&mut d).0, clips, "no clip of the title was placed to edit it");
}

/// A folder of its own for a test's data (its templates), empty.
fn fresh_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rek-titler-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn style_files(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir.join("Graphics Templates")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

/// Save as style puts the whole title in the Title styles row as a picture; clicking the picture starts a new title like it; a
/// right-click deletes it. None of this touches the open sequence.
#[test]
fn a_title_is_saved_as_a_style_and_starts_new_titles() {
    let dir = fresh_dir("styles");
    let mut d = Driver::with_data_dir(&dir);
    let before = timeline_and_project(&mut d);
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(8);
    assert!(d.label_of("titler.saveStyle").is_some(), "{:?}", d.elements("titler."));
    assert!(d.elements("titler.savedStyle.").is_empty(), "no saved style yet");

    d.call("ui.click", json!({"id": "titler.saveStyle"}));
    d.frames(8);
    let files = style_files(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].ends_with(".fcgt"), "{files:?}");
    let saved: Vec<(String, String)> = d.elements("titler.savedStyle.").into_iter().filter(|(i, _)| i != "titler.savedStyle.delete").collect();
    assert_eq!(saved.len(), 1, "the saved title is in the row: {:?}", d.elements("titler."));
    let tile = saved[0].0.clone();
    assert_eq!(timeline_and_project(&mut d), before, "saving a style leaves the open sequence alone");

    // another title takes its place; the style brings the first one back as a new title
    d.call("ui.click", json!({"id": "titler.template.Lower third"}));
    d.frames(8);
    assert_ne!(d.label_of("titler.text").as_deref(), Some("Your Title"));
    d.call("ui.click", json!({"id": tile}));
    d.frames(10);
    assert_eq!(d.label_of("titler.text").as_deref(), Some("Your Title"), "{:?}", d.elements("titler."));
    assert_eq!(timeline_and_project(&mut d), before);

    // a right-click deletes the style
    d.call("ui.click", json!({"id": tile, "button": "right"}));
    d.frames(4);
    d.call("ui.click", json!({"id": "titler.savedStyle.delete"}));
    d.frames(8);
    assert!(style_files(&dir).is_empty(), "the file is gone");
    assert!(d.elements("titler.savedStyle.").into_iter().all(|(i, _)| i == "titler.savedStyle.delete"), "and the picture");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A title style is only of the Title styles category: another template the user saved does not crowd the row.
#[test]
fn only_title_styles_are_in_the_row() {
    let dir = fresh_dir("category");
    let mut d = Driver::with_data_dir(&dir);
    let clip = d.exec("graphics.newText", json!({"text": "Not a style", "seconds": 3}))["clip"].as_u64().unwrap();
    d.exec("graphics.template.export", json!({"clip": clip, "name": "Elsewhere", "category": "My Templates"}));
    assert_eq!(style_files(&dir).len(), 1);
    d.call("ui.menu.invoke", json!({"command": "rek.titler.dialog", "params": {}}));
    d.frames(8);
    assert!(d.elements("titler.savedStyle.").is_empty(), "{:?}", d.elements("titler.savedStyle."));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A title that runs past the frame (a roll, a long list) can be scrolled with the wheel over the picture, so all of it can be
/// reached and lined up; it stops at the ends of the title.
#[test]
fn the_wheel_scrolls_the_designers_picture_over_a_tall_title() {
    let mut d = Driver::demo();
    let clip =
        d.exec("graphics.newText", json!({"text": "Far below the frame", "seconds": 4, "position": [960.0, 5000.0], "size": 100.0}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    assert_eq!(d.harness.state().rek.titler.view_y, 0.0, "starts at the top");
    let pic = d.call("ui.elements", json!({"prefix": "titler.picture"}));
    let r: Vec<f64> = pic.as_array().unwrap()[0]["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    d.call("ui.scroll", json!({"x": x, "y": y, "dx": 0.0, "dy": -300.0}));
    d.frames(4);
    let first = d.harness.state().rek.titler.view_y;
    assert!(first > 0.0, "the wheel scrolled the picture down: {first}");
    // far past the end: stops where the title ends, not beyond
    for _ in 0..20 {
        d.call("ui.scroll", json!({"x": x, "y": y, "dx": 0.0, "dy": -2000.0}));
        d.frames(2);
    }
    let end = d.harness.state().rek.titler.view_y;
    assert!(end > first && end < 6000.0, "clamped at the end of the title: {end}");
    // and back to the top
    for _ in 0..20 {
        d.call("ui.scroll", json!({"x": x, "y": y, "dx": 0.0, "dy": 3000.0}));
        d.frames(2);
    }
    assert!(d.harness.state().rek.titler.view_y <= 0.0);
}

/// Once the picture is scrolled to the lower part of a tall title, a click on its text still picks it (the overlay's click area
/// is the picture on screen, not the scrolled one).
#[test]
fn a_click_on_scrolled_text_still_picks_it() {
    let mut d = Driver::demo();
    let clip =
        d.exec("graphics.newText", json!({"text": "Far below the frame", "seconds": 4, "position": [400.0, 3000.0], "size": 120.0}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    let pic = d.call("ui.elements", json!({"prefix": "titler.picture"}));
    let r: Vec<f64> = pic.as_array().unwrap()[0]["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    for _ in 0..30 {
        d.call("ui.scroll", json!({"x": cx, "y": cy, "dx": 0.0, "dy": -2000.0}));
        d.frames(2);
    }
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": []}));
    d.frames(3);
    assert!(d.harness.state().session.state.graphic_layers.is_empty(), "nothing is picked before the click");
    // where the text sits on screen now: its position (400, 3000) in frame pixels, minus the scroll, scaled to the picture
    let frame_w = d.exec("sequence.inspect", json!({}))["width"].as_f64().unwrap_or(1920.0);
    let scale = r[2] / frame_w;
    let view = f64::from(d.harness.state().rek.titler.view_y);
    let (x, y) = (r[0] + (400.0 + 150.0) * scale, r[1] + (3000.0 - 40.0 - view) * scale);
    assert!(y > r[1] && y < r[1] + r[3], "the text is on screen after scrolling: {y} in {}..{}", r[1], r[1] + r[3]);
    d.call("ui.click", json!({"x": x, "y": y}));
    d.frames(4);
    assert!(!d.harness.state().session.state.graphic_layers.is_empty(), "the click picked the text");
}

/// Scroll the properties down until `id` is in view.
fn scroll_to(d: &mut Driver, id: &str) {
    for _ in 0..30 {
        if d.label_of(id).is_some() {
            return;
        }
        let Some((at, _)) = d.elements("titler.3d.").last().cloned() else { return };
        d.call("ui.scroll", json!({"id": at, "dy": -150.0}));
        d.frames(2);
    }
}

/// A 3D template tile on a flat title makes it 3D with the template's look and move, and plays it.
#[test]
fn a_3d_template_tile_makes_the_title_and_plays_it() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Gold", "seconds": 4}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    d.call("ui.click", json!({"id": "titler.tab.3d"}));
    d.frames(3);
    assert_eq!(d.label_of("titler.3d.template.goldDrop").as_deref(), Some("Gold Drop"), "templates show while 3D is off");
    d.call("ui.click", json!({"id": "titler.3d.template.goldDrop"}));
    d.frames(30);
    let effects = d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.effects.clone();
    let text = effects.iter().find(|e| e.effect == filmcraft_project::graphic::TEXT_LAYER).unwrap();
    assert_eq!(text.params.get("three_d").map(|p| p.value.clone()), Some(filmcraft_project::ParamValue::Bool(true)));
    assert_eq!(text.params.get("d3_metal").map(|p| p.value.clone()), Some(filmcraft_project::ParamValue::Float(100.0)));
    assert!(text.params.get("d3_progress").is_some_and(|p| p.keyframes.len() == 2));
    assert_eq!(d.label_of("titler.time.play").as_deref(), Some("Stop"), "it plays at once");
    // looks and lighting are there once it is 3D, below the templates
    scroll_to(&mut d, "titler.3d.look.chrome");
    assert!(d.label_of("titler.3d.look.chrome").is_some(), "{:?}", d.elements("titler.3d."));
    scroll_to(&mut d, "titler.3d.lighting.rim");
    assert!(d.label_of("titler.3d.lighting.rim").is_some(), "{:?}", d.elements("titler.3d."));
}

/// 3D text: switched on in the 3D tab, a ready-made move put on in the Animate tab plays, and the time bar and the keyframe
/// buttons work on it.
#[test]
fn a_3d_title_is_animated_and_played_in_the_designer() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Move me", "seconds": 4}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    assert!(d.label_of("titler.time.play").is_none(), "a flat title has no time bar");
    d.call("ui.click", json!({"id": "titler.tab.3d"}));
    d.frames(3);
    assert_eq!(d.label_of("titler.3d.on").as_deref(), Some("Make This Text 3D"), "the switch is a button that says what it does");
    d.call("ui.click", json!({"id": "titler.3d.on"}));
    d.frames(3);
    assert!(d.label_of("titler.time.play").is_some(), "{:?}", d.elements("titler."));
    assert_eq!(d.label_of("titler.3d.on").as_deref(), Some("Turn Off 3D"));
    d.call("ui.click", json!({"id": "titler.tab.animate"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "titler.anim.move.flyIn"}));
    d.frames(30);
    assert!(
        d.harness
            .state()
            .session
            .active_sequence()
            .unwrap()
            .find_item(filmcraft_project::ClipId(clip))
            .unwrap()
            .1
            .effects
            .iter()
            .any(|e| { e.params.get("d3_progress").is_some_and(|p| p.keyframes.len() == 2) })
    );
    assert_eq!(d.label_of("titler.time.play").as_deref(), Some("Stop"), "it plays at once");
    d.call("ui.click", json!({"id": "titler.time.play"}));
    d.frames(3);
    assert_eq!(d.label_of("titler.time.play").as_deref(), Some("Play"));
    let start = d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.start;
    let into = |d: &Driver| (d.harness.state().session.playhead() - start).seconds();
    // to the keyframes before and after
    d.call("ui.click", json!({"id": "titler.time.bar", "fx": 0.9}));
    d.frames(3);
    assert!(into(&d) > 3.0, "{}", into(&d));
    d.call("ui.click", json!({"id": "titler.time.prev"}));
    d.frames(3);
    assert!((into(&d) - 1.5).abs() < 0.05, "{}", into(&d));
    d.call("ui.click", json!({"id": "titler.time.prev"}));
    d.frames(3);
    assert!(into(&d).abs() < 0.05, "{}", into(&d));
    // a keyframe by hand
    d.call("ui.click", json!({"id": "titler.key.stagger"}));
    d.frames(3);
    let q = d.harness.state().session.active_sequence().unwrap();
    let effects = &q.find_item(filmcraft_project::ClipId(clip)).unwrap().1.effects;
    assert!(effects.iter().any(|e| e.params.get("d3_stagger").is_some_and(|p| p.keyframes.len() == 1)));
}

/// The 3D settings of a title element are in Effect Controls too, in two groups, with stopwatches like any other property.
#[test]
fn effect_controls_lists_the_3d_settings_of_a_title_element() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Deep", "seconds": 4}))["clip"].as_u64().unwrap();
    d.exec("timeline.select", json!({"clips": [clip]}));
    d.call("ui.click", json!({"id": "panel.tab.EffectControls"}));
    d.frames(4);
    // (the rows of a title element are below the panel's edge: wheel each into view before clicking it)
    let click = |d: &mut Driver, id: String| {
        for _ in 0..40 {
            let el = d.call("ui.elements", json!({"prefix": "effectControls."}));
            let find = |want: &str| el.as_array().unwrap().iter().find(|e| e["id"] == json!(want)).map(|e| e["rect"].clone());
            let lane = find("effectControls.lane").expect("Effect Controls is showing");
            let n = |r: &Value, i: usize| r[i].as_f64().unwrap();
            let bottom = n(&lane, 1) + n(&lane, 3);
            if let Some(r) = find(&id)
                && n(&r, 1) + n(&r, 3) < bottom
            {
                d.call("ui.click", json!({"id": id}));
                d.frames(3);
                return;
            }
            d.call("ui.scroll", json!({"x": 150.0, "y": bottom - 100.0, "dy": -80.0}));
            d.frames(8);
        }
        panic!("`{id}` never came into view: {:?}", d.elements("effectControls."));
    };
    click(&mut d, "effectControls.titleElements".into());
    let effects = |d: &Driver| d.harness.state().session.active_sequence().unwrap().find_item(filmcraft_project::ClipId(clip)).unwrap().1.effects.clone();
    let idx = filmcraft_project::graphic::layer_indices(&effects(&d))[0];
    click(&mut d, format!("effectControls.element.{idx}"));
    let group = format!("effectControls.element.{idx}.group.3dText");
    assert!(d.label_of(&group).is_none(), "a flat title shows only the switch");
    d.exec("graphics.set", json!({"clip": clip, "layer": 0, "props": {"three_d": true}}));
    d.frames(3);
    click(&mut d, group);
    click(&mut d, format!("effectControls.element.{idx}.d3_depth.stopwatch"));
    assert!(effects(&d)[idx].params.get("d3_depth").is_some_and(|p| p.keyframes.len() == 1), "{:?}", d.elements("effectControls.element"));
}

/// The 3D tab before and after 3D is turned on, rendered to `<target tmp>/ui-screenshots` for a look (needs a GPU):
/// `cargo test -p filmcraft-ui-egui --test it titler_ui::the_3d_switch_screenshots -- --ignored`.
#[test]
#[ignore]
fn the_3d_switch_screenshots() {
    let mut d = Driver::demo();
    let clip = d.exec("graphics.newText", json!({"text": "Test Me Now", "seconds": 4}))["clip"].as_u64().unwrap();
    open_on(&mut d, clip);
    d.frames(6);
    d.call("ui.click", json!({"id": "titler.tab.3d"}));
    d.frames(6);
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ui-screenshots");
    std::fs::create_dir_all(&dir).unwrap();
    let save = |d: &mut Driver, name: &str| {
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            d.frames(1);
        }
        let img = d.harness.render().expect("render");
        let png = filmcraft_ui_egui::control::encode_png(img.as_raw(), img.width(), img.height()).expect("png");
        std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
    };
    save(&mut d, "titler-3d-off");
    d.call("ui.click", json!({"id": "titler.3d.on"}));
    save(&mut d, "titler-3d-on");
    d.call("ui.click", json!({"id": "titler.3d.template.rustRise"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "titler.time.play"}));
    d.frames(3);
    d.call("ui.click", json!({"id": "titler.time.bar", "fx": 0.5}));
    save(&mut d, "titler-3d-rust");
    scroll_to(&mut d, "titler.3d.look.chrome");
    d.call("ui.click", json!({"id": "titler.3d.look.chrome"}));
    save(&mut d, "titler-3d-chrome");
    scroll_to(&mut d, "titler.3d.look.amber");
    d.call("ui.click", json!({"id": "titler.3d.look.amber"}));
    save(&mut d, "titler-3d-amber");
    // the tabs stay in view however far down the 3D tab is scrolled
    d.call("ui.click", json!({"id": "titler.tab.animate"}));
    save(&mut d, "titler-3d-moves");
    eprintln!("screenshots: {}", dir.display());
}
