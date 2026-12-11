use super::*;

impl FilmcraftApp {
    // ---------------------------------------------------------------- frame

    /// Settings ▸ Media ▸ Automatically refresh growing files: every *Refresh growing files every*
    /// seconds, and as soon as the window comes back to the front (after a render in another app),
    /// stamp the project's media files on a worker thread and read the changed ones again
    /// ([`filmcraft_engine::media_watch`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn tick_media_refresh(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(r) = self.session.poll_media_scan() {
            match r {
                Ok(r) => {
                    if let Some(n) = r["refreshed"].as_array().map(Vec::len).filter(|n| *n > 0) {
                        self.toast = Some((format!("Refreshed {n} media item(s) changed on disk"), now));
                    }
                }
                Err(e) => self.toast = Some((e.to_string(), now)),
            }
        }
        let media = &self.session.prefs.media;
        let (on, every) = (media.refresh_growing_files, f64::from(media.growing_refresh_seconds.max(1)));
        let (last_key, focus_key) = (egui::Id::unique("mediaWatch.lastScan"), egui::Id::unique("mediaWatch.focused"));
        let focused = self.native_window_focused.unwrap_or(false);
        let was_focused: bool = ctx.data(|d| d.get_temp(focus_key)).unwrap_or(focused);
        ctx.data_mut(|d| d.insert_temp(focus_key, focused));
        if !on || filmcraft_engine::media_watch::media_files(&self.session.project, &self.session.media).is_empty() {
            return;
        }
        let last: f64 = ctx.data(|d| d.get_temp(last_key)).unwrap_or(f64::NEG_INFINITY);
        if now - last >= every || (focused && !was_focused) {
            ctx.data_mut(|d| d.insert_temp(last_key, now));
            self.session.start_media_scan();
        }
        let wait = if self.session.media_scan.is_some() { 0.1 } else { (every - (now - last)).clamp(0.1, every) };
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
    }

    /// A project is open: it has a file, or it holds work that is not saved yet (a recovered session).
    pub fn project_open(&self) -> bool {
        self.session.path.is_some() || self.session.is_dirty()
    }

    /// True when the product's rule keeps the person on the Import screen: no project is open.
    pub fn project_required(&self) -> bool {
        self.require_project && !self.project_open()
    }

    /// With `require_project`: no project -> only the Import screen (closing a project lands there); a project that has just been
    /// created or opened -> the Edit screen.
    fn gate_on_project(&mut self) {
        if !self.require_project {
            return;
        }
        let open = self.project_open();
        if !open {
            self.ui.mode = state::Mode::Import;
        } else if !self.had_project {
            self.ui.mode = state::Mode::Edit;
        }
        self.had_project = open;
    }

    /// Top-level UI pass: set the language, honor the injected panic test hook, lay out header, body and status bar, and dispatch the active mode.
    pub(super) fn frame(&mut self, ui: &mut egui::Ui) {
        i18n::set_current(self.ui.language);
        if std::mem::take(&mut self.panic_next_frame) {
            crash::injected_fault("injected UI fault");
        }
        let ctx = ui.ctx().clone();
        self.gate_on_project();
        // Text to Speech panel selection and its repaint cadence are presentation state; they do
        // not poll a background queue.
        panels::tts::follow_selection(self);
        if self.ui.tts.pending.is_some() || self.ui.tts.download_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let t = self.tokens;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, t.app_bg);
        if self.ui.fullscreen_program {
            ui.painter().rect_filled(full, 0.0, egui::Color32::BLACK);
            panels::monitor::show(self, ui, full, panels::monitor::Which::Program);
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            return;
        }
        // Premiere's layout: the menus in a row of their own under the title bar (with the
        // graphics cards' meter and choice at its right), then the Import / Edit / Export row
        let menu_h = if self.ui.show_header { header::menu_row_height(self) } else { 0.0 };
        let header_h = if self.ui.show_header { header::HEIGHT } else { 0.0 };
        let menu_row = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), menu_h));
        let header = egui::Rect::from_min_size(egui::pos2(full.min.x, full.min.y + menu_h), egui::vec2(full.width(), header_h));
        if self.ui.show_header {
            if menu_h > 0.0 {
                header::show_menu_row(self, ui, menu_row);
            }
            header::show(self, ui, header);
        }
        let status_h = if self.ui.show_status_bar { STATUS_BAR_H } else { 0.0 };
        let body = egui::Rect::from_min_max(egui::pos2(full.min.x + 1.0, header.max.y + 1.0), egui::pos2(full.max.x - 1.0, full.max.y - status_h - 2.0));
        match self.ui.mode {
            state::Mode::Edit => self.dock_area(ui, body),
            state::Mode::Import => panels::import_mode::show(self, ui, body),
            state::Mode::Export => panels::export_mode::show(self, ui, body),
        }
        // the Timeline has had its chance to place a file drop this frame; anything left stays a bin import
        self.pending_timeline_drop = None;
        panels::dialogs::show(self, &ctx);
        updates_ui::show(self, &ctx);
        if !self.ui.show_status_bar {
            return;
        }
        // Status / hint bar
        let sb = egui::Rect::from_min_max(egui::pos2(full.min.x, full.max.y - status_h), full.max);
        ui.painter().rect_filled(sb, 0.0, t.header_bg);
        let now = ui.input(|i| i.time);
        if self.ui.status != self.status_seen.0 {
            self.status_seen = (self.ui.status.clone(), now);
        } else if !self.ui.status.is_empty() {
            if now - self.status_seen.1 > 8.0 {
                self.ui.status.clear();
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        // The control server's startup notice (#3436): a session that asked for `--control` must
        // be able to see that it is not serving, whenever it looks. Any real status replaces it;
        // it comes back once that clears. Each cause translates as a whole sentence, so the
        // status bar reads in the interface language throughout.
        if self.ui.status.is_empty()
            && let Some(notice) = &self.control_notice
        {
            match notice {
                crate::ControlNotice::Token => {
                    self.ui.status =
                        tl!("The control server is disabled: FILMCRAFT_CONTROL_TOKEN must contain 64 random hex characters (see docs/control-protocol.md)")
                            .into()
                }
            }
        }
        // the running job takes the right of the bar; the message keeps the rest and is cut at it
        let job = self.running_job();
        let job_w = if job.is_some() { STATUS_JOB_W } else { 0.0 };
        let (hint, color) = if !self.ui.status.is_empty() { (self.ui.status.clone(), t.text) } else { (self.hint_text(), t.text_dim) };
        let room = egui::Rect::from_min_max(sb.min, egui::pos2((sb.max.x - job_w).max(sb.min.x + 40.0), sb.max.y));
        // the bar goes under the text, so a click on the text selects it and one beside it dismisses the message
        let resp = ui.interact(room, egui::Id::unique("status-bar"), egui::Sense::click());
        if resp.clicked() {
            self.ui.status.clear();
        }
        // A label, not painted text, so a path or an error can be selected and copied (#2295); a message
        // too long for the room ends in "…" before the running job's progress.
        let text = egui::Rect::from_min_max(egui::pos2(sb.min.x + 12.0, sb.min.y), egui::pos2((room.max.x - 8.0).max(sb.min.x + 12.0), sb.max.y));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(text).id_salt("status-text").layout(egui::Layout::left_to_right(egui::Align::Center)));
        let shown = row.add(egui::Label::new(egui::RichText::new(&hint).font(Tokens::ui(STATUS_TEXT)).color(color)).selectable(true).truncate());
        self.auto.add("status.text", shown.rect, &hint);
        if let Some(job) = job {
            self.job_status(ui, sb, &t, &job);
        }
    }

    /// The running job (export / render previews), if any; plays the rendered range when a preview
    /// render completes. Runs every frame, with or without the status bar.
    pub(super) fn poll_jobs(&mut self, ctx: &egui::Context) -> Option<filmcraft_engine::Job> {
        use std::sync::atomic::Ordering;
        crate::panels::timeline::cache_project_media(self, ctx);
        crate::panels::timeline::settle_waveform_job(self);
        for (path, r) in self.session.poll_document_imports() {
            self.ui.status = document_import_status(&path, &r);
        }
        let running = shown_job(&self.session.jobs);
        // Play after rendering previews.
        if let Some((id, from)) = self.watched_render
            && let Some(j) = self.session.jobs.iter().find(|j| j.id == id)
            && j.progress.finished.load(Ordering::Relaxed)
        {
            self.watched_render = None;
            let ok = j.progress.error.lock().map(|e| e.is_none()).unwrap_or(false);
            if ok && self.ui.play_after_render && !self.playback.playing {
                self.session.set_playhead(from);
                self.play(1.0);
            }
        }
        let job = running?;
        if job.label.starts_with("Rendering ") && !job.label.contains("audio") && self.watched_render.is_none_or(|w| w.0 != job.id) {
            let from = self.session.active_sequence().and_then(|q| q.mark_in).unwrap_or(Tick::ZERO);
            self.watched_render = Some((job.id, from));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        Some(job)
    }

    /// The running job for drawing only; polling/play-after-render stays in logic.
    fn running_job(&self) -> Option<filmcraft_engine::Job> {
        shown_job(&self.session.jobs)
    }

    /// Right side of the status bar: the running job (export / render previews) with a progress
    /// bar and a cancel button.
    fn job_status(&mut self, ui: &mut egui::Ui, sb: egui::Rect, t: &Tokens, job: &filmcraft_engine::Job) {
        use std::sync::atomic::Ordering;
        let f = job.progress.fraction().clamp(0.0, 1.0);
        let left = job.progress.eta().map(panels::left_text).unwrap_or_default();
        let cancel = egui::Rect::from_center_size(egui::pos2(sb.max.x - 16.0, sb.center().y), egui::vec2(18.0, 18.0));
        let bar = egui::Rect::from_min_size(egui::pos2(cancel.min.x - 168.0, sb.center().y - 4.0), egui::vec2(160.0, 8.0));
        let p = ui.painter();
        p.rect_filled(bar, 4.0, t.separator);
        p.rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * f, bar.height())), 4.0, t.accent);
        let verb = status_verb(&job.label);
        p.with_clip_rect(egui::Rect::from_min_max(egui::pos2(sb.max.x - STATUS_JOB_W, sb.min.y), egui::pos2(bar.min.x, sb.max.y))).text(
            egui::pos2(bar.min.x - 10.0, sb.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{verb}… {:.0}%{left}", f * 100.0),
            Tokens::ui(STATUS_TEXT),
            t.text,
        );
        self.auto.add("status.job.progress", bar, &format!("{:.0}%{left}", f * 100.0));
        // the waveforms are made in the background and cannot be called off: they come back the next time they are asked for
        if job.label == crate::panels::timeline::WAVEFORM_JOB {
            return;
        }
        let resp = ui.interact(cancel, egui::Id::unique(("job-cancel", job.id)), egui::Sense::click());
        let c = if resp.hovered() { t.hot_text } else { t.text_dim };
        let k = 4.5;
        p.line_segment([cancel.center() - egui::vec2(k, k), cancel.center() + egui::vec2(k, k)], egui::Stroke::new(1.6, c));
        p.line_segment([cancel.center() + egui::vec2(-k, k), cancel.center() + egui::vec2(k, -k)], egui::Stroke::new(1.6, c));
        self.auto.add("status.job.cancel", cancel, &format!("Cancel {}", job.label));
        if resp.on_hover_text(tl!("Cancel")).clicked() {
            job.progress.cancel.store(true, Ordering::Relaxed);
            self.watched_render = None;
        }
    }

    /// Contextual hint for the status bar (Premiere shows tool/gesture hints here).
    fn hint_text(&self) -> String {
        let mac = cfg!(target_os = "macos");
        match self.ui.tool {
            state::Tool::Selection if mac => {
                tl!("Click to select, or click in empty space and drag to marquee select. Use Shift, Opt, and Cmd for other options.")
            }
            state::Tool::Selection => tl!("Click to select, or click in empty space and drag to marquee select. Use Shift, Alt, and Ctrl for other options."),
            state::Tool::TrackSelectForward => tl!("Click to select all clips to the right in all tracks. Shift-click for a single track."),
            state::Tool::TrackSelectBackward => tl!("Click to select all clips to the left in all tracks. Shift-click for a single track."),
            state::Tool::Ripple => tl!("Drag an edit point to ripple trim; later clips move to keep the gap closed."),
            state::Tool::Rolling => tl!("Drag an edit point to roll it: the out of one clip and the in of the next move together."),
            state::Tool::RateStretch => tl!("Drag an edge to change the clip's speed so it fills the new duration."),
            state::Tool::Remix => tl!("Drag the edge of a music clip to remix it to the new duration at musically matching beats."),
            state::Tool::Razor => tl!("Click to split a clip. Shift-click to split all tracks."),
            state::Tool::Slip => tl!("Drag a clip to slip its source in/out without moving it."),
            state::Tool::Slide => tl!("Drag a clip to slide it between its neighbours."),
            state::Tool::Hand => tl!("Drag to scroll the timeline."),
            state::Tool::Zoom if mac => tl!("Click to zoom in; Opt-click to zoom out."),
            state::Tool::Zoom => tl!("Click to zoom in; Alt-click to zoom out."),
            _ => "",
        }
        .to_string()
    }
}

/// How long a toast stays on screen, in seconds.
const TOAST_SECS: f64 = 2.5;

impl FilmcraftApp {
    /// The notice engine events leave at the bottom of the window ("Project saved: …"): a small pill above the status bar that goes after
    /// a couple of seconds. Automation id: `app.toast`.
    pub(super) fn toast_overlay(&mut self, ctx: &egui::Context) {
        let Some((msg, since)) = self.toast.clone() else { return };
        let age = self.now() - since;
        if !(0.0..TOAST_SECS).contains(&age) {
            self.toast = None;
            return;
        }
        let t = self.tokens;
        let area = egui::Area::new(egui::Id::unique("app-toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -(STATUS_BAR_H + 16.0)))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(t.panel_bg)
                    .stroke(egui::Stroke::new(1.0, t.separator))
                    .corner_radius(14.0)
                    .inner_margin(egui::Margin::symmetric(18, 9))
                    .show(ui, |ui| ui.label(egui::RichText::new(msg.as_str()).color(t.text).size(13.5)));
            });
        self.auto.add("app.toast", area.response.rect, &msg);
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// The "FilmCraft hit an error" window after a caught UI panic. Automation ids:
    /// `error.dismiss`, `error.save`.
    pub(super) fn error_window(&mut self, ctx: &egui::Context) {
        let Some(msg) = self.ui_error.clone() else { return };
        let mut close = false;
        egui::Window::new(tl!("REK Video Clipper hit an error"))
            .id(egui::Id::unique("FilmCraft hit an error"))
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(crate::widgets::dialog_center(ctx))
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(tl!("Something went wrong while drawing the window. Your project is still open; save it to be safe."));
                ui.add_space(6.0);
                ui.label(egui::RichText::new(&msg).monospace().small());
                if let Some(p) = crash::log_path() {
                    ui.label(egui::RichText::new(tlf!("Details: {path}", path = p.display())).small());
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let s = ui.button(tl!("Save Project"));
                    self.auto.add("error.save", s.rect, "Save Project");
                    if s.clicked() {
                        let _ = crate::menus::invoke(self, ctx, "file.save", serde_json::json!({}));
                    }
                    let d = ui.button(tl!("Continue"));
                    self.auto.add("error.dismiss", d.rect, "Continue");
                    close |= d.clicked();
                });
            });
        if close {
            self.ui_error = None;
        }
    }
}

/// Height of the status bar at the bottom of the window (hints, messages, the running job).
pub const STATUS_BAR_H: f32 = 24.0;
/// Text size of the status bar.
const STATUS_TEXT: f32 = 12.5;
/// Width the status bar keeps for the running job on its right (text, progress bar, cancel button).
const STATUS_JOB_W: f32 = 460.0;

/// What the status bar says a background job is doing: renders by their own label, media jobs
/// (proxies, scene detection, project manager) by theirs, anything else is an export.
/// The job the status bar shows: a document being imported (the waveforms of its media start meanwhile and would hide
/// it), else the newest running job.
fn shown_job(jobs: &[filmcraft_engine::Job]) -> Option<filmcraft_engine::Job> {
    use std::sync::atomic::Ordering;
    let running = || jobs.iter().rev().filter(|j| !j.progress.finished.load(Ordering::Relaxed));
    running().find(|j| j.label.starts_with("Importing ")).or_else(|| running().next()).cloned()
}

/// What the status line says when a document imported in the background is in (or why it is not).
fn document_import_status(path: &str, r: &filmcraft_engine::Result<serde_json::Value>) -> String {
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
    match r {
        Err(e) => e.to_string(),
        Ok(v) => {
            let count = |k: &str| v[k].as_array().map_or(0, Vec::len);
            let linked = v["linkedMedia"].as_u64().unwrap_or(0);
            match count("offlineMedia") {
                0 => tlf!("Imported {name}: {s} sequence(s), {m} media file(s) linked", name = name, s = count("sequences"), m = linked),
                missing => tlf!(
                    "Imported {name}: {s} sequence(s), {m} media file(s) linked, {x} not found",
                    name = name,
                    s = count("sequences"),
                    m = linked,
                    x = missing
                ),
            }
        }
    }
}

fn status_verb(label: &str) -> String {
    const OWN: [&str; 7] =
        ["Rendering", "Create Proxies", "Scrub proxy", "Scene Edit Detection", "Project Manager", "Transcribing", crate::panels::timeline::WAVEFORM_JOB];
    // the file name does not fit beside the bar (the status line names it when it is in)
    if label.starts_with("Importing ") {
        return tl!("Importing").to_string();
    }
    if OWN.iter().any(|p| label.starts_with(p)) { crate::i18n::t(label).to_string() } else { tl!("Exporting").to_string() }
}

#[cfg(test)]
mod status_bar_tests {
    use super::*;

    /// A proxy or scene-detection job is named by what it does; only the rest are exports.
    #[test]
    fn the_status_bar_names_media_jobs_instead_of_calling_them_exports() {
        assert_eq!(status_verb("Create Proxies (3 clips)"), "Create Proxies (3 clips)");
        assert_eq!(status_verb("Scene Edit Detection (1 clip)"), "Scene Edit Detection (1 clip)");
        assert_eq!(status_verb("Rendering 2 preview segments"), "Rendering 2 preview segments");
        assert_eq!(status_verb("Transcribing (2 clips)"), "Transcribing (2 clips)");
        assert_eq!(status_verb(crate::panels::timeline::WAVEFORM_JOB), "Building waveform cache");
        assert_eq!(status_verb("Importing Survivors 1-4 (Premiere 2022).prproj"), "Importing");
        assert_eq!(status_verb("Main Edit.mp4"), "Exporting");
    }

    /// An import stays on the status bar while the waveforms of the media it brought in are made.
    #[test]
    fn the_status_bar_shows_a_running_import_over_newer_jobs() {
        let job = |id, label: &str| filmcraft_engine::Job { id, label: label.into(), progress: Default::default(), result: Default::default() };
        let jobs = vec![job(1, "Importing Cut.prproj"), job(2, crate::panels::timeline::WAVEFORM_JOB)];
        assert_eq!(shown_job(&jobs).map(|j| j.id), Some(1));
        jobs[0].progress.finished.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(shown_job(&jobs).map(|j| j.id), Some(2), "once it is in, the newest running job");
    }

    /// Roomy enough to read at a glance (it was 20 points with 11-point text).
    #[test]
    fn the_status_bar_is_taller_than_the_old_thin_line() {
        const { assert!(STATUS_BAR_H >= 24.0 && STATUS_TEXT >= 12.5) };
    }
}
