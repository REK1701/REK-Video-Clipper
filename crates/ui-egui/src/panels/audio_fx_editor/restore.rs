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
//! Every window starts with a power switch (the effect on or off) and the Presets menu (the default settings).

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::ParamKind;
use serde_json::json;

use super::{Ed, F_MAX, F_MIN, FxTarget, fx_of, x_of};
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
        let mut reset = false;
        let r = craft_ui::ComboBox::from_id_salt(("fx-presets", ed.fx)).width(220.0).selected_text(tl!("(Default)")).show_ui(ui, |ui| {
            if matches!(ed.target, FxTarget::Clip { .. }) && ui.selectable_label(false, tl!("(Default)")).clicked() {
                reset = true;
            }
        });
        ed.auto(format!("fxEditor.{}.presets", ed.fx), r.response.rect, "Presets");
        if reset && let FxTarget::Clip { clip, index } = ed.target {
            ed.acts.push(("effects.reset".to_string(), json!({"clip": clip, "index": index})));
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

fn panel(ui: &mut egui::Ui, title_color: Color32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(title).color(title_color));
        egui::Frame::group(ui.style()).show(ui, body);
    });
}

pub(super) fn surround_reverb(ui: &mut egui::Ui, ed: &mut Ed) {
    header(ui, ed);
    let dim = ed.t.text_dim;
    ui.horizontal_top(|ui| {
        // Input
        panel(ui, dim, tl!("Input"), |ui| {
            ui.horizontal(|ui| {
                fader(ui, ed, "center_input", tl!("Center"), 0, " %");
                fader(ui, ed, "lfe_input", tl!("LFE"), 0, " %");
            });
        });
        ui.add_space(8.0);
        // Reverb Settings
        panel(ui, dim, tl!("Reverb Settings"), |ui| {
            ui.set_width(430.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(tl!("Impulse:")).color(ed.t.text_dim));
                choice(ui, ed, "impulse", 170.0);
                // (a room of your own is a Convolution Reverb's job)
                ui.add_enabled(false, egui::Button::new(tl!("Load…"))).on_disabled_hover_text(tl!("Use Convolution Reverb to load an impulse of your own"));
            });
            ui.add_space(4.0);
            row(ui, ed, "room_size", tl!("Room Size:"), 0, " %", 100.0, 190.0);
            row(ui, ed, "damping_lf", tl!("Damping LF:"), 0, " %", 100.0, 190.0);
            row(ui, ed, "damping", tl!("Damping HF:"), 0, " %", 100.0, 190.0);
            row(ui, ed, "predelay", tl!("Pre-Delay:"), 0, " ms", 100.0, 190.0);
            row(ui, ed, "width", tl!("Front Width:"), 0, " %", 100.0, 190.0);
            row(ui, ed, "surround_width", tl!("Surround Width:"), 0, " %", 100.0, 190.0);
        });
        ui.add_space(8.0);
        // Output
        panel(ui, dim, tl!("Output"), |ui| {
            ui.horizontal(|ui| {
                fader(ui, ed, "center_wet", tl!("C Wet Level"), 0, " %");
                fader(ui, ed, "lr_balance", tl!("L/R Bal"), 0, " %");
                fader(ui, ed, "fb_balance", tl!("F/B Bal"), 0, " %");
                mix_fader(ui, ed);
                fader(ui, ed, "gain", tl!("Gain"), 1, " dB");
            });
        });
    });
    ui.add_space(2.0);
    ui.label(
        egui::RichText::new(tl!("The centre, LFE and surround controls act on 5.1 clips; a stereo clip has none of those channels."))
            .color(ed.t.text_faint)
            .size(11.0),
    );
}

/// Mix is one fader over the two levels the effect keeps: the wet level is the mix and the dry level is what is left.
fn mix_fader(ui: &mut egui::Ui, ed: &mut Ed) {
    ui.vertical(|ui| {
        ui.set_width(58.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(tl!("Mix")).color(ed.t.text_dim));
            let mut v = ed.v("wet");
            let r = ui
                .scope(|ui| {
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(egui::Slider::new(&mut v, 0.0..=100.0).show_value(false).vertical().trailing_fill(false))
                })
                .inner;
            ed.auto(format!("fxEditor.{}.slider.mix", ed.fx), r.rect, "Mix");
            let r2 = ui
                .scope(|ui| {
                    ui.visuals_mut().override_text_color = Some(READOUT);
                    ui.add_sized([52.0, 18.0], egui::DragValue::new(&mut v).range(0.0..=100.0).max_decimals(0).suffix(" %"))
                })
                .inner;
            ed.auto(format!("fxEditor.{}.param.mix", ed.fx), r2.rect, "Mix");
            let moved = r.dragged() || r2.dragged();
            if moved {
                ed.drafts.insert("wet".into(), v);
                ed.drafts.insert("dry".into(), 100.0 - v);
            }
            if r.drag_stopped() || r2.drag_stopped() {
                ed.release(ui, &["wet", "dry"]);
            } else if (r.changed() || r2.changed()) && !moved {
                ed.commit("wet", v);
                ed.commit("dry", 100.0 - v);
            }
        });
    });
}
