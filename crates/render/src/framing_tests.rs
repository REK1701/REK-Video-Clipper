//! The Framing track over the picture: the bars, their colour, the timeline timecode, the order, and that nothing is
//! drawn unless asked for.

use super::*;
use filmcraft_project::{FramingBar, Project, SequenceSettings, TimecodePosition};
use filmcraft_time::FrameRate;

const BLACK: [u8; 4] = [0, 0, 0, 255];

/// A sequence with no clips (a clear canvas), `w`×`h`, so only the overlays show.
fn clear(w: u32, h: u32) -> (Project, ItemId) {
    let mut p = Project::default();
    let seq = p.new_sequence("s", SequenceSettings { width: w, height: h, frame_rate: FrameRate::FPS_24, ..Default::default() }, 0, 0, None);
    (p, seq)
}

fn framing(p: &mut Project, seq: ItemId) -> &mut filmcraft_project::Framing {
    &mut p.sequence_mut(seq).unwrap().framing
}

/// Switch the bars on at `ratio` in `color`.
fn bars(p: &mut Project, seq: ItemId, ratio: f32, color: [u8; 4]) {
    framing(p, seq).bar = FramingBar { ratio, enabled: true, color };
}

fn shown(p: &Project, seq: ItemId, t: Tick) -> Image {
    render_sequence(p, seq, t, RenderOptions { framing: true, ..Default::default() }, &SourceMap::default())
}

fn alpha(img: &Image, x: usize, y: usize) -> f32 {
    img.px[(y * img.w + x) * 4 + 3]
}

fn bar_rects_of(p: &Project, seq: ItemId, w: usize, h: usize) -> Vec<(i32, i32, usize, usize)> {
    framing::bar_rects(&p.sequence(seq).unwrap().framing.bar, w, h)
}

#[test]
fn a_235_bar_on_a_16_9_frame_covers_the_top_and_bottom_and_leaves_the_middle() {
    let (mut p, seq) = clear(1920, 1080);
    bars(&mut p, seq, 2.35, BLACK);
    let img = shown(&p, seq, Tick::ZERO);
    let bh = bar_rects_of(&p, seq, 1920, 1080)[0].3;
    assert!((130..=133).contains(&bh), "about 12.2 % of 1080 lines, got {bh}");
    for (x, y) in [(0, 0), (1919, 0), (960, bh - 1), (0, 1079), (960, 1080 - bh)] {
        assert_eq!(alpha(&img, x, y), 1.0, "bar pixel at {x},{y}");
    }
    for (x, y) in [(0, bh), (960, 540), (1919, 1079 - bh)] {
        assert_eq!(alpha(&img, x, y), 0.0, "picture pixel at {x},{y}");
    }
}

#[test]
fn the_same_ratio_is_exact_at_other_resolutions() {
    for (w, h) in [(3840u32, 2160u32), (1280, 720), (640, 360), (2048, 1152)] {
        let (mut p, seq) = clear(w, h);
        bars(&mut p, seq, 2.35, BLACK);
        let r = bar_rects_of(&p, seq, w as usize, h as usize);
        let picture = h as usize - 2 * r[0].3;
        let ratio = w as f32 / picture as f32;
        assert!((ratio - 2.35).abs() < 0.02, "{w}x{h}: the open picture is {ratio}:1");
    }
}

#[test]
fn nothing_is_drawn_unless_the_render_asks_for_framing() {
    let (mut p, seq) = clear(320, 180);
    bars(&mut p, seq, 2.35, BLACK);
    let plain = render_sequence(&p, seq, Tick::ZERO, RenderOptions::default(), &SourceMap::default());
    assert!(plain.px.iter().all(|v| *v == 0.0), "an export that switches the bars off, or a nested sequence");
    framing(&mut p, seq).visible = false;
    assert!(shown(&p, seq, Tick::ZERO).px.iter().all(|v| *v == 0.0), "the track's eye");
    framing(&mut p, seq).visible = true;
    framing(&mut p, seq).bar.enabled = false;
    assert!(shown(&p, seq, Tick::ZERO).px.iter().all(|v| *v == 0.0), "the on/off switch");
}

#[test]
fn bars_take_their_colour_and_opacity() {
    let (mut p, seq) = clear(320, 180);
    bars(&mut p, seq, 2.35, [255, 0, 0, 255]);
    let img = shown(&p, seq, Tick::ZERO);
    assert_eq!(&img.px[0..4], &[1.0, 0.0, 0.0, 1.0], "opaque red");
    bars(&mut p, seq, 2.35, [255, 255, 255, 128]);
    let img = shown(&p, seq, Tick::ZERO);
    let a = 128.0 / 255.0;
    assert!((img.px[3] - a).abs() < 1e-5 && (img.px[0] - a).abs() < 1e-5, "half-opaque white is premultiplied: {:?}", &img.px[0..4]);
}

#[test]
fn a_narrow_ratio_bars_the_sides() {
    let (mut p, seq) = clear(1920, 1080);
    bars(&mut p, seq, 1.0, BLACK);
    let img = shown(&p, seq, Tick::ZERO);
    assert_eq!(alpha(&img, 0, 540), 1.0);
    assert_eq!(alpha(&img, 1919, 540), 1.0);
    assert_eq!(alpha(&img, 960, 0), 0.0);
    assert_eq!(alpha(&img, 960, 540), 0.0);
}

#[test]
fn the_timecode_is_drawn_over_the_bar_and_follows_the_playhead() {
    let (mut p, seq) = clear(1920, 1080);
    bars(&mut p, seq, 2.35, BLACK);
    let f = framing(&mut p, seq);
    f.timecode.enabled = true;
    f.timecode.position = TimecodePosition::BottomCenter;
    f.timecode.inside_bars = true;
    let r = FrameRate::FPS_24;
    let (a, b) = (shown(&p, seq, Tick::ZERO), shown(&p, seq, r.tick_of(30)));
    let bh = bar_rects_of(&p, seq, 1920, 1080)[0].3;
    // white text pixels inside the bottom bar, none in the picture
    let white =
        |img: &Image, y0: usize, y1: usize| (y0..y1).flat_map(|y| (0..1920).map(move |x| (x, y))).filter(|&(x, y)| img.px[(y * 1920 + x) * 4] > 0.5).count();
    assert!(white(&a, 1080 - bh, 1080) > 200, "timecode text on the bottom bar");
    assert_eq!(white(&a, bh, 1080 - bh), 0, "nothing on the picture");
    assert!(a.px != b.px, "the digits change with the playhead");
    assert_eq!(framing::timeline_timecode(p.sequence(seq).unwrap(), r.tick_of(30)), "00:00:01:06");
}

#[test]
fn the_timecode_counts_from_the_sequence_start_timecode() {
    let (mut p, seq) = clear(320, 180);
    p.sequence_mut(seq).unwrap().start_timecode = 24 * 3600;
    assert_eq!(framing::timeline_timecode(p.sequence(seq).unwrap(), Tick::ZERO), "01:00:00:00");
}

#[test]
fn a_gpu_plan_gives_the_cpu_picture() {
    for (ratio, color) in [(2.35, [20, 40, 200, 255]), (1.0, [0, 0, 0, 128])] {
        let (mut p, seq) = clear(320, 180);
        bars(&mut p, seq, ratio, color);
        let opts = RenderOptions { framing: true, ..Default::default() };
        let direct = render_sequence(&p, seq, Tick::ZERO, opts, &SourceMap::default());
        let plan = plan::plan_frame(&p, seq, Tick::ZERO, opts, &SourceMap::default());
        let via_plan = plan::execute_cpu(&plan);
        assert_eq!((direct.w, direct.h), (via_plan.w, via_plan.h));
        let worst = direct.px.iter().zip(&via_plan.px).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{ratio}: the plan's bar pictures match the fills: worst {worst}");
    }
}

#[test]
fn hostile_sizes_and_ratios_never_panic() {
    for (w, h) in [(1u32, 1u32), (2, 2), (3, 1), (1, 3), (7, 5)] {
        for ratio in [2.35, 0.2, f32::NAN] {
            let (mut p, seq) = clear(w, h);
            bars(&mut p, seq, ratio, BLACK);
            framing(&mut p, seq).timecode.enabled = true;
            let img = shown(&p, seq, Tick::ZERO);
            assert_eq!(img.px.len(), w as usize * h as usize * 4);
            for o in framing::framing_overlays(p.sequence(seq).unwrap(), Tick::ZERO, w as usize, h as usize) {
                let _ = o.plan_layer();
            }
        }
    }
    let (mut p, seq) = clear(8, 8);
    bars(&mut p, seq, 2.35, BLACK);
    assert!(framing::framing_overlays(p.sequence(seq).unwrap(), Tick::ZERO, 0, 0).is_empty());
}
