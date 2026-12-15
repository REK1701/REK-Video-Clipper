//! Headless UI tests of the Clip / Track Fx Editor windows (Parametric Equalizer, Graphic
//! Equalizer, Multiband Compressor, Dynamics): opened from Effect Controls ("Custom Setup ▸
//! Edit…") and from a mixer effect slot, driven by automation id and by pointer drags.
//!
//! Set `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` to also write PNGs of the windows (`fx-editor-*.png`).

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    snapshots: Option<std::path::PathBuf>,
}

impl Driver {
    fn demo() -> Self {
        let mut session = Session::default();
        session.execute("file.openDemoProject", json!({})).expect("demo project");
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(session).with_control(rx);
        let snapshots = std::env::var_os("FILMCRAFT_UI_SNAPSHOT_DIR").map(std::path::PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if snapshots.is_some() {
            b = b.wgpu();
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, snapshots };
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

    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.ok("engine.execute", json!({"command": command, "params": params}))
    }

    fn click(&mut self, id: &str) {
        self.ok("ui.click", json!({"id": id}));
        self.frames(2);
    }

    fn element(&mut self, id: &str) -> Option<[f32; 4]> {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        v.as_array()?.iter().find(|e| e["id"] == id).map(|e| {
            let r = &e["rect"];
            [r[0].as_f64().unwrap() as f32, r[1].as_f64().unwrap() as f32, r[2].as_f64().unwrap() as f32, r[3].as_f64().unwrap() as f32]
        })
    }

    fn ids(&mut self, prefix: &str) -> Vec<String> {
        let v = self.ok("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().filter_map(|e| e["id"].as_str().map(str::to_string)).collect()
    }

    /// Press on `id`, move by (dx, dy) over several frames, release.
    fn drag(&mut self, id: &str, dx: f32, dy: f32, steps: usize) {
        let r = self.element(id).unwrap_or_else(|| panic!("no element {id}"));
        let mut p = egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        let push = |d: &mut Self, e: egui::Event| d.harness.input_mut().events.push(e);
        push(self, egui::Event::PointerMoved(p));
        self.frames(1);
        push(self, egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        self.frames(1);
        for _ in 0..steps {
            p.x += dx / steps as f32;
            p.y += dy / steps as f32;
            push(self, egui::Event::PointerMoved(p));
            self.frames(1);
        }
        push(self, egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        self.frames(3);
    }

    fn snapshot(&mut self, name: &str) {
        let Some(dir) = self.snapshots.clone() else { return };
        self.frames(2);
        match self.harness.render() {
            Ok(img) => {
                std::fs::create_dir_all(&dir).unwrap();
                img.save(dir.join(format!("{name}.png"))).unwrap();
            }
            Err(e) => eprintln!("snapshot {name} skipped: {e}"),
        }
    }

    fn undo_len(&mut self) -> usize {
        self.exec("history.list", json!({}))["undo"].as_array().unwrap().len()
    }

    /// Audio clip on A1 (id) with `effect` applied and selected; Effect Controls showing it.
    fn audio_clip_with(&mut self, effect: &str) -> u64 {
        self.ok("ui.set", json!({"workspace": "Effects"}));
        let seq = self.exec("sequence.inspect", json!({}));
        let clip = &seq["audio"][0]["items"][0];
        let (id, start) = (clip["clip"].as_u64().unwrap(), clip["start"].as_i64().unwrap());
        self.exec("playhead.set", json!({"time": start}));
        // only the audio clip (Effect Controls prefers a linked video clip)
        self.exec("sequence.linkedSelection", json!({"on": false}));
        self.exec("timeline.select", json!({"clips": [id]}));
        self.exec("effects.apply", json!({"clips": [id], "effect": effect}));
        self.frames(3);
        // fold the fixed effects so the applied one's rows are on screen
        for fx in ["volume", "channel_volume", "panner"] {
            self.click(&format!("effectControls.effect.{fx}.twirl"));
        }
        id
    }

    fn clip_param(&mut self, clip: u64, effect: &str, param: &str) -> Value {
        let seq = self.exec("sequence.inspect", json!({}));
        let items = seq["audio"][0]["items"].as_array().unwrap().clone();
        let it = items.iter().find(|i| i["clip"] == clip).unwrap().clone();
        let fx = it["effects"].as_array().unwrap().iter().find(|e| e["effect"] == effect).unwrap().clone();
        fx["params"][param]["value"].clone()
    }
}

/// A parameter value from `sequence.inspect` (`"Float(3.5)"`, `"Bool(true)"`) or
/// `mixer.inspect` (plain JSON).
fn num(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim_start_matches("Float(").trim_start_matches("Choice(").trim_end_matches(')').parse().ok()))
        .unwrap_or(f64::NAN)
}

fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or(false) || v.as_str() == Some("Bool(true)")
}

#[test]
fn parametric_eq_editor_from_effect_controls() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("parametric_eq");
    d.click("effectControls.effect.parametric_eq.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.parametric_eq.");
    for id in ["plot", "node.hp", "node.low", "node.mid", "node.lp", "toggle.hp_on", "param.master_gain", "close"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.parametric_eq.{id}")), "{id} missing from {ids:?}");
    }
    // band toggle by id
    d.click("fxEditor.parametric_eq.toggle.hp_on");
    assert!(truthy(&d.clip_param(clip, "parametric_eq", "hp_on")));
    // dragging band 3 up boosts it — one undo step for the whole drag
    let undo0 = d.undo_len();
    d.drag("fxEditor.parametric_eq.node.mid", 0.0, -60.0, 6);
    let g = num(&d.clip_param(clip, "parametric_eq", "mid_gain"));
    assert!(g > 3.0, "mid gain after drag: {g}");
    assert_eq!(d.undo_len(), undo0 + 2, "frequency + gain committed on release");
    d.snapshot("fx-editor-parametric-eq");
    // Save Preset… in the editor saves the clip's effect (a mixer insert has no such button)
    d.click("fxEditor.parametric_eq.savePreset");
    d.click("savePreset.name");
    d.ok("ui.key", json!({"key": "Cmd+A"}));
    d.ok("ui.type", json!({"text": "My EQ"}));
    d.click("savePreset.ok");
    d.frames(3);
    let saved = d.exec("presets.list", json!({}));
    let mine = saved["presets"].as_array().unwrap().iter().find(|p| p["name"] == "My EQ").cloned().expect("saved from the editor");
    assert_eq!(mine["effects"], json!(["Parametric Equalizer"]), "{mine}");
    d.click("fxEditor.parametric_eq.close");
    assert!(d.ids("fxEditor.parametric_eq.").is_empty(), "window closed");
}

#[test]
fn graphic_eq_and_dynamics_editors() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("graphic_eq_30");
    d.click("effectControls.effect.graphic_eq_30.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.graphic_eq_30.param.");
    assert_eq!(ids.iter().filter(|i| i.starts_with("fxEditor.graphic_eq_30.param.b")).count(), 30, "{ids:?}");
    d.drag("fxEditor.graphic_eq_30.param.b17", 0.0, -40.0, 5);
    let g = num(&d.clip_param(clip, "graphic_eq_30", "b17"));
    assert!(g > 3.0, "1 kHz band after drag: {g}");
    d.click("fxEditor.graphic_eq_30.reset");
    assert_eq!(num(&d.clip_param(clip, "graphic_eq_30", "b17")), 0.0);
    d.snapshot("fx-editor-graphic-eq-30");
    d.click("fxEditor.graphic_eq_30.close");
    // Dynamics: the transfer curve and section toggles
    d.exec("effects.apply", json!({"clips": [clip], "effect": "dynamics_rack"}));
    d.frames(3);
    d.click("effectControls.effect.graphic_eq_30.twirl");
    d.click("effectControls.effect.dynamics_rack.edit");
    d.frames(3);
    assert!(d.element("fxEditor.dynamics_rack.curve").is_some());
    d.click("fxEditor.dynamics_rack.toggle.lim_on");
    assert!(truthy(&d.clip_param(clip, "dynamics_rack", "lim_on")));
    d.snapshot("fx-editor-dynamics");
}

#[test]
fn track_fx_editor_from_the_mixer_slot() {
    let mut d = Driver::demo();
    d.exec("mixer.addInsert", json!({"strip": "A1", "effect": "multiband_compressor"}));
    d.ok("ui.set", json!({"workspace": "Audio"}));
    d.frames(3);
    d.click("mixer.showEffects");
    d.click("mixer.A1.fx.0");
    d.click("mixer.A1.fx.0.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.multiband_compressor.");
    for id in ["xo1", "xo2", "xo3", "curve.1", "curve.4", "toggle.b2_solo", "param.b3_threshold", "toggle.lim_on"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.multiband_compressor.{id}")), "{id} missing from {ids:?}");
    }
    d.click("fxEditor.multiband_compressor.toggle.b2_solo");
    let m = d.exec("mixer.inspect", json!({}));
    let a1 = m["strips"].as_array().unwrap().iter().find(|s| s["ref"] == "A1").unwrap().clone();
    assert!(truthy(&a1["inserts"][0]["params"]["b2_solo"]), "solo set on the insert: {a1}");
    // dragging the mid crossover to the right raises it
    d.drag("fxEditor.multiband_compressor.xo2", 60.0, 0.0, 5);
    let m = d.exec("mixer.inspect", json!({}));
    let a1 = m["strips"].as_array().unwrap().iter().find(|s| s["ref"] == "A1").unwrap().clone();
    let xo2 = num(&a1["inserts"][0]["params"]["xo2"]);
    assert!(xo2 > 2200.0, "crossover after drag: {xo2} ({a1})");
    assert!(d.element("fxEditor.multiband_compressor.savePreset").is_none(), "presets are saved from clip effects");
    d.snapshot("fx-editor-multiband");
}

#[test]
fn dehummer_editor_has_the_base_notch_handle_and_premieres_controls() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("dehummer");
    d.click("effectControls.effect.dehummer.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.dehummer.");
    for id in ["plot", "node.base", "param.base", "param.q", "param.gain", "choice.harmonics", "param.slope", "toggle.hum_only", "power", "presets"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.dehummer.{id}")), "{id} missing from {ids:?}");
    }
    // Premiere's defaults: 60 Hz, Q 60, -60 dB, 8 harmonics, 50 % slope
    assert_eq!(num(&d.clip_param(clip, "dehummer", "base")), 60.0);
    assert_eq!(num(&d.clip_param(clip, "dehummer", "gain")), -60.0);
    assert_eq!(num(&d.clip_param(clip, "dehummer", "harmonics")), 8.0);
    d.snapshot("fx-editor-dehummer");
    // dragging the handle up makes the notch shallower (and moves it along)
    d.drag("fxEditor.dehummer.node.base", 40.0, -60.0, 6);
    assert!(num(&d.clip_param(clip, "dehummer", "gain")) > -60.0);
    assert!(num(&d.clip_param(clip, "dehummer", "base")) > 60.0);
    d.click("fxEditor.dehummer.toggle.hum_only");
    assert!(truthy(&d.clip_param(clip, "dehummer", "hum_only")));
    // the power switch turns the effect off
    d.click("fxEditor.dehummer.power");
    let seq = d.exec("sequence.inspect", json!({}));
    let it = seq["audio"][0]["items"].as_array().unwrap().iter().find(|i| i["clip"] == json!(clip)).unwrap().clone();
    let fx = it["effects"].as_array().unwrap().iter().find(|e| e["effect"] == "dehummer").unwrap().clone();
    assert_eq!(fx["enabled"], json!(false), "{fx}");
}

#[test]
fn dereverb_editor_focus_buttons_and_auto_gain() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("dereverb");
    d.click("effectControls.effect.dereverb.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.dereverb.");
    for id in ["plot", "focus.0", "focus.4", "param.amount", "toggle.auto_gain", "slider.gain", "param.gain"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.dereverb.{id}")), "{id} missing from {ids:?}");
    }
    assert_eq!(num(&d.clip_param(clip, "dereverb", "amount")), 40.0);
    d.click("fxEditor.dereverb.focus.2");
    assert_eq!(num(&d.clip_param(clip, "dereverb", "focus")), 2.0);
    d.snapshot("fx-editor-dereverb");
    d.click("fxEditor.dereverb.toggle.auto_gain");
    assert!(!truthy(&d.clip_param(clip, "dereverb", "auto_gain")));
    d.snapshot("fx-editor-dereverb-manual-gain");
}

#[test]
fn surround_reverb_editor_has_input_reverb_and_output_panels() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("surround_reverb");
    d.click("effectControls.effect.surround_reverb.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.surround_reverb.");
    for id in [
        "param.center_input",
        "param.lfe_input",
        "choice.impulse",
        "param.room_size",
        "param.damping_lf",
        "param.damping",
        "param.predelay",
        "param.width",
        "param.surround_width",
        "param.center_wet",
        "param.lr_balance",
        "param.fb_balance",
        "param.mix",
        "param.gain",
    ] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.surround_reverb.{id}")), "{id} missing from {ids:?}");
    }
    d.snapshot("fx-editor-surround-reverb");
    // the Impulse drop-down picks a room by its number
    d.click("fxEditor.surround_reverb.choice.impulse");
    d.frames(2);
    assert_eq!(num(&d.clip_param(clip, "surround_reverb", "impulse")), 3.0, "Cathedral is the default");
    // (close the list again, so it does not cover the sliders under it)
    d.click("fxEditor.surround_reverb.choice.impulse");
    // the Mix fader moves the wet level up and the dry level down
    d.drag("fxEditor.surround_reverb.slider.mix", 0.0, 40.0, 5);
    let (wet, dry) = (num(&d.clip_param(clip, "surround_reverb", "wet")), num(&d.clip_param(clip, "surround_reverb", "dry")));
    assert!(wet < 100.0 && (wet + dry - 100.0).abs() < 1e-6, "wet {wet} dry {dry}");
    // on a 5.1 sequence the meters show all six channels, and the scales set their values by where they are pressed
    d.exec("sequence.settings", json!({"mix": "5.1", "convertTracks": true}));
    d.frames(3);
    d.drag("fxEditor.surround_reverb.slider.fb_balance", 0.0, 60.0, 5);
    assert!(num(&d.clip_param(clip, "surround_reverb", "fb_balance")) < -20.0, "pulled towards the surrounds");
    d.drag("fxEditor.surround_reverb.slider.surround_width", 50.0, 0.0, 5);
    assert!(num(&d.clip_param(clip, "surround_reverb", "surround_width")) > 130.0);
    for side in ["input", "output"] {
        assert!(d.element(&format!("fxEditor.surround_reverb.meters.{side}")).is_some(), "{side} meters");
    }
    d.snapshot("fx-editor-surround-reverb-51");
    // the Presets menu sets every control at once, and offers what the user saved
    d.click("fxEditor.surround_reverb.presets");
    d.frames(2);
    d.snapshot("fx-editor-surround-reverb-presets");
    d.click("fxEditor.surround_reverb.preset.Surround Wash");
    d.frames(3);
    for (param, v) in [("room_size", 85.0), ("surround_width", 200.0), ("fb_balance", -70.0), ("wet", 30.0), ("dry", 70.0), ("predelay", 40.0)] {
        assert_eq!(num(&d.clip_param(clip, "surround_reverb", param)), v, "{param}");
    }
    let index = d.exec("sequence.inspect", json!({}))["audio"][0]["items"][0]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .position(|e| e["effect"] == "surround_reverb")
        .unwrap();
    d.exec("effects.setParam", json!({"clip": clip, "effect": index, "param": "room_size", "value": 42.0}));
    d.exec("presets.save", json!({"name": "My barn", "clip": clip, "effects": [index]}));
    d.frames(3);
    d.click("fxEditor.surround_reverb.presets");
    d.frames(2);
    assert!(d.element("fxEditor.surround_reverb.preset.My barn").is_some(), "the saved preset is in the menu");
    d.click("fxEditor.surround_reverb.preset.Cathedral");
    d.frames(3);
    assert_eq!(num(&d.clip_param(clip, "surround_reverb", "room_size")), 100.0);
}

#[test]
fn studio_reverb_editor_has_a_tail_plot_with_handles_and_dry_wet_faders() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("studio_reverb");
    d.click("effectControls.effect.studio_reverb.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.studio_reverb.");
    for id in ["plot", "node.predelay", "node.decay", "param.room", "param.decay", "param.damping", "param.predelay", "param.dry", "param.wet"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.studio_reverb.{id}")), "{id} missing from {ids:?}");
    }
    d.snapshot("fx-editor-studio-reverb");
    // dragging the end of the tail along makes the decay longer, and dragging the start along the pre-delay
    let (decay, pre) = (num(&d.clip_param(clip, "studio_reverb", "decay")), num(&d.clip_param(clip, "studio_reverb", "predelay")));
    d.drag("fxEditor.studio_reverb.node.decay", 60.0, 0.0, 5);
    assert!(num(&d.clip_param(clip, "studio_reverb", "decay")) > decay);
    d.drag("fxEditor.studio_reverb.node.predelay", 30.0, 0.0, 5);
    assert!(num(&d.clip_param(clip, "studio_reverb", "predelay")) > pre);
}

#[test]
fn denoise_editor_has_the_amount_handle_noise_only_and_gain() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("denoise");
    d.click("effectControls.effect.denoise.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.denoise.");
    for id in ["plot", "node.amount", "param.amount", "toggle.noise_only", "slider.gain", "param.gain"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.denoise.{id}")), "{id} missing from {ids:?}");
    }
    d.snapshot("fx-editor-denoise");
    let amount = num(&d.clip_param(clip, "denoise", "amount"));
    d.drag("fxEditor.denoise.node.amount", 0.0, 40.0, 5);
    assert!(num(&d.clip_param(clip, "denoise", "amount")) > amount, "dragging the handle down takes more off");
    d.click("fxEditor.denoise.toggle.noise_only");
    assert!(truthy(&d.clip_param(clip, "denoise", "noise_only")));
}

#[test]
fn pitch_shifter_editor_has_a_ruler_and_semitones_cents_and_ratio() {
    let mut d = Driver::demo();
    let clip = d.audio_clip_with("pitch_shifter");
    d.click("effectControls.effect.pitch_shifter.edit");
    d.frames(3);
    let ids = d.ids("fxEditor.pitch_shifter.");
    for id in ["ruler", "param.semitones", "param.cents", "param.ratio"] {
        assert!(ids.iter().any(|i| *i == format!("fxEditor.pitch_shifter.{id}")), "{id} missing from {ids:?}");
    }
    // dragging along the ruler sets the semitones, with the cents making up the rest
    d.drag("fxEditor.pitch_shifter.ruler", 100.0, 0.0, 5);
    let (st, cents) = (num(&d.clip_param(clip, "pitch_shifter", "semitones")), num(&d.clip_param(clip, "pitch_shifter", "cents")));
    assert!((3.0..=6.0).contains(&st), "semitones {st}, cents {cents}");
    d.snapshot("fx-editor-pitch-shifter");
}
