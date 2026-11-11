use super::*;

// ---------------------------------------------------------------------------------------------
// left: destinations + queue
// ---------------------------------------------------------------------------------------------

pub(super) fn queue_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut reg = Reg::default();
    let p = ui.painter();
    p.text(rect.min + vec2(14.0, 20.0), Align2::LEFT_CENTER, tl!("Destinations"), Tokens::semibold(13.0), t.text);
    let mf = Rect::from_min_size(rect.min + vec2(8.0, 38.0), vec2(rect.width() - 16.0, 26.0));
    p.rect_filled(mf, 4.0, t.row_selected);
    p.text(pos2(mf.min.x + 10.0, mf.center().y), Align2::LEFT_CENTER, tl!("Media File"), Tokens::ui(12.5), t.text);
    reg.add("export.destination.mediaFile", mf, "Media File");
    let qtop = mf.max.y + 18.0;
    let n = app.session.export_queue.items.len();
    p.text(pos2(rect.min.x + 14.0, qtop), Align2::LEFT_CENTER, tlf!("Queue ({n})", n), Tokens::semibold(13.0), t.text);
    let body = Rect::from_min_max(pos2(rect.min.x + 8.0, qtop + 14.0), pos2(rect.max.x - 8.0, rect.max.y - 40.0));
    let items: Vec<Value> = app.session.execute("export.queue.list", json!({})).ok().and_then(|v| v["items"].as_array().cloned()).unwrap_or_default();
    let now = app.now();
    let encoding: std::collections::HashMap<u64, String> = items
        .iter()
        .filter(|it| it["status"] == "encoding")
        .map(|it| {
            let id = it["id"].as_u64().unwrap_or(0);
            let text = app.steady_texts.get(&format!("queue.{id}"), now, || {
                tlf!("Encoding {n}%", n = format!("{:.0}", it["progress"].as_f64().unwrap_or(0.0) * 100.0)) + &crate::panels::eta_suffix(it)
            });
            (id, text)
        })
        .collect();
    let mut action: Option<(&'static str, Value)> = None;
    let lite = lite_jobs(app, ui.ctx());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("export-queue"));
    egui::ScrollArea::vertical().id_salt("export-queue-scroll").auto_shrink([false, false]).show(&mut child, |ui| {
        if items.is_empty() {
            ui.label(egui::RichText::new(tl!("Send exports here with Send to Queue, then start the queue.")).color(t.text_dim).size(11.5));
        }
        for (i, it) in items.iter().enumerate() {
            let id = it["id"].as_u64().unwrap_or(0);
            let status = it["status"].as_str().unwrap_or("");
            let frame = egui::Frame::NONE.fill(if i % 2 == 0 { t.row_alt } else { Color32::TRANSPARENT }).inner_margin(egui::Margin::same(6));
            let r = frame
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let file = std::path::Path::new(it["path"].as_str().unwrap_or("")).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                    ui.label(egui::RichText::new(format!("{} → {file}", it["sequenceName"].as_str().unwrap_or(""))).size(12.0).color(t.text));
                    let preset = it["preset"].as_str().filter(|s| !s.is_empty()).unwrap_or(CUSTOM);
                    let (label, col) = match status {
                        "ready" => (tl!("Ready").to_string(), t.text_dim),
                        "encoding" => (encoding.get(&id).cloned().unwrap_or_default(), t.accent),
                        "done" => (tl!("Done").to_string(), t.render_green),
                        "failed" => (tlf!("Failed: {e}", e = it["error"].as_str().unwrap_or("")), t.danger),
                        _ => (tl!("Cancelled").to_string(), t.text_faint),
                    };
                    if status == "encoding" {
                        // the progress and the time left on a line of their own: the column is narrow, and a wrapped "· 15 s left" reads badly
                        ui.label(egui::RichText::new(crate::i18n::t(preset)).size(11.0).color(t.text_dim));
                        // once a second, with digits of one width, so the time left doesn't shuffle the line
                        crate::widgets::tabular_label(ui, &label, &Tokens::ui(11.0), col);
                    } else {
                        ui.label(egui::RichText::new(format!("{} · {label}", crate::i18n::t(preset))).size(11.0).color(col));
                    }
                    if status == "encoding" {
                        ui.add(egui::ProgressBar::new(it["progress"].as_f64().unwrap_or(0.0) as f32).desired_height(6.0));
                    }
                    ui.horizontal(|ui| {
                        let mut b = |ui: &mut egui::Ui, key: &'static str, text: &str, enabled: bool, cmd: &'static str, params: Value| {
                            let r = ui.add_enabled(enabled, egui::Button::new(egui::RichText::new(text).size(11.0)).small());
                            reg.add(format!("export.queue.item.{id}.{key}"), r.rect, text);
                            if r.clicked() {
                                action = Some((cmd, params));
                            }
                        };
                        b(ui, "up", "Up", i > 0 && status != "encoding", "export.queue.move", json!({"id": id, "by": -1}));
                        b(ui, "down", "Down", i + 1 < items.len(), "export.queue.move", json!({"id": id, "by": 1}));
                        if matches!(status, "ready" | "encoding") {
                            b(ui, "cancel", "Cancel", true, "export.queue.cancel", json!({"id": id}));
                        } else {
                            b(ui, "retry", "Retry", true, "export.queue.retry", json!({"id": id, "start": true}));
                        }
                        b(ui, "remove", "Remove", status != "encoding", "export.queue.remove", json!({"id": id}));
                    });
                })
                .response;
            reg.add(format!("export.queue.item.{id}"), r.rect, status);
        }
        if !lite.is_empty() {
            ui.add_space(10.0);
            ui.label(egui::RichText::new(tlf!("Media Converter Lite ({n})", n = lite.len())).strong().size(12.5).color(t.text));
            for (i, j) in lite.iter().enumerate() {
                let state = j["state"].as_str().unwrap_or("");
                let st = &j["status"];
                let frame = egui::Frame::NONE.fill(if i % 2 == 0 { t.row_alt } else { Color32::TRANSPARENT }).inner_margin(egui::Margin::same(6));
                let r = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new(j["label"].as_str().unwrap_or("")).size(12.0).color(t.text));
                        let error = st["error"].as_str().or_else(|| st["outputs"][0]["error"].as_str()).unwrap_or("");
                        let (text, col) = match state {
                            "sent" => (tl!("Sent. Open Media Converter Lite.").to_string(), t.text_dim),
                            "waiting" => (tl!("Taken by Lite, waiting for it to report").to_string(), t.text_dim),
                            "queued" => (tl!("Queued in Lite. Press Start there.").to_string(), t.text_dim),
                            "running" => (tlf!("Encoding {n}%", n = format!("{:.0}", st["progress"].as_f64().unwrap_or(0.0) * 100.0)), t.accent),
                            "done" => (tl!("Done").to_string(), t.render_green),
                            "failed" => (tlf!("Failed: {e}", e = error), t.danger),
                            "rejected" => (tlf!("Rejected: {e}", e = error), t.danger),
                            _ => (tl!("Cancelled").to_string(), t.text_faint),
                        };
                        ui.label(egui::RichText::new(text).size(11.0).color(col));
                        if state == "running" {
                            ui.add(egui::ProgressBar::new(st["progress"].as_f64().unwrap_or(0.0) as f32).desired_height(6.0));
                        }
                        if state == "done"
                            && let Some(file) = st["outputs"][0]["path"].as_str().and_then(|p| std::path::Path::new(p).file_name())
                        {
                            ui.label(egui::RichText::new(file.to_string_lossy()).size(11.0).color(t.text_dim));
                        }
                    })
                    .response;
                reg.add(format!("export.lite.job.{i}"), r.rect, state);
            }
        }
    });
    // footer
    let running = app.session.export_queue.running;
    let has_ready = items.iter().any(|i| i["status"] == "ready");
    let foot = Rect::from_min_max(pos2(rect.min.x + 8.0, rect.max.y - 34.0), pos2(rect.max.x - 8.0, rect.max.y - 6.0));
    let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let r = f.add_enabled(!running && has_ready, egui::Button::new(tl!("Start Queue")));
    reg.add("export.queue.start", r.rect, "Start Queue");
    if r.clicked() {
        action = Some(("export.queue.start", json!({})));
    }
    let r = f.add_enabled(running, egui::Button::new(tl!("Stop")));
    reg.add("export.queue.stop", r.rect, "Stop");
    if r.clicked() {
        action = Some(("export.queue.stop", json!({})));
    }
    let r =
        f.add_enabled(items.iter().any(|i| matches!(i["status"].as_str(), Some("done" | "failed" | "cancelled"))), egui::Button::new(tl!("Clear Finished")));
    reg.add("export.queue.clear", r.rect, "Clear Finished");
    if r.clicked() {
        action = Some(("export.queue.clear", json!({})));
    }
    reg.flush(app);
    if let Some((cmd, p)) = action
        && let Err(e) = app.session.execute(cmd, p)
    {
        app.ui.status = e.to_string();
    }
}

/// The jobs sent to Media Converter Lite in this session with what it last reported for each, read from its status files at
/// most once a second (a few small files); the panel keeps repainting while any of them is still open.
fn lite_jobs(app: &mut FilmcraftApp, ctx: &egui::Context) -> Vec<Value> {
    if app.session.lite_sent.is_empty() {
        return Vec::new();
    }
    let id = egui::Id::unique("export-lite-jobs");
    let now = ctx.input(|i| i.time);
    let cached: Option<(f64, usize, Vec<Value>)> = ctx.data(|d| d.get_temp(id));
    if let Some((at, n, jobs)) = cached
        && now - at < 1.0
        && n == app.session.lite_sent.len()
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        return jobs;
    }
    let jobs: Vec<Value> = app.session.execute("export.lite.status", json!({})).ok().and_then(|v| v["jobs"].as_array().cloned()).unwrap_or_default();
    ctx.data_mut(|d| d.insert_temp(id, (now, app.session.lite_sent.len(), jobs.clone())));
    if filmcraft_engine::lite_handoff::any_open(&app.session) {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    jobs
}
