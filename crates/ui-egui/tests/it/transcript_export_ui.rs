//! Headless UI tests of File ▸ Export ▸ Transcript… and the Transcript tab's Export… button: the settings dialog picks
//! the format and what to include, the host's save panel is asked for only that format's extension, and
//! `transcript.export` writes the file.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

/// What the save panel was asked for: filter label, extensions, suggested name.
type Asked = Arc<Mutex<Vec<(String, Vec<String>, String)>>>;

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    asked: Asked,
    /// The name the user types in the save panel next (else the suggested one is kept).
    typed: Arc<Mutex<Option<String>>>,
    #[allow(dead_code)]
    shots: Option<std::path::PathBuf>,
}

impl Driver {
    fn new(session: Session, save_to: std::path::PathBuf) -> Self {
        let (tx, rx) = channel();
        let asked = Asked::default();
        let log = asked.clone();
        let typed = Arc::<Mutex<Option<String>>>::default();
        let answer = typed.clone();
        let mut app = FilmcraftApp::new(session).with_control(rx);
        app.hooks.pick_save_as = Some(Box::new(move |filter, exts, suggested| {
            log.lock().unwrap().push((filter.to_string(), exts.iter().map(|e| e.to_string()).collect(), suggested.to_string()));
            let name = answer.lock().unwrap().take().unwrap_or_else(|| suggested.to_string());
            Some(save_to.join(name).to_string_lossy().into_owned())
        }));
        let shots = std::env::var_os("FILMCRAFT_UI_SHOTS").map(std::path::PathBuf::from);
        let mut b = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000);
        if shots.is_some() {
            b = b.wgpu().with_pixels_per_point(1.0);
        }
        let harness = b.build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx, asked, typed, shots };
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

    fn elements(&mut self, prefix: &str) -> Vec<(String, String)> {
        let v = self.ok("ui.elements", json!({"prefix": prefix}));
        v.as_array().unwrap().iter().map(|e| (e["id"].as_str().unwrap().to_string(), e["label"].as_str().unwrap_or_default().to_string())).collect()
    }

    fn ids(&mut self, prefix: &str) -> Vec<String> {
        self.elements(prefix).into_iter().map(|(id, _)| id).collect()
    }

    /// The format the dialog's File Format menu shows.
    fn shown_format(&mut self) -> String {
        let els = self.elements("transcriptExport.format");
        els.into_iter().find(|(id, _)| id == "transcriptExport.format").map(|(_, label)| label).expect("the File Format menu")
    }

    fn asked(&self) -> Vec<(String, Vec<String>, String)> {
        self.asked.lock().unwrap().clone()
    }
}

/// The demo project's sequence "Main Edit" with a two-speaker transcript.
fn session() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let item = s.active_sequence().unwrap().audio_tracks[0].items[0].item;
    let sin = s.active_sequence().unwrap().audio_tracks[0].items[0].source_in;
    let tick = |x: f64| (sin + filmcraft_time::Tick::from_seconds_f64(x)).0;
    let words = json!([
        {"text": "Hello", "start": tick(0.2), "end": tick(0.5), "speaker": 0},
        {"text": "world.", "start": tick(0.6), "end": tick(1.0), "speaker": 0},
        {"text": "Second", "start": tick(2.6), "end": tick(3.0), "speaker": 1},
        {"text": "speaker.", "start": tick(3.0), "end": tick(3.5), "speaker": 1},
    ]);
    s.execute("transcript.set", json!({"item": item.0, "transcript": {"language": "en", "speakers": [{"name": "Dan"}, {"name": "Ann"}], "words": words}}))
        .unwrap();
    s
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fc-trx-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn transcript_export_dialog_writes_the_chosen_format() {
    let dir = tmp("format");
    let mut d = Driver::new(session(), dir.clone());
    let items = d.ok("ui.menu.list", json!({}));
    let item = items.as_array().unwrap().iter().find(|i| i["id"] == "transcript.export").expect("transcript.export in the menus");
    assert_eq!(item["path"], json!(["File", "Export"]));

    // the menu opens the settings, not the save panel
    let r = d.ok("ui.menu.invoke", json!({"id": "transcript.export"}));
    assert_eq!(r["dialog"], "transcriptExport");
    d.frames(3);
    assert!(d.asked().is_empty(), "no save panel before OK");
    assert_eq!(d.shown_format(), "Word Document (.docx)");

    // all four formats are offered
    d.ok("ui.click", json!({"id": "transcriptExport.format"}));
    d.frames(3);
    let options = d.ids("transcriptExport.format.option.");
    for ext in ["docx", "doc", "rtf", "txt"] {
        assert!(options.contains(&format!("transcriptExport.format.option.{ext}")), "{ext} missing: {options:?}");
    }

    // Rich Text without the times: the save panel offers only .rtf and the sequence's name
    d.ok("ui.click", json!({"id": "transcriptExport.format.option.rtf"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "transcriptExport.timecodes"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "transcriptExport.ok"}));
    d.frames(4);
    assert!(d.ids("transcriptExport.").is_empty(), "the dialog closes");
    assert_eq!(d.asked(), [("Rich Text Format (.rtf)".to_string(), vec!["rtf".to_string()], "Main_Edit.rtf".to_string())]);
    let rtf = std::fs::read_to_string(dir.join("Main_Edit.rtf")).expect("Main_Edit.rtf written");
    assert!(rtf.contains("Dan") && rtf.contains("Hello world.") && rtf.contains("Ann") && rtf.contains("Second speaker."), "{rtf}");
    assert!(!rtf.contains(r"\cf1"), "no times were asked for: {rtf}");
    assert!(d.ok("ui.inspect", json!({}))["ui"]["status"].as_str().unwrap_or_default().contains("Main_Edit.rtf"));

    // remembered; a name typed with another extension is written in that format
    assert_eq!(d.ok("ui.inspect", json!({}))["ui"]["transcript_export_format"], "rtf");
    *d.typed.lock().unwrap() = Some("talk.txt".into());
    d.ok("ui.menu.invoke", json!({"id": "transcript.export"}));
    d.frames(3);
    assert_eq!(d.shown_format(), "Rich Text Format (.rtf)");
    d.ok("ui.click", json!({"id": "transcriptExport.ok"}));
    d.frames(4);
    let txt = std::fs::read_to_string(dir.join("talk.txt")).expect("talk.txt written");
    assert!(txt.contains("Dan  00:00:") && txt.contains("Hello world."), "{txt}");

    // Cancel asks for no file
    let asked = d.asked().len();
    d.ok("ui.menu.invoke", json!({"id": "transcript.export"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "transcriptExport.cancel"}));
    d.frames(3);
    assert!(d.ids("transcriptExport.").is_empty());
    assert_eq!(d.asked().len(), asked);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_transcript_tab_has_an_export_button() {
    let dir = tmp("tab");
    let mut d = Driver::new(session(), dir.clone());
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.harness.state_mut().ui.text_tab = "Transcript".into();
    d.frames(4);
    assert!(d.ids("text.transcript.").contains(&"text.transcript.export".to_string()), "{:?}", d.ids("text.transcript."));
    d.ok("ui.click", json!({"id": "text.transcript.export"}));
    d.frames(3);
    assert!(d.ids("transcriptExport.").contains(&"transcriptExport.ok".to_string()), "the button opens the dialog");
    let _ = std::fs::remove_dir_all(dir);
}
