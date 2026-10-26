//! The Rendering window shown while previews are rendered: progress, time left, Cancel and Hide.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::{Job, Session};
use filmcraft_export::Progress;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new() -> Self {
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(Session::default()).with_control(rx);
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

    fn call(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                return v;
            }
        }
        panic!("no reply to {method}");
    }

    fn has(&mut self, id: &str) -> bool {
        let v = self.call("ui.elements", json!({"prefix": id}));
        v["result"].as_array().unwrap().iter().any(|e| e["id"] == json!(id))
    }
}

/// A render job that is under way: 40 of 100 frames made.
fn running_job(session: &mut Session) -> Arc<Progress> {
    let progress = Arc::new(Progress::default());
    progress.total.store(100, Ordering::Relaxed);
    progress.done.store(40, Ordering::Relaxed);
    *progress.status.lock().unwrap() = "Rendering segment 2 of 3".into();
    let id = session.jobs.len() as u64 + 1;
    session.jobs.push(Job { id, label: "Rendering 3 preview segments".into(), progress: progress.clone(), result: Default::default() });
    progress
}

#[test]
fn a_render_in_progress_shows_its_window_which_cancels_and_hides() {
    let mut d = Driver::new();
    assert!(!d.has("render.dialog.cancel"), "nothing is rendering");
    let progress = running_job(&mut d.harness.state_mut().session);
    d.frames(3);
    assert!(d.has("render.dialog.progress") && d.has("render.dialog.cancel") && d.has("render.dialog.hide"));

    // Hide leaves the render going without the window
    let v = d.call("ui.click", json!({"id": "render.dialog.hide"}));
    assert_eq!(v["ok"], json!(true), "{v}");
    d.frames(3);
    assert!(!d.has("render.dialog.cancel"));
    assert!(!progress.cancel.load(Ordering::Relaxed));

    // a render that has finished takes its window away; the next one gets one
    progress.finished.store(true, Ordering::Relaxed);
    d.frames(2);
    let again = running_job(&mut d.harness.state_mut().session);
    d.frames(3);
    assert!(d.has("render.dialog.cancel"), "a new render shows the window again");
    let v = d.call("ui.click", json!({"id": "render.dialog.cancel"}));
    assert_eq!(v["ok"], json!(true), "{v}");
    d.frames(2);
    assert!(again.cancel.load(Ordering::Relaxed), "Cancel stops the render");
}
