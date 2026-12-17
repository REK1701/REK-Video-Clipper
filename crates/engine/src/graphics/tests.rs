use serde_json::json;

use crate::Session;
use filmcraft_project::graphic::{LayerContent, eval_layer, layer_indices};
use filmcraft_project::{ClipId, ItemKind};
use filmcraft_time::Tick;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn layers(s: &Session, clip: ClipId) -> Vec<filmcraft_project::graphic::LayerSpec> {
    let q = s.active_sequence().unwrap();
    let (_, it) = q.find_item(clip).unwrap();
    layer_indices(&it.effects).into_iter().filter_map(|i| eval_layer(&it.effects[i], Tick::ZERO, (q.settings.width, q.settings.height))).collect()
}

fn text_of(l: &filmcraft_project::graphic::LayerSpec) -> String {
    match &l.content {
        LayerContent::Text(t) => t.text.clone(),
        _ => panic!("not text"),
    }
}

#[test]
fn graphic_duration_does_not_set_its_timeline_position() {
    for command in ["graphics.newText", "graphics.newShape"] {
        for playhead_frame in [0, 72] {
            for seconds in [1, 2] {
                let mut s = Session::default();
                s.execute("file.newSequence", json!({"name": "Placement", "fps": 24, "width": 128, "height": 128, "video": 1, "audio": 1})).unwrap();
                s.execute("playhead.set", json!({"frame": playhead_frame})).unwrap();
                let start = s.playhead();
                let r = s.execute(command, json!({"seconds": seconds})).unwrap();
                let clip = ClipId(r["clip"].as_u64().unwrap());
                let q = s.active_sequence().unwrap();
                let (_, it) = q.find_item(clip).unwrap();
                assert_eq!(it.start, start, "{command}, duration {seconds}, playhead {playhead_frame}");
                assert_eq!(it.duration, Tick::from_seconds_f64(f64::from(seconds)));
                s.execute("edit.undo", json!({})).unwrap();
                assert!(s.active_sequence().unwrap().find_item(clip).is_none());
                s.execute("edit.redo", json!({})).unwrap();
                assert_eq!(s.active_sequence().unwrap().find_item(clip).unwrap().1.start, start);
            }
        }
    }
}

#[test]
fn graphic_duration_keeps_explicit_time_frame_and_timecode_placement() {
    for command in ["graphics.newText", "graphics.newShape"] {
        for mut params in [json!({"time": 0}), json!({"frame": 0}), json!({"timecode": "00:00:00:00"})] {
            let mut s = Session::default();
            s.execute("file.newSequence", json!({"name": "Placement", "fps": 24, "width": 128, "height": 128, "video": 1, "audio": 1})).unwrap();
            s.execute("playhead.set", json!({"frame": 72})).unwrap();
            params["seconds"] = json!(2);
            let r = s.execute(command, params).unwrap();
            let clip = ClipId(r["clip"].as_u64().unwrap());
            let (_, it) = s.active_sequence().unwrap().find_item(clip).unwrap();
            assert_eq!(it.start, Tick::ZERO, "{command}");
            assert_eq!(it.duration, Tick::from_seconds_f64(2.0));
        }
    }
}

/// A new graphic goes on the track and at the time it is given, for a shape as for text; a track
/// that is not free there is an error named after the command that asked.
#[test]
fn graphic_placement_takes_a_track_and_a_time() {
    let commands =
        [("graphics.newText", json!({})), ("graphics.newShape", json!({})), ("graphics.newRectangle", json!({})), ("graphics.newPolygon", json!({"sides": 5}))];
    for (command, mut params) in commands {
        let mut s = Session::default();
        s.execute("file.newSequence", json!({"name": "Placement", "fps": 24, "width": 128, "height": 128, "video": 3, "audio": 1})).unwrap();
        s.execute("playhead.set", json!({"frame": 72})).unwrap();
        params["track"] = json!(2);
        params["frame"] = json!(24);
        params["seconds"] = json!(1);
        let r = s.execute(command, params.clone()).unwrap();
        let clip = ClipId(r["clip"].as_u64().unwrap());
        let q = s.active_sequence().unwrap();
        let (track, it) = q.find_item(clip).unwrap();
        assert_eq!(track, q.video_tracks[2].id, "{command}");
        assert_eq!((it.start, it.duration), (Tick::from_seconds_f64(1.0), Tick::from_seconds_f64(1.0)), "{command}");
        // the same place again is taken
        let e = s.execute(command, params).unwrap_err().to_string();
        assert!(e.contains("V3 is not free here"), "{command}: {e}");
        let named = if command == "graphics.newText" { "graphics.newText" } else { "graphics.newShape" };
        assert!(e.contains(named), "{command}: {e}");
        assert_eq!(s.active_sequence().unwrap().video_tracks[2].items.len(), 1, "{command}");
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active_sequence().unwrap().find_item(clip).is_none(), "{command}");
    }
}

/// Every graphic layer gets a stable uid when it is created, both in a new clip and when added to
/// an existing one. Two byte-identical layers with different text must not share an identity.
#[test]
fn new_graphic_layers_get_unique_stable_uids() {
    let mut s = demo();
    let clip = ClipId(s.execute("graphics.newText", json!({"text": "one", "position": [960, 540], "size": 100})).unwrap()["clip"].as_u64().unwrap());
    s.execute("graphics.newText", json!({"text": "two", "position": [960, 540], "size": 100, "clip": clip.0})).unwrap();
    s.execute("graphics.newShape", json!({"shape": "rectangle", "clip": clip.0})).unwrap();
    let uids = |s: &mut Session| -> Vec<u64> {
        s.execute("graphics.list", json!({"clip": clip.0})).unwrap()["layers"].as_array().unwrap().iter().map(|l| l["uid"].as_u64().unwrap()).collect()
    };
    let first = uids(&mut s);
    assert_eq!(first.len(), 3);
    assert!(first.iter().all(|uid| *uid != 0), "every created layer is assigned a uid: {first:?}");
    assert_eq!(first.iter().copied().collect::<std::collections::BTreeSet<_>>().len(), 3, "uids are unique: {first:?}");
    // A real reorder keeps the same per-layer identity, and undo/redo restores it unchanged.
    s.execute("graphics.arrangeLayer", json!({"clip": clip.0, "layer": 0, "to": "front"})).unwrap();
    let reordered = uids(&mut s);
    assert_eq!(reordered, vec![first[1], first[2], first[0]]);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(uids(&mut s), first, "undo restores the same identities, not fresh ones");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(uids(&mut s), reordered);
}

#[test]
fn new_text_makes_a_graphic_clip_above_the_footage() {
    let mut s = demo();
    let t = s.playhead();
    let r = s.execute("graphics.newText", json!({"text": "Hello", "position": [200, 300]})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    let q = s.active_sequence().unwrap();
    let (tid, it) = q.find_item(clip).unwrap();
    let track_index = q.video_tracks.iter().position(|tr| tr.id == tid).unwrap();
    let below_busy = q.video_tracks[..track_index].iter().any(|tr| tr.item_at(t).is_some());
    assert!(below_busy || track_index == 0, "placed above the clip under the playhead");
    assert_eq!(it.name, "Hello");
    assert!(matches!(s.project.item(it.item).unwrap().kind, ItemKind::Graphic { .. }));
    assert_eq!(it.duration, q.settings.frame_rate.snap_nearest(Tick::from_seconds_f64(5.0)));
    assert!(!it.has_standard_effects(), "layers are not fx");
    assert_eq!(s.state.selection, vec![clip]);
    let ls = layers(&s, clip);
    assert_eq!(ls.len(), 1);
    assert_eq!(text_of(&ls[0]), "Hello");
    assert_eq!((ls[0].transform.position.x, ls[0].transform.position.y), (200.0, 300.0));

    // a second text layer in the same clip, then a shape
    let r2 = s.execute("graphics.newText", json!({"text": "World", "clip": clip.0})).unwrap();
    assert_eq!(r2["layer"], 1);
    s.execute("graphics.newShape", json!({"shape": "ellipse", "clip": clip.0, "size": [100, 50]})).unwrap();
    assert_eq!(layers(&s, clip).len(), 3);
    let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
    assert_eq!(list["layers"][2]["kind"], "Ellipse");
    assert_eq!(list["layers"][1]["name"], "World");

    // undo removes the shape layer again
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(layers(&s, clip).len(), 2);
}

#[test]
fn typing_coalesces_into_one_undo_step_and_props_set() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": ""})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    let before = s.history.undo.len();
    for (i, t) in ["T", "Ti", "Tit", "Titl", "Title"].iter().enumerate() {
        s.execute("graphics.setText", json!({"clip": clip.0, "layer": 0, "text": t, "merge": i > 0})).unwrap();
    }
    assert_eq!(s.history.undo.len(), before + 1, "one undo step for the typing session");
    assert_eq!(text_of(&layers(&s, clip)[0]), "Title");
    s.execute("graphics.set", json!({"clip": clip.0, "props": {"font_style": "Bold", "fontSize": 140, "align": "center", "fill_color": "#ffcc00", "stroke": true, "caps": "small caps"}})).unwrap();
    let l = &layers(&s, clip)[0];
    let LayerContent::Text(t) = &l.content else { panic!() };
    assert_eq!((t.style.as_str(), t.size, t.align, t.caps), ("Bold", 140.0, 1, 2));
    assert_eq!(l.appearance.strokes.len(), 1);
    assert!((l.appearance.fill.unwrap()[1] - 0.8).abs() < 0.01);
    assert!(s.execute("graphics.set", json!({"clip": clip.0, "props": {"nope": 1}})).is_err());
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(text_of(&layers(&s, clip)[0]), "");
}

/// Typing in another layer, or again after the editing session ended, is its own undo step: one
/// Undo used to take back every piece of typing since the last other edit.
#[test]
fn one_undo_takes_back_only_the_last_typing_session() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": "Job"})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    s.execute("graphics.newText", json!({"clip": clip.0, "text": "Name"})).unwrap();
    let texts = |s: &Session| layers(s, clip).iter().map(text_of).collect::<Vec<_>>();
    let before = texts(&s);
    let type_in = |s: &mut Session, layer: u64, t: &str| {
        s.execute("graphics.setText", json!({"clip": clip.0, "layer": layer, "text": t, "merge": true})).unwrap();
    };
    type_in(&mut s, 0, "First");
    type_in(&mut s, 1, "Second");
    let after_two = texts(&s);
    // the editor is closed (Escape) and the same layer is typed into again
    s.history.merge_key = None;
    type_in(&mut s, 1, "Third");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(texts(&s), after_two, "only the last session");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(texts(&s)[1], before[1], "then the other layer's");
    assert_eq!(texts(&s)[0], "First");
}

/// A drag of a property is one undo step: `graphics.set` with `merge` folds consecutive calls
/// into the step the first change of the press began (`begin`), so one undo restores the
/// original value (the color picker in Essential Graphics was committing one step per frame).
#[test]
fn a_property_drag_is_one_undo_step() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": "Title"})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    s.execute("graphics.set", json!({"clip": clip.0, "layer": 0, "props": {"shadow_color": [0.0, 0.0, 0.0, 1.0]}})).unwrap();
    let color = |s: &Session| -> [f32; 4] {
        let q = s.active_sequence().unwrap();
        let (_, it) = q.find_item(clip).unwrap();
        let e = it.effects.iter().find(|e| e.effect == "graphic_text").unwrap();
        e.param("shadow_color").unwrap().value_at(Tick::ZERO).as_color().unwrap()
    };
    let before = s.history.undo.len();
    // the drag: the first change of the press begins the step, the rest fold into it
    for (i, c) in [[0.1, 0.0, 0.0, 1.0], [0.2, 0.0, 0.0, 1.0], [0.3, 0.0, 0.0, 1.0], [0.4, 0.0, 0.0, 1.0]].iter().enumerate() {
        s.execute("graphics.set", json!({"clip": clip.0, "layer": 0, "props": {"shadow_color": c}, "merge": true, "begin": i == 0})).unwrap();
    }
    assert_eq!(s.history.undo.len(), before + 1, "one undo step for the whole drag");
    assert_eq!(color(&s)[0], 0.4);
    // a second drag (a new press) begins its own step
    s.execute("graphics.set", json!({"clip": clip.0, "layer": 0, "props": {"shadow_color": [1.0, 0.0, 0.0, 1.0]}, "merge": true, "begin": true})).unwrap();
    s.execute("graphics.set", json!({"clip": clip.0, "layer": 0, "props": {"shadow_color": [0.0, 1.0, 0.0, 1.0]}, "merge": true})).unwrap();
    assert_eq!(s.history.undo.len(), before + 2, "a new press begins a new step");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(color(&s)[0], 0.4, "undo takes back only the second drag");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(color(&s)[0], 0.0, "and then the first");
}

#[test]
fn align_and_distribute_layers() {
    let mut s = demo();
    let (w, h) = {
        let q = s.active_sequence().unwrap();
        (q.settings.width as f64, q.settings.height as f64)
    };
    let r = s.execute("graphics.newShape", json!({"shape": "rectangle", "position": [300, 200], "size": [100, 60]})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    s.execute("graphics.newShape", json!({"shape": "rectangle", "clip": clip, "position": [500, 400], "size": [40, 40]})).unwrap();
    s.execute("graphics.newShape", json!({"shape": "rectangle", "clip": clip, "position": [1500, 900], "size": [40, 40]})).unwrap();
    s.execute("graphics.align", json!({"clip": clip, "layers": [0], "align": "left"})).unwrap();
    s.execute("graphics.align", json!({"clip": clip, "layers": [0], "align": "bottom"})).unwrap();
    let l = layers(&s, ClipId(clip));
    assert!((l[0].transform.position.x - 50.0).abs() < 1e-6, "left edge on the frame edge");
    assert!((l[0].transform.position.y - (h - 30.0)).abs() < 1e-6);
    s.execute("graphics.align", json!({"clip": clip, "layers": [1, 2], "align": "vcenter", "to": "selection"})).unwrap();
    let l = layers(&s, ClipId(clip));
    assert!((l[1].transform.position.y - l[2].transform.position.y).abs() < 1e-6);
    s.execute("graphics.distribute", json!({"clip": clip, "layers": [0, 1, 2], "axis": "horizontal"})).unwrap();
    let l = layers(&s, ClipId(clip));
    let xs: Vec<f64> = l.iter().map(|x| x.transform.position.x).collect();
    assert!(((xs[1] - xs[0]) - (xs[2] - xs[1])).abs() < 1e-6, "{xs:?}");
    let _ = w;
}

#[test]
fn linear_gradient_fill_sets_and_evaluates() {
    let mut s = demo();
    let r = s.execute("graphics.newShape", json!({"shape": "rectangle", "position": [200, 200], "size": [80, 40]})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    s.execute(
        "graphics.set",
        json!({"clip": clip.0, "props": {"fill_kind": "linear gradient", "gradient_start": "#ff0000", "gradient_end": "#0000ff", "gradient_angle": 0}}),
    )
    .unwrap();
    let g = layers(&s, clip)[0].appearance.gradient.clone().expect("linear fill");
    assert_eq!(g.start[0], 1.0);
    assert!(g.start[1] < 0.01 && g.end[2] > 0.9 && g.end[0] < 0.01, "{g:?}");
    assert_eq!(g.angle, 0.0);
    s.execute("graphics.set", json!({"clip": clip.0, "props": {"fill_kind": "solid"}})).unwrap();
    assert!(layers(&s, clip)[0].appearance.gradient.is_none());
}

#[test]
fn graphic_renders_in_the_program_and_survives_save() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": "BIG", "size": 300, "position": [100, 500]})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    s.execute("graphics.set", json!({"clip": clip, "props": {"fill_color": "#ff0000"}})).unwrap();
    let img = s.render_program(0.25).unwrap();
    let red = img.px.chunks(4).filter(|p| p[0] > 0.9 && p[1] < 0.05 && p[2] < 0.05).count();
    assert!(red > 200, "red text in the program: {red}");
    let dir = std::env::temp_dir().join(format!("fc-gfx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("g.fcproj");
    s.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    let mut s2 = Session::default();
    s2.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(s2.project.items, s.project.items, "graphic clips round-trip");
    let _ = std::fs::remove_dir_all(&dir);
    let fonts = s.execute("fonts.list", json!({"system": false})).unwrap();
    assert!(fonts.as_array().unwrap().iter().any(|f| f["family"] == "Inter"));
}

/// `file.exportInterchange` wrote a title out of the document without saying so: the command's
/// report names every graphic clip a format cannot carry.
#[test]
fn interchange_export_reports_the_title_it_cannot_carry() {
    let d = std::env::temp_dir().join(format!("fc-title-report-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": "Opening line", "time": 0, "seconds": 2.0})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    let (track, it) = s.active_sequence().unwrap().find_item(clip).map(|(t, i)| (t, i.clone())).unwrap();
    let frame = s.sequence_rate().frame_at(it.start);
    let want = format!("graphic clip \"{}\" at frame {frame}", it.name);
    for format in ["xml", "fcpxml", "otio", "aaf"] {
        let path = d.join(format!("cut.{format}")).to_string_lossy().to_string();
        let r = s.execute("file.exportInterchange", json!({"format": format, "path": path})).unwrap();
        let named = r["report"].as_array().unwrap().iter().filter(|l| l.as_str().is_some_and(|l| l.starts_with(&want))).count();
        assert_eq!(named, 1, "{format}: {}", r["report"]);
    }
    // an EDL holds one video track: the report names the title when its track is the one written
    let q = s.active_sequence().unwrap();
    assert_ne!(q.video_tracks[0].id, track, "the title sits above the footage");
    let path = d.join("cut.edl").to_string_lossy().to_string();
    let r = s.execute("file.exportInterchange", json!({"format": "edl", "path": path})).unwrap();
    assert!(r["report"].to_string().contains("one video track"), "{}", r["report"]);
    let _ = std::fs::remove_dir_all(&d);
}

fn quad_box(s: &mut Session, clip: u64, layer: usize) -> [f64; 4] {
    let l = s.execute("graphics.list", json!({"clip": clip})).unwrap();
    let q = l["layers"][layer]["quad"].as_array().unwrap().clone();
    let xs: Vec<f64> = q.iter().map(|p| p[0].as_f64().unwrap()).collect();
    let ys: Vec<f64> = q.iter().map(|p| p[1].as_f64().unwrap()).collect();
    [
        xs.iter().copied().fold(f64::MAX, f64::min),
        ys.iter().copied().fold(f64::MAX, f64::min),
        xs.iter().copied().fold(f64::MIN, f64::max),
        ys.iter().copied().fold(f64::MIN, f64::max),
    ]
}

fn three_shapes(s: &mut Session) -> u64 {
    let r = s.execute("graphics.newRectangle", json!({"position": [300, 200], "size": [100, 60]})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    s.execute("graphics.newEllipse", json!({"clip": clip, "position": [500, 400], "size": [40, 40]})).unwrap();
    s.execute("graphics.newPolygon", json!({"clip": clip, "position": [1500, 900], "size": [80, 80], "sides": 5})).unwrap();
    clip
}

#[test]
fn new_layer_menu_items_make_shapes_and_vertical_text() {
    let mut s = demo();
    let clip = three_shapes(&mut s);
    let list = s.execute("graphics.list", json!({"clip": clip})).unwrap();
    let kinds: Vec<&str> = list["layers"].as_array().unwrap().iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["Rectangle", "Ellipse", "Polygon"]);
    let l = layers(&s, ClipId(clip));
    let LayerContent::Shape(p) = &l[2].content else { panic!() };
    assert_eq!(p.sides, 5, "sides set");
    // the polygon (with its side count) is one undo step
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(layers(&s, ClipId(clip)).len(), 2);
    // vertical text: taller than wide
    let r = s.execute("graphics.newVerticalText", json!({"text": "TALL", "newClip": true})).unwrap();
    let v = r["clip"].as_u64().unwrap();
    let LayerContent::Text(t) = &layers(&s, ClipId(v))[0].content else { panic!() };
    assert!(t.vertical);
    let b = quad_box(&mut s, v, 0);
    assert!(b[3] - b[1] > 2.5 * (b[2] - b[0]), "vertical text is tall: {b:?}");
    // the menu has the New Layer entries and no generic "Shape"
    let ids: Vec<&str> = crate::command_specs().iter().filter(|c| c.menu == ["Graphics and Titles", "New Layer"]).map(|c| c.id).collect();
    assert_eq!(
        ids,
        ["graphics.newText", "graphics.newVerticalText", "graphics.newRectangle", "graphics.newEllipse", "graphics.newPolygon", "graphics.newFromFile"]
    );
}

#[test]
fn align_menu_commands_frame_group_and_selection() {
    let mut s = demo();
    let (w, h) = {
        let q = s.active_sequence().unwrap();
        (q.settings.width as f64, q.settings.height as f64)
    };
    let clip = three_shapes(&mut s);
    // one layer: align to the video frame
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0]})).unwrap();
    assert!(s.execute("graphics.alignGroup.left", json!({})).is_err(), "group align needs two layers");
    s.execute("graphics.alignFrame.right", json!({})).unwrap();
    let b = quad_box(&mut s, clip, 0);
    assert!((b[2] - w).abs() < 1e-6, "{b:?}");
    s.execute("graphics.alignFrame.vcenter", json!({})).unwrap();
    let b = quad_box(&mut s, clip, 0);
    assert!(((b[1] + b[3]) / 2.0 - h / 2.0).abs() < 1e-6);
    // group: the union moves, relative positions kept
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [1, 2]})).unwrap();
    let (b1, b2) = (quad_box(&mut s, clip, 1), quad_box(&mut s, clip, 2));
    s.execute("graphics.alignGroup.top", json!({})).unwrap();
    let (c1, c2) = (quad_box(&mut s, clip, 1), quad_box(&mut s, clip, 2));
    assert!(c1[1].abs() < 1e-6, "topmost layer on the frame top: {c1:?}");
    assert!(((c2[1] - c1[1]) - (b2[1] - b1[1])).abs() < 1e-6, "relative offset kept");
    // each frame-aligned: both on the left edge individually
    s.execute("graphics.alignFrame.left", json!({})).unwrap();
    assert!(quad_box(&mut s, clip, 1)[0].abs() < 1e-6 && quad_box(&mut s, clip, 2)[0].abs() < 1e-6);
    // to selection: bottoms meet the lowest bottom
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1, 2]})).unwrap();
    let lowest = (0..3).map(|i| quad_box(&mut s, clip, i)[3]).fold(f64::MIN, f64::max);
    s.execute("graphics.alignSelection.bottom", json!({})).unwrap();
    for i in 0..3 {
        assert!((quad_box(&mut s, clip, i)[3] - lowest).abs() < 1e-6);
    }
    // undo restores
    s.execute("edit.undo", json!({})).unwrap();
    assert!((0..3).any(|i| (quad_box(&mut s, clip, i)[3] - lowest).abs() > 1.0));
}

#[test]
fn distribute_centres_and_spaces() {
    let mut s = demo();
    let r = s.execute("graphics.newRectangle", json!({"position": [100, 500], "size": [100, 40]})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    s.execute("graphics.newRectangle", json!({"clip": clip, "position": [300, 500], "size": [20, 40]})).unwrap();
    s.execute("graphics.newRectangle", json!({"clip": clip, "position": [1000, 500], "size": [300, 40]})).unwrap();
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1]})).unwrap();
    assert!(s.execute("graphics.distributeHorizontally", json!({})).is_err(), "needs three");
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1, 2]})).unwrap();
    s.execute("graphics.distributeSpaceHorizontally", json!({})).unwrap();
    let b: Vec<[f64; 4]> = (0..3).map(|i| quad_box(&mut s, clip, i)).collect();
    let (g1, g2) = (b[1][0] - b[0][2], b[2][0] - b[1][2]);
    assert!((g1 - g2).abs() < 1e-6, "equal gaps {g1} {g2}");
    s.execute("graphics.distributeHorizontally", json!({})).unwrap();
    let c: Vec<f64> = (0..3).map(|i| quad_box(&mut s, clip, i)).map(|b| (b[0] + b[2]) / 2.0).collect();
    assert!(((c[1] - c[0]) - (c[2] - c[1])).abs() < 1e-6, "{c:?}");
    // vertical variants move only y
    s.execute("graphics.newRectangle", json!({"clip": clip, "position": [800, 100], "size": [40, 40]})).unwrap();
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1, 3]})).unwrap();
    let x0 = quad_box(&mut s, clip, 3)[0];
    s.execute("graphics.distributeVertically", json!({})).unwrap();
    s.execute("graphics.distributeSpaceVertically", json!({})).unwrap();
    assert!((quad_box(&mut s, clip, 3)[0] - x0).abs() < 1e-6);
}

#[test]
fn arrange_select_and_reset() {
    let mut s = demo();
    let clip = three_shapes(&mut s);
    let kind = |s: &mut Session, i: usize| s.execute("graphics.list", json!({"clip": clip})).unwrap()["layers"][i]["kind"].as_str().unwrap().to_string();
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0]})).unwrap();
    s.execute("graphics.bringToFront", json!({})).unwrap();
    assert_eq!(kind(&mut s, 2), "Rectangle");
    assert_eq!(s.state.graphic_layers, vec![2], "selection follows the layer");
    s.execute("graphics.sendBackward", json!({})).unwrap();
    assert_eq!(kind(&mut s, 1), "Rectangle");
    s.execute("graphics.sendToBack", json!({})).unwrap();
    assert_eq!(kind(&mut s, 0), "Rectangle");
    s.execute("graphics.bringForward", json!({})).unwrap();
    assert_eq!(kind(&mut s, 1), "Rectangle");
    // menu shortcuts
    let spec = |id: &str| crate::command_specs().iter().find(|c| c.id == id).unwrap();
    assert_eq!(spec("graphics.bringToFront").shortcut, Some("Cmd+Shift+]"));
    assert_eq!(spec("graphics.sendBackward").shortcut, Some("Cmd+["));
    // select next / previous layer cycles
    s.execute("graphics.selectNextLayer", json!({})).unwrap();
    assert_eq!(s.state.graphic_layers, vec![2]);
    s.execute("graphics.selectNextLayer", json!({})).unwrap();
    assert_eq!(s.state.graphic_layers, vec![0]);
    s.execute("graphics.selectPreviousLayer", json!({})).unwrap();
    assert_eq!(s.state.graphic_layers, vec![2]);
    // reset all parameters of the selected layer: position back to the centre, content kept
    s.execute("graphics.set", json!({"clip": clip, "layer": 2, "props": {"rotation": 30, "opacity": 50}})).unwrap();
    s.execute("graphics.resetAllParameters", json!({})).unwrap();
    let l = &layers(&s, ClipId(clip))[2];
    let (w, h) = {
        let q = s.active_sequence().unwrap();
        (q.settings.width as f64, q.settings.height as f64)
    };
    assert_eq!((l.transform.rotation, l.transform.opacity), (0.0, 1.0));
    assert_eq!((l.transform.position.x, l.transform.position.y), (w / 2.0, h / 2.0));
    let LayerContent::Shape(sh) = &l.content else { panic!() };
    assert_eq!(sh.shape, 2, "still a polygon");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(layers(&s, ClipId(clip))[2].transform.rotation, 30.0);
}

#[test]
fn select_next_graphic_and_reset_duration() {
    let mut s = demo();
    s.execute("playhead.set", json!({"seconds": 1})).unwrap();
    let a = s.execute("graphics.newText", json!({"text": "A"})).unwrap()["clip"].as_u64().unwrap();
    s.execute("playhead.set", json!({"seconds": 8})).unwrap();
    let b = s.execute("graphics.newText", json!({"text": "B", "seconds": 2})).unwrap()["clip"].as_u64().unwrap();
    s.execute("graphics.selectPreviousGraphic", json!({})).unwrap();
    assert_eq!(s.state.selection, vec![ClipId(a)]);
    assert!(s.playhead() < Tick::from_seconds_f64(6.0), "playhead moved onto the graphic");
    s.execute("graphics.selectNextGraphic", json!({})).unwrap();
    assert_eq!(s.state.selection, vec![ClipId(b)]);
    assert!(s.execute("graphics.selectNextGraphic", json!({})).is_err(), "no next graphic");
    // reset duration: 2 s → 5 s
    let r = s.execute("graphics.resetDuration", json!({})).unwrap();
    let rate = s.active_sequence().unwrap().settings.frame_rate;
    assert_eq!(Tick(r["duration"].as_i64().unwrap()), rate.snap_nearest(Tick::from_seconds_f64(5.0)));
    s.execute("edit.undo", json!({})).unwrap();
    let q = s.active_sequence().unwrap();
    assert_eq!(q.find_item(ClipId(b)).unwrap().1.duration, rate.snap_nearest(Tick::from_seconds_f64(2.0)));
}

#[test]
fn new_layer_from_file_places_the_image_above() {
    let mut s = demo();
    let dir = crate::media_test_util::tmp_dir("gfx-file");
    // a 4×2 24-bit BMP
    let (w, h) = (4u32, 2u32);
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut b = Vec::new();
    b.extend(b"BM");
    b.extend(size.to_le_bytes());
    b.extend([0u8; 4]);
    b.extend(54u32.to_le_bytes());
    b.extend(40u32.to_le_bytes());
    b.extend((w as i32).to_le_bytes());
    b.extend((h as i32).to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(24u16.to_le_bytes());
    b.extend([0u8; 24]);
    for _ in 0..h {
        for _ in 0..w {
            b.extend([0u8, 0, 255]);
        }
        b.resize(b.len() + (row - w * 3) as usize, 0);
    }
    let path = dir.join("logo.bmp");
    std::fs::write(&path, &b).unwrap();
    let t = s.playhead();
    let r = s.execute("graphics.newFromFile", json!({"path": path.to_string_lossy()})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    let q = s.active_sequence().unwrap();
    let (tid, it) = q.find_item(clip).unwrap();
    assert_eq!(it.start, q.settings.frame_rate.snap(t));
    let ti = q.video_tracks.iter().position(|tr| tr.id == tid).unwrap();
    assert!(q.video_tracks[..ti].iter().any(|tr| tr.item_at(t).is_some()), "above the footage");
    // the anchor is the picture's centre, not the frame's, so `position` places the picture
    let anchor = it.effect("motion").unwrap().vec2_at("anchor", Tick::ZERO);
    assert_eq!((anchor.x, anchor.y), (w as f64 / 2.0, h as f64 / 2.0));
    assert_eq!(s.state.selection, vec![clip]);
    assert!(s.execute("graphics.newFromFile", json!({})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where each line of text layer `layer` starts on the canvas (the left end of its baseline),
/// with the line's text.
fn line_starts(s: &Session, clip: ClipId, layer: usize) -> Vec<(String, f64, f64)> {
    let spec = layers(s, clip).remove(layer);
    let LayerContent::Text(t) = &spec.content else { panic!("not text") };
    let l = filmcraft_render::graphic_clip::text_layout(t);
    let m = filmcraft_render::graphic_clip::layer_matrix(&spec);
    l.lines
        .iter()
        .map(|line| {
            let p = m.apply(filmcraft_geom::Vec2::new(line.x as f64, line.baseline as f64));
            (t.text[line.range.clone()].trim_end().to_string(), p.x, p.y)
        })
        .collect()
}

fn same_places(a: &[(String, f64, f64)], b: &[(String, f64, f64)]) {
    assert_eq!(a.len(), b.len(), "{a:?} vs {b:?}");
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.0, y.0);
        assert!((x.1 - y.1).abs() < 0.05 && (x.2 - y.2).abs() < 0.05, "line `{}` moved: {x:?} -> {y:?}", x.0);
    }
}

const FOX: &str = "The quick brown fox jumps over the lazy dog";

#[test]
fn paragraph_text_wraps_in_its_box_and_hides_what_does_not_fit() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": FOX, "position": [270, 583], "box": [500, 150], "size": 60})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
    let l = &list["layers"][0];
    assert_eq!(l["textType"], "paragraph");
    assert_eq!(l["box"], json!([500.0, 150.0]));
    assert_eq!(l["overflow"], true, "three lines of 60 px text do not fit 150 px");
    assert_eq!(l["localBounds"], json!([0.0, 0.0, 500.0, 150.0]), "the box is the layer's bounds");
    assert_eq!(l["quad"][0], json!([270.0, 583.0]), "the position is the box's top-left corner");
    assert_eq!(l["quad"][2], json!([770.0, 733.0]));
    let shown = line_starts(&s, clip, 0);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown.iter().all(|(_, x, _)| (*x - 270.0).abs() < 8.0), "lines start at the box's left edge: {shown:?}");

    // a taller box shows everything; the font size and scale are untouched
    s.execute("graphics.set", json!({"clip": clip.0, "props": {"boxHeight": 400}})).unwrap();
    let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
    assert_eq!(list["layers"][0]["overflow"], false);
    assert_eq!(list["layers"][0]["scale"], 100.0);
    assert!(line_starts(&s, clip, 0).len() >= 3);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.execute("graphics.list", json!({"clip": clip.0})).unwrap()["layers"][0]["overflow"], true);

    // point text has no box, and a vertical layer never gets one
    let r = s.execute("graphics.newText", json!({"text": "Title", "newClip": true, "track": 3})).unwrap();
    let point = s.execute("graphics.list", json!({"clip": r["clip"]})).unwrap();
    assert_eq!(point["layers"][0]["textType"], "point");
    assert_eq!(point["layers"][0]["box"], json!(null));
    let r = s.execute("graphics.newText", json!({"text": "Tate", "vertical": true, "box": [300, 300], "newClip": true, "track": 4})).unwrap();
    assert_eq!(s.execute("graphics.list", json!({"clip": r["clip"]})).unwrap()["layers"][0]["textType"], "point");
}

#[test]
fn text_type_converts_both_ways_and_keeps_the_text_in_place() {
    for align in ["left", "center", "right"] {
        let mut s = demo();
        let r = s.execute("graphics.newText", json!({"text": FOX, "position": [270, 400], "box": [500, 150], "size": 60})).unwrap();
        let clip = ClipId(r["clip"].as_u64().unwrap());
        // scaled and turned, so that the anchor arithmetic matters
        s.execute("graphics.set", json!({"clip": clip.0, "props": {"align": align, "scale": 150, "scale_width": 150, "rotation": 20}})).unwrap();
        let hidden = line_starts(&s, clip, 0);
        assert_eq!(hidden.len(), 2, "the box hides the third line");
        s.execute("graphics.set", json!({"clip": clip.0, "props": {"boxHeight": 0}})).unwrap();
        let before = line_starts(&s, clip, 0);
        assert!(before.len() >= 3);
        s.execute("edit.undo", json!({})).unwrap();
        let position = layers(&s, clip)[0].transform.position;

        // paragraph → point: every line stays where it was, also the hidden one
        let r = s.execute("graphics.setTextType", json!({"clip": clip.0, "type": "point"})).unwrap();
        assert_eq!(r, json!({"clip": clip.0, "layer": 0, "type": "point", "changed": true}));
        let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
        assert_eq!(list["layers"][0]["textType"], "point", "{align}");
        let spec = layers(&s, clip).remove(0);
        assert_eq!(text_of(&spec).lines().count(), before.len(), "the wrapped lines became real lines: {:?}", text_of(&spec));
        assert_eq!(text_of(&spec).replace('\n', " "), FOX, "nothing but the line breaks changed");
        assert_eq!(spec.transform.position, position, "the layer's position is untouched ({align})");
        assert!(spec.transform.anchor.y < -1.0, "the anchor, still on the box's old corner, is above the first baseline: {:?}", spec.transform.anchor);
        same_places(&before, &line_starts(&s, clip, 0));
        // again: nothing to do
        assert_eq!(s.execute("graphics.setTextType", json!({"clip": clip.0, "type": "Point Text"})).unwrap()["changed"], false);

        // point → paragraph: a box fitted to the text, which still does not move
        s.execute("graphics.setTextType", json!({"clip": clip.0, "type": "paragraph"})).unwrap();
        let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
        let l = &list["layers"][0];
        assert_eq!(l["textType"], "paragraph");
        assert_eq!(l["overflow"], false, "the fitted box shows every line");
        let widest = 500.0;
        assert!(l["box"][0].as_f64().unwrap() <= widest + 2.0 && l["box"][0].as_f64().unwrap() > 200.0, "{}", l["box"]);
        let spec = layers(&s, clip).remove(0);
        assert_eq!(spec.transform.position, position);
        // the anchor is level with the box's top again; the fitted box is narrower than the old
        // one, so centred and right-aligned text leave the anchor to its left
        let a = spec.transform.anchor;
        assert!(a.y.abs() < 1e-3 && a.x < 1e-3 && (align != "left" || a.x.abs() < 1e-3), "{align}: {a:?}");
        same_places(&before, &line_starts(&s, clip, 0));

        // each conversion is one undo step
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.execute("graphics.list", json!({"clip": clip.0})).unwrap()["layers"][0]["textType"], "point");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.execute("graphics.list", json!({"clip": clip.0})).unwrap()["layers"][0]["textType"], "paragraph");
        same_places(&hidden, &line_starts(&s, clip, 0));
        s.execute("edit.redo", json!({})).unwrap();
        same_places(&before, &line_starts(&s, clip, 0));
    }
}

#[test]
fn text_type_refuses_what_it_cannot_convert() {
    let mut s = Session::default();
    assert!(s.execute("graphics.setTextType", json!({"type": "point"})).is_err(), "no sequence");
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": "Title"})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    assert!(s.execute("graphics.setTextType", json!({"clip": clip})).is_err(), "no type");
    assert!(s.execute("graphics.setTextType", json!({"clip": clip, "type": "wavy"})).is_err());
    s.execute("graphics.newShape", json!({"shape": "ellipse", "clip": clip})).unwrap();
    let e = s.execute("graphics.setTextType", json!({"clip": clip, "layer": 1, "type": "paragraph"})).unwrap_err();
    assert!(e.to_string().contains("not a text layer"), "{e}");
    s.execute("graphics.newText", json!({"text": "Tate", "vertical": true, "clip": clip})).unwrap();
    let e = s.execute("graphics.setTextType", json!({"clip": clip, "layer": 2, "type": "paragraph"})).unwrap_err();
    assert!(e.to_string().contains("vertical"), "{e}");
    // a point-text layer keeps its own line breaks when it gets a box
    s.execute("graphics.setText", json!({"clip": clip, "layer": 0, "text": "one\ntwo words\n\nfour"})).unwrap();
    let before = line_starts(&s, ClipId(clip), 0);
    s.execute("graphics.setTextType", json!({"clip": clip, "layer": 0, "type": "paragraph"})).unwrap();
    same_places(&before, &line_starts(&s, ClipId(clip), 0));
    s.execute("graphics.setTextType", json!({"clip": clip, "layer": 0, "type": "point"})).unwrap();
    assert_eq!(text_of(&layers(&s, ClipId(clip))[0]), "one\ntwo words\n\nfour");
}

#[test]
fn a_layer_saved_before_the_box_height_existed_can_still_get_one() {
    let mut s = demo();
    let r = s.execute("graphics.newText", json!({"text": FOX, "box": [500, 150], "size": 60})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    s.edit_sequence("old file", |q, _, _| {
        let (_, it) = q.find_item_mut(clip).unwrap();
        let ei = layer_indices(&it.effects)[0];
        it.effects[ei].params.remove("box_height");
        Ok(())
    })
    .unwrap();
    let list = s.execute("graphics.list", json!({"clip": clip.0})).unwrap();
    assert_eq!(list["layers"][0]["box"], json!([500.0, 0.0]), "as tall as its text");
    assert_eq!(list["layers"][0]["overflow"], false);
    s.execute("graphics.set", json!({"clip": clip.0, "props": {"box_height": 100}})).unwrap();
    assert_eq!(s.execute("graphics.list", json!({"clip": clip.0})).unwrap()["layers"][0]["box"], json!([500.0, 100.0]));
}

#[test]
fn align_to_frame_moves_selected_video_clips_by_position_only() {
    // #1081
    let mut s = demo();
    let q = s.active_sequence().unwrap();
    let (fw, fh) = (q.settings.width as f64, q.settings.height as f64);
    let it = q.video_tracks[0].items[0].clone();
    let (sw, _) = s.project.source_size(it.item).unwrap();
    let c = it.id.0;
    assert!(!s.is_enabled("graphics.alignFrame.hcenter"), "nothing selected");
    s.execute("timeline.select", json!({"clips": [c]})).unwrap();
    s.execute("effects.setParam", json!({"clip": c, "effect": "motion", "param": "scale", "value": 50.0})).unwrap();
    s.execute("effects.setParam", json!({"clip": c, "effect": "motion", "param": "position", "value": [300.0, 200.0]})).unwrap();
    let pos = |s: &Session| {
        let it = s.active_sequence().unwrap().find_item(ClipId(c)).unwrap().1.clone();
        let m = it.effect("motion").unwrap();
        (m.vec2_at("position", Tick::ZERO), m.f64_at("scale", Tick::ZERO))
    };
    s.execute("graphics.alignFrame.hcenter", json!({})).unwrap();
    let (p, scale) = pos(&s);
    assert!((p.x - fw / 2.0).abs() < 1e-6 && (p.y - 200.0).abs() < 1e-6, "{p:?}");
    assert_eq!(scale, 50.0, "scale untouched");
    s.execute("graphics.alignFrame.left", json!({})).unwrap();
    assert!((pos(&s).0.x - sw as f64 * 0.25).abs() < 1e-6, "left edge on the frame's: {:?}", pos(&s).0);
    s.execute("graphics.alignFrame.bottom", json!({})).unwrap();
    let h = s.project.source_size(it.item).unwrap().1 as f64;
    assert!((pos(&s).0.y - (fh - h * 0.25)).abs() < 1e-6, "{:?}", pos(&s).0);
    s.execute("edit.undo", json!({})).unwrap();
    assert!((pos(&s).0.y - 200.0).abs() < 1e-6, "one undo step per alignment");
}

#[test]
fn distribute_by_edges_and_the_lower_third_and_duplicate() {
    let mut s = demo();
    let r = s.execute("graphics.newRectangle", json!({"position": [100, 500], "size": [100, 40]})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    s.execute("graphics.newRectangle", json!({"clip": clip, "position": [300, 300], "size": [20, 40]})).unwrap();
    s.execute("graphics.newRectangle", json!({"clip": clip, "position": [1000, 700], "size": [300, 40]})).unwrap();
    s.execute("graphics.selectLayer", json!({"clip": clip, "layers": [0, 1, 2]})).unwrap();
    // the left edges end up equally spaced (the layers are sized differently, so centres and edges differ)
    s.execute("graphics.distribute", json!({"axis": "horizontal", "by": "start"})).unwrap();
    let b: Vec<[f64; 4]> = (0..3).map(|i| quad_box(&mut s, clip, i)).collect();
    let (d1, d2) = (b[1][0] - b[0][0], b[2][0] - b[1][0]);
    assert!((d1 - d2).abs() < 1e-6, "equal left-edge steps {d1} {d2}");
    s.execute("graphics.distribute", json!({"axis": "vertical", "by": "end"})).unwrap();
    let b: Vec<[f64; 4]> = (0..3).map(|i| quad_box(&mut s, clip, i)).collect();
    let mut bottoms: Vec<f64> = b.iter().map(|x| x[3]).collect();
    bottoms.sort_by(f64::total_cmp);
    assert!(((bottoms[1] - bottoms[0]) - (bottoms[2] - bottoms[1])).abs() < 1e-6, "equal bottom-edge steps {bottoms:?}");
    assert!(s.execute("graphics.distribute", json!({"axis": "sideways"})).is_err());
    assert!(s.execute("graphics.distribute", json!({"by": "middle"})).is_err());

    // Position ▸ Lower Third: the bottom edge on the bottom of the title-safe margin
    let h = f64::from(s.active_sequence().unwrap().settings.height);
    s.execute("graphics.align", json!({"clip": clip, "layers": [1], "align": "lowerThird", "to": "frame"})).unwrap();
    let bottom = quad_box(&mut s, clip, 1)[3];
    assert!((bottom - h * 0.9).abs() < 1e-6, "bottom {bottom} of {h}");

    // duplicate: a copy just above the original, offset, picked, one undo step
    let before = layers(&s, ClipId(clip)).len();
    let undo = s.history.undo.len();
    let r = s.execute("graphics.duplicateLayer", json!({"clip": clip, "layer": 1})).unwrap();
    assert_eq!(r["layer"], 2);
    assert_eq!(layers(&s, ClipId(clip)).len(), before + 1);
    assert_eq!(s.history.undo.len(), undo + 1);
    assert_eq!(s.state.graphic_layers, vec![2]);
    let (orig, copy) = (quad_box(&mut s, clip, 1), quad_box(&mut s, clip, 2));
    assert!((copy[0] - orig[0] - 24.0).abs() < 1e-6 && (copy[1] - orig[1] - 24.0).abs() < 1e-6, "{orig:?} {copy:?}");
    let q = s.active_sequence().unwrap();
    let uids: std::collections::BTreeSet<u64> = q.find_item(ClipId(clip)).unwrap().1.effects.iter().filter_map(|e| e.layer.as_ref().map(|l| l.uid)).collect();
    assert_eq!(uids.len(), before + 1, "every layer keeps its own id");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(layers(&s, ClipId(clip)).len(), before);
}

#[test]
fn three_d_is_switched_on_and_set_through_commands() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let r = s.execute("graphics.newText", json!({"text": "Defiance"})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    assert!(layers(&s, ClipId(clip))[0].three_d.is_none(), "3D is off until asked for");
    // a layer saved before 3D existed has none of the settings
    let seq = s.state.active_sequence.unwrap();
    s.edit("strip", |p, _| {
        let q = p.sequence_mut(seq).unwrap();
        let it = q.find_item_mut(ClipId(clip)).unwrap().1;
        for e in &mut it.effects {
            e.params.retain(|k, _| k != "three_d" && !k.starts_with("d3_"));
        }
        Ok(())
    })
    .unwrap();
    s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"three_d": true}})).unwrap();
    let q = s.active_sequence().unwrap();
    let it = q.find_item(ClipId(clip)).unwrap().1;
    let e = &it.effects[layer_indices(&it.effects)[0]];
    assert!(e.params.contains_key("d3_depth") && e.params.contains_key("d3_light2_color"), "every setting is there to keyframe");
    s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"d3_depth": 60, "d3_bevel": "convex", "d3_swivel": -20}})).unwrap();
    let d = layers(&s, ClipId(clip))[0].three_d.clone().unwrap();
    assert_eq!((d.depth, d.bevel, d.swivel), (60.0, 3, -20.0));
    assert!(s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"d3_bevel": "round"}})).is_err());
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(layers(&s, ClipId(clip))[0].three_d.is_none(), "undo switches it off again");
}

/// The first layer of a clip as it is at the playhead.
fn at_playhead(s: &Session, clip: u64) -> filmcraft_project::graphic::LayerSpec {
    let q = s.active_sequence().unwrap();
    let it = q.find_item(ClipId(clip)).unwrap().1;
    let mt = it.source_time_at(s.playhead());
    eval_layer(&it.effects[layer_indices(&it.effects)[0]], mt, (q.settings.width, q.settings.height)).unwrap()
}

#[test]
fn ready_made_3d_moves_are_ordinary_keyframes() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let clip = s.execute("graphics.newText", json!({"text": "Defiance", "seconds": 5})).unwrap()["clip"].as_u64().unwrap();
    let progress = |s: &mut Session, seconds: f64| {
        s.set_playhead(filmcraft_time::Tick::from_seconds_f64(seconds));
        at_playhead(s, clip).three_d.as_ref().unwrap().letters.progress
    };
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "flyIn", "seconds": 1.0})).unwrap();
    assert_eq!((progress(&mut s, 0.0), progress(&mut s, 1.0), progress(&mut s, 4.9)), (0.0, 1.0, 1.0));
    assert!((progress(&mut s, 0.5) - 0.5).abs() < 0.01);
    // leaving too: back at the start on the last frame, and kept to the ends when trimmed
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "rise", "seconds": 1.0, "out": true})).unwrap();
    assert_eq!((progress(&mut s, 0.0), progress(&mut s, 2.5), progress(&mut s, 119.0 / 24.0)), (0.0, 1.0, 0.0));
    let q = s.active_sequence().unwrap();
    let meta = q.find_item(ClipId(clip)).unwrap().1.graphic.clone().unwrap();
    assert_eq!((meta.intro.seconds(), meta.outro.seconds()), (1.0, 1.0));
    // a whole-title move keeps where it rests, and replaces the letters' move
    s.set_playhead(filmcraft_time::Tick::ZERO);
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "swing"})).unwrap();
    let d = at_playhead(&s, clip).three_d.clone().unwrap();
    assert_eq!((d.swivel, d.letters.progress, d.letters.from), (90.0, 1.0, [0.0; 3]));
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "none"})).unwrap();
    let d = at_playhead(&s, clip).three_d.clone().unwrap();
    assert_eq!((d.swivel, d.letters.progress), (0.0, 1.0));
    for p in &filmcraft_project::find_effect(filmcraft_project::graphic::TEXT_LAYER).unwrap().params {
        let q = s.active_sequence().unwrap();
        let e = &q.find_item(ClipId(clip)).unwrap().1.effects;
        assert!(e[layer_indices(e)[0]].params.get(p.id).is_none_or(|p| !p.is_animated()), "{}", p.id);
    }
    for (id, _) in crate::graphics::ANIMATE_3D_PRESETS {
        s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": id, "seconds": 100.0, "out": true})).unwrap();
    }
    assert!(s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "explode"})).is_err());
    s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"d3_depth": 90}})).unwrap();
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "reset"})).unwrap();
    let d = at_playhead(&s, clip).three_d.unwrap();
    assert_eq!((d.depth, d.letters.progress, d.view[1]), (30.0, 1.0, 0.9), "settings back, 3D still on");
}

#[test]
fn keyframes_of_a_title_property_are_added_removed_and_survive_saving() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let clip = s.execute("graphics.newText", json!({"text": "A", "seconds": 5})).unwrap()["clip"].as_u64().unwrap();
    s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"three_d": true}})).unwrap();
    let key = |s: &mut Session, extra: serde_json::Value| {
        let mut p = json!({"clip": clip, "layer": 0, "param": "d3_swivel"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s.execute("graphics.keyframe", p).unwrap()
    };
    assert_eq!(key(&mut s, json!({}))["added"], json!(true));
    s.set_playhead(filmcraft_time::Tick::from_seconds_f64(2.0));
    // a value set on an animated property makes a keyframe where the playhead is
    s.execute("graphics.set", json!({"clip": clip, "layer": 0, "props": {"d3_swivel": 40}})).unwrap();
    s.set_playhead(filmcraft_time::Tick::from_seconds_f64(1.0));
    assert_eq!(at_playhead(&s, clip).three_d.as_ref().unwrap().swivel, 20.0);
    assert_eq!(key(&mut s, json!({}))["keyframes"], json!(3));
    assert_eq!(key(&mut s, json!({}))["keyframes"], json!(2));
    // saved to the Project panel and placed again, the animation starts with the clip
    let q = s.active_sequence().unwrap();
    let it = q.find_item(ClipId(clip)).unwrap().1;
    let layers_now: Vec<_> = it.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).cloned().collect();
    let item = s.execute("graphics.saveTitle", json!({"name": "Spin", "layers": layers_now})).unwrap()["item"].as_u64().unwrap();
    s.set_playhead(filmcraft_time::Tick::from_seconds_f64(10.0));
    let placed = s.execute("timeline.place", json!({"item": item})).unwrap()["clips"][0].as_u64().unwrap();
    let q = s.active_sequence().unwrap();
    let it = q.find_item(ClipId(placed)).unwrap().1;
    assert_eq!(it.source_time_at(it.start), filmcraft_time::Tick::ZERO);
    assert_eq!(key(&mut s, json!({"all": true}))["keyframes"], json!(0));
    assert!(s.execute("graphics.keyframe", json!({"clip": clip, "layer": 0, "param": "d3_bevel"})).is_err(), "a choice is not animated");
    assert!(s.execute("graphics.keyframe", json!({"clip": clip, "layer": 0, "param": "nothing"})).is_err());
}

#[test]
fn a_3d_template_puts_on_its_look_lighting_and_move_in_one_undo_step() {
    use filmcraft_project::graphic::three_d;
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let clip = s.execute("graphics.newText", json!({"text": "Rust", "seconds": 5})).unwrap()["clip"].as_u64().unwrap();
    s.execute("graphics.template3d", json!({"clip": clip, "layer": 0, "template": "rustRise", "seconds": 1.0})).unwrap();
    s.set_playhead(filmcraft_time::Tick::from_seconds_f64(2.0));
    let d = at_playhead(&s, clip).three_d.clone().expect("made 3D");
    assert_eq!(three_d::TEXTURE_OPTS[d.texture as usize], "Rusted Metal 1");
    assert_eq!(d.lights[0].angle, 300.0, "warm lighting");
    s.set_playhead(filmcraft_time::Tick::ZERO);
    assert_eq!(at_playhead(&s, clip).three_d.as_ref().unwrap().letters.progress, 0.0, "the letters rise");
    // one step back: flat again
    s.execute("edit.undo", json!({})).unwrap();
    assert!(at_playhead(&s, clip).three_d.is_none());
    // every template applies
    for t in three_d::TEMPLATES {
        s.execute("graphics.template3d", json!({"clip": clip, "layer": 0, "template": t.id})).unwrap();
    }
    assert!(s.execute("graphics.template3d", json!({"clip": clip, "layer": 0, "template": "nope"})).is_err());
}

#[test]
fn a_look_or_a_lighting_alone_changes_only_its_own_settings() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let clip = s.execute("graphics.newText", json!({"text": "Gold", "seconds": 5})).unwrap()["clip"].as_u64().unwrap();
    s.execute("graphics.style3d", json!({"clip": clip, "layer": 0, "lighting": "dramatic"})).unwrap();
    s.execute("graphics.style3d", json!({"clip": clip, "layer": 0, "look": "gold"})).unwrap();
    let d = at_playhead(&s, clip).three_d.clone().expect("made 3D");
    assert_eq!((d.metal, d.lights[0].angle), (1.0, 270.0), "the gold look kept the dramatic lighting");
    assert!(s.execute("graphics.style3d", json!({"clip": clip, "layer": 0})).is_err());
    assert!(s.execute("graphics.style3d", json!({"clip": clip, "layer": 0, "look": "plaid"})).is_err());
}

#[test]
fn the_light_sweep_moves_the_main_light_over_the_whole_title() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "3D", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let clip = s.execute("graphics.newText", json!({"text": "Shine", "seconds": 4})).unwrap()["clip"].as_u64().unwrap();
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "sweep"})).unwrap();
    let angle = |s: &mut Session, sec: f64| {
        s.set_playhead(filmcraft_time::Tick::from_seconds_f64(sec));
        at_playhead(s, clip).three_d.as_ref().unwrap().lights[0].angle
    };
    let (start, middle, end) = (angle(&mut s, 0.0), angle(&mut s, 2.0), angle(&mut s, 95.0 / 24.0));
    assert!((start - (470.0 % 360.0)).abs() < 0.01, "{start}");
    assert!(middle != start && middle != end, "{middle}");
    assert!((end - 320.0).abs() < 0.5, "{end}");
    // taking it off leaves the light where it rests
    s.execute("graphics.animate3d", json!({"clip": clip, "layer": 0, "preset": "none"})).unwrap();
    assert_eq!(angle(&mut s, 0.0), 320.0);
}

#[test]
fn a_template_preview_shows_lit_letters() {
    let px = crate::graphics::preview_3d("chrome", "studio");
    let (w, h) = crate::graphics::PREVIEW_3D_SIZE;
    assert_eq!(px.len(), (w * h * 4) as usize);
    let solid = px.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count();
    assert!(solid > (w * h / 20) as usize, "{solid}");
    // not see-through at the edges: the letters sit in the middle
    assert!(px.as_chunks::<4>().0.iter().take(w as usize).all(|p| p[3] == 0));
    assert!(std::sync::Arc::ptr_eq(&px, &crate::graphics::preview_3d("chrome", "studio")), "made once");
}

/// Several titles take one property change together: one undo step, and nothing changes if any of them cannot.
#[test]
fn a_property_change_can_go_to_several_titles_at_once() {
    let mut s = demo();
    let a = s.execute("graphics.newText", json!({"text": "One"})).unwrap()["clip"].as_u64().unwrap();
    s.execute("playhead.set", json!({"seconds": 12.0})).unwrap();
    let b = s.execute("graphics.newText", json!({"text": "Two"})).unwrap()["clip"].as_u64().unwrap();
    let size = |s: &Session, clip: u64| match &layers(s, ClipId(clip))[0].content {
        LayerContent::Text(t) => f64::from(t.size),
        _ => panic!("not a text layer"),
    };
    let steps = s.history.undo.len();
    s.execute("graphics.set", json!({"clips": [a, b, a], "layer": 0, "props": {"size": 55}})).unwrap();
    assert_eq!((size(&s, a), size(&s, b)), (55.0, 55.0));
    assert_eq!(s.history.undo.len(), steps + 1);
    let kept = s.project.clone();
    assert!(s.execute("graphics.set", json!({"clips": [a, b], "layer": 9, "props": {"size": 70}})).is_err());
    assert!(s.execute("graphics.set", json!({"clips": [a, 999_999], "layer": 0, "props": {"size": 70}})).is_err());
    assert!(s.execute("graphics.set", json!({"clip": a, "clips": [b], "props": {"size": 70}})).is_err());
    assert_eq!(*s.project, *kept, "a refused change touches nothing");
    s.execute("edit.undo", json!({})).unwrap();
    assert_ne!(size(&s, b), 55.0);
}
