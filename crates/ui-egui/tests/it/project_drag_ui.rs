//! Dragging a file from the Project panel onto the Timeline: a clip of video as well as a still image (a logo, a slide) lands
//! on the track under the pointer.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::{BinEntry, ItemId};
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
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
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
    fn ok(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(r) = reply.try_recv() {
                assert_eq!(r["ok"], true, "{method} {params}: {r}");
                self.frames(2);
                return r["result"].clone();
            }
        }
        panic!("no reply to {method} {params}");
    }
    fn rect(&mut self, id: &str) -> [f32; 4] {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        let e = v.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap_or_else(|| panic!("no element {id}")).clone();
        let r: Vec<f32> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
        [r[0], r[1], r[2], r[3]]
    }
    fn send(&mut self, e: egui::Event) {
        self.harness.input_mut().events.push(e);
        self.frames(1);
    }
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.send(egui::Event::PointerMoved(from));
        self.send(button(from, true));
        for k in 1..=12 {
            self.send(egui::Event::PointerMoved(from.lerp(to, k as f32 / 12.0)));
        }
        self.send(button(to, false));
        self.frames(4);
    }
    /// The demo's Footage bin open in place in the Project panel's list; its items.
    fn footage(&mut self) -> Vec<u64> {
        let bin = {
            let p = &self.harness.state().session.project;
            p.root.children.iter().find_map(|e| if let BinEntry::Bin(b) = e { (b.name == "Footage").then_some(b.id) } else { None }).expect("Footage")
        };
        self.ok("ui.panel.show", json!({"panel": "Project"}));
        self.ok("engine.execute", json!({"command": "project.view.set", "params": {"view": "list"}}));
        self.ok("ui.menu.invoke", json!({"id": "projectPanel.openBin", "params": {"bin": bin.0, "how": "inPlace"}}));
        self.frames(4);
        let p = &self.harness.state().session.project;
        p.root.find_bin(bin).map(|b| b.children.iter().filter_map(|e| if let BinEntry::Item(i) = e { Some(i.0) } else { None }).collect()).unwrap_or_default()
    }
    /// How many clips of `item` the active sequence has.
    fn clips_of(&self, item: u64) -> usize {
        let q = self.harness.state().session.active_sequence().unwrap();
        q.video_tracks.iter().chain(&q.audio_tracks).flat_map(|t| t.items.iter()).filter(|i| i.item == ItemId(item)).count()
    }
}

fn centre(r: [f32; 4]) -> egui::Pos2 {
    egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
}

/// A PNG of the repo's own, imported into the demo's Footage bin as a still.
fn import_still(d: &mut Driver) -> u64 {
    let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/app-icon/filmcraft-1024.png");
    let png = std::fs::canonicalize(png).expect("the icon png").to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let bin = {
        let p = &d.harness.state().session.project;
        p.root.children.iter().find_map(|e| if let BinEntry::Bin(b) = e { (b.name == "Footage").then_some(b.id) } else { None }).expect("Footage")
    };
    let r = d.ok("engine.execute", json!({"command": "file.import", "params": {"paths": [png], "bin": bin.0}}));
    r["items"][0].as_u64().or_else(|| r["imported"][0].as_u64()).unwrap_or_else(|| panic!("no item from the import: {r}"))
}

fn drop_on_timeline(d: &mut Driver, item: u64) {
    let from = centre(d.rect(&format!("project.item.{item}")));
    let tl = d.rect("panel.Timeline");
    let to = egui::pos2(tl[0] + tl[2] * 0.6, tl[1] + tl[3] * 0.75);
    d.drag(from, to);
}

/// Drop on the first video track over its first clip, where that clip's sound is on the audio track: the sound track is busy.
fn drop_over_the_first_clip(d: &mut Driver, item: u64) {
    let from = centre(d.rect(&format!("project.item.{item}")));
    let first = d.harness.state().session.active_sequence().unwrap().video_tracks[0].items[0].id;
    let to = centre(d.rect(&format!("timeline.clip.{}", first.0)));
    d.drag(from, to);
}

#[test]
fn a_video_file_dragged_from_the_project_panel_lands_on_the_timeline() {
    let mut d = Driver::demo();
    let items = d.footage();
    let clip = *items.iter().find(|i| d.harness.state().session.project.item(ItemId(**i)).is_some_and(|x| x.has_video())).expect("a video item");
    let before = d.clips_of(clip);
    drop_on_timeline(&mut d, clip);
    assert!(d.clips_of(clip) > before, "the dragged video file was placed");
}

#[test]
fn a_still_image_dragged_from_the_project_panel_lands_on_the_timeline() {
    let mut d = Driver::demo();
    let still = import_still(&mut d);
    d.footage();
    assert!(
        d.harness.state().session.project.item(ItemId(still)).is_some_and(|i| i.as_media().is_some_and(|m| m.info.kind == filmcraft_media::MediaKind::Still))
    );
    let before = d.clips_of(still);
    drop_on_timeline(&mut d, still);
    assert!(d.clips_of(still) > before, "the dragged still image was placed");
}

/// A still has no sound. Dropped where the audio track is busy, the Timeline asks for a new audio track for it, which it must not
/// refuse: the picture goes on the track it was dropped on.
#[test]
fn a_still_image_dropped_where_the_sound_track_is_busy_is_placed_without_a_sound_track() {
    let mut d = Driver::demo();
    let still = import_still(&mut d);
    // sound on every audio track under the first clip, as in a comp of several cameras: the sound has no free track there
    let tone = d.ok("engine.execute", json!({"command": "file.newBarsAndTone", "params": {"seconds": 30.0}}))["item"].as_u64().unwrap();
    let tracks: Vec<u64> = d.harness.state().session.active_sequence().unwrap().audio_tracks.iter().map(|t| t.id.0).collect();
    for t in tracks {
        d.ok("engine.execute", json!({"command": "timeline.place", "params": {"item": tone, "audioTrack": t, "video": false, "time": 0}}));
    }
    d.footage();
    let audio_tracks = d.harness.state().session.active_sequence().unwrap().audio_tracks.len();
    let before = d.clips_of(still);
    drop_over_the_first_clip(&mut d, still);
    assert!(d.clips_of(still) > before, "the still was placed; status: {}", d.harness.state().ui.status);
    assert_eq!(d.harness.state().session.active_sequence().unwrap().audio_tracks.len(), audio_tracks, "no audio track was added for it");
}

/// A panel popped out into its own OS window keeps the mouse until the button comes up, so the main window sees no pointer: the drop
/// is placed where the OS says the cursor is. Simulated here: the drag begins in the main window, is then handed to another
/// (silent) window, and the cursor the host reports is over the Timeline.
#[test]
fn an_item_dragged_out_of_another_window_is_dropped_where_the_os_cursor_is() {
    let mut d = Driver::demo();
    let items = d.footage();
    let clip = *items.iter().find(|i| d.harness.state().session.project.item(ItemId(**i)).is_some_and(|x| x.has_video())).expect("a video item");
    let before = d.clips_of(clip);
    // the main window's own screen position and size, as the OS would report them (points == pixels at 1.0)
    let size = d.harness.ctx.content_rect().size();
    if let Some(vp) = d.harness.input_mut().viewports.get_mut(&egui::ViewportId::ROOT) {
        vp.inner_rect = Some(egui::Rect::from_min_size(egui::pos2(100.0, 50.0), size));
    }
    // a drag begins on the item, in the main window
    let from = centre(d.rect(&format!("project.item.{clip}")));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    d.send(egui::Event::PointerMoved(from));
    d.send(button(from, true));
    for k in 1..=6 {
        d.send(egui::Event::PointerMoved(from + egui::vec2(4.0 * k as f32, 0.0)));
    }
    // ... which another window now holds: its button is not down in the window that is asked, and the cursor is over the Timeline
    let tl = d.rect("panel.Timeline");
    let target = egui::pos2(tl[0] + tl[2] * 0.6, tl[1] + tl[3] * 0.75);
    let screen = ((target.x + 100.0) as i32, (target.y + 50.0) as i32);
    d.harness.state_mut().hooks.cursor_screen_position = Some(Box::new(move || Some(screen)));
    d.harness.ctx.data_mut(|data| data.insert_temp(egui::Id::unique("filmcraft-drag-source"), egui::ViewportId::from_hash_of("popped-out project")));
    // no more pointer events reach the main window
    d.frames(6);
    assert!(d.clips_of(clip) > before, "the dragged file was placed where the OS cursor was; status: {}", d.harness.state().ui.status);
}

impl Driver {
    /// A drag as a hand makes it: the pointer comes to rest over the drop for `hold` frames (with a still pointer a hover
    /// tooltip opens, and egui draws that frame again) before the button comes up.
    fn drag_and_hold(&mut self, from: egui::Pos2, to: egui::Pos2, hold: usize) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.send(egui::Event::PointerMoved(from));
        self.send(button(from, true));
        for k in 1..=12 {
            self.send(egui::Event::PointerMoved(from.lerp(to, k as f32 / 12.0)));
        }
        for _ in 0..hold {
            self.frames(1);
        }
        self.send(button(to, false));
        self.frames(4);
    }
}

/// A pause over the drop before the button comes up does not lose the drop (it did when a tooltip made egui draw the release frame twice).
#[test]
fn a_drop_after_resting_the_pointer_over_the_timeline_still_lands() {
    for hold in [0, 5, 40, 120] {
        for (row, dx) in [("V1", 60.0), ("V1", 400.0), ("A1", 60.0), ("A1", 700.0)] {
            let mut d = Driver::demo();
            let items = d.footage();
            let clip = *items.iter().find(|i| d.harness.state().session.project.item(ItemId(**i)).is_some_and(|x| x.has_video())).expect("a video item");
            let before = d.harness.state().session.history.undo.len();
            let from = centre(d.rect(&format!("project.item.{clip}")));
            let (panel, track) = (d.rect("panel.Timeline"), d.rect(&format!("timeline.track.{row}.target")));
            let header = d.harness.state().ui.timeline.header_w;
            d.drag_and_hold(from, egui::pos2(panel[0] + header + dx, track[1] + track[3] / 2.0), hold);
            assert!(d.harness.state().session.history.undo.len() > before, "the drop landed after resting {hold} frames on {row} +{dx}");
        }
    }
}
