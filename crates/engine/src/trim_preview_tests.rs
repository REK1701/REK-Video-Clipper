//! What a trim drag shows before it is let go: the project as the trim will leave it, and the frame at the moving edge.

use filmcraft_edit::{Edge, TrimMode};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde_json::json;

use crate::Session;
use crate::commands::{roll_preview, trim_preview};

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

#[test]
fn a_trim_preview_is_the_project_after_the_trim_and_leaves_the_real_one_alone() {
    let s = demo();
    let q = s.active_sequence().unwrap();
    let clip = q.video_tracks[0].items[0].clone();
    let frame = s.sequence_rate().frame_duration();
    let before = s.project.clone();

    // the Out pulled in by a second: the picture at the new last frame
    let shorter = Tick(-TICKS_PER_SECOND);
    let (p, at) = trim_preview(&s, clip.id, Edge::Out, TrimMode::Regular, shorter, true).expect("a trim preview");
    let trimmed = p.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(clip.id).unwrap().1.clone();
    assert_eq!(trimmed.duration, clip.duration - Tick(TICKS_PER_SECOND));
    assert_eq!(at, clip.end() - Tick(TICKS_PER_SECOND) - frame, "the new last frame");
    assert_eq!(*s.project, *before, "the project itself is untouched");

    // the In pushed in by a second: the new first frame, further on in the media
    let (p, at) = trim_preview(&s, clip.id, Edge::In, TrimMode::Regular, Tick(TICKS_PER_SECOND), true).expect("a trim preview");
    let trimmed = p.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(clip.id).unwrap().1.clone();
    assert_eq!((trimmed.start, trimmed.source_in), (clip.start + Tick(TICKS_PER_SECOND), clip.source_in + Tick(TICKS_PER_SECOND)));
    assert_eq!(at, trimmed.start, "the new first frame");

    // an Out pulled out past the clip's media is stopped where the trim itself stops
    let (p, _) = trim_preview(&s, clip.id, Edge::Out, TrimMode::Regular, Tick(1_000 * TICKS_PER_SECOND), false).expect("clamped");
    let longest = p.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(clip.id).unwrap().1.duration;
    assert!(longest < Tick(1_000 * TICKS_PER_SECOND));

    // a ripple trim moves what follows (with the sync locks off: another track's clip would be cut by it)
    let mut s = s;
    for t in ["V1", "V2", "V3", "A1", "A2", "A3"] {
        s.execute("timeline.setTrack", json!({"track": t, "syncLock": false})).unwrap();
    }
    let q = s.active_sequence().unwrap();
    let next = q.video_tracks[0].items[1].clone();
    let (p, _) = trim_preview(&s, clip.id, Edge::Out, TrimMode::Ripple, shorter, true).expect("a ripple preview");
    let moved = p.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(next.id).unwrap().1.start;
    assert_eq!(moved, next.start - Tick(TICKS_PER_SECOND));
}

#[test]
fn a_locked_clip_has_no_trim_preview_and_a_roll_preview_shows_the_moved_cut() {
    let mut s = demo();
    let q = s.active_sequence().unwrap();
    let (a, b) = (q.video_tracks[0].items[0].clone(), q.video_tracks[0].items[1].clone());
    assert_eq!(a.end(), b.start, "the demo's first two clips on V1 meet at a cut");
    let half = Tick(TICKS_PER_SECOND / 2);
    let (p, at) = roll_preview(&s, a.id, b.id, half).expect("a roll preview");
    let moved = p.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(b.id).unwrap().1.start;
    assert_eq!((moved, at), (b.start + half, b.start + half), "the cut moved, and the frame after it is the one shown");
    s.execute("timeline.setTrack", json!({"track": "V1", "locked": true})).unwrap();
    assert!(trim_preview(&s, a.id, Edge::Out, TrimMode::Regular, Tick(-half.0), true).is_none());
}
