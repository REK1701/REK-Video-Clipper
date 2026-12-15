//! Clip Fx Editor windows for DeHummer, DeReverb and Surround Reverb, laid out the way Premiere lays them out.
//!
//! * **DeHummer**: a response plot (frequency across, 0 to −80 dB down) of the notch comb, with a handle on the base notch
//!   (drag it along for the frequency, down for the depth), the Base Filter's Frequency / Q / Gain, the Number of
//!   Harmonics, the Harmonic Slope and Output Hum Only.
//! * **DeReverb**: a plot of where the reduction works (the Processing Focus shape at the depth Amount gives it), the five
//!   Processing Focus buttons, the Amount, and Auto Gain with the Gain fader beside it.
//! * **Surround Reverb**: Input (Center, LFE), Reverb Settings (Impulse and the room sliders) and Output (C Wet Level,
//!   L/R and F/B balance, Mix, Gain) panels.
//!
//! * **Studio Reverb**: a plot of the tail (time across, level down) with a handle on the pre-delay and one where the tail has
//!   fallen 60 dB (drag it along for the decay), the room sliders, and the Dry and Wet faders.
//! * **DeNoise**: a plot of the most the reduction takes off (drag the handle down for more), the Amount, Output Noise Only
//!   and the Gain fader.
//! * **Pitch Shifter**: a ruler of semitones with the shift marked on it (drag it), and the Semi-tones, Cents and Ratio.
//!
//! Every window starts with a power switch (the effect on or off) and the Presets menu (the default settings).

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::ParamKind;
use serde_json::json;

use super::{DEFAULT_SETTINGS, Ed, F_MAX, F_MIN, FxTarget, fx_of, x_of};
use crate::theme::Tokens;

/// The blue Premiere draws numbers in.
const READOUT: Color32 = Color32::from_rgb(0x4d, 0xa3, 0xff);

// ---------------------------------------------------------------------------------------------- shared

/// The power switch and the Presets menu at the top of every window.
fn header(ui: &mut egui::Ui, ed: &mut Ed) {
    ui.horizontal(|ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(26.0, 22.0), Sense::click());
        let on = ed.inst.enabled;
        let col = if on { READOUT } else { ed.t.text_faint };
        let c = r.center();
        ui.painter().circle_stroke(c, 6.5, Stroke::new(1.6, col));
        ui.painter().line_segment([pos2(c.x, c.y - 8.0), pos2(c.x, c.y - 1.0)], Stroke::new(1.6, col));
        ed.auto(format!("fxEditor.{}.power", ed.fx), r, "Power");
        if resp.on_hover_text(tl!("Turn the effect on or off")).clicked() {
            let cmd = match ed.target {
                FxTarget::Clip { clip, index } => ("effects.toggleEnabled".to_string(), json!({"clip": clip, "index": index})),
                FxTarget::Insert { strip, slot } => ("mixer.setInsert".to_string(), json!({"strip": strip, "slot": slot, "enabled": !on})),
            };
            ed.acts.push(cmd);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(tl!("Presets:")).color(ed.t.text_dim));
        let mut picked = None;
        let mut rows: Vec<(String, Rect)> = Vec::new();
        let r = craft_ui::ComboBox::from_id_salt(("fx-presets", ed.fx)).width(220.0).selected_text(crate::i18n::t(&ed.preset).to_string()).show_ui(ui, |ui| {
            let mut entry = |ui: &mut egui::Ui, name: &str, shown: &str| {
                let r = ui.selectable_label(name == ed.preset, shown);
                rows.push((name.to_string(), r.rect));
                if r.clicked() {
                    picked = Some(name.to_string());
                }
            };
            entry(ui, DEFAULT_SETTINGS, tl!("(Default)"));
            let mut own = false;
            for (name, saved) in &ed.presets {
                // the user's own after a line, under the ones that ship
                if *saved && !own {
                    own = true;
                    ui.separator();
                }
                entry(ui, name, if *saved { name } else { crate::i18n::t(name) });
            }
        });
        ed.auto(format!("fxEditor.{}.presets", ed.fx), r.response.rect, "Presets");
        for (name, rect) in rows {
            ed.auto(format!("fxEditor.{}.preset.{name}", ed.fx), rect, &name);
        }
        if let Some(name) = picked {
            ed.drafts.clear();
            let mut params = match ed.target {
                FxTarget::Clip { clip, index } => json!({"clip": clip, "effect": index}),
                FxTarget::Insert { strip, slot } => json!({"strip": strip, "slot": slot}),
            };
            if let Some(o) = params.as_object_mut() {
                o.insert("preset".into(), json!(name));
            }
            ed.acts.push(("effects.loadPreset".to_string(), params));
        }
    });
    ui.add_space(4.0);
}

/// A number you can drag or type, in blue; commits when the drag ends.
fn field(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, decimals: usize, suffix: &str, width: f32) {
    let (lo, hi, _) = ed.range(pid);
    let mut v = ed.v(pid);
    let speed = ((hi - lo) / 300.0).max(0.01);
    let r = ui
        .scope(|ui| {
            ui.visuals_mut().override_text_color = Some(READOUT);
            ui.add_sized([width, 18.0], egui::DragValue::new(&mut v).range(lo..=hi).speed(speed).max_decimals(decimals).suffix(suffix.to_string()))
        })
        .inner;
    ed.auto(format!("fxEditor.{}.param.{pid}", ed.fx), r.rect, pid);
    settle(ui, ed, pid, v, &r);
}

/// What a drag or an edit of `pid` does: a drag shows, its end commits; a typed value commits at once.
fn settle(ui: &egui::Ui, ed: &mut Ed, pid: &str, v: f64, r: &egui::Response) {
    if r.dragged() {
        ed.drafts.insert(pid.to_string(), v);
    }
    if r.drag_stopped() {
        ed.release(ui, &[pid]);
    } else if r.changed() && !r.dragged() {
        ed.commit(pid, v);
    }
}

/// A slider of `len` pixels (across, or up and down), with no number of its own.
fn slider(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, len: f32, vertical: bool, enabled: bool) {
    let (lo, hi, _) = ed.range(pid);
    let mut v = ed.v(pid);
    let r = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = len;
            ui.add_enabled(enabled, egui::Slider::new(&mut v, lo..=hi).show_value(false).vertical_if(vertical).trailing_fill(false))
        })
        .inner;
    ed.auto(format!("fxEditor.{}.slider.{pid}", ed.fx), r.rect, pid);
    settle(ui, ed, pid, v, &r);
}

trait SliderExt {
    fn vertical_if(self, v: bool) -> Self;
}
impl SliderExt for egui::Slider<'_> {
    fn vertical_if(self, v: bool) -> Self {
        if v { self.vertical() } else { self }
    }
}

/// A labelled row: the name at the right of a column, a slider, then the number.
fn row(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, label: &str, decimals: usize, suffix: &str, label_w: f32, len: f32) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(label_w, 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(label).color(ed.t.text_dim));
        });
        slider(ui, ed, pid, len, false, true);
        field(ui, ed, pid, decimals, suffix, 72.0);
    });
}

/// A drop-down of a Choice parameter, or (`first` = the number of the first entry) of a whole number.
fn choice(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, width: f32) {
    let names: Vec<String> = match ed.inst.def().and_then(|d| d.param(pid)).map(|p| &p.kind) {
        Some(ParamKind::Choice(opts)) => opts.iter().map(|o| crate::i18n::t(o).to_string()).collect(),
        Some(ParamKind::Float { min, max, .. }) => (*min as i64..=*max as i64).map(|n| n.to_string()).collect(),
        _ => return,
    };
    let first = match ed.inst.def().and_then(|d| d.param(pid)).map(|p| &p.kind) {
        Some(ParamKind::Float { min, .. }) => *min,
        _ => 0.0,
    };
    let cur = (ed.v(pid) - first).round().max(0.0) as usize;
    let mut picked = None;
    let r = craft_ui::ComboBox::from_id_salt(("fx-choice", ed.fx, pid.to_string()))
        .width(width)
        .selected_text(names.get(cur).cloned().unwrap_or_default())
        .show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                if ui.selectable_label(i == cur, n).clicked() {
                    picked = Some(i);
                }
            }
        });
    ed.auto(format!("fxEditor.{}.choice.{pid}", ed.fx), r.response.rect, pid);
    if let Some(i) = picked {
        ed.commit(pid, first + i as f64);
    }
}

/// A check box for a switch parameter.
fn check(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, label: &str) {
    let mut on = ed.on(pid);
    let r = ui.checkbox(&mut on, label);
    ed.auto(format!("fxEditor.{}.toggle.{pid}", ed.fx), r.rect, label);
    if r.changed() {
        ed.commit(pid, if on { 1.0 } else { 0.0 });
    }
}

/// A frequency plot with decibels running from `top` down to `bottom`; draws the grid and returns the plot rectangle.
fn plot_frame(ui: &mut egui::Ui, ed: &Ed, size: egui::Vec2, top: f64, bottom: f64, step: f64) -> (Rect, egui::Response) {
    let (full, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let r = Rect::from_min_max(pos2(full.min.x, full.min.y), pos2(full.max.x - 44.0, full.max.y - 18.0));
    let p = ui.painter_at(full);
    let t = &ed.t;
    p.rect_filled(r, 2.0, t.plot_bg);
    for f in [30.0, 50.0, 100.0, 200.0, 300.0, 500.0, 1000.0, 2000.0, 3000.0, 5000.0, 10_000.0] {
        let x = x_of(f, r);
        p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], Stroke::new(1.0, t.plot_grid));
        let label = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
        p.text(pos2(x, r.max.y + 2.0), Align2::CENTER_TOP, label, Tokens::ui(9.5), t.text_faint);
    }
    p.text(pos2(r.min.x - 2.0, r.max.y + 2.0), Align2::RIGHT_TOP, "Hz", Tokens::ui(9.5), t.text_faint);
    let mut d = top;
    while d >= bottom - 1e-9 {
        let y = y_db(d, r, top, bottom);
        p.line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], Stroke::new(1.0, if d == 0.0 { t.plot_axis } else { t.plot_grid }));
        p.text(pos2(r.max.x + 4.0, y), Align2::LEFT_CENTER, format!("{d:.0}"), Tokens::ui(9.5), t.text_faint);
        d -= step;
    }
    p.text(pos2(r.max.x + 4.0, r.min.y - 1.0), Align2::LEFT_BOTTOM, "dB", Tokens::ui(9.5), t.text_faint);
    (r, resp)
}

fn y_db(db: f64, r: Rect, top: f64, bottom: f64) -> f32 {
    let u = ((top - db.clamp(bottom, top)) / (top - bottom)) as f32;
    r.min.y + u * r.height()
}

fn db_at(y: f32, r: Rect, top: f64, bottom: f64) -> f64 {
    let u = ((y - r.min.y) / r.height()).clamp(0.0, 1.0) as f64;
    top - u * (top - bottom)
}

/// The curve of the effect's response (dB) across the plot; `exact` are frequencies to be sure to sample (a narrow notch's
/// centre falls between the evenly spaced points).
fn curve(ed: &Ed, r: Rect, top: f64, bottom: f64, exact: &[f64]) -> Vec<Pos2> {
    let Some(dsp) = filmcraft_render::audio_fx::configured(&ed.preview(), ed.mt, 48_000) else { return Vec::new() };
    let mut xs: Vec<f32> = (0..=600).map(|i| r.min.x + r.width() * i as f32 / 600.0).collect();
    xs.extend(exact.iter().filter(|f| (F_MIN..=F_MAX).contains(*f)).map(|f| x_of(*f, r)));
    xs.sort_by(f32::total_cmp);
    xs.into_iter().filter_map(|x| dsp.response_db(fx_of(x, r)).map(|db| pos2(x, y_db(db, r, top, bottom)))).collect()
}

// ------------------------------------------------------------------------------------------- DeHummer

pub(super) fn dehummer(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let (top, bottom) = (0.0, -80.0);
    let (r, _) = plot_frame(ui, ed, vec2(560.0, 270.0), top, bottom, 10.0);
    ed.auto(format!("fxEditor.{}.plot", ed.fx), r, "Response");
    let harmonics: Vec<f64> = (1..=ed.v("harmonics").round().max(1.0) as usize).map(|k| ed.v("base") * k as f64).collect();
    let pts = curve(ed, r, top, bottom, &harmonics);
    if pts.len() > 1 {
        ui.painter_at(r).add(egui::Shape::line(pts, Stroke::new(1.6, Color32::from_rgb(0xd8, 0x30, 0x30))));
    }
    // the handle on the base notch: along for the frequency, down for the depth
    let c = pos2(x_of(ed.v("base").clamp(F_MIN, F_MAX), r), y_db(ed.v("gain"), r, top, bottom));
    let hr = Rect::from_center_size(c, vec2(14.0, 14.0));
    let resp = ui.interact(hr, egui::Id::unique(("hum-node", ed.target.clone())), Sense::click_and_drag());
    ui.painter_at(r.expand(8.0)).rect_filled(Rect::from_center_size(c, vec2(7.0, 7.0)), 0.0, Color32::WHITE);
    ed.auto(format!("fxEditor.{}.node.base", ed.fx), hr, "Base notch");
    if resp.dragged()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let (flo, fhi, _) = ed.range("base");
        let (glo, ghi, _) = ed.range("gain");
        ed.drafts.insert("base".into(), fx_of(pos.x, r).round().clamp(flo, fhi));
        ed.drafts.insert("gain".into(), db_at(pos.y, r, top, bottom).round().clamp(glo, ghi));
    }
    if resp.drag_stopped() {
        ed.release(ui, &["base", "gain"]);
    }
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(540.0);
        ui.label(egui::RichText::new(tl!("Base Filter")).color(ed.t.text_dim));
        ui.horizontal(|ui| {
            ui.label(tl!("Frequency:"));
            field(ui, ed, "base", 0, "", 60.0);
            ui.add_space(14.0);
            ui.label(tl!("Q:"));
            field(ui, ed, "q", 0, "", 60.0);
            ui.add_space(14.0);
            ui.label(tl!("Gain:"));
            field(ui, ed, "gain", 0, " dB", 70.0);
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(tl!("Number of Harmonics:"));
        choice(ui, ed, "harmonics", 60.0);
    });
    row(ui, ed, "slope", tl!("Harmonic Slope:"), 0, " %", 130.0, 280.0);
    check(ui, ed, "hum_only", tl!("Output Hum Only:"));
}

// ------------------------------------------------------------------------------------------- DeReverb

/// The five Processing Focus buttons: what each does to the spectrum, drawn as the shape of the weight it applies.
fn focus_buttons(ui: &mut egui::Ui, ed: &mut Ed) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tl!("Processing Focus:")).color(ed.t.text_dim));
        let cur = ed.v("focus").round() as usize;
        for i in 0..5usize {
            let (r, resp) = ui.allocate_exact_size(vec2(34.0, 26.0), Sense::click());
            let on = cur == i;
            let p = ui.painter();
            p.rect_filled(r, 3.0, if on { ed.t.field_bg } else { ed.t.plot_bg });
            p.rect_stroke(r, 3.0, Stroke::new(1.0, if on { READOUT } else { ed.t.plot_grid }), egui::StrokeKind::Inside);
            let pts: Vec<Pos2> = (0..=16)
                .map(|k| {
                    let f = 20.0 * 1000.0_f64.powf(f64::from(k) / 16.0);
                    let w = filmcraft_audio_dsp::dereverb_focus_weight(i, f) as f32;
                    pos2(r.min.x + 6.0 + (r.width() - 12.0) * k as f32 / 16.0, r.max.y - 6.0 - w * (r.height() - 12.0))
                })
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.6, if on { READOUT } else { ed.t.text_dim })));
            let names = [tl!("All frequencies"), tl!("Lows"), tl!("Mids"), tl!("Lows and highs"), tl!("Highs")];
            ed.auto(format!("fxEditor.{}.focus.{i}", ed.fx), r, names[i]);
            if resp.on_hover_text(names[i]).clicked() && !on {
                ed.commit("focus", i as f64);
            }
        }
    });
}

pub(super) fn dereverb(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let (top, bottom) = (0.0, -24.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            let (r, _) = plot_frame(ui, ed, vec2(500.0, 240.0), top, bottom, 6.0);
            ed.auto(format!("fxEditor.{}.plot", ed.fx), r, "Reduction");
            let pts = curve(ed, r, top, bottom, &[]);
            if pts.len() > 1 {
                let p = ui.painter_at(r);
                let mut fill = pts.clone();
                fill.push(pos2(r.max.x, r.min.y));
                fill.push(pos2(r.min.x, r.min.y));
                p.add(egui::Shape::convex_polygon(fill, Color32::from_rgba_unmultiplied(0x4d, 0xa3, 0xff, 40), Stroke::NONE));
                p.add(egui::Shape::line(pts, Stroke::new(1.6, READOUT)));
            }
            ui.add_space(6.0);
            focus_buttons(ui, ed);
            row(ui, ed, "amount", tl!("Amount:"), 0, " %", 130.0, 260.0);
        });
        ui.add_space(10.0);
        // Auto Gain and the Gain fader (the fader is for setting the level by hand, so it waits while Auto Gain is on)
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(96.0);
            check(ui, ed, "auto_gain", tl!("Auto Gain"));
            let manual = !ed.on("auto_gain");
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                slider(ui, ed, "gain", 170.0, true, manual);
                ui.add_enabled_ui(manual, |ui| field(ui, ed, "gain", 1, " dB", 66.0));
                ui.label(egui::RichText::new(tl!("Gain")).color(ed.t.text_faint));
            });
        });
    });
}

// ------------------------------------------------------------------------------------ Surround Reverb

fn panel(ui: &mut egui::Ui, title_color: Color32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(title).color(title_color));
        egui::Frame::group(ui.style()).show(ui, body);
    });
}

/// A vertical fader with its name above and its number below.
fn fader(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, label: &str, decimals: usize, suffix: &str) {
    ui.vertical(|ui| {
        ui.set_width(58.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(label).color(ed.t.text_dim));
            slider(ui, ed, pid, 150.0, true, true);
            field(ui, ed, pid, decimals, suffix, 52.0);
        });
    });
}

/// The height of the Surround Reverb window's faders and meters.
const FADER_H: f32 = 176.0;

/// One of the window's three boxes, all the same height, with its name on the top edge.
fn box_of(ui: &mut egui::Ui, color: Color32, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(title).color(color));
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(width);
            ui.set_height(236.0);
            body(ui);
        });
    });
}

/// What a press or a drag on a scale does with the value under the pointer: a drag shows, its end commits; a click commits.
fn scale_edit(ui: &egui::Ui, ed: &mut Ed, pids: &[&str], values: impl Fn(f64) -> Vec<f64>, at: Option<f64>, r: &egui::Response) {
    if let Some(v) = at
        && (r.dragged() || r.clicked())
    {
        for (pid, v) in pids.iter().zip(values(v)) {
            if r.dragged() {
                ed.drafts.insert(pid.to_string(), v);
            } else {
                ed.commit(pid, v);
            }
        }
    }
    if r.drag_stopped() {
        ed.release(ui, pids);
    }
}

/// An upright scale numbered every `step` from `lo` to `hi` with a ring at `v`; returns the value under a pressed pointer.
fn upright_scale(ui: &mut egui::Ui, ed: &Ed, v: f64, lo: f64, hi: f64, step: f64) -> (Option<f64>, egui::Response) {
    let (r, resp) = ui.allocate_exact_size(vec2(48.0, FADER_H), Sense::click_and_drag());
    let (top, bottom, x) = (r.min.y + 7.0, r.max.y - 7.0, r.max.x - 10.0);
    let span = (hi - lo).max(1e-9);
    let y = |v: f64| bottom - ((v.clamp(lo, hi) - lo) / span) as f32 * (bottom - top);
    let p = ui.painter();
    p.line_segment([pos2(x, top), pos2(x, bottom)], Stroke::new(1.0, ed.t.plot_grid));
    let mut mark = lo;
    while mark <= hi + 1e-9 {
        p.line_segment([pos2(x - 5.0, y(mark)), pos2(x - 1.0, y(mark))], Stroke::new(1.0, ed.t.text_faint));
        p.text(pos2(x - 8.0, y(mark)), Align2::RIGHT_CENTER, format!("{mark:.0}"), Tokens::ui(8.5), ed.t.text_faint);
        mark += step;
    }
    let ring = if resp.hovered() || resp.dragged() { READOUT } else { ed.t.text };
    p.circle(pos2(x, y(v)), 5.0, ed.t.plot_bg, Stroke::new(1.8, ring));
    let at = resp.interact_pointer_pos().map(|at| (lo + f64::from((bottom - at.y) / (bottom - top)).clamp(0.0, 1.0) * span).round());
    (at, resp)
}

/// A fader of the Input or Output box: its name, its scale, its number.
fn scale_fader(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, label: &str, (lo, hi, step): (f64, f64, f64), decimals: usize, suffix: &str) {
    // wide enough for its name on one line, so every scale starts at the same height
    let width = ui.painter().layout_no_wrap(label.to_string(), Tokens::ui(11.0), ed.t.text_dim).size().x.ceil().max(52.0);
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.vertical_centered(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(label).color(ed.t.text_dim).size(11.0)).extend());
            let (at, r) = upright_scale(ui, ed, ed.v(pid), lo, hi, step);
            ed.auto(format!("fxEditor.{}.slider.{pid}", ed.fx), r.rect, pid);
            scale_edit(ui, ed, &[pid], |v| vec![v], at, &r);
            field(ui, ed, pid, decimals, suffix, 50.0);
        });
    });
}

/// Mix is one fader over the two levels the effect keeps: the wet level is the mix and the dry level is what is left.
fn mix_fader(ui: &mut egui::Ui, ed: &mut Ed) {
    ui.vertical(|ui| {
        ui.set_width(52.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(tl!("Mix")).color(ed.t.text_dim).size(11.0));
            let both = |v: f64| vec![v, 100.0 - v];
            let (at, r) = upright_scale(ui, ed, ed.v("wet"), 0.0, 100.0, 10.0);
            ed.auto(format!("fxEditor.{}.slider.mix", ed.fx), r.rect, "Mix");
            scale_edit(ui, ed, &["wet", "dry"], both, at, &r);
            let mut v = ed.v("wet");
            let r2 = ui
                .scope(|ui| {
                    ui.visuals_mut().override_text_color = Some(READOUT);
                    ui.add_sized([50.0, 18.0], egui::DragValue::new(&mut v).range(0.0..=100.0).max_decimals(0).suffix(" %"))
                })
                .inner;
            ed.auto(format!("fxEditor.{}.param.mix", ed.fx), r2.rect, "Mix");
            if r2.dragged() {
                ed.drafts.insert("wet".into(), v);
                ed.drafts.insert("dry".into(), 100.0 - v);
            }
            if r2.drag_stopped() {
                ed.release(ui, &["wet", "dry"]);
            } else if r2.changed() && !r2.dragged() {
                ed.commit("wet", v);
                ed.commit("dry", 100.0 - v);
            }
        });
    });
}

/// A row of Reverb Settings: its name, a scale across numbered every `step`, its number.
fn scale_row(ui: &mut egui::Ui, ed: &mut Ed, pid: &str, label: &str, (lo, hi, step): (f64, f64, f64), suffix: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(96.0, 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(label).color(ed.t.text_dim));
        });
        let (r, resp) = ui.allocate_exact_size(vec2(230.0, 28.0), Sense::click_and_drag());
        let (left, right, y) = (r.min.x + 7.0, r.max.x - 10.0, r.max.y - 8.0);
        let span = (hi - lo).max(1e-9);
        let x = |v: f64| left + ((v.clamp(lo, hi) - lo) / span) as f32 * (right - left);
        let p = ui.painter();
        p.line_segment([pos2(left, y), pos2(right, y)], Stroke::new(1.0, ed.t.plot_grid));
        // numbers at the round values, the first one being the scale's own start
        let mut mark = lo;
        while mark <= hi + 1e-9 {
            p.line_segment([pos2(x(mark), y - 6.0), pos2(x(mark), y - 1.0)], Stroke::new(1.0, ed.t.text_faint));
            p.text(pos2(x(mark), y - 7.0), Align2::CENTER_BOTTOM, format!("{mark:.0}"), Tokens::ui(8.5), ed.t.text_faint);
            mark += step;
        }
        let ring = if resp.hovered() || resp.dragged() { READOUT } else { ed.t.text };
        p.circle(pos2(x(ed.v(pid)), y), 5.0, ed.t.plot_bg, Stroke::new(1.8, ring));
        let at = resp.interact_pointer_pos().map(|at| (lo + f64::from((at.x - left) / (right - left)).clamp(0.0, 1.0) * span).round());
        ed.auto(format!("fxEditor.{}.slider.{pid}", ed.fx), r, label);
        scale_edit(ui, ed, &[pid], |v| vec![v], at, &resp);
        field(ui, ed, pid, 0, suffix, 56.0);
    });
}

/// Peak meters of the clip's channels, -60 to 0 dB.
fn meters(ui: &mut egui::Ui, ed: &mut Ed, id: &str, peaks: [f32; 6]) {
    let names = filmcraft_audio_dsp::channels::Layout::from_channels(ed.channels).names();
    let step = 17.0;
    let (r, _) = ui.allocate_exact_size(vec2(step * names.len() as f32 + 4.0, FADER_H + 18.0), Sense::hover());
    let p = ui.painter();
    let (top, bottom) = (r.min.y + 16.0, r.max.y - 2.0);
    for ((i, name), peak) in names.iter().enumerate().zip(peaks) {
        let x = r.min.x + 2.0 + step * (i as f32 + 0.5);
        p.text(pos2(x, r.min.y), Align2::CENTER_TOP, *name, Tokens::ui(8.5), ed.t.text_dim);
        let bar = Rect::from_min_max(pos2(x - 3.0, top), pos2(x + 3.0, bottom));
        p.rect_filled(bar, 0.0, ed.t.plot_bg);
        let db = 20.0 * peak.max(1e-6).log10();
        let lit = ((db + 60.0) / 60.0).clamp(0.0, 1.0) * bar.height();
        for (from, to, colour) in [
            (0.0, 0.8, Color32::from_rgb(0x3f, 0xc0, 0x5a)),
            (0.8, 0.95, Color32::from_rgb(0xe8, 0xd0, 0x4a)),
            (0.95, 1.0, Color32::from_rgb(0xe0, 0x4a, 0x3a)),
        ] {
            let (from, to) = (from * bar.height(), (to * bar.height()).min(lit));
            if to > from {
                p.rect_filled(Rect::from_min_max(pos2(bar.min.x, bottom - to), pos2(bar.max.x, bottom - from)), 0.0, colour);
            }
        }
        p.rect_filled(Rect::from_min_max(pos2(bar.min.x, bottom - 2.0), pos2(bar.max.x, bottom)), 0.0, Color32::from_rgb(0xe8, 0xd0, 0x4a));
    }
    ed.auto(format!("fxEditor.{}.meters.{id}", ed.fx), r, id);
}

pub(super) fn surround_reverb(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let dim = ed.t.text_dim;
    let heard = ed.levels.unwrap_or_default();
    ui.horizontal_top(|ui| {
        box_of(ui, dim, tl!("Input"), 212.0, |ui| {
            ui.horizontal_top(|ui| {
                scale_fader(ui, ed, "center_input", tl!("Center:"), (0.0, 100.0, 10.0), 0, " %");
                scale_fader(ui, ed, "lfe_input", tl!("LFE:"), (0.0, 100.0, 10.0), 0, " %");
                meters(ui, ed, "input", heard.input);
            });
        });
        ui.add_space(6.0);
        box_of(ui, dim, tl!("Reverb Settings"), 404.0, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(96.0, 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(tl!("Impulse:")).color(ed.t.text_dim));
                });
                choice(ui, ed, "impulse", 196.0);
                // (a room of your own is a Convolution Reverb's job)
                ui.add_enabled(false, egui::Button::new(tl!("Load…"))).on_disabled_hover_text(tl!("Use Convolution Reverb to load an impulse of your own"));
            });
            scale_row(ui, ed, "room_size", tl!("Room Size:"), (10.0, 100.0, 10.0), " %");
            scale_row(ui, ed, "damping_lf", tl!("Damping LF:"), (10.0, 100.0, 10.0), " %");
            scale_row(ui, ed, "damping", tl!("Damping HF:"), (10.0, 100.0, 10.0), " %");
            scale_row(ui, ed, "predelay", tl!("Pre-Delay:"), (0.0, 100.0, 20.0), " ms");
            scale_row(ui, ed, "width", tl!("Front Width:"), (0.0, 300.0, 50.0), " %");
            scale_row(ui, ed, "surround_width", tl!("Surround Width:"), (0.0, 300.0, 50.0), " %");
        });
        ui.add_space(6.0);
        box_of(ui, dim, tl!("Output"), 368.0, |ui| {
            ui.horizontal_top(|ui| {
                scale_fader(ui, ed, "center_wet", tl!("C Wet Level:"), (0.0, 100.0, 10.0), 0, " %");
                scale_fader(ui, ed, "lr_balance", tl!("L/R Bal:"), (-100.0, 100.0, 20.0), 0, " %");
                scale_fader(ui, ed, "fb_balance", tl!("F/B Bal:"), (-100.0, 100.0, 20.0), 0, " %");
                mix_fader(ui, ed);
                scale_fader(ui, ed, "gain", tl!("Gain:"), (-18.0, 18.0, 6.0), 1, " dB");
                meters(ui, ed, "output", heard.output);
            });
        });
    });
    ui.add_space(2.0);
    let names = filmcraft_audio_dsp::channels::Layout::from_channels(ed.channels).names().join(", ");
    ui.label(egui::RichText::new(tlf!("In: {channels} | Out: {channels}", channels = names)).color(ed.t.text_dim).size(11.0));
    if ed.channels < 6 {
        ui.label(
            egui::RichText::new(tl!("The centre, LFE and surround controls act on 5.1 clips; a stereo clip has none of those channels."))
                .color(ed.t.text_faint)
                .size(11.0),
        );
    }
}

// ------------------------------------------------------------------------------------------ Studio Reverb

/// The longest tail the Decay setting gives (s), and the time the plot spans.
const TAIL_MAX: f64 = 9.0;
const PLOT_SECONDS: f64 = 10.0;

/// Decay is kept as a percentage: 0 % is a tail of 0.3 s, 100 % one of 9 s.
fn decay_seconds(pct: f64) -> f64 {
    0.3 * 30f64.powf(pct / 100.0)
}

fn decay_pct(seconds: f64) -> f64 {
    100.0 * (seconds.max(0.3) / 0.3).ln() / 30f64.ln()
}

/// The plot of a tail: seconds across, decibels down.
fn time_frame(ui: &mut egui::Ui, ed: &Ed, size: egui::Vec2, bottom: f64, step: f64) -> Rect {
    let (full, _) = ui.allocate_exact_size(size, Sense::hover());
    let r = Rect::from_min_max(full.min, pos2(full.max.x - 44.0, full.max.y - 18.0));
    let (p, t) = (ui.painter_at(full), &ed.t);
    p.rect_filled(r, 2.0, t.plot_bg);
    for s in 0..=PLOT_SECONDS as i32 {
        let x = r.min.x + r.width() * (f64::from(s) / PLOT_SECONDS) as f32;
        p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], Stroke::new(1.0, t.plot_grid));
        p.text(pos2(x, r.max.y + 2.0), if s == 0 { Align2::LEFT_TOP } else { Align2::CENTER_TOP }, format!("{s}"), Tokens::ui(9.5), t.text_faint);
    }
    let mut d = 0.0;
    while d >= bottom - 1e-9 {
        let y = y_db(d, r, 0.0, bottom);
        p.line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], Stroke::new(1.0, if d == 0.0 { t.plot_axis } else { t.plot_grid }));
        p.text(pos2(r.max.x + 4.0, y), Align2::LEFT_CENTER, format!("{d:.0}"), Tokens::ui(9.5), t.text_faint);
        d -= step;
    }
    p.text(pos2(r.max.x + 4.0, r.min.y - 1.0), Align2::LEFT_BOTTOM, "dB", Tokens::ui(9.5), t.text_faint);
    r
}

fn x_of_time(t: f64, r: Rect) -> f32 {
    r.min.x + r.width() * (t / PLOT_SECONDS).clamp(0.0, 1.0) as f32
}

fn time_of_x(x: f32, r: Rect) -> f64 {
    f64::from(((x - r.min.x) / r.width()).clamp(0.0, 1.0)) * PLOT_SECONDS
}

/// A small white square to drag, with its automation id; returns its response.
fn handle(ui: &mut egui::Ui, ed: &mut Ed, plot: Rect, c: Pos2, name: &str) -> egui::Response {
    let hr = Rect::from_center_size(c, vec2(14.0, 14.0));
    let resp = ui.interact(hr, egui::Id::unique(("fx-handle", name, ed.target.clone())), Sense::click_and_drag());
    ui.painter_at(plot.expand(8.0)).rect_filled(Rect::from_center_size(c, vec2(7.0, 7.0)), 0.0, Color32::WHITE);
    ed.auto(format!("fxEditor.{}.node.{name}", ed.fx), hr, name);
    resp
}

pub(super) fn studio_reverb(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let bottom = -60.0;
    let r = time_frame(ui, ed, vec2(560.0, 210.0), bottom, 10.0);
    ed.auto(format!("fxEditor.{}.plot", ed.fx), r, "Tail");
    let (pre, rt) = (ed.v("predelay") / 1000.0, decay_seconds(ed.v("decay")).min(TAIL_MAX));
    let (start, end) = (pos2(x_of_time(pre, r), y_db(0.0, r, 0.0, bottom)), pos2(x_of_time(pre + rt, r), y_db(bottom, r, 0.0, bottom)));
    {
        let p = ui.painter_at(r);
        // the sound going in, then the tail: silent for the pre-delay, then falling 60 dB over the decay time
        let x0 = x_of_time(0.0, r);
        p.line_segment([pos2(x0 + 1.0, r.min.y), pos2(x0 + 1.0, r.max.y)], Stroke::new(1.2, ed.t.text_faint));
        p.add(egui::Shape::convex_polygon(vec![start, end, pos2(start.x, r.max.y)], Color32::from_rgba_unmultiplied(0x4d, 0xa3, 0xff, 40), Stroke::NONE));
        p.line_segment([start, end], Stroke::new(1.6, READOUT));
    }
    // the handle at the start of the tail sets the pre-delay; the one where it has fallen 60 dB sets the decay
    let a = handle(ui, ed, r, start, "predelay");
    let d = handle(ui, ed, r, end, "decay");
    if a.dragged()
        && let Some(pos) = a.interact_pointer_pos()
    {
        let (lo, hi, _) = ed.range("predelay");
        ed.drafts.insert("predelay".into(), (time_of_x(pos.x, r) * 1000.0).round().clamp(lo, hi));
    }
    if a.drag_stopped() {
        ed.release(ui, &["predelay"]);
    }
    if d.dragged()
        && let Some(pos) = d.interact_pointer_pos()
    {
        let (lo, hi, _) = ed.range("decay");
        ed.drafts.insert("decay".into(), decay_pct(time_of_x(pos.x, r) - pre).round().clamp(lo, hi));
    }
    if d.drag_stopped() {
        ed.release(ui, &["decay"]);
    }
    ui.add_space(6.0);
    let dim = ed.t.text_dim;
    ui.horizontal_top(|ui| {
        panel(ui, dim, tl!("Reverb"), |ui| {
            ui.set_width(440.0);
            row(ui, ed, "room", tl!("Room Size:"), 0, " %", 170.0, 170.0);
            row(ui, ed, "decay", tl!("Decay:"), 0, " %", 170.0, 170.0);
            row(ui, ed, "damping", tl!("High Frequency Damping:"), 0, " %", 170.0, 170.0);
            row(ui, ed, "predelay", tl!("Pre-Delay:"), 0, " ms", 170.0, 170.0);
        });
        ui.add_space(8.0);
        panel(ui, dim, tl!("Output"), |ui| {
            ui.horizontal(|ui| {
                fader(ui, ed, "dry", tl!("Dry"), 0, " %");
                fader(ui, ed, "wet", tl!("Wet"), 0, " %");
            });
        });
    });
}

// ----------------------------------------------------------------------------------------------- DeNoise

pub(super) fn denoise(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let (top, bottom) = (0.0, -40.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            let (r, _) = plot_frame(ui, ed, vec2(500.0, 220.0), top, bottom, 10.0);
            ed.auto(format!("fxEditor.{}.plot", ed.fx), r, "Reduction");
            let pts = curve(ed, r, top, bottom, &[]);
            if pts.len() > 1 {
                let p = ui.painter_at(r);
                let mut fill = pts.clone();
                fill.push(pos2(r.max.x, r.min.y));
                fill.push(pos2(r.min.x, r.min.y));
                p.add(egui::Shape::convex_polygon(fill, Color32::from_rgba_unmultiplied(0x4d, 0xa3, 0xff, 40), Stroke::NONE));
                p.add(egui::Shape::line(pts, Stroke::new(1.6, READOUT)));
            }
            // the handle on the line: down for more reduction (Amount 100 % is 40 dB)
            let c = pos2(r.center().x, y_db(-ed.v("amount") * 0.4, r, top, bottom));
            let h = handle(ui, ed, r, c, "amount");
            if h.dragged()
                && let Some(pos) = h.interact_pointer_pos()
            {
                let (lo, hi, _) = ed.range("amount");
                ed.drafts.insert("amount".into(), (-db_at(pos.y, r, top, bottom) / 0.4).round().clamp(lo, hi));
            }
            if h.drag_stopped() {
                ed.release(ui, &["amount"]);
            }
            ui.add_space(6.0);
            row(ui, ed, "amount", tl!("Amount:"), 0, " %", 130.0, 260.0);
            check(ui, ed, "noise_only", tl!("Output Noise Only:"));
        });
        ui.add_space(10.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(96.0);
            ui.vertical_centered(|ui| {
                slider(ui, ed, "gain", 170.0, true, true);
                field(ui, ed, "gain", 1, " dB", 66.0);
                ui.label(egui::RichText::new(tl!("Gain")).color(ed.t.text_faint));
            });
        });
    });
}

// -------------------------------------------------------------------------------------------- Pitch Shifter

/// The shift in semitones, cents included.
fn pitch_total(ed: &Ed) -> f64 {
    ed.v("semitones") + ed.v("cents") / 100.0
}

/// Sets the Semi-tones and Cents to a shift in semitones (the cents are what is left of a whole semitone).
fn set_pitch(ed: &mut Ed, total: f64) {
    let total = total.clamp(-12.0, 12.0);
    let st = total.round();
    ed.drafts.insert("semitones".into(), st);
    ed.drafts.insert("cents".into(), ((total - st) * 100.0).round().clamp(-100.0, 100.0));
}

pub(super) fn pitch_shifter(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    // the ruler: -12 to +12 semitones across, the shift marked on it
    let (r, resp) = ui.allocate_exact_size(vec2(560.0, 84.0), Sense::click_and_drag());
    ed.auto(format!("fxEditor.{}.ruler", ed.fx), r, "Pitch");
    let x_of_st = |st: f64| r.min.x + 12.0 + (r.width() - 24.0) * ((st + 12.0) / 24.0) as f32;
    {
        let (p, t) = (ui.painter_at(r), &ed.t);
        p.rect_filled(r, 2.0, t.plot_bg);
        for st in -12..=12 {
            let x = x_of_st(f64::from(st));
            let big = st % 12 == 0;
            let len = if big {
                34.0
            } else if st % 3 == 0 {
                24.0
            } else {
                14.0
            };
            p.line_segment([pos2(x, r.max.y - 18.0 - len), pos2(x, r.max.y - 18.0)], Stroke::new(1.0, if st == 0 { t.plot_axis } else { t.plot_grid }));
            if st % 3 == 0 {
                let label = if st > 0 { format!("+{st}") } else { format!("{st}") };
                p.text(pos2(x, r.max.y - 3.0), Align2::CENTER_BOTTOM, label, Tokens::ui(9.5), t.text_faint);
            }
        }
        let x = x_of_st(pitch_total(ed).clamp(-12.0, 12.0));
        p.line_segment([pos2(x, r.min.y + 16.0), pos2(x, r.max.y - 18.0)], Stroke::new(2.0, READOUT));
        p.add(egui::Shape::convex_polygon(vec![pos2(x - 6.0, r.min.y + 4.0), pos2(x + 6.0, r.min.y + 4.0), pos2(x, r.min.y + 16.0)], READOUT, Stroke::NONE));
        p.text(pos2(r.min.x + 8.0, r.min.y + 4.0), Align2::LEFT_TOP, "0.5×", Tokens::ui(9.5), t.text_faint);
        p.text(pos2(r.max.x - 8.0, r.min.y + 4.0), Align2::RIGHT_TOP, "2×", Tokens::ui(9.5), t.text_faint);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        set_pitch(ed, f64::from((pos.x - r.min.x - 12.0) / (r.width() - 24.0)) * 24.0 - 12.0);
        if resp.clicked() {
            ed.release(ui, &["semitones", "cents"]);
        }
    }
    if resp.drag_stopped() {
        ed.release(ui, &["semitones", "cents"]);
    }
    ui.add_space(6.0);
    row(ui, ed, "semitones", tl!("Semi-tones:"), 0, "", 100.0, 300.0);
    row(ui, ed, "cents", tl!("Cents:"), 0, "", 100.0, 300.0);
    // Ratio is the same shift as a multiple of the frequency: type it and the semitones and cents follow
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(100.0, 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(tl!("Ratio:")).color(ed.t.text_dim));
        });
        let mut ratio = 2f64.powf(pitch_total(ed) / 12.0);
        let r = ui
            .scope(|ui| {
                ui.visuals_mut().override_text_color = Some(READOUT);
                ui.add_sized([72.0, 18.0], egui::DragValue::new(&mut ratio).range(0.5..=2.0).speed(0.002).max_decimals(3))
            })
            .inner;
        ed.auto(format!("fxEditor.{}.param.ratio", ed.fx), r.rect, "Ratio");
        if r.changed() {
            set_pitch(ed, 12.0 * ratio.max(0.01).log2());
            if !r.dragged() {
                ed.release(ui, &["semitones", "cents"]);
            }
        }
        if r.drag_stopped() {
            ed.release(ui, &["semitones", "cents"]);
        }
    });
}
