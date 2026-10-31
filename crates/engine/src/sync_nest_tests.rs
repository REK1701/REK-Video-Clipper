//! Synchronizing clips that are nested sequences (a comp of camera sequences, say): a nest has no media of its own, so it is
//! analysed by its mix, as it plays. These used to fail as "has no audio to synchronize by".

use filmcraft_project::ItemId;
use filmcraft_time::{TICKS_PER_SECOND, Tick, TimeRange};
use serde_json::json;

use crate::Session;
use crate::sync::{self, Method, SyncClip};

/// The demo project with its second video clip nested: `(session, nest, the media item inside, where the nest's clip starts in it)`.
fn nested() -> (Session, ItemId, ItemId, Tick) {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[1].clone();
    s.execute("timeline.select", json!({"clips": [clip.id.0]})).unwrap();
    let nest = ItemId(s.execute("clip.nest", json!({"name": "Inner"})).unwrap()["sequence"].as_u64().unwrap());
    (s, nest, clip.item, clip.source_in)
}

fn clip_of(item: ItemId, name: &str, start: Tick, seconds: f64) -> SyncClip {
    let len = Tick::from_seconds_f64(seconds);
    SyncClip { item, name: name.into(), range: TimeRange::new(start, len), in_point: start, out_point: start + len, timecode: Tick::ZERO, markers: Vec::new() }
}

/// A nest's audio is its sequence's mix: the sound of the clip inside it.
#[test]
fn a_nested_sequence_is_analysed_by_its_mix() {
    let (s, nest, media, src_in) = nested();
    // the whole of the clip inside it
    let secs = (s.project.sequence(nest).unwrap().duration().seconds() - 0.2).max(0.5);
    let from_nest = sync::clip_audio(&s, &clip_of(nest, "Inner", Tick::ZERO, secs)).expect("a nest with sound has audio to analyse");
    let from_media = sync::clip_audio(&s, &clip_of(media, "Media", src_in, secs)).expect("the media has audio");
    assert!(from_nest.len().abs_diff((secs * sync::ANALYSIS_RATE as f64) as usize) <= 2, "{} samples", from_nest.len());
    assert!(from_nest.iter().fold(0.0f32, |m, v| m.max(v.abs())) > 0.01, "not silent");
    // as loud as the clip inside it is with its own Volume (the demo clip is at -8 dB); how well they line up is the next test's business
    let level = s.project.sequence(nest).unwrap().audio_tracks[0].items[0].effect("volume").map_or(0.0, |e| e.f64_at("level", Tick::ZERO));
    let want = 10f64.powf(level / 20.0);
    let rms = |x: &[f32]| (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt();
    let (a, b) = (rms(&from_nest), rms(&from_media));
    assert!((a / b / want - 1.0).abs() < 0.1, "the nest's mix has an rms of {a}, its clip's sound {b} (times {want})");
}

/// A nest syncs by audio against the media it holds, and the offset found is the one between them.
#[test]
fn a_nest_is_synchronized_by_audio_against_its_own_media() {
    let (s, nest, media, src_in) = nested();
    // the nest from its start, the media from two seconds later than where the nest's clip starts in it
    let clips = [clip_of(nest, "Inner", Tick::ZERO, 6.0), clip_of(media, "Media", src_in + Tick(2 * TICKS_PER_SECOND), 4.0)];
    let a = sync::anchors(&s, &clips, 0, &Method::Audio, Tick::ZERO).expect("audio sync of a nest");
    assert_eq!(a[0].anchor, Tick::ZERO, "the reference keeps its start");
    // media time src_in + t is nest time t: the media clip's anchor is where the nest's time 0 is in the media
    let dt = (a[1].anchor - src_in).0 as f64 / TICKS_PER_SECOND as f64;
    assert!(dt.abs() < 0.05, "the media's anchor is {dt} s from the clip's start");
}

/// A nest with nothing that makes sound says so, as a clip without audio does.
#[test]
fn a_nest_without_sound_is_refused_plainly() {
    let (mut s, nest, media, src_in) = nested();
    // turn the clip inside the nest off
    s.execute("sequence.open", json!({"item": nest.0})).unwrap();
    let sound = s.active_sequence().unwrap().audio_tracks[0].items[0].id;
    s.execute("timeline.select", json!({"clips": [sound.0]})).unwrap();
    s.execute("clip.enable", json!({})).unwrap();
    let clips = [clip_of(nest, "Inner", Tick::ZERO, 4.0), clip_of(media, "Media", src_in, 4.0)];
    let err = sync::anchors(&s, &clips, 0, &Method::Audio, Tick::ZERO).unwrap_err().to_string();
    assert!(err.contains("Inner") && err.contains("no audio"), "{err}");
}

/// The command: two nests selected on the Timeline (their picture and sound linked) get past the audio analysis, which is where
/// it used to stop with "has no audio to synchronize by". (Two different clips have no sound in common, and it says that.)
#[test]
fn clip_synchronize_by_audio_gets_as_far_as_comparing_nested_clips() {
    let (mut s, _nest, _media, _src_in) = nested();
    let other = s.active_sequence().unwrap().video_tracks[0].items.iter().find(|i| s.project.sequence(i.item).is_none()).map(|i| i.id).unwrap();
    s.execute("timeline.select", json!({"clips": [other.0]})).unwrap();
    s.execute("clip.nest", json!({"name": "Inner 2"})).unwrap();
    let ids: Vec<u64> = {
        let q = s.active_sequence().unwrap();
        q.video_tracks.iter().chain(&q.audio_tracks).flat_map(|t| t.items.iter()).filter(|i| s.project.sequence(i.item).is_some()).map(|i| i.id.0).collect()
    };
    assert!(ids.len() >= 4, "two nests, each with picture and sound: {ids:?}");
    s.execute("timeline.select", json!({"clips": ids})).unwrap();
    match s.execute("clip.synchronize", json!({"method": "audio"})) {
        Ok(_) => {}
        Err(e) => assert!(!e.to_string().contains("no audio to synchronize"), "{e}"),
    }
}
