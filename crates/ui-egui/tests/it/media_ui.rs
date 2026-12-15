//! Headless UI tests of media management: the Link Media dialog opening for a project whose media
//! moved (search a folder, link, the others follow), Project panel offline / proxy badges, the
//! monitors' Toggle Proxies button, Create Proxies and Project Manager dialogs.
//!
//! Set `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` to also render the window offscreen with wgpu and write PNGs
//! there (`media-*.png`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_engine::project::{ItemKind, Label, MediaClip, MediaRef, Project, SequenceSettings, TrackKind};
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{DemoScene, Generator, MediaSource};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

fn tmp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("filmcraft-ui-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A 24 fps ProRes movie of a demo scene (our own encoder).
fn make_movie(path: &Path, scene: DemoScene, w: u32, h: u32, frames: i64) {
    let rate = FrameRate::FPS_24;
    let dur = rate.tick_of(frames);
    let src = GeneratorSource::new(Generator::Demo(scene), w, h, rate, dur);
    let clip = MediaClip {
        media: MediaRef::Generator(Generator::Demo(scene)),
        info: src.info().clone(),
        interpret: Default::default(),
        mark_in: None,
        mark_out: None,
        markers: vec![],
        offline: false,
        proxy: None,
        identity: None,
    };
    let mut p = Project::new("fixture");
    let item = p.add_item("scene", Label::Iris, ItemKind::Media(clip), None);
    let seq = p.new_sequence("s", SequenceSettings { width: w, height: h, frame_rate: rate, ..Default::default() }, 1, 0, None);
    let mut v = p.make_track_item(item, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, dur), rate).unwrap();
    for e in &mut v.effects {
        filmcraft_engine::project::resolve_auto_points(e, (w, h), (w, h));
    }
    p.sequence_mut(seq).unwrap().video_tracks[0].items.push(v);
    let settings = filmcraft_engine::export::ExportSettings {
        format: filmcraft_engine::export::Format::ProRes,
        path: path.to_string_lossy().into_owned(),
        include_audio: false,
        ..Default::default()
    };
    let shared: filmcraft_media::SharedSource = Arc::new(src);
    let provider = move |id| (id == item).then(|| shared.clone());
    filmcraft_engine::export::export(&Arc::new(p), seq, &settings, &provider, &Default::default()).unwrap();
}

/// `<root>/p.fcproj` with a sequence of `<root>/Media/{Harbour,Night}.mov`; the media folder is
/// then moved to `<root>/Moved/Media`.
fn moved_project(root: &Path) -> String {
    let media = root.join("Media");
    std::fs::create_dir_all(&media).unwrap();
    let files = [media.join("Harbour.mov"), media.join("Night.mov")];
    make_movie(&files[0], DemoScene::OceanSunset, 640, 360, 24);
    make_movie(&files[1], DemoScene::CityNight, 640, 360, 24);
    let mut s = Session::default();
    let r = s.execute("file.import", json!({"paths": files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>()})).unwrap();
    let items: Vec<u64> = r["items"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let rate = FrameRate::FPS_24;
    let mut p = (*s.project).clone();
    let seq = p.new_sequence("Harbour Cut", SequenceSettings { width: 640, height: 360, frame_rate: rate, ..Default::default() }, 1, 1, None);
    let mut at = Tick::ZERO;
    for it in items {
        let it = filmcraft_engine::project::ItemId(it);
        let d = rate.tick_of(24);
        let mut v = p.make_track_item(it, TrackKind::Video, at, TimeRange::new(Tick::ZERO, d), rate).unwrap();
        for e in &mut v.effects {
            filmcraft_engine::project::resolve_auto_points(e, (640, 360), (640, 360));
        }
        p.sequence_mut(seq).unwrap().video_tracks[0].items.push(v);
        at += d;
    }
    s.project = Arc::new(p);
    let path = root.join("p.fcproj").to_string_lossy().into_owned();
    s.execute("file.save", json!({"path": path})).unwrap();
    drop(s); // Close decoder files before moving their directory on Windows.
    std::fs::create_dir_all(root.join("Moved")).unwrap();
    std::fs::rename(&media, root.join("Moved").join("Media")).unwrap();
    path
}

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    snapshots: Option<PathBuf>,
}

impl Driver {
    fn new(session: Session) -> Self {
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let snapshots = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").map(PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if snapshots.is_some() {
            b = b.wgpu();
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, snapshots };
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
                return v;
            }
        }
        panic!("no reply to {method} {params}");
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        let v = self.call(method, params.clone());
        assert_eq!(v["ok"], json!(true), "{method} {params} failed: {v}");
        v["result"].clone()
    }

    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.ok("engine.execute", json!({"command": command, "params": params}))
    }

    fn click(&mut self, id: &str) {
        self.ok("ui.click", json!({"id": id}));
        self.frames(3);
    }

    fn ids(&mut self, prefix: &str) -> Vec<String> {
        let v = self.ok("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().filter_map(|e| e["id"].as_str().map(str::to_string)).collect()
    }

    fn app(&mut self) -> &mut FilmcraftApp {
        self.harness.state_mut()
    }

    fn snapshot(&mut self, name: &str) {
        let Some(dir) = self.snapshots.clone() else { return };
        self.frames(3);
        let img = match self.harness.render() {
            Ok(i) => i,
            Err(e) => {
                eprintln!("snapshot {name} skipped: {e}");
                return;
            }
        };
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        img.save(&path).unwrap();
        eprintln!("snapshot: {}", path.display());
    }
}

/// #301: Source transport must step by frame index when frame durations need rounding.
#[test]
fn source_transport_steps_every_frame_at_a_fractional_tick_rate() {
    let rate = FrameRate::new(31, 1);
    let generator = Generator::Demo(DemoScene::OceanSunset);
    let src = GeneratorSource::new(generator.clone(), 32, 18, rate, rate.tick_of(41));
    let mut session = Session::default();
    let item = Arc::make_mut(&mut session.project).add_item(
        "31 fps source",
        Label::Iris,
        ItemKind::Media(MediaClip {
            media: MediaRef::Generator(generator),
            info: src.info().clone(),
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        }),
        None,
    );
    session.execute("source.open", json!({"item": item.0})).unwrap();
    let mut d = Driver::new(session);
    for frame in 1..=40 {
        d.click("source.transport.src.stepFwd");
        assert_eq!(rate.frame_at(d.app().session.state.source_playhead), frame);
    }
    d.click("source.transport.src.stepFwd");
    assert_eq!(rate.frame_at(d.app().session.state.source_playhead), 40, "stop at the last source frame");
    for frame in (0..40).rev() {
        d.click("source.transport.src.stepBack");
        assert_eq!(rate.frame_at(d.app().session.state.source_playhead), frame);
    }
    d.click("source.transport.src.stepBack");
    assert_eq!(d.app().session.state.source_playhead, Tick::ZERO);
}

/// Source-focused menu/keyboard commands use the same frame grid as the Source toolbar.
#[test]
fn source_menu_steps_use_ordinals_for_explicit_targets_and_focus() {
    let rate = FrameRate::new(31, 1);
    for explicit_source in [true, false] {
        let generator = Generator::Demo(DemoScene::OceanSunset);
        let src = GeneratorSource::new(generator.clone(), 32, 18, rate, rate.tick_of(41));
        let mut session = Session::default();
        session.execute("file.newSequence", json!({"fps": 31, "width": 32, "height": 18})).unwrap();
        session.execute("playhead.set", json!({"frame": 10})).unwrap();
        session.execute("prefs.set", json!({"key": "playback.stepManyFrames", "value": 12})).unwrap();
        let item = Arc::make_mut(&mut session.project).add_item(
            "31 fps menu source",
            Label::Iris,
            ItemKind::Media(MediaClip {
                media: MediaRef::Generator(generator),
                info: src.info().clone(),
                interpret: Default::default(),
                mark_in: None,
                mark_out: None,
                markers: vec![],
                offline: false,
                proxy: None,
                identity: None,
            }),
            None,
        );
        session.execute("source.open", json!({"item": item.0})).unwrap();
        let mut d = Driver::new(session);
        d.ok("ui.set", json!({"focused": if explicit_source { "Program" } else { "Source" }}));
        let project = d.app().session.project.clone();
        let history = d.exec("history.list", json!({}));
        let mut source_metadata = d.exec("source.inspect", json!({}));
        source_metadata.as_object_mut().unwrap().remove("playhead");
        let source_params = if explicit_source { json!({"monitor": "source"}) } else { json!({}) };
        for (command, frame) in [
            ("playhead.stepForward", 1),
            ("playhead.stepForward", 2),
            ("playhead.stepBack", 1),
            ("playhead.stepBack", 0),
            ("playhead.stepBack", 0),
            ("playhead.stepForward5", 12),
            ("playhead.stepForward5", 24),
            ("playhead.stepForward5", 36),
            ("playhead.stepForward5", 40),
            ("playhead.stepForward5", 40),
            ("playhead.stepBack5", 28),
            ("playhead.stepBack5", 16),
            ("playhead.stepBack5", 4),
            ("playhead.stepBack5", 0),
            ("playhead.stepBack5", 0),
        ] {
            d.ok("ui.menu.invoke", json!({"id": command, "params": source_params.clone()}));
            let mut source = d.exec("source.inspect", json!({}));
            assert_eq!(source["playhead"], json!(rate.tick_of(frame).0), "{command}, explicit Source target: {explicit_source}");
            source.as_object_mut().unwrap().remove("playhead");
            assert_eq!(source, source_metadata);
            assert_eq!(d.app().session.playhead(), rate.tick_of(10));
            assert!(Arc::ptr_eq(&d.app().session.project, &project), "Source navigation must preserve the document");
            assert_eq!(d.exec("history.list", json!({})), history);
            let state = d.ok("ui.inspect", json!({}));
            assert_eq!(state["playback"]["playing"], json!(false));
            assert_eq!(state["sourcePlayback"]["playing"], json!(false));
        }
        // An explicit Program target takes priority even while Source has focus.
        for (command, frame) in [("playhead.stepForward", 11), ("playhead.stepBack", 10)] {
            d.ok("ui.menu.invoke", json!({"id": command, "params": {"monitor": "program"}}));
            assert_eq!(d.app().session.playhead(), rate.tick_of(frame));
            assert_eq!(d.app().session.state.source_playhead, Tick::ZERO);
            assert!(Arc::ptr_eq(&d.app().session.project, &project));
            assert_eq!(d.exec("history.list", json!({})), history);
        }
    }
}

// Requires the wide Time arithmetic: the accepted Source rate has more than one frame per tick.
fn zero_tick_frame_duration_source() -> (Driver, Tick) {
    let rate = FrameRate::new(i64::MAX, 1000);
    let current = Tick(254_270_016_000_000); // 1001 seconds, beyond the i64 frame-index range.
    assert_eq!(rate.frame_duration(), Tick::ZERO);
    assert_eq!(rate.frame_at(current), i64::MAX);
    assert_eq!(rate.tick_of(i64::MAX), Tick(254_016_000_000_000));
    assert_eq!(rate.snap(current), current, "the composed Time helper must retain the exact cursor");
    let generator = Generator::ColorMatte { color: [0.2, 0.8, 0.2, 1.0] };
    let src = GeneratorSource::new(generator.clone(), 32, 18, rate, Tick(508_032_000_000_000)); // 2000 seconds.
    let mut session = Session::default();
    session.execute("file.newSequence", json!({"fps": 31, "width": 32, "height": 18})).unwrap();
    let item = Arc::make_mut(&mut session.project).add_item(
        "Source with less than one tick per frame",
        Label::Iris,
        ItemKind::Media(MediaClip {
            media: MediaRef::Generator(generator),
            info: src.info().clone(),
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        }),
        None,
    );
    assert_eq!(filmcraft_engine::clip_ops::source_view(&session, item).unwrap().rate, rate);
    session.execute("source.open", json!({"item": item.0})).unwrap();
    let mut d = Driver::new(session);
    d.exec("source.setPlayhead", json!({"time": current.0}));
    assert_eq!(d.app().session.state.source_playhead, current, "the public Source seek must accept the exact starting cursor");
    (d, current)
}

#[test]
fn source_toolbar_steps_preserve_zero_tick_frame_duration_cursor() {
    let (mut d, current) = zero_tick_frame_duration_source();
    for button in ["source.transport.src.stepFwd", "source.transport.src.stepBack"] {
        d.click(button);
        assert_eq!(d.app().session.state.source_playhead, current, "{button} must retain the existing zero-duration no-op");
    }
}

#[test]
fn source_menu_steps_preserve_zero_tick_frame_duration_cursor() {
    for explicit_source in [true, false] {
        let (mut d, current) = zero_tick_frame_duration_source();
        d.ok("ui.set", json!({"focused": if explicit_source { "Program" } else { "Source" }}));
        let params = if explicit_source { json!({"monitor": "source"}) } else { json!({}) };
        for command in ["playhead.stepForward", "playhead.stepBack"] {
            d.ok("ui.menu.invoke", json!({"id": command, "params": params.clone()}));
            assert_eq!(d.app().session.state.source_playhead, current, "{command}, explicit Source target: {explicit_source}");
        }
    }
}

#[test]
fn link_media_large_lists_and_long_paths_keep_actions_on_screen() {
    for (width, height) in [(1600.0, 980.0), (1024.0, 768.0), (800.0, 600.0)] {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let mut p = (*s.project).clone();
        let template = p.items.values().find_map(|i| i.as_media()).unwrap().clone();
        for n in 0..100 {
            let mut media = template.clone();
            media.media = MediaRef::File { path: format!("/missing/{}/clip-{n}.mov", "long-project-directory/".repeat(20)) };
            media.offline = true;
            let id = p.add_item(&format!("Missing clip {n}"), Label::Iris, ItemKind::Media(media), None);
            s.offline.missing.push(id);
        }
        s.project = Arc::new(p);
        let mut app = FilmcraftApp::new(s);
        app.ui.link_media = Some(Default::default());
        let mut builder = Harness::builder().with_size(egui::vec2(width, height)).with_max_steps(10_000);
        let snapshots = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").map(PathBuf::from);
        if snapshots.is_some() {
            builder = builder.wgpu();
        }
        let mut h = builder.build_eframe(move |_| app);
        for _ in 0..8 {
            h.step();
        }
        for id in ["linkMedia.locate", "linkMedia.cancel", "linkMedia.offlineAll", "linkMedia.link"] {
            let r = h.state().auto.find(id).unwrap().rect;
            assert!(r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= width && r[1] + r[3] <= height, "{id} at {r:?} outside {width}x{height}");
        }
        if let Some(dir) = snapshots {
            std::fs::create_dir_all(&dir).unwrap();
            h.render().unwrap().save(dir.join(format!("media-long-paths-{width}x{height}.png"))).unwrap();
        }
    }
}

#[test]
fn link_media_dialog_relinks_moved_media() {
    let root = tmp_dir("link");
    let path = moved_project(&root);
    let mut s = Session::default();
    s.execute("file.open", json!({"path": path})).unwrap();
    let mut d = Driver::new(s);
    d.frames(6);
    // the dialog opened by itself, listing both clips; the Project panel marks them
    let rows = d.ids("linkMedia.row.");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(!d.ids("linkMedia.locate").is_empty() && !d.ids("linkMedia.offlineAll").is_empty());
    d.snapshot("media-link-dialog");
    // search the moved folder for the selected clip
    let folder = root.join("Moved").to_string_lossy().into_owned();
    d.app().ui.link_media.as_mut().unwrap().folder = folder;
    d.click("linkMedia.search");
    assert_eq!(d.ids("linkMedia.candidate.").len(), 1);
    d.frames(4);
    d.snapshot("media-link-search");
    d.click("linkMedia.link");
    d.frames(4);
    assert!(d.app().ui.link_media.is_none(), "both clips relinked (the second by folder remap), dialog closed");
    let st = d.exec("media.status", json!({}));
    assert!(st.as_array().unwrap().iter().all(|m| m["status"] == "online"), "{st}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn offline_badges_proxy_toggle_and_dialogs() {
    let root = tmp_dir("badges");
    let path = moved_project(&root);
    let mut s = Session::default();
    s.execute("file.open", json!({"path": path})).unwrap();
    let mut d = Driver::new(s);
    d.frames(4);
    d.click("linkMedia.cancel");
    assert!(d.app().ui.link_media.is_none());
    // the Program monitor shows the offline slate; the project panel marks offline items
    d.exec("playhead.set", json!({"frame": 6}));
    d.frames(30);
    let offline_badges = d.ids("project.item.").into_iter().filter(|i| i.ends_with(".offline")).count();
    assert_eq!(offline_badges, 2, "icon-view offline markers");
    d.snapshot("media-offline-project");
    // relink by folder remap, create proxies through the dialog, toggle them from the monitor
    d.exec("media.autoRelink", json!({"from": root.join("Media").to_string_lossy(), "to": root.join("Moved/Media").to_string_lossy()}));
    let items: Vec<u64> = d.exec("media.status", json!({})).as_array().unwrap().iter().map(|m| m["item"].as_u64().unwrap()).collect();
    d.exec("project.select", json!({"items": items}));
    d.ok("ui.menu.invoke", json!({"id": "media.createProxies"}));
    d.frames(3);
    assert!(d.app().ui.create_proxies.is_some());
    d.snapshot("media-create-proxies");
    d.click("proxies.preset.prores_proxy_quarter");
    d.click("proxies.ok");
    for _ in 0..400 {
        d.frames(1);
        let attached = d.app().session.project.items.values().filter(|i| i.as_media().is_some_and(|m| m.proxy.is_some())).count();
        if attached == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(d.app().session.project.items.values().filter(|i| i.as_media().is_some_and(|m| m.proxy.is_some())).count(), 2, "proxies attached");
    d.click("program.transport.media.toggleProxies");
    assert!(d.app().session.prefs.media.enable_proxies);
    assert_eq!(d.ids("project.item.").into_iter().filter(|i| i.ends_with(".proxy")).count(), 2, "proxy badges");
    d.frames(20);
    d.snapshot("media-proxies-on");
    // Project Manager dialog: calculate the size estimate
    d.ok("ui.menu.invoke", json!({"id": "file.projectManager"}));
    d.frames(2);
    d.app().ui.project_manager.as_mut().unwrap().destination = root.join("Collected").to_string_lossy().into_owned();
    d.click("pm.calculate");
    let est = d.app().ui.project_manager.as_ref().unwrap().estimate;
    assert!(est.is_some_and(|(a, b, n)| a > 0 && b == a && n == 2), "{est:?}");
    d.snapshot("media-project-manager");
    d.click("pm.ok");
    assert!(d.app().ui.project_manager.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// Create Proxies for a timeline: the Timeline's button asks about the proxies already there, then which kind to make.
#[test]
fn timeline_create_proxies_asks_before_replacing() {
    let root = tmp_dir("timeline-proxies");
    let (a, b) = (root.join("a.mov"), root.join("b.mov"));
    make_movie(&a, DemoScene::OceanSunset, 320, 180, 12);
    make_movie(&b, DemoScene::OceanSunset, 320, 180, 12);
    let mut s = Session::default();
    let r = s.execute("file.import", json!({"paths": [a.to_string_lossy(), b.to_string_lossy()]})).unwrap();
    let items: Vec<u64> = r["items"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    s.execute("file.newSequenceFromClip", json!({"items": items})).unwrap();
    s.execute("media.createProxies", json!({"items": [items[0]], "preset": "prores_proxy_half", "wait": true})).unwrap();
    let mut d = Driver::new(s);
    d.frames(6);
    d.snapshot("media-timeline-button");
    let proxies = |d: &mut Driver| d.app().session.project.items.values().filter_map(|i| i.as_media().and_then(|m| m.proxy.clone())).collect::<Vec<_>>();
    let before = proxies(&mut d);
    assert_eq!(before.len(), 1);

    d.click("timeline.toggle.proxies");
    d.click("timeline.proxies.create");
    assert!(d.app().ui.create_proxies.as_ref().is_some_and(|p| p.attached == 1 && p.replace.is_none()));
    d.snapshot("media-timeline-replace-question");
    d.click("proxies.replace.no");
    assert_eq!(d.app().ui.create_proxies.as_ref().and_then(|p| p.replace), Some(false));
    d.snapshot("media-timeline-create");
    d.click("proxies.preset.h264_half");
    d.click("proxies.ok");
    for _ in 0..600 {
        d.frames(1);
        if proxies(&mut d).len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let after = proxies(&mut d);
    assert_eq!(after.len(), 2, "the one without a proxy got one");
    assert!(after.contains(&before[0]), "No keeps the proxy that was there");

    // both have one now: No means there is nothing to do, and no format dialog opens
    d.click("timeline.toggle.proxies");
    d.click("timeline.proxies.create");
    d.click("proxies.replace.no");
    assert!(d.app().ui.create_proxies.is_none());
    d.click("timeline.toggle.proxies");
    d.click("timeline.proxies.create");
    d.click("proxies.replace.yes");
    assert!(d.app().ui.create_proxies.as_ref().is_some_and(|p| p.replace == Some(true)));
    d.click("proxies.cancel");
    assert!(d.app().ui.create_proxies.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// #111: Link Media ▸ Locate… relinks the selected clip to the chosen file instead of importing it,
/// both with a host that returns the path and with one (the web) that runs the hint's command later.
#[test]
fn locate_relinks_instead_of_importing() {
    let root = tmp_dir("locate");
    let path = moved_project(&root);
    let mut s = Session::default();
    s.execute("file.open", json!({"path": path})).unwrap();
    let mut d = Driver::new(s);
    d.frames(6);
    let items = d.app().session.project.items.len();
    let imported = Arc::new(std::sync::Mutex::new(0));
    let n = imported.clone();
    d.app().hooks.pick_files = Some(Box::new(move |_| {
        *n.lock().unwrap() += 1;
        vec![]
    }));
    // an async host: nothing comes back now, the hint says what to run later
    let hints = Arc::new(std::sync::Mutex::new(Vec::new()));
    let h = hints.clone();
    d.app().hooks.pick_file_for_relink = Some(Box::new(move |_, hint| {
        h.lock().unwrap().push(hint);
        None
    }));
    d.click("linkMedia.locate");
    let hint = hints.lock().unwrap().pop().flatten().expect("the picker got a hint");
    assert_eq!(hint.command, "media.relink");
    let item = hint.params["item"].as_u64().expect("the hint names the clip");
    assert!(hint.params["match"].is_object(), "and the dialog's match options: {}", hint.params);
    // what the web host does once the user has chosen
    let file = root.join("Moved/Media/Harbour.mov").to_string_lossy().into_owned();
    let mut p = hint.params.clone();
    p["path"] = json!(file);
    d.exec(&hint.command, p);
    // a host that returns the path relinks the other clip from the dialog itself
    let other = root.join("Moved/Media/Night.mov").to_string_lossy().into_owned();
    d.app().hooks.pick_file_for_relink = Some(Box::new(move |_, _| Some(other.clone())));
    if d.app().ui.link_media.is_some() {
        d.click("linkMedia.locate");
        d.frames(4);
    }
    assert_eq!(*imported.lock().unwrap(), 0, "Locate… never goes through the import picker");
    assert_eq!(d.app().session.project.items.len(), items, "no new project item");
    let st = d.exec("media.status", json!({}));
    assert!(st.as_array().unwrap().iter().all(|m| m["status"] == "online"), "item {item}: {st}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The waveform cache is made when media is imported, with no clip on any sequence and nothing drawing it; media already
/// cached is not made again, and a cache file that has gone is made again when the project is looked at anew.
#[test]
fn importing_media_makes_its_waveform_cache_at_once() {
    use std::sync::atomic::Ordering::Relaxed;
    let root = tmp_dir("import-waveform");
    let wav = root.join("take.wav");
    let samples: Vec<f32> = (0..48_000 * 2 * 2).map(|i| (i as f32 / 40.0).sin() * 0.5).collect();
    std::fs::write(&wav, filmcraft_media::wav::write_wav16(&samples, 2, 48_000)).unwrap();
    let mut session = Session::default();
    session.prefs_path = Some(root.join("data").join("preferences.json"));
    let mut d = Driver::new(session);
    let peaks_dir = root.join("data").join("Media Cache").join("Peaks");
    let files = || std::fs::read_dir(&peaks_dir).map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default();
    let jobs = |d: &mut Driver| d.app().session.jobs.iter().filter(|j| j.label == "Building waveform cache").cloned().collect::<Vec<_>>();
    // runs frames until a whole cache file is there and the job is over
    let made = |d: &mut Driver| {
        let t0 = std::time::Instant::now();
        loop {
            d.frames(1);
            let over = jobs(d).iter().all(|j| j.progress.finished.load(Relaxed));
            if over && files().iter().any(|p| p.extension().is_some_and(|x| x == "pek")) {
                break;
            }
            assert!(t0.elapsed().as_secs() < 120, "no waveform cache: {:?}", files());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    assert!(files().is_empty());
    let r = d.exec("file.import", json!({"paths": [wav.to_string_lossy()]}));
    let item = r["items"][0].as_u64().unwrap();
    made(&mut d);
    assert_eq!(files().len(), 1, "{:?}", files());
    assert!(d.app().session.project.sequences().next().is_none(), "nothing was put on a sequence");
    let job = jobs(&mut d).pop().expect("the status bar's waveform job");
    assert!(job.progress.total.load(Relaxed) > 0);
    assert!(d.app().tl.peaks_pending_keys().is_empty(), "item {item}");
    // looked at again (the project opened again): the file is there, so there is no work
    let total = job.progress.total.load(Relaxed);
    d.app().tl.reset_media_caches();
    for _ in 0..30 {
        d.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(jobs(&mut d).iter().map(|j| j.progress.total.load(Relaxed)).sum::<u64>(), total, "not made twice");
    // and when the file has gone it is made again
    std::fs::remove_file(&files()[0]).unwrap();
    d.app().tl.reset_media_caches();
    made(&mut d);
    let _ = std::fs::remove_dir_all(&root);
}

/// Replace Footage from a clip's right-click menu in the Project panel: a file is chosen, and the clip in the bin and its uses
/// in the sequence take it, named after it.
#[test]
fn replace_footage_from_the_project_panel_menu() {
    let root = tmp_dir("replace-footage");
    let (a, b) = (root.join("Harbour.mov"), root.join("Dunes.mov"));
    make_movie(&a, DemoScene::Aurora, 160, 90, 12);
    make_movie(&b, DemoScene::Dunes, 160, 90, 24);
    let mut s = Session::default();
    let item = s.execute("file.import", json!({"paths": [a.to_string_lossy()]})).unwrap()["items"][0].as_u64().unwrap();
    s.execute("file.newSequenceFromClip", json!({"items": [item]})).unwrap();
    let mut d = Driver::new(s);
    d.ok("ui.panel.show", json!({"panel": "Project"}));
    d.exec("project.view.set", json!({"view": "list"}));
    d.frames(6);
    let chosen = b.to_string_lossy().into_owned();
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    d.app().hooks.pick_file_for_relink = Some(Box::new(move |exts, hint| {
        seen.lock().unwrap().push((exts.iter().map(|e| e.to_string()).collect::<Vec<_>>(), hint));
        Some(chosen.clone())
    }));
    d.ok("ui.click", json!({"id": format!("project.item.{item}"), "button": "right"}));
    d.frames(3);
    d.snapshot("media-replace-footage-menu");
    d.click("project.itemMenu.replaceFootage");
    d.frames(4);
    let (exts, hint) = asked.lock().unwrap().pop().expect("a file was asked for");
    assert!(["mov", "mp4", "wav", "png"].iter().all(|e| exts.iter().any(|x| x == e)), "video, sound and pictures: {exts:?}");
    assert_eq!(hint.map(|h| h.command).as_deref(), Some("media.replaceFootage"));
    let p = &d.app().session.project;
    let it = p.item(filmcraft_engine::project::ItemId(item)).unwrap();
    assert_eq!(it.name, "Dunes.mov");
    assert!(matches!(&it.as_media().unwrap().media, MediaRef::File { path } if path.ends_with("Dunes.mov")));
    let uses: Vec<String> = p
        .items
        .values()
        .filter_map(|i| match &i.kind {
            ItemKind::Sequence(q) => {
                Some(q.all_tracks().flat_map(|t| t.items.iter()).filter(|ti| ti.item.0 == item).map(|ti| ti.name.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!uses.is_empty() && uses.iter().all(|n| n.starts_with("Dunes")), "{uses:?}");
    d.exec("project.view.set", json!({"view": "icon"}));
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        d.frames(1);
    }
    d.snapshot("media-replace-footage-after");
    let _ = std::fs::remove_dir_all(&root);
}

/// Link Media on one file, from the bin or from its clip on the timeline, asks for that file at once (no list of missing
/// media), starting in its folder; a file that is online can be linked elsewhere, and the status says how it differs.
#[test]
fn link_media_on_one_file_asks_for_that_file() {
    let root = tmp_dir("link-one");
    let (a, b) = (root.join("Harbour.mov"), root.join("Dunes.mov"));
    make_movie(&a, DemoScene::Aurora, 160, 90, 12);
    make_movie(&b, DemoScene::Dunes, 160, 90, 36);
    let mut s = Session::default();
    let item = s.execute("file.import", json!({"paths": [a.to_string_lossy()]})).unwrap()["items"][0].as_u64().unwrap();
    s.execute("file.newSequenceFromClip", json!({"items": [item]})).unwrap();
    let mut d = Driver::new(s);
    d.ok("ui.panel.show", json!({"panel": "Project"}));
    d.exec("project.view.set", json!({"view": "list"}));
    d.frames(6);
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let answer = Arc::new(std::sync::Mutex::new(Some(b.to_string_lossy().into_owned())));
    let (seen, next) = (asked.clone(), answer.clone());
    d.app().hooks.pick_file_for_relink = Some(Box::new(move |_, hint| {
        seen.lock().unwrap().push(hint);
        next.lock().unwrap().take()
    }));
    let path = |d: &mut Driver| match &d.app().session.project.item(filmcraft_engine::project::ItemId(item)).unwrap().as_media().unwrap().media {
        MediaRef::File { path } => path.clone(),
        _ => String::new(),
    };
    d.ok("ui.click", json!({"id": format!("project.item.{item}"), "button": "right"}));
    d.frames(3);
    d.click("project.itemMenu.media.linkMedia");
    d.frames(4);
    let hint = asked.lock().unwrap().pop().flatten().expect("a file was asked for");
    assert_eq!(hint.command, "media.relink");
    assert_eq!(hint.params["item"], json!(item));
    let folder = hint.params["folder"].as_str().expect("the browser is told where to start");
    assert_eq!(Path::new(folder), root.as_path());
    assert!(d.app().ui.link_media.is_none(), "no list of missing media");
    assert!(path(&mut d).ends_with("Dunes.mov"), "{}", path(&mut d));
    let status = d.app().ui.status.clone();
    assert!(status.contains("differs") && status.contains("length"), "{status}");

    // from the clip on the timeline; choosing nothing changes nothing
    let clip = d.app().session.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    d.ok("ui.click", json!({"id": format!("timeline.clip.{clip}"), "button": "right"}));
    d.frames(3);
    d.snapshot("media-link-one-menu");
    d.click("timeline.clipMenu.media.linkMedia");
    d.frames(4);
    assert_eq!(asked.lock().unwrap().len(), 1, "a file was asked for again");
    assert!(d.app().ui.link_media.is_none());
    assert!(path(&mut d).ends_with("Dunes.mov"));
    let _ = std::fs::remove_dir_all(&root);
}

/// An import the file dialog chose that fails says why in the status line, instead of leaving the bin as it was without a
/// word (a Premiere project refused by the importer looked as if nothing happened).
#[test]
fn a_failed_import_from_the_file_dialog_says_why() {
    let root = tmp_dir("import-fails");
    let bad = root.join("broken.prproj");
    std::fs::write(&bad, b"not a project at all").unwrap();
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "Start", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let mut d = Driver::new(s);
    d.frames(4);
    let chosen = bad.to_string_lossy().into_owned();
    d.app().hooks.pick_files = Some(Box::new(move |_| vec![chosen.clone()]));
    let r = d.call("engine.execute", json!({"command": "file.import", "params": {}}));
    assert_eq!(r["ok"], json!(false), "{r}");
    d.frames(2);
    let status = d.app().ui.status.clone();
    assert!(status.contains("broken.prproj"), "the status line names the file and the reason: {status:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A project document chosen in the Import dialog comes in on the status bar's progress bar instead of holding the
/// window until it is in (a Premiere project can take a minute); the status line then says what came in.
#[test]
fn an_imported_project_document_comes_in_on_the_status_bar_progress() {
    let root = tmp_dir("import-background");
    make_movie(&root.join("shot.mov"), DemoScene::OceanSunset, 64, 36, 24);
    let rate = "<rate><timebase>24</timebase><ntsc>FALSE</ntsc></rate>";
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE xmeml><xmeml version="4"><sequence id="s1"><name>Cut</name><duration>24</duration>{rate}<media><video><format><samplecharacteristics>{rate}<width>1920</width><height>1080</height></samplecharacteristics></format><track><clipitem id="c1"><name>shot</name>{rate}<start>0</start><end>24</end><in>0</in><out>24</out><file id="f1"><name>shot.mov</name><pathurl>shot.mov</pathurl>{rate}<duration>24</duration></file></clipitem></track></video></media></sequence></xmeml>"#
    );
    let doc = root.join("Cut.xml");
    std::fs::write(&doc, xml).unwrap();
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "Start", "fps": 24, "width": 640, "height": 360, "video": 1, "audio": 1})).unwrap();
    let mut d = Driver::new(s);
    d.frames(4);
    let chosen = doc.to_string_lossy().into_owned();
    d.app().hooks.pick_files = Some(Box::new(move |_| vec![chosen.clone()]));
    let r = d.call("engine.execute", json!({"command": "file.import", "params": {}}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(r["result"]["importing"].is_array(), "it is a job, not done before the call returns: {r}");
    let mut status = String::new();
    for _ in 0..400 {
        d.frames(1);
        status = d.app().ui.status.clone();
        if status.starts_with("Imported") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(status, "Imported Cut.xml: 1 sequence(s), 1 media file(s) linked");
    let session = &d.app().session;
    let active = session.state.active_sequence.and_then(|q| session.project.item(q)).map(|i| i.name.clone());
    assert_eq!(active.as_deref(), Some("Cut"), "its sequence is open");
    assert!(session.jobs.iter().any(|j| j.label == "Importing Cut.xml" && j.progress.finished.load(std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&root);
}

/// Proxies show as "P" on timeline clips and in the bin (even beside a long name), and the Timeline's button deletes them.
#[test]
fn proxies_show_on_the_timeline_and_in_the_bin_and_can_be_deleted() {
    let root = tmp_dir("proxy-badges");
    let long = root.join("Christmas Party 12-11-2026 the whole long evening, take number forty seven.mov");
    make_movie(&long, DemoScene::OceanSunset, 320, 180, 48);
    let mut s = Session::default();
    let r = s.execute("file.import", json!({"paths": [long.to_string_lossy()]})).unwrap();
    let item = r["items"][0].as_u64().unwrap();
    s.execute("file.newSequenceFromClip", json!({"items": [item]})).unwrap();
    s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    let mut d = Driver::new(s);
    d.frames(8);
    let timeline: Vec<String> = d.ids("timeline.clip.").into_iter().filter(|i| i.ends_with(".proxy")).collect();
    assert_eq!(timeline.len(), 1, "the picture clip, not its sound: {timeline:?}");
    let bin_p = format!("project.item.{item}.proxy");
    assert!(d.ids("project.item.").contains(&bin_p), "the bin shows P: {:?}", d.ids("project.item."));
    d.snapshot("media-proxy-badges");
    // list view, where a long name leaves no room after it
    d.exec("project.view.set", json!({"view": "list"}));
    d.frames(4);
    assert!(d.ids("project.item.").contains(&bin_p), "the list shows P: {:?}", d.ids("project.item."));
    d.snapshot("media-proxy-list");

    let file = root.join("Proxies").join("Christmas Party 12-11-2026 the whole long evening, take number forty seven_Proxy.mp4");
    assert!(file.is_file());
    let leftover = file.with_file_name("Christmas Party 12-11-2026 the whole long evening, take number forty seven_Proxy 2.mp4");
    std::fs::copy(&file, &leftover).unwrap();
    d.click("timeline.toggle.proxies");
    d.click("timeline.proxies.delete");
    let asked = d.app().ui.delete_proxies.clone().expect("it asks first");
    assert_eq!((asked.clips, asked.files, asked.delete_files, asked.unattached, asked.delete_unattached), (1, 1, true, 1, false));
    d.snapshot("media-delete-proxies");
    d.click("deleteProxies.cancel");
    assert!(file.is_file() && d.app().ui.delete_proxies.is_none());
    d.click("timeline.toggle.proxies");
    d.click("timeline.proxies.delete");
    d.click("deleteProxies.ok");
    d.frames(4);
    assert!(!file.exists() && long.is_file() && leftover.is_file(), "the attached proxy goes; the original and the unticked leftover stay");
    assert!(d.ids("timeline.clip.").iter().all(|i| !i.ends_with(".proxy")) && !d.ids("project.item.").contains(&bin_p));
    let _ = std::fs::remove_dir_all(&root);
}
