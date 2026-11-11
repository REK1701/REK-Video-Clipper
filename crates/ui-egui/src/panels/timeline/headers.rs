use super::layout::Row;
use super::*;

/// A Premiere track-header button (patch / target): highlight-blue fill when on, full track height.
fn patch_button(ui: &mut egui::Ui, r: Rect, clip: Rect, label: &str, on: bool, show_off: bool, id: egui::Id, t: &Tokens) -> egui::Response {
    let resp = ui.interact(r.intersect(clip), id, Sense::click());
    let p = ui.painter().with_clip_rect(clip);
    if on {
        p.rect_filled(r, 2.0, t.track_target);
        p.text(r.center(), Align2::CENTER_CENTER, label, Tokens::semibold(10.0), Color32::from_rgb(0xeb, 0xeb, 0xeb));
    } else if show_off {
        if resp.hovered() {
            p.rect_filled(r, 2.0, t.hover);
        }
        p.text(r.center(), Align2::CENTER_CENTER, label, Tokens::semibold(10.0), t.text_dim);
    } else if resp.hovered() {
        p.rect_stroke(r, 2.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
    }
    resp
}

/// Draw only the visible track headers, including colour label, targeting, lock and header controls clipped to each row.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_headers(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, rows: &[Row], rect: Rect, vclip: Rect, aclip: Rect, t: &Tokens) {
    let hw = app.ui.timeline.header_w;
    let tg = app.session.targeting();
    let mut actions: Vec<(String, Value)> = Vec::new();
    // commands with a dialog of their own, which the menus open
    let mut dialogs: Vec<(String, Value)> = Vec::new();
    // right-click on the empty part of the header column (above the top video track, below the last
    // audio track) offers the dialogs; each track's header, made after it, keeps its own menu (#1117)
    let column = Rect::from_min_max(pos2(rect.min.x, vclip.min.y), pos2(rect.min.x + hw, aclip.max.y));
    let column_resp = ui.interact(column, egui::Id::unique("hdr-column-menu"), Sense::click());
    app.auto.add("timeline.tracks.column", column, "Track header column");
    column_resp.context_menu(|ui| {
        for (key, text, command) in [("addTracks", tl!("Add Tracks…"), "sequence.addTracks"), ("deleteTracks", tl!("Delete Tracks…"), "sequence.deleteTracks")]
        {
            let button = ui.add_enabled(app.session.is_enabled(command), egui::Button::new(text));
            app.auto.add(&format!("timeline.tracks.menu.{key}"), button.rect, text);
            if button.clicked() {
                dialogs.push((command.to_string(), json!({})));
                ui.close();
            }
        }
    });
    let mut vo_action = None;
    for r in rows {
        let Some(tr) = seq.track(r.track) else { continue };
        let clip_rect = if r.kind == TrackKind::Video { vclip } else { aclip };
        let hrect = Rect::from_min_max(pos2(rect.min.x, r.rect.min.y), pos2(rect.min.x + hw, r.rect.max.y));
        let visible = hrect.intersect(clip_rect);
        if visible.height() <= 0.0 {
            continue;
        }
        let p = ui.painter().with_clip_rect(visible);
        p.rect_filled(hrect, 0.0, t.tl_header_bg);
        // under every control of the header (they are made after it), so its right-click menu is
        // for the parts that are not one
        let hmenu = ui.interact(hrect.intersect(visible), egui::Id::unique(("trackMenu", r.track.0)), Sense::click());
        // 0. colour label (#1186): a tint over the header, and the strip at its left edge, which
        // opens the colour menu
        let strip = Rect::from_min_max(hrect.min, pos2(hrect.min.x + 9.0, hrect.max.y));
        if let Some(l) = tr.label {
            let c = label_color(app, l);
            p.rect_filled(hrect, 0.0, c.gamma_multiply(TRACK_HEADER_TINT));
            p.rect_filled(Rect::from_min_max(strip.min, pos2(strip.min.x + 5.0, strip.max.y)), 0.0, c);
        }
        let cresp = ui.interact(strip.intersect(visible), egui::Id::unique(("trackColor", r.track.0)), Sense::click()).on_hover_text(tl!("Track Color"));
        app.auto.add(&format!("timeline.track.{}{}.color", if r.kind == TrackKind::Video { "V" } else { "A" }, r.index + 1), strip, "Track Color");
        if cresp.hovered() && tr.label.is_none() {
            p.rect_filled(Rect::from_min_max(strip.min, pos2(strip.min.x + 5.0, strip.max.y)), 0.0, t.hover);
        }
        egui::Popup::menu(&cresp).show(|ui| {
            let prefix = format!("timeline.track.{}{}.color", if r.kind == TrackKind::Video { "V" } else { "A" }, r.index + 1);
            let none = ui.selectable_label(tr.label.is_none(), tl!("None"));
            app.auto.add(&format!("{prefix}.None"), none.rect, "None");
            if none.clicked() {
                actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "label": ""})));
                ui.close();
            }
            // the user's label names and colours, as in Edit ▸ Label
            let labels = app.session.prefs.labels.clone();
            for l in filmcraft_project::Label::ALL {
                if crate::menus::label_choice(ui, &mut app.auto, &labels, l, &prefix).clicked() {
                    actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "label": l.name()})));
                    ui.close();
                }
            }
        });
        p.line_segment([pos2(hrect.min.x, hrect.max.y - 0.5), pos2(hrect.max.x, hrect.max.y - 0.5)], Stroke::new(1.0, t.separator));
        if r.kind == TrackKind::Video && r.index + 1 == seq.video_tracks.len() {
            p.line_segment([pos2(hrect.min.x, hrect.min.y + 0.5), pos2(hrect.max.x, hrect.min.y + 0.5)], Stroke::new(1.0, t.separator));
        }
        let label = format!("{}{}", if r.kind == TrackKind::Video { "V" } else { "A" }, r.index + 1);
        let btn_rect = |x0: f32| Rect::from_min_max(pos2(hrect.min.x + x0, hrect.min.y + 1.0), pos2(hrect.min.x + x0 + 24.0, hrect.max.y - 2.0));
        // 1. source patch (absent when unpatched)
        let patched = if r.kind == TrackKind::Video { tg.video_dest == Some(r.track) } else { tg.audio_dest == Some(r.track) };
        let pr = btn_rect(13.0);
        app.auto.add(&format!("timeline.track.{label}.sourcePatch"), pr, "Source patch");
        let patch_tip = tl!("Source patch: the track new and pasted clips start on (pasted video goes up from it, pasted audio down)");
        if patch_button(ui, pr, visible, &label, patched, false, egui::Id::unique(("patch", r.track.0)), t).on_hover_text(patch_tip).clicked() {
            actions.push(("timeline.setTargeting".into(), json!({"track": r.track.0, "sourcePatch": !patched})));
        }
        // 2. track lock
        let small = |x: f32, y: f32| Rect::from_center_size(pos2(hrect.min.x + x, y), vec2(18.0, 18.0));
        let upper_y = hrect.min.y + (16.0f32).min(hrect.height() / 2.0);
        let lock_r = small(49.0, hrect.center().y);
        let lresp = crate::widgets::icon_toggle(
            ui,
            lock_r.intersect(visible),
            if tr.locked { Icon::Lock } else { Icon::Unlock },
            true,
            t,
            egui::Id::unique(("locked", r.track.0)),
            Some(if tr.locked { t.icon_active } else { t.text_dim }),
        );
        app.auto.add(&format!("timeline.track.{label}.locked"), lock_r, "Toggle Track Lock");
        if lresp.clicked() {
            actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "locked": !tr.locked})));
        }
        if tr.locked {
            // diagonal hatch over locked lanes is drawn by the lane painter; here a subtle tint
            p.rect_filled(Rect::from_min_max(pos2(hrect.max.x - 4.0, hrect.min.y), hrect.max), 0.0, t.pressed);
        }
        // 3. target
        let targeted = tg.targeted.contains(&r.track);
        let trr = btn_rect(61.0);
        app.auto.add(&format!("timeline.track.{label}.target"), trr, "Toggle track targeting");
        let target_tip =
            tl!("Track targeting: pasted clips start on the lowest targeted video track and the top-most targeted audio track when none is patched");
        if patch_button(ui, trr, visible, &label, targeted, true, egui::Id::unique(("target", r.track.0)), t).on_hover_text(target_tip).clicked() {
            actions.push(("timeline.setTargeting".into(), json!({"track": r.track.0, "targeted": !targeted})));
        }
        // 4. upper line icons
        let mut x = 102.0;
        let sr = small(x, upper_y);
        let sresp = crate::widgets::icon_toggle(
            ui,
            sr.intersect(visible),
            Icon::SyncLock,
            tr.sync_lock,
            t,
            egui::Id::unique(("syncLock", r.track.0)),
            Some(t.text_dim),
        );
        app.auto.add(&format!("timeline.track.{label}.syncLock"), sr, "Toggle Sync Lock");
        if sresp.clicked() {
            actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "syncLock": !tr.sync_lock})));
        }
        x += 24.0;
        if r.kind == TrackKind::Video {
            let er = small(x, upper_y);
            let eresp = crate::widgets::icon_toggle(
                ui,
                er.intersect(visible),
                if tr.enabled { Icon::Eye } else { Icon::EyeOff },
                true,
                t,
                egui::Id::unique(("enabled", r.track.0)),
                Some(t.text_dim),
            );
            app.auto.add(&format!("timeline.track.{label}.enabled"), er, "Toggle Track Output");
            if eresp.clicked() {
                actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "enabled": !tr.enabled})));
            }
        } else {
            let mr = Rect::from_center_size(pos2(hrect.min.x + x, upper_y), vec2(14.0, 14.0));
            let mresp = crate::widgets::letter_toggle(
                ui,
                mr.intersect(visible),
                "M",
                tr.muted,
                Color32::from_rgb(0x2d, 0x9d, 0x78),
                t,
                egui::Id::unique(("mute", r.track.0)),
            );
            app.auto.add(&format!("timeline.track.{label}.muted"), mr, "Mute Track");
            if mresp.clicked() {
                actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "muted": !tr.muted})));
            }
            let s2 = Rect::from_center_size(pos2(hrect.min.x + x + 20.0, upper_y), vec2(14.0, 14.0));
            let so = crate::widgets::letter_toggle(
                ui,
                s2.intersect(visible),
                "S",
                tr.solo,
                Color32::from_rgb(0xf0, 0xf0, 0x4f),
                t,
                egui::Id::unique(("solo", r.track.0)),
            );
            app.auto.add(&format!("timeline.track.{label}.solo"), s2, "Solo Track");
            if so.clicked() {
                actions.push(("timeline.setTrack".into(), json!({"track": r.track.0, "solo": !tr.solo})));
            }
            let vr = small(x + 42.0, upper_y);
            if let Some(a) = crate::panels::voiceover::header_button(app, ui, r.track, vr, visible, &label, t) {
                vo_action = Some(a);
            }
            let kr = small(x + 64.0, upper_y);
            crate::panels::timeline_automation::header_button(app, ui, seq, r, kr, visible, &label, t);
        }
        // 5. name on the lower line (or inline when short); double-click it, or right-click the header
        // ▸ Rename Track, to change it
        let name_at = if hrect.height() >= 40.0 { hrect.min.y + 34.0 } else { hrect.center().y };
        let name_rect = Rect::from_min_max(pos2(hrect.min.x + 92.0, name_at - 9.0), pos2(hrect.max.x - 4.0, name_at + 9.0));
        let renaming_here = app.tl.renaming_track.as_ref().is_some_and(|(id, ..)| *id == r.track);
        if renaming_here {
            if let Some((_, text, fresh)) = app.tl.renaming_track.as_mut() {
                let edit = egui::TextEdit::singleline(text).font(Tokens::ui(11.0)).desired_width(name_rect.width()).margin(vec2(2.0, 1.0));
                let resp = ui.put(name_rect, edit);
                app.auto.add(&format!("timeline.track.{label}.nameField"), name_rect, "Track name");
                if std::mem::take(fresh) {
                    resp.request_focus();
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()))));
                        state.store(ui.ctx(), resp.id);
                    }
                }
                let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if escape {
                    app.tl.renaming_track = None;
                } else if enter || resp.lost_focus() {
                    let name = text.clone();
                    app.tl.renaming_track = None;
                    actions.push(("timeline.renameTrack".into(), json!({"track": r.track.0, "name": name})));
                }
            }
        } else {
            if hrect.height() >= 40.0 {
                p.text(pos2(name_rect.min.x + 2.0, name_at), Align2::LEFT_CENTER, &tr.name, Tokens::ui(11.0), t.text_dim);
            }
            app.auto.add(&format!("timeline.track.{label}.name"), name_rect.intersect(visible), &tr.name);
        }
        // the menu of the whole header (the part over its lower right is the `hdr` widget below)
        let track_menu = |app: &mut FilmcraftApp, ui: &mut egui::Ui, actions: &mut Vec<(String, Value)>, dialogs: &mut Vec<(String, Value)>| {
            let rename = ui.button(tl!("Rename Track"));
            app.auto.add(&format!("timeline.track.{label}.menu.rename"), rename.rect, "Rename Track");
            if rename.clicked() {
                app.tl.renaming_track = Some((r.track, tr.name.clone(), true));
                ui.close();
            }
            ui.separator();
            // the tracks: one more of this kind just above (video) or below (audio) this one, with
            // this one's channel type, or by the dialogs of Sequence ▸ Add Tracks… / Delete Tracks…
            let video = r.kind == TrackKind::Video;
            let (key, after_key) = if video { ("video", "videoAfter") } else { ("audio", "audioAfter") };
            let add = ui.button(tl!("Add Track"));
            app.auto.add(&format!("timeline.track.{label}.menu.addTrack"), add.rect, "Add Track");
            if add.clicked() {
                let mut params = json!({ key: 1, after_key: r.index + 1 });
                if video {
                    params["audio"] = json!(0);
                } else {
                    params["video"] = json!(0);
                    params["audioType"] = json!(match tr.channels {
                        filmcraft_project::AudioChannels::Mono => "mono",
                        filmcraft_project::AudioChannels::Stereo => "stereo",
                        filmcraft_project::AudioChannels::Surround51 => "5.1",
                        filmcraft_project::AudioChannels::Adaptive => "adaptive",
                    });
                }
                actions.push(("sequence.addTracks".into(), params));
                ui.close();
            }
            if !video {
                // an audio track of a chosen type: Mono, Stereo, 5.1 or Adaptive
                ui.menu_button(tl!("Add Track As"), |ui| {
                    for (id, word) in [("mono", tl!("Mono")), ("stereo", tl!("Stereo")), ("5.1", "5.1"), ("adaptive", tl!("Adaptive"))] {
                        let b = ui.button(word);
                        app.auto.add(&format!("timeline.track.{label}.menu.addTrackAs.{id}"), b.rect, word);
                        if b.clicked() {
                            actions.push(("sequence.addTracks".into(), json!({"video": 0, "audio": 1, "audioAfter": r.index + 1, "audioType": id})));
                            ui.close();
                        }
                    }
                });
            }
            if !video {
                // the type of this track: a 5.1 sequence nested on a Stereo track only comes through as its stereo fold
                let menu = ui.menu_button(tl!("Track Type"), |ui| {
                    for (id, word, kind) in [
                        ("mono", tl!("Mono"), filmcraft_project::AudioChannels::Mono),
                        ("stereo", tl!("Stereo"), filmcraft_project::AudioChannels::Stereo),
                        ("5.1", "5.1", filmcraft_project::AudioChannels::Surround51),
                        ("adaptive", tl!("Adaptive"), filmcraft_project::AudioChannels::Adaptive),
                    ] {
                        let b = ui.add(egui::Button::new(word).selected(tr.channels == kind));
                        app.auto.add(&format!("timeline.track.{label}.menu.trackType.{id}"), b.rect, word);
                        if b.clicked() {
                            actions.push(("mixer.setStrip".into(), json!({"strip": r.track.0, "channels": id})));
                            ui.close();
                        }
                    }
                });
                app.auto.add(&format!("timeline.track.{label}.menu.trackType"), menu.response.rect, "Track Type");
            }
            let add_many = ui.button(tl!("Add Tracks…"));
            app.auto.add(&format!("timeline.track.{label}.menu.addTracks"), add_many.rect, "Add Tracks…");
            if add_many.clicked() {
                dialogs.push(("sequence.addTracks".into(), json!({})));
                ui.close();
            }
            let spare = seq.tracks(r.kind).len() > 1;
            let delete = ui.add_enabled(spare, egui::Button::new(tl!("Delete Track")));
            app.auto.add(&format!("timeline.track.{label}.menu.deleteTrack"), delete.rect, "Delete Track");
            if delete.clicked() {
                actions.push(("sequence.deleteTracks".into(), json!({ key: r.track.0 })));
                ui.close();
            }
            let delete_many = ui.button(tl!("Delete Tracks…"));
            app.auto.add(&format!("timeline.track.{label}.menu.deleteTracks"), delete_many.rect, "Delete Tracks…");
            if delete_many.clicked() {
                dialogs.push(("sequence.deleteTracks".into(), json!({})));
                ui.close();
            }
        };
        // a right-click anywhere on the header opens its menu, even over its buttons, which take
        // only the click (#1117)
        let mut menu = egui::Popup::context_menu(&hmenu);
        // a header button with its own menu (the voiceover mic) keeps its right-click
        if ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(visible) && !egui::Popup::is_any_open(ui.ctx()) {
            menu = menu.open_memory(egui::SetOpenCommand::Bool(true));
        }
        menu.show(|ui| track_menu(app, ui, &mut actions, &mut dialogs));
        // an audio track says what it is: Mono / Stereo / 5.1 / Adaptive
        if r.kind == TrackKind::Audio && hrect.height() >= 54.0 {
            let (word, tip) = match tr.channels {
                filmcraft_project::AudioChannels::Mono => ("Mono", "Mono track: takes mono clips"),
                filmcraft_project::AudioChannels::Stereo => ("Stereo", "Stereo (standard) track: takes mono and stereo clips"),
                filmcraft_project::AudioChannels::Surround51 => ("5.1", "5.1 track: takes 5.1 clips (six channels)"),
                filmcraft_project::AudioChannels::Adaptive => ("Adaptive", "Adaptive track: takes any clip"),
            };
            let chip = Rect::from_min_size(pos2(hrect.min.x + 93.0, hrect.min.y + 44.0), vec2(word.len() as f32 * 6.0 + 14.0, 15.0));
            if chip.max.x < hrect.max.x - 2.0 && chip.max.y < hrect.max.y - 1.0 {
                p.rect_filled(chip, 7.5, t.btn_fill);
                p.text(chip.center(), Align2::CENTER_CENTER, word, Tokens::ui(9.5), t.btn_text);
                app.auto.add(&format!("timeline.track.{label}.type"), chip, tip);
            }
        }
        // resize track height by dragging the header's bottom edge, or the outer edge of the top video
        // track or the last audio track, which also reaches into the empty space past it
        let header_column = Rect::from_min_max(pos2(hrect.min.x, clip_rect.min.y), pos2(hrect.max.x, clip_rect.max.y));
        let last_audio = r.kind == TrackKind::Audio && r.index + 1 == seq.audio_tracks.len();
        let bottom = Rect::from_min_max(pos2(hrect.min.x, hrect.max.y - 3.0), pos2(hrect.max.x, hrect.max.y + 2.0));
        let top = (r.kind == TrackKind::Video && r.index + 1 == seq.video_tracks.len())
            .then(|| ("resizeTop", Rect::from_min_max(pos2(hrect.min.x, hrect.min.y - 2.0), pos2(hrect.max.x, hrect.min.y + 3.0)).intersect(header_column)));
        for (name, edge) in std::iter::once(("resize", bottom.intersect(if last_audio { header_column } else { visible }))).chain(top) {
            if edge.height() <= 0.0 {
                continue;
            }
            app.auto.add(&format!("timeline.track.{label}.{name}"), edge, "Drag to change the track height");
            let eresp = ui.interact(edge, egui::Id::unique(("trackh", name, r.track.0)), Sense::drag());
            if eresp.hovered() || eresp.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            if eresp.dragged() {
                // Every track of a kind has the one height, so the edge grabbed moves by the height's
                // change times the number of tracks between it and the divider. Divide the pointer's
                // movement by that, so the edge follows the pointer.
                let between = match (r.kind, name) {
                    (TrackKind::Video, "resizeTop") => seq.video_tracks.len(),
                    (TrackKind::Video, _) => r.index,
                    (_, _) => r.index + 1,
                };
                let d = eresp.drag_delta().y * if r.kind == TrackKind::Video { -1.0 } else { 1.0 } / between.max(1) as f32;
                let h = if r.kind == TrackKind::Video { &mut app.ui.timeline.video_track_h } else { &mut app.ui.timeline.audio_track_h };
                *h = (*h + d).clamp(22.0, 220.0);
            }
        }
        let resp = ui.interact(
            Rect::from_min_max(pos2(hrect.min.x + 90.0, hrect.min.y + 26.0), hrect.max).intersect(visible),
            egui::Id::unique(("hdr", r.track.0)),
            Sense::click(),
        );
        if resp.double_clicked() {
            if resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())).is_some_and(|pos| name_rect.contains(pos)) {
                // on the name: change it (elsewhere on the header, the track's height toggles)
                app.tl.renaming_track = Some((r.track, tr.name.clone(), true));
            } else {
                let h = if r.kind == TrackKind::Video { &mut app.ui.timeline.video_track_h } else { &mut app.ui.timeline.audio_track_h };
                *h = if *h < 50.0 { 64.0 } else { 30.0 };
            }
        }
    }
    // column separator
    ui.painter().line_segment([pos2(rect.min.x + hw - 0.5, vclip.min.y), pos2(rect.min.x + hw - 0.5, aclip.max.y + MASTER_H)], Stroke::new(1.0, t.separator));
    for (cmd, params) in actions {
        if let Err(e) = app.session.execute(&cmd, params) {
            app.ui.status = e.to_string();
        }
    }
    // Add Tracks… / Delete Tracks… open their dialogs, which only the menu layer can do
    for (cmd, params) in dialogs {
        if let Err(e) = crate::menus::invoke(app, ui.ctx(), &cmd, params) {
            app.ui.status = e;
        }
    }
    if let Some(a) = vo_action {
        crate::panels::voiceover::run(app, &ui.ctx().clone(), a);
    }
}
