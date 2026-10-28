//! The window shown while previews are rendered (Sequence ▸ Render Effects In to Out and the other
//! render commands): what is being made, how far along it is, and how long it has left. Rendering
//! full-resolution previews takes minutes, and a thin line in the status bar was too little to show
//! that anything was happening.

use std::sync::atomic::Ordering;

use egui::{Align2, Rect, vec2};

use crate::{FilmcraftApp, panels};

impl FilmcraftApp {
    /// Show the Rendering window for the running render job (Hide leaves the render going without
    /// the window), and say so when it is done. Runs every frame.
    pub(crate) fn render_dialog(&mut self, ctx: &egui::Context) {
        let running = self.session.jobs.iter().rev().find(|j| !j.progress.finished.load(Ordering::Relaxed) && j.label.starts_with("Rendering ")).cloned();
        let Some(job) = running else {
            // the one that was shown has finished
            if let Some(id) = self.render_shown.take()
                && let Some(done) = self.session.jobs.iter().find(|j| j.id == id)
            {
                let error = done.progress.error.lock().map(|e| e.clone()).unwrap_or(None);
                match error {
                    Some(e) if e == "cancelled" => self.session.toast(tl!("Rendering cancelled")),
                    Some(e) => self.ui.status = e,
                    None => self.session.toast(tl!("Rendering finished")),
                }
            }
            self.render_hidden = None;
            return;
        };
        self.render_shown = Some(job.id);
        if self.render_hidden == Some(job.id) {
            return;
        }
        let t = self.tokens;
        let fraction = job.progress.fraction().clamp(0.0, 1.0);
        let (done, total) = (job.progress.done.load(Ordering::Relaxed), job.progress.total.load(Ordering::Relaxed));
        let status = job.progress.status.lock().map(|s| s.clone()).unwrap_or_default();
        let left = job.progress.eta().map(panels::left_text).unwrap_or_default();
        let (mut cancel, mut hide) = (false, false);
        egui::Window::new(tl!("Rendering"))
            .id(egui::Id::unique("render-dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(crate::i18n::t(&job.label));
                if !status.is_empty() {
                    ui.label(egui::RichText::new(status).size(11.5).color(t.text_dim));
                }
                ui.add_space(6.0);
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, 5.0, t.separator);
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * fraction, bar.height())), 5.0, t.accent);
                self.auto.add("render.dialog.progress", bar, &format!("{:.0}%", fraction * 100.0));
                ui.label(
                    egui::RichText::new(format!("{:.0}%  ·  {}{left}", fraction * 100.0, tlf!("{done} of {total} frames", done, total)))
                        .size(11.5)
                        .color(t.text_dim),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let c = panels::rek::pill(ui, &t, tl!("Cancel"), panels::rek::Kind::Normal, true);
                    self.auto.add("render.dialog.cancel", c.rect, "Cancel");
                    cancel = c.clicked();
                    let h = panels::rek::pill(ui, &t, tl!("Hide"), panels::rek::Kind::Normal, true);
                    self.auto.add("render.dialog.hide", h.rect, "Hide");
                    hide = h.clicked();
                });
            });
        if cancel {
            job.progress.cancel.store(true, Ordering::Relaxed);
            self.watched_render = None;
        }
        if hide {
            self.render_hidden = Some(job.id);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
}
