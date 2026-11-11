//! REK Video Clipper's rule: with no project open the Import screen is the only screen; creating or opening a project lands in Edit;
//! closing it comes back to Import.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use filmcraft_ui_egui::state::Mode;
use serde_json::{Value, json};

/// A file the OS dropped on the window, as the native integration hands it to egui.
#[derive(Debug)]
struct OsFile(PathBuf);

impl egui::DroppedFile for OsFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    dir: PathBuf,
}

impl Driver {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/export-tests").join(format!("gate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = channel();
        let mut app = FilmcraftApp::new(Session::default()).with_control(rx);
        app.require_project = true;
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, dir };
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

    fn app(&mut self) -> &mut FilmcraftApp {
        self.harness.state_mut()
    }

    fn mode(&mut self) -> Mode {
        self.app().ui.mode
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn only_the_import_screen_exists_until_a_project_is_open() {
    let mut d = Driver::new("only-import");
    assert_eq!(d.mode(), Mode::Import);
    assert!(!d.app().project_open());
    // every way of asking for another screen is turned down
    d.app().ui.mode = Mode::Edit;
    d.frames(2);
    assert_eq!(d.mode(), Mode::Import, "a script setting Edit");
    for tab in ["header.mode.edit", "header.mode.export"] {
        let v = d.call("ui.click", json!({"id": tab}));
        d.frames(3);
        assert_eq!(d.mode(), Mode::Import, "clicking {tab}: {v}");
    }
    d.app().ui.mode = Mode::Export;
    d.frames(2);
    assert_eq!(d.mode(), Mode::Import, "a script setting Export");
}

#[test]
fn creating_a_project_opens_edit_and_closing_it_returns_to_import() {
    let mut d = Driver::new("create-close");
    let parent = d.dir.to_string_lossy().to_string();
    let r = d.call("engine.execute", json!({"command": "rek.project.new", "params": {"name": "Gate Test", "parent": parent}}));
    assert_eq!(r["ok"], json!(true), "{r}");
    d.frames(4);
    assert!(d.app().project_open());
    assert_eq!(d.mode(), Mode::Edit, "a new project opens in Edit");
    // the other screens work now
    let v = d.call("ui.click", json!({"id": "header.mode.export"}));
    d.frames(3);
    assert_eq!(d.mode(), Mode::Export, "{v}");
    d.app().ui.mode = Mode::Edit;
    // closing the project comes back to the Import screen
    let r = d.call("engine.execute", json!({"command": "file.closeProject", "params": {"force": true}}));
    assert_eq!(r["ok"], json!(true), "{r}");
    d.frames(4);
    assert!(!d.app().project_open());
    assert_eq!(d.mode(), Mode::Import, "a closed project leaves only Import");
}

#[test]
fn files_dropped_with_no_project_are_not_imported() {
    let mut d = Driver::new("drop");
    let media = d.dir.join("clip.wav");
    std::fs::write(&media, b"RIFF").unwrap();
    let before = d.app().session.project.items.len();
    d.harness.input_mut().dropped_files.push(std::sync::Arc::new(OsFile(media)));
    d.frames(1);
    d.harness.input_mut().dropped_files.clear();
    d.frames(2);
    assert_eq!(d.app().session.project.items.len(), before, "nothing was imported");
    assert!(d.app().ui.status.contains("project"), "{}", d.app().ui.status);
}

#[test]
fn the_version_is_shown_in_the_header_as_two_numbers() {
    let mut d = Driver::new("version");
    let v = d.call("ui.elements", json!({"prefix": "header.version"}));
    let label = v["result"].as_array().and_then(|a| a.first()).and_then(|e| e["label"].as_str().or_else(|| e["name"].as_str())).unwrap_or("").to_string();
    assert!(label.starts_with('V') && label.matches('.').count() == 1, "{v}");
}
