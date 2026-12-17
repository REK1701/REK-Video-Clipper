//! A time written in a form a command cannot read is an error, not a skipped parameter: `{"time": {"seconds": 4}}`
//! used to be ignored, so the command acted at the playhead (an overwrite could replace clips).

use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn refused(s: &mut Session, cmd: &str, params: serde_json::Value) -> String {
    let steps = s.history.undo.len();
    let playhead = s.playhead();
    let e = s.execute(cmd, params).expect_err("a time that cannot be read must be refused");
    assert_eq!(s.history.undo.len(), steps, "{cmd}: nothing may change when the time is refused");
    assert_eq!(s.playhead(), playhead, "{cmd}: the playhead stays");
    e.to_string()
}

#[test]
fn a_time_written_as_an_object_is_refused_and_says_how_to_write_it() {
    let mut s = demo();
    let say = refused(&mut s, "timeline.razor", json!({"time": {"seconds": 6}, "track": "V1"}));
    assert!(say.contains("whole number of ticks"), "{say}");
    assert!(say.contains("\"time\": 1524096000000"), "it gives the ticks for 6 seconds: {say}");
    for (cmd, params) in [
        ("playhead.set", json!({"time": {"seconds": 2}})),
        ("markers.add", json!({"time": {"seconds": 3}, "name": "x"})),
        ("graphics.newText", json!({"text": "t", "time": {"seconds": 1}})),
        ("sequence.addEdit", json!({"time": {"frame": 10}})),
        ("timeline.place", json!({"item": 1, "track": "V1", "time": {"timecode": "00:00:01:00"}})),
    ] {
        let say = refused(&mut s, cmd, params);
        assert!(say.contains(cmd) && say.contains("`time`"), "{cmd}: {say}");
    }
}

#[test]
fn other_unreadable_times_are_refused_too() {
    let mut s = demo();
    for (cmd, params, key) in [
        ("playhead.set", json!({"time": "2s"}), "time"),
        ("playhead.set", json!({"time": 1.5}), "time"),
        ("playhead.set", json!({"time": 5.0}), "time"),
        ("playhead.set", json!({"time": u64::MAX}), "time"),
        ("playhead.set", json!({"frame": "10"}), "frame"),
        ("playhead.set", json!({"frame": 2.5}), "frame"),
        ("playhead.set", json!({"seconds": "4"}), "seconds"),
        ("playhead.set", json!({"timecode": 100}), "timecode"),
        ("timeline.trim", json!({"clip": 1, "edge": "out", "mode": "ripple", "deltaFrames": "-10"}), "deltaFrames"),
        ("timeline.trim", json!({"clip": 1, "edge": "out", "mode": "ripple", "delta": {"frames": -10}}), "delta"),
        ("captions.setTimes", json!({"startSeconds": "1"}), "startSeconds"),
        ("export.quick", json!({"startSeconds": [1]}), "startSeconds"),
    ] {
        let say = refused(&mut s, cmd, params);
        assert!(say.contains(&format!("`{key}`")), "{cmd}: {say}");
    }
}

#[test]
fn the_ways_a_time_can_be_written_still_work() {
    let mut s = demo();
    // the playhead sits on whole frames: within one frame of what was asked
    let near = |s: &Session, want: i64| assert!((s.playhead().0 - want).abs() < 10_594_584_000, "{} is not near {want}", s.playhead().0);
    s.execute("playhead.set", json!({"time": 254_016_000_000_i64})).unwrap();
    near(&s, 254_016_000_000);
    s.execute("playhead.set", json!({"seconds": 2})).unwrap();
    near(&s, 2 * 254_016_000_000);
    s.execute("playhead.set", json!({"seconds": 1.5})).unwrap();
    s.execute("playhead.set", json!({"frame": 24})).unwrap();
    s.execute("playhead.set", json!({"timecode": "00:00:01:00"})).unwrap();
    // an absent or null time is "not given", as before
    s.execute("playhead.set", json!({"time": null, "seconds": 3})).unwrap();
    near(&s, 3 * 254_016_000_000);
}

#[test]
fn a_clip_in_a_moves_list_with_an_unreadable_time_is_refused() {
    let mut s = demo();
    let say = refused(&mut s, "timeline.move", json!({"moves": [{"clip": 1, "track": "V1", "time": {"seconds": 2}}]}));
    assert!(say.contains("moves[0].time"), "{say}");
}

#[test]
fn delta_that_is_not_a_time_is_left_alone() {
    // masks move by a pair of pixel distances under the same name: whatever happens, it is not this refusal
    let mut s = demo();
    let r = s.execute("masks.translate", json!({"clip": 1, "delta": [4.0, 2.0]}));
    if let Err(e) = r {
        assert!(!e.to_string().contains("whole number of ticks"), "{e}");
    }
}

#[test]
fn values_a_command_reads_another_way_are_not_checked() {
    // `sourceIn` and `duration` of timeline.place take a time object by design
    let mut s = demo();
    let items = s.execute("project.items", json!({"recursive": true})).unwrap();
    let item = items["rows"].as_array().and_then(|r| r.iter().find(|x| x["cells"]["Video Info"].as_str().is_some_and(|v| !v.is_empty()))).and_then(|r| r["item"].as_u64());
    let Some(item) = item else { return };
    let r = s.execute("timeline.place", json!({"item": item, "track": "V2", "seconds": 40, "sourceIn": {"seconds": 1}, "duration": {"seconds": 1}}));
    if let Err(e) = r {
        assert!(!e.to_string().contains("whole number of ticks"), "{e}");
    }
}
