//! The Video Denoise neighbour-frame cache, through the whole renderer: a frame drawn with cached neighbours must be the
//! frame drawn without them, whatever was edited in between.

use super::*;
use crate::vfx::clear_denoise_cache;
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{DemoScene, Generator, MediaSource};
use filmcraft_project::{ClipId, Label, MediaClip, MediaRef, SequenceSettings, TrackKind, find_effect};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, TimeRange};

const R: FrameRate = FrameRate::FPS_24;

/// The cache and its counters are shared by the whole test binary: these tests take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Scene {
    p: Project,
    seq: ItemId,
    map: SourceMap,
    clip: ClipId,
}

fn scene() -> Scene {
    build(false)
}

/// The same clip with its denoise moved onto an adjustment layer above it.
fn adjusted_scene() -> Scene {
    build(true)
}

fn build(on_adjustment: bool) -> Scene {
    let mut p = Project::new("dn");
    let seq = p.new_sequence("s", SequenceSettings { width: 160, height: 90, frame_rate: R, ..Default::default() }, 2, 0, None);
    let mut map = SourceMap::default();
    let g = GeneratorSource::new(Generator::Demo(DemoScene::Plasma), 160, 90, R, Tick(10 * TICKS_PER_SECOND));
    let info = g.info().clone();
    let generator = g.generator.clone();
    let item = p.add_item(
        "plasma",
        Label::Iris,
        ItemKind::Media(MediaClip {
            media: MediaRef::Generator(generator),
            info,
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        }),
        None,
    );
    map.0.insert(item, Arc::new(g) as SharedSource);
    let mut ti = p.make_track_item(item, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, R.tick_of(48)), R).unwrap();
    ti.scale_to_frame = true;
    let clip = ti.id;
    let effects: &[&str] = if on_adjustment { &["brightness_contrast"] } else { &["brightness_contrast", "video_denoise"] };
    for id in effects {
        let e = find_effect(id).unwrap().instance();
        let pos = ti.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
        ti.effects.insert(pos, e);
    }
    p.sequence_mut(seq).unwrap().video_tracks[0].items.push(ti);
    let mut clip = clip;
    if on_adjustment {
        let a = p.add_item("Adj", Label::Lavender, ItemKind::AdjustmentLayer { width: 160, height: 90, rate: R, duration: R.tick_of(48) }, None);
        let mut ai = p.make_track_item(a, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, R.tick_of(48)), R).unwrap();
        let pos = ai.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ai.effects.len());
        ai.effects.insert(pos, find_effect("video_denoise").unwrap().instance());
        clip = ai.id;
        p.sequence_mut(seq).unwrap().video_tracks[1].items.push(ai);
    }
    let mut s = Scene { p, seq, map, clip };
    set(&mut s, "video_denoise", "amount", ParamValue::Float(70.0));
    set(&mut s, "video_denoise", "temporal", ParamValue::Choice(1));
    set(&mut s, "video_denoise", "spatial", ParamValue::Choice(1));
    s
}

fn set(s: &mut Scene, effect: &str, param: &str, v: ParamValue) {
    let it = s.p.sequence_mut(s.seq).unwrap().find_item_mut(s.clip).unwrap().1;
    it.effect_mut(effect).unwrap().params.get_mut(param).unwrap().value = v;
}

/// Sets a parameter of an effect on the media clip (track 1), which is not `s.clip` when the denoise is on an adjustment layer.
fn set_media(s: &mut Scene, effect: &str, param: &str, v: ParamValue) {
    let it = s.p.sequence_mut(s.seq).unwrap().video_tracks[0].items.first_mut().unwrap();
    it.effect_mut(effect).unwrap().params.get_mut(param).unwrap().value = v;
}

fn render(s: &Scene, frame: i64) -> Image {
    render_sequence(&s.p, s.seq, R.tick_of(frame), RenderOptions::default(), &s.map)
}

fn same(a: &Image, b: &Image) -> bool {
    a.w == b.w && a.h == b.h && a.px == b.px
}

/// What `render` gives with nothing cached.
fn cold(s: &Scene, frame: i64) -> Image {
    clear_denoise_cache();
    render(s, frame)
}

#[test]
fn playing_forward_reuses_the_neighbours_and_changes_nothing() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = scene();
    clear_denoise_cache();
    let (h0, m0) = vfx::denoise_cache_stats();
    let mut warm = Vec::new();
    for f in 10..16 {
        warm.push(render(&s, f));
    }
    let (h1, m1) = vfx::denoise_cache_stats();
    // one frame each side: the first picture fetches both neighbours, and every step after it finds the frame before it
    // (the last step's centre) and fetches only the one ahead
    assert_eq!((h1 - h0, m1 - m0), (5, 7), "hits and misses");
    // the picture really is filtered (else the comparison below proves little)
    let plain = {
        let mut t = scene();
        set(&mut t, "video_denoise", "amount", ParamValue::Float(0.0));
        render(&t, 12)
    };
    assert!(!same(&warm[2], &plain), "denoise changed nothing");
    for (i, f) in (10..16).enumerate() {
        assert!(same(&warm[i], &cold(&s, f)), "frame {f}: cached neighbours gave another picture");
    }
}

#[test]
fn an_edit_before_the_denoise_is_not_served_from_the_cache() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = scene();
    clear_denoise_cache();
    let before = render(&s, 12);
    let _ = render(&s, 13);
    // brightness comes before the denoise: the neighbours cached for it are now wrong
    set(&mut s, "brightness_contrast", "brightness", ParamValue::Float(40.0));
    let after = render(&s, 12);
    assert!(!same(&before, &after));
    assert!(same(&after, &cold(&s, 12)), "stale neighbours after an edit");
    // and scrubbing back and forth never mixes the two states
    let again = render(&s, 13);
    assert!(same(&again, &cold(&s, 13)));
}

#[test]
fn moving_the_denoise_sliders_keeps_the_neighbours() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = scene();
    clear_denoise_cache();
    let _ = render(&s, 12);
    let (h0, m0) = vfx::denoise_cache_stats();
    set(&mut s, "video_denoise", "amount", ParamValue::Float(40.0));
    let slid = render(&s, 12);
    let (h1, m1) = vfx::denoise_cache_stats();
    assert_eq!(m1 - m0, 0, "the neighbours were fetched again");
    assert!(h1 - h0 >= 2);
    assert!(same(&slid, &cold(&s, 12)));
}

#[test]
fn a_changed_clip_or_size_is_another_picture() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = scene();
    clear_denoise_cache();
    let _ = render(&s, 12);
    // half size: other pixels, other key
    let half = render_sequence(&s.p, s.seq, R.tick_of(12), RenderOptions { scale: 0.5, ..Default::default() }, &s.map);
    clear_denoise_cache();
    let half_cold = render_sequence(&s.p, s.seq, R.tick_of(12), RenderOptions { scale: 0.5, ..Default::default() }, &s.map);
    assert!(same(&half, &half_cold));
    // a speed change moves which media frames the neighbours are
    s.p.sequence_mut(s.seq).unwrap().find_item_mut(s.clip).unwrap().1.speed = 2.0;
    let fast = render(&s, 12);
    assert!(same(&fast, &cold(&s, 12)));
}

fn close(a: &Image, b: &Image, tol: f32) -> bool {
    a.w == b.w && a.h == b.h && a.px.iter().zip(&b.px).all(|(x, y)| (x - y).abs() <= tol)
}

#[test]
fn a_denoise_on_an_adjustment_layer_filters_what_is_below_it_like_one_on_the_clip() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    clear_denoise_cache();
    let on_clip = render(&scene(), 12);
    clear_denoise_cache();
    let adjusted = adjusted_scene();
    let on_layer = render(&adjusted, 12);
    // with nothing else in the picture the two are the same filter on the same pixels
    assert!(close(&on_clip, &on_layer, 2e-3), "adjustment layer gave another picture");
    // and the neighbours matter: with no temporal frames it is another picture
    let mut single = adjusted_scene();
    set(&mut single, "video_denoise", "temporal", ParamValue::Choice(0));
    clear_denoise_cache();
    assert!(!close(&on_layer, &render(&single, 12), 1e-4), "the frames around it made no difference");
}

#[test]
fn playing_forward_under_an_adjustment_layer_reuses_the_composites_and_changes_nothing() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = adjusted_scene();
    clear_denoise_cache();
    let (h0, m0) = vfx::denoise_cache_stats();
    let warm: Vec<Image> = (10..16).map(|f| render(&s, f)).collect();
    let (h1, m1) = vfx::denoise_cache_stats();
    assert_eq!((h1 - h0, m1 - m0), (5, 7), "hits and misses");
    for (i, f) in (10..16).enumerate() {
        assert!(same(&warm[i], &cold(&s, f)), "frame {f}: cached composites gave another picture");
    }
}

#[test]
fn an_edit_under_the_adjustment_layer_is_not_served_from_the_cache() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = adjusted_scene();
    clear_denoise_cache();
    let before = render(&s, 12);
    let _ = render(&s, 13);
    set_media(&mut s, "brightness_contrast", "brightness", ParamValue::Float(40.0));
    let after = render(&s, 12);
    assert!(!same(&before, &after));
    assert!(same(&after, &cold(&s, 12)), "stale composites after an edit below");
}

#[test]
fn the_ends_of_an_adjustment_layer_have_fewer_neighbours_and_work() {
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = adjusted_scene();
    for f in [0, 47] {
        let img = render(&s, f);
        assert_eq!((img.w, img.h), (160, 90));
        assert!(same(&img, &cold(&s, f)));
    }
}
