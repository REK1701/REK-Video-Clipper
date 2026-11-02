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
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 1243.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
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

fn row_rect(d: &Driver, track: filmcraft_project::TrackId) -> egui::Rect {
    d.harness.state().tl.layout.as_ref().unwrap().rows.iter().find(|r| r.track == track).unwrap().rect
}

/// Every track of a kind has one height, so dragging a track's edge moves that edge by the height's
/// change times the tracks between it and the divider: the edge must still follow the pointer.
#[test]
fn a_dragged_track_edge_follows_the_pointer() {
    // the demo's sequence has three video tracks
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"timeline": {"pps": 40.0, "scroll": 0.0}}));
    d.frames(3);
    let v3 = d.seq().video_tracks[2].id;

    // the bottom edge of V3 has two tracks between it and the divider
    let before = row_rect(&d, v3);
    let edge = d.rect("timeline.track.V3.resize");
    let (x, y) = (edge[0] + edge[2] / 2.0, edge[1] + edge[3] / 2.0);
    d.ok("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x, "y": y + 16.0}, "steps": 8}));
    d.frames(3);
    let moved = row_rect(&d, v3).max.y - before.max.y;
    assert!((moved - 16.0).abs() <= 2.0, "the bottom edge of V3 moved {moved} for a 16 point drag");
}

/// Right-click a track's header, then an item of its menu.
fn header_menu(d: &mut Driver, track: &str, item: &str) {
    let name = d.rect(&format!("timeline.track.{track}.name"));
    d.ok("ui.click", json!({"x": name[0] + 10.0, "y": name[1] + name[3] / 2.0, "button": "right"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": format!("timeline.track.{track}.menu.{item}")}));
    d.frames(3);
}

#[test]
fn a_tracks_menu_adds_and_deletes_tracks() {
    let (mut d, _, _) = with_one_clip();
    let before = d.seq();
    assert_eq!((before.video_tracks.len(), before.audio_tracks.len()), (2, 2));

    // Add Track: one more video track just above V1
    header_menu(&mut d, "V1", "addTrack");
    let after = d.seq();
    assert_eq!(after.video_tracks.len(), 3);
    assert_eq!(after.video_tracks[0].id, before.video_tracks[0].id);
    assert_ne!(after.video_tracks[1].id, before.video_tracks[1].id, "the new track is the one above V1");
    assert_eq!(after.audio_tracks.len(), 2, "no audio track");

    // and below the sound's track, of its kind
    header_menu(&mut d, "A1", "addTrack");
    let after = d.seq();
    assert_eq!(after.audio_tracks.len(), 3);
    assert_eq!(after.audio_tracks[0].id, before.audio_tracks[0].id);

    // Delete Track: the one that was added above V1
    let added = d.seq().video_tracks[1].id;
    header_menu(&mut d, "V2", "deleteTrack");
    let after = d.seq();
    assert_eq!(after.video_tracks.len(), 2);
    assert!(after.video_tracks.iter().all(|t| t.id != added));
    d.exec("edit.undo", json!({}));
    assert_eq!(d.seq().video_tracks.len(), 3, "one undo brings it back");

    // the dialogs of Sequence ▸ Add Tracks… and Delete Tracks…
    header_menu(&mut d, "V1", "addTracks");
    assert!(d.rect("addTracks.ok")[2] > 0.0, "the Add Tracks dialog is open");
}

/// Right-click an audio track's header ▸ Track Type ▸ 5.1 changes the track to 5.1 (a 5.1 sequence nested on a Stereo track comes
/// through as its stereo fold only), and the track says which it is.
#[test]
fn an_audio_tracks_type_is_changed_from_its_header_menu() {
    let (mut d, _, _) = with_one_clip();
    let kind = |d: &Driver| d.seq().audio_tracks[0].channels;
    let before = kind(&d);
    assert_ne!(before, filmcraft_project::AudioChannels::Surround51);
    let name = d.rect("timeline.track.A1.name");
    d.ok("ui.click", json!({"x": name[0] + 10.0, "y": name[1] + name[3] / 2.0, "button": "right"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "timeline.track.A1.menu.trackType"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "timeline.track.A1.menu.trackType.5.1"}));
    d.frames(3);
    assert_eq!(kind(&d), filmcraft_project::AudioChannels::Surround51);
    d.exec("edit.undo", json!({}));
    assert_eq!(kind(&d), before, "one undo step");
}

/// Clicking the leftmost highlight of a track makes it the track pasted clips start on: the clips copied from V1 land on V2.
#[test]
fn pasted_clips_land_on_the_track_whose_leftmost_highlight_is_clicked() {
    let (mut d, _, _) = with_one_clip();
    let first = d.seq().video_tracks[0].items[0].id;
    d.exec("timeline.select", json!({"clips": [first.0]}));
    d.exec("edit.copy", json!({}));
    d.exec("playhead.set", json!({"seconds": 30.0}));
    // V2's leftmost slot
    d.ok("ui.click", json!({"id": "timeline.track.V2.sourcePatch"}));
    d.frames(2);
    d.exec("edit.paste", json!({}));
    d.frames(2);
    let q = d.seq();
    let pasted = d.harness.state().session.state.selection[0];
    assert_eq!(q.find_item(pasted).map(|(t, _)| t), Some(q.video_tracks[1].id), "pasted on V2, not on V1 where it was copied from");
}
