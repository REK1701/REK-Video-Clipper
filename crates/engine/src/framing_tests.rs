use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn bars(s: &mut Session) -> Vec<serde_json::Value> {
    s.execute("framing.inspect", json!({})).unwrap()["bars"].as_array().unwrap().clone()
}

#[test]
fn bars_are_added_edited_hidden_and_removed_with_undo() {
    let mut s = demo();
    assert!(bars(&mut s).is_empty());
    let a = s.execute("framing.addBar", json!({"preset": "2.35:1"})).unwrap()["bar"].as_u64().unwrap();
    let b = s.execute("framing.addBar", json!({"ratio": "16:9", "name": "Safe", "color": "#ff000080"})).unwrap()["bar"].as_u64().unwrap();
    let list = bars(&mut s);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["name"], "2.35:1");
    assert_eq!(list[0]["color"], json!([0, 0, 0, 255]));
    assert_eq!(list[1]["name"], "Safe");
    assert_eq!(list[1]["color"], json!([255, 0, 0, 128]));

    s.execute("framing.setBar", json!({"bar": a, "color": [10, 20, 30, 255], "ratio": 2.39})).unwrap();
    let list = bars(&mut s);
    assert_eq!(list[0]["name"], "2.39:1", "a name that was only the ratio follows it");
    assert_eq!(list[0]["color"], json!([10, 20, 30, 255]));
    s.execute("framing.setBar", json!({"bar": b, "ratio": 1.85})).unwrap();
    assert_eq!(bars(&mut s)[1]["name"], "Safe", "a name the user typed stays");

    s.execute("framing.setBar", json!({"bar": a, "enabled": false})).unwrap();
    assert_eq!(s.execute("framing.inspect", json!({})).unwrap()["bars"][0]["enabled"], false);
    s.execute("framing.setVisible", json!({})).unwrap();
    assert_eq!(s.execute("framing.inspect", json!({})).unwrap()["visible"], false, "no parameter toggles the eye");

    s.execute("framing.removeBar", json!({"bar": b})).unwrap();
    assert_eq!(bars(&mut s).len(), 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(bars(&mut s).len(), 2, "removing is one undo step");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(bars(&mut s).len(), 1);
}

#[test]
fn the_extent_follows_the_sequence_frame() {
    let mut s = demo();
    s.execute("framing.addBar", json!({"ratio": 2.35})).unwrap();
    let r = s.execute("framing.inspect", json!({})).unwrap();
    let q = s.active_sequence().unwrap();
    let frame = q.settings.width as f64 / q.settings.height as f64;
    let want = (1.0 - frame / 2.35) / 2.0;
    assert!((r["extent"]["vertical"].as_f64().unwrap() - want).abs() < 1e-4, "{r}");
}

#[test]
fn bad_parameters_are_refused_and_change_nothing() {
    let mut s = demo();
    let id = s.execute("framing.addBar", json!({"ratio": 2.35})).unwrap()["bar"].as_u64().unwrap();
    let before = s.project.to_json();
    for (cmd, params) in [
        ("framing.addBar", json!({})),
        ("framing.addBar", json!({"ratio": "wide"})),
        ("framing.addBar", json!({"ratio": -1})),
        ("framing.addBar", json!({"ratio": true})),
        ("framing.addBar", json!({"preset": "9:7:3"})),
        ("framing.addBar", json!({"ratio": 2.0, "color": "red"})),
        ("framing.setBar", json!({})),
        ("framing.setBar", json!({"bar": 999, "enabled": false})),
        ("framing.setBar", json!({"bar": id, "color": [1, 2]})),
        ("framing.removeBar", json!({"bar": 999})),
        ("framing.setTimecode", json!({"position": "middle"})),
        ("framing.setTimecode", json!({"color": 5})),
    ] {
        assert!(s.execute(cmd, params.clone()).is_err(), "{cmd} {params}");
    }
    assert_eq!(s.project.to_json(), before, "nothing changed, no undo step");
    // hostile numbers are clamped, not trusted
    s.execute("framing.setBar", json!({"bar": id, "ratio": 1.0e9})).unwrap();
    assert!(bars(&mut s)[0]["ratio"].as_f64().unwrap() <= 6.0);
    s.execute("framing.setTimecode", json!({"size": 1.0e9})).unwrap();
    assert!(s.execute("framing.inspect", json!({})).unwrap()["timecode"]["size"].as_f64().unwrap() <= 300.0);
}

#[test]
fn the_timecode_settings_are_kept() {
    let mut s = demo();
    s.execute("framing.setTimecode", json!({"enabled": true, "position": "topRight", "insideBars": false, "size": 40, "color": "#ffcc00", "background": true}))
        .unwrap();
    let t = s.execute("framing.inspect", json!({})).unwrap()["timecode"].clone();
    assert_eq!(t["enabled"], true);
    assert_eq!(t["position"], "topRight");
    assert_eq!(t["insideBars"], false);
    assert_eq!(t["size"], 40.0);
    assert_eq!(t["color"], json!([255, 204, 0, 255]));
    assert_eq!(t["background"], true);
}

#[test]
fn a_saved_project_keeps_its_framing() {
    let mut s = demo();
    s.execute("framing.addBar", json!({"ratio": 2.35, "color": "#101010"})).unwrap();
    s.execute("framing.setTimecode", json!({"enabled": true})).unwrap();
    let json = s.project.to_json();
    let reopened = filmcraft_project::Project::from_json(&json).unwrap();
    assert_eq!(&reopened, &*s.project);
}

#[test]
fn an_exported_frame_has_the_bars() {
    let dir = std::env::temp_dir().join(format!("fc-framing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = demo();
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width, q.settings.height)).unwrap();
    s.execute("framing.addBar", json!({"ratio": 2.35, "color": "#00ff00"})).unwrap();
    let path = dir.join("f.png");
    s.execute("file.exportFrame", json!({"target": "program", "path": path.to_string_lossy()})).unwrap();
    let img = image::load_from_memory(&std::fs::read(&path).unwrap()).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (w, h));
    assert_eq!(img.get_pixel(w / 2, 0).0, [0, 255, 0, 255], "the first line is the green bar");
    assert_eq!(img.get_pixel(w / 2, h - 1).0, [0, 255, 0, 255]);
    assert_ne!(img.get_pixel(w / 2, h / 2).0, [0, 255, 0, 255], "the middle is the picture");
    s.execute("framing.setVisible", json!({"visible": false})).unwrap();
    s.execute("file.exportFrame", json!({"target": "program", "path": path.to_string_lossy()})).unwrap();
    let img = image::load_from_memory(&std::fs::read(&path).unwrap()).unwrap().to_rgba8();
    assert_ne!(img.get_pixel(w / 2, 0).0, [0, 255, 0, 255], "the eye is off");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn captions_can_be_set_to_sit_in_or_above_the_bars() {
    let mut s = demo();
    s.execute("captions.newTrack", json!({})).unwrap();
    s.execute("captions.add", json!({"text": "Under the bars", "seconds": 0, "durationSeconds": 2})).unwrap();
    s.execute("framing.addBar", json!({"ratio": 2.35})).unwrap();
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width as usize, q.settings.height as usize)).unwrap();
    let bar = {
        let q = s.project.sequence(seq).unwrap();
        (q.framing.extent(w as f32 / h as f32).vertical * h as f32).round() as i32
    };
    let y_of = |s: &Session| {
        let q = s.project.sequence(seq).unwrap();
        let o = filmcraft_render::caption_overlays(q, filmcraft_time::Tick::ZERO, w, h);
        (o[0].y, o[0].h as i32)
    };
    let (free_y, _) = y_of(&s);
    s.execute("captions.setStyle", json!({"framing": "insideBars"})).unwrap();
    let (y, oh) = y_of(&s);
    assert!(y >= h as i32 - bar && y + oh <= h as i32, "in the bottom bar: y {y} h {oh} bar {bar}");
    s.execute("captions.setStyle", json!({"framing": "aboveBars"})).unwrap();
    let (y, oh) = y_of(&s);
    assert!(y + oh <= h as i32 - bar, "above the bar: ends at {} bar starts {}", y + oh, h as i32 - bar);
    s.execute("captions.setStyle", json!({"framing": "free"})).unwrap();
    assert_eq!(y_of(&s).0, free_y);
    // the up and down distance (margin) still places free captions
    s.execute("captions.setStyle", json!({"margin": 0.3})).unwrap();
    assert!(y_of(&s).0 < free_y, "a bigger margin moves bottom captions up");
    assert!(s.execute("captions.setStyle", json!({"framing": "sideways"})).is_err());
}
