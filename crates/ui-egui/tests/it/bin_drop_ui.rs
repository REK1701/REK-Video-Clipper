//! Dragging a Project item onto the Timeline: where the button can come up and still place the clip. A drop that lands on a
//! track's own row has to place the clip there however the gesture is made (a pause before letting go, letting go at once, or
//! the whole press, move and release arriving in one frame), not only in a small part of the row.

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

/// How the button is let go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Release {
    /// The pointer rests two frames over the target first.
    AfterAPause,
    /// The release comes the frame after the last move.
    AtOnce,
    /// The release is in the same frame as the last move.
    WithTheLastMove,
    /// Press, every move and the release all arrive in one frame (a quick flick).
    Flick,
}

impl Driver {
    fn new() -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        session.execute("file.newSequence", json!({"name": "Drops", "width": 1280, "height": 720, "fps": 24, "video": 3, "audio": 3})).expect("sequence");
        session.execute("prefs.set", json!({"key": "timeline.clipMismatchWarning", "value": false})).unwrap();
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 1300.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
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
                return r["result"].clone();
            }
        }
        panic!("no reply to {method} {params}");
    }

    fn rect(&mut self, id: &str) -> egui::Rect {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        let e = v.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap_or_else(|| panic!("no element {id}")).clone();
        let r: Vec<f32> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
        egui::Rect::from_min_size(egui::pos2(r[0], r[1]), egui::vec2(r[2], r[3]))
    }

    fn push(&mut self, e: egui::Event) {
        self.harness.input_mut().events.push(e);
    }

    fn send(&mut self, e: egui::Event) {
        self.push(e);
        self.frames(1);
    }

    /// The demo's Footage bin in the Project panel's list view: a clip with picture and sound, and its row's centre.
    fn footage_item(&mut self) -> (ItemId, egui::Pos2) {
        let p = &self.harness.state().session.project;
        let bin = p.root.children.iter().find_map(|e| if let BinEntry::Bin(b) = e { (b.name == "Footage").then(|| b.clone()) } else { None }).expect("the Footage bin");
        let item = bin.children.iter().find_map(|e| match e {
            BinEntry::Item(i) if p.source_streams(*i) == (true, true) => Some(*i),
            _ => None,
        });
        let item = item.expect("a clip with picture and sound");
        self.ok("ui.panel.show", json!({"panel": "Project"}));
        self.ok("engine.execute", json!({"command": "project.view.set", "params": {"view": "list"}}));
        self.ok("ui.menu.invoke", json!({"id": "projectPanel.openBin", "params": {"bin": bin.id.0, "how": "inPlace"}}));
        self.frames(4);
        let row = self.rect(&format!("project.item.{}", item.0));
        (item, row.center())
    }

    /// Drag from `from` to `to` and let go as `how`.
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2, how: Release) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let path = |k: u32| from.lerp(to, k as f32 / 12.0);
        if how == Release::Flick {
            self.push(egui::Event::PointerMoved(from));
            self.push(button(from, true));
            for k in 1..=12 {
                self.push(egui::Event::PointerMoved(path(k)));
            }
            self.push(button(to, false));
            self.frames(1);
        } else {
            self.send(egui::Event::PointerMoved(from));
            self.send(button(from, true));
            for k in 1..12 {
                self.send(egui::Event::PointerMoved(path(k)));
            }
            match how {
                Release::AfterAPause => {
                    self.send(egui::Event::PointerMoved(to));
                    self.frames(2);
                    self.send(button(to, false));
                }
                Release::AtOnce => {
                    self.send(egui::Event::PointerMoved(to));
                    self.send(button(to, false));
                }
                _ => {
                    self.push(egui::Event::PointerMoved(to));
                    self.send(button(to, false));
                }
            }
        }
        self.frames(4);
    }

    /// How many clips of `item` the active sequence holds.
    fn clips_of(&self, item: ItemId) -> usize {
        let q = self.harness.state().session.active_sequence().unwrap();
        q.video_tracks.iter().chain(q.audio_tracks.iter()).flat_map(|t| t.items.iter()).filter(|c| c.item == item).count()
    }

    /// The track (V1.. / A1..) the clip of `item` that is on a track of `kind` sits on.
    fn holds(&self, item: ItemId, video: bool) -> Option<usize> {
        let q = self.harness.state().session.active_sequence().unwrap();
        let tracks = if video { &q.video_tracks } else { &q.audio_tracks };
        tracks.iter().position(|t| t.items.iter().any(|c| c.item == item))
    }
}

/// Every track row of the sequence the drop is made over, from its centre line down to within a few points of each edge, with all
/// the ways of letting go: the clip lands on the row it is dropped on.
#[test]
fn a_drop_anywhere_on_a_track_row_lands_on_that_track() {
    let mut failures: Vec<String> = Vec::new();
    for how in [Release::AfterAPause, Release::AtOnce, Release::WithTheLastMove, Release::Flick] {
        let mut d = Driver::new();
        let (item, from) = d.footage_item();
        let panel = d.rect("panel.Timeline");
        let x = panel.min.x + d.harness.state().ui.timeline.header_w + 60.0;
        let content = d.rect("timeline.tracks");
        for track in ["V3", "V2", "V1", "A1", "A2", "A3"] {
            // the part of the row that shows: the top track slides under the ruler and the last audio track under the Mix row
            let row = d.rect(&format!("timeline.track.{track}.target"));
            let row = egui::Rect::from_min_max(row.min, egui::pos2(row.max.x, row.max.y.min(content.max.y - 41.0))).intersect(content);
            // from 3 points inside the top edge to 3 inside the bottom one, every 5 points
            let mut y = row.min.y + 3.0;
            while y <= row.max.y - 3.0 {
                d.drag(from, egui::pos2(x, y), how);
                let video = track.starts_with('V');
                let index = track[1..].parse::<usize>().unwrap() - 1;
                let landed = d.holds(item, video);
                if landed != Some(index) {
                    failures.push(format!("{how:?} on {track} at y={y:.0} (row {:.0}..{:.0}): landed on {landed:?}, clips {}", row.min.y, row.max.y, d.clips_of(item)));
                }
                // back to an empty sequence for the next try
                while d.clips_of(item) > 0 {
                    d.ok("engine.execute", json!({"command": "edit.undo", "params": {}}));
                    d.frames(2);
                }
                y += 5.0;
            }
        }
    }
    assert!(failures.is_empty(), "{} drops did not land on the track they were made on:\n{}", failures.len(), failures.join("\n"));
}

/// A slow frame (a busy project, a decode, a repaint that took long) hands egui the events of several moments at once. Whatever
/// way the press, the moves and the release are split across the frames, a drop on a track's row lands on it. Each way starts from
/// a fresh window, so a drop that failed cannot leave something behind for the next one.
#[test]
fn a_drop_lands_however_the_events_are_split_across_frames() {
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut failures: Vec<String> = Vec::new();
    let mut tried = 0;
    // the whole gesture is 15 events; its frames are cut after the events named (the first way: one frame per event)
    let n = 15usize;
    let mut ways: Vec<Vec<usize>> = vec![(1..n).collect()];
    ways.extend((1..n).map(|a| vec![a]));
    ways.extend((1..n).flat_map(|a| (a + 1..n).map(move |b| vec![a, b])));
    for cuts in ways {
        let mut d = Driver::new();
        let (item, from) = d.footage_item();
        let panel = d.rect("panel.Timeline");
        let row = d.rect("timeline.track.V2.target");
        let to = egui::pos2(panel.min.x + d.harness.state().ui.timeline.header_w + 60.0, row.center().y);
        // the pointer arrives, the button goes down, twelve moves, the button comes up
        let mut events = vec![egui::Event::PointerMoved(from), button(from, true)];
        events.extend((1..=12).map(|k| egui::Event::PointerMoved(from.lerp(to, k as f32 / 12.0))));
        events.push(button(to, false));
        assert_eq!(events.len(), n);
        let mut start = 0;
        for end in cuts.iter().copied().chain(std::iter::once(n)) {
            for e in &events[start..end] {
                d.push(e.clone());
            }
            d.frames(1);
            start = end;
        }
        d.frames(4);
        tried += 1;
        if d.clips_of(item) == 0 {
            failures.push(format!("frames cut after events {cuts:?}"));
        }
    }
    assert!(failures.is_empty(), "{} of {tried} ways of splitting the gesture left no clip:\n{}", failures.len(), failures.join("\n"));
}
