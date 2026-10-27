//! The graphics cards in the top bar: a meter for each card, and the GPU button (only with more than one card).

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use filmcraft_ui_egui::gpu_bar::{GpuCard, GpuLoad, GpuMeter};
use serde_json::{Value, json};

struct Cards(Vec<(&'static str, u64, f32, u32)>);

impl GpuMeter for Cards {
    fn cards(&self) -> Vec<GpuCard> {
        self.0.iter().map(|c| GpuCard { name: c.0.into(), vram_mb: c.1 }).collect()
    }
    fn loads(&self) -> Vec<GpuLoad> {
        self.0.iter().map(|c| GpuLoad { utilization: c.2, vram_used_mb: c.3, app_utilization: c.2 / 2.0 }).collect()
    }
}

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new(cards: Option<Cards>) -> Self {
        let (tx, rx) = channel();
        let mut app = FilmcraftApp::new(Session::default()).with_control(rx);
        if let Some(cards) = cards {
            app.set_gpu_meter(Box::new(cards));
        }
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
    fn rect(&mut self, id: &str) -> [f64; 4] {
        let v = self.call("ui.elements", json!({"prefix": id}));
        let e = v["result"].as_array().unwrap().iter().find(|e| e["id"] == id).unwrap_or_else(|| panic!("no element {id}")).clone();
        let r: Vec<f64> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        [r[0], r[1], r[2], r[3]]
    }
}

#[test]
fn one_card_shows_a_meter_and_no_choice() {
    let mut d = Driver::new(Some(Cards(vec![("NVIDIA GeForce RTX 5060", 8192, 12.0, 1024)])));
    assert!(d.has("topbar.gpu.meter.0"));
    assert!(!d.has("topbar.gpu.chip"), "nothing to choose between");
}

#[test]
fn no_cards_show_nothing() {
    let mut d = Driver::new(None);
    assert!(!d.has("topbar.gpu.meter.0") && !d.has("topbar.gpu.chip"));
    let mut d = Driver::new(Some(Cards(vec![])));
    assert!(!d.has("topbar.gpu.meter.0") && !d.has("topbar.gpu.chip"));
}

#[test]
fn two_cards_show_two_meters_and_the_choice() {
    let mut d = Driver::new(Some(Cards(vec![("NVIDIA GeForce RTX 5060", 8192, 12.0, 1024), ("AMD Radeon RX 9060 XT", 16384, 95.0, 2)])));
    assert!(d.has("topbar.gpu.meter.0") && d.has("topbar.gpu.meter.1"));
    assert!(d.has("topbar.gpu.chip"));
    let chip = d.rect("topbar.gpu.chip");
    let menus = d.rect("header.mode.import");
    assert!(chip[1] < menus[1], "in the row above the Import / Edit / Export row");
    let r = d.call("ui.click", json!({"id": "topbar.gpu.chip"}));
    assert_eq!(r["ok"], json!(true), "{r}");
    d.frames(4);
    assert!(d.has("topbar.gpu.app.auto") && d.has("topbar.gpu.ai.auto") && d.has("topbar.gpu.ai.cpu"), "both choices are in the popup");
}

/// With `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` the top bar is also rendered offscreen to `gpu-bar-*.png`.
#[test]
fn snapshot_of_the_top_bar() {
    let Some(dir) = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").map(std::path::PathBuf::from) else { return };
    let (tx, rx) = channel();
    let mut app = FilmcraftApp::new(Session::default()).with_control(rx);
    app.set_gpu_meter(Box::new(Cards(vec![("NVIDIA GeForce RTX 5060", 8192, 12.0, 1024), ("AMD Radeon RX 9060 XT", 16384, 83.0, 2300)])));
    let harness = Harness::builder().with_size(egui::vec2(1600.0, 400.0)).with_max_steps(10_000).wgpu().build_eframe(move |_cc| app);
    let mut d = Driver { harness, tx };
    d.frames(4);
    std::fs::create_dir_all(&dir).unwrap();
    if let Ok(img) = d.harness.render() {
        img.save(dir.join("gpu-bar-closed.png")).unwrap();
    }
    d.call("ui.click", json!({"id": "topbar.gpu.chip"}));
    d.frames(6);
    if let Ok(img) = d.harness.render() {
        img.save(dir.join("gpu-bar-open.png")).unwrap();
    }
}
