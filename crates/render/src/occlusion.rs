//! Tracks a frame never shows.
//!
//! A video track whose clip covers the whole frame with an opaque picture, blending Normal at 100 %, hides every track
//! below it. Those tracks are not decoded and not drawn: with four full-frame cameras stacked in a multi-camera edit, a frame
//! costs one decode, not four. The test is conservative (when in doubt, the layer is drawn), so the picture is the one the
//! full composite would give.
//!
//! A clip covers the frame when it is enabled, is not in a transition at that time, blends Normal at full opacity with no
//! opacity masks, carries no effect but colour corrections that leave the alpha alone, has a picture with no alpha channel
//! (or is a nested sequence that itself covers its frame), and is placed so that its picture reaches past every edge.

use filmcraft_media::{Generator, MediaKind};
use filmcraft_project::{ItemKind, MediaClip, MediaRef, Project, Sequence, Track, TrackItem};
use filmcraft_time::Tick;

use crate::{Blend, MAX_NEST_DEPTH, RenderOptions, motion_matrix, opacity_blend, source_par, source_size};

/// Codecs whose pictures never have an alpha channel (the start of the codec label).
const OPAQUE_CODECS: &[&str] = &["H.264", "HEVC", "MPEG-2", "Apple ProRes 422"];

/// The effects that change colours only and keep every pixel's alpha, so a clip carrying them still covers the frame.
const COLOUR_ONLY: &[&str] = &["lumetri", "brightness_contrast", "tint", "asc_cdl", "video_limiter"];

/// Index of the highest video track of `seq` at `t` that covers the whole frame; the tracks below it show nothing. 0 when no
/// track covers it (every track is drawn).
pub(crate) fn first_visible_track(project: &Project, seq: &Sequence, t: Tick, opts: RenderOptions) -> usize {
    covering_track(project, seq, t, opts, 0).unwrap_or(0)
}

/// The highest track of `seq` at `t` that covers its whole frame.
fn covering_track(project: &Project, seq: &Sequence, t: Tick, opts: RenderOptions, depth: u32) -> Option<usize> {
    seq.video_tracks.iter().enumerate().rev().find(|(_, tr)| covers(project, seq, tr, t, opts, depth)).map(|(i, _)| i)
}

fn covers(project: &Project, seq: &Sequence, track: &Track, t: Tick, opts: RenderOptions, depth: u32) -> bool {
    if !track.enabled || track.transitions.iter().any(|x| x.range().contains(t)) {
        return false;
    }
    let Some(item) = track.item_at(t).filter(|i| i.enabled) else { return false };
    item_covers(project, seq, item, t, opts, depth)
}

fn item_covers(project: &Project, seq: &Sequence, item: &TrackItem, t: Tick, opts: RenderOptions, depth: u32) -> bool {
    let Some(pi) = project.item(item.item) else { return false };
    let mt = item.effect_time_at(t);
    let (opacity, blend) = opacity_blend(item, mt);
    if opacity < 1.0 - 1e-6 || blend != Blend::Normal || item.has_opacity_masks() {
        return false;
    }
    // (effects that are switched off draw nothing)
    if item.effects.iter().any(|e| e.enabled && e.def().is_some_and(|d| !d.intrinsic) && !COLOUR_ONLY.contains(&e.effect.as_str())) {
        return false;
    }
    let opaque = match &pi.kind {
        ItemKind::Media(_) | ItemKind::Subclip { .. } => project.resolve_media(item.item).is_some_and(|(_, m, _)| opaque_media(m)),
        // a nest covers its frame where the sequence inside does (a multi-camera clip shows one angle: not followed)
        ItemKind::Sequence(nested) => {
            depth < MAX_NEST_DEPTH
                && item.multicam_angle(nested).is_none()
                && covering_track(project, nested, item.source_time_at(t), opts, depth + 1).is_some()
        }
        _ => false,
    };
    if !opaque {
        return false;
    }
    let Some(size) = source_size(project, item.item) else { return false };
    reaches_every_edge(seq, size, &motion_matrix(seq, item, size, source_par(project, item.item), mt))
}

/// Whether the pictures of a media item are known to have no transparency. The file's own `has_alpha` is not enough for movies
/// (a ProRes 4444 file with an alpha channel does not say so), so a movie must also be of a codec that has none.
fn opaque_media(m: &MediaClip) -> bool {
    let Some(v) = m.info.video.as_ref() else { return false };
    if v.has_alpha || m.offline || m.interpret.invert_alpha {
        return false;
    }
    match m.info.kind {
        MediaKind::Movie => OPAQUE_CODECS.iter().any(|c| v.codec.starts_with(c)),
        MediaKind::Still | MediaKind::ImageSequence => true,
        // a colour matte may be see-through; the other generators draw every pixel
        MediaKind::Synthetic => match &m.media {
            MediaRef::Generator(Generator::ColorMatte { color }) => color[3] >= 1.0,
            MediaRef::Generator(Generator::TransparentVideo) | MediaRef::File { .. } => false,
            MediaRef::Generator(_) => true,
        },
        MediaKind::AudioOnly => false,
    }
}

/// Whether a picture of `size` placed by `m` (source pixels to sequence pixels) reaches past every edge of `seq`'s frame, so
/// that no pixel of the frame is left to a layer below or half covered by an edge of this one. A turned or mirrored picture is
/// not followed.
fn reaches_every_edge(seq: &Sequence, size: (u32, u32), m: &filmcraft_geom::Affine) -> bool {
    let finite = [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite());
    if !finite || m.b.abs() > 1e-9 || m.c.abs() > 1e-9 || m.a <= 0.0 || m.d <= 0.0 {
        return false;
    }
    let (w, h) = (seq.settings.width as f64, seq.settings.height as f64);
    // placed as it is, or moved by whole pixels (a wide crop of a taller picture), the picture's pixels are the frame's own
    let whole = |v: f64| (v - v.round()).abs() < 1e-9;
    if (m.a - 1.0).abs() < 1e-9 && (m.d - 1.0).abs() < 1e-9 && whole(m.e) && whole(m.f) {
        return m.e <= 1e-9 && m.f <= 1e-9 && m.e + size.0 as f64 >= w - 1e-9 && m.f + size.1 as f64 >= h - 1e-9;
    }
    // scaled or moved, the resampled edge pixels are partly see-through: it must reach a pixel past each edge
    let (right, bottom) = (m.e + m.a * size.0 as f64, m.f + m.d * size.1 as f64);
    m.e <= -1.0 && m.f <= -1.0 && right >= w + 1.0 && bottom >= h + 1.0
}
