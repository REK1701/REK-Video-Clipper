//! Opening a project from Import (Home) switches to Edit, instead of staying on Home where the
//! project then only shows up in the Recent list.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use filmcraft_ui_egui::state::Mode;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new(session: Session) -> Self {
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
    fn exec(&mut self, command: &str, params: Value) {
        let (req, reply) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                assert_eq!(v["ok"], json!(true), "{command} failed: {v}");
                return;
            }
        }
        panic!("no reply to {command}");
    }
}

#[test]
fn opening_a_project_from_home_goes_to_edit() {
    let dir = std::env::temp_dir().join(format!("rek-open-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Show.fcproj").to_string_lossy().into_owned();
    let mut maker = Session::default();
    maker.execute("file.openDemoProject", json!({})).expect("demo project");
    maker.execute("file.saveAs", json!({"path": path})).expect("save");

    let mut d = Driver::new(Session::default());
    d.harness.state_mut().ui.mode = Mode::Import;
    d.frames(2);
    d.exec("file.open", json!({"path": path}));
    d.frames(3);
    assert_eq!(d.harness.state_mut().ui.mode, Mode::Edit);
    assert!(d.harness.state_mut().session.path.as_deref() == Some(path.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}
