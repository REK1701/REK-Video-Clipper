//! Send to Media Converter Lite from the app: the Export tab's button (a timeline job with a project snapshot), the Project
//! panel's file command (a flat-file job), and the queue column listing what Lite reports back. Hand-offs go to a folder of the
//! test's own, never to the real inbox. With `FILMCRAFT_UI_SHOTS=<dir>` the Export tab is also rendered with wgpu.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    dir: PathBuf,
    shots: Option<PathBuf>,
}

impl Driver {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/export-tests").join(format!("lite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        s.export_presets.set_dir(&dir.join("data"));
        s.lite_root = Some(dir.join("handoff"));
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(s).with_control(rx);
        let shots = std::env::var_os("FILMCRAFT_UI_SHOTS").map(PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if shots.is_some() {
            b = b.wgpu();
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, dir, shots };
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

    fn inbox(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.join("handoff").join("inbox"))
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    fn shot(&mut self, name: &str) {
        let Some(dir) = self.shots.clone() else { return };
        self.frames(2);
        match self.harness.render() {
            Ok(img) => {
                std::fs::create_dir_all(&dir).unwrap();
                img.save(dir.join(format!("{name}.png"))).unwrap();
            }
            Err(e) => eprintln!("shot {name} skipped: {e}"),
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_export_tab_sends_the_sequence_and_the_queue_column_follows_lite() {
    let mut d = Driver::new("export");
    d.ok("ui.set", json!({"mode": "export"}));
    let loc = d.dir.to_string_lossy().to_string();
    d.ok("ui.set", json!({"export": {"preset": "Waveform Audio 48 kHz 16-bit", "location": loc, "fileName": "ToLite", "range": "custom", "customStart": 0.0, "customEnd": 0.25}}));
    d.frames(2);
    assert!(d.has("export.sendToLite"), "the Send to Media Converter Lite button is on the Export tab");
    assert!(d.inbox().is_empty());
    d.shot("lite-export-tab");
    d.click("export.sendToLite");
    let inbox = d.inbox();
    assert_eq!(inbox.len(), 2, "{inbox:?}");
    assert!(inbox.iter().any(|n| n.ends_with(".rekjob.json")) && inbox.iter().any(|n| n.ends_with(".project.json")), "{inbox:?}");
    assert!(d.app().ui.status.contains("ToLite.wav") && d.app().ui.status.contains("Start"), "{}", d.app().ui.status);
    assert_eq!(d.app().session.lite_sent.len(), 1);
    assert!(d.has("export.lite.job.0"), "the queue column lists the job");
    // Lite takes the job and reports progress
    let id = d.app().session.lite_sent[0].id.clone();
    let root = d.dir.join("handoff");
    std::fs::remove_file(root.join("inbox").join(format!("{id}.rekjob.json"))).unwrap();
    std::fs::create_dir_all(root.join("status")).unwrap();
    let status = json!({"schema": "rek.handoff.status/1", "id": id, "state": "running", "progress": 0.4, "updatedAt": "2026-11-07T14:03:40Z",
        "outputs": [{"label": "x", "state": "running", "progress": 0.4, "path": null, "error": null}], "warnings": [], "error": null});
    std::fs::write(root.join("status").join(format!("{id}.status.json")), status.to_string()).unwrap();
    d.ok("ui.set", json!({"mode": "export"}));
    // the column re-reads the status files about once a second
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(120));
        d.frames(2);
    }
    d.shot("lite-export-tab-running");
    let jobs = d.ok("engine.execute", json!({"command": "export.lite.status", "params": {}}));
    assert_eq!(jobs["jobs"][0]["state"], "running");
}

#[test]
fn the_project_panel_sends_a_file_with_the_export_tabs_settings() {
    let mut d = Driver::new("file");
    let item = {
        let p = &d.app().session.project;
        p.items.values().find(|i| matches!(i.as_media().map(|m| &m.media), Some(filmcraft_project::MediaRef::File { .. }))).map(|i| i.id)
    };
    let Some(item) = item else {
        eprintln!("skipped: the demo project has no file media");
        return;
    };
    let loc = d.dir.join("out").to_string_lossy().to_string();
    d.ok("ui.set", json!({"export": {"preset": "Waveform Audio 48 kHz 16-bit", "location": loc}}));
    d.ok("ui.menu.invoke", json!({"id": "projectPanel.sendToLite", "params": {"items": [item.0]}}));
    d.frames(2);
    let inbox = d.inbox();
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    let job: Value = serde_json::from_str(&std::fs::read_to_string(d.dir.join("handoff").join("inbox").join(&inbox[0])).unwrap()).unwrap();
    assert_eq!(job["source"]["kind"], "file");
    assert_eq!(job["outputs"][0]["settings"]["format"], "wav");
    assert!(job["outputs"][0]["settings"]["path"].as_str().unwrap().starts_with(&loc));
}
