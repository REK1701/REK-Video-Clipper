//! FilmCraft's panel chrome and document tabs over the shared docking transactions.

use craft_ui::docking::{Action, DropTarget, Placement, Zone, resolve_drop};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::{Value, json};

use crate::dock::{self, DockAction, DockNode, Group, PanelKind};
use crate::{FilmcraftApp, panels};

/// Single source for rendering and hit testing: saved offscreen positions remain
/// reachable, and every panel has enough room for its chrome.
fn floating_rect(group: &dock::Floating, screen: Rect) -> Rect {
    let rect = Rect::from_min_size(pos2(group.rect[0], group.rect[1]), vec2(group.rect[2].max(160.0), group.rect[3].max(100.0)));
    rect.translate(vec2(
        (screen.min.x - rect.min.x).max(0.0) + (screen.max.x - 40.0 - rect.min.x).min(0.0),
        (screen.min.y - rect.min.y).max(0.0) + (screen.max.y - 30.0 - rect.min.y).min(0.0),
    ))
}

/// A window of the app: the main one, or one a panel group was taken out into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WinId {
    Main,
    Popped(u32),
}

/// A window of its own, with a dock of its own: tab groups and splits, rearranged as in the main
/// window (Premiere's panel windows). The window goes when its last panel leaves.
#[derive(Clone, Debug)]
pub(crate) struct PoppedWindow {
    pub id: u32,
    pub dock: DockNode,
    /// Where (in screen points) the window opens the first time.
    pub at: Option<egui::Pos2>,
    pub size: egui::Vec2,
    /// The title last given to the operating system.
    title: String,
}

/// A panel's tab being dragged: from one group to another, in this window or across windows.
#[derive(Clone, Debug)]
pub(crate) struct TabDrag {
    pub panel: PanelKind,
    pub source: WinId,
    /// The pointer in screen points (the window that holds the button reports it, wherever it is).
    pub cursor: Option<egui::Pos2>,
    pub released: bool,
    /// Held to let a panel float rather than dock.
    pub command: bool,
}

/// What a window knows of itself for a drag over it, from its last frame.
#[derive(Clone, Debug)]
pub(crate) struct WinInfo {
    /// Where the window is on screen (its inner area, in screen points).
    pub rect: Rect,
    /// The dock's area in the window's own points.
    pub body: Rect,
    pub targets: Vec<DropTarget<PanelKind>>,
}

/// Where a dragged panel would go.
#[derive(Clone, Debug, Default)]
struct DropPlan {
    /// The window under the pointer; None over the desktop.
    window: Option<WinId>,
    /// The pointer in that window's points.
    pos: egui::Pos2,
    edge: Option<(Zone, &'static str, Rect)>,
    proposal: Option<craft_ui::docking::DropProposal<PanelKind>>,
    /// Over the main window, away from every group, or with the float key down.
    floats: bool,
}

/// Where a panel is put in a window's dock.
#[derive(Clone, Debug)]
enum Dest {
    At { anchor: PanelKind, placement: Placement<PanelKind> },
    Edge(Zone),
    Float([f32; 4]),
}

impl PoppedWindow {
    fn panels(&self) -> Vec<PanelKind> {
        let mut out = Vec::new();
        self.dock.panels(&mut out);
        out
    }
}

fn zone_name(zone: Zone) -> &'static str {
    match zone {
        Zone::Left => "left",
        Zone::Right => "right",
        Zone::Top => "top",
        Zone::Bottom => "bottom",
        Zone::Center => "center",
    }
}

pub(crate) fn route(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "window.dockAction" {
        return Some((|| {
            let value = params.get("action").cloned().ok_or("missing docking action")?;
            let action = serde_json::from_value(value).map_err(|error| format!("invalid docking action: {error}"))?;
            app.apply_dock(action)?;
            Ok(Value::Null)
        })());
    }
    if id == "window.popOutPanel" || id == "window.popOutProgram" {
        return Some((|| {
            let panel = match params.get("panel") {
                None if id == "window.popOutProgram" => PanelKind::Program,
                None => app.ui.focused,
                Some(value) => value.as_str().and_then(PanelKind::from_name).ok_or("unknown panel")?,
            };
            if !panel.can_pop_out() {
                return Err(format!("{} cannot be moved to a window of its own", panel.title()));
            }
            // asked for in so many words, else toggled
            let want = params.get("popped").and_then(Value::as_bool).unwrap_or(!app.is_popped(panel));
            if want {
                app.pop_out_panel(ctx, panel, None)?;
            } else {
                app.dock_back_panel(panel);
            }
            Ok(json!({"panel": panel.id(), "popped": want}))
        })());
    }
    if !matches!(id, "window.dockPanel" | "window.floatPanel" | "window.closePanel") {
        return None;
    }
    Some((|| {
        let panel = match params.get("panel") {
            None => app.ui.focused,
            Some(value) => value.as_str().and_then(PanelKind::from_name).ok_or("unknown panel")?,
        };
        // a panel in a window of its own: closing closes it there; the others bring it back first
        if let Some(window) = app.window_of(panel) {
            if id == "window.closePanel" {
                app.dock_action_in(ctx, WinId::Popped(window), Action::Close { panel })?;
                return Ok(json!({"panel": panel.id()}));
            }
            app.dock_back_panel(panel);
        }
        let action = match id {
            "window.closePanel" => Action::Close { panel },
            "window.floatPanel" => {
                let rect = match params.get("rect") {
                    None => default_float_rect(ctx.content_rect()),
                    Some(value) => serde_json::from_value::<[f32; 4]>(value.clone()).map_err(|_| "rect must contain four finite numbers")?,
                };
                Action::Float { panel, rect }
            }
            _ => {
                let zone_name = match params.get("zone") {
                    None => "center",
                    Some(value) => value.as_str().ok_or("zone must be a string")?,
                };
                let zone = match zone_name.to_ascii_lowercase().as_str() {
                    "left" => Zone::Left,
                    "right" => Zone::Right,
                    "top" => Zone::Top,
                    "bottom" => Zone::Bottom,
                    "center" | "tab" => Zone::Center,
                    _ => return Err("unknown docking zone".into()),
                };
                let Some(anchor) = params.get("anchor") else {
                    if params.get("before").is_some() {
                        return Err("before needs an anchor panel".into());
                    }
                    app.dock_to_edge(panel, zone)?;
                    return Ok(json!({"panel": panel.id()}));
                };
                let anchor = anchor.as_str().and_then(PanelKind::from_name).ok_or("a known anchor panel is required")?;
                let placement = match params.get("before") {
                    Some(value) => Placement::Tab { before: Some(value.as_str().and_then(PanelKind::from_name).ok_or("unknown before panel")?) },
                    None => Placement::Split(zone),
                };
                Action::Move { panel, anchor, placement }
            }
        };
        app.apply_dock(action)?;
        Ok(json!({"panel": panel.id()}))
    })())
}

pub(crate) fn default_float_rect(screen: Rect) -> [f32; 4] {
    let center = screen.center();
    [center.x - 210.0, center.y - 160.0, 420.0, 320.0]
}

impl FilmcraftApp {
    fn dock_command(&mut self, ctx: &egui::Context, action: Action<PanelKind>) -> Result<(), String> {
        let value = serde_json::to_value(action).map_err(|error| error.to_string())?;
        crate::menus::invoke(self, ctx, "window.dockAction", json!({"action": value})).map(|_| ())
    }

    pub fn apply_dock(&mut self, action: Action<PanelKind>) -> Result<(), String> {
        let relocating = matches!(&action, Action::Move { .. } | Action::Float { .. });
        let reveal = match &action {
            Action::Activate { panel } => Some(*panel),
            _ => None,
        };
        // a panel closed while floating remembers where; closed while docked, it forgets (#1985)
        let closing = match &action {
            Action::Close { panel } => Some((*panel, self.ui.floating.iter().find(|g| g.panels.contains(panel)).map(|g| g.rect))),
            _ => None,
        };
        self.commit_dock(|shared| {
            crate::dock_shared::check_last_docked(shared, &action)?;
            shared.apply(action).map_err(|error| error.to_string())
        })?;
        if let Some(panel) = reveal {
            self.pending_panel_raise = Some(panel);
        }
        if let Some((panel, rect)) = closing {
            self.ui.closed_floating.retain(|(p, _)| *p != panel);
            if let Some(rect) = rect {
                self.ui.closed_floating.push((panel, rect));
            }
        }
        if relocating
            || self.ui.keys.maximized.is_some_and(|panel| !self.ui.dock.contains(panel) && !self.ui.floating.iter().any(|group| group.panels.contains(&panel)))
        {
            self.ui.keys.maximized = None;
        }
        Ok(())
    }

    /// Dock a panel along an edge of the whole workspace rather than beside one group.
    pub fn dock_to_edge(&mut self, panel: PanelKind, zone: Zone) -> Result<(), String> {
        self.commit_dock(|shared| crate::dock_shared::dock_at_edge(shared, panel, zone))?;
        self.ui.keys.maximized = None;
        Ok(())
    }

    fn commit_dock(&mut self, change: impl FnOnce(&mut craft_ui::docking::Layout<PanelKind>) -> Result<(), String>) -> Result<(), String> {
        let mut shared = crate::dock_shared::encode(&self.ui.dock, &self.ui.floating)?;
        shared.validate().map_err(|error| error.to_string())?;
        change(&mut shared)?;
        let layout = crate::dock_shared::decode(shared)?;
        crate::dock_shared::encode(&layout.root, &layout.floating)?;
        self.ui.dock = layout.root;
        self.ui.floating = layout.floating;
        Ok(())
    }

    // ---- windows of their own

    /// The window (other than the main one) that holds `panel`.
    pub(crate) fn window_of(&self, panel: PanelKind) -> Option<u32> {
        self.windows.iter().find(|w| w.dock.contains(panel)).map(|w| w.id)
    }

    pub(crate) fn is_popped(&self, panel: PanelKind) -> bool {
        self.window_of(panel).is_some()
    }

    fn in_main(&self, panel: PanelKind) -> bool {
        self.ui.dock.contains(panel) || self.ui.floating.iter().any(|g| g.panels.contains(&panel))
    }

    /// Change one window's dock through the shared docking model (checked as the main one is).
    fn commit_win(&mut self, win: WinId, change: impl FnOnce(&mut craft_ui::docking::Layout<PanelKind>) -> Result<(), String>) -> Result<(), String> {
        let WinId::Popped(id) = win else { return self.commit_dock(change) };
        let window = self.windows.iter_mut().find(|w| w.id == id).ok_or("that window is gone")?;
        let mut shared = crate::dock_shared::encode(&window.dock, &[])?;
        shared.validate().map_err(|error| error.to_string())?;
        change(&mut shared)?;
        let layout = crate::dock_shared::decode(shared)?;
        if !layout.floating.is_empty() {
            return Err("a window of its own has no floating groups".into());
        }
        crate::dock_shared::encode(&layout.root, &[])?;
        window.dock = layout.root;
        Ok(())
    }

    /// A dock change in the window it belongs to (the main window's goes through its command).
    fn dock_action_in(&mut self, ctx: &egui::Context, win: WinId, action: Action<PanelKind>) -> Result<(), String> {
        match win {
            WinId::Main => self.dock_command(ctx, action),
            WinId::Popped(_) => {
                let result = self.commit_win(win, |layout| layout.apply(action).map_err(|error| error.to_string()));
                self.windows.retain(|w| !w.dock.is_empty());
                result
            }
        }
    }

    fn new_window(&mut self, panel: PanelKind, at: Option<egui::Pos2>) -> u32 {
        let id = self.next_window;
        self.next_window = self.next_window.saturating_add(1);
        // the window opens as big as the panel was, with room for its tab strip
        let size = self.panel_sizes.get(&panel).map_or(vec2(1000.0, 640.0), |s| (*s + vec2(2.0, self.tokens.tab_h + 2.0)).max(vec2(480.0, 320.0)));
        self.windows.push(PoppedWindow {
            id,
            dock: DockNode::Tabs { panels: vec![panel], active: 0 },
            at,
            size,
            title: crate::i18n::t(panel.title()).to_string(),
        });
        id
    }

    /// Take `panel` out of the layout into a window of its own, as Premiere does: the panels beside
    /// it grow into the space it leaves, and nothing holds its place. Where it was is remembered
    /// only so that docking it again can put it back there. `at` is where the window opens, on
    /// whatever screen (None: the system's choice).
    pub(crate) fn pop_out_panel(&mut self, ctx: &egui::Context, panel: PanelKind, at: Option<egui::Pos2>) -> Result<(), String> {
        if !panel.can_pop_out() || self.is_popped(panel) {
            return Ok(());
        }
        if self.in_main(panel) {
            let home = crate::dock_shared::encode(&self.ui.dock, &self.ui.floating).ok().and_then(|layout| layout.location(&panel).ok());
            self.dock_command(ctx, Action::Close { panel })?;
            if let Some(home) = home {
                self.popped_home.insert(panel, home);
            }
        }
        self.new_window(panel, at);
        self.ui.focused = PanelKind::Timeline;
        Ok(())
    }

    /// The panel leaves its window (which goes if it was the last panel in it) and returns to where
    /// it came from in the main layout (a tab of its old group, or its old place in the splits); if
    /// that place is gone, beside the Project panel.
    pub(crate) fn dock_back_panel(&mut self, panel: PanelKind) {
        if let Some(id) = self.window_of(panel) {
            let _ = self.commit_win(WinId::Popped(id), |layout| layout.apply(Action::Close { panel }).map_err(|error| error.to_string()));
            self.windows.retain(|w| !w.dock.is_empty());
        }
        if !self.in_main(panel) {
            let restored = match self.popped_home.remove(&panel) {
                Some(home) => self.commit_dock(|layout| layout.restore(panel, &home).map_err(|e| e.to_string())).is_ok(),
                None => false,
            };
            if !restored && !self.in_main(panel) {
                self.ui.dock.open_near(panel, PanelKind::Project);
            }
        }
        self.popped_home.remove(&panel);
        self.ui.focused = panel;
        self.pending_panel_raise = Some(panel);
    }

    /// Every panel in a window of its own returns to the main layout.
    pub(crate) fn dock_back_all(&mut self) {
        let panels: Vec<PanelKind> = self.windows.iter().flat_map(|w| w.panels()).collect();
        for panel in panels {
            self.dock_back_panel(panel);
        }
        self.windows.clear();
        self.tab_drag = None;
    }

    fn close_window(&mut self, id: u32) {
        let panels = self.windows.iter().find(|w| w.id == id).map(|w| w.panels()).unwrap_or_default();
        for panel in panels {
            self.dock_back_panel(panel);
        }
        self.windows.retain(|w| w.id != id);
    }

    /// Windows of their own: one OS window each, with a dock in it where panels are arranged in
    /// tab groups and splits, and moved to and from the main window and the other windows by their
    /// tabs. Closing a window docks its panels in the main window again.
    pub(crate) fn show_popped_panels(&mut self, ctx: &egui::Context) {
        if self.ui.mode != crate::state::Mode::Edit {
            self.win_info.remove(&WinId::Main);
        }
        for id in self.windows.iter().map(|w| w.id).collect::<Vec<_>>() {
            self.show_window(ctx, id);
        }
        self.windows.retain(|w| !w.dock.is_empty());
        let known: Vec<u32> = self.windows.iter().map(|w| w.id).collect();
        self.win_info.retain(|win, _| match win {
            WinId::Main => true,
            WinId::Popped(id) => known.contains(id),
        });
        self.finish_tab_drag(ctx);
    }

    fn show_window(&mut self, ctx: &egui::Context, id: u32) {
        let Some(window) = self.windows.iter().find(|w| w.id == id) else { return };
        let mut builder = egui::ViewportBuilder::default()
            .with_title(window.title.clone())
            .with_inner_size([window.size.x, window.size.y])
            .with_min_inner_size([360.0, 240.0]);
        if let Some(at) = window.at {
            builder = builder.with_position(at);
        }
        let viewport = egui::ViewportId::from_hash_of(("rek-window", id));
        if let Some(panel) = self.popped_focus
            && window.dock.contains(panel)
        {
            self.popped_focus = None;
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
        ctx.show_viewport_immediate(viewport, builder, |vui, class| {
            let ctx = vui.ctx().clone();
            let ctx = &ctx;
            if class == egui::ViewportClass::EmbeddedWindow {
                // no windows of its own here: the panels go back in the layout
                self.close_window(id);
                return;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(self.tokens.app_bg)).show(vui, |ui| self.window_ui(ui, id));
            // shortcuts typed in this window (the main window's pass only sees its own keys)
            self.handle_shortcuts(ctx);
            if ctx.input(|i| i.viewport().close_requested()) {
                self.close_window(id);
            }
        });
    }

    /// One window's dock: the same chrome as the main window's, over this window's own tree.
    fn window_ui(&mut self, ui: &mut egui::Ui, id: u32) {
        let ctx = ui.ctx().clone();
        let t = self.tokens;
        let win = WinId::Popped(id);
        let full = ui.max_rect();
        let body = Rect::from_min_max(full.min + vec2(1.0, 1.0), full.max - vec2(1.0, 1.0));
        let Some(index) = self.windows.iter().position(|w| w.id == id) else { return };
        let mut dock = std::mem::replace(&mut self.windows[index].dock, DockNode::Tabs { panels: vec![], active: 0 });
        let mut groups = vec![];
        let mut layout_actions = Vec::new();
        dock::layout_with_actions(ui, &mut dock, body, &t, &format!("w{id}:"), &mut groups, &mut self.auto, &mut layout_actions);
        if let Some(window) = self.windows.get_mut(index) {
            window.dock = dock;
        }
        let seqs = dock::SeqTabs::default();
        let mut actions = vec![];
        let mut targets = vec![];
        for group in &groups {
            let chrome = dock::draw_group_chrome_details(ui, group, &seqs, &t, &mut self.auto);
            if let Some(target) = target(group, chrome.tabs, true) {
                targets.push(target);
            }
            actions.extend(chrome.actions);
        }
        for group in &groups {
            if let Some(panel) = group.panels.get(group.active).copied() {
                self.panel_body(ui, panel, group.content);
            }
        }
        for group in &groups {
            dock::paint_group_focus(ui, group, self.ui.focused, &t);
        }
        for action in layout_actions {
            let _ = self.dock_action_in(&ctx, win, action);
        }
        self.handle_dock_actions(&ctx, win, actions);
        self.record_window(&ctx, win, body, targets);
        self.track_tab_drag(&ctx, win);
        self.paint_tab_drop(&ctx, win);
        panels::panel_menu_popup(self, ui, win);
        self.drag_across_windows(ui);
        // the window is named for the panels it shows
        if let Some(window) = self.windows.iter_mut().find(|w| w.id == id) {
            let title = groups.iter().filter_map(|g| g.panels.get(g.active)).map(|p| crate::i18n::t(p.title()).to_string()).collect::<Vec<_>>().join(" · ");
            if title != window.title && !title.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
                window.title = title;
            }
        }
    }

    /// The window's place on the screen: where the pointer's position in it is measured from.
    fn win_origin(ctx: &egui::Context) -> egui::Pos2 {
        ctx.input(|i| i.viewport().inner_rect).map_or(egui::Pos2::ZERO, |r| r.min)
    }

    /// Note where this window is and where a panel could be dropped in it, for a drag that is
    /// over it (the drag itself may be held by another window).
    pub(crate) fn record_window(&mut self, ctx: &egui::Context, win: WinId, body: Rect, targets: Vec<DropTarget<PanelKind>>) {
        let rect = ctx.input(|i| i.viewport().inner_rect).unwrap_or_else(|| Rect::from_min_size(egui::Pos2::ZERO, ctx.content_rect().size()));
        self.win_info.insert(win, WinInfo { rect, body, targets });
    }

    fn begin_tab_drag(&mut self, panel: PanelKind, win: WinId) {
        self.tab_drag = Some(TabDrag { panel, source: win, cursor: None, released: false, command: false });
    }

    /// The window that holds the button follows the pointer for the drag (the pointer may be far
    /// outside it, over another window) and sees it end.
    pub(crate) fn track_tab_drag(&mut self, ctx: &egui::Context, win: WinId) {
        let Some(drag) = self.tab_drag.as_mut().filter(|d| d.source == win) else { return };
        let (local, down, escape, command) =
            ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(egui::Key::Escape), i.modifiers.command));
        if escape {
            self.tab_drag = None;
            return;
        }
        if let Some(local) = local {
            drag.cursor = Some(Self::win_origin(ctx) + local.to_vec2());
        }
        drag.command = command;
        if !down {
            drag.released = true;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        // the other windows draw where it would land: they repaint with the main one
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        ctx.request_repaint();
    }

    /// Where the dragged panel would go, from the windows' last frames.
    fn drop_plan(&self, drag: &TabDrag) -> DropPlan {
        let Some(cursor) = drag.cursor else { return DropPlan::default() };
        // windows of their own are taken to be in front of the main one
        let order = self.windows.iter().rev().map(|w| WinId::Popped(w.id)).chain([WinId::Main]);
        for win in order {
            let Some(info) = self.win_info.get(&win).filter(|info| info.rect.contains(cursor)) else { continue };
            let pos = (cursor - info.rect.min).to_pos2();
            let mut plan = DropPlan { window: Some(win), pos, ..DropPlan::default() };
            if matches!(win, WinId::Popped(_)) && !drag.panel.can_pop_out() {
                return plan;
            }
            let force_float = drag.command && win == WinId::Main;
            plan.edge = (!force_float).then(|| workspace_edge(info.body, pos, &info.targets)).flatten();
            plan.proposal = (!force_float && plan.edge.is_none()).then(|| resolve_drop(&drag.panel, pos, &info.targets)).flatten();
            plan.floats = win == WinId::Main
                && (force_float || (plan.edge.is_none() && plan.proposal.is_none() && !info.targets.iter().any(|target| target.rect.contains(pos))));
            return plan;
        }
        DropPlan::default()
    }

    /// Show where the dragged panel would land, in the window the pointer is over.
    pub(crate) fn paint_tab_drop(&mut self, ctx: &egui::Context, win: WinId) {
        let Some(drag) = self.tab_drag.clone() else { return };
        let plan = self.drop_plan(&drag);
        if plan.window != Some(win) {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("dock-drop")));
        let t = self.tokens;
        if let Some((_, _, preview)) = plan.edge {
            painter.rect_filled(preview.shrink(2.0), t.radius, t.focus.gamma_multiply(0.2));
            painter.rect_stroke(preview.shrink(2.0), t.radius, Stroke::new(2.0, t.focus), StrokeKind::Inside);
        }
        if let Some(proposal) = &plan.proposal {
            painter.rect_filled(proposal.preview.shrink(2.0), t.radius, t.focus.gamma_multiply(0.2));
            painter.rect_stroke(proposal.preview.shrink(2.0), t.radius, Stroke::new(2.0, t.focus), StrokeKind::Inside);
            if let Some(mark) = proposal.insertion {
                painter.rect_filled(mark, 0.0, t.focus);
            }
        }
        let title = painter.layout_no_wrap(drag.panel.title().to_owned(), crate::theme::Tokens::ui(12.0), Color32::WHITE);
        let ghost = Rect::from_min_size(plan.pos + vec2(12.0, 10.0), title.size() + vec2(16.0, 8.0));
        painter.rect_filled(ghost, 4.0, t.focus.gamma_multiply(0.85));
        painter.galley(ghost.min + vec2(8.0, 4.0), title, Color32::WHITE);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    /// The button was let go: the panel goes where the pointer is, in whichever window that is, or
    /// gets a window of its own where there is none (the desktop, perhaps on another screen).
    fn finish_tab_drag(&mut self, ctx: &egui::Context) {
        let Some(drag) = self.tab_drag.clone() else { return };
        let there = match drag.source {
            WinId::Main => self.in_main(drag.panel),
            WinId::Popped(id) => self.windows.iter().any(|w| w.id == id && w.dock.contains(drag.panel)),
        };
        if !there {
            self.tab_drag = None;
            return;
        }
        if !drag.released {
            ctx.request_repaint();
            return;
        }
        self.tab_drag = None;
        let plan = self.drop_plan(&drag);
        let panel = drag.panel;
        let Some(win) = plan.window else {
            if let Some(cursor) = drag.cursor.filter(|_| panel.can_pop_out()) {
                self.pop_out_at_screen(ctx, panel, drag.source, cursor);
            }
            return;
        };
        let dest = if let Some((zone, _, _)) = plan.edge {
            Dest::Edge(zone)
        } else if let Some(proposal) = plan.proposal {
            Dest::At { anchor: proposal.anchor, placement: proposal.placement }
        } else if plan.floats {
            Dest::Float([plan.pos.x - 40.0, plan.pos.y - 12.0, 420.0, 320.0])
        } else {
            return;
        };
        match self.place_panel(ctx, panel, drag.source, win, dest) {
            Ok(()) => self.ui.focused = panel,
            Err(error) => self.ui.status = error,
        }
    }

    /// A panel let go over no window: it opens in one of its own where the pointer is (Premiere does
    /// the same); a window that holds only that panel just moves there.
    fn pop_out_at_screen(&mut self, ctx: &egui::Context, panel: PanelKind, from: WinId, cursor: egui::Pos2) {
        let at = cursor - vec2(60.0, 14.0);
        match from {
            WinId::Main => {
                if let Err(error) = self.pop_out_panel(ctx, panel, Some(at)) {
                    self.ui.status = error;
                }
            }
            WinId::Popped(id) => {
                let alone = self.windows.iter().find(|w| w.id == id).is_some_and(|w| w.panels().len() <= 1);
                if alone {
                    ctx.send_viewport_cmd_to(egui::ViewportId::from_hash_of(("rek-window", id)), egui::ViewportCommand::OuterPosition(at));
                } else if self.commit_win(from, |layout| layout.apply(Action::Close { panel }).map_err(|error| error.to_string())).is_ok() {
                    self.new_window(panel, Some(at));
                }
            }
        }
    }

    /// Put `panel` where the drop said, in the window it was let go over.
    fn place_panel(&mut self, ctx: &egui::Context, panel: PanelKind, from: WinId, to: WinId, dest: Dest) -> Result<(), String> {
        if from == to {
            return match (to, dest) {
                (WinId::Main, Dest::At { anchor, placement }) => self.dock_command(ctx, Action::Move { panel, anchor, placement }),
                (WinId::Main, Dest::Edge(zone)) => {
                    crate::menus::invoke(self, ctx, "window.dockPanel", json!({"panel": panel.id(), "zone": zone_name(zone)})).map(|_| ())
                }
                (WinId::Main, Dest::Float(rect)) => self.dock_command(ctx, Action::Float { panel, rect }),
                (WinId::Popped(_), Dest::At { anchor, placement }) => {
                    self.commit_win(to, |layout| layout.apply(Action::Move { panel, anchor, placement }).map_err(|error| error.to_string()))
                }
                (WinId::Popped(_), Dest::Edge(zone)) => self.commit_win(to, |layout| crate::dock_shared::dock_at_edge(layout, panel, zone)),
                (WinId::Popped(_), Dest::Float(_)) => Ok(()),
            };
        }
        // from one window to another: in first, so that a failure leaves the panel where it was
        let home = if from == WinId::Main {
            let shared = crate::dock_shared::encode(&self.ui.dock, &self.ui.floating)?;
            crate::dock_shared::check_last_docked(&shared, &Action::Float { panel, rect: [0.0, 0.0, 1.0, 1.0] })?;
            shared.location(&panel).ok()
        } else {
            None
        };
        self.commit_win(to, |layout| {
            let first = {
                let docked = craft_ui::docking::Layout { root: layout.root.clone(), floating: vec![] };
                docked.panels().first().map(|p| **p)
            };
            match dest {
                Dest::At { anchor, placement } => layout.apply(Action::OpenAt { panel, anchor, placement }).map_err(|error| error.to_string()),
                Dest::Edge(zone) => {
                    let anchor = first.ok_or("nothing to dock beside")?;
                    layout.apply(Action::Open { panel, anchor: Some(anchor) }).map_err(|error| error.to_string())?;
                    crate::dock_shared::dock_at_edge(layout, panel, zone)
                }
                Dest::Float(rect) => {
                    let anchor = first.ok_or("nothing to float over")?;
                    layout.apply(Action::Open { panel, anchor: Some(anchor) }).map_err(|error| error.to_string())?;
                    layout.apply(Action::Float { panel, rect }).map_err(|error| error.to_string())
                }
            }
        })?;
        match from {
            WinId::Main => {
                self.commit_dock(|layout| layout.apply(Action::Close { panel }).map_err(|error| error.to_string()))?;
            }
            WinId::Popped(_) => {
                self.commit_win(from, |layout| layout.apply(Action::Close { panel }).map_err(|error| error.to_string()))?;
                self.windows.retain(|w| !w.dock.is_empty());
            }
        }
        self.ui.keys.maximized = None;
        match (to, home) {
            (WinId::Main, _) => {
                self.popped_home.remove(&panel);
            }
            (_, Some(home)) => {
                self.popped_home.insert(panel, home);
            }
            _ => {}
        }
        Ok(())
    }

    /// What the clicks in a window's tab strips asked for.
    pub(crate) fn handle_dock_actions(&mut self, ctx: &egui::Context, win: WinId, actions: Vec<DockAction>) {
        for action in actions {
            match action {
                DockAction::Activate(panel) => {
                    let _ = self.dock_action_in(ctx, win, Action::Activate { panel });
                }
                DockAction::Close(panel) => {
                    let _ = self.dock_action_in(ctx, win, Action::Close { panel });
                }
                DockAction::Focus(panel) => self.ui.focused = panel,
                DockAction::BeginDrag(panel) => self.begin_tab_drag(panel, win),
                DockAction::OpenSequence(id) => {
                    let _ = self.dock_command(ctx, Action::Activate { panel: PanelKind::Timeline });
                    if self.session.state.active_sequence.map(|item| item.0) != Some(id)
                        && let Err(error) = self.session.execute("sequence.open", json!({"item": id}))
                    {
                        self.ui.status = error.to_string();
                    }
                }
                DockAction::CloseSequence(id) => {
                    if let Err(error) = self.session.execute("sequence.close", json!({"item": id})) {
                        self.ui.status = error.to_string();
                    }
                }
                DockAction::MoveSequence(id, index) => {
                    if let Err(error) = self.session.execute("sequence.moveTab", json!({"item": id, "index": index})) {
                        self.ui.status = error.to_string();
                    }
                }
                DockAction::PanelMenu(panel, pos) => {
                    self.menu_win = win;
                    let frame = ctx.cumulative_frame_nr();
                    ctx.data_mut(|data| {
                        data.insert_temp(egui::Id::new("panel-menu"), (panel, pos));
                        data.insert_temp(egui::Id::new("panel-menu-opened"), frame);
                    });
                }
            }
        }
    }

    /// Something dragged out of a popped panel (a clip from the Project window) is dropped on the
    /// main window, not on the one it started in. While the pointer is over the main window (and not
    /// over this one) the main window is told where the pointer is, and the release is passed on, so
    /// the Timeline, the monitors and the rest take the drop as for a drag that began in them.
    fn drag_across_windows(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx().clone();
        if !panels::drag_payload_active(ui) {
            panels::set_cross_window_drag(&ctx, false);
            return;
        }
        let (down, released, modifiers, local) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.primary_released(), i.modifiers, i.pointer.latest_pos()));
        // only the window that holds the button follows the drag: the others' pointers are idle
        if !down && !released {
            return;
        }
        let own = ctx.input(|i| i.viewport().inner_rect);
        let main = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().inner_rect);
        let target = match (local, own, main) {
            (Some(local), Some(own), Some(main)) => {
                let cursor = own.min + local.to_vec2();
                // outside this window and inside the main one
                (!own.contains(cursor) && main.contains(cursor)).then(|| (cursor - main.min).to_pos2())
            }
            _ => None,
        };
        // the main window's pointer is not down while the button is held here: it must not take
        // that for a drag that ended
        panels::set_cross_window_drag(&ctx, down);
        match target {
            Some(pos) if down || released => {
                self.cross_events.push(egui::Event::PointerMoved(pos));
                if released {
                    self.cross_events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers });
                }
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            _ => {
                // let go over neither window (the desktop): nothing is dropped
                if released {
                    panels::clear_drag(ui);
                } else {
                    panels::drag_ghost(self, ui);
                    // keep the frames coming while the drag goes on: this window only repaints with the main one
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    ctx.request_repaint();
                }
            }
        }
    }

    fn panel_body(&mut self, ui: &mut egui::Ui, panel: PanelKind, content: Rect) {
        self.auto.add(&format!("panel.{}", panel.id()), content, panel.title());
        self.panel_sizes.insert(panel, content.size());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content).id_salt(("panel", panel.id())));
        child.set_clip_rect(content.intersect(ui.clip_rect()));
        panels::show(self, &mut child, panel, content);
    }

    /// OS drag positions come from the host cursor hook, so egui pointer capture alone
    /// cannot decide whether a Timeline is covered. Use the same geometry and layer
    /// ordering as our renderer before any panel can dispatch an edit.
    pub(crate) fn timeline_drop_target(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        if !ctx.content_rect().contains(pos) {
            return false;
        }
        if let Some(panel) =
            self.ui.keys.maximized.filter(|panel| self.ui.dock.contains(*panel) || self.ui.floating.iter().any(|group| group.panels.contains(panel)))
        {
            return panel == PanelKind::Timeline;
        }
        for index in self.floating_order(ctx).into_iter().rev() {
            if let Some(group) = self.ui.floating.get(index)
                && floating_rect(group, ctx.content_rect()).contains(pos)
            {
                return group.panels.get(group.active) == Some(&PanelKind::Timeline);
            }
        }
        true
    }

    fn floating_order(&self, ctx: &egui::Context) -> Vec<usize> {
        let layers = ctx.memory(|memory| memory.layer_ids().collect::<Vec<_>>());
        let mut order: Vec<_> = (0..self.ui.floating.len()).collect();
        order.sort_by_key(|index| {
            self.ui
                .floating
                .get(*index)
                .and_then(|group| group.panels.first())
                .and_then(|panel| {
                    let id = egui::Id::new(("floating-panel", panel.id()));
                    layers.iter().position(|layer| layer.id == id)
                })
                .unwrap_or(usize::MAX)
        });
        order
    }

    pub(crate) fn dock_area(&mut self, ui: &mut egui::Ui, body: Rect) {
        let t = self.tokens;
        let ctx = ui.ctx().clone();
        if let Some(panel) = self.pending_panel_raise.take()
            && let Some(owner) = self.ui.floating.iter().find(|group| group.panels.contains(&panel)).and_then(|group| group.panels.first())
        {
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("floating-panel", owner.id()))));
        }
        let maximized =
            self.ui.keys.maximized.filter(|panel| self.ui.dock.contains(*panel) || self.ui.floating.iter().any(|group| group.panels.contains(panel)));
        let mut dock = match maximized {
            Some(panel) => DockNode::Tabs { panels: vec![panel], active: 0 },
            None => std::mem::replace(&mut self.ui.dock, DockNode::Tabs { panels: vec![], active: 0 }),
        };
        let mut groups = vec![];
        let mut layout_actions = Vec::new();
        dock::layout_with_actions(ui, &mut dock, body, &t, "", &mut groups, &mut self.auto, &mut layout_actions);
        let seqs = dock::SeqTabs {
            open: self
                .session
                .state
                .open_sequences
                .iter()
                .filter_map(|id| {
                    self.session
                        .project
                        .item(*id)
                        .filter(|item| matches!(item.kind, filmcraft_project::ItemKind::Sequence(_)))
                        .map(|item| (id.0, item.name.clone()))
                })
                .collect(),
            active: self.session.state.active_sequence.map(|id| id.0),
        };
        let mut actions = vec![];
        let mut targets = vec![];
        for group in &groups {
            let chrome = dock::draw_group_chrome_details(ui, group, &seqs, &t, &mut self.auto);
            if let Some(target) = target(group, chrome.tabs, true) {
                targets.push(target);
            }
            actions.extend(chrome.actions);
        }
        if maximized.is_none() {
            self.ui.dock = dock;
        }
        for group in &groups {
            if let Some(panel) = group.panels.get(group.active).copied() {
                self.panel_body(ui, panel, group.content);
            }
        }
        for group in &groups {
            dock::paint_group_focus(ui, group, self.ui.focused, &t);
        }
        let floating_order = self.floating_order(&ctx);
        for index in floating_order.into_iter().filter(|_| maximized.is_none()) {
            if let Some(target) = self.floating_group(&ctx, index, &seqs, &mut actions) {
                targets.push(target);
            }
        }
        for action in layout_actions {
            let _ = self.dock_command(&ctx, action);
        }
        self.handle_dock_actions(&ctx, WinId::Main, actions);
        self.record_window(&ctx, WinId::Main, body, targets);
        self.track_tab_drag(&ctx, WinId::Main);
        self.paint_tab_drop(&ctx, WinId::Main);
        panels::panel_menu_popup(self, ui, WinId::Main);
        self.cancel_value_drag(ui.ctx());
    }

    fn floating_group(&mut self, ctx: &egui::Context, index: usize, seqs: &dock::SeqTabs, actions: &mut Vec<DockAction>) -> Option<DropTarget<PanelKind>> {
        let floating = self.ui.floating.get(index)?.clone();
        let panel = *floating.panels.first()?;
        let rect = floating_rect(&floating, ctx.content_rect());
        let t = self.tokens;
        let id = egui::Id::new(("floating-panel", panel.id()));
        let mut output = None;
        egui::Area::new(id).order(egui::Order::Middle).fixed_pos(rect.min).constrain(false).interactable(true).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
            let compact = floating.panels.len() == 1 && panel.compact();
            let header = if compact { 8.0 } else { t.tab_h };
            let strip = Rect::from_min_size(rect.min, vec2(rect.width(), header));
            let response = ui.interact(strip, id.with("move"), Sense::drag());
            self.auto.add_response(&format!("panel.float.{index}.move"), &response, "Move floating panel");
            let mut next = if response.dragged() { rect.translate(response.drag_delta()) } else { rect };
            let group = Group {
                path: format!("f{index}"),
                rect,
                content: Rect::from_min_max(pos2(rect.min.x, rect.min.y + header), rect.max),
                panels: floating.panels.clone(),
                active: floating.active,
            };
            let chrome = dock::draw_group_chrome_details(ui, &group, seqs, &t, &mut self.auto);
            actions.extend(chrome.actions);
            if let Some(active) = group.panels.get(group.active).copied() {
                self.panel_body(ui, active, group.content);
            }
            ui.painter().rect_stroke(rect, t.radius, Stroke::new(1.0, t.focus), StrokeKind::Outside);
            let grip = Rect::from_min_max(rect.max - vec2(14.0, 14.0), rect.max);
            let response = ui.interact(grip, id.with("resize"), Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), tl!("Resize floating panel")));
            self.auto.add_response(&format!("panel.float.{index}.resize"), &response, "Resize floating panel");
            for step in 0..3 {
                let offset = 4.0 + step as f32 * 4.0;
                ui.painter()
                    .line_segment([pos2(rect.max.x - offset, rect.max.y - 2.0), pos2(rect.max.x - 2.0, rect.max.y - offset)], Stroke::new(1.0, t.text_faint));
            }
            if response.hovered() || response.dragged() {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            }
            let delta = floating_resize_delta(ui, &response);
            if response.has_focus() {
                ui.painter().rect_stroke(grip, 2.0, Stroke::new(1.5, t.focus), StrokeKind::Inside);
            }
            if delta != egui::Vec2::ZERO {
                next = Rect::from_min_size(next.min, (next.size() + delta).max(vec2(160.0, 100.0)));
            }
            if response.drag_stopped()
                && panel.can_pop_out()
                && let Some(pos) = ctx.pointer_latest_pos().filter(|p| !ctx.content_rect().contains(*p))
            {
                self.pop_out_at(ctx, panel, pos);
                return;
            }
            if next != rect {
                let _ = self.dock_command(ctx, Action::MoveFloating { panel, rect: [next.min.x, next.min.y, next.width(), next.height()] });
            }
            dock::paint_group_focus(ui, &group, self.ui.focused, &t);
            output = target(&group, chrome.tabs, false);
        });
        output
    }

    /// A panel that was let go outside the main window leaves it: it opens in a window of its own
    /// where the pointer is (Premiere does the same). `pos` is in the main window's points.
    fn pop_out_at(&mut self, ctx: &egui::Context, panel: PanelKind, pos: egui::Pos2) {
        let origin = ctx.input(|i| i.viewport().inner_rect).map(|r| r.min).unwrap_or(egui::Pos2::ZERO);
        if let Err(e) = self.pop_out_panel(ctx, panel, Some(origin + pos.to_vec2() - vec2(60.0, 14.0))) {
            self.ui.status = e;
        }
    }
}

/// Width of the band along the workspace border that docks beside the whole layout.
const EDGE_BAND: f32 = 8.0;

/// The outermost drop zone: near the workspace border a drop splits the root, not the group
/// under the pointer. A floating group over the border (it rejects splits) keeps the drop.
fn workspace_edge(body: Rect, pos: egui::Pos2, targets: &[DropTarget<PanelKind>]) -> Option<(Zone, &'static str, Rect)> {
    if !body.is_finite() || !body.contains(pos) || targets.iter().any(|target| !target.allow_splits && target.rect.contains(pos)) {
        return None;
    }
    let band = EDGE_BAND.min(body.width() / 4.0).min(body.height() / 4.0);
    let edges = [
        (pos.x - body.left(), Zone::Left, "left"),
        (body.right() - pos.x, Zone::Right, "right"),
        (pos.y - body.top(), Zone::Top, "top"),
        (body.bottom() - pos.y, Zone::Bottom, "bottom"),
    ];
    let (distance, zone, name) = edges.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    if distance > band {
        return None;
    }
    let size = body.size() * 0.25;
    let preview = match zone {
        Zone::Left => Rect::from_min_size(body.min, vec2(size.x, body.height())),
        Zone::Right => Rect::from_min_max(pos2(body.right() - size.x, body.top()), body.max),
        Zone::Top => Rect::from_min_size(body.min, vec2(body.width(), size.y)),
        Zone::Bottom | Zone::Center => Rect::from_min_max(pos2(body.left(), body.bottom() - size.y), body.max),
    };
    Some((zone, name, preview))
}

fn target(group: &Group, mut tabs: Vec<(PanelKind, Rect)>, allow_splits: bool) -> Option<DropTarget<PanelKind>> {
    let strip = Rect::from_min_max(group.rect.min, pos2(group.rect.max.x, group.content.min.y));
    // A compact grip still identifies the source group to the shared resolver.
    for panel in &group.panels {
        if !tabs.iter().any(|(candidate, _)| candidate == panel) {
            tabs.push((*panel, Rect::NOTHING));
        }
    }
    Some(DropTarget { anchor: *group.panels.get(group.active)?, rect: group.rect, tab_strip: Some(strip), tabs, allow_splits, accepts_tabs: true })
}

/// A corner is a two-axis resize control; focused arrows belong to it and Tab moves on.
fn floating_resize_delta(ui: &mut egui::Ui, response: &egui::Response) -> egui::Vec2 {
    if response.drag_started() {
        response.request_focus();
    }
    let mut delta = if response.dragged() { response.drag_delta() } else { egui::Vec2::ZERO };
    if response.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() })
        });
        ui.input_mut(|input| {
            for (key, amount) in [
                (egui::Key::ArrowLeft, vec2(-8.0, 0.0)),
                (egui::Key::ArrowRight, vec2(8.0, 0.0)),
                (egui::Key::ArrowUp, vec2(0.0, -8.0)),
                (egui::Key::ArrowDown, vec2(0.0, 8.0)),
            ] {
                if input.consume_key(egui::Modifiers::NONE, key) {
                    delta += amount;
                }
            }
        });
    }
    if response.enabled() { delta } else { egui::Vec2::ZERO }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> FilmcraftApp {
        FilmcraftApp::new(filmcraft_engine::Session::default())
    }

    fn tab_into(anchor: PanelKind) -> Dest {
        Dest::At { anchor, placement: Placement::Tab { before: None } }
    }

    #[test]
    fn windows_of_their_own_group_panels_and_give_them_back() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.pop_out_panel(&ctx, PanelKind::Program, None).unwrap();
        app.pop_out_panel(&ctx, PanelKind::Project, None).unwrap();
        assert_eq!(app.windows.len(), 2);
        assert!(!app.ui.dock.contains(PanelKind::Program) && !app.ui.dock.contains(PanelKind::Project));

        // Project's tab goes into Program's window: one window, the other is gone
        let program = WinId::Popped(app.window_of(PanelKind::Program).unwrap());
        let project = WinId::Popped(app.window_of(PanelKind::Project).unwrap());
        app.place_panel(&ctx, PanelKind::Project, project, program, tab_into(PanelKind::Program)).unwrap();
        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.window_of(PanelKind::Project), app.window_of(PanelKind::Program));

        // rearranged inside the window: Project beside Program, so the window holds a split
        let win = app.window_of(PanelKind::Program).unwrap();
        let window = WinId::Popped(win);
        let beside = Dest::At { anchor: PanelKind::Program, placement: Placement::Split(Zone::Right) };
        app.place_panel(&ctx, PanelKind::Project, window, window, beside).unwrap();
        let tree = &app.windows[0].dock;
        assert!(matches!(tree, DockNode::Split { .. }), "two groups side by side: {tree:?}");

        // a panel of the main window cannot be dropped in as a tab of a panel that is not there
        assert!(app.place_panel(&ctx, PanelKind::Timeline, WinId::Main, window, tab_into(PanelKind::Source)).is_err());
        assert!(app.ui.dock.contains(PanelKind::Timeline), "a failed move leaves the panel where it was");

        // Project back to the main window, as a tab beside the Timeline; Program stays in its window
        app.place_panel(&ctx, PanelKind::Project, window, WinId::Main, tab_into(PanelKind::Timeline)).unwrap();
        assert!(app.ui.dock.contains(PanelKind::Project));
        assert_eq!(app.windows.len(), 1);
        assert!(app.is_popped(PanelKind::Program) && !app.is_popped(PanelKind::Project));

        // closing the last panel's window docks it again
        app.close_window(win);
        assert!(app.windows.is_empty());
        assert!(app.ui.dock.contains(PanelKind::Program));
    }

    #[test]
    fn a_panel_moves_from_the_main_window_into_a_popped_one_and_remembers_its_place() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.pop_out_panel(&ctx, PanelKind::Program, None).unwrap();
        let window = WinId::Popped(app.window_of(PanelKind::Program).unwrap());
        app.place_panel(&ctx, PanelKind::Project, WinId::Main, window, tab_into(PanelKind::Program)).unwrap();
        assert!(!app.ui.dock.contains(PanelKind::Project));
        assert_eq!(app.window_of(PanelKind::Project), app.window_of(PanelKind::Program));
        app.dock_back_all();
        assert!(app.windows.is_empty());
        assert!(app.ui.dock.contains(PanelKind::Project) && app.ui.dock.contains(PanelKind::Program));
    }

    #[test]
    fn closing_a_panel_in_a_window_closes_the_window_with_the_last_one() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.pop_out_panel(&ctx, PanelKind::Program, None).unwrap();
        let window = WinId::Popped(app.window_of(PanelKind::Program).unwrap());
        app.dock_action_in(&ctx, window, Action::Close { panel: PanelKind::Program }).unwrap();
        assert!(app.windows.is_empty());
        assert!(!app.in_main(PanelKind::Program));
    }
}
