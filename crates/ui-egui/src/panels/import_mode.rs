//! Import mode (header "Import", also Home): large browser cards for importing media and demo footage,
//! and the recent projects.

use egui::{Align2, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::theme::Tokens;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, t.radius, t.panel_bg);
    ui.painter().text(rect.min + vec2(24.0, 30.0), Align2::LEFT_CENTER, tl!("Import"), Tokens::semibold(22.0), t.text);
    ui.painter().text(
        rect.min + vec2(24.0, 58.0),
        Align2::LEFT_CENTER,
        tl!("Add media to your project. Drop files or folders anywhere in the window, or choose a source below."),
        Tokens::ui(13.0),
        t.text_dim,
    );
    let ctx = ui.ctx().clone();
    // the REK Video Clipper graphic, top right when the window is wide enough to leave the cards alone
    if rect.width() > 1300.0 {
        let logo = Rect::from_min_size(pos2(rect.max.x - 150.0, rect.min.y + 12.0), vec2(120.0, 120.0));
        crate::panels::rek::paint_logo(ui.painter(), &ctx, logo, true);
    }
    // REK Video Clipper: a project is a self-contained folder; YouTube videos download into it.
    let cards = [
        (tl!("New REK project…"), "rek.newProject.dialog", tl!("Self-contained project folder"), crate::icons::Icon::NewItem, false),
        (tl!("Download from YouTube"), "rek.youtube.dialog", tl!("Original MP4 plus captions"), crate::icons::Icon::Import, false),
        (tl!("Browse files…"), "file.import", tl!("Movies, audio and stills from disk"), crate::icons::Icon::Folder, true),
        (tl!("Open project…"), "file.open", tl!("Open a .fcproj project from any drive"), crate::icons::Icon::Sequence, false),
    ];
    let cw = 260.0;
    for (i, (title, cmd, sub, icon, to_edit)) in cards.iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(24.0 + i as f32 * (cw + 16.0), 90.0), vec2(cw, 150.0));
        // adding media needs a project to put it in: with none open only New and Open are live
        let needs_project = matches!(*cmd, "file.import" | "rek.youtube.dialog") && app.project_required();
        let resp = ui.interact(r, egui::Id::unique(("imp", *cmd)), if needs_project { Sense::hover() } else { Sense::click() });
        let resp = if needs_project { resp.on_hover_text(tl!("Create or open a project first")) } else { resp };
        app.auto.add(&format!("import.{cmd}"), r, title);
        let pill_bg = if resp.hovered() && !needs_project { t.hover } else { t.tl_header_bg };
        crate::theme::paint_chamfered(ui.painter(), r, t.chamfer, pill_bg, egui::Stroke::new(1.0, if resp.hovered() { t.go_fill } else { t.panel_line }));
        ui.painter().text(r.min + vec2(16.0, 110.0), Align2::LEFT_CENTER, *title, Tokens::semibold(14.0), t.text);
        ui.painter().text(r.min + vec2(16.0, 132.0), Align2::LEFT_CENTER, *sub, Tokens::ui(11.5), t.text_dim);
        crate::icons::paint(ui.painter(), Rect::from_min_size(r.min + vec2(16.0, 18.0), vec2(56.0, 56.0)), *icon, if i < 2 { t.go_fill } else { t.btn_fill });
        if needs_project {
            // dimmed: the card is there but not usable yet
            ui.painter().rect_filled(r, 0.0, t.panel_bg.gamma_multiply(0.55));
        }
        if resp.clicked() && !needs_project {
            let _ = crate::menus::invoke(app, &ctx, cmd, json!({}));
            if *to_edit {
                app.ui.mode = crate::state::Mode::Edit;
            }
        }
    }
    recent(app, ui, rect, 90.0 + 150.0 + 36.0);
}

/// Recent projects listed on Home, as in File ▸ Open Recent.
const RECENT_ROWS: usize = 6;
const RECENT_ROW_H: f32 = 28.0;

/// Home's Recent list at `y`: the recent projects (newest first, file name with its folder beside
/// it), a click opens one. Returns where the next section starts.
fn recent(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, y: f32) -> f32 {
    let paths: Vec<String> = app.session.prefs.general.recent_projects.iter().take(RECENT_ROWS).cloned().collect();
    if paths.is_empty() {
        return y;
    }
    let t = app.tokens;
    let title = ui.painter().text(rect.min + vec2(24.0, y), Align2::LEFT_CENTER, tl!("Recent"), Tokens::semibold(15.0), t.text);
    // Clear empties the list (as File ▸ Open Recent ▸ Clear Recent Files); the project files stay
    let clear = Rect::from_min_size(pos2(title.max.x + 14.0, title.center().y - 11.0), vec2(60.0, 22.0));
    let resp = ui.interact(clear, egui::Id::unique("imp-recent-clear"), Sense::click());
    ui.painter().rect_filled(clear, 11.0, if resp.hovered() { t.btn_fill_hover } else { t.btn_fill });
    ui.painter().text(clear.center(), Align2::CENTER_CENTER, tl!("Clear"), Tokens::ui(12.0), t.btn_text);
    app.auto.add("import.clearRecent", clear, "Clear the Recent list");
    if resp.on_hover_text(tl!("Clear this list. Your project files are not deleted.")).clicked() {
        let ctx = ui.ctx().clone();
        let _ = crate::menus::invoke(app, &ctx, "file.clearRecent", json!({}));
    }
    let mut open = None;
    for (i, path) in paths.iter().enumerate() {
        let row =
            Rect::from_min_size(rect.min + vec2(16.0, y + 16.0 + i as f32 * RECENT_ROW_H), vec2(560.0_f32.min(rect.width() - 32.0).max(0.0), RECENT_ROW_H));
        let name = crate::menus::recent_name(path);
        let resp = ui.interact(row, egui::Id::unique(("imp-recent", i)), Sense::click()).on_hover_text(path.as_str());
        app.auto.add(&format!("import.recent.{i}"), row, &name);
        if resp.hovered() {
            ui.painter().rect_filled(row, 4.0, t.hover);
        }
        let p = ui.painter().with_clip_rect(row);
        crate::icons::paint(&p, Rect::from_center_size(pos2(row.min.x + 16.0, row.center().y), vec2(14.0, 14.0)), crate::icons::Icon::Sequence, t.text_dim);
        let name_r = p.text(pos2(row.min.x + 32.0, row.center().y), Align2::LEFT_CENTER, &name, Tokens::ui(13.0), t.text);
        if let Some(folder) = std::path::Path::new(path).parent() {
            p.text(pos2(name_r.max.x + 12.0, row.center().y), Align2::LEFT_CENTER, folder.to_string_lossy(), Tokens::ui(11.5), t.text_dim);
        }
        if resp.clicked() {
            open = Some(path.clone());
        }
    }
    if let Some(path) = open {
        let ctx = ui.ctx().clone();
        // unsaved changes: Save / Don't Save / Cancel first, asked over the project they were made in;
        // Home switches to Edit once the chosen project opens, and stays after Cancel
        if crate::panels::clip_dialogs::ask_before_open(app, &path).is_some() {
            if let Some(info) = app.ui.clip_dialog.as_mut().and_then(|d| d.info.as_object_mut()) {
                info.insert("editAfterOpen".into(), json!(true));
            }
        } else if crate::menus::invoke(app, &ctx, "file.open", json!({"path": path})).is_ok() {
            app.ui.mode = crate::state::Mode::Edit;
        }
    }
    y + 16.0 + paths.len() as f32 * RECENT_ROW_H + 36.0
}
