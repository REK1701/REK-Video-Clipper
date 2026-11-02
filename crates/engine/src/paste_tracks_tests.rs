//! Paste goes to the tracks the track headers say, not to the tracks the clips were copied from (Premiere's older behaviour): the
//! lowest copied video track starts on the patched or lowest targeted video track and the copied tracks above stay above it; the
//! top-most copied audio track starts on the patched or top-most targeted audio track and the others stay below.

use filmcraft_project::{ClipId, TrackId};
use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    // a place with nothing in the way on every track
    s.execute("playhead.set", json!({"seconds": 40.0})).unwrap();
    s
}

fn track_of(s: &Session, c: ClipId) -> TrackId {
    s.active_sequence().unwrap().find_item(c).map(|(t, _)| t).expect("the clip is in the sequence")
}

/// Copy the first clip of each of the given video / audio tracks.
fn copy_first_clips(s: &mut Session, video_tracks: &[usize], audio_tracks: &[usize]) -> Vec<ClipId> {
    let q = s.active_sequence().unwrap();
    let mut clips: Vec<ClipId> = video_tracks.iter().map(|k| q.video_tracks[*k].items[0].id).collect();
    clips.extend(audio_tracks.iter().map(|k| q.audio_tracks[*k].items[0].id));
    s.execute("timeline.select", json!({"clips": clips.iter().map(|c| c.0).collect::<Vec<_>>()})).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    clips
}

/// The tracks (video and audio, by index) the pasted clips landed on, in the order they were copied.
fn pasted_on(s: &Session) -> (Vec<usize>, Vec<usize>) {
    let q = s.active_sequence().unwrap();
    let mut v = Vec::new();
    let mut a = Vec::new();
    for c in &s.state.selection {
        let t = track_of(s, *c);
        if let Some(i) = q.video_tracks.iter().position(|x| x.id == t) {
            v.push(i);
        } else if let Some(i) = q.audio_tracks.iter().position(|x| x.id == t) {
            a.push(i);
        }
    }
    v.sort();
    a.sort();
    (v, a)
}

fn patch(s: &mut Session, track: &str) {
    s.execute("timeline.setTargeting", json!({"track": track, "sourcePatch": true})).unwrap();
}

#[test]
fn a_clip_pastes_onto_the_patched_track_not_the_one_it_came_from() {
    let mut s = demo();
    copy_first_clips(&mut s, &[0], &[]);
    // the default: V1 patched and every track targeted
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [0]);
    // the leftmost highlight on V2: that is where it goes
    s.execute("playhead.set", json!({"seconds": 45.0})).unwrap();
    patch(&mut s, "V2");
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [1], "V2 is patched");
    s.execute("playhead.set", json!({"seconds": 50.0})).unwrap();
    patch(&mut s, "V3");
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [2]);
}

#[test]
fn several_video_tracks_keep_their_layers_above_the_patched_one_and_tracks_are_added_when_needed() {
    let mut s = demo();
    // V1 and V2 copied together: V1 is the bottom layer
    copy_first_clips(&mut s, &[0, 1], &[]);
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [0, 1], "as they were");
    s.execute("playhead.set", json!({"seconds": 45.0})).unwrap();
    patch(&mut s, "V2");
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [1, 2], "the bottom copied layer on V2, the one above it on V3");
    // one more than the sequence has: a track is added for it
    s.execute("playhead.set", json!({"seconds": 50.0})).unwrap();
    patch(&mut s, "V3");
    let before = s.active_sequence().unwrap().video_tracks.len();
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [2, 3]);
    assert_eq!(s.active_sequence().unwrap().video_tracks.len(), before + 1, "V4 was added");
    // one undo step takes the paste and the track away
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active_sequence().unwrap().video_tracks.len(), before);
}

#[test]
fn several_audio_tracks_hang_below_the_top_patched_one() {
    let mut s = demo();
    // A1 and A2 copied together: A1 is the top track
    copy_first_clips(&mut s, &[], &[0, 1]);
    s.execute("playhead.set", json!({"seconds": 45.0})).unwrap();
    patch(&mut s, "A2");
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).1, [1, 2], "the top copied track on A2, the one below it on A3");
    // unpatched: the top-most targeted audio track
    s.execute("playhead.set", json!({"seconds": 50.0})).unwrap();
    s.execute("timeline.setTargeting", json!({"track": "A1", "sourcePatch": false})).unwrap();
    s.execute("timeline.setTargeting", json!({"track": "A2", "sourcePatch": false})).unwrap();
    for a in ["A1", "A2"] {
        s.execute("timeline.setTargeting", json!({"track": a, "targeted": false})).unwrap();
    }
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).1, [2, 3], "A3 is the top-most track still targeted");
}

#[test]
fn with_no_track_patched_or_targeted_the_clips_keep_the_tracks_they_came_from() {
    let mut s = demo();
    copy_first_clips(&mut s, &[1], &[]);
    for v in ["V1", "V2", "V3"] {
        s.execute("timeline.setTargeting", json!({"track": v, "sourcePatch": false, "targeted": false})).unwrap();
    }
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [1]);
}

#[test]
fn the_lowest_targeted_video_track_is_the_start_when_nothing_is_patched() {
    let mut s = demo();
    copy_first_clips(&mut s, &[0], &[]);
    s.execute("timeline.setTargeting", json!({"track": "V1", "sourcePatch": false})).unwrap();
    s.execute("timeline.setTargeting", json!({"track": "V1", "targeted": false})).unwrap();
    s.execute("edit.paste", json!({})).unwrap();
    assert_eq!(pasted_on(&s).0, [1], "V1 is untargeted: V2 is the lowest targeted one");
}

/// The case of copying from one timeline to another: the clips go where the other timeline's headers say.
#[test]
fn clips_copied_from_another_timeline_go_where_this_timelines_headers_say() {
    let mut s = demo();
    copy_first_clips(&mut s, &[0, 1], &[0]);
    s.execute("file.newSequence", json!({"name": "Other", "video": 4, "audio": 3})).unwrap();
    let before = s.state.active_sequence;
    assert!(before.is_some());
    patch(&mut s, "V3");
    patch(&mut s, "A2");
    s.execute("edit.paste", json!({})).unwrap();
    let (v, a) = pasted_on(&s);
    assert_eq!((v, a), (vec![2, 3], vec![1]), "V1 and V2 went to V3 and V4, the sound to A2");
}
