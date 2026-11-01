//! Audio Meters ▸ M and S under each channel: mute and solo a channel of the Mix for listening, without touching the Mix itself.

use filmcraft_audio_dsp::channels::{Layout, Mixdown};
use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

/// What the speakers get (`mix_layout`, with the listening choices) and what the loudness readout gets (`mix`), a stretch in.
fn played(s: &Session, layout: Layout) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let seq = s.state.active_sequence.unwrap();
    let provider = s.media.provider(s.project.clone(), s.services.clone());
    let speakers = s.previews.mix_layout(&s.project, seq, 48_000, 4_800, &provider, layout, Mixdown::FrontRear).channels;
    let whole = s.previews.mix(&s.project, seq, 48_000, 4_800, &provider).channels;
    (speakers, whole)
}

/// The Mix of the demo sequence made a 5.1 one.
fn surround(s: &mut Session) {
    s.edit_sequence("Master", |q, _, _| {
        q.settings.audio_master = filmcraft_project::AudioChannels::Surround51;
        Ok(())
    })
    .unwrap();
}

/// A change is faded in over the first block mixed after it: let that block go by.
fn settle(s: &Session) {
    played(s, Layout::Stereo);
}

fn loud(c: &[f32]) -> bool {
    c.iter().any(|x| x.abs() > 1e-4)
}

#[test]
fn a_muted_channel_is_silent_for_listening_and_the_whole_mix_is_still_there_for_the_meters() {
    let mut s = demo();
    let (speakers, whole) = played(&s, Layout::Stereo);
    assert!(loud(&speakers[0]) && loud(&speakers[1]), "the demo plays on both sides");
    assert_eq!(speakers, whole, "nothing muted: the same audio");

    s.execute("meters.setChannel", json!({"channel": "L", "mute": true})).unwrap();
    settle(&s);
    let (speakers, whole2) = played(&s, Layout::Stereo);
    assert!(!loud(&speakers[0]) && loud(&speakers[1]), "left silent, right as it was");
    assert_eq!(whole2, whole, "the loudness readout and the meters have the whole Mix");

    // unmuting brings it back
    s.execute("meters.setChannel", json!({"channel": 0, "mute": false})).unwrap();
    // (the first block back fades in; the next is whole)
    played(&s, Layout::Stereo);
    let (speakers, _) = played(&s, Layout::Stereo);
    assert!(loud(&speakers[0]) && loud(&speakers[1]));
    assert!(!s.previews.live.monitor_active(), "and the rendered previews can be used again");
}

#[test]
fn soloing_hears_only_the_soloed_channels_and_mute_wins_over_solo() {
    let mut s = demo();
    s.execute("meters.setChannel", json!({"channel": "R", "solo": true})).unwrap();
    settle(&s);
    let (speakers, _) = played(&s, Layout::Stereo);
    assert!(!loud(&speakers[0]) && loud(&speakers[1]), "only the right is heard");
    // both soloed: both heard
    s.execute("meters.setChannel", json!({"channel": "L", "solo": true})).unwrap();
    settle(&s);
    let (speakers, _) = played(&s, Layout::Stereo);
    assert!(loud(&speakers[0]) && loud(&speakers[1]));
    // a muted channel stays silent even soloed
    s.execute("meters.setChannel", json!({"channel": "R", "mute": true})).unwrap();
    settle(&s);
    let (speakers, _) = played(&s, Layout::Stereo);
    assert!(loud(&speakers[0]) && !loud(&speakers[1]));
    let state = s.execute("meters.inspect", json!({})).unwrap();
    assert_eq!(state["channels"][1], json!({"index": 1, "name": "R", "muted": true, "soloed": true, "heard": false}));
    s.execute("meters.clearChannels", json!({})).unwrap();
    assert_eq!(s.previews.live.monitor(), (0, 0));
}

#[test]
fn the_commands_name_channels_and_refuse_what_the_mix_does_not_have() {
    let mut s = demo();
    assert!(s.execute("meters.setChannel", json!({"channel": "C", "mute": true})).is_err(), "a stereo Mix has no centre");
    assert!(s.execute("meters.setChannel", json!({"channel": 2, "mute": true})).is_err());
    assert!(s.execute("meters.setChannel", json!({"channel": "L"})).is_err(), "needs mute or solo");
    assert!(s.execute("meters.setChannel", json!({"mute": true})).is_err(), "needs a channel");
    assert!(s.execute("meters.setChannel", json!({"channel": "l", "mute": true})).is_ok(), "names are not case sensitive");
    // a 5.1 Mix has six
    surround(&mut s);
    let state = s.execute("meters.inspect", json!({})).unwrap();
    let names: Vec<&str> = state["channels"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["L", "R", "C", "LFE", "Ls", "Rs"]);
    assert!(s.execute("meters.setChannel", json!({"channel": "LFE", "solo": true})).is_ok());
}

/// A channel muted in a 5.1 Mix is left out of the stereo fold-down too: it is the Mix that is listened to in part.
#[test]
fn a_muted_surround_channel_is_left_out_of_the_stereo_mixdown() {
    let mut s = demo();
    surround(&mut s);
    let energy = |c: &[f32]| c.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
    let (before, _) = played(&s, Layout::Stereo);
    // everything but the left front muted: the stereo fold has what the left front gives it alone
    for name in ["R", "C", "LFE", "Ls", "Rs"] {
        s.execute("meters.setChannel", json!({"channel": name, "mute": true})).unwrap();
    }
    played(&s, Layout::Stereo);
    let (after, _) = played(&s, Layout::Stereo);
    assert!(energy(&after[0]) <= energy(&before[0]) + 1e-9);
    assert!(
        energy(&after[1]) < energy(&before[1]) * 0.01 + 1e-9,
        "the right side of the fold has nothing but the muted channels: {} of {}",
        energy(&after[1]),
        energy(&before[1])
    );
}
