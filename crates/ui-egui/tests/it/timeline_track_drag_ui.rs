//! Dragging a video clip with linked sound up to another video track (or past the top one, where a
//! new track is made) moves only the picture; the sound keeps its track, to be moved by hand, as in
//! Premiere. And the other way round.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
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
            if let Ok(v) = reply.try_recv() {
                assert_eq!(v["ok"], json!(true), "{method} {params} failed: {v}");
                return v["result"].clone();
            }
        }
        panic!("no reply to {method} {params}");
    }
    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.ok("engine.execute", json!({"command": command, "params": params}))
    }
    fn rect(&mut self, id: &str) -> [f64; 4] {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        let e = v.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap_or_else(|| panic!("no element {id}")).clone();
        let r: Vec<f64> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        [r[0], r[1], r[2], r[3]]
    }
    fn seq(&self) -> filmcraft_project::Sequence {
        self.harness.state().session.active_sequence().unwrap().clone()
    }
}

/// A fresh sequence (two video and two audio tracks) with one clip with sound: picture on V1, sound on A1.
fn with_one_clip() -> (Driver, u64, u64) {
    let mut d = Driver::demo();
    d.exec("file.newSequence", json!({"name": "Tracks", "video": 2, "audio": 2}));
    let session = &d.harness.state().session;
    let item = session.project.items.values().find(|i| i.has_video() && i.has_audio() && i.as_media().is_some()).unwrap().id;
    let duration = session.sequence_rate().tick_of(48).0;
    d.exec("timeline.place", json!({"item": item.0, "frame": 0, "duration": duration}));
    d.ok("ui.set", json!({"timeline": {"pps": 40.0, "scroll": 0.0}}));
    d.frames(3);
    let q = d.seq();
    let (v, a) = (q.video_tracks[0].items[0].id.0, q.audio_tracks[0].items[0].id.0);
    (d, v, a)
}

#[test]
fn dragging_the_picture_up_a_track_leaves_the_sound_on_its_track() {
    let (mut d, video, audio) = with_one_clip();
    let before = d.seq();
    let (v1, v2) = (before.video_tracks[0].id, before.video_tracks[1].id);
    let a1 = before.audio_tracks[0].id;
    let clip = d.rect(&format!("timeline.clip.{video}"));
    let v2_row = d.rect("timeline.track.V2.sourcePatch");
    let (x, y) = (clip[0] + clip[2] * 0.5, clip[1] + clip[3] * 0.5);
    d.ok("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x, "y": v2_row[1] + v2_row[3] / 2.0}, "steps": 12}));
    d.frames(3);
    let after = d.seq();
    assert_eq!(after.find_item(filmcraft_project::ClipId(video)).map(|(t, _)| t), Some(v2), "the picture went up to V2");
    assert_eq!(after.find_item(filmcraft_project::ClipId(audio)).map(|(t, _)| t), Some(a1), "the sound stayed on A1");
    assert_ne!(v1, v2);
    after.check().unwrap();
}

#[test]
fn dragging_the_sound_down_a_track_leaves_the_picture_on_its_track() {
    let (mut d, video, audio) = with_one_clip();
    let before = d.seq();
    let (v1, a2) = (before.video_tracks[0].id, before.audio_tracks[1].id);
    let clip = d.rect(&format!("timeline.clip.{audio}"));
    let a2_row = d.rect("timeline.track.A2.sourcePatch");
    // (the middle of a sound is its volume line: grab it by the top)
    let (x, y) = (clip[0] + clip[2] * 0.5, clip[1] + clip[3] * 0.2);
    d.ok("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x, "y": a2_row[1] + a2_row[3] / 2.0}, "steps": 12}));
    d.frames(3);
    let after = d.seq();
    assert_eq!(after.find_item(filmcraft_project::ClipId(audio)).map(|(t, _)| t), Some(a2), "the sound went down to A2");
    assert_eq!(after.find_item(filmcraft_project::ClipId(video)).map(|(t, _)| t), Some(v1), "the picture stayed on V1");
    after.check().unwrap();
}

#[test]
fn dragging_the_picture_past_the_top_track_makes_a_video_track_and_the_sound_stays() {
    let (mut d, video, audio) = with_one_clip();
    let before = d.seq();
    let a1 = before.audio_tracks[0].id;
    let clip = d.rect(&format!("timeline.clip.{video}"));
    let v2_row = d.rect("timeline.track.V2.sourcePatch");
    let (x, y) = (clip[0] + clip[2] * 0.5, clip[1] + clip[3] * 0.5);
    d.ok("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x, "y": v2_row[1] - 12.0}, "steps": 12}));
    d.frames(3);
    let after = d.seq();
    assert_eq!(after.video_tracks.len(), before.video_tracks.len() + 1, "a video track was made");
    assert_eq!(after.audio_tracks.len(), before.audio_tracks.len(), "and no audio track");
    let (track, _) = after.find_item(filmcraft_project::ClipId(video)).unwrap();
    assert_eq!(track, after.video_tracks.last().unwrap().id, "the picture is on the new track");
    assert_eq!(after.find_item(filmcraft_project::ClipId(audio)).map(|(t, _)| t), Some(a1), "the sound stayed on A1");
    after.check().unwrap();
}

fn track_name(d: &Driver, video: bool, index: usize) -> String {
    let q = d.seq();
    (if video { &q.video_tracks } else { &q.audio_tracks })[index].name.clone()
}

/// Right-click a track's header, then Rename Track.
fn start_rename(d: &mut Driver) {
    let name = d.rect("timeline.track.V1.name");
    d.ok("ui.click", json!({"x": name[0] + 10.0, "y": name[1] + name[3] / 2.0, "button": "right"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "timeline.track.V1.menu.rename"}));
    d.frames(3);
    let field = d.rect("timeline.track.V1.nameField");
    assert!(field[2] > 20.0, "the name is a text field now");
}

#[test]
fn a_track_is_renamed_from_its_header() {
    let (mut d, _, _) = with_one_clip();
    assert_eq!(track_name(&d, true, 0), "Video 1");
    start_rename(&mut d);
    d.ok("ui.type", json!({"text": "Interview cam"}));
    d.ok("ui.key", json!({"key": "Enter"}));
    d.frames(3);
    assert_eq!(track_name(&d, true, 0), "Interview cam");
    // one undo step
    d.exec("edit.undo", json!({}));
    assert_eq!(track_name(&d, true, 0), "Video 1");
    d.exec("edit.redo", json!({}));
    assert_eq!(track_name(&d, true, 0), "Interview cam");

    // Escape leaves the name alone
    start_rename(&mut d);
    d.ok("ui.type", json!({"text": "Nope"}));
    d.ok("ui.key", json!({"key": "Escape"}));
    d.frames(3);
    assert_eq!(track_name(&d, true, 0), "Interview cam");
    assert!(d.harness.state().tl.renaming_track.is_none());
}

#[test]
fn rename_track_command_trims_caps_and_restores_the_default() {
    let (mut d, _, _) = with_one_clip();
    let a2 = d.seq().audio_tracks[1].id.0;
    let r = d.exec("timeline.renameTrack", json!({"track": a2, "name": "  Music\n bed  "}));
    assert_eq!(r["name"], "Music bed");
    assert_eq!(track_name(&d, false, 1), "Music bed");
    let long = "x".repeat(200);
    d.exec("timeline.renameTrack", json!({"track": a2, "name": long}));
    assert_eq!(track_name(&d, false, 1).chars().count(), 64, "kept to a sane length");
    d.exec("timeline.renameTrack", json!({"track": "A2", "name": "   "}));
    assert_eq!(track_name(&d, false, 1), "Audio 2", "nothing gives the default name back");
    let bad = d.harness.state_mut().session.execute("timeline.renameTrack", json!({"track": 999_999_999u64, "name": "x"}));
    assert!(bad.is_err(), "no such track");
}
