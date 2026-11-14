//! REK Video Clipper additions to the editor: the New REK Project dialog and the YouTube
//! downloader (a window and the Import screen's card). Downloads run on a worker thread; the UI
//! thread adds the finished video and its transcript to the project through engine commands, so
//! everything stays undoable and scriptable (`rek.*`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Align2, Color32, RichText, vec2};
use serde_json::json;

use rek_clipper::job::Downloaded;
use rek_clipper::ytdlp::VideoInfo;

use crate::FilmcraftApp;
use crate::native_dialogs::FileDialog;

enum Msg {
    Progress(f64, String),
    Done(Box<Result<Downloaded, String>>),
}

struct DownloadJob {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    percent: f64,
    message: String,
}

/// State of the REK dialogs (lives in `FilmcraftApp::rek`).
#[derive(Default)]
pub struct RekUi {
    pub new_open: bool,
    pub new_name: String,
    pub new_parent: String,
    pub new_error: String,
    pub yt_open: bool,
    pub url: String,
    pub lang: String,
    pub info: Option<VideoInfo>,
    pub error: String,
    pub notice: String,
    analyzing: Option<Receiver<Result<VideoInfo, String>>>,
    job: Option<DownloadJob>,
    pub transcript: crate::panels::rek_transcript::ClipTranscriptUi,
    pub ai: crate::panels::rek_ai::AiUi,
    pub cc: crate::panels::rek_cc::CcUi,
    /// The download options (loaded on first use, saved when changed).
    pub dl_opts: Option<rek_clipper::options::DownloadOptions>,
    panel_checked: bool,
    pub titler: crate::panels::titler::TitlerUi,
    /// The Generate Title Cards window.
    pub cards: crate::panels::title_cards::CardsUi,
    /// The project file the Export screen's folder was chosen for.
    pub export_for: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Normal,
    Go,
    Stop,
}

/// The REK Video Clipper graphic as a texture: the 64 px picture for small uses (the header), the
/// 256 px one for big ones. Decoded once; `None` only if the embedded picture were unreadable.
pub(crate) fn logo(ctx: &egui::Context, big: bool) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique(("rek-logo", big));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let png: &[u8] = if big {
        include_bytes!("../../../../assets/rek-brand/rek-video-clipper-256.png")
    } else {
        include_bytes!("../../../../assets/rek-brand/rek-video-clipper-64.png")
    };
    let icon = eframe::icon_data::from_png_bytes(png).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
    let tex = ctx.load_texture(if big { "rek-logo-256" } else { "rek-logo-64" }, image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// Draw the logo in `rect`.
pub(crate) fn paint_logo(p: &egui::Painter, ctx: &egui::Context, rect: egui::Rect, big: bool) {
    if let Some(tex) = logo(ctx, big) {
        p.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    }
}

/// A REK pill button: indigo by default, teal for the main action, rose to stop.
pub(crate) fn pill(ui: &mut egui::Ui, t: &crate::theme::Tokens, text: &str, kind: Kind, enabled: bool) -> egui::Response {
    let fill = match kind {
        Kind::Normal => t.btn_fill,
        Kind::Go => t.go_fill,
        Kind::Stop => t.danger,
    };
    let b = egui::Button::new(RichText::new(text).color(t.btn_text).strong()).fill(fill).corner_radius(14.0).min_size(vec2(0.0, 28.0));
    ui.add_enabled(enabled, b)
}

fn default_projects_dir() -> String {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_default();
    home.join("Documents").join("REK Video Clipper Projects").to_string_lossy().into_owned()
}

pub fn open_new_project(app: &mut FilmcraftApp) {
    let r = &mut app.rek;
    if r.new_parent.is_empty() {
        r.new_parent = default_projects_dir();
    }
    if r.new_name.is_empty() {
        r.new_name = "My Clips".into();
    }
    r.new_error.clear();
    r.new_open = true;
}

/// Bring up the Text panel on one of our tabs (Clip Transcript / AI Transcript Scanner).
pub fn show_text_tab(app: &mut FilmcraftApp, tab: &str) {
    app.ui.mode = crate::state::Mode::Edit;
    app.show_panel(crate::dock::PanelKind::Text);
    // the Clip Transcript tab is the Transcript tab looking at a clip
    if tab == "Clip Transcript" {
        app.ui.transcript_scope.pick_clip();
        app.ui.text_tab = "Transcript".into();
    } else {
        app.ui.text_tab = tab.into();
    }
}

/// Bring up the YouTube downloader panel (tabbed beside Project).
pub fn open_youtube(app: &mut FilmcraftApp) {
    app.ui.mode = crate::state::Mode::Edit;
    app.show_panel(crate::dock::PanelKind::Downloader);
}

/// The downloader's own panel: the same form as before, scrolling, with the download options.
pub fn downloader_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, 0.0, t.panel_bg);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 8.0))).id_salt("rek-downloader"));
    child.set_clip_rect(rect);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut child, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tl!("Download from YouTube")).strong().size(15.0).color(t.text));
        ui.add_space(6.0);
        youtube_panel(app, ui);
    });
}

/// "Additional Download Options" (as in REK Video Downloader): what is saved with the video.
fn download_options(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let t = app.tokens;
    let mut o = app.rek.dl_opts.clone().unwrap_or_else(rek_clipper::options::DownloadOptions::load);
    let before = o.clone();
    ui.add_space(10.0);
    egui::CollapsingHeader::new(RichText::new(tl!("Additional download options")).strong().color(t.text)).default_open(true).show(ui, |ui| {
        ui.label(
            RichText::new(tl!("These apply to every download. The original MP4 is always saved, in the project's Master Videos folder."))
                .color(t.text_dim)
                .size(11.5),
        );
        ui.add_space(4.0);
        let mut row = |ui: &mut egui::Ui, id: &str, label: &str, v: &mut bool| {
            let r = ui.checkbox(v, label);
            app.auto.add(&format!("rek.dl.opt.{id}"), r.rect, label);
        };
        row(ui, "thumbnail", tl!("Save Thumbnail File"), &mut o.save_thumbnail);
        row(ui, "metadata", tl!("Write Metadata"), &mut o.write_metadata);
        row(ui, "uploadDate", tl!("Use Upload Date as Media Created"), &mut o.upload_date_as_created);
        row(ui, "subtitles", tl!("Save Subtitle Files"), &mut o.save_subtitles);
        row(ui, "transcript", tl!("Save Transcript Text File"), &mut o.save_transcript_text);
        row(ui, "auto", tl!("Include Auto Captions In Saved Files"), &mut o.include_auto_captions);
        row(ui, "embed", tl!("Embed / Remux Subtitles or Auto Captions (Choose Above)"), &mut o.embed_subtitles);
        row(ui, "overwrite", tl!("Overwrite Existing"), &mut o.overwrite_existing);
    });
    if o != before {
        o.save();
    }
    app.rek.dl_opts = Some(o);
}

/// Called every frame: collect worker results, draw the windows.
pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    poll(app, ctx);
    crate::panels::rek_ai::poll(app, ctx);
    crate::panels::rek_cc::update(app, ctx);
    crate::panels::titler::show(app, ctx);
    crate::panels::title_cards::show(app, ctx);
    if app.rek.new_open {
        new_project_window(app, ctx);
    }
    // first run with this panel: put it in an existing layout too (once), without taking Project's place
    if !app.rek.panel_checked {
        app.rek.panel_checked = true;
        let marker = rek_clipper::paths::app_data_dir().join("downloader-panel-added");
        if !marker.exists() {
            let there = crate::dock::LayoutExt::is_docked(&app.ui.dock, crate::dock::PanelKind::Downloader);
            if !there {
                app.show_panel(crate::dock::PanelKind::Downloader);
                app.show_panel(crate::dock::PanelKind::Project);
            }
            if let Some(dir) = marker.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&marker, b"1");
        }
    }
}

// ------------------------------------------------------------------ New REK project

fn new_project_window(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let t = app.tokens;
    let mut create = false;
    let mut browse = false;
    let mut close = false;
    egui::Window::new(tl!("New REK Project"))
        .id(egui::Id::unique("rek-new-project"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            egui::Grid::new("rek-new-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tl!("Project name"));
                let r = ui.add(egui::TextEdit::singleline(&mut app.rek.new_name).desired_width(380.0));
                app.auto.add("rek.new.name", r.rect, "Project name");
                ui.end_row();
                ui.label(tl!("Location"));
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut app.rek.new_parent).desired_width(300.0));
                    app.auto.add("rek.new.location", r.rect, "Location");
                    if pill(ui, &t, tl!("Browse…"), Kind::Normal, true).clicked() {
                        browse = true;
                    }
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(RichText::new(tl!("The project is a self-contained folder:")).color(t.text_dim).size(12.0));
            ui.label(RichText::new("    Project Files   •   Master Videos   •   Finished Videos").color(t.text).size(12.0));
            ui.label(RichText::new(tl!("You can move or archive the whole folder to another drive and open it again later.")).color(t.text_dim).size(12.0));
            ui.label(
                RichText::new(tl!("A folder you made first is used as it is: the folders that are already there are kept and only the missing ones are made."))
                    .color(t.text_dim)
                    .size(12.0),
            );
            if !app.rek.new_error.is_empty() {
                ui.add_space(4.0);
                ui.colored_label(t.danger, &app.rek.new_error);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = !app.rek.new_name.trim().is_empty() && !app.rek.new_parent.trim().is_empty();
                if pill(ui, &t, tl!("Create project"), Kind::Go, ok).clicked() || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    create = true;
                }
                if pill(ui, &t, tl!("Cancel"), Kind::Normal, true).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        });
    if browse {
        let at = Some(app.rek.new_parent.clone()).filter(|p| std::path::Path::new(p).is_dir());
        app.pick_ui(FileDialog::Folder { at }, |app, paths| {
            if let Some(p) = paths.into_iter().next() {
                app.rek.new_parent = p;
            }
        });
    }
    if create {
        let params = json!({ "name": app.rek.new_name.trim(), "parent": app.rek.new_parent.trim() });
        match app.session.execute("rek.project.new", params) {
            Ok(r) => {
                app.rek.new_open = false;
                app.rek.new_error.clear();
                app.ui.mode = crate::state::Mode::Edit;
                let used: Vec<&str> = r["existing"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
                app.ui.status = if used.is_empty() {
                    tl!("REK project created. Use File ▸ Import From ▸ YouTube… to download a video.").into()
                } else {
                    format!("{} {}", tl!("REK project created using the folders already there:"), used.join(", "))
                };
            }
            Err(e) => app.rek.new_error = e.to_string(),
        }
    }
    if close {
        app.rek.new_open = false;
    }
}

// ------------------------------------------------------------------ YouTube

fn start_analyze(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let url = app.rek.url.trim().to_string();
    if url.is_empty() {
        return;
    }
    app.rek.error.clear();
    app.rek.info = None;
    app.rek.notice.clear();
    let (tx, rx) = channel();
    app.rek.analyzing = Some(rx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| match rek_clipper::paths::ytdlp() {
            Some(exe) => rek_clipper::ytdlp::analyze(&exe, &url).map_err(|e| e.to_string()),
            None => Err("The downloader (yt-dlp) is missing from this installation.".to_string()),
        })
        .unwrap_or_else(|_| Err("the lookup stopped unexpectedly".into()));
        let _ = tx.send(r);
        ctx.request_repaint();
    });
}

fn start_download(app: &mut FilmcraftApp, ctx: &egui::Context, master: std::path::PathBuf) {
    let url = app.rek.info.as_ref().map(|i| i.url.clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| app.rek.url.trim().to_string());
    let lang = if app.rek.lang.is_empty() { "en".to_string() } else { app.rek.lang.clone() };
    let opts = app.rek.dl_opts.clone().unwrap_or_else(rek_clipper::options::DownloadOptions::load);
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    app.rek.job = Some(DownloadJob { rx, cancel, percent: 0.0, message: tl!("Starting...").into() });
    app.rek.error.clear();
    app.rek.notice.clear();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let ctx2 = ctx.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut on = |p: f64, m: &str| {
                let _ = tx2.send(Msg::Progress(p, m.to_string()));
                ctx2.request_repaint();
            };
            rek_clipper::job::fetch(&url, &lang, &master, &opts, &c2, &mut on)
        }))
        .unwrap_or_else(|_| Err("the download stopped unexpectedly".into()));
        let _ = tx.send(Msg::Done(Box::new(result)));
        ctx.request_repaint();
    });
}

fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if let Some(rx) = &app.rek.analyzing {
        match rx.try_recv() {
            Ok(Ok(info)) => {
                app.rek.info = Some(info);
                app.rek.analyzing = None;
            }
            Ok(Err(e)) => {
                app.rek.error = e;
                app.rek.analyzing = None;
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => app.rek.analyzing = None,
        }
    }
    let mut finished: Option<Result<Downloaded, String>> = None;
    if let Some(job) = &mut app.rek.job {
        loop {
            match job.rx.try_recv() {
                Ok(Msg::Progress(p, m)) => {
                    job.percent = p;
                    job.message = m;
                }
                Ok(Msg::Done(r)) => {
                    finished = Some(*r);
                    break;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    finished = Some(Err("the download stopped unexpectedly".into()));
                    break;
                }
            }
        }
    }
    if let Some(result) = finished {
        app.rek.job = None;
        match result {
            Ok(d) => add_downloaded(app, d),
            Err(e) if e == "cancelled" => app.rek.notice = tl!("Download cancelled.").into(),
            Err(e) => app.rek.error = e,
        }
    }
}

fn add_downloaded(app: &mut FilmcraftApp, d: Downloaded) {
    let transcript = d.transcript.as_ref().map(|t| t.to_engine_json());
    match app.session.execute("rek.youtube.addDownloaded", json!({ "file": d.file.to_string_lossy(), "transcript": transcript })) {
        Ok(r) => {
            let item = r.get("item").and_then(|v| v.as_u64());
            let words = r.get("words").and_then(|v| v.as_u64()).unwrap_or(0);
            if let Some(item) = item {
                let _ = app.session.execute("source.open", json!({ "item": item }));
            }
            let note = if words > 0 { tlf!("Transcript: {n} words.", n = words) } else { format!("{} {}", tl!("No transcript."), d.transcript_note) };
            app.rek.notice = format!("{} \"{}\". {}", tl!("Downloaded"), d.info.title, note);
            app.ui.status = app.rek.notice.clone();
            app.rek.info = None;
            app.rek.url.clear();
            show_text_tab(app, "Clip Transcript");
        }
        Err(e) => app.rek.error = e.to_string(),
    }
}

fn fmt_duration(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The download form: used in the window and on the Import screen.
pub fn youtube_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let root = rek_clipper::projectfs::root_of(std::path::Path::new(app.session.path.as_deref().unwrap_or("")));
    let busy = app.rek.job.is_some();
    if root.is_none() {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(t.text_dim, tl!("Downloads go into the project's Master Videos folder, so you need a REK project first."));
        });
        if pill(ui, &t, tl!("New REK project…"), Kind::Go, true).clicked() {
            open_new_project(app);
        }
        ui.add_space(6.0);
    }
    // address
    let mut lookup = false;
    ui.horizontal(|ui| {
        let r = ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(&mut app.rek.url).desired_width(ui.available_width() - 110.0).hint_text(tl!("Paste a YouTube link…")),
        );
        app.auto.add("rek.youtube.url", r.rect, "YouTube link");
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let can = !busy && app.rek.analyzing.is_none() && !app.rek.url.trim().is_empty();
        let label = if app.rek.analyzing.is_some() { tl!("Reading…") } else { tl!("Look up") };
        if pill(ui, &t, label, Kind::Normal, can).clicked() || (enter && can) {
            lookup = true;
        }
    });
    if lookup {
        start_analyze(app, &ctx);
    }
    if !app.rek.error.is_empty() {
        ui.add_space(4.0);
        ui.colored_label(t.danger, app.rek.error.clone());
    }
    if !app.rek.notice.is_empty() {
        ui.add_space(4.0);
        ui.colored_label(t.text_dim, app.rek.notice.clone());
    }
    // what was found
    let mut start = false;
    if let Some(info) = app.rek.info.clone() {
        ui.add_space(8.0);
        egui::Frame::new().fill(t.field_bg).stroke(egui::Stroke::new(1.0, t.panel_line)).corner_radius(12.0).inner_margin(egui::Margin::same(10)).show(
            ui,
            |ui| {
                ui.label(RichText::new(&info.title).strong().size(14.0));
                ui.label(RichText::new(&info.uploader).color(t.text_dim));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}  •  {}", info.best_label, fmt_duration(info.duration))).color(t.timecode));
                    let manual = info.captions.iter().any(|c| !c.auto);
                    let caps = if info.captions.is_empty() {
                        tl!("no captions")
                    } else if manual {
                        tl!("captions available")
                    } else {
                        tl!("auto captions")
                    };
                    ui.label(RichText::new(caps).color(if info.captions.is_empty() { t.danger } else { t.text_dim }));
                });
            },
        );
        // transcript language: real captions and original-language tracks, not machine translations
        let mut own: Vec<_> = info.captions.iter().filter(|c| !c.auto || c.lang.ends_with("-orig")).collect();
        if own.is_empty() {
            own = info.captions.iter().take(40).collect();
        }
        if own.len() > 1 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tl!("Transcript language"));
                let shown = if app.rek.lang.is_empty() { tl!("Automatic").to_string() } else { app.rek.lang.clone() };
                craft_ui::ComboBox::from_id_salt("rek-lang").selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.rek.lang, String::new(), tl!("Automatic"));
                    for c in &own {
                        ui.selectable_value(&mut app.rek.lang, c.lang.clone(), format!("{} [{}]{}", c.name, c.lang, if c.auto { " - auto" } else { "" }));
                    }
                });
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if pill(ui, &t, tl!("Download original MP4"), Kind::Go, root.is_some() && !busy).clicked() {
                start = true;
            }
            ui.label(RichText::new(tl!("Best quality, straight from YouTube, no conversion.")).color(t.text_dim).size(11.5));
        });
    }
    if start && let Some(root) = root {
        start_download(app, &ctx, rek_clipper::projectfs::master_dir(&root));
    }
    // progress
    if let Some(job) = &app.rek.job {
        ui.add_space(8.0);
        ui.label(&job.message);
        ui.add(egui::ProgressBar::new((job.percent / 100.0).clamp(0.0, 1.0) as f32).fill(t.go_fill).text(format!("{:.0}%", job.percent)));
        if pill(ui, &t, tl!("Cancel"), Kind::Stop, true).clicked() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
    download_options(app, ui);
    let _ = Color32::WHITE;
}
