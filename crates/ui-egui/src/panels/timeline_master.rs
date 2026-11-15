//! The Master track at the foot of the Timeline's audio tracks, like Premiere's: the whole mix's fader.
//!
//! Its header has the name and the Master volume (drag it, or type a number or a calculation); its lane shows
//! the Master volume line across the sequence, with keyframes that are added with the Pen tool (or ⌘-click) and moved or
//! deleted like a track's (see `timeline_automation`). Effects, pan and the meters stay in the Audio Track Mixer, whose
//! Mix strip this is the same strip of. Every change goes through `mixer.setStrip` / `mixer.setKeyframe` on the strip `"Mix"`.
//!
//! Automation ids: `timeline.master` (the row), `timeline.master.volume`, `timeline.master.lane`
//! (the band) and `timeline.master.lane.kf.<n>` (the keyframes).

use egui::{Align2, Rect, Stroke, pos2, vec2};
use filmcraft_project::Sequence;
use serde_json::json;

use crate::FilmcraftApp;
use crate::theme::Tokens;

/// The row: its header (name and the volume's place) and the lane's background.
pub fn paint(app: &mut FilmcraftApp, ui: &mut egui::Ui, master: Rect, lane_x: f32, t: &Tokens) {
    let p = ui.painter();
    p.rect_filled(master, 0.0, t.tl_header_bg);
    let lane = Rect::from_min_max(pos2(lane_x, master.min.y), master.max);
    p.rect_filled(lane, 0.0, t.tl_track_bg);
    p.line_segment([master.left_top(), pos2(master.max.x, master.min.y)], Stroke::new(1.0, t.separator));
    p.text(pos2(master.min.x + 44.0, master.min.y + 12.0), Align2::LEFT_CENTER, tl!("Master"), Tokens::ui(11.5), t.text);
    app.auto.add("timeline.master", master, "Master");
}

/// The header's controls, placed after the Timeline's own pointer handling so they get the clicks.
pub fn controls(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, master: Rect, header_w: f32) {
    let mut actions = Vec::new();
    // volume
    let vol = Rect::from_min_size(pos2(master.min.x + 10.0, master.min.y + 21.0), vec2((header_w - 22.0).max(40.0), 17.0));
    let draft_id = egui::Id::unique("master-volume-draft");
    let current = seq.master_volume_db;
    let mut v = ui.data(|d| d.get_temp::<f64>(draft_id)).unwrap_or(current);
    let resp = ui.put(vol, crate::widgets::number_drag(&mut v).speed(0.1).range(-96.0..=15.0).suffix(" dB"));
    app.auto.add("timeline.master.volume", vol, &format!("{v:.1} dB"));
    if resp.dragged() || resp.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft_id, v));
    }
    if resp.double_clicked() {
        v = 0.0;
    }
    if (resp.drag_stopped() || resp.lost_focus() || resp.double_clicked()) && (v - current).abs() > 1e-9 {
        actions.push(("mixer.setStrip", json!({"strip": "Mix", "volumeDb": v})));
    }
    if !resp.dragged() && !resp.has_focus() {
        ui.data_mut(|d| d.remove::<f64>(draft_id));
    }
    for (cmd, p) in actions {
        if let Err(e) = app.session.execute(cmd, p) {
            app.ui.status = e.to_string();
        }
    }
}
