use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn info(s: &mut Session) -> serde_json::Value {
    s.execute("framing.inspect", json!({})).unwrap()
}

#[test]
fn the_bars_start_off_on_2_35_and_are_switched_and_changed_with_undo() {
    let mut s = demo();
    let i = info(&mut s);
    assert_eq!(i["bar"]["enabled"], false, "nothing is drawn until it is switched on");
    assert_eq!(i["bar"]["name"], "2.35:1", "the dropdown starts on 2.35:1");
    assert_eq!(i["bar"]["color"], json!([0, 0, 0, 255]));
    assert_eq!(i["extent"]["vertical"], 0.0);

    s.execute("framing.setBar", json!({"enabled": true})).unwrap();
    assert!(info(&mut s)["extent"]["vertical"].as_f64().unwrap() > 0.0);
    s.execute("framing.setBar", json!({"preset": "1.85:1"})).unwrap();
    assert_eq!(info(&mut s)["bar"]["name"], "1.85:1", "a new ratio replaces the old one");
    s.execute("framing.setBar", json!({"ratio": "16:9", "color": "#ff000080"})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["bar"]["name"], "1.78:1");
    assert_eq!(i["bar"]["color"], json!([255, 0, 0, 128]));

    s.execute("framing.setBar", json!({"enabled": false})).unwrap();
    assert_eq!(info(&mut s)["extent"]["vertical"], 0.0);
    assert_eq!(info(&mut s)["bar"]["name"], "1.78:1", "the ratio is kept while the bars are off");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(info(&mut s)["bar"]["enabled"], true, "switching off is one undo step");
    s.execute("framing.setVisible", json!({})).unwrap();
    assert_eq!(info(&mut s)["visible"], false, "no parameter toggles the eye");
}

#[test]
fn colour_edits_are_one_undo_step() {
    let mut s = demo();
    s.execute("framing.setBar", json!({"enabled": true})).unwrap();
    let steps = s.history.undo.len();
    for c in ["#101010", "#202020", "#303030"] {
        s.execute("framing.setBar", json!({"color": c})).unwrap();
    }
    assert_eq!(s.history.undo.len(), steps + 1, "dragging through colours is one step");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(info(&mut s)["bar"]["color"], json!([0, 0, 0, 255]));
}

#[test]
fn the_extent_follows_the_sequence_frame() {
    let mut s = demo();
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35})).unwrap();
    let r = info(&mut s);
    let q = s.active_sequence().unwrap();
    let frame = q.settings.width as f64 / q.settings.height as f64;
    let want = (1.0 - frame / 2.35) / 2.0;
    assert!((r["extent"]["vertical"].as_f64().unwrap() - want).abs() < 1e-4, "{r}");
}

#[test]
fn bad_parameters_are_refused_and_change_nothing() {
    let mut s = demo();
    let before = s.project.to_json();
    for (cmd, params) in [
        ("framing.setBar", json!({})),
        ("framing.setBar", json!({"ratio": "wide"})),
        ("framing.setBar", json!({"ratio": -1})),
        ("framing.setBar", json!({"ratio": true})),
        ("framing.setBar", json!({"preset": "9:7:3"})),
        ("framing.setBar", json!({"color": "red"})),
        ("framing.setBar", json!({"color": [1, 2]})),
        ("framing.setTimecode", json!({"position": "middle"})),
        ("framing.setTimecode", json!({"color": 5})),
    ] {
        assert!(s.execute(cmd, params.clone()).is_err(), "{cmd} {params}");
    }
    assert_eq!(s.project.to_json(), before, "nothing changed, no undo step");
    // hostile numbers are clamped, not trusted
    s.execute("framing.setBar", json!({"ratio": 1.0e9})).unwrap();
    assert!(info(&mut s)["bar"]["ratio"].as_f64().unwrap() <= 6.0);
    s.execute("framing.setTimecode", json!({"size": 1.0e9})).unwrap();
    assert!(info(&mut s)["timecode"]["size"].as_f64().unwrap() <= 300.0);
}

#[test]
fn the_timecode_settings_are_kept() {
    let mut s = demo();
    s.execute("framing.setTimecode", json!({"enabled": true, "position": "topRight", "insideBars": false, "size": 40, "color": "#ffcc00", "background": true}))
        .unwrap();
    let t = info(&mut s)["timecode"].clone();
    assert_eq!(t["enabled"], true);
    assert_eq!(t["position"], "topRight");
    assert_eq!(t["insideBars"], false);
    assert_eq!(t["size"], 40.0);
    assert_eq!(t["color"], json!([255, 204, 0, 255]));
    assert_eq!(t["background"], true);
}

#[test]
fn a_saved_project_keeps_its_framing_even_with_the_bars_off() {
    let mut s = demo();
    s.execute("framing.setBar", json!({"preset": "2.39:1", "color": "#101010"})).unwrap();
    s.execute("framing.setTimecode", json!({"enabled": true})).unwrap();
    let reopened = filmcraft_project::Project::from_json(&s.project.to_json()).unwrap();
    assert_eq!(&reopened, &*s.project);
    let q = reopened.sequence(s.state.active_sequence.unwrap()).unwrap();
    assert_eq!(q.framing.bar.name(), "2.39:1");
    assert!(!q.framing.bar.enabled);
}

#[test]
fn an_exported_frame_has_the_bars() {
    let dir = std::env::temp_dir().join(format!("fc-framing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = demo();
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width, q.settings.height)).unwrap();
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35, "color": "#00ff00"})).unwrap();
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
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35})).unwrap();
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

fn scene_overlay_rows(s: &Session, seconds: f64) -> Option<(i32, i32)> {
    let seq = s.state.active_sequence.unwrap();
    let q = s.project.sequence(seq).unwrap();
    let (w, h) = (q.settings.width as usize, q.settings.height as usize);
    let t = filmcraft_time::Tick::from_seconds_f64(seconds);
    filmcraft_render::scene_label_overlays(q, t, w, h).first().map(|o| (o.y, o.h as i32))
}

#[test]
fn scene_labels_are_named_spans_drawn_in_the_top_bar_and_kept_out_of_captions() {
    let mut s = demo();
    let length = s.active_sequence().unwrap().duration();
    s.execute("captions.newTrack", json!({})).unwrap();
    s.execute("captions.add", json!({"text": "A caption", "seconds": 0, "durationSeconds": 2})).unwrap();
    // no scene label track until the first label; it is then made, on top of the caption tracks
    assert!(s.active_sequence().unwrap().caption_tracks.iter().all(|t| !t.is_scene_labels()));
    s.execute("scenes.add", json!({"text": "Scene 1 - Kitchen", "seconds": 0, "durationSeconds": 3})).unwrap();
    let scenes = s.active_sequence().unwrap().caption_tracks[0].id.0;
    assert!(s.active_sequence().unwrap().caption_tracks[0].is_scene_labels());
    assert_eq!(s.state.caption_selection.len(), 1, "the new label is selected for the editor");
    // a command that names no track still means the captions
    assert_eq!(s.active_sequence().unwrap().default_caption_track().unwrap().role, filmcraft_project::CaptionRole::Captions);
    s.execute("scenes.add", json!({"text": "Scene 2 - Garden", "seconds": 5, "durationSeconds": 3})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks.iter().filter(|t| t.is_scene_labels()).count(), 1, "one scene track");
    // a label cannot start inside another, and one with no text is named for its place
    assert!(s.execute("scenes.add", json!({"seconds": 1})).is_err());
    s.execute("scenes.add", json!({"seconds": 9})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions[2].text, "Scene 3");
    s.execute("captions.delete", json!({"caption": s.state.caption_selection[0].0})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions.len(), 2, "a label is deleted on its own");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions.len(), 3, "and the delete is one undo step");
    s.execute("captions.delete", json!({"caption": s.active_sequence().unwrap().caption_tracks[0].captions[2].id.0})).unwrap();
    // a captions command with no track still finds the captions, not the scene track
    s.execute("captions.add", json!({"text": "Second caption", "seconds": 6, "durationSeconds": 1})).unwrap();
    assert!(s.active_sequence().unwrap().caption_tracks[0].captions.iter().all(|c| c.text.starts_with("Scene")));
    assert!(s.active_sequence().unwrap().caption_tracks[1].captions.iter().any(|c| c.text == "Second caption"), "the caption did not land on the scene track");

    // different names at different times, nothing between them
    assert!(scene_overlay_rows(&s, 1.0).is_some());
    assert!(scene_overlay_rows(&s, 4.0).is_none());
    assert!(scene_overlay_rows(&s, 6.0).is_some());

    // in the top bar once the bars are on, and the labels never lengthen the sequence
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35})).unwrap();
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width as usize, q.settings.height as usize)).unwrap();
    let bar = (s.project.sequence(seq).unwrap().framing.extent(w as f32 / h as f32).vertical * h as f32).round() as i32;
    let (y, oh) = scene_overlay_rows(&s, 1.0).unwrap();
    assert!(y >= 0 && y + oh <= bar, "inside the top bar: y {y} h {oh} bar {bar}");
    s.execute("captions.add", json!({"track": scenes, "text": "Way after the end", "seconds": 500, "durationSeconds": 3})).unwrap();
    assert_eq!(s.active_sequence().unwrap().duration(), length);

    // the picture overlays draw them with the framing, not with the captions
    let q = s.project.sequence(seq).unwrap();
    let drawn = |framing, captions| {
        filmcraft_render::picture_overlays(
            q,
            filmcraft_time::Tick::from_seconds_f64(1.0),
            w,
            h,
            filmcraft_render::RenderOptions { framing, captions, ..Default::default() },
        )
        .len()
    };
    assert!(drawn(true, false) > drawn(false, false), "scene labels come with the framing");
    assert!(drawn(true, true) > drawn(true, false), "the captions come with the captions");
    assert_eq!(drawn(false, false), 0);

    // not a caption file: the sidecar and Export Captions use the real captions
    let dir = std::env::temp_dir().join(format!("fc-scenes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("c.srt");
    s.execute("captions.export", json!({"path": path.to_string_lossy()})).unwrap();
    let srt = std::fs::read_to_string(&path).unwrap();
    assert!(srt.contains("A caption") && !srt.contains("Scene 1"), "{srt}");
    let _ = std::fs::remove_dir_all(dir);

    // the role is kept in the project file
    let reopened = filmcraft_project::Project::from_json(&s.project.to_json()).unwrap();
    assert_eq!(&reopened, &*s.project);
    assert!(reopened.sequence(seq).unwrap().caption_tracks[0].is_scene_labels());
}

#[test]
fn a_scene_label_can_have_its_own_font_colour_and_place() {
    let mut s = demo();
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35})).unwrap();
    s.execute("scenes.add", json!({"text": "ONE", "seconds": 0, "durationSeconds": 3})).unwrap();
    s.execute("scenes.add", json!({"text": "TWO", "seconds": 4, "durationSeconds": 3})).unwrap();
    let (first, second) = {
        let t = &s.active_sequence().unwrap().caption_tracks[0];
        (t.captions[0].id.0, t.captions[1].id.0)
    };
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width as usize, q.settings.height as usize)).unwrap();
    let overlay = |s: &Session, secs: f64| {
        let q = s.project.sequence(seq).unwrap();
        filmcraft_render::scene_label_overlays(q, filmcraft_time::Tick::from_seconds_f64(secs), w, h).into_iter().next().unwrap()
    };
    let (plain_y, plain_h) = {
        let o = overlay(&s, 1.0);
        (o.y, o.h as i32)
    };
    let bar = (s.project.sequence(seq).unwrap().framing.extent(w as f32 / h as f32).vertical * h as f32).round() as i32;
    assert!(plain_y + plain_h <= bar, "in the top bar to begin with");

    // the first label alone moves to the bottom bar, in red
    s.execute("captions.setCaptionStyle", json!({"caption": first, "anchor": "bottom", "color": "#ff0000", "size": 80})).unwrap();
    let o = overlay(&s, 1.0);
    assert!(o.y >= h as i32 - bar, "the label sits in the bottom bar: y {} bar {bar}", o.y);
    assert!(o.px.as_chunks::<4>().0.iter().any(|p| p[3] > 0.99 && p[0] > 0.9 && p[1] < 0.1), "red text");
    assert_eq!(overlay(&s, 5.0).y, plain_y, "the other label keeps the track's look");
    assert!(overlay(&s, 1.0).h as i32 > plain_h, "and a larger size is a taller label");

    // a font of its own, then back to the track's, field by field and all at once
    s.execute("captions.setCaptionStyle", json!({"caption": first, "font": "Georgia"})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions[0].style.font.as_deref(), Some("Georgia"));
    s.execute("captions.setCaptionStyle", json!({"caption": first, "font": null})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions[0].style.font, None);
    s.execute("captions.setCaptionStyle", json!({"caption": first, "reset": true})).unwrap();
    assert!(s.active_sequence().unwrap().caption_tracks[0].captions[0].style.is_empty());
    assert_eq!(overlay(&s, 1.0).y, plain_y);

    // dragging a value is one undo step; the selection is the default target; bad values are refused
    let steps = s.history.undo.len();
    for size in [50, 60, 70] {
        s.execute("captions.setCaptionStyle", json!({"caption": second, "size": size})).unwrap();
    }
    assert_eq!(s.history.undo.len(), steps + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active_sequence().unwrap().caption_tracks[0].captions[1].style.size.is_none());
    s.execute("captions.select", json!({"captions": [second]})).unwrap();
    s.execute("captions.setCaptionStyle", json!({"margin": 0.2})).unwrap();
    assert_eq!(s.active_sequence().unwrap().caption_tracks[0].captions[1].style.margin, Some(0.2));
    let before = s.project.to_json();
    for p in [json!({"caption": second, "color": "red"}), json!({"caption": second, "anchor": "left"}), json!({"caption": second, "size": "big"})] {
        assert!(s.execute("captions.setCaptionStyle", p.clone()).is_err(), "{p}");
    }
    assert_eq!(s.project.to_json(), before);
    // the look is saved with the project and carried by a split
    let reopened = filmcraft_project::Project::from_json(&s.project.to_json()).unwrap();
    assert_eq!(&reopened, &*s.project);
}
