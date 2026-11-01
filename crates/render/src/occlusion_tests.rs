//! Tracks hidden behind an opaque full-frame clip are not decoded or drawn, and the picture is the one the whole composite gives.

use std::sync::Mutex;

use super::*;
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{Generator, MediaSource};
use filmcraft_project::{ClipId, Label, MediaClip, MediaRef, ParamValue, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, TimeRange};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

struct Rig {
    p: Project,
    map: SourceMap,
}

impl Rig {
    fn new() -> Rig {
        Rig { p: Project::new("occlusion"), map: SourceMap::default() }
    }

    fn matte(&mut self, color: [f32; 4], w: u32, h: u32) -> ItemId {
        let g = GeneratorSource::new(Generator::ColorMatte { color }, w, h, FrameRate::FPS_24, Tick(10 * TICKS_PER_SECOND));
        let info = g.info().clone();
        let id = self.p.add_item(
            &info.name.clone(),
            Label::Iris,
            ItemKind::Media(MediaClip {
                media: MediaRef::Generator(g.generator.clone()),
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
        self.map.0.insert(id, Arc::new(g) as SharedSource);
        id
    }

    /// A 64 x 36 sequence with two video tracks.
    fn seq(&mut self) -> ItemId {
        self.p.new_sequence("seq", SequenceSettings { width: 64, height: 36, frame_rate: FrameRate::FPS_24, ..Default::default() }, 2, 1, None)
    }

    /// `item` for 48 frames from the start on video track `track` of `seq`.
    fn put(&mut self, seq: ItemId, track: usize, item: ItemId) -> ClipId {
        let rate = self.p.sequence(seq).unwrap().settings.frame_rate;
        let ti = self.p.make_track_item(item, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(48)), rate).unwrap();
        let id = ti.id;
        self.p.sequence_mut(seq).unwrap().video_tracks[track].items.push(ti);
        id
    }

    fn clip(&mut self, seq: ItemId, clip: ClipId) -> &mut TrackItem {
        self.p.sequence_mut(seq).unwrap().find_item_mut(clip).unwrap().1
    }

    /// The frame at 0.5 s, and the media items that were asked for a picture to make it.
    fn frame(&self, seq: ItemId) -> (Image, Vec<ItemId>) {
        let asked = Mutex::new(Vec::new());
        let provider = |id: ItemId| {
            asked.lock().unwrap().push(id);
            self.map.0.get(&id).cloned()
        };
        let img = render_sequence(&self.p, seq, Tick(TICKS_PER_SECOND / 2), RenderOptions::default(), &provider);
        let mut asked = asked.into_inner().unwrap();
        asked.sort_by_key(|i| i.0);
        asked.dedup();
        (img, asked)
    }

    /// The same through the frame plan the GPU compositor is given.
    fn planned(&self, seq: ItemId) -> (Image, Vec<ItemId>) {
        let asked = Mutex::new(Vec::new());
        let provider = |id: ItemId| {
            asked.lock().unwrap().push(id);
            self.map.0.get(&id).cloned()
        };
        let plan = plan::plan_frame(&self.p, seq, Tick(TICKS_PER_SECOND / 2), RenderOptions::default(), &provider);
        let img = plan::execute_cpu(&plan);
        let mut asked = asked.into_inner().unwrap();
        asked.sort_by_key(|i| i.0);
        asked.dedup();
        (img, asked)
    }
}

fn centre(img: &Image) -> [f32; 4] {
    let i = ((img.h / 2) * img.w + img.w / 2) * 4;
    [img.px[i], img.px[i + 1], img.px[i + 2], img.px[i + 3]]
}

fn close(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 0.02)
}

/// What the picture is without the lower track at all, to compare with.
fn picture_with_only_the_top(blue: ItemId) -> Image {
    let mut r = Rig::new();
    r.matte(RED, 64, 36);
    let b = r.matte(BLUE, 64, 36);
    assert_eq!(b, blue, "the same ids as the rig it is compared with");
    let seq = r.seq();
    r.put(seq, 1, b);
    r.frame(seq).0
}

#[test]
fn a_track_under_an_opaque_full_frame_clip_is_not_asked_for() {
    let mut r = Rig::new();
    let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
    let seq = r.seq();
    r.put(seq, 0, red);
    r.put(seq, 1, blue);
    let (img, asked) = r.frame(seq);
    assert!(close(centre(&img), BLUE), "the top clip is what shows: {:?}", centre(&img));
    assert_eq!(asked, vec![blue], "the covered clip was not decoded");
    // the same through the GPU frame plan
    let (planned, asked) = r.planned(seq);
    assert!(close(centre(&planned), BLUE));
    assert_eq!(asked, vec![blue], "nor planned");
    // and it is the picture the top clip makes alone
    let alone = picture_with_only_the_top(blue);
    assert!(img.px.iter().zip(&alone.px).all(|(a, b)| (a - b).abs() < 1e-6));
}

#[test]
fn every_clip_that_can_show_something_of_the_one_below_is_drawn_over_it() {
    // each of these leaves part of the lower clip visible, or may: both are asked for
    let cases: [(&str, fn(&mut TrackItem)); 6] = [
        ("half opacity", |c| c.effect_mut("opacity").unwrap().params.get_mut("opacity").unwrap().value = ParamValue::Float(50.0)),
        ("a blend mode", |c| c.effect_mut("opacity").unwrap().params.get_mut("blend").unwrap().value = ParamValue::Choice(3)),
        ("scaled down", |c| c.effect_mut("motion").unwrap().params.get_mut("scale").unwrap().value = ParamValue::Float(60.0)),
        ("scaled to just the frame", |c| c.effect_mut("motion").unwrap().params.get_mut("scale").unwrap().value = ParamValue::Float(100.5)),
        ("moved", |c| c.effect_mut("motion").unwrap().params.get_mut("position").unwrap().value = ParamValue::Vec2(filmcraft_geom::Vec2::new(40.0, 18.0))),
        ("switched off", |c| c.enabled = false),
    ];
    for (name, change) in cases {
        let mut r = Rig::new();
        let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
        let seq = r.seq();
        r.put(seq, 0, red);
        let top = r.put(seq, 1, blue);
        change(r.clip(seq, top));
        let (_, asked) = r.frame(seq);
        assert!(asked.contains(&red), "{name}: the clip below is drawn");
        let (_, asked) = r.planned(seq);
        assert!(asked.contains(&red), "{name}: and planned");
    }
}

#[test]
fn a_clip_larger_than_the_frame_covers_it_and_a_track_that_is_off_does_not() {
    let mut r = Rig::new();
    let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
    let seq = r.seq();
    r.put(seq, 0, red);
    let top = r.put(seq, 1, blue);
    r.clip(seq, top).effect_mut("motion").unwrap().params.get_mut("scale").unwrap().value = ParamValue::Float(150.0);
    let (img, asked) = r.frame(seq);
    assert!(close(centre(&img), BLUE));
    assert_eq!(asked, vec![blue], "a clip scaled up past the frame still hides the one below");
    // the top track's eye off: nothing is hidden
    r.p.sequence_mut(seq).unwrap().video_tracks[1].enabled = false;
    let (img, asked) = r.frame(seq);
    assert!(close(centre(&img), RED));
    assert_eq!(asked, vec![red]);
}

#[test]
fn a_colour_effect_keeps_the_cover_and_another_effect_takes_it_away() {
    let mut r = Rig::new();
    let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
    let seq = r.seq();
    r.put(seq, 0, red);
    let top = r.put(seq, 1, blue);
    let add = |r: &mut Rig, id: &str| {
        let e = filmcraft_project::effect_defs().iter().find(|d| d.id == id).expect("an effect").instance();
        r.clip(seq, top).effects.push(e);
    };
    add(&mut r, "brightness_contrast");
    assert_eq!(r.frame(seq).1, vec![blue], "brightness and contrast change colours only");
    add(&mut r, "crop");
    assert!(r.frame(seq).1.contains(&red), "a crop can open the frame to what is below");
}

#[test]
fn a_nest_that_covers_its_frame_hides_the_tracks_below_it_and_one_with_a_gap_does_not() {
    let mut r = Rig::new();
    let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
    let inner = r.seq();
    r.put(inner, 0, blue);
    let outer = r.seq();
    r.put(outer, 0, red);
    r.put(outer, 1, inner);
    let (img, asked) = r.frame(outer);
    assert!(close(centre(&img), BLUE));
    assert_eq!(asked, vec![blue], "the nest covers the frame, so the clip under it is not decoded");
    // a nest whose sequence has nothing at that time shows what is below it
    r.p.sequence_mut(inner).unwrap().video_tracks[0].items.clear();
    let (img, asked) = r.frame(outer);
    assert!(close(centre(&img), RED), "{:?}", centre(&img));
    assert_eq!(asked, vec![red]);
}

/// A movie is trusted to be opaque only when its codec has no alpha: a ProRes 4444 file with an alpha channel does not say so in its
/// own description, so what is under it is still drawn.
#[test]
fn a_movie_with_a_codec_that_may_carry_alpha_does_not_hide_what_is_under_it() {
    for (codec, hides) in [("H.264 (High)", true), ("HEVC", true), ("Apple ProRes 422 HQ", true), ("Apple ProRes 4444", false), ("Something new", false)] {
        let mut r = Rig::new();
        let (red, blue) = (r.matte(RED, 64, 36), r.matte(BLUE, 64, 36));
        let seq = r.seq();
        r.put(seq, 0, red);
        r.put(seq, 1, blue);
        if let Some(item) = r.p.item_mut(blue)
            && let ItemKind::Media(m) = &mut item.kind
        {
            m.info.kind = filmcraft_media::MediaKind::Movie;
            m.info.video.as_mut().expect("video").codec = codec.into();
        }
        let asked = r.frame(seq).1;
        assert_eq!(!asked.contains(&red), hides, "{codec}: {asked:?}");
    }
}
