use super::*;

pub(super) fn sp(a: &Affine, x: f32, y: f32) -> Pos2 {
    let v = a.apply(Vec2::new(x as f64, y as f64));
    pos2(v.x as f32, v.y as f32)
}

pub(super) fn screen_scale(a: &Affine) -> f32 {
    (a.a * a.d - a.b * a.c).abs().sqrt() as f32
}

/// Layers of the graphic clips visible at the playhead, front-most first. A layer whose
/// visibility is off is not in the picture, so it has no box and cannot be clicked either.
/// Sequence pixels → screen points on the monitor picture `pic`. The picture shows the frame at its
/// display aspect, so with non-square sequence pixels the two axes scale differently.
pub(crate) fn frame_to_screen(pic: Rect, frame: (u32, u32)) -> Affine {
    let (kx, ky) = (pic.width() as f64 / frame.0.max(1) as f64, pic.height() as f64 / frame.1.max(1) as f64);
    Affine::translate(pic.min.x as f64, pic.min.y as f64).then_apply(&Affine::scale(kx, ky))
}

pub fn visible_layers(app: &FilmcraftApp, pic: Rect, frame: (u32, u32)) -> Vec<LayerView> {
    // On the Program monitor a title is one layer like any other: its objects are not there to grab, only the Title Designer
    // edits them ([`FilmcraftApp::gfx_authored`]).
    if !objects_editable(app) {
        return Vec::new();
    }
    let Some(seq) = app.session.active_sequence() else { return Vec::new() };
    let t = app.session.playhead();
    let screen = frame_to_screen(pic, frame);
    let mut out = Vec::new();
    for tr in seq.video_tracks.iter().rev() {
        if !tr.enabled && !app.gfx_authored {
            continue;
        }
        let Some(it) = tr.item_at(t) else { continue };
        if !it.enabled && !app.gfx_authored {
            continue;
        }
        let Some(ItemKind::Graphic { width, height, .. }) = app.session.project.item(it.item).map(|p| &p.kind) else { continue };
        let size = (*width, *height);
        let mt = it.source_time_at(t);
        let base = screen.then_apply(&clip_motion(app, seq, it, size, mt));
        let idx = layer_indices(&it.effects);
        for (li, &ei) in idx.iter().enumerate().rev() {
            // (the designer lays a title out at where its layers start: the picture it draws has them there too)
            // (a title with 3D text is the exception: it is shown at the designer's own time)
            let layer_time = if app.gfx_authored && !filmcraft_project::graphic::three_d::is_3d(&it.effects) { filmcraft_time::Tick::ZERO } else { mt };
            if let Some(spec) = eval_layer(&it.effects[ei], layer_time, size).filter(|s| s.enabled) {
                let local = layer_local_bounds(&spec);
                out.push(LayerView { clip: it.id, layer: li, to_screen: base.then_apply(&layer_matrix(&spec)), canvas_to_screen: base, spec, local });
            }
        }
    }
    out
}

/// Screen → graphic-canvas mapping for new layers: the selected graphic clip under the playhead
/// (its Motion applies), else the sequence frame.
pub(super) fn canvas_target(app: &FilmcraftApp, pic: Rect, frame: (u32, u32)) -> (Option<ClipId>, Affine) {
    // (a new text or shape made on the Program monitor is a title of its own, not an object added inside the selected one)
    if !objects_editable(app) {
        return (None, frame_to_screen(pic, frame));
    }
    let screen = frame_to_screen(pic, frame);
    let t = app.session.playhead();
    if let Some((c, it)) = selected_graphic(app)
        && it.range().contains(t)
        && let Some(seq) = app.session.active_sequence()
        && let Some(ItemKind::Graphic { width, height, .. }) = app.session.project.item(it.item).map(|p| &p.kind)
    {
        let m = screen.then_apply(&clip_motion(app, seq, &it, (*width, *height), it.source_time_at(t)));
        return (Some(c), m);
    }
    (None, screen)
}

pub(super) fn to_canvas(m: &Affine, p: Pos2) -> Vec2 {
    m.inverse().map(|i| i.apply(Vec2::new(p.x as f64, p.y as f64))).unwrap_or_default()
}

/// The layer's anchor point on screen.
pub(super) fn anchor_screen(v: &LayerView) -> Pos2 {
    sp(&v.to_screen, v.spec.transform.anchor.x as f32, v.spec.transform.anchor.y as f32)
}

/// A screen offset in the units `m` maps to the screen (its translation left out).
pub(crate) fn unscale(m: &Affine, off: egui::Vec2) -> Vec2 {
    Affine { e: 0.0, f: 0.0, ..*m }.inverse().map(|i| i.apply(Vec2::new(off.x as f64, off.y as f64))).unwrap_or_default()
}

/// Where a title clip's canvas sits in the sequence frame: through the clip's Motion, as on the Timeline, or, while the Title
/// Designer draws ([`FilmcraftApp::gfx_authored`]), as authored, untouched by the clip's Motion.
fn clip_motion(app: &FilmcraftApp, seq: &filmcraft_project::Sequence, it: &TrackItem, size: (u32, u32), mt: filmcraft_time::Tick) -> Affine {
    if app.gfx_authored {
        let a = authored_clip(it, (seq.settings.width, seq.settings.height), size);
        filmcraft_render::motion_matrix(seq, &a, size, None, mt)
    } else {
        filmcraft_render::motion_matrix(seq, it, size, None, mt)
    }
}

/// A title clip as the Title Designer shows it: on and at full strength, with the standard Motion and Opacity of an untouched
/// clip and none of the effects added to it. What the clip is given on the Timeline (moved, scaled, faded, blurred) is the
/// timeline's business; the designer edits the title itself.
pub(crate) fn authored_clip(it: &TrackItem, frame: (u32, u32), size: (u32, u32)) -> TrackItem {
    let mut c = it.clone();
    c.enabled = true;
    c.scale_to_frame = false;
    c.effects.retain(|e| filmcraft_project::graphic::is_layer(e) || matches!(e.effect.as_str(), "motion" | "opacity" | "time_remap"));
    for e in &mut c.effects {
        if matches!(e.effect.as_str(), "motion" | "opacity")
            && let Some(def) = filmcraft_project::find_effect(&e.effect)
        {
            let mut fresh = def.instance();
            filmcraft_project::resolve_auto_points(&mut fresh, frame, size);
            *e = fresh;
        }
    }
    c
}

/// Whether the objects inside a title can be picked and edited where the overlay is drawn: only in the Title Designer (on the
/// Program monitor a title is one layer, moved and scaled as a whole by its Motion).
pub(crate) fn objects_editable(app: &FilmcraftApp) -> bool {
    app.gfx_authored
}
