//! The header bar (Premiere 26 layout, 38 pt): Home and Import / Edit / Export on the left, the
//! document title centred, the workspace name and quick actions on the right. On macOS the menus
//! live in the native menu bar (set up by the app); elsewhere a compact in-window menu bar follows
//! the mode tabs.

use egui::{Color32, Rect, Sense, Stroke, pos2, vec2};

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::state::Mode;
use crate::theme::Tokens;

/// Height of the row of menus above the header (none where the menus are in the system menu bar
/// or in the header beside the window buttons).
pub const MENU_H: f32 = 26.0;

/// Height of the header bar (the row of Import / Edit / Export).
pub const HEIGHT: f32 = 38.0;

pub fn menu_row_height(app: &FilmcraftApp) -> f32 {
    if app.integrated_titlebar { 0.0 } else { MENU_H }
}

/// The row under the title bar: the menus on the left, the graphics cards' meter (and their choice,
/// where there is more than one) on the right.
pub fn show_menu_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, 0.0, t.header_bg);
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, t.panel_line));
    if app.ui.show_menu_bar {
        let menu_rect = Rect::from_min_max(pos2(rect.min.x + 10.0, rect.min.y + 2.0), pos2(rect.max.x - 10.0, rect.max.y - 2.0));
        let mut mu = ui.new_child(egui::UiBuilder::new().max_rect(menu_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        mu.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        mu.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        mu.style_mut().visuals.override_text_color = Some(t.text_dim);
        crate::menus::menu_bar(app, &mut mu);
    }
    crate::gpu_bar::show(app, ui, rect);
}

/// The version people see: major.minor ("1.1"); Cargo's third number is not shown.
pub fn short_version() -> String {
    env!("CARGO_PKG_VERSION").split('.').take(2).collect::<Vec<_>>().join(".")
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let p = ui.painter().clone();
    p.rect_filled(rect, 0.0, t.header_bg);
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, t.panel_line));
    let drag = ui.interact(rect, egui::Id::unique("header-drag"), Sense::click_and_drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    }
    let mut x = rect.min.x + if app.integrated_titlebar { 104.0 } else { 14.0 };
    // Home
    let home = Rect::from_center_size(pos2(x + 12.0, rect.center().y), vec2(30.0, 30.0));
    let hresp = ui.interact(home, egui::Id::unique("hdr-home"), Sense::click()).on_hover_text(tl!("Home"));
    app.auto.add("header.home", home, "Home");
    if hresp.hovered() {
        p.rect_filled(home, 4.0, t.hover);
    }
    // the REK Video Clipper graphic is the Home button
    crate::panels::rek::paint_logo(&p, ui.ctx(), home.shrink(1.0), false);
    if hresp.clicked() {
        app.ui.mode = Mode::Import;
    }
    x = home.max.x + 16.0;
    // The version, two numbers (1.1, 1.2 ... 1.99, 2.0), between the logo and the mode buttons
    {
        let label = format!("V{}", short_version());
        let galley = p.layout_no_wrap(label.clone(), Tokens::ui(11.0), t.text_dim);
        let vr = Rect::from_min_size(pos2(x - 8.0, rect.center().y - 10.0), vec2(galley.size().x + 8.0, 20.0));
        let vresp = ui.interact(vr, egui::Id::unique("hdr-version"), Sense::hover()).on_hover_text(tl!("REK Video Clipper version"));
        app.auto.add("header.version", vr, &label);
        p.galley_with_override_text_color(pos2(x - 4.0, rect.center().y - galley.size().y / 2.0), galley, if vresp.hovered() { t.text } else { t.text_dim });
        x = vr.max.x + 26.0;
    }
    // Mode tabs (14 pt; active = primary text with a 2 pt underline under the label)
    let locked = app.project_required();
    for (m, label, shown) in [(Mode::Import, "Import", tl!("Import")), (Mode::Edit, "Edit", tl!("Edit")), (Mode::Export, "Export", tl!("Export"))] {
        // with no project open only Import is there: Edit and Export wait for a project
        let off = locked && m != Mode::Import;
        let active = app.ui.mode == m;
        let galley = p.layout_no_wrap(shown.to_string(), Tokens::ui(14.0), if active { t.tab_text_active } else { t.tab_text });
        let r = Rect::from_min_size(pos2(x - 6.0, rect.min.y + 6.0), vec2(galley.size().x + 12.0, rect.height() - 12.0));
        let resp = ui.interact(r, egui::Id::unique(("mode", label)), if off { Sense::hover() } else { Sense::click() });
        let resp = if off { resp.on_hover_text(tl!("Create or open a project first")) } else { resp };
        app.auto.add(&format!("header.mode.{}", label.to_ascii_lowercase()), r, label);
        let gw = galley.size().x;
        // REK pill: the open mode is teal, the others indigo, dark text on both
        let pill = Rect::from_min_size(pos2(x - 12.0, rect.center().y - 12.0), vec2(gw + 24.0, 24.0));
        let fill = if off {
            t.btn_fill.gamma_multiply(0.35)
        } else if active {
            if resp.hovered() { t.go_fill_hover } else { t.go_fill }
        } else if resp.hovered() {
            t.btn_fill_hover
        } else {
            t.btn_fill
        };
        p.rect_filled(pill, 12.0, fill);
        p.galley_with_override_text_color(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            if off { t.btn_text.gamma_multiply(0.45) } else { t.btn_text },
        );
        if resp.clicked() && !off {
            app.ui.mode = m;
        }
        x += gw + 32.0;
    }
    // Auto Proxy: a toggle pill next to Export. On, every video file in the project gets a proxy in a
    // Proxies folder beside it (files imported later too); the running job shows in the tooltip.
    {
        let on = app.session.prefs.media.auto_proxy;
        let busy = !app.session.media_jobs.is_empty();
        let label = tl!("Auto Proxy");
        let galley = p.layout_no_wrap(label.to_string(), Tokens::ui(13.0), t.btn_text);
        let pill = Rect::from_min_size(pos2(x - 12.0, rect.center().y - 12.0), vec2(galley.size().x + 24.0, 24.0));
        let resp = ui.interact(pill, egui::Id::unique("hdr-auto-proxy"), if locked { Sense::hover() } else { Sense::click() });
        app.auto.add("header.autoProxy", pill, "Auto Proxy");
        let fill = if locked {
            t.btn_fill.gamma_multiply(0.35)
        } else if on {
            if resp.hovered() { t.go_fill_hover } else { t.go_fill }
        } else if resp.hovered() {
            t.btn_fill_hover
        } else {
            t.btn_fill
        };
        p.rect_filled(pill, 12.0, fill);
        p.galley_with_override_text_color(
            pos2(pill.min.x + 12.0, rect.center().y - galley.size().y / 2.0),
            galley,
            if locked { t.btn_text.gamma_multiply(0.45) } else { t.btn_text },
        );
        if on && busy {
            // a dot while proxies are being made
            p.circle_filled(pos2(pill.max.x - 6.0, pill.min.y + 6.0), 3.0, t.btn_text);
        }
        let tip = if on {
            if busy {
                tl!("Auto Proxy is on: making proxies in the background. Click to turn off.")
            } else {
                tl!("Auto Proxy is on: every video file has a proxy. Click to turn off.")
            }
        } else {
            tl!("Auto Proxy: make a proxy of every video file in the project, now and on import")
        };
        let resp = resp.on_hover_text(tip);
        if resp.clicked()
            && !locked
            && let Err(e) = app.session.execute("media.autoProxy", serde_json::json!({}))
        {
            app.ui.status = e.to_string();
        }
        if on && busy {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        x = pill.max.x + 20.0;
    }
    let mut left_end = x;
    // In-window menus when there is no native menu bar (and none in the row above: see show_menu_row).
    if app.ui.show_menu_bar && app.integrated_titlebar {
        let menu_rect = Rect::from_min_max(pos2(x + 6.0, rect.min.y + 7.0), pos2(x + 520.0, rect.max.y - 7.0));
        let mut mu = ui.new_child(egui::UiBuilder::new().max_rect(menu_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        mu.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        mu.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        mu.style_mut().visuals.override_text_color = Some(t.text_dim);
        crate::menus::menu_bar(app, &mut mu);
        left_end = mu.min_rect().max.x;
    }
    // Document title, centred
    let title = if app.session.is_dirty() { tlf!("{name} - Edited", name = app.session.project.name) } else { app.session.project.name.clone() };
    // Right cluster: icons at ~38 pt pitch, then workspace name in caps.
    let mut rx = rect.max.x - 14.0;
    let mut btn = |ui: &mut egui::Ui, icon: Icon, id: &str, tip: &str, app: &mut FilmcraftApp| -> egui::Response {
        let r = Rect::from_center_size(pos2(rx - 14.0, rect.center().y), vec2(28.0, 28.0));
        rx -= 38.0;
        let resp = ui.interact(r, egui::Id::unique(("hdr", id)), Sense::click()).on_hover_text(tip);
        app.auto.add(&format!("header.{id}"), r, tip);
        if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, t.hover);
        }
        icons::paint(ui.painter(), r.shrink(6.0), icon, if resp.hovered() { t.text } else { t.text_dim });
        resp
    };
    if btn(ui, Icon::Fullscreen, "fullscreen", tl!("Full screen"), app).clicked() {
        let fs = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
    }
    if btn(ui, Icon::Speaker, "volume", tl!("Volume"), app).clicked() {
        app.ui.status = tl!("Master volume: use the Audio Track Mixer").into();
    }
    if btn(ui, Icon::Search, "search", tl!("Search"), app).clicked() {
        app.show_panel(crate::dock::PanelKind::Effects);
    }
    if btn(ui, Icon::Bell, "notifications", tl!("Progress"), app).clicked() {
        app.ui.mode = Mode::Export;
    }
    // Quick Export: a popup with File Name & Location, a preset list and Export (Premiere 26)
    let qx = rect.max.x - 14.0 - 4.0 * 38.0; // the fifth button from the right
    if btn(ui, Icon::Export, "quickExport", tl!("Quick Export"), app).clicked() {
        app.ui.export.quick_open = !app.ui.export.quick_open;
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("quick-export-toggled"), true));
    }
    crate::panels::export_mode::quick_export(app, ui.ctx(), pos2(qx - 340.0, rect.max.y + 4.0));
    // Appearance Mode: click for the next one (Auto, Light, Dark); the icon shows the current one.
    let (icon, mode) = match app.session.prefs.appearance.appearance_mode.as_str() {
        "auto" => (Icon::Monitor, tl!("Sync with system")),
        "light" => (Icon::Sun, tl!("Light")),
        _ => (Icon::Moon, tl!("Dark")),
    };
    let tip = format!("{}: {mode}", tl!("Appearance Mode"));
    let appearance = btn(ui, icon, "appearance", &tip, app);
    appearance.context_menu(|ui| crate::panels::settings::appearance_context_menu(app, ui));
    if appearance.clicked() {
        crate::panels::settings::cycle_appearance(app, ui.ctx());
    }
    let ws_resp = btn(ui, Icon::Workspaces, "workspaces", tl!("Workspaces"), app);
    // workspace name (caps)
    let ws = crate::i18n::t(&app.ui.workspace).to_uppercase();
    let wg = p.layout_no_wrap(ws.clone(), Tokens::ui(11.0), t.text_dim);
    let wr = Rect::from_min_size(pos2(rx - wg.size().x + 10.0, rect.center().y - 10.0), vec2(wg.size().x + 8.0, 20.0));
    let wresp = ui.interact(wr, egui::Id::unique("hdr-ws-name"), Sense::click());
    app.auto.add("header.workspaceName", wr, &ws);
    p.galley_with_override_text_color(pos2(wr.min.x + 4.0, rect.center().y - wg.size().y / 2.0), wg, if wresp.hovered() { t.text } else { t.text_dim });
    // Document title, centred between the menus and the workspace name (REK: no community button).
    {
        // Localized menus and user titles can be wider than English. Use the actual gap.
        let left = left_end + 12.0;
        let right = wr.min.x - 12.0;
        if right > left + 40.0 {
            let mut job = egui::text::LayoutJob::simple_singleline(title, Tokens::ui(14.0), t.tab_text_active);
            job.wrap.max_width = right - left;
            job.wrap.max_rows = 1;
            let galley = p.layout_job(job);
            let half = galley.size().x / 2.0;
            let center = if rect.center().x - half >= left && rect.center().x + half <= right { rect.center().x } else { (left + right) / 2.0 };
            p.with_clip_rect(Rect::from_min_max(pos2(left, rect.min.y), pos2(right, rect.max.y))).galley(
                pos2(center - half, rect.center().y - galley.size().y / 2.0),
                galley,
                t.tab_text_active,
            );
        }
    }
    let popup_id = egui::Id::unique("workspaces-popup");
    if ws_resp.clicked() || wresp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(popup_id, true));
    }
    let open = ui.ctx().data(|d| d.get_temp::<bool>(popup_id).unwrap_or(false));
    if open {
        let anchor = pos2(wr.min.x, rect.max.y + 4.0);
        let area = egui::Area::new(popup_id.with("area")).order(egui::Order::Foreground).fixed_pos(anchor).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(220.0);
                for w in crate::dock::names(&app.workspaces) {
                    let sel = app.ui.workspace == w;
                    if ui.selectable_label(sel, crate::i18n::t(&w)).clicked() {
                        app.set_workspace(&w);
                        ui.ctx().data_mut(|d| d.insert_temp(popup_id, false));
                    }
                }
                ui.separator();
                if ui.button(tl!("Reset to Saved Layout")).clicked() {
                    let n = app.ui.workspace.clone();
                    app.set_workspace(&n);
                    ui.ctx().data_mut(|d| d.insert_temp(popup_id, false));
                }
            });
        });
        if area.response.clicked_elsewhere() && !(ws_resp.clicked() || wresp.clicked()) {
            ui.ctx().data_mut(|d| d.insert_temp(popup_id, false));
        }
    }
}
