//! "AI Transcript Scanner" tab of the Text panel: describe the part of the video you want, and the local model
//! (llama-server running a GGUF from the shared REK LLM folder) reads a transcript and answers with matching sections.
//! What it reads is chosen at the top ([`Scan`]): the clip in the Source monitor, or the transcript of a sequence (words of
//! every transcribed clip on its audio tracks, in sequence time), by default what the Transcript tab is looking at. A section of
//! a clip can be highlighted in the Clip Transcript tab or sent to the timeline; a section of a sequence can be selected in the
//! Transcript tab or marked with In and Out. The prompt box has no length limit and scrolls; Ctrl+Enter sends.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Color32, Margin, RichText, Stroke, vec2};
use filmcraft_project::{ItemId, ItemKind};
use rek_clipper::gpu::{self, GpuDevice};
use rek_clipper::llm::{self, LlmServer, Match, ModelFile};
use rek_clipper::{paths, transcript as rt};
use serde_json::json;

use crate::FilmcraftApp;
use crate::panels::rek::{Kind, pill};

const CTX: u32 = 16_384;
const CHUNK_CHARS: usize = 26_000;

enum Msg {
    Progress(String),
    Server(Box<LlmServer>),
    Devices(Vec<GpuDevice>),
    Done(Result<Option<(String, Vec<Match>)>, String>),
}

struct Job {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    message: String,
    /// What the question is reading, so the answer says what its sections refer to (set when the job is a question).
    origin: Option<Origin>,
    read: String,
}

/// What the scanner is pointed at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scan {
    /// What the Transcript tab is looking at (the clip in the Source monitor, or the sequence), else whichever has a transcript.
    #[default]
    Auto,
    /// The clip open in the Source monitor.
    Clip,
    /// This sequence's transcript.
    Sequence(ItemId),
}

/// What the sections of an answer refer to.
#[derive(Clone)]
enum Origin {
    /// A clip: the word numbers are in its transcript.
    Clip(ItemId),
    /// A sequence: the words that were read (text, start, end in sequence seconds), to tell whether it changed since.
    Sequence(ItemId, Arc<Vec<(String, f64, f64)>>),
}

struct Chat {
    from_user: bool,
    text: String,
    origin: Option<Origin>,
    /// What was read for this answer (a clip's or a sequence's name).
    read: String,
    matches: Vec<Match>,
}

impl Chat {
    fn note(text: impl Into<String>) -> Self {
        Chat { from_user: false, text: text.into(), origin: None, read: String::new(), matches: vec![] }
    }
}

/// State of the tab (lives in `RekUi::ai`).
#[derive(Default)]
pub struct AiUi {
    pub prompt: String,
    /// What the next question reads.
    pub scan: Scan,
    chat: Vec<Chat>,
    pub(crate) models: Vec<ModelFile>,
    pub model: String,
    last_scan: Option<std::time::Instant>,
    scan_off: bool,
    server: Option<LlmServer>,
    job: Option<Job>,
    /// Scroll the chat to the newest message on the next frame.
    stick: bool,
    /// The "Models and graphics card" page.
    pub mdl: crate::panels::rek_models::ModelsUi,
    /// Generate Title Cards is asking the model (the model is not to be unloaded, and a search waits).
    cards_busy: bool,
}

impl AiUi {
    /// Look at the model folders again now.
    pub(crate) fn rescan(&mut self) {
        scan_models(self);
    }

    /// Look for model files, at most every few seconds (a model copied in while the app runs shows up). Anything that wants the
    /// model calls this, so it works without the AI Transcript Scanner tab having been opened.
    pub(crate) fn refresh_models(&mut self) {
        if !self.scan_off && self.last_scan.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(3)) {
            scan_models(self);
        }
    }

    /// The user chose this model: use it now and again next time.
    pub(crate) fn choose_model(&mut self, name: String) {
        if self.model != name {
            if !self.scan_off {
                llm::save_last_model(&name);
            }
            self.model = name;
        }
    }

    /// Pretend no model files exist and stop looking for them (a test of the no-model case must not depend on the machine's models).
    pub fn use_no_models(&mut self) {
        self.models.clear();
        self.model.clear();
        self.scan_off = true;
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.job.is_some() || self.cards_busy
    }

    pub(crate) fn set_cards_busy(&mut self, busy: bool) {
        self.cards_busy = busy;
    }

    /// Use a model server that is already running (hand-started, or a stand-in in a test) instead of loading a model.
    pub fn set_server(&mut self, server: LlmServer) {
        self.server = Some(server);
    }

    /// What the loaded model runs on, when one is loaded.
    pub(crate) fn server_info(&self) -> Option<String> {
        self.server.as_ref().map(|s| s.device.clone())
    }

    pub(crate) fn selected_model(&self) -> Option<ModelFile> {
        self.models.iter().find(|m| m.name == self.model).cloned()
    }

    /// Unload the model (it loads again, on the current choice of card, when it is next needed).
    pub(crate) fn drop_server(&mut self) {
        self.server = None;
    }
}

/// Where model files are looked for: the shared REK folder (`%APPDATA%\REK App Shared\LLM`),
/// then an `LLM` folder beside the program or in the project's `Installer` folder (dev builds).
pub fn model_folders() -> Vec<std::path::PathBuf> {
    let mut v = vec![paths::shared_llm_dir()];
    for rel in ["LLM", "Installer/LLM", "Installer Build Files/payload/LLM"] {
        if let Some(d) = paths::find_beside_exe(rel).filter(|d| d.is_dir()) {
            v.push(d);
        }
    }
    v
}

fn scan_models(ai: &mut AiUi) {
    let mut models: Vec<ModelFile> = Vec::new();
    for dir in model_folders() {
        for m in llm::list_models(&dir) {
            if !models.iter().any(|x| x.name == m.name) {
                models.push(m);
            }
        }
    }
    ai.models = models;
    if !ai.models.iter().any(|m| m.name == ai.model) {
        // the model chosen last time, else the app's default
        let last = if ai.scan_off { None } else { llm::load_last_model() };
        ai.model = llm::starting_model(&ai.models, last.as_deref()).map(|m| m.name.clone()).unwrap_or_default();
    }
    ai.last_scan = Some(std::time::Instant::now());
}

/// Called every frame: collect the worker's messages.
pub fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    crate::panels::rek_models::poll(app, ctx);
    let ai = &mut app.rek.ai;
    let Some(job) = ai.job.as_mut() else { return };
    let mut finished: Option<Result<Option<(String, Vec<Match>)>, String>> = None;
    let mut server = None;
    let mut devices = None;
    loop {
        match job.rx.try_recv() {
            Ok(Msg::Progress(m)) => job.message = m,
            Ok(Msg::Server(s)) => server = Some(*s),
            Ok(Msg::Devices(d)) => devices = Some(d),
            Ok(Msg::Done(r)) => finished = Some(r),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                finished.get_or_insert(Err("The AI worker stopped unexpectedly.".into()));
                break;
            }
        }
    }
    if let Some(s) = server {
        ai.server = Some(s);
    }
    if let Some(d) = devices {
        ai.mdl.devices = Some(d);
    }
    match finished {
        Some(r) => {
            let ai = &mut app.rek.ai;
            let (origin, read) = ai.job.take().map(|j| (j.origin, j.read)).unwrap_or_default();
            ai.stick = true;
            match r {
                Ok(Some((text, matches))) => ai.chat.push(Chat { from_user: false, text, origin, read, matches }),
                Ok(None) => {}
                Err(e) if e == "cancelled" => ai.chat.push(Chat::note("Stopped.")),
                Err(e) => {
                    log::error!("AI Transcript Scanner: {e}");
                    ai.chat.push(Chat::note(e))
                }
            }
        }
        None => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
    }
}

/// What a scan reads.
struct Scanned {
    origin: Origin,
    /// Its name, as the answer says what it read.
    read: String,
    transcript: rt::Transcript,
}

fn item_name(app: &FilmcraftApp, item: ItemId) -> String {
    app.session.project.item(item).map(|i| i.name.clone()).unwrap_or_default()
}

/// The transcript of the clip behind `item`, in the Clip Transcript's own word order.
fn clip_scanned(app: &FilmcraftApp, item: ItemId) -> Option<Scanned> {
    let (root, _, _) = app.session.project.resolve_media(item)?;
    let tr = app.session.project.transcripts.get(&root)?;
    let words: Vec<rt::Word> =
        tr.words.iter().map(|w| rt::Word { t: w.text.clone(), s: w.start.seconds(), e: w.end.seconds().max(w.start.seconds()) }).collect();
    (!words.is_empty()).then(|| Scanned { origin: Origin::Clip(root), read: item_name(app, root), transcript: rt::Transcript::from_cleaned(&tr.language, &tr.source, words) })
}

/// The clip open in the Source monitor.
fn source_scanned(app: &FilmcraftApp) -> Option<Scanned> {
    clip_scanned(app, app.session.state.source_item?)
}

/// The transcript of sequence `seq`: the words of its transcribed clips, in sequence seconds.
fn sequence_scanned(app: &FilmcraftApp, seq: ItemId) -> Option<Scanned> {
    let words = filmcraft_engine::transcript::scan_words(&app.session, seq);
    if words.is_empty() {
        return None;
    }
    let plain: Vec<rt::Word> = words.iter().map(|(t, s, e)| rt::Word { t: t.clone(), s: *s, e: *e }).collect();
    Some(Scanned { origin: Origin::Sequence(seq, Arc::new(words)), read: format!("{} (sequence)", item_name(app, seq)), transcript: rt::Transcript::from_cleaned("", "sequence", plain) })
}

/// What a question reads now: the choice at the top of the tab. Automatic follows what the Transcript tab is looking at (the
/// clip(s) picked, or the sequence) and, when that has no transcript, reads the other.
fn scan_target(app: &FilmcraftApp) -> Result<Scanned, String> {
    use crate::panels::transcript_scope::{Target, target};
    let active = app.session.state.active_sequence;
    match app.rek.ai.scan {
        Scan::Clip => source_scanned(app).ok_or_else(|| "Open a video with a transcript in the Source monitor first.".to_string()),
        Scan::Sequence(seq) => sequence_scanned(app, seq).ok_or_else(|| {
            format!("The sequence \"{}\" has no transcript yet. Transcribe it in the Transcript tab first.", item_name(app, seq))
        }),
        Scan::Auto => {
            let tab = target(app);
            let clip = || {
                if let Target::Clips { all, focus } = &tab {
                    for id in focus.iter().chain(all) {
                        if let Some(found) = clip_scanned(app, *id) {
                            return Some(found);
                        }
                    }
                }
                source_scanned(app)
            };
            let sequence = || active.and_then(|seq| sequence_scanned(app, seq));
            let found = if matches!(tab, Target::Sequence) { sequence().or_else(clip) } else { clip().or_else(sequence) };
            found.ok_or_else(|| {
                "There is no transcript to scan. Open a video with a transcript in the Source monitor, or transcribe the sequence in the Transcript tab, or choose what to scan above.".to_string()
            })
        }
    }
}

/// What a worker thread needs to reach the model: the running server's address, or what it takes to start one. Made on the UI
/// thread by [`model_access`]; [`ModelAccess::connect`] runs on the worker. The AI Transcript Scanner and Generate Title Cards
/// share one server, so the model stays loaded between them.
pub(crate) struct ModelAccess {
    running: Option<(u16, String)>,
    model: Option<ModelFile>,
    placement: gpu::Placement,
    stop_programs_in: Option<fn(&Path, &str) -> usize>,
}

impl ModelAccess {
    /// Whether there is something to ask: a server is running or a model can be started.
    pub(crate) fn usable(&self) -> bool {
        self.running.is_some() || self.model.is_some()
    }

    /// Whether the model is already loaded.
    pub(crate) fn loaded(&self) -> bool {
        self.running.is_some()
    }

    /// The address of the server, starting it (and handing it back through `on_server`, to be kept) when it is not running.
    pub(crate) fn connect(
        self,
        cancel: &Arc<AtomicBool>,
        progress: &mut dyn FnMut(&str),
        on_devices: &mut dyn FnMut(Vec<GpuDevice>),
        on_server: &mut dyn FnMut(LlmServer),
    ) -> Result<(u16, String), String> {
        if let Some(pk) = self.running {
            return Ok(pk);
        }
        let model = self.model.ok_or("No AI model was found.")?;
        let exe = paths::llama_server().ok_or("The built-in AI engine (llama-server) is missing from this installation.")?;
        if let Some(d) = exe.parent() {
            // helpers a crashed session left running from this folder (no PowerShell: see platform::system)
            if let Some(stop) = self.stop_programs_in {
                stop(d, "llama-server.exe");
            }
        }
        // which card (or the CPU) it runs on, from the choice made on the models page
        let devices = gpu::list_devices(&exe);
        let place = gpu::resolve(&self.placement, &devices, model.size_mb);
        on_devices(devices);
        let srv = LlmServer::start(&exe, Path::new(&model.path), CTX, &place, cancel, |m| progress(m))?;
        let pk = (srv.port, srv.key.clone());
        on_server(srv);
        Ok(pk)
    }
}

/// How to reach the model, from what the models page has chosen. A different model than the loaded one is chosen: the loaded
/// one is dropped first.
pub(crate) fn model_access(app: &mut FilmcraftApp) -> ModelAccess {
    let placement = crate::panels::rek_models::placement(app);
    let stop_programs_in = app.hooks.stop_programs_in;
    let ai = &mut app.rek.ai;
    ai.refresh_models();
    let model = ai.models.iter().find(|m| m.name == ai.model).cloned();
    if let Some(m) = &model
        && ai.server.as_ref().is_some_and(|s| !s.model.is_empty() && s.model != m.path)
    {
        ai.server = None;
    }
    let running = ai.server.as_ref().map(|s| (s.port, s.key.clone()));
    ModelAccess { running, model, placement, stop_programs_in }
}

/// Start the worker: load the model if it is not running, then (when `ask` is given) search.
fn start_job(app: &mut FilmcraftApp, ask: Option<(String, Scanned)>) {
    let access = model_access(app);
    let ai = &mut app.rek.ai;
    if !access.usable() {
        ai.chat.push(Chat::note(format!("No AI model was found. Put a .gguf model file in:\n{}", paths::shared_llm_dir().display())));
        return;
    }
    let (ask, origin, read) = match ask {
        Some((request, scanned)) => (Some((request, scanned.transcript)), Some(scanned.origin), scanned.read),
        None => (None, None, String::new()),
    };
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    ai.job = Some(Job { rx, cancel, message: if access.loaded() { "Thinking...".into() } else { "Loading the AI model...".into() }, origin, read });
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || -> Result<Option<(String, Vec<Match>)>, String> {
            let (port, key) = access.connect(
                &c2,
                &mut |m| {
                    let _ = tx.send(Msg::Progress(m.to_string()));
                },
                &mut |d| {
                    let _ = tx.send(Msg::Devices(d));
                },
                &mut |s| {
                    let _ = tx.send(Msg::Server(Box::new(s)));
                },
            )?;
            let Some((request, t)) = ask else { return Ok(None) };
            let found = llm::find_sections(port, &key, &t, &request, CHUNK_CHARS, &c2, &mut |_, m| {
                let _ = tx.send(Msg::Progress(m.to_string()));
            })?;
            Ok(Some(found))
        }));
        let _ = tx2.send(Msg::Done(r.unwrap_or_else(|_| Err("The AI worker crashed.".into()))));
    });
}

fn send(app: &mut FilmcraftApp) {
    let request = app.rek.ai.prompt.trim().to_string();
    if request.is_empty() || app.rek.ai.is_busy() {
        return;
    }
    let scanned = match scan_target(app) {
        Ok(s) => s,
        Err(why) => {
            app.rek.ai.chat.push(Chat::note(why));
            return;
        }
    };
    let ai = &mut app.rek.ai;
    ai.chat.push(Chat { from_user: true, text: request.clone(), origin: None, read: String::new(), matches: vec![] });
    ai.prompt.clear();
    ai.stick = true;
    start_job(app, Some((request, scanned)));
}

fn m_stamp(s: f64) -> String {
    crate::panels::rek_transcript::stamp(filmcraft_time::Tick::from_seconds_f64(s))
}

/// What a match card asks for.
enum Act {
    Highlight(ItemId, Match),
    Add(ItemId, Match),
    /// A section of a sequence's transcript: select its words in the Transcript tab, or (`mark`) mark it with In and Out.
    InSequence { seq: ItemId, read: Arc<Vec<(String, f64, f64)>>, m: Match, mark: bool },
}

/// The label of the choice at the top of the tab.
fn scan_label(app: &FilmcraftApp) -> String {
    match app.rek.ai.scan {
        Scan::Auto => "Automatic (what the Transcript tab shows)".to_string(),
        Scan::Clip => "Source clip".to_string(),
        Scan::Sequence(seq) => format!("{} (sequence)", item_name(app, seq)),
    }
}

/// The model controls the AI Transcript Scanner and Generate Title Cards tabs share, at the foot of each: which model, Load /
/// Reload, what the model is doing, and the Models and graphics card page. Returns whether Load / Reload was pressed (the caller
/// starts the load with [`load_model`]).
pub(crate) fn model_controls(app: &mut FilmcraftApp, ui: &mut egui::Ui, width: f32) -> bool {
    let t = app.tokens;
    let busy = app.rek.ai.is_busy();
    let loaded = app.rek.ai.server.is_some();
    let mut do_load = false;
    let (row, _) = ui.allocate_exact_size(vec2(width, 26.0), egui::Sense::hover());
    let pick_w = row.width() - 104.0;
    let picker = egui::Rect::from_min_size(row.min + vec2(0.0, 2.0), vec2(pick_w, 22.0));
    let label = {
        let m = &app.rek.ai.model;
        let keep = ((pick_w - 36.0) / 6.5).max(8.0) as usize;
        if m.is_empty() {
            "No model found".to_string()
        } else if m.chars().count() > keep {
            format!("{}...", m.chars().take(keep.saturating_sub(3)).collect::<String>())
        } else {
            m.clone()
        }
    };
    let presp = crate::widgets::dropdown_text(ui, picker, &label, &t, egui::Id::unique("rek-ai-model"));
    app.auto.add("rek.ai.model", picker, "AI model");
    egui::Popup::menu(&presp).show(|ui| {
        let ai = &mut app.rek.ai;
        for m in ai.models.clone() {
            if ui.selectable_label(ai.model == m.name, format!("{}  ({} MB)", m.name, m.size_mb)).clicked() {
                ai.choose_model(m.name);
            }
        }
    });
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::pos2(row.max.x - 98.0, row.min.y), vec2(98.0, 26.0))));
    let txt = if loaded { "Reload" } else { "Load model" };
    let b = pill(&mut bui, &t, txt, Kind::Normal, !busy && !app.rek.ai.model.is_empty());
    app.auto.add("rek.ai.load", b.rect, txt);
    if b.clicked() {
        do_load = true;
    }
    if app.rek.ai.models.is_empty() {
        let dirs: Vec<String> = model_folders().iter().map(|d| d.display().to_string()).collect();
        ui.add(egui::Label::new(RichText::new(format!("No AI model (.gguf file) found. Put one in:\n{}", dirs.join("\n"))).size(12.0).color(t.danger)).wrap());
    } else if let Some(job) = &app.rek.ai.job {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add(egui::Label::new(RichText::new(format!("{} (a large model can take a minute)", job.message)).size(12.0).color(t.text_dim)).truncate());
        });
    } else {
        let (status, col) = if loaded {
            (format!("Ready - running on {}", app.rek.ai.server_info().unwrap_or_default()), t.go_fill)
        } else {
            ("Loads when you ask".to_string(), t.text_dim)
        };
        ui.add(egui::Label::new(RichText::new(status).size(12.0).color(col)).truncate());
    }
    let b = pill(ui, &t, "Models and graphics card", Kind::Normal, true);
    app.auto.add("rek.ai.models", b.rect, "Get models and choose the graphics card");
    if b.clicked() {
        app.rek.ai.mdl.open = true;
    }
    ui.add_space(4.0);
    do_load
}

/// A fresh start of the model: drop whatever is running and load the chosen one (Load model / Reload).
pub(crate) fn load_model(app: &mut FilmcraftApp) {
    app.rek.ai.server = None;
    start_job(app, None);
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let t = app.tokens;
    app.rek.ai.refresh_models();
    if app.rek.ai.mdl.open {
        crate::panels::rek_models::show(app, ui, rect);
        return;
    }
    let busy = app.rek.ai.job.is_some();
    let pad = 10.0;
    let inner = rect.shrink2(vec2(pad, 2.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    let ui = &mut child;
    let mut act: Option<Act> = None;
    let mut do_send = false;
    let mut do_stop = false;

    // ---- chat (top), prompt box, then the model controls (bottom)
    let prompt_h = 78.0;
    // the model controls sit under the prompt: row 26 + status 18 + button 28 + gaps
    let controls_h = 84.0;
    let scan_h = 30.0;
    let foot_h = prompt_h + 40.0 + controls_h + scan_h;
    // ---- what to scan
    {
        let (row, _) = ui.allocate_exact_size(vec2(inner.width(), scan_h - 4.0), egui::Sense::hover());
        ui.painter().text(egui::pos2(row.min.x, row.center().y), egui::Align2::LEFT_CENTER, "Scan:", egui::FontId::proportional(12.5), t.text_dim);
        let picker = egui::Rect::from_min_max(egui::pos2(row.min.x + 42.0, row.min.y + 1.0), egui::pos2(row.max.x, row.max.y - 1.0));
        let label = scan_label(app);
        let resp = crate::widgets::dropdown_text(ui, picker, &label, &t, egui::Id::unique("rek-ai-scan"));
        app.auto.add("rek.ai.scan", picker, "What to scan");
        let active = app.session.state.active_sequence;
        let sequences: Vec<(ItemId, String)> =
            app.session.project.items.iter().filter(|(_, i)| matches!(i.kind, ItemKind::Sequence(_))).map(|(id, i)| (*id, i.name.clone())).collect();
        egui::Popup::menu(&resp).show(|ui| {
            let ai = &mut app.rek.ai;
            if ui.selectable_label(ai.scan == Scan::Auto, "Automatic (what the Transcript tab shows)").clicked() {
                ai.scan = Scan::Auto;
            }
            if ui.selectable_label(ai.scan == Scan::Clip, "Source clip").clicked() {
                ai.scan = Scan::Clip;
            }
            if !sequences.is_empty() {
                ui.separator();
            }
            for (id, name) in &sequences {
                let text = if Some(*id) == active { format!("{name} (active sequence)") } else { name.clone() };
                if ui.selectable_label(ai.scan == Scan::Sequence(*id), text).clicked() {
                    ai.scan = Scan::Sequence(*id);
                }
            }
        });
    }
    let chat_h = (ui.available_height() - (foot_h - scan_h)).max(40.0);
    let stick = std::mem::take(&mut app.rek.ai.stick);
    let chat = app.rek.ai.chat.iter().map(|c| (c.from_user, c.text.clone(), c.origin.clone(), c.read.clone(), c.matches.clone())).collect::<Vec<_>>();
    egui::ScrollArea::vertical().id_salt("rek-ai-chat").max_height(chat_h).min_scrolled_height(chat_h).auto_shrink([false, false]).stick_to_bottom(true).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            if chat.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Describe the part of the video or sequence you want, in your own words, and the AI will find where it starts and ends. Choose what it reads above.",
                    )
                    .color(t.text_dim)
                    .size(12.5),
                );
            }
            for (ci, (from_user, text, origin, read, matches)) in chat.iter().enumerate() {
                ui.add_space(6.0);
                let fill = if *from_user { t.btn_fill.gamma_multiply(0.45) } else { t.field_bg };
                egui::Frame::new().fill(fill).corner_radius(12.0).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(if *from_user { "You" } else { "AI" }).size(11.0).color(if *from_user { t.text_dim } else { t.go_fill }).strong());
                    ui.label(RichText::new(text).size(13.0).color(t.text));
                    if !read.is_empty() && !matches.is_empty() {
                        ui.label(RichText::new(format!("Read: {read}")).size(11.0).color(t.text_dim));
                    }
                    for (mi, m) in matches.iter().enumerate() {
                        ui.add_space(4.0);
                        egui::Frame::new().fill(t.panel_bg).stroke(Stroke::new(1.0, t.panel_line)).corner_radius(10.0).inner_margin(Margin::same(8)).show(
                            ui,
                            |ui| {
                                ui.set_width(ui.available_width());
                                let title = if m.title.is_empty() { format!("Section {}", mi + 1) } else { m.title.clone() };
                                ui.label(RichText::new(title).strong().size(13.0).color(t.text));
                                ui.label(
                                    RichText::new(format!("{} - {}   {:.0} s   score {:.0}/10", m_stamp(m.s), m_stamp(m.e), (m.e - m.s).max(0.0), m.score))
                                        .size(11.5)
                                        .color(t.text_dim),
                                );
                                if !m.reason.is_empty() {
                                    ui.label(RichText::new(&m.reason).size(12.0).color(t.text_dim));
                                }
                                let usable = origin.is_some();
                                ui.horizontal(|ui| {
                                    let h = pill(ui, &t, "Highlight", Kind::Go, usable);
                                    app.auto.add(&format!("rek.ai.highlight.{ci}.{mi}"), h.rect, "Highlight");
                                    // a clip's section goes to the timeline; a sequence's is already there, so it is marked
                                    let second = if matches!(origin, Some(Origin::Sequence(..))) { "Mark In/Out" } else { "Add to timeline" };
                                    let a = pill(ui, &t, second, Kind::Normal, usable);
                                    app.auto.add(&format!("rek.ai.add.{ci}.{mi}"), a.rect, second);
                                    match origin {
                                        Some(Origin::Clip(it)) => {
                                            if h.clicked() {
                                                act = Some(Act::Highlight(*it, m.clone()));
                                            }
                                            if a.clicked() {
                                                act = Some(Act::Add(*it, m.clone()));
                                            }
                                        }
                                        Some(Origin::Sequence(seq, words)) => {
                                            if h.clicked() || a.clicked() {
                                                act = Some(Act::InSequence { seq: *seq, read: words.clone(), m: m.clone(), mark: a.clicked() });
                                            }
                                        }
                                        None => {}
                                    }
                                });
                            },
                        );
                    }
                });
            }
            if busy {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(app.rek.ai.job.as_ref().map(|j| j.message.clone()).unwrap_or_default()).color(t.text_dim).size(12.0));
                });
            }
            if stick || busy {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        },
    );

    // ---- prompt box: multi-line, no length limit, scrolls
    ui.add_space(6.0);
    egui::Frame::new().fill(t.field_bg).stroke(Stroke::new(1.0, t.field_border)).corner_radius(12.0).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("rek-ai-prompt").max_height(prompt_h).auto_shrink([false, true]).show(ui, |ui| {
            let te = egui::TextEdit::multiline(&mut app.rek.ai.prompt)
                .id_salt("rek-ai-prompt-edit")
                .hint_text("Describe what to find...  (Ctrl+Enter to send)")
                .desired_rows(3)
                .desired_width(ui.available_width())
                .frame(egui::Frame::NONE)
                .text_color(t.text);
            let r = ui.add(te);
            app.auto.add("rek.ai.prompt", r.rect, "AI prompt");
            if r.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
                do_send = true;
            }
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if busy {
            let b = pill(ui, &t, "Stop", Kind::Stop, true);
            app.auto.add("rek.ai.stop", b.rect, "Stop");
            do_stop = b.clicked();
        } else {
            let b = pill(ui, &t, "Send", Kind::Go, !app.rek.ai.prompt.trim().is_empty());
            app.auto.add("rek.ai.send", b.rect, "Send");
            do_send |= b.clicked();
        }
        let b = pill(ui, &t, "Clear chat", Kind::Normal, !busy && !app.rek.ai.chat.is_empty());
        app.auto.add("rek.ai.clear", b.rect, "Clear chat");
        if b.clicked() {
            app.rek.ai.chat.clear();
        }
    });
    ui.add_space(6.0);
    // ---- model row, status and the models page (bottom)
    let do_load = model_controls(app, ui, inner.width());

    let _ = Color32::WHITE;

    // ---- act
    if do_stop && let Some(j) = &app.rek.ai.job {
        j.cancel.store(true, Ordering::Relaxed);
    }
    if do_load {
        load_model(app);
    }
    if do_send {
        send(app);
    }
    match act {
        Some(Act::Highlight(item, m)) => {
            if open_in_source(app, item) {
                app.rek.transcript.highlight(m.first_word, m.last_word);
                let _ = app.session.execute("source.setPlayhead", json!({"seconds": m.s}));
                app.ui.text_tab = "Transcript".into();
                app.ui.transcript_scope.pick_clip();
            }
        }
        Some(Act::Add(item, m)) => {
            let opened = open_in_source(app, item);
            if opened {
                match app.session.execute("rek.transcript.send", json!({"item": item.0, "from": m.first_word, "to": m.last_word, "mode": "append"})) {
                    Ok(_) => {
                        app.rek.transcript.highlight(m.first_word, m.last_word);
                        app.ui.status = format!("Sent \"{}\" to the timeline", m.title);
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
        Some(Act::InSequence { seq, read, m, mark }) => show_in_sequence(app, seq, &read, &m, mark),
        None => {}
    }
}

/// Take a section found in a sequence's transcript to the Transcript tab, its words selected and the playhead at its start; or
/// (`mark`) mark it with In and Out. Sequence `seq` is opened first when it is not the active one. A sequence that was edited since
/// the scan (its words are not the ones that were read) is not trusted: the section's times are no longer where it was.
fn show_in_sequence(app: &mut FilmcraftApp, seq: ItemId, read: &[(String, f64, f64)], m: &Match, mark: bool) {
    if filmcraft_engine::transcript::scan_words(&app.session, seq) != read {
        app.ui.status = "The sequence has changed since this scan. Ask again to find the section where it is now.".into();
        return;
    }
    if app.session.state.active_sequence != Some(seq)
        && let Err(e) = app.session.execute("sequence.open", json!({"item": seq.0}))
    {
        app.ui.status = e.to_string();
        return;
    }
    let Some((first, last)) = filmcraft_engine::transcript::word_span(&app.session, m.s, m.e) else {
        app.ui.status = "That section has no words in the sequence any more.".into();
        return;
    };
    if mark {
        match app.session.execute("transcript.select", json!({"from": first, "to": last})) {
            Ok(_) => app.ui.status = format!("Marked \"{}\" with In and Out", m.title),
            Err(e) => {
                app.ui.status = e.to_string();
                return;
            }
        }
    } else {
        let _ = app.session.execute("playhead.set", json!({"seconds": m.s}));
    }
    app.ui.transcript_sel = Some((first, last));
    app.ui.transcript_scroll_to = Some(first);
    app.ui.transcript_scope.pin = crate::panels::transcript_scope::Pin::Sequence;
    app.ui.text_tab = "Transcript".into();
}

/// Make `item` the Source clip (the highlight and the send use the Source clip's transcript).
fn open_in_source(app: &mut FilmcraftApp, item: ItemId) -> bool {
    let cur = app.session.state.source_item.and_then(|i| app.session.project.resolve_media(i).map(|m| m.0));
    if cur == Some(item) {
        return true;
    }
    match app.session.execute("source.open", json!({"item": item.0})) {
        Ok(_) => true,
        Err(e) => {
            app.ui.status = e.to_string();
            false
        }
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    use filmcraft_project::{Transcript, Word};
    use filmcraft_time::Tick;

    /// The demo project with the words "Hello big world." transcribed for the media of its first A1 clip.
    fn app_with_a_transcribed_sequence() -> (FilmcraftApp, ItemId, ItemId) {
        let mut s = filmcraft_engine::Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().audio_tracks[0].items[0].clone();
        let seq = s.state.active_sequence.unwrap();
        let mut t = Transcript { language: "en".into(), ..Default::default() };
        for (text, a, b) in [("Hello", 0.2, 0.5), ("big", 0.6, 0.9), ("world.", 1.0, 1.4)] {
            t.words.push(Word::new(text, clip.source_in + Tick::from_seconds_f64(a), clip.source_in + Tick::from_seconds_f64(b)));
        }
        t.normalize();
        Arc::make_mut(&mut s.project).transcripts.insert(clip.item, Arc::new(t));
        (FilmcraftApp::new(s), clip.item, seq)
    }

    fn words(s: &Scanned) -> Vec<&str> {
        s.transcript.words.iter().map(|w| w.t.as_str()).collect()
    }

    /// The scanner can be pointed at a sequence, which it reads in sequence time; at nothing it cannot read it says so.
    #[test]
    fn a_sequence_can_be_chosen_to_scan() {
        let (mut app, _, seq) = app_with_a_transcribed_sequence();
        app.rek.ai.scan = Scan::Sequence(seq);
        let scanned = scan_target(&app).unwrap();
        assert_eq!(words(&scanned), ["Hello", "big", "world."]);
        assert!(matches!(scanned.origin, Origin::Sequence(s, _) if s == seq) && scanned.read.ends_with("(sequence)"), "{}", scanned.read);
        let start = filmcraft_engine::transcript::scan_words(&app.session, seq)[0].1;
        assert!((scanned.transcript.words[0].s - start).abs() < 1e-9, "sequence seconds");
        // a sequence with no transcript, and a source clip when none is open
        app.rek.ai.scan = Scan::Sequence(ItemId(u64::MAX));
        assert!(scan_target(&app).err().is_some_and(|e| e.contains("no transcript yet")));
        app.rek.ai.scan = Scan::Clip;
        assert!(scan_target(&app).err().is_some_and(|e| e.contains("Source monitor")));
    }

    /// Automatic follows the Transcript tab: the sequence when that is what it looks at, the clip when a clip was picked; and
    /// when that has no transcript, the other.
    #[test]
    fn automatic_follows_the_transcript_tab() {
        let (mut app, item, seq) = app_with_a_transcribed_sequence();
        assert!(matches!(scan_target(&app).unwrap().origin, Origin::Sequence(s, _) if s == seq), "the tab looks at the sequence");
        app.session.execute("source.open", json!({"item": item.0})).unwrap();
        app.ui.transcript_scope.pick_clip();
        assert!(matches!(scan_target(&app).unwrap().origin, Origin::Clip(i) if i == item), "the tab looks at the clip");
        // nothing open in the Source monitor: the sequence is read although the tab looks at clips
        app.session.state.source_item = None;
        assert!(matches!(scan_target(&app).unwrap().origin, Origin::Sequence(s, _) if s == seq));
    }

    /// A section of a sequence is selected or marked where it is; a sequence edited since the scan is not trusted.
    #[test]
    fn a_section_of_a_sequence_is_marked_and_a_stale_scan_is_refused() {
        let (mut app, _, seq) = app_with_a_transcribed_sequence();
        let read = filmcraft_engine::transcript::scan_words(&app.session, seq);
        let m = Match { start_seg: 0, end_seg: 0, first_word: 1, last_word: 2, s: read[1].1, e: read[2].2, title: "Big".into(), score: 9.0, reason: String::new() };
        let mut stale = read.clone();
        stale[0].0 = "Goodbye".into();
        show_in_sequence(&mut app, seq, &stale, &m, true);
        assert!(app.ui.status.contains("changed since this scan"), "{}", app.ui.status);
        assert!(app.session.active_sequence().unwrap().mark_in.is_none() && app.ui.transcript_sel.is_none());
        show_in_sequence(&mut app, seq, &read, &m, true);
        assert_eq!(app.ui.transcript_sel, Some((1, 2)));
        assert!(app.session.active_sequence().unwrap().mark_in.is_some() && app.session.active_sequence().unwrap().mark_out.is_some());
        assert_eq!(app.ui.text_tab, "Transcript");
        // without marking, only the words are selected and the playhead goes to the start
        app.ui.transcript_sel = None;
        show_in_sequence(&mut app, seq, &read, &m, false);
        assert_eq!(app.ui.transcript_sel, Some((1, 2)));
        assert!((app.session.playhead().seconds() - m.s).abs() < 0.05);
    }
}
