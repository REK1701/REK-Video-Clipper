//! Headless UI tests of the Caption Looks window (Sequence ▸ Captions ▸ Caption Looks…): the looks are offered as tiles,
//! clicking one puts it on the track, pointing at one shows it on the Program monitor without changing the project, a look
//! can be saved and deleted, and each speaker's captions get a colour.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    /// With `FILMCRAFT_UI_SHOTS=<dir>` the test also renders the UI with wgpu and writes PNGs there.
    shots: Option<std::path::PathBuf>,
}

impl Driver {
    fn new(session: Session) -> Self {
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let shots = std::env::var_os("FILMCRAFT_UI_SHOTS").map(std::path::PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if shots.is_some() {
            b = b.wgpu().with_pixels_per_point(1.0);
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, shots };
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

    fn ids(&mut self, prefix: &str) -> Vec<String> {
        let v = self.ok("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
    }

    fn style(&self) -> filmcraft_project::CaptionStyle {
        self.harness.state().session.active_sequence().unwrap().caption_tracks[0].style.clone()
    }

    fn shot(&mut self, name: &str) {
        let Some(dir) = self.shots.clone() else { return };
        // the monitor's frames are made on other threads: give them time
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            self.frames(3);
        }
        let img = self.harness.render().expect("wgpu render");
        std::fs::create_dir_all(&dir).unwrap();
        img.save(dir.join(format!("caption-looks-{name}.png"))).unwrap();
    }

    fn preview(&self) -> Option<String> {
        self.harness.state().ui.caption_look_preview.as_ref().map(|p| p.0.clone())
    }
}

/// A sequence with a caption track and four captions by two speakers, the playhead on the first.
fn session() -> Session {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "Talk", "audio": 1, "video": 1})).unwrap();
    s.execute("captions.newTrack", json!({})).unwrap();
    for (i, text) in ["One", "Two", "Three", "Four"].iter().enumerate() {
        s.execute("captions.add", json!({"text": text, "seconds": 1.0 + i as f64 * 4.0, "durationSeconds": 2.0})).unwrap();
    }
    let q = s.state.active_sequence.unwrap();
    let t = &mut std::sync::Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().caption_tracks[0];
    for (c, who) in t.captions.iter_mut().zip(["Dan", "Ann", "Dan", "Ann"]) {
        c.speaker = Some(who.into());
    }
    s.execute("playhead.set", json!({"seconds": 1.5})).unwrap();
    s
}

#[test]
fn the_looks_are_offered_and_a_click_puts_one_on_the_track() {
    let mut d = Driver::new(session());
    let items = d.ok("ui.menu.list", json!({}));
    let item = items.as_array().unwrap().iter().find(|i| i["id"] == "captions.showLooks").expect("captions.showLooks in the menus");
    assert_eq!(item["path"], json!(["Sequence", "Captions"]));
    assert!(d.ids("captionLooks.").is_empty(), "closed until asked for");

    let r = d.ok("ui.menu.invoke", json!({"id": "captions.showLooks"}));
    assert_eq!(r["dialog"], "captionLooks");
    d.frames(3);
    let ids = d.ids("captionLooks.look.");
    for look in ["classic", "clean-outline", "yellow-subtitle", "big-social", "top-banner"] {
        assert!(ids.contains(&format!("captionLooks.look.{look}")), "{look} missing: {ids:?}");
    }
    assert_eq!(d.style().size, 54.0);
    let depth = d.harness.state().session.history.undo.len();
    d.ok("ui.click", json!({"id": "captionLooks.look.big-social"}));
    d.frames(3);
    let st = d.style();
    assert_eq!((st.size, st.background, st.anchor), (84.0, false, filmcraft_project::CaptionAnchor::Middle));
    assert_eq!(d.harness.state().session.history.undo.len(), depth + 1, "one undo step");
    // the window stays open for the next look
    assert!(d.ids("captionLooks.").contains(&"captionLooks.close".to_string()));
    d.ok("ui.click", json!({"id": "captionLooks.close"}));
    d.frames(3);
    assert!(d.ids("captionLooks.").is_empty(), "Close closes it");
}

#[test]
fn pointing_at_a_look_shows_it_on_the_monitor_and_changes_nothing() {
    let mut d = Driver::new(session());
    d.ok("ui.menu.invoke", json!({"id": "captions.showLooks"}));
    d.frames(3);
    let before = d.harness.state().session.project.clone();
    assert_eq!(d.preview(), None);
    d.shot("1-before");

    d.ok("ui.move", json!({"id": "captionLooks.look.high-contrast"}));
    d.frames(3);
    d.shot("2-hover-high-contrast");
    assert_eq!(d.preview().as_deref(), Some("High Contrast"), "the pointer is over it");
    // the project is as it was: no edit, nothing to undo
    assert!(std::sync::Arc::ptr_eq(&before, &d.harness.state().session.project) || *before == *d.harness.state().session.project);
    assert_eq!(d.style().color, [255, 255, 255, 255]);
    // what the monitor is given: the project with the look on the track, at the playhead
    let ctx = d.harness.ctx.clone();
    let time = d.harness.state().session.playhead();
    let (shown, at, rev) = filmcraft_ui_egui::panels::caption_looks::preview(d.harness.state(), &ctx, time).expect("a preview");
    assert_eq!(at, time);
    let q = d.harness.state().session.state.active_sequence.unwrap();
    assert_eq!(shown.sequence(q).unwrap().caption_tracks[0].style.color, [0, 0, 0, 255], "black on white");
    assert!(rev >= 1 << 61, "its own range of revisions, apart from the project's");
    // the same look again is the same picture (cached, same revision)
    let (again, _, rev2) = filmcraft_ui_egui::panels::caption_looks::preview(d.harness.state(), &ctx, time).unwrap();
    assert!(std::sync::Arc::ptr_eq(&shown, &again) && rev == rev2);

    // pointing at another look shows that one; the pointer leaving the tiles shows none
    d.ok("ui.move", json!({"id": "captionLooks.look.yellow-subtitle"}));
    d.frames(3);
    assert_eq!(d.preview().as_deref(), Some("Yellow Subtitle"));
    d.ok("ui.move", json!({"id": "captionLooks.close"}));
    d.frames(3);
    assert_eq!(d.preview(), None);
    let time = d.harness.state().session.playhead();
    assert!(filmcraft_ui_egui::panels::caption_looks::preview(d.harness.state(), &ctx, time).is_none());

    // closing the window ends a preview too
    d.ok("ui.move", json!({"id": "captionLooks.look.classic"}));
    d.frames(3);
    assert!(d.preview().is_some());
    d.ok("ui.click", json!({"id": "captionLooks.close"}));
    d.frames(3);
    assert_eq!(d.preview(), None);
}

#[test]
fn a_look_can_be_saved_by_name_and_deleted() {
    let mut d = Driver::new(session());
    d.ok("ui.menu.invoke", json!({"id": "captions.showLooks"}));
    d.frames(3);
    d.ok("engine.execute", json!({"command": "captions.setStyle", "params": {"track": "C1", "size": 66, "color": "#ffee00"}}));
    d.frames(2);
    assert!(!d.ids("captionLooks.look.").contains(&"captionLooks.look.my-look".to_string()));

    d.ok("ui.click", json!({"id": "captionLooks.save.name"}));
    d.ok("ui.type", json!({"text": "My look"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "captionLooks.save"}));
    d.frames(3);
    assert!(d.ids("captionLooks.look.").contains(&"captionLooks.look.my-look".to_string()), "{:?}", d.ids("captionLooks."));
    assert_eq!(d.harness.state().session.caption_looks.user.len(), 1);
    // it is the look the track has: a click on another look, then on it, gives the size back
    d.ok("ui.click", json!({"id": "captionLooks.look.classic"}));
    d.frames(3);
    assert_eq!(d.style().size, 54.0);
    d.ok("ui.click", json!({"id": "captionLooks.look.my-look"}));
    d.frames(3);
    assert_eq!((d.style().size, d.style().color), (66.0, [255, 238, 0, 255]));

    d.ok("ui.click", json!({"id": "captionLooks.delete.my-look"}));
    d.frames(3);
    assert!(d.harness.state().session.caption_looks.user.is_empty());
    assert!(!d.ids("captionLooks.look.").contains(&"captionLooks.look.my-look".to_string()));
    assert!(d.ids("captionLooks.delete.").is_empty(), "only saved looks can be deleted");
}

#[test]
fn each_speaker_gets_a_colour() {
    let mut d = Driver::new(session());
    d.ok("ui.menu.invoke", json!({"id": "captions.showLooks"}));
    d.frames(3);
    let ids = d.ids("captionLooks.speaker");
    for id in ["captionLooks.speaker.dan", "captionLooks.speaker.ann", "captionLooks.speakers.auto", "captionLooks.speakers.clear"] {
        assert!(ids.contains(&id.to_string()), "{id} missing: {ids:?}");
    }
    assert!(d.style().speaker_colors.is_empty());
    d.ok("ui.click", json!({"id": "captionLooks.speakers.auto"}));
    d.frames(3);
    let colors = d.style().speaker_colors;
    assert_eq!(colors.len(), 2);
    assert_ne!(colors["Dan"], colors["Ann"]);
    // the monitor draws a speaker's captions in the speaker's colour
    let tr = &d.harness.state().session.active_sequence().unwrap().caption_tracks[0];
    let first = tr.captions[0].clone();
    let o = filmcraft_captions::burn::track_overlay(tr, first.start, 1920, 1080).expect("a caption at its start");
    let c = colors["Dan"];
    let near = |p: &[f32]| {
        (p[0] * 255.0 - c[0] as f32).abs() < 4.0 && (p[1] * 255.0 - c[1] as f32).abs() < 4.0 && (p[2] * 255.0 - c[2] as f32).abs() < 4.0 && p[3] > 0.9
    };
    assert!(o.px.chunks(4).any(near), "Dan's caption has Dan's colour");

    d.ok("ui.click", json!({"id": "captionLooks.speakers.clear"}));
    d.frames(3);
    assert!(d.style().speaker_colors.is_empty());
}

#[test]
fn the_captions_tab_has_a_looks_button_and_a_sequence_without_captions_says_so() {
    let mut d = Driver::new(session());
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.harness.state_mut().ui.text_tab = "Captions".into();
    d.frames(4);
    assert!(d.ids("text.captions.").contains(&"text.captions.looks".to_string()), "{:?}", d.ids("text.captions."));
    d.ok("ui.click", json!({"id": "text.captions.looks"}));
    d.frames(3);
    assert!(d.ids("captionLooks.").contains(&"captionLooks.close".to_string()), "the button opens the window");

    let mut empty = Driver::new({
        let mut s = Session::default();
        s.execute("file.newSequence", json!({"name": "Bare", "audio": 1, "video": 1})).unwrap();
        s
    });
    empty.ok("ui.menu.invoke", json!({"id": "captions.showLooks"}));
    empty.frames(3);
    assert!(empty.ids("captionLooks.look.").is_empty(), "no track to put a look on");
}
