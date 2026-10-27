//! A sequence made from a clip has that clip's kind of sound: a 5.1 file gives a 5.1 master and one
//! 5.1 audio track (not the preset's three stereo tracks with a fourth made for the clip).

use std::sync::Arc;

use filmcraft_project::{AudioChannels, ItemId};
use serde_json::json;

use crate::Session;

fn import(s: &mut Session, name: &str, channels: u16) -> ItemId {
    let samples = vec![0.0f32; 4800 * channels as usize];
    let wav = filmcraft_media::wav::write_wav16(&samples, channels, 48_000);
    crate::commands::import_bytes(s, name, Arc::from(wav), None).unwrap()
}

fn shape(s: &Session) -> (AudioChannels, Vec<AudioChannels>, Vec<usize>) {
    let q = s.active_sequence().unwrap();
    (q.settings.audio_master, q.audio_tracks.iter().map(|t| t.channels).collect(), q.audio_tracks.iter().map(|t| t.items.len()).collect())
}

#[test]
fn a_sequence_made_from_a_5_1_file_is_5_1_with_one_track() {
    for command in ["file.newSequence", "file.newSequenceFromClip"] {
        let mut s = Session::default();
        let item = import(&mut s, "five-one.wav", 6);
        if command == "file.newSequence" {
            s.execute(command, json!({"fromItem": item.0})).unwrap();
        } else {
            s.execute(command, json!({"items": [item.0]})).unwrap();
        }
        let (master, tracks, clips) = shape(&s);
        assert_eq!(master, AudioChannels::Surround51, "{command}: the master is 5.1");
        assert_eq!(tracks, vec![AudioChannels::Surround51], "{command}: one 5.1 track and no stereo ones");
        assert_eq!(clips, vec![1], "{command}: the clip is on it");
    }
}

#[test]
fn a_stereo_or_mono_file_makes_a_stereo_sequence_with_one_track() {
    for channels in [2u16, 1] {
        for command in ["file.newSequence", "file.newSequenceFromClip"] {
            let mut s = Session::default();
            let item = import(&mut s, "plain.wav", channels);
            if command == "file.newSequence" {
                s.execute(command, json!({"fromItem": item.0})).unwrap();
            } else {
                s.execute(command, json!({"items": [item.0]})).unwrap();
            }
            let (master, tracks, clips) = shape(&s);
            assert_eq!(master, AudioChannels::Stereo, "{command} {channels}ch");
            assert_eq!(tracks, vec![AudioChannels::Stereo], "{command} {channels}ch: one stereo track");
            assert!(clips.iter().sum::<usize>() >= 1, "{command}: the clip is placed");
        }
    }
}

#[test]
fn asking_for_tracks_and_a_mix_still_wins() {
    let mut s = Session::default();
    let item = import(&mut s, "five-one.wav", 6);
    s.execute("file.newSequence", json!({"fromItem": item.0, "audio": 2, "mix": "Stereo", "trackType": "Standard"})).unwrap();
    let (master, tracks, _) = shape(&s);
    assert_eq!(master, AudioChannels::Stereo);
    assert!(tracks.len() >= 2 && tracks[..2].iter().all(|t| *t == AudioChannels::Stereo), "{tracks:?}");
}
