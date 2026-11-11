//! Effects panel: searchable folder tree of presets, audio/video effects and transitions (from the
//! effect definitions). Drag onto a clip or edit point; double-click applies to the selection.
//!
//! Lumetri Presets: each preset row has a thumbnail (our Lumetri on the procedural preview
//! picture, `filmcraft_render::lumetri_presets`); double-click (or right-click ▸ Apply to Selected
//! Clips, `effects.presetMenu.apply`) applies it (`lumetri.applyPreset`), and dragging it onto a
//! Timeline clip applies it to that clip (rows and grid cells alike).
//! When the panel is wide (maximized), clicking a Lumetri Presets folder shows its presets as a
//! thumbnail grid to the right of the tree. Automation ids: `effects.lumetriPreset.<name>`,
//! `effects.presetGrid` (the grid area), `effects.presetGrid.<name>`.
//!
//! Saved Looks: a Lumetri Color effect saved with Save Preset (Lumetri Color panel or Effect
//! Controls) is also listed as the last Lumetri Presets folder, "Saved Looks", with a thumbnail
//! like the built-in looks (`effects.savedLook.<name>`; grid cells `effects.presetGrid.<name>`).
//! Double-click, drag onto a clip, or right-click ▸ Apply to Selected Clips applies it
//! (`presets.apply`); the right-click menu also renames, deletes and exports it.

use egui::{Align2, Color32, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let sr = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2(rect.width() - 16.0, 22.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sr));
    let mut q = app.ui.effects_search.clone();
    crate::widgets::search_field(&mut child, &mut q, tl!("Search effects"), sr.width(), &t);
    app.ui.effects_search = q.clone();
    let body = Rect::from_min_max(pos2(rect.min.x, sr.max.y + 6.0), rect.max);
    // wide panel: the tree on the left, the Color Grading Presets thumbnail grid on the right
    let grid_area = (body.width() > 640.0).then(|| Rect::from_min_max(pos2(body.min.x + 300.0, body.min.y), body.max));
    let body = match grid_area {
        Some(g) => Rect::from_min_max(body.min, pos2(g.min.x - 4.0, body.max.y)),
        None => body,
    };
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("fx-body"));
    bui.set_clip_rect(body);
    let filter = q.to_lowercase();
    let defs = filmcraft_project::effect_defs();
    // folder tree: top-level categories in Premiere's order
    let tops = filmcraft_project::vtransition::EFFECT_TOP_FOLDERS;
    let mut apply: Option<String> = None;
    let mut lumetri_apply: Option<String> = None;
    let mut preset_action: Option<(String, String)> = None;
    egui::ScrollArea::vertical().id_salt("fx-scroll").auto_shrink([false, false]).show(&mut bui, |ui| {
        for &top in tops {
            if top == "Presets" {
                if !crate::panels::presets::any_match(app, &filter) {
                    continue;
                }
                let was_open = !filter.is_empty() || app.ui.expanded_fx.iter().any(|k| k == top);
                let (open, resp) = folder_row_resp(app, ui, top, 0, &filter, None);
                if let Some(a) = crate::panels::presets::top_menu(app, &resp) {
                    preset_action = Some(a);
                }
                // opening the bin picks up files dropped into `<data dir>/Effect Presets` while the
                // program ran; unchanged files are skipped by the scan
                if open && !was_open {
                    match app.session.execute("presets.scan", serde_json::json!({})) {
                        Ok(v) => {
                            let imported = v["imported"].as_u64().unwrap_or(0);
                            let removed = v["removed"].as_u64().unwrap_or(0);
                            if imported > 0 || removed > 0 {
                                app.ui.status = tlf!("Preset library updated: {imported} loaded, {removed} removed", imported = imported, removed = removed);
                            } else if let Some(e) = v["errors"].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
                                app.ui.status = e.to_string();
                            }
                        }
                        Err(e) => app.ui.status = e.to_string(),
                    }
                }
                if open {
                    preset_action = crate::panels::presets::folder_rows(app, ui, &filter).or(preset_action.take());
                }
                continue;
            }
            if top == filmcraft_project::vtransition::COLOR_PRESETS_FOLDER_KEY {
                if let Some(name) = lumetri_rows(app, ui, &filter, &mut preset_action) {
                    lumetri_apply = Some(name);
                }
                continue;
            }
            let mut items: Vec<_> = defs.iter().filter(|d| d.category.first() == Some(&top)).filter(|d| crate::i18n::matches_query(d.name, &filter)).collect();
            // Premiere lists effect folders and effects alphabetically (obsolete ones last)
            if top == "Video Effects" || top == "Legacy" {
                items.sort_by_key(|d| (d.category.get(1) == Some(&"Obsolete"), d.category.get(1).copied().unwrap_or(""), d.name.to_ascii_lowercase()));
            }
            if !filter.is_empty() && items.is_empty() {
                continue;
            }
            let open = folder_row(app, ui, top, 0, &filter);
            if !open {
                continue;
            }
            // Sub-folders in definition order; loose items (no sub-folder, e.g. Audio Effects ▸
            // Balance / Mute / Volume) come last, outside any folder.
            let sub = |d: &filmcraft_project::EffectDef| d.category.get(1).copied().unwrap_or("");
            let mut subs: Vec<&str> = items.iter().map(|d| sub(d)).collect();
            subs.dedup();
            subs.sort_by_key(|s| s.is_empty());
            let mut seen = Vec::new();
            for s in subs {
                if seen.contains(&s) {
                    continue;
                }
                seen.push(s);
                let key = format!("{top}/{s}");
                if !s.is_empty() && !folder_row(app, ui, &key, 1, &filter) {
                    continue;
                }
                for d in items.iter().filter(|d| sub(d) == s) {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, t.hover);
                    }
                    // inside the top folder, or inside its sub-folder
                    let x = r.min.x + tree_x(if s.is_empty() { 1 } else { 2 }) + 30.0;
                    let icon_r = Rect::from_center_size(pos2(x - 12.0, r.center().y), vec2(13.0, 13.0));
                    let is_tr = matches!(d.kind, filmcraft_project::EffectKind::VideoTransition | filmcraft_project::EffectKind::AudioTransition);
                    ui.painter().rect_stroke(icon_r, 2.0, egui::Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
                    if is_tr {
                        ui.painter().line_segment([icon_r.left_bottom(), icon_r.right_top()], egui::Stroke::new(1.0, t.text_dim));
                    } else {
                        ui.painter().text(icon_r.center(), Align2::CENTER_CENTER, "fx", Tokens::ui(8.0), t.text_dim);
                    }
                    ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(d.name), Tokens::ui(12.0), t.text);
                    // badges: accelerated / 32-bit / YUV
                    let mut bx = r.max.x - 8.0;
                    for (on, label) in [(d.yuv, "YUV"), (d.float32, "32"), (d.accelerated, "⚡")] {
                        if on {
                            let br = Rect::from_min_size(pos2(bx - 22.0, r.min.y + 3.0), vec2(20.0, 14.0));
                            ui.painter().rect_filled(br, 2.0, t.field_border);
                            ui.painter().text(br.center(), Align2::CENTER_CENTER, label, Tokens::ui(8.5), t.text_dim);
                            bx -= 24.0;
                        }
                    }
                    app.auto.add(&format!("effects.item.{}", d.id), r, d.name);
                    if resp.drag_started() {
                        crate::panels::start_drag_effect(ui, d.id);
                    }
                    if resp.double_clicked() {
                        apply = Some(d.id.to_string());
                    }
                }
            }
        }
    });
    if let Some(g) = grid_area
        && let Some(name) = preset_grid(app, ui, g, &mut preset_action)
    {
        lumetri_apply = Some(name);
    }
    if let Some(name) = lumetri_apply
        && let Err(e) = app.session.execute("lumetri.applyPreset", json!({"name": name}))
    {
        app.ui.status = e.to_string();
    }
    if let Some((cmd, name)) = preset_action {
        crate::panels::presets::run(app, &cmd, &name);
    }
    if let Some(id) = apply {
        let r = app.session.execute("effects.apply", json!({"effect": id}));
        if let Err(e) = r {
            app.ui.status = e.to_string();
        }
    }
}

/// Where a tree row at `depth` starts (its chevron): folders at 0 (top) and 1 (sub-folders), and
/// what a folder holds one level deeper than the folder (#2329), so an effect is never level with,
/// or left of, the folder it is in. A row's icon is centred 18 points in, its label 30.
pub(crate) fn tree_x(depth: usize) -> f32 {
    8.0 + depth as f32 * 16.0
}

fn folder_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, key: &str, depth: usize, filter: &str) -> bool {
    folder_row_resp(app, ui, key, depth, filter, None).0
}

/// A folder row: whether it is open and its response (for a menu or a drop). `label` replaces the
/// name taken from `key` (a bin inside a bin is keyed by its whole path).
pub(crate) fn folder_row_resp(app: &mut FilmcraftApp, ui: &mut egui::Ui, key: &str, depth: usize, filter: &str, label: Option<&str>) -> (bool, egui::Response) {
    let t = app.tokens;
    let open = !filter.is_empty() || app.ui.expanded_fx.iter().any(|k| k == key);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 0.0, t.hover);
    }
    let x = r.min.x + tree_x(depth);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(x + 4.0, r.center().y), vec2(10.0, 10.0)),
        if open { Icon::ChevronDown } else { Icon::ChevronRight },
        t.text_dim,
    );
    icons::paint(ui.painter(), Rect::from_center_size(pos2(x + 18.0, r.center().y), vec2(13.0, 13.0)), Icon::Folder, t.text_dim);
    // a sub-folder key is `<top>/<folder>`; folder names may themselves contain a slash
    // (Audio Effects ▸ Noise Reduction/Restoration), so split once, after the top folder
    let name = label.unwrap_or(if depth == 0 {
        filmcraft_project::vtransition::effect_folder_label(key)
    } else {
        key.split_once('/').map_or(key, |(_, folder)| folder)
    });
    ui.painter().text(pos2(x + 30.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(name), Tokens::ui(12.0), t.text);
    app.auto.add(&format!("effects.folder.{key}"), r, name);
    if resp.clicked() {
        if open {
            app.ui.expanded_fx.retain(|k| k != key);
        } else {
            app.ui.expanded_fx.push(key.to_string());
        }
    }
    (open, resp)
}

/// Right-click menu of a Lumetri preset: Apply to Selected Clips (automation id
/// `effects.presetMenu.apply`). True when chosen.
fn apply_menu(app: &mut FilmcraftApp, resp: &egui::Response) -> bool {
    let mut chosen = false;
    resp.context_menu(|ui| {
        let b = ui.button(tl!("Apply to Selected Clips"));
        app.auto.add("effects.presetMenu.apply", b.rect, "Apply to Selected Clips");
        if b.clicked() {
            chosen = true;
            ui.close();
        }
    });
    chosen
}

/// A preset's thumbnail texture (rendered once per size, cached by name).
fn preset_texture(app: &mut FilmcraftApp, ctx: &egui::Context, p: &filmcraft_render::lumetri_presets::LumetriPreset, w: usize) -> egui::TextureId {
    let name = format!("lumetri-preset-{}-{w}", p.name);
    if let Some((id, _)) = app.texture_existing(&name) {
        return id;
    }
    let h = (w * 9 / 16).max(1);
    let img = filmcraft_render::lumetri_presets::thumbnail(p, w, h);
    let rgba = crate::frames::Rgba { w: img.w, h: img.h, px: img.over_black_rgba8() };
    let key = crate::frames::FrameKey {
        target: crate::frames::Target::Item(filmcraft_project::ItemId(u64::MAX)),
        frame: 0,
        size: w as u32,
        revision: 0,
        draft: false,
    };
    app.texture_for(ctx, &name, key, &rgba)
}

/// The Color Grading Presets folder of the tree: sub-folders and preset rows with thumbnails. Returns
/// the preset to apply (double-click).
fn lumetri_rows(app: &mut FilmcraftApp, ui: &mut egui::Ui, filter: &str, preset_action: &mut Option<(String, String)>) -> Option<String> {
    use filmcraft_render::lumetri_presets as lp;
    let t = app.tokens;
    let top = filmcraft_project::vtransition::COLOR_PRESETS_FOLDER_KEY;
    let presets: Vec<lp::LumetriPreset> = lp::presets().into_iter().filter(|p| crate::i18n::matches_query(p.name, filter)).collect();
    let looks = saved_looks(app, filter);
    if !filter.is_empty() && presets.is_empty() && looks.is_empty() {
        return None;
    }
    if !folder_row(app, ui, top, 0, filter) {
        return None;
    }
    let mut apply = None;
    for folder in lp::FOLDERS {
        let items: Vec<&lp::LumetriPreset> = presets.iter().filter(|p| p.folder == folder).collect();
        if items.is_empty() {
            continue;
        }
        let key = format!("{top}/{folder}");
        let was_open = !filter.is_empty() || app.ui.expanded_fx.contains(&key);
        let open = folder_row(app, ui, &key, 1, filter);
        // the folder clicked last is the one the wide panel shows as a grid (`folder_row` toggles
        // the expanded state on a click and returns the state it drew)
        let now = !filter.is_empty() || app.ui.expanded_fx.contains(&key);
        if now != was_open {
            app.ui.lumetri_grid_folder = Some(folder.to_string());
        }
        if !open {
            continue;
        }
        for p in items {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
            if resp.hovered() {
                ui.painter().rect_filled(r, 0.0, t.hover);
            }
            let tex = preset_texture(app, ui.ctx(), p, 64);
            // inside a Lumetri Presets sub-folder: one level deeper than it
            let tr = Rect::from_min_size(pos2(r.min.x + tree_x(2) + 12.0, r.min.y + 3.0), vec2(32.0, 18.0));
            ui.painter().image(tex, tr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            ui.painter().text(pos2(tr.max.x + 8.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(p.name), Tokens::ui(12.0), t.text);
            app.auto.add(&format!("effects.lumetriPreset.{}", p.name), r, p.name);
            let resp = resp.on_hover_text(crate::i18n::t(p.description));
            if resp.drag_started() {
                crate::panels::start_drag_lumetri_preset(ui, p.name);
            }
            if apply_menu(app, &resp) {
                apply = Some(p.name.to_string());
            }
            if resp.double_clicked() {
                apply = Some(p.name.to_string());
            }
        }
    }
    if !looks.is_empty() {
        let key = format!("{top}/{SAVED_LOOKS}");
        let was_open = !filter.is_empty() || app.ui.expanded_fx.contains(&key);
        let open = folder_row(app, ui, &key, 1, filter);
        let now = !filter.is_empty() || app.ui.expanded_fx.contains(&key);
        if now != was_open {
            app.ui.lumetri_grid_folder = Some(SAVED_LOOKS.to_string());
        }
        if open {
            for p in &looks {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
                if resp.hovered() {
                    ui.painter().rect_filled(r, 0.0, t.hover);
                }
                let tr = Rect::from_min_size(pos2(r.min.x + tree_x(2) + 12.0, r.min.y + 3.0), vec2(32.0, 18.0));
                if let Some(tex) = look_texture(app, ui.ctx(), p, 64) {
                    ui.painter().image(tex, tr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                ui.painter().text(pos2(tr.max.x + 8.0, r.center().y), Align2::LEFT_CENTER, &p.name, Tokens::ui(12.0), t.text);
                app.auto.add(&format!("effects.savedLook.{}", p.name), r, &p.name);
                let resp = resp.on_hover_text(if p.description.is_empty() { p.name.as_str() } else { p.description.as_str() });
                if resp.drag_started() {
                    crate::panels::start_drag_effect(ui, &format!("preset:{}", p.name));
                }
                if resp.double_clicked() {
                    preset_action.get_or_insert(("presets.apply".to_string(), p.name.clone()));
                }
                if let Some(a) = crate::panels::presets::row_menu(app, &resp, &p.name, false) {
                    preset_action.get_or_insert(a);
                }
            }
        }
    }
    apply
}

/// The folder of the user's saved Lumetri looks (Lumetri Presets ▸ Saved Looks).
const SAVED_LOOKS: &str = "Saved Looks";

/// The saved looks matching the search: user presets that are a single Lumetri Color effect.
fn saved_looks(app: &FilmcraftApp, filter: &str) -> Vec<filmcraft_engine::presets::EffectPreset> {
    app.session.presets.user.iter().filter(|p| p.lumetri_look().is_some() && crate::i18n::matches_query(&p.name, filter)).cloned().collect()
}

/// A saved look's thumbnail texture: our Lumetri on the preview picture, cached by the preset
/// library's revision so a look saved again under the same name is drawn afresh.
fn look_texture(app: &mut FilmcraftApp, ctx: &egui::Context, p: &filmcraft_engine::presets::EffectPreset, w: usize) -> Option<egui::TextureId> {
    let look = p.lumetri_look()?;
    let name = format!("saved-look-{}-{}-{w}", app.session.presets.revision, p.name);
    if let Some((id, _)) = app.texture_existing(&name) {
        return Some(id);
    }
    let h = (w * 9 / 16).max(1);
    let img = filmcraft_render::lumetri_presets::thumbnail_of(look, w, h);
    let rgba = crate::frames::Rgba { w: img.w, h: img.h, px: img.over_black_rgba8() };
    let key = crate::frames::FrameKey {
        target: crate::frames::Target::Item(filmcraft_project::ItemId(u64::MAX)),
        frame: 0,
        size: w as u32,
        revision: 0,
        draft: false,
    };
    Some(app.texture_for(ctx, &name, key, &rgba))
}

/// One cell of the thumbnail grid.
struct GridCell {
    name: String,
    description: String,
    texture: Option<egui::TextureId>,
    /// A saved look (applied with `presets.apply`), not a built-in Lumetri preset.
    saved: bool,
}

/// The wide Effects panel's thumbnail grid of the selected Lumetri Presets folder. Returns the
/// preset to apply (double-click).
fn preset_grid(app: &mut FilmcraftApp, ui: &mut egui::Ui, area: Rect, preset_action: &mut Option<(String, String)>) -> Option<String> {
    use filmcraft_render::lumetri_presets as lp;
    let t = app.tokens;
    let folder = app.ui.lumetri_grid_folder.clone()?;
    app.auto.add("effects.presetGrid", area, &folder);
    let (cw, ch, gap, label_h) = (150.0f32, 84.0f32, 6.0f32, 18.0f32);
    let cols = (((area.width() - gap) / (cw + gap)).floor() as usize).max(1);
    // only the cells that fit the area are drawn (and rendered)
    let rows = (((area.height() - gap) / (ch + label_h + gap)).floor() as usize).max(1);
    let shown = cols.saturating_mul(rows);
    let mut cells: Vec<GridCell> = Vec::new();
    if folder == SAVED_LOOKS {
        for p in saved_looks(app, "").iter().take(shown) {
            cells.push(GridCell { name: p.name.clone(), description: p.description.clone(), texture: look_texture(app, ui.ctx(), p, 160), saved: true });
        }
    } else {
        for p in lp::presets().into_iter().filter(|p| p.folder == folder) {
            let texture = Some(preset_texture(app, ui.ctx(), &p, 160));
            cells.push(GridCell { name: p.name.to_string(), description: crate::i18n::t(p.description).to_string(), texture, saved: false });
        }
    }
    let mut apply = None;
    for (k, c) in cells.iter().enumerate() {
        let x = area.min.x + gap + (k % cols) as f32 * (cw + gap);
        let y = area.min.y + gap + (k / cols) as f32 * (ch + label_h + gap);
        let cell = Rect::from_min_size(pos2(x, y), vec2(cw, ch + label_h));
        if cell.max.y > area.max.y {
            break;
        }
        let pic = Rect::from_min_size(cell.min, vec2(cw, ch));
        let tip = if c.description.is_empty() { c.name.clone() } else { c.description.clone() };
        let resp = ui.interact(cell, egui::Id::unique(("lumetri-grid", c.saved, &c.name)), Sense::click_and_drag()).on_hover_text(tip);
        ui.painter().rect_filled(cell, 3.0, if resp.hovered() { t.hover } else { t.field_bg });
        if let Some(tex) = c.texture {
            ui.painter().image(tex, pic.shrink(2.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        let label = ui.painter().layout(crate::i18n::t(&c.name).to_string(), Tokens::ui(11.0), t.text, cw - 6.0);
        ui.painter().galley(pos2(cell.min.x + 4.0, pic.max.y + 2.0), label, t.text);
        app.auto.add(&format!("effects.presetGrid.{}", c.name), cell, &c.name);
        if c.saved {
            if resp.drag_started() {
                crate::panels::start_drag_effect(ui, &format!("preset:{}", c.name));
            }
            if resp.double_clicked() {
                preset_action.get_or_insert(("presets.apply".to_string(), c.name.clone()));
            }
            if let Some(a) = crate::panels::presets::row_menu(app, &resp, &c.name, false) {
                preset_action.get_or_insert(a);
            }
            continue;
        }
        if resp.drag_started() {
            crate::panels::start_drag_lumetri_preset(ui, &c.name);
        }
        if apply_menu(app, &resp) {
            apply = Some(c.name.clone());
        }
        if resp.double_clicked() {
            apply = Some(c.name.clone());
        }
    }
    apply
}
