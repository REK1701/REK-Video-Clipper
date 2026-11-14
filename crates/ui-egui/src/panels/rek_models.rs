//! "Models and graphics card" page of the AI Transcript Scanner: where the AI runs (a graphics card or the
//! CPU), the models already on the computer, and getting more (a short recommended list, or a
//! search of Hugging Face) into the shared REK LLM folder.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Margin, RichText, Stroke, vec2};
use rek_clipper::gpu::{self, GpuDevice, Placement, Resolved};
use rek_clipper::models::{self, RepoFile, RepoHit};
use rek_clipper::paths;

use crate::FilmcraftApp;
use crate::panels::rek::{Kind, pill};

enum DlMsg {
    Progress(u64, u64),
    Done(Result<PathBuf, String>),
}

struct Download {
    rx: Receiver<DlMsg>,
    cancel: Arc<AtomicBool>,
    name: String,
    done: u64,
    total: u64,
}

enum Net {
    Hits(Result<Vec<RepoHit>, String>),
    Files(String, Result<Vec<RepoFile>, String>),
}

/// State of the page (lives in `AiUi::mdl`).
#[derive(Default)]
pub struct ModelsUi {
    /// The page is showing instead of the chat.
    pub open: bool,
    placement: Placement,
    placement_loaded: bool,
    /// Graphics cards llama.cpp sees; `None` until the first look.
    pub devices: Option<Vec<GpuDevice>>,
    dev_rx: Option<Receiver<Vec<GpuDevice>>>,
    dl: Option<Download>,
    /// The last result worth telling: "Downloaded ...", or what went wrong.
    note: Option<(bool, String)>,
    query: String,
    hits: Vec<RepoHit>,
    repo: Option<(String, Vec<RepoFile>)>,
    net_rx: Option<Receiver<Net>>,
    net_busy: bool,
    confirm_delete: Option<String>,
    /// The card chosen for editing and rendering (`None`: automatic), as saved.
    video_choice: Option<String>,
    /// Draw the window on the chosen card too (else on the card the monitors are on).
    video_window: bool,
    video_loaded: bool,
    /// Cards wgpu sees: (name, backends).
    video_cards: Option<Vec<(String, String)>>,
    video_rx: Option<Receiver<Vec<(String, String)>>>,
}

/// The cards the editor can draw with, once each, without the software rasterizer.
fn editor_cards() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for c in filmcraft_gpu::adapter::list() {
        if format!("{:?}", c.device_type) == "Cpu" {
            continue;
        }
        let backend = format!("{:?}", c.backend);
        match out.iter_mut().find(|(n, _)| *n == c.name) {
            Some((_, b)) => {
                if !b.split(", ").any(|x| x == backend) {
                    b.push_str(", ");
                    b.push_str(&backend);
                }
            }
            None => out.push((c.name.clone(), backend)),
        }
    }
    out
}

/// The saved choice of where to run the AI.
pub fn placement(app: &mut FilmcraftApp) -> Placement {
    let m = &mut app.rek.ai.mdl;
    if !m.placement_loaded {
        m.placement = gpu::load_placement();
        m.placement_loaded = true;
    }
    m.placement.clone()
}

/// Look at the graphics cards once (in the background).
fn ensure_devices(app: &mut FilmcraftApp) {
    let m = &mut app.rek.ai.mdl;
    if !m.video_loaded {
        m.video_loaded = true;
        m.video_choice = gpu::load_video_adapter();
        m.video_window = gpu::load_video_window();
    }
    if m.video_cards.is_none() && m.video_rx.is_none() {
        let (tx, rx) = channel();
        m.video_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(std::panic::catch_unwind(editor_cards).unwrap_or_default());
        });
    }
    if m.devices.is_some() || m.dev_rx.is_some() {
        return;
    }
    let Some(exe) = paths::llama_server() else {
        m.devices = Some(Vec::new());
        return;
    };
    let (tx, rx) = channel();
    m.dev_rx = Some(rx);
    std::thread::spawn(move || {
        let d = std::panic::catch_unwind(|| gpu::list_devices(&exe)).unwrap_or_default();
        let _ = tx.send(d);
    });
}

/// Called every frame: collect the workers' results.
pub fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let m = &mut app.rek.ai.mdl;
    if let Some(rx) = &m.dev_rx {
        match rx.try_recv() {
            Ok(d) => {
                m.devices = Some(d);
                m.dev_rx = None;
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => {
                m.devices = Some(Vec::new());
                m.dev_rx = None;
            }
        }
    }
    if let Some(rx) = &m.video_rx {
        match rx.try_recv() {
            Ok(c) => {
                m.video_cards = Some(c);
                m.video_rx = None;
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => {
                m.video_cards = Some(Vec::new());
                m.video_rx = None;
            }
        }
    }
    if let Some(rx) = &m.net_rx {
        match rx.try_recv() {
            Ok(Net::Hits(r)) => {
                m.net_busy = false;
                m.net_rx = None;
                match r {
                    Ok(h) => {
                        m.note = h.is_empty().then(|| (false, "Nothing found. Try another name, or paste a Hugging Face link.".to_string()));
                        m.hits = h;
                    }
                    Err(e) => m.note = Some((false, e)),
                }
            }
            Ok(Net::Files(repo, r)) => {
                m.net_busy = false;
                m.net_rx = None;
                match r {
                    Ok(f) if f.is_empty() => m.note = Some((false, format!("{repo} has no .gguf model files."))),
                    Ok(f) => m.repo = Some((repo, f)),
                    Err(e) => m.note = Some((false, e)),
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => {
                m.net_busy = false;
                m.net_rx = None;
            }
        }
    }
    let mut finished: Option<(String, Result<PathBuf, String>)> = None;
    if let Some(d) = m.dl.as_mut() {
        loop {
            match d.rx.try_recv() {
                Ok(DlMsg::Progress(a, b)) => {
                    d.done = a;
                    d.total = b;
                }
                Ok(DlMsg::Done(r)) => {
                    finished = Some((d.name.clone(), r));
                    break;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    finished = Some((d.name.clone(), Err("The download stopped unexpectedly.".into())));
                    break;
                }
            }
        }
    }
    if let Some((name, r)) = finished {
        m.dl = None;
        match r {
            Ok(path) => {
                m.note = Some((true, format!("Downloaded {name}.")));
                // use it
                if let Some(n) = path.file_name() {
                    app.rek.ai.choose_model(n.to_string_lossy().into_owned());
                }
                app.rek.ai.rescan();
            }
            Err(e) if e == "cancelled" => {
                m.note = Some((true, format!("Stopped. The part of {name} that was downloaded is kept; Download continues from there.")))
            }
            Err(e) => {
                log::error!("model download {name}: {e}");
                m.note = Some((false, e));
            }
        }
    }
}

/// Download `path` of `repo` (its size and checksum come from Hugging Face) into the shared folder.
fn start_download(app: &mut FilmcraftApp, repo: &str, path: &str, known: Option<RepoFile>) {
    let m = &mut app.rek.ai.mdl;
    if m.dl.is_some() {
        return;
    }
    m.note = None;
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    m.dl = Some(Download { rx, cancel: cancel.clone(), name, done: 0, total: 0 });
    let (repo, path) = (repo.to_string(), path.to_string());
    let dir = paths::shared_llm_dir();
    let free_disk_space = app.hooks.free_disk_space;
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || -> Result<PathBuf, String> {
            let file = match known {
                Some(f) => f,
                None => models::repo_files(&repo)?.into_iter().find(|f| f.path == path).ok_or_else(|| format!("{path} was not found in {repo}."))?,
            };
            let part = std::fs::metadata(dir.join(format!("{}.part", file.name))).map(|m| m.len()).unwrap_or(0);
            if let Some(free) = free_disk_space.and_then(|f| f(&dir))
                && free + part < file.size + (1 << 30)
            {
                return Err(format!(
                    "There is not enough free disk space: {} needs {:.1} GB and only {:.1} GB is free.",
                    file.name,
                    file.size as f64 / 1e9,
                    free as f64 / 1e9
                ));
            }
            models::download(&repo, &file, &dir, &cancel, &mut |d, t| {
                let _ = tx.send(DlMsg::Progress(d, t));
            })
        }));
        let _ = tx2.send(DlMsg::Done(r.unwrap_or_else(|_| Err("The download crashed.".into()))));
    });
}

fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f64 / 1024.0)
}

fn bytes_gb(b: u64) -> String {
    format!("{:.2} GB", b as f64 / 1e9)
}

/// What a card holds and how much of it is free.
fn card_text(d: &GpuDevice) -> String {
    format!("{}  ({}, {} free)", d.name, gb(d.total_mb), gb(d.free_mb))
}

fn placement_text(p: &Placement) -> String {
    match p {
        Placement::Auto => "Automatic (the best card for the model)".into(),
        Placement::Cpu => "CPU only (slower)".into(),
        Placement::Device(n) => n.clone(),
    }
}

/// Where the model of `size_mb` would run with the current choice.
pub fn resolve_for(app: &FilmcraftApp, size_mb: u64) -> Resolved {
    let devices = app.rek.ai.mdl.devices.clone().unwrap_or_default();
    gpu::resolve(&app.rek.ai.mdl.placement, &devices, size_mb)
}

/// Draw the page in `rect` of `ui`. Returns nothing; changes are written to `app`.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let t = app.tokens;
    placement(app);
    ensure_devices(app);
    let busy_model = app.rek.ai.is_busy();
    let inner = rect.shrink2(vec2(10.0, 2.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    let ui = &mut child;

    let mut back = false;
    let mut set_placement: Option<Placement> = None;
    let mut use_model: Option<String> = None;
    let mut delete: Option<String> = None;
    let mut download: Option<(String, String, Option<RepoFile>)> = None;
    let mut open_repo: Option<String> = None;
    let mut do_search = false;
    let mut rescan = false;
    let mut cancel_dl = false;
    let mut set_video: Option<Option<String>> = None;

    ui.horizontal(|ui| {
        let b = pill(ui, &t, "< Back to chat", Kind::Normal, true);
        app.auto.add("rek.models.back", b.rect, "Back to chat");
        back = b.clicked();
        ui.label(RichText::new("Models and graphics card").strong().size(14.0).color(t.text));
    });
    ui.add_space(4.0);

    egui::ScrollArea::vertical().id_salt("rek-models").auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let card = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.add_space(6.0);
            egui::Frame::new().fill(t.field_bg).corner_radius(12.0).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui);
            });
        };

        // ---- where editing and rendering run
        let cards = app.rek.ai.mdl.video_cards.clone();
        let video_choice = app.rek.ai.mdl.video_choice.clone();
        let running = app.gpu.as_ref().map(|g| {
            let i = g.render_state.adapter.get_info();
            format!("{} ({:?})", i.name, i.backend)
        });
        let running_name = app.gpu.as_ref().map(|g| g.render_state.adapter.get_info().name);
        card(ui, &mut |ui| {
            ui.label(RichText::new("Video editing and rendering on").strong().size(12.5).color(t.text));
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), egui::Sense::hover());
            let picker = egui::Rect::from_min_size(row.min, vec2(row.width().max(120.0), 24.0));
            let label = video_choice.clone().unwrap_or_else(|| "Automatic (Windows decides)".to_string());
            let resp = crate::widgets::dropdown_text(ui, picker, &label, &t, egui::Id::unique("rek-video-card"));
            app.auto.add("rek.models.videoCard", picker, "Graphics card for editing and rendering");
            egui::Popup::menu(&resp).show(|ui| {
                if ui.selectable_label(video_choice.is_none(), "Automatic (Windows decides)").clicked() {
                    set_video = Some(None);
                }
                for (name, backends) in cards.clone().unwrap_or_default() {
                    if ui.selectable_label(video_choice.as_deref() == Some(name.as_str()), format!("{name}  ({backends})")).clicked() {
                        set_video = Some(Some(name));
                    }
                }
            });
            ui.add_space(2.0);
            let _ = (&running, &running_name);
            video_notes(app, ui);
        });

        // ---- where the AI runs
        let devices = app.rek.ai.mdl.devices.clone();
        let placement_now = app.rek.ai.mdl.placement.clone();
        card(ui, &mut |ui| {
            ui.label(RichText::new("Run the AI on").strong().size(12.5).color(t.text));
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), egui::Sense::hover());
            let picker = egui::Rect::from_min_size(row.min, vec2((row.width() - 84.0).max(120.0), 24.0));
            let resp = crate::widgets::dropdown_text(ui, picker, &placement_text(&placement_now), &t, egui::Id::unique("rek-ai-placement"));
            app.auto.add("rek.models.placement", picker, "Where the AI runs");
            if !busy_model {
                egui::Popup::menu(&resp).show(|ui| {
                    if ui.selectable_label(placement_now == Placement::Auto, placement_text(&Placement::Auto)).clicked() {
                        set_placement = Some(Placement::Auto);
                    }
                    for d in devices.clone().unwrap_or_default() {
                        if ui.selectable_label(placement_now == Placement::Device(d.name.clone()), card_text(&d)).clicked() {
                            set_placement = Some(Placement::Device(d.name.clone()));
                        }
                    }
                    if ui.selectable_label(placement_now == Placement::Cpu, placement_text(&Placement::Cpu)).clicked() {
                        set_placement = Some(Placement::Cpu);
                    }
                });
            }
            let mut bui =
                ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::pos2(row.max.x - 78.0, row.min.y - 2.0), vec2(78.0, 28.0))));
            let b = pill(&mut bui, &t, "Rescan", Kind::Normal, !busy_model);
            app.auto.add("rek.models.rescan", b.rect, "Look for graphics cards again");
            rescan = b.clicked();
            ui.add_space(2.0);
            match &devices {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Looking for graphics cards...").size(12.0).color(t.text_dim));
                    });
                }
                Some(d) if d.is_empty() => {
                    ui.add(
                        egui::Label::new(RichText::new("No graphics card was found for the AI; it will run on the CPU.").size(12.0).color(t.text_dim)).wrap(),
                    );
                }
                Some(d) => {
                    for c in d {
                        ui.add(egui::Label::new(RichText::new(card_text(c)).size(12.0).color(t.text_dim)).wrap());
                    }
                }
            }
            if busy_model {
                ui.add(egui::Label::new(RichText::new("The AI is working; change this when it is done.").size(12.0).color(t.text_dim)).wrap());
            } else if let Some(s) = &app.rek.ai.server_info() {
                ui.add(egui::Label::new(RichText::new(format!("Loaded now on: {s}")).size(12.0).color(t.go_fill)).wrap());
            }
            if let Some(m) = app.rek.ai.selected_model() {
                let r = resolve_for(app, m.size_mb);
                ui.add(egui::Label::new(RichText::new(format!("{} will run on: {}", m.name, r.label())).size(12.0).color(t.text_dim)).wrap());
            }
        });

        // ---- the models on the computer
        let models_now = app.rek.ai.models.clone();
        let selected = app.rek.ai.model.clone();
        let shared = paths::shared_llm_dir();
        let confirm = app.rek.ai.mdl.confirm_delete.clone();
        let best = devices.clone().unwrap_or_default().into_iter().max_by_key(|d| d.free_mb);
        card(ui, &mut |ui| {
            ui.label(RichText::new("On this computer").strong().size(12.5).color(t.text));
            if models_now.is_empty() {
                ui.add(egui::Label::new(RichText::new("No models yet. Download one below.").size(12.0).color(t.text_dim)).wrap());
            }
            for (i, m) in models_now.iter().enumerate() {
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    let is_sel = m.name == selected;
                    ui.label(RichText::new(&m.name).size(12.5).color(if is_sel { t.go_fill } else { t.text }));
                    let fit = best
                        .as_ref()
                        .map(|d| gpu::fit_note(d, m.size_mb))
                        .map(|f| format!(" - {f} on {}", best.as_ref().map(|d| d.name.as_str()).unwrap_or("")))
                        .unwrap_or_default();
                    ui.label(RichText::new(format!("{}{fit}", gb(m.size_mb))).size(11.5).color(t.text_dim));
                });
                ui.horizontal(|ui| {
                    if m.name != selected {
                        let b = pill(ui, &t, "Use", Kind::Normal, !busy_model);
                        app.auto.add(&format!("rek.models.use.{i}"), b.rect, "Use this model");
                        if b.clicked() {
                            use_model = Some(m.name.clone());
                        }
                    } else {
                        ui.label(RichText::new("In use").size(11.5).color(t.go_fill));
                    }
                    let mine = std::path::Path::new(&m.path).starts_with(&shared);
                    if mine {
                        if confirm.as_deref() == Some(m.name.as_str()) {
                            let b = pill(ui, &t, "Delete the file", Kind::Stop, !busy_model);
                            app.auto.add(&format!("rek.models.deleteYes.{i}"), b.rect, "Delete the file");
                            if b.clicked() {
                                delete = Some(m.path.clone());
                            }
                            let c = pill(ui, &t, "Keep it", Kind::Normal, true);
                            if c.clicked() {
                                delete = Some(String::new());
                            }
                        } else {
                            let b = pill(ui, &t, "Delete", Kind::Normal, !busy_model && m.name != selected);
                            app.auto.add(&format!("rek.models.delete.{i}"), b.rect, "Delete this model");
                            if b.clicked() {
                                delete = Some(format!("?{}", m.name));
                            }
                        }
                    }
                });
            }
            ui.add_space(3.0);
            ui.add(egui::Label::new(RichText::new(format!("Folder: {}", shared.display())).size(11.0).color(t.text_dim)).wrap());
        });

        // ---- a download in progress, and the last message
        if let Some(d) = &app.rek.ai.mdl.dl {
            let (name, done, total) = (d.name.clone(), d.done, d.total);
            card(ui, &mut |ui| {
                ui.label(RichText::new(format!("Downloading {name}")).strong().size(12.5).color(t.text));
                let frac = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).text(format!("{} of {}  ({:.0}%)", bytes_gb(done), bytes_gb(total), frac * 100.0)));
                let b = pill(ui, &t, "Stop", Kind::Stop, true);
                app.auto.add("rek.models.dlStop", b.rect, "Stop the download");
                cancel_dl = b.clicked();
            });
        }
        if let Some((ok, msg)) = app.rek.ai.mdl.note.clone() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(msg).size(12.0).color(if ok { t.go_fill } else { t.danger })).wrap());
        }
        let downloading = app.rek.ai.mdl.dl.is_some();

        // ---- recommended
        card(ui, &mut |ui| {
            ui.label(RichText::new("Recommended models").strong().size(12.5).color(t.text));
            for (i, c) in models::catalog().iter().enumerate() {
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(c.name).size(12.5).color(t.text).strong());
                    ui.label(RichText::new(gb(c.size_mb)).size(11.5).color(t.text_dim));
                    if c.recommended {
                        ui.label(RichText::new("recommended").size(11.5).color(t.go_fill));
                    }
                });
                ui.add(egui::Label::new(RichText::new(c.blurb).size(11.5).color(t.text_dim)).wrap());
                let have = models_now.iter().any(|m| m.name == c.file);
                let part = std::fs::metadata(shared.join(format!("{}.part", c.file))).map(|m| m.len()).unwrap_or(0);
                if have {
                    ui.label(RichText::new("Downloaded").size(11.5).color(t.go_fill));
                } else {
                    let txt = if part > 0 { format!("Resume ({} done)", bytes_gb(part)) } else { "Download".to_string() };
                    let b = pill(ui, &t, &txt, Kind::Go, !downloading);
                    app.auto.add(&format!("rek.models.get.{i}"), b.rect, "Download this model");
                    if b.clicked() {
                        download = Some((c.repo.to_string(), c.file.to_string(), None));
                    }
                }
            }
        });

        // ---- search Hugging Face
        card(ui, &mut |ui| {
            ui.label(RichText::new("Find more on Hugging Face").strong().size(12.5).color(t.text));
            ui.add(egui::Label::new(RichText::new("Type a name (for example: llama 3 8b), or paste a Hugging Face link.").size(11.5).color(t.text_dim)).wrap());
            let r = ui.add(
                egui::TextEdit::singleline(&mut app.rek.ai.mdl.query)
                    .id_salt("rek-models-query")
                    .hint_text("Model name or link")
                    .desired_width(ui.available_width())
                    .text_color(t.text),
            );
            app.auto.add("rek.models.query", r.rect, "Search Hugging Face");
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let net_busy = app.rek.ai.mdl.net_busy;
            let b = pill(ui, &t, "Search", Kind::Normal, !net_busy && !app.rek.ai.mdl.query.trim().is_empty());
            app.auto.add("rek.models.search", b.rect, "Search");
            do_search = (b.clicked() || enter) && !net_busy && !app.rek.ai.mdl.query.trim().is_empty();
            if net_busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Asking Hugging Face...").size(12.0).color(t.text_dim));
                });
            }
            let hits = app.rek.ai.mdl.hits.clone();
            for (i, h) in hits.iter().enumerate() {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let b = pill(ui, &t, "Files", Kind::Normal, !app.rek.ai.mdl.net_busy);
                    app.auto.add(&format!("rek.models.repo.{i}"), b.rect, "Show this repository's files");
                    if b.clicked() {
                        open_repo = Some(h.id.clone());
                    }
                    ui.add(egui::Label::new(RichText::new(format!("{}   {} downloads", h.id, h.downloads)).size(11.5).color(t.text)).truncate());
                });
            }
            if let Some((repo, files)) = app.rek.ai.mdl.repo.clone() {
                ui.add_space(6.0);
                ui.label(RichText::new(&repo).strong().size(12.0).color(t.text));
                ui.add(
                    egui::Label::new(
                        RichText::new("Smaller files run on smaller cards and are a little less accurate. Q4 is a good middle.").size(11.5).color(t.text_dim),
                    )
                    .wrap(),
                );
                for (i, f) in files.iter().enumerate() {
                    let have = models_now.iter().any(|m| m.name == f.name);
                    ui.horizontal_wrapped(|ui| {
                        if have {
                            ui.label(RichText::new("Downloaded").size(11.5).color(t.go_fill));
                        } else {
                            let b = pill(ui, &t, "Download", Kind::Go, !downloading && !f.projector);
                            app.auto.add(&format!("rek.models.file.{i}"), b.rect, "Download this file");
                            if b.clicked() {
                                download = Some((repo.clone(), f.path.clone(), Some(f.clone())));
                            }
                        }
                        let tag = if f.projector { "  (image add-on, not a model by itself)" } else { "" };
                        ui.label(RichText::new(format!("{}  {}{tag}", f.name, bytes_gb(f.size))).size(11.5).color(t.text_dim));
                    });
                }
            }
        });
        ui.add_space(8.0);
        let _ = Stroke::NONE;
    });

    // ---- act
    let m = &mut app.rek.ai.mdl;
    if back {
        m.open = false;
    }
    if rescan {
        m.devices = None;
        m.video_cards = None;
    }
    if let Some(choice) = set_video
        && choice != m.video_choice
    {
        gpu::save_video_adapter(choice.as_deref());
        m.video_choice = choice;
    }
    if cancel_dl && let Some(d) = &m.dl {
        d.cancel.store(true, Ordering::Relaxed);
    }
    if let Some(p) = set_placement
        && p != m.placement
    {
        m.placement = p;
        gpu::save_placement(&m.placement);
        // the loaded model keeps its old place until it is loaded again
        app.rek.ai.drop_server();
    }
    if let Some(name) = use_model {
        app.rek.ai.choose_model(name);
    }
    if let Some(d) = delete {
        let m = &mut app.rek.ai.mdl;
        if let Some(name) = d.strip_prefix('?') {
            m.confirm_delete = Some(name.to_string());
        } else {
            m.confirm_delete = None;
            let shared = paths::shared_llm_dir();
            let path = std::path::Path::new(&d);
            if !d.is_empty() && path.starts_with(&shared) && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
                match std::fs::remove_file(path) {
                    Ok(()) => {
                        m.note = Some((true, format!("Deleted {}.", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())));
                        app.rek.ai.rescan();
                    }
                    Err(e) => m.note = Some((false, format!("Could not delete it: {e}"))),
                }
            }
        }
    }
    if let Some((repo, path, known)) = download {
        start_download(app, &repo, &path, known);
    }
    if let Some(repo) = open_repo {
        start_repo(app, repo);
    }
    if do_search {
        search(app);
    }
}

fn start_repo(app: &mut FilmcraftApp, repo: String) {
    let m = &mut app.rek.ai.mdl;
    m.net_busy = true;
    m.note = None;
    let (tx, rx) = channel();
    m.net_rx = Some(rx);
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| models::repo_files(&repo).map(|f| (repo.clone(), f)));
        let _ = match r {
            Ok(Ok((repo, f))) => tx.send(Net::Files(repo, Ok(f))),
            Ok(Err(e)) => tx.send(Net::Files(String::new(), Err(e))),
            Err(_) => tx.send(Net::Files(String::new(), Err("The search crashed.".into()))),
        };
    });
}

fn search(app: &mut FilmcraftApp) {
    let q = app.rek.ai.mdl.query.trim().to_string();
    // a pasted link goes straight to that repository's files
    if let Some((repo, _)) = models::parse_link(&q).filter(|_| q.contains('/') && !q.contains(' ')) {
        app.rek.ai.mdl.hits.clear();
        start_repo(app, repo);
        return;
    }
    let m = &mut app.rek.ai.mdl;
    m.net_busy = true;
    m.note = None;
    m.repo = None;
    let (tx, rx) = channel();
    m.net_rx = Some(rx);
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| models::search(&q)).unwrap_or_else(|_| Err("The search crashed.".into()));
        let _ = tx.send(Net::Hits(r));
    });
}

/// What the choice of card comes to, and the one option that goes with it (the window on the chosen card
/// too). Used by the page and by the top bar's GPU button.
pub(crate) fn video_notes(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let t = app.tokens;
    let (choice, window_too) = {
        let m = &app.rek.ai.mdl;
        (m.video_choice.clone(), m.video_window)
    };
    let window_card = app.gpu.as_ref().map(|g| g.render_state.adapter.get_info().name);
    let dim = |text: String| RichText::new(text).size(12.0).color(t.text_dim);
    match &window_card {
        Some(w) => {
            ui.add(egui::Label::new(RichText::new(format!("Window and screen: {w}")).size(12.0).color(t.go_fill)).wrap());
        }
        None => {
            ui.add(egui::Label::new(dim("The editor is drawing on the CPU right now.".into())).wrap());
        }
    }
    ui.add(egui::Label::new(dim(format!("Decoding and exports: {}", choice.as_deref().unwrap_or("automatic")))).wrap());
    let elsewhere = choice.as_deref().is_some_and(|c| window_card.as_deref().is_none_or(|w| !w.eq_ignore_ascii_case(c) && !w.contains(c) && !c.contains(w)));
    if choice.is_some() && (elsewhere || window_too) {
        let mut on = window_too;
        let label = format!("Draw the window on {} too", choice.as_deref().unwrap_or(""));
        let r = ui.checkbox(&mut on, label);
        app.auto.add_response("rek.models.windowToo", &r, "Draw the window on the chosen card too");
        if r.changed() {
            gpu::save_video_window(on);
            app.rek.ai.mdl.video_window = on;
        }
        ui.add(
            egui::Label::new(dim(
                "Off is faster when your monitors are on another card: that card then does not have to copy every picture across. Close and reopen the app to switch.".into(),
            ))
            .wrap(),
        );
    } else if choice.is_none() {
        ui.add(egui::Label::new(dim("Automatic draws on the card your monitors are on.".into())).wrap());
    }
}

/// The choices of the GPU button in the top bar: which card the app (the editor and its renders)
/// uses, and where the AI chat model runs. The same choices as the page of the AI Transcript Scanner.
pub(crate) fn picker_ui(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    poll(app, &ctx);
    ensure_devices(app);
    let placement_now = placement(app);
    let t = app.tokens;
    let (video_choice, cards, devices) = {
        let m = &app.rek.ai.mdl;
        (m.video_choice.clone(), m.video_cards.clone(), m.devices.clone())
    };
    let running_name = app.gpu.as_ref().map(|g| g.render_state.adapter.get_info().name);
    let busy_model = app.rek.ai.is_busy();
    let (mut set_video, mut set_placement): (Option<Option<String>>, Option<Placement>) = (None, None);
    ui.set_min_width(320.0);

    ui.label(RichText::new("App and rendering").strong().size(12.5).color(t.text));
    let auto = ui.selectable_label(video_choice.is_none(), "Automatic (Windows decides)");
    app.auto.add_response("topbar.gpu.app.auto", &auto, "Automatic");
    if auto.clicked() {
        set_video = Some(None);
    }
    for (n, (name, backends)) in cards.clone().unwrap_or_default().into_iter().enumerate() {
        let r = ui.selectable_label(video_choice.as_deref() == Some(name.as_str()), format!("{name}  ({backends})"));
        app.auto.add_response(&format!("topbar.gpu.app.{n}"), &r, &name);
        if r.clicked() {
            set_video = Some(Some(name));
        }
    }
    if cards.is_none() {
        ui.label(RichText::new("Looking for graphics cards...").size(12.0).color(t.text_dim));
    }
    let _ = &running_name;
    video_notes(app, ui);

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(2.0);
    ui.label(RichText::new("AI chat model").strong().size(12.5).color(t.text));
    ui.add_enabled_ui(!busy_model, |ui| {
        let auto = ui.selectable_label(placement_now == Placement::Auto, placement_text(&Placement::Auto));
        app.auto.add_response("topbar.gpu.ai.auto", &auto, "Automatic");
        if auto.clicked() {
            set_placement = Some(Placement::Auto);
        }
        for (n, d) in devices.clone().unwrap_or_default().iter().enumerate() {
            let r = ui.selectable_label(placement_now == Placement::Device(d.name.clone()), card_text(d));
            app.auto.add_response(&format!("topbar.gpu.ai.{n}"), &r, &d.name);
            if r.clicked() {
                set_placement = Some(Placement::Device(d.name.clone()));
            }
        }
        let cpu = ui.selectable_label(placement_now == Placement::Cpu, placement_text(&Placement::Cpu));
        app.auto.add_response("topbar.gpu.ai.cpu", &cpu, "CPU");
        if cpu.clicked() {
            set_placement = Some(Placement::Cpu);
        }
    });
    if devices.is_none() {
        ui.label(RichText::new("Looking for graphics cards...").size(12.0).color(t.text_dim));
    } else if devices.as_ref().is_some_and(|d| d.is_empty()) {
        ui.label(RichText::new("No card was found for the AI; it will run on the CPU.").size(12.0).color(t.text_dim));
    }
    if busy_model {
        ui.label(RichText::new("The AI is working; change this when it is done.").size(12.0).color(t.text_dim));
    }

    let m = &mut app.rek.ai.mdl;
    if let Some(choice) = set_video
        && choice != m.video_choice
    {
        gpu::save_video_adapter(choice.as_deref());
        m.video_choice = choice;
    }
    if let Some(p) = set_placement
        && p != m.placement
    {
        m.placement = p;
        gpu::save_placement(&m.placement);
        // the loaded model keeps its old place until it is loaded again
        app.rek.ai.drop_server();
    }
}
