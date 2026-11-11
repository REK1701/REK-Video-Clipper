//! Headless UI tests of the Edit / Clip / File menu dialogs (M3.10): Paste Attributes, Make
//! Subclip, Frame Hold Options, Modify ▸ Audio Channels, the Close Project prompt, and nested
//! menus (Clip ▸ Video Options ▸ Time Interpolation).

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_engine::project::{ItemKind, Label};
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new() -> Self {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(s).with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 1300.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx };
        d.frames(4);
        d
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            // the control channel's clicks and keys enter through the input hook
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

    fn menu(&mut self, id: &str) -> Value {
        let r = self.ok("ui.menu.invoke", json!({"id": id}));
        self.frames(3);
        r
    }

    fn click(&mut self, id: &str) {
        self.ok("ui.click", json!({"id": id}));
        self.frames(3);
    }

    fn has(&mut self, id: &str) -> bool {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        v.as_array().unwrap().iter().any(|e| e["id"] == json!(id))
    }

    fn app(&mut self) -> &mut FilmcraftApp {
        self.harness.state_mut()
    }

    fn v1(&mut self, i: usize) -> filmcraft_engine::project::TrackItem {
        self.app().session.active_sequence().unwrap().video_tracks[0].items[i].clone()
    }

    fn item_named(&mut self, name: &str) -> u64 {
        self.app().session.project.items.values().find(|i| i.name == name).unwrap().id.0
    }

    /// The window is asked to close (Quit, Cmd+Q, its close button) for one frame.
    fn request_close(&mut self) {
        self.harness.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        self.frames(1);
    }

    /// The app sent `cmd` to the window in the last frame.
    fn sent(&self, cmd: &egui::ViewportCommand) -> bool {
        self.harness.output().viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.commands.contains(cmd))
    }

    /// Make an unsaved change.
    fn edit(&mut self) {
        let c = self.v1(0);
        self.exec("timeline.select", json!({"clips": [c.id.0]}));
        self.menu("edit.label.yellow");
        assert!(self.app().session.is_dirty());
    }
}

#[test]
fn paste_attributes_dialog() {
    let mut d = Driver::new();
    let (a, b) = (d.v1(0), d.v1(2));
    d.exec("effects.setParam", json!({"clip": a.id.0, "effect": "motion", "param": "rotation", "value": 45.0}));
    d.exec("effects.setParam", json!({"clip": a.id.0, "effect": "opacity", "param": "opacity", "value": 25.0}));
    d.exec("effects.apply", json!({"clips": [a.id.0], "effect": "gaussian_blur"}));
    d.exec("timeline.select", json!({"clips": [a.id.0]}));
    d.exec("edit.copy", json!({}));
    d.exec("timeline.select", json!({"clips": [b.id.0]}));
    assert_eq!(d.menu("edit.pasteAttributes")["dialog"], "pasteAttributes");
    for id in
        ["pasteAttributes.motion", "pasteAttributes.opacity", "pasteAttributes.volume", "pasteAttributes.effect.gaussian_blur", "pasteAttributes.scaleTimes"]
    {
        assert!(d.has(id), "{id}");
    }
    // untick Opacity and the blur, then OK
    d.click("pasteAttributes.opacity");
    d.click("pasteAttributes.effect.gaussian_blur");
    d.click("pasteAttributes.ok");
    assert!(d.app().ui.clip_dialog.is_none(), "closed on OK");
    let got = d.v1(2);
    assert_eq!(got.effect("motion").unwrap().param("rotation").unwrap().value.as_f64(), Some(45.0));
    assert_eq!(got.effect("opacity").unwrap().param("opacity").unwrap().value.as_f64(), Some(100.0));
    assert!(got.effect("gaussian_blur").is_none());
    // Cancel leaves the clip alone; with params the command runs directly (no dialog)
    d.menu("edit.removeAttributes");
    d.click("removeAttributes.cancel");
    assert!(d.app().ui.clip_dialog.is_none());
    assert_eq!(d.v1(2).effect("motion").unwrap().param("rotation").unwrap().value.as_f64(), Some(45.0));
    d.exec("edit.removeAttributes", json!({"opacity": false}));
    assert_eq!(d.v1(2).effect("motion").unwrap().param("rotation").unwrap().value.as_f64(), Some(0.0));
}

#[test]
fn make_subclip_frame_hold_and_audio_channel_dialogs() {
    let mut d = Driver::new();
    let ocean = d.item_named("Ocean_Sunset.mp4");
    d.exec("source.open", json!({"item": ocean}));
    d.exec("project.setMarks", json!({"item": ocean, "in": filmcraft_time::FrameRate::FPS_23_976.tick_of(24).0}));
    d.menu("clip.makeSubclip");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().params["startFrame"], 24);
    for id in ["makeSubclip.name", "makeSubclip.startFrame", "makeSubclip.endFrame", "makeSubclip.restrictTrims", "makeSubclip.ok"] {
        assert!(d.has(id), "{id}");
    }
    d.ok("ui.set", json!({"clipDialog": {"name": "Waves", "endFrame": 48}}));
    d.click("makeSubclip.ok");
    let sub = d.app().session.project.items.values().find(|i| i.name == "Waves").cloned().expect("subclip made");
    let ItemKind::Subclip { range, .. } = sub.kind else { panic!() };
    assert_eq!(range.duration, filmcraft_time::FrameRate::FPS_23_976.tick_of(24));

    // Frame Hold Options on the selected clip: Hold On ▸ Playhead
    let c = d.v1(1);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.exec("playhead.set", json!({"time": (c.start + filmcraft_time::FrameRate::FPS_23_976.tick_of(5)).0}));
    d.menu("clip.frameHoldOptions");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().params["enabled"], false, "Hold On starts unticked for a clip without a hold");
    d.click("frameHold.enabled");
    d.click("frameHold.holdOn.playhead");
    d.click("frameHold.holdFilters");
    d.click("frameHold.ok");
    let got = d.v1(1);
    assert_eq!(got.frame_hold, Some(c.source_in + filmcraft_time::FrameRate::FPS_23_976.tick_of(5)));
    assert!(got.hold_filters);

    // Modify ▸ Audio Channels (Shift+G) on a project item: Mono makes one clip per channel
    d.exec("project.select", json!({"items": [ocean]}));
    d.menu("clip.audioChannels");
    assert!(d.has("audioChannels.clip.0.dest.0.src.1"));
    d.click("audioChannels.format.mono");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().params["clips"], json!([[0], [1]]));
    d.click("audioChannels.ok");
    let m = d.app().session.project.item(filmcraft_engine::project::ItemId(ocean)).unwrap().as_media().unwrap().interpret.audio_channels.clone().unwrap();
    assert_eq!(m.clips, vec![vec![0], vec![1]]);
}

#[test]
fn close_project_prompt_and_nested_menus() {
    let mut d = Driver::new();
    // nested menu paths reach the menu list
    let menus = d.ok("ui.menu.list", json!({}));
    let item = menus.as_array().unwrap().iter().find(|m| m["id"] == "clip.timeInterpolation.frameBlending").unwrap().clone();
    assert_eq!(item["path"], json!(["Clip", "Video Options", "Time Interpolation"]));
    let labels: Vec<&str> = menus.as_array().unwrap().iter().filter(|m| m["path"] == json!(["Edit", "Label"])).filter_map(|m| m["label"].as_str()).collect();
    assert_eq!(labels.len(), 17);
    // label from the menu
    let c = d.v1(0);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.menu("edit.label.yellow");
    assert_eq!(d.v1(0).label, Label::Yellow);
    // the project is dirty: Close Project asks
    assert!(d.app().session.is_dirty());
    assert_eq!(d.menu("file.closeProject")["dialog"], "closeProject");
    assert!(d.has("closeProject.save") && d.has("closeProject.dontSave"));
    d.click("closeProject.cancel");
    assert!(!d.app().session.project.items.is_empty());
    d.menu("file.closeProject");
    d.click("closeProject.dontSave");
    assert!(d.app().session.project.items.is_empty(), "closed without saving");
    assert!(d.app().ui.clip_dialog.is_none());
}

#[test]
fn subclip_in_the_source_monitor_and_project_menu() {
    let mut d = Driver::new();
    let r24 = filmcraft_time::FrameRate::FPS_23_976;
    let ocean = d.item_named("Ocean_Sunset.mp4");
    d.exec("project.setMarks", json!({"item": ocean, "in": r24.tick_of(24).0, "out": r24.tick_of(71).0}));
    d.exec("project.select", json!({"items": [ocean]}));
    let sub = d.exec("clip.makeSubclip", json!({"name": "Waves Sub"}))["item"].as_u64().unwrap();
    d.exec("source.open", json!({"item": sub}));
    d.frames(4);
    assert_eq!(d.app().session.state.source_playhead, r24.tick_of(24), "opens at the subclip's In");
    // the scrub bar spans the subclip: its left end is the In, its right end the last frame
    let bar = d.ok("ui.elements", json!({"prefix": "source.scrubBar"}))[0]["rect"].clone();
    let (x, y, w, h) = (bar[0].as_f64().unwrap(), bar[1].as_f64().unwrap(), bar[2].as_f64().unwrap(), bar[3].as_f64().unwrap());
    d.ok("ui.click", json!({"x": x + w - 1.0, "y": y + h / 2.0}));
    d.frames(3);
    assert_eq!(d.app().session.state.source_playhead, r24.tick_of(71));
    d.ok("ui.click", json!({"x": x + 1.0, "y": y + h / 2.0}));
    d.frames(3);
    assert_eq!(d.app().session.state.source_playhead, r24.tick_of(24));
    // Project panel ▸ right-click ▸ Edit Subclip… opens the dialog; Convert to Master Clip converts
    d.ok("ui.panel.show", json!({"panel": "Project"}));
    d.exec("project.view.set", json!({"view": "list"}));
    d.exec("project.select", json!({"items": [sub]}));
    d.frames(4);
    // the subclip is made in its master clip's bin: expand it
    let bin = d.app().session.project.root.parent_of(filmcraft_engine::project::ItemId(sub));
    if let Some(b) = bin.filter(|b| *b != d.app().session.project.root.id) {
        d.click(&format!("project.bin.{}.toggle", b.0));
        d.frames(3);
    }
    let row = format!("project.item.{sub}");
    if d.has(&row) {
        d.ok("ui.click", json!({"id": row, "button": "right"}));
        d.frames(3);
        assert!(d.has("project.itemMenu.editSubclip") && d.has("project.itemMenu.convertToMaster"));
        d.click("project.itemMenu.editSubclip");
        assert_eq!(d.app().ui.clip_dialog.as_ref().map(|c| c.command.clone()).as_deref(), Some("clip.editSubclip"));
        d.click("editSubclip.cancel");
        d.ok("ui.click", json!({"id": row, "button": "right"}));
        d.frames(3);
        d.click("project.itemMenu.convertToMaster");
        assert!(d.app().session.project.item(filmcraft_engine::project::ItemId(sub)).unwrap().as_media().is_some(), "converted");
    } else {
        panic!("subclip row not shown: {:?}", d.ok("ui.elements", json!({"prefix": "project.item."})));
    }
}

/// #201: the clip's right-click Speed/Duration… opens the dialog instead of applying 50%; OK
/// applies the speed typed there, Cancel leaves the clip alone.
#[test]
fn speed_duration_from_the_clip_menu_opens_the_dialog() {
    let mut d = Driver::new();
    let c = d.v1(0);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", c.id.0), "button": "right"}));
    d.frames(3);
    d.click("timeline.clipMenu.clip.speedDuration");
    assert_eq!(d.v1(0).speed, 1.0, "nothing applied yet");
    let dlg = d.app().ui.clip_dialog.clone().expect("the dialog opened");
    assert_eq!(dlg.command, "clip.speedDuration");
    assert_eq!(dlg.params["speed"], json!(100.0), "starts at the clip's speed");
    assert!(d.has("speedDuration.reverse") && d.has("speedDuration.interpolation.frameBlending"));
    d.click("speedDuration.cancel");
    assert!(d.app().ui.clip_dialog.is_none());
    assert_eq!(d.v1(0).speed, 1.0, "Cancel leaves it");

    d.menu("clip.speedDuration");
    if let Some(dlg) = d.app().ui.clip_dialog.as_mut() {
        dlg.params["speed"] = json!(200.0);
    }
    d.click("speedDuration.interpolation.frameBlending");
    assert!(d.has("speedDuration.maintainPitch"), "upstream 0.17: Maintain Audio Pitch");
    d.click("speedDuration.maintainPitch");
    d.click("speedDuration.ok");
    let got = d.v1(0);
    assert_eq!(got.speed, 2.0);
    assert_eq!(got.time_interpolation, filmcraft_project::TimeInterpolation::FrameBlending);
    assert!(got.maintain_pitch, "the checkbox turned Maintain Audio Pitch on");
    // reopened, it shows the clip's setting; OK without touching it leaves it as it is
    d.menu("clip.speedDuration");
    assert_eq!(d.app().ui.clip_dialog.as_ref().map(|g| g.params["maintainPitch"].clone()), Some(json!(true)));
    d.click("speedDuration.ok");
    assert!(d.v1(0).maintain_pitch);
}

/// #786: the clip's right-click Label menu lists the labels by the user's names (with their
/// colours, as Edit ▸ Label does) and each choice labels the clip.
#[test]
fn the_clip_menu_label_choices_use_the_user_names() {
    let mut d = Driver::new();
    let key = filmcraft_engine::settings::label_id(Label::Iris);
    d.app().session.prefs.labels.colors.get_mut(&key).unwrap().name = "Interviews".into();
    let c = d.v1(0);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", c.id.0), "button": "right"}));
    d.frames(3);
    d.click("timeline.clipMenu.edit.label");
    let choice = d.ok("ui.elements", json!({"prefix": "timeline.clipMenu.label.Iris"}));
    assert_eq!(choice[0]["label"], json!("Interviews"), "{choice}");
    d.click("timeline.clipMenu.label.Iris");
    assert_eq!(d.v1(0).label, Label::Iris);
}

/// #1018: Scene Edit Detection… is in the clip's right-click menu and opens its dialog.
#[test]
fn scene_edit_detection_from_the_clip_menu_opens_the_dialog() {
    let mut d = Driver::new();
    let c = d.v1(0);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", c.id.0), "button": "right"}));
    d.frames(3);
    d.click("timeline.clipMenu.clip.sceneEditDetection");
    for id in ["sceneDetect.applyCuts", "sceneDetect.createSubclips", "sceneDetect.generateMarkers", "sceneDetect.ok"] {
        assert!(d.has(id), "{id}");
    }
    d.click("sceneDetect.cancel");
    assert!(!d.has("sceneDetect.ok"));
}

#[test]
fn quitting_with_unsaved_changes_asks_to_save() {
    let mut d = Driver::new();
    d.edit();
    // the close is cancelled and the prompt asks instead
    d.request_close();
    assert!(d.sent(&egui::ViewportCommand::CancelClose), "the window must stay open");
    d.frames(2);
    assert!(d.has("quit.save") && d.has("quit.dontSave") && d.has("quit.cancel"));
    // Cancel keeps the app and the changes
    d.click("quit.cancel");
    assert!(d.app().ui.clip_dialog.is_none());
    assert!(d.app().session.is_dirty() && !d.app().quit_confirmed);
    d.request_close();
    assert!(d.sent(&egui::ViewportCommand::CancelClose), "asks again");
    d.frames(2);
    // Don't Save discards the changes (and their recovery snapshot) and closes the window
    d.click("quit.dontSave");
    assert!(d.app().quit_confirmed && !d.app().session.is_dirty());
    assert!(d.app().ui.clip_dialog.is_none());
    d.request_close();
    assert!(!d.sent(&egui::ViewportCommand::CancelClose), "the confirmed quit goes through");
}

/// #1943: the macOS menu bar's Quit (Cmd+Q) sends `app.quit` to the command inbox; with unsaved
/// changes that closes the window through the prompt instead of quitting outright.
#[test]
fn native_menu_quit_with_unsaved_changes_asks_to_save() {
    let mut d = Driver::new();
    d.edit();
    let (tx, rx) = channel();
    d.app().command_inbox = Some(rx);
    tx.send("app.quit".to_string()).unwrap();
    d.frames(1);
    assert!(d.sent(&egui::ViewportCommand::Close), "Quit asks the window to close");
    assert!(!d.app().quit_confirmed, "nothing is confirmed yet");
    // the window's close request is cancelled and the prompt asks instead
    d.request_close();
    assert!(d.sent(&egui::ViewportCommand::CancelClose), "the window must stay open");
    d.frames(2);
    assert!(d.has("quit.save") && d.has("quit.dontSave") && d.has("quit.cancel"));
    assert!(d.app().session.is_dirty());
}

#[test]
fn quit_save_on_a_new_project_uses_the_save_dialog_and_scripted_quit_does_not_ask() {
    let path = std::env::temp_dir().join(format!("fc-quit-save-{}.fcproj", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut d = Driver::new();
    d.app().session.path = None;
    d.edit();
    let picked = path.to_string_lossy().into_owned();
    let mut answers = vec![None, Some(picked)];
    d.app().hooks.pick_save = Some(Box::new(move |_| if answers.is_empty() { None } else { answers.remove(0) }));
    d.request_close();
    d.frames(2);
    // the Save dialog is cancelled: back to the prompt, nothing quits
    d.click("quit.save");
    assert!(d.app().ui.clip_dialog.is_some() && !d.app().quit_confirmed);
    // saved: the project is written and the window closes
    d.click("quit.save");
    assert!(d.app().quit_confirmed && !d.app().session.is_dirty());
    assert!(path.exists(), "saved to the chosen file");
    let _ = std::fs::remove_file(&path);
    d.request_close();
    assert!(!d.sent(&egui::ViewportCommand::CancelClose));
    // the control channel's app.quit quits without the prompt
    let mut d = Driver::new();
    d.edit();
    d.ok("app.quit", json!({}));
    assert!(d.app().quit_confirmed);
}

/// #580: Escape while dragging a value in a dialog puts the value back and keeps the dialog open;
/// Escape with no drag still closes it.
#[test]
fn escape_mid_drag_reverts_the_field_and_keeps_the_dialog() {
    let mut d = Driver::new();
    let c = d.v1(0);
    d.exec("timeline.select", json!({"clips": [c.id.0]}));
    d.menu("clip.speedDuration");
    let els = d.ok("ui.elements", json!({"prefix": "speedDuration.speed"}));
    let r: Vec<f32> = els.as_array().unwrap().iter().find(|e| e["id"] == "speedDuration.speed").expect("speed field")["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    let from = egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let speed = |d: &mut Driver| d.app().ui.clip_dialog.as_ref().map(|g| g.params["speed"].clone());
    let drag = |d: &mut Driver, escape: bool| {
        let mut send = |e: egui::Event| {
            d.harness.input_mut().events.push(e);
            d.frames(1);
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        send(egui::Event::PointerMoved(from));
        send(button(from, true));
        for k in 1..=10 {
            send(egui::Event::PointerMoved(from + egui::vec2(4.0 * k as f32, 0.0)));
            if escape && k == 5 {
                send(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
            }
        }
        send(button(from + egui::vec2(40.0, 0.0), false));
        d.frames(3);
    };
    drag(&mut d, true);
    assert_eq!(speed(&mut d), Some(json!(100.0)), "the speed it had before the drag, and the dialog is still open");
    drag(&mut d, false);
    assert_ne!(speed(&mut d), Some(json!(100.0)), "without Escape the same drag changes the speed");
    d.ok("ui.key", json!({"key": "Escape"}));
    d.frames(2);
    assert!(d.app().ui.clip_dialog.is_none(), "Escape with no drag closes the dialog");
    assert_eq!(d.v1(0).speed, 1.0, "and applies nothing");
}

#[test]
fn clip_context_menu_adds_a_marker_at_the_playhead_with_one_undo() {
    for audio in [false, true] {
        let mut d = Driver::new();
        d.exec("markers.clearAll", json!({}));
        d.exec("playhead.set", json!({"frame": 35}));
        let seq = d.app().session.active_sequence().unwrap();
        let clip = if audio { seq.audio_tracks[0].items[0].id } else { seq.video_tracks[0].items[0].id };
        let playhead = d.app().session.playhead();
        let before = d.app().session.project.clone();
        let history = d.app().session.history.undo.len();
        d.ok("ui.click", json!({"id": format!("timeline.clip.{}", clip.0), "button": "right", "fy": 0.3}));
        d.frames(3);
        assert!(d.has("timeline.clipMenu.markers.add"), "Add Marker is available on video and audio clips");
        d.click("timeline.clipMenu.markers.add");
        let markers = &d.app().session.active_sequence().unwrap().markers;
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].start, playhead);
        assert_eq!(d.app().session.history.undo.len(), history + 1);
        let after = d.app().session.project.clone();
        d.exec("edit.undo", json!({}));
        assert_eq!(serde_json::to_value(&*d.app().session.project).unwrap(), serde_json::to_value(&*before).unwrap());
        d.exec("edit.redo", json!({}));
        assert_eq!(serde_json::to_value(&*d.app().session.project).unwrap(), serde_json::to_value(&*after).unwrap());
    }
}

#[test]
fn audio_channels_applies_to_every_selected_project_clip() {
    let mut d = Driver::new();
    let with_sound: Vec<u64> = {
        let p = &d.app().session.project;
        let mut v: Vec<u64> = p.items.values().filter(|i| i.as_media().is_some_and(|m| m.info.has_audio())).map(|i| i.id.0).collect();
        v.sort();
        v
    };
    assert!(with_sound.len() >= 2, "the demo project has several clips with sound");
    let pair = [with_sound[0], with_sound[1]];
    d.exec("project.select", json!({"items": pair}));
    d.menu("clip.audioChannels");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().info["selected"], 2);
    d.click("audioChannels.format.adaptive");
    d.click("audioChannels.ok");
    for id in pair {
        let m = d.app().session.project.item(filmcraft_engine::project::ItemId(id)).unwrap().as_media().unwrap();
        assert!(m.interpret.audio_channels.as_ref().is_some_and(|a| a.format == filmcraft_engine::project::AudioChannels::Adaptive), "item {id}");
    }
}

/// Right-clicking one of several selected clips and choosing Audio Channels… changes all of them, not only the
/// clip under the pointer.
#[test]
fn project_context_menu_audio_channels_keeps_the_selection() {
    let mut d = Driver::new();
    d.ok("ui.panel.show", json!({"panel": "Project"}));
    d.exec("project.view.set", json!({"view": "list"}));
    d.frames(4);
    // open the bins so the rows are drawn
    for bin in [1, 2] {
        if d.has(&format!("project.bin.{bin}.toggle")) {
            d.click(&format!("project.bin.{bin}.toggle"));
        }
    }
    d.frames(3);
    // two clips with sound whose rows are on screen
    let with_sound: Vec<u64> = {
        let p = &d.app().session.project;
        let mut v: Vec<u64> = p.items.values().filter(|i| i.as_media().is_some_and(|m| m.info.has_audio())).map(|i| i.id.0).collect();
        v.sort();
        v
    };
    let shown: Vec<u64> = with_sound.into_iter().filter(|i| d.has(&format!("project.item.{i}"))).collect();
    assert!(shown.len() >= 2, "two clips with sound are listed: {shown:?}");
    let pair = [shown[0], shown[1]];
    d.exec("project.select", json!({"items": pair}));
    d.frames(3);
    d.ok("ui.click", json!({"id": format!("project.item.{}", pair[1]), "button": "right"}));
    d.frames(3);
    d.click("project.itemMenu.audioChannels");
    let dialog = d.app().ui.clip_dialog.clone().expect("the dialog is open");
    assert_eq!(dialog.info["selected"], 2, "both clips stay selected");
    d.click("audioChannels.format.adaptive");
    d.click("audioChannels.ok");
    for id in pair {
        let m = d.app().session.project.item(filmcraft_engine::project::ItemId(id)).unwrap().as_media().unwrap();
        assert!(m.interpret.audio_channels.as_ref().is_some_and(|a| a.format == filmcraft_engine::project::AudioChannels::Adaptive), "item {id}");
    }
}

#[test]
fn create_captions_dialog_starts_at_premieres_values_and_makes_the_track() {
    let mut d = Driver::new();
    let (item, sin) = {
        let q = d.app().session.active_sequence().unwrap();
        let a = &q.audio_tracks[0].items[0];
        (a.item.0, a.source_in.0)
    };
    let sec = |x: f64| sin + (x * 254_016_000_000.0) as i64;
    let words: Vec<Value> = ["One", "two", "three", "four", "five", "six", "seven", "eight"]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": sec(i as f64 * 0.5), "end": sec(i as f64 * 0.5 + 0.4)}))
        .collect();
    d.exec("transcript.set", json!({"item": item, "transcript": {"language": "en", "words": words}}));
    d.menu("transcript.createCaptions");
    let p = d.app().ui.clip_dialog.as_ref().expect("the dialog opens").params.clone();
    assert_eq!((p["maxChars"].as_u64(), p["minSeconds"].as_f64(), p["gapFrames"].as_u64(), p["lines"].as_u64()), (Some(42), Some(3.0), Some(2), Some(1)));
    for id in [
        "createCaptions.maxChars",
        "createCaptions.minSeconds",
        "createCaptions.gapFrames",
        "createCaptions.lines.1",
        "createCaptions.lines.2",
        "createCaptions.ok",
    ] {
        assert!(d.has(id), "{id}");
    }
    d.ok("ui.set", json!({"clipDialog": {"maxChars": 12.0}}));
    d.click("createCaptions.lines.2");
    d.click("createCaptions.ok");
    assert!(d.app().ui.clip_dialog.is_none());
    let q = d.app().session.active_sequence().unwrap();
    let n = q.caption_tracks.first().map_or(0, |t| t.captions.len());
    assert!(n > 1, "12 characters a line splits eight words into several captions: {n}");
}

/// Right-clicking the range's ruler (the Program monitor's scrub bar, the Timeline's time ruler) offers Clear In / Out / In and Out, as in
/// Premiere; each takes the marks off with one undo step.
#[test]
fn right_clicking_a_ruler_clears_the_in_and_out_marks() {
    // (the Program bar is right-clicked inside the marked range, where the range's own handles sit)
    for (bar, prefix, fx) in [("program.scrubBar", "program.scrubMenu", 0.03), ("timeline.ruler", "timeline.rulerMenu", 0.6)] {
        let mut d = Driver::new();
        let marks = |d: &mut Driver| {
            let q = d.app().session.active_sequence().unwrap();
            (q.mark_in.is_some(), q.mark_out.is_some())
        };
        d.exec("markers.clearInOut", json!({"target": "program"}));
        d.exec("markers.markIn", json!({"target": "program", "time": 0}));
        d.exec("markers.markOut", json!({"target": "program", "time": filmcraft_time::Tick::from_seconds_f64(3.0).0}));
        assert_eq!(marks(&mut d), (true, true));
        let history = d.app().session.history.undo.len();
        // clear just the In
        d.ok("ui.click", json!({"id": bar, "button": "right", "fx": fx}));
        d.frames(3);
        assert!(d.has(&format!("{prefix}.markers.clearIn")), "{bar}: the menu is there");
        d.click(&format!("{prefix}.markers.clearIn"));
        assert_eq!(marks(&mut d), (false, true), "{bar}");
        // both
        d.ok("ui.click", json!({"id": bar, "button": "right", "fx": fx}));
        d.frames(3);
        d.click(&format!("{prefix}.markers.clearInOut"));
        assert_eq!(marks(&mut d), (false, false), "{bar}");
        assert_eq!(d.app().session.history.undo.len(), history + 2, "one undo step each");
        d.exec("edit.undo", json!({}));
        assert_eq!(marks(&mut d), (false, true), "{bar}: undo brings the Out back");
    }
}

/// The same menu on the Source monitor's scrub bar clears the clip's In and Out.
#[test]
fn right_clicking_the_source_ruler_clears_the_clips_in_and_out() {
    let mut d = Driver::new();
    let item = d.app().session.active_sequence().unwrap().video_tracks[0].items[0].item;
    d.exec("source.open", json!({"item": item.0}));
    d.frames(3);
    let marks = |d: &mut Driver| {
        let v = filmcraft_engine::clip_ops::source_view(&d.app().session, item).unwrap();
        (v.mark_in.is_some(), v.mark_out.is_some())
    };
    d.exec("markers.clearInOut", json!({"target": "source"}));
    assert_eq!(marks(&mut d), (false, false));
    d.exec(
        "project.setMarks",
        json!({"item": item.0, "in": filmcraft_time::Tick::from_seconds_f64(0.5).0, "out": filmcraft_time::Tick::from_seconds_f64(1.5).0}),
    );
    d.frames(3);
    assert_eq!(marks(&mut d), (true, true));
    d.ok("ui.click", json!({"id": "source.scrubBar", "button": "right", "fx": 0.85}));
    d.frames(3);
    assert!(d.has("source.scrubMenu.markers.clearOut"));
    d.click("source.scrubMenu.markers.clearOut");
    assert_eq!(marks(&mut d), (true, false));
    d.frames(10);
    d.ok("ui.click", json!({"id": "source.scrubBar", "button": "right", "fx": 0.7}));
    d.frames(3);
    d.click("source.scrubMenu.markers.clearInOut");
    assert_eq!(marks(&mut d), (false, false));
}

/// A clip's right-click menu replaces it with the clip selected in the Project panel (Replace With Clip ▸ From Bin), keeping its place.
#[test]
fn a_clips_menu_replaces_it_with_the_clip_selected_in_the_bin() {
    let mut d = Driver::new();
    let (clip, was) = {
        let c = d.v1(0);
        (c.id, c.item)
    };
    let other = d.app().session.project.items.values().find(|i| i.id != was && i.as_media().is_some_and(|m| m.info.has_video())).map(|i| i.id).unwrap();
    d.exec("project.select", json!({"items": [other.0]}));
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", clip.0), "button": "right", "fy": 0.3}));
    d.frames(3);
    assert!(d.has("timeline.clipMenu.clip.replaceFromBin"), "the menu offers it");
    d.click("timeline.clipMenu.clip.replaceFromBin");
    let now = d.app().session.active_sequence().unwrap().find_item(clip).map(|(_, it)| it.item);
    assert_eq!(now, Some(other), "the clip is now the one from the bin");
}

/// The Timeline ruler's menu also marks In / Out and adds a marker at the playhead (the monitors' bars keep the shorter menu).
#[test]
fn the_timeline_rulers_menu_marks_in_out_and_adds_a_marker_at_the_playhead() {
    let mut d = Driver::new();
    d.exec("markers.clearAll", json!({}));
    d.exec("markers.clearInOut", json!({"target": "program"}));
    d.exec("playhead.set", json!({"frame": 35}));
    let playhead = d.app().session.playhead();
    d.ok("ui.click", json!({"id": "timeline.ruler", "button": "right", "fx": 0.6}));
    d.frames(3);
    for cmd in ["markers.markIn", "markers.markOut", "markers.markClip", "markers.markSelection", "markers.add", "markers.clearInOut"] {
        assert!(d.has(&format!("timeline.rulerMenu.{cmd}")), "{cmd} is in the ruler menu");
    }
    d.click("timeline.rulerMenu.markers.markIn");
    assert_eq!(d.app().session.active_sequence().unwrap().mark_in, Some(playhead), "Mark In puts the In at the playhead");
    d.ok("ui.click", json!({"id": "timeline.ruler", "button": "right", "fx": 0.6}));
    d.frames(3);
    d.click("timeline.rulerMenu.markers.add");
    let markers = &d.app().session.active_sequence().unwrap().markers;
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].start, playhead);
    // the program monitor's bar offers no marking entries
    d.ok("ui.click", json!({"id": "program.scrubBar", "button": "right", "fx": 0.6}));
    d.frames(3);
    assert!(d.has("program.scrubMenu.markers.clearIn") && !d.has("program.scrubMenu.markers.markIn"));
}
