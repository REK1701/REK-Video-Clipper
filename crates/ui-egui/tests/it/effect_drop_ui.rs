//! An effect dragged from the Effects panel onto a selected clip goes on every selected clip of its kind: a video effect
//! on the selected video clips and adjustment layers, an audio effect on the selected audio clips. Dropped on a clip
//! that is not selected, it goes on that clip only.
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::{ClipId, EffectKind, TrackKind};
use filmcraft_ui_egui::FilmcraftApp;
use serde_json::json;

fn step(h: &mut Harness<'static, FilmcraftApp>) {
    let ctx = h.ctx.clone();
    let mut raw = std::mem::take(h.input_mut());
    eframe::App::raw_input_hook(h.state_mut(), &ctx, &mut raw);
    *h.input_mut() = raw;
    ctx.request_repaint();
    h.step();
}

fn pointer(h: &mut Harness<'static, FilmcraftApp>, pos: Pos2, pressed: Option<bool>) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    if pressed == Some(true) {
        step(h);
    }
    if let Some(pressed) = pressed {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    step(h);
}

fn rect(h: &Harness<'static, FilmcraftApp>, id: &str) -> Rect {
    let [x, y, w, height] = h.state().auto.elements.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("missing {id}")).rect;
    Rect::from_min_size(pos2(x, y), vec2(w, height))
}

/// Three A/V clips end to end on V1/A1 and an adjustment layer on V2.
fn harness() -> Harness<'static, FilmcraftApp> {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.execute("file.newSequence", json!({"name": "Effect drops", "fps": 24, "video": 2, "audio": 1})).unwrap();
    let rate = s.sequence_rate();
    for at in [0, 48, 96] {
        s.execute("timeline.place", json!({"item": 5, "time": rate.tick_of(at).0, "duration": rate.tick_of(48).0})).unwrap();
    }
    let adj = s.execute("file.newAdjustmentLayer", json!({"seconds": 2})).unwrap()["item"].as_u64().unwrap();
    let v2 = s.active_sequence().unwrap().tracks(TrackKind::Video)[1].id.0;
    s.execute("timeline.place", json!({"item": adj, "time": 0, "track": v2})).unwrap();
    let mut app = FilmcraftApp::new(s);
    app.set_workspace("Effects");
    let mut builder = Harness::builder().with_size(vec2(1600.0, 980.0)).with_max_steps(10_000);
    if std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").is_some() {
        builder = builder.wgpu();
    }
    let mut h = builder.build_eframe(move |_cc| app);
    for _ in 0..4 {
        step(&mut h);
    }
    h.state_mut().ui.timeline.pps = 40.0;
    h.state_mut().ui.timeline.target_pps = 40.0;
    h.state_mut().ui.timeline.fit_pending = false;
    step(&mut h);
    h
}

fn clips(h: &Harness<'static, FilmcraftApp>, kind: TrackKind, track: usize) -> Vec<ClipId> {
    h.state().session.active_sequence().unwrap().tracks(kind)[track].items.iter().map(|i| i.id).collect()
}

fn has(h: &Harness<'static, FilmcraftApp>, clip: ClipId, effect: &str) -> bool {
    let seq = h.state().session.active_sequence().unwrap();
    seq.find_item(clip).unwrap().1.effects.iter().any(|e| e.effect == effect)
}

/// Drag `effect` from the Effects panel onto `clip`; returns the clips outlined as drop targets just before release.
fn drop_on(h: &mut Harness<'static, FilmcraftApp>, effect: &str, name: &str, clip: ClipId) -> Vec<String> {
    h.state_mut().ui.effects_search = name.to_string();
    step(h);
    step(h);
    let from = rect(h, &format!("effects.item.{effect}")).center();
    let to = rect(h, &format!("timeline.clip.{}", clip.0)).center();
    pointer(h, from, Some(true));
    pointer(h, from + vec2(0.0, 10.0), None);
    pointer(h, to, None);
    pointer(h, to, None);
    let mut outlined: Vec<String> =
        h.state().auto.elements.iter().filter_map(|e| e.id.strip_prefix("timeline.effectDropTarget.").map(str::to_string)).collect();
    outlined.sort();
    if let Some(dir) = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        h.render().unwrap().save(dir.join(format!("effect-drop-{effect}-{}.png", outlined.len()))).unwrap();
    }
    pointer(h, to, Some(false));
    step(h);
    outlined
}

fn sorted(ids: &[ClipId]) -> Vec<String> {
    let mut v: Vec<String> = ids.iter().map(|c| c.0.to_string()).collect();
    v.sort();
    v
}

#[test]
fn an_effect_dropped_on_a_selected_clip_goes_on_every_selected_clip_of_its_kind() {
    let mut h = harness();
    let v1 = clips(&h, TrackKind::Video, 0);
    let adj = clips(&h, TrackKind::Video, 1)[0];
    let a1 = clips(&h, TrackKind::Audio, 0);
    assert_eq!((v1.len(), a1.len()), (3, 3));
    // the first two clips (picture and sound) and the adjustment layer are selected; the third clip is not
    let selection = vec![v1[0], v1[1], a1[0], a1[1], adj];
    h.state_mut().session.state.selection = selection.clone();
    step(&mut h);

    // a video effect: every selected clip on a video track, the adjustment layer included
    let before = h.state().session.project.to_json();
    let outlined = drop_on(&mut h, "gaussian_blur", "Gaussian Blur", v1[1]);
    assert_eq!(outlined, sorted(&[v1[0], v1[1], adj]), "the clips it will go on are outlined while dragging");
    for c in [v1[0], v1[1], adj] {
        assert!(has(&h, c, "gaussian_blur"), "selected video clip {c:?} got the effect");
    }
    assert!(!has(&h, v1[2], "gaussian_blur"), "the clip that is not selected did not");
    for c in &a1 {
        assert!(!has(&h, *c, "gaussian_blur"), "audio clips did not");
    }
    assert_eq!(h.state().session.state.selection, selection, "the selection is kept for the next effect");
    assert_eq!(h.state().ui.status, "Applied to 3 clips");
    // one undo step takes it off all of them
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().session.project.to_json(), before);

    // an audio effect: every selected clip on an audio track
    let audio = filmcraft_project::effect_defs().iter().find(|d| d.kind == EffectKind::Audio && !d.intrinsic).unwrap();
    let outlined = drop_on(&mut h, audio.id, audio.name, a1[0]);
    assert_eq!(outlined, sorted(&[a1[0], a1[1]]));
    assert!(has(&h, a1[0], audio.id) && has(&h, a1[1], audio.id), "the selected audio clips got {}", audio.id);
    assert!(!has(&h, a1[2], audio.id), "the audio clip that is not selected did not");
    for c in [v1[0], v1[1], adj] {
        assert!(!has(&h, c, audio.id), "video clips did not");
    }
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().session.project.to_json(), before);

    // dropped on a clip that is not selected: that clip alone, which is then selected
    let outlined = drop_on(&mut h, "gaussian_blur", "Gaussian Blur", v1[2]);
    assert_eq!(outlined, sorted(&[v1[2]]));
    assert!(has(&h, v1[2], "gaussian_blur"));
    for c in [v1[0], v1[1], adj] {
        assert!(!has(&h, c, "gaussian_blur"));
    }
    assert!(h.state().session.state.selection.contains(&v1[2]));
    if let Some(dir) = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        h.render().unwrap().save(dir.join("effect-drop-on-selection.png")).unwrap();
    }
}
