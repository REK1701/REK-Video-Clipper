//! The graphics-card part of the top bar: a usage meter for every card in the computer, and, when
//! there is more than one card, a GPU button that opens the choice of which card the app (the
//! editor and its renders) uses and which one the AI chat model runs on.

use std::time::Duration;

use egui::{Align2, Rect, Sense, pos2, vec2};

use crate::FilmcraftApp;
use crate::theme::Tokens;

/// A graphics card, as the host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuCard {
    pub name: String,
    /// Dedicated video memory.
    pub vram_mb: u64,
}

/// Where the top bar gets the graphics cards and how busy they are, from the host (the desktop
/// app reads the operating system's counters; the web build and systems without them have none, and
/// the bar shows nothing).
pub trait GpuMeter: Send {
    /// The cards of the computer.
    fn cards(&self) -> Vec<GpuCard>;
    /// How busy each card is, in the order of `cards`.
    fn loads(&self) -> Vec<GpuLoad>;
}

/// How busy a card is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuLoad {
    /// 0 to 100 percent, all programs together.
    pub utilization: f32,
    /// Memory in use, in MB.
    pub vram_used_mb: u32,
    /// The part of `utilization` that is this app's own.
    pub app_utilization: f32,
}

/// Width of one card's meter: name, bar and percentage.
const METER_W: f32 = 172.0;
const NAME_W: f32 = 74.0;
const BAR_W: f32 = 52.0;

/// "NVIDIA GeForce RTX 5060" is shown as "RTX 5060".
fn short_name(name: &str) -> String {
    let mut s = name.trim();
    for prefix in ["NVIDIA GeForce ", "NVIDIA ", "AMD Radeon ", "AMD ", "Intel(R) ", "Intel "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    s.trim().to_string()
}

/// Whether two names are the same card: the graphics API and Windows spell them alike, but not always exactly.
fn same_card(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_ascii_lowercase(), b.trim().to_ascii_lowercase());
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

pub(crate) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let Some(meter) = app.gpu_meter.as_ref() else { return };
    let cards = meter.cards();
    if cards.is_empty() {
        return;
    }
    let loads = meter.loads();
    ui.ctx().request_repaint_after(Duration::from_millis(1000));
    let t = app.tokens;
    let painter = ui.painter().clone();
    let mut right = rect.max.x - 12.0;

    // ---- the choice (only when there is something to choose between)
    if cards.len() > 1 {
        let chip = Rect::from_min_max(pos2(right - 62.0, rect.center().y - 10.0), pos2(right, rect.center().y + 10.0));
        let resp = ui.interact(chip, egui::Id::unique("gpu-chip"), Sense::click()).on_hover_text(tl!("Choose the graphics card for the app and for the AI"));
        app.auto.add("topbar.gpu.chip", chip, "Graphics card choice");
        painter.rect_filled(chip, 10.0, if resp.hovered() { t.btn_fill_hover } else { t.btn_fill });
        painter.text(pos2(chip.min.x + 12.0, chip.center().y), Align2::LEFT_CENTER, "GPU", Tokens::ui(11.0), t.btn_text);
        crate::icons::paint(
            &painter,
            Rect::from_center_size(pos2(chip.max.x - 13.0, chip.center().y), vec2(12.0, 12.0)),
            crate::icons::Icon::ChevronDown,
            t.btn_text,
        );
        let open_id = egui::Id::unique("gpu-picker-open");
        if resp.clicked() {
            ui.ctx().data_mut(|d| {
                let open = d.get_temp::<bool>(open_id).unwrap_or(false);
                d.insert_temp(open_id, !open);
            });
        }
        if ui.ctx().data(|d| d.get_temp::<bool>(open_id).unwrap_or(false)) {
            let area = egui::Area::new(open_id.with("area"))
                .order(egui::Order::Foreground)
                .pivot(Align2::RIGHT_TOP)
                .fixed_pos(pos2(chip.max.x, rect.max.y + 2.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| crate::panels::rek_models::picker_ui(app, ui));
                });
            if area.response.clicked_elsewhere() && !resp.clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(open_id, false));
            }
        }
        right = chip.min.x - 12.0;
    }

    // ---- a meter for each card, the last one at the right
    let running = app.gpu.as_ref().map(|g| g.render_state.adapter.get_info().name);
    let placement = crate::panels::rek_models::placement(app);
    for (i, card) in cards.iter().enumerate().rev() {
        let GpuLoad { utilization, vram_used_mb, app_utilization } = loads.get(i).copied().unwrap_or_default();
        let block = Rect::from_min_max(pos2(right - METER_W, rect.center().y - 9.0), pos2(right, rect.center().y + 9.0));
        right = block.min.x - 10.0;
        if block.min.x < rect.min.x + 360.0 {
            // no room: the menus come first
            continue;
        }
        let short = short_name(&card.name);
        let label = painter.layout_no_wrap(short.clone(), Tokens::ui(10.5), t.text_dim);
        painter.with_clip_rect(Rect::from_min_size(block.min, vec2(NAME_W, block.height()))).galley(
            pos2(block.min.x, block.center().y - label.size().y / 2.0),
            label,
            t.text_dim,
        );
        let bar = Rect::from_min_size(pos2(block.min.x + NAME_W + 4.0, block.center().y - 3.0), vec2(BAR_W, 6.0));
        let fraction = (utilization / 100.0).clamp(0.0, 1.0);
        let colour = if utilization >= 92.0 {
            t.render_red
        } else if utilization >= 75.0 {
            t.render_yellow
        } else {
            t.go_fill
        };
        painter.rect_filled(bar, 3.0, t.separator);
        painter.rect_filled(
            Rect::from_min_size(bar.min, vec2((bar.width() * fraction).max(if utilization > 0.5 { 2.0 } else { 0.0 }), bar.height())),
            3.0,
            colour,
        );
        // this app's own share of it, brighter, from the left
        if app_utilization > 0.5 {
            let own = (bar.width() * (app_utilization / 100.0).clamp(0.0, fraction)).max(2.0);
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(own, bar.height())), 3.0, t.tab_text_active);
        }
        painter.text(pos2(block.max.x, block.center().y), Align2::RIGHT_CENTER, format!("{utilization:.0}%"), Tokens::ui(10.5), t.text_dim);
        let id = format!("topbar.gpu.meter.{i}");
        app.auto.add(&id, block, &format!("{}: {utilization:.0}%", card.name));
        let editor_here = running.as_deref().is_some_and(|r| same_card(r, &card.name));
        let ai_here = matches!(&placement, rek_clipper::gpu::Placement::Device(n) if same_card(n, &card.name));
        ui.interact(block, egui::Id::unique(("gpu-meter", i)), Sense::hover()).on_hover_ui(|ui| {
            ui.label(egui::RichText::new(&card.name).strong());
            ui.label(format!("{}: {utilization:.0}%", tl!("Busy")));
            ui.label(format!("{}: {app_utilization:.0}%   ({}: {:.0}%)", tl!("This app"), tl!("other programs"), (utilization - app_utilization).max(0.0)));
            ui.label(format!("{}: {:.1} / {:.1} GB", tl!("Memory"), f64::from(vram_used_mb) / 1024.0, card.vram_mb as f64 / 1024.0));
            if editor_here {
                ui.label(tl!("The editor and its renders are using this card"));
            }
            if ai_here {
                ui.label(tl!("The AI chat model runs on this card"));
            }
        });
    }
}
