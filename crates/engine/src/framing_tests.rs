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
fn scene_labels_are_named_spans_drawn_in_the_bottom_bar_and_kept_out_of_captions() {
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

    // in the bottom bar once the bars are on, and the labels never lengthen the sequence
    s.execute("framing.setBar", json!({"enabled": true, "ratio": 2.35})).unwrap();
    let seq = s.state.active_sequence.unwrap();
    let (w, h) = s.project.sequence(seq).map(|q| (q.settings.width as usize, q.settings.height as usize)).unwrap();
    let bar = (s.project.sequence(seq).unwrap().framing.extent(w as f32 / h as f32).vertical * h as f32).round() as i32;
    let (y, oh) = scene_overlay_rows(&s, 1.0).unwrap();
    assert!(y >= h as i32 - bar && y + oh <= h as i32, "inside the bottom bar: y {y} h {oh} bar {bar}");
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
    assert!(plain_y >= h as i32 - bar && plain_y + plain_h <= h as i32, "in the bottom bar to begin with");

    // the first label alone moves to the top bar, in red
    s.execute("captions.setCaptionStyle", json!({"caption": first, "anchor": "top", "color": "#ff0000", "size": 80})).unwrap();
    let o = overlay(&s, 1.0);
    assert!(o.y + o.h as i32 <= bar, "the label sits in the top bar: y {} bar {bar}", o.y);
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

/// The timecode on the demo sequence's frame, as drawn.
fn timecode_picture(s: &Session) -> filmcraft_captions::burn::Overlay {
    let q = s.active_sequence().unwrap();
    filmcraft_render::framing::timecode_overlay(q, filmcraft_time::Tick::ZERO, q.settings.width as usize, q.settings.height as usize).unwrap()
}

fn peak_alpha(o: &filmcraft_captions::burn::Overlay) -> f32 {
    o.px.chunks(4).map(|p| p[3]).fold(0.0f32, f32::max)
}

/// The timecode has what a clip has: Position, Scale, Rotation and Opacity (Motion and Opacity), and a font to pick.
#[test]
fn the_timecode_is_moved_scaled_turned_and_faded_like_a_clip() {
    let mut s = demo();
    s.execute("framing.setTimecode", json!({"enabled": true})).unwrap();
    let plain = timecode_picture(&s);
    let (frame_w, frame_h) = {
        let q = s.active_sequence().unwrap();
        (q.settings.width as f32, q.settings.height as f32)
    };

    // position: moved by a share of the frame, from where the corner put it
    s.execute("framing.setTimecode", json!({"offset": [0.1, -0.2]})).unwrap();
    let moved = timecode_picture(&s);
    assert_eq!((moved.x - plain.x, moved.y - plain.y), ((0.1 * frame_w).round() as i32, (-0.2 * frame_h).round() as i32));
    assert_eq!((moved.w, moved.h), (plain.w, plain.h), "moving does not resample it");
    // picking a corner puts it there, not there plus the move
    s.execute("framing.setTimecode", json!({"position": "bottomRight"})).unwrap();
    assert_eq!(timecode_picture(&s).x, plain.x);
    assert_eq!(info(&mut s)["timecode"]["motion"]["offset"], json!([0.0, 0.0]));

    // scale grows it about its middle
    s.execute("framing.setTimecode", json!({"scale": 200})).unwrap();
    let big = timecode_picture(&s);
    assert!((big.w as f32 / plain.w as f32 - 2.0).abs() < 0.05 && (big.h as f32 / plain.h as f32 - 2.0).abs() < 0.05);
    let (mid_a, mid_b) = (plain.x as f32 + plain.w as f32 / 2.0, big.x as f32 + big.w as f32 / 2.0);
    assert!((mid_a - mid_b).abs() <= 1.0, "scaled about its middle: {mid_a} {mid_b}");

    // rotation turns it: a quarter turn swaps its width and height
    s.execute("framing.setTimecode", json!({"scale": 100, "rotation": 90})).unwrap();
    let turned = timecode_picture(&s);
    assert!(
        (turned.w as i32 - plain.h as i32).abs() <= 2 && (turned.h as i32 - plain.w as i32).abs() <= 2,
        "{}x{} from {}x{}",
        turned.w,
        turned.h,
        plain.w,
        plain.h
    );
    assert!(peak_alpha(&turned) > 0.9, "the text is still there");

    // opacity fades it
    s.execute("framing.setTimecode", json!({"rotation": 0, "opacity": 50})).unwrap();
    let faded = timecode_picture(&s);
    assert!((peak_alpha(&faded) - peak_alpha(&plain) * 0.5).abs() < 0.02, "{} of {}", peak_alpha(&faded), peak_alpha(&plain));

    // the font and the outline are picked as for captions
    s.execute("framing.setTimecode", json!({"opacity": 100, "font": "Inter", "outline": 3, "outlineColor": "#ff0000"})).unwrap();
    let t = info(&mut s)["timecode"].clone();
    assert_eq!((t["font"].clone(), t["outline"].clone(), t["outlineColor"].clone()), (json!("Inter"), json!(3.0), json!([255, 0, 0, 255])));
    let outlined = timecode_picture(&s);
    assert!(outlined.px.chunks(4).any(|p| p[0] > p[1] * 2.0 && p[3] > 0.5), "a red ring round the text");

    // one drag is one undo step; going back to the defaults is one reset
    let steps = s.history.undo.len();
    for v in [110, 120, 130] {
        s.execute("framing.setTimecode", json!({"scale": v})).unwrap();
    }
    assert_eq!(s.history.undo.len(), steps + 1);
    s.execute("framing.setTimecode", json!({"resetMotion": true})).unwrap();
    assert_eq!(info(&mut s)["timecode"]["motion"], json!({"offset": [0.0, 0.0], "scale": 100.0, "rotation": 0.0, "opacity": 100.0}));
    // a hostile number is refused or kept inside what can be drawn
    assert!(s.execute("framing.setTimecode", json!({"scale": "big"})).is_err());
    s.execute("framing.setTimecode", json!({"scale": 1.0e12, "offset": [1.0e12, -1.0e12]})).unwrap();
    let m = info(&mut s)["timecode"]["motion"].clone();
    assert_eq!((m["scale"].clone(), m["offset"].clone()), (json!(1000.0), json!([2.0, -2.0])));
}

/// A scene label gets the same: its Motion and Opacity are its own, over the track's.
#[test]
fn a_scene_label_is_moved_scaled_turned_and_faded_on_its_own() {
    let mut s = demo();
    s.execute("playhead.set", json!({"seconds": 1.0})).unwrap();
    s.execute("scenes.add", json!({})).unwrap();
    s.execute("playhead.set", json!({"seconds": 8.0})).unwrap();
    s.execute("scenes.add", json!({})).unwrap();
    let ids: Vec<u64> = {
        let q = s.active_sequence().unwrap();
        q.caption_tracks.iter().filter(|t| t.is_scene_labels()).flat_map(|t| t.captions.iter().map(|c| c.id.0)).collect()
    };
    assert_eq!(ids.len(), 2);
    let first = ids[0];
    let at = |s: &Session, secs: f64| {
        let q = s.active_sequence().unwrap();
        let t = q.settings.frame_rate.snap(filmcraft_time::Tick::from_seconds_f64(secs));
        filmcraft_render::scene_label_overlays(q, t, q.settings.width as usize, q.settings.height as usize).into_iter().next().unwrap()
    };
    let (a0, b0) = (at(&s, 2.0), at(&s, 9.0));
    s.execute("captions.setCaptionStyle", json!({"caption": first, "offset": [0.0, -0.25], "scale": 150, "opacity": 40})).unwrap();
    let a1 = at(&s, 2.0);
    assert!(a1.y < a0.y, "moved up");
    assert!(a1.w > a0.w, "larger");
    assert!(peak_alpha(&a1) < peak_alpha(&a0) * 0.5, "faded");
    // the other label is untouched
    let b1 = at(&s, 9.0);
    assert_eq!((b1.x, b1.y, b1.w, b1.h), (b0.x, b0.y, b0.w, b0.h));
    // back to the track's: the same picture it began as
    s.execute("captions.setCaptionStyle", json!({"caption": first, "offset": null, "scale": null, "opacity": null})).unwrap();
    assert_eq!(at(&s, 2.0), a0);
    // a turn
    s.execute("captions.setCaptionStyle", json!({"caption": first, "rotation": 45})).unwrap();
    let turned = at(&s, 2.0);
    assert!(turned.h > a0.h * 2, "a 45 degree turn of a wide label is taller");
    assert!(s.execute("captions.setCaptionStyle", json!({"caption": first, "scale": "x"})).is_err());
}

/// What is saved: the motion of the timecode round-trips through the project file; a file without it opens neutral.
#[test]
fn the_motion_of_the_timecode_is_saved_with_the_project() {
    let mut s = demo();
    s.execute("framing.setTimecode", json!({"enabled": true, "offset": [0.05, 0.0], "rotation": 10, "font": "Inter"})).unwrap();
    let dir = std::env::temp_dir().join(format!("filmcraft-motion-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.fcproj").to_string_lossy().to_string();
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    let mut t = Session::default();
    t.execute("file.open", json!({"path": path})).unwrap();
    let m = info(&mut t)["timecode"].clone();
    assert!((m["motion"]["offset"][0].as_f64().unwrap() - 0.05).abs() < 1e-6 && m["motion"]["offset"][1] == json!(0.0));
    assert_eq!((m["motion"]["rotation"].clone(), m["font"].clone()), (json!(10.0), json!("Inter")));
    // a project written before the motion existed has none of it, and opens as it was
    let old: filmcraft_project::FramingTimecode = serde_json::from_value(json!({"enabled": true, "size": 30.0})).unwrap();
    assert!(old.motion.is_neutral() && old.font == filmcraft_project::TIMECODE_FONT && old.outline == 0.0);
    // numbers from a file are not trusted
    let wild = filmcraft_project::OverlayMotion { offset: [f32::NAN, 1.0e30], scale: f32::INFINITY, rotation: f32::NAN, opacity: -5.0 }.checked();
    assert_eq!(wild, filmcraft_project::OverlayMotion { offset: [0.0, 2.0], scale: 100.0, rotation: 0.0, opacity: 0.0 });
    let _ = std::fs::remove_dir_all(&dir);
}

/// The timecode is a track of its own with its own eye, and the timecode and the scene labels start out as a pair: both at the
/// bottom, the scene label on the left and the timecode on the right, in Arial and the same size.
#[test]
fn the_timecode_is_its_own_track_and_it_and_the_scene_labels_start_as_a_pair() {
    let mut s = demo();
    let tc = filmcraft_project::FramingTimecode::default();
    assert_eq!(
        (tc.position, tc.font.as_str(), tc.size, tc.visible),
        (filmcraft_project::TimecodePosition::BottomRight, "Arial", filmcraft_project::OVERLAY_SIZE, true)
    );
    s.execute("scenes.add", json!({"seconds": 1, "durationSeconds": 3, "text": "Scene 1"})).unwrap();
    let style = s.active_sequence().unwrap().caption_tracks[0].style.clone();
    assert_eq!((style.font.as_str(), style.size), (tc.font.as_str(), tc.size), "the same font and size");
    assert_eq!((style.anchor, style.align), (filmcraft_project::CaptionAnchor::Bottom, filmcraft_project::CaptionAlign::Left));

    s.execute("framing.setTimecode", json!({"enabled": true})).unwrap();
    let (w, h) = {
        let q = s.active_sequence().unwrap();
        (q.settings.width as i32, q.settings.height as i32)
    };
    let seq = s.state.active_sequence.unwrap();
    let t1 = filmcraft_time::Tick::from_seconds_f64(2.0);
    let timecode = timecode_picture(&s);
    let scene = filmcraft_render::scene_label_overlays(s.project.sequence(seq).unwrap(), t1, w as usize, h as usize).into_iter().next().expect("the label");
    assert!(scene.x + scene.w as i32 / 2 < w / 2 && timecode.x + timecode.w as i32 / 2 > w / 2, "the label on the left, the timecode on the right");
    let (mid_scene, mid_tc) = (scene.y + scene.h as i32 / 2, timecode.y + timecode.h as i32 / 2);
    assert!(mid_scene > h * 3 / 4 && mid_tc > h * 3 / 4, "both at the bottom");
    assert!((mid_scene - mid_tc).abs() <= h / 80, "and level with each other: {mid_scene} and {mid_tc}");

    // the Framing track's eye is for the bars, the Timecode track's for the timecode
    let drawn = |s: &Session| {
        let q = s.active_sequence().unwrap();
        filmcraft_render::framing::framing_overlays(q, filmcraft_time::Tick::ZERO, 1920, 1080).len()
    };
    s.execute("framing.setBar", json!({"enabled": true})).unwrap();
    assert_eq!(drawn(&s), 3, "two bars and the timecode");
    s.execute("framing.setVisible", json!({"visible": false})).unwrap();
    assert_eq!(drawn(&s), 1, "the Framing eye hides the bars and leaves the timecode");
    s.execute("framing.setVisible", json!({"visible": true})).unwrap();
    s.execute("framing.setTimecode", json!({"visible": false})).unwrap();
    assert_eq!(drawn(&s), 2, "the Timecode eye hides the timecode and leaves the bars");
    assert_eq!(info(&mut s)["timecodeVisible"], json!(false));
    assert_eq!(info(&mut s)["timecode"]["enabled"], json!(true), "hidden is not off");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(drawn(&s), 3, "and the eye is one undo step");
}

/// The burned-in timecode stays where it is while it counts.
#[test]
fn the_timecode_does_not_move_as_it_counts() {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let q = s.active_sequence().unwrap();
    let mut q = q.clone();
    let dur = q.settings.frame_rate.frame_duration();
    for font in ["Arial", "Inter"] {
        q.framing.timecode.font = font.into();
        let place = |k: i64| {
            let o = filmcraft_render::framing::timecode_overlay(&q, filmcraft_time::Tick(dur.0 * k), 1920, 1080).unwrap();
            (o.x, o.y, o.w, o.h)
        };
        let first = place(0);
        for k in 1..400 {
            assert_eq!(place(k), first, "{font}: frame {k}");
        }
    }
}
