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

#[test]
fn a_5_1_sequence_gets_5_1_tracks_without_being_told() {
    let mut s = Session::default();
    // the master alone decides the track type when none is given
    s.execute("file.newSequence", json!({"mix": "5.1", "audio": 2})).unwrap();
    let (master, tracks, _) = shape(&s);
    assert_eq!((master, tracks), (AudioChannels::Surround51, vec![AudioChannels::Surround51; 2]));
    // ...and so do tracks added to it later
    s.execute("sequence.addTracks", json!({"video": 0, "audio": 1})).unwrap();
    assert_eq!(shape(&s).1, vec![AudioChannels::Surround51; 3]);
    // an explicit type wins
    s.execute("sequence.addTracks", json!({"video": 0, "audio": 1, "audioType": "mono"})).unwrap();
    assert_eq!(shape(&s).1[3], AudioChannels::Mono);
    // a stereo master keeps stereo tracks
    s.execute("file.newSequence", json!({"mix": "Stereo", "audio": 1})).unwrap();
    assert_eq!(shape(&s).1, vec![AudioChannels::Stereo]);
}

#[test]
fn each_audio_track_of_a_new_sequence_can_have_its_own_type() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"mix": "5.1", "audio": 3, "trackTypes": ["5.1", "mono", "standard"]})).unwrap();
    assert_eq!(shape(&s).1, vec![AudioChannels::Surround51, AudioChannels::Mono, AudioChannels::Stereo]);
    // a track past the list takes `trackType`, then the master's kind
    s.execute("file.newSequence", json!({"mix": "5.1", "audio": 3, "trackTypes": ["mono"]})).unwrap();
    assert_eq!(shape(&s).1, vec![AudioChannels::Mono, AudioChannels::Surround51, AudioChannels::Surround51]);
    assert!(s.execute("file.newSequence", json!({"audio": 1, "trackTypes": ["7.1"]})).is_err());
    assert!(s.execute("file.newSequence", json!({"audio": 1, "trackTypes": "mono"})).is_err());
}

#[test]
fn audio_channels_changes_every_selected_project_clip() {
    let mut s = Session::default();
    let (mono, stereo, surround) = (import(&mut s, "m.wav", 1), import(&mut s, "s.wav", 2), import(&mut s, "x.wav", 6));
    let format = |s: &Session, i: ItemId| s.project.item(i).and_then(|it| it.as_media()).and_then(|m| m.interpret.audio_channels.as_ref().map(|a| a.format));
    // one format for files with different channel counts: each is mapped from its own channels
    s.state.project_selection = vec![mono, stereo, surround];
    s.execute("clip.audioChannels", json!({"format": "adaptive"})).unwrap();
    for i in [mono, stereo, surround] {
        assert_eq!(format(&s, i), Some(AudioChannels::Adaptive));
    }
    let n = |s: &Session, i: ItemId| {
        s.project.item(i).and_then(|it| it.as_media()).and_then(|m| m.interpret.audio_channels.as_ref().map(|a| a.clips.clone())).unwrap()
    };
    assert_eq!(n(&s, surround), vec![vec![0, 1, 2, 3, 4, 5]]);
    assert_eq!(n(&s, mono), vec![vec![0]]);
    // back to what each file is
    s.execute("clip.audioChannels", json!({"useFile": true})).unwrap();
    for i in [mono, stereo, surround] {
        assert_eq!(format(&s, i), None, "the file's own kind is no override");
    }
}

#[test]
fn the_audio_info_column_shows_the_format_audio_channels_gave_the_clip() {
    let mut s = Session::default();
    let stereo = import(&mut s, "s.wav", 2);
    let column = |s: &Session| crate::project_panel::cell(&s.project, s.project.item(stereo).unwrap(), "Audio Info").0;
    assert_eq!(column(&s), "48000 Hz - Stereo");
    s.state.project_selection = vec![stereo];
    s.execute("clip.audioChannels", json!({"format": "mono"})).unwrap();
    assert_eq!(column(&s), "48000 Hz - Mono \u{d7} 2");
    s.execute("clip.audioChannels", json!({"useFile": true})).unwrap();
    assert_eq!(column(&s), "48000 Hz - Stereo");
}

/// A sequence made from a nested 5.1 sequence is 5.1 end to end: its one audio track is 5.1 too, so all six channels of the nest come
/// through (on a Stereo track under a 5.1 master only the stereo fold did), and one made from a stereo sequence stays stereo.
#[test]
fn a_sequence_made_from_a_5_1_sequence_has_a_5_1_track_and_plays_all_six_channels() {
    let mut s = Session::default();
    // six channels of a file, with sound in the centre only
    let frames = 4800usize;
    let samples: Vec<f32> = (0..frames * 6).map(|i| if i % 6 == 2 { 0.5 } else { 0.0 }).collect();
    let wav = filmcraft_media::wav::write_wav16(&samples, 6, 48_000);
    let file = crate::commands::import_bytes(&mut s, "centre.wav", Arc::from(wav), None).unwrap();
    s.execute("file.newSequence", json!({"fromItem": file.0})).unwrap();
    let inner = s.state.active_sequence.unwrap();
    assert_eq!(shape(&s).0, AudioChannels::Surround51);

    s.execute("project.select", json!({"items": [inner.0]})).unwrap();
    let made = s.execute("file.newSequenceFromClip", json!({})).unwrap();
    let outer = ItemId(made["sequence"].as_u64().unwrap());
    let (master, tracks, clips) = shape(&s);
    assert_eq!((master, tracks, clips), (AudioChannels::Surround51, vec![AudioChannels::Surround51], vec![1]));

    // the centre of the nest is the centre of the new sequence
    let provider = s.media.provider(s.project.clone(), s.services.clone());
    let q = s.project.sequence(outer).unwrap();
    let mix =
        filmcraft_render::audio::mix_sequence_layout(&s.project, q, 0, 2400, &provider, filmcraft_audio_dsp::channels::Layout::Surround51, Default::default());
    let energy = |c: &[f32]| c.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
    assert_eq!(mix.channels.len(), 6);
    assert!(energy(&mix.channels[2]) > 1.0, "the centre comes through the nest");
    for c in [0usize, 1, 3, 4, 5] {
        assert!(energy(&mix.channels[c]) < 1e-6, "channel {c} stays silent");
    }

    // a stereo sequence nested stays on a Stereo track
    let stereo = import(&mut s, "plain.wav", 2);
    s.execute("file.newSequence", json!({"fromItem": stereo.0})).unwrap();
    let inner = s.state.active_sequence.unwrap();
    s.execute("project.select", json!({"items": [inner.0]})).unwrap();
    s.execute("file.newSequenceFromClip", json!({})).unwrap();
    let (master, tracks, _) = shape(&s);
    assert_eq!((master, tracks), (AudioChannels::Stereo, vec![AudioChannels::Stereo]));
}

#[test]
fn changing_the_channel_format_of_a_sequence_can_convert_its_tracks_too() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"mix": "Stereo", "audio": 3, "trackTypes": ["standard", "mono", "standard"]})).unwrap();
    // only the Mix changes unless the tracks are asked for (as before)
    s.execute("sequence.settings", json!({"mix": "5.1"})).unwrap();
    let (master, tracks, _) = shape(&s);
    assert_eq!(master, AudioChannels::Surround51);
    assert_eq!(tracks, vec![AudioChannels::Stereo, AudioChannels::Mono, AudioChannels::Stereo]);
    let r = s.execute("sequence.settings", json!({"mix": "Stereo", "convertTracks": true})).unwrap();
    assert_eq!(r["convertedTracks"], json!(1), "the mono track is stereo now, the others already were");
    let r = s.execute("sequence.settings", json!({"mix": "5.1", "convertTracks": true})).unwrap();
    assert_eq!(r["convertedTracks"], json!(3));
    let (master, tracks, _) = shape(&s);
    assert_eq!((master, tracks), (AudioChannels::Surround51, vec![AudioChannels::Surround51; 3]));
    // and it is one step to undo
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape(&s).1, vec![AudioChannels::Stereo; 3]);
}

/// Converting the sequence to 5.1 remaps the clips on its tracks like Modify > Audio Channels: a stereo clip gets its six channels
/// with sound on each (left on L C LFE Ls, right on R Rs), a mono one is on all six, a 5.1 file is left; going back to stereo undoes
/// it, and one undo step puts the clips back too.
#[test]
fn converting_a_sequence_to_5_1_remaps_the_clips_on_it() {
    for (channels, want) in [(2u16, vec![0, 1, 0, 0, 0, 1]), (1, vec![0; 6]), (6, vec![])] {
        let mut s = Session::default();
        let item = import(&mut s, "clip.wav", channels);
        s.execute("file.newSequence", json!({"fromItem": item.0})).unwrap();
        let picks =
            |s: &Session| s.active_sequence().unwrap().audio_tracks.iter().flat_map(|t| t.items.iter().map(|i| i.source_channels.clone())).collect::<Vec<_>>();
        let first = picks(&s);
        let r = s.execute("sequence.convertAudio51", json!({})).unwrap();
        assert_eq!(picks(&s), vec![want.clone()], "{channels}ch on 5.1");
        assert_eq!(r["convertedClips"], json!(usize::from(!want.is_empty())), "{channels}ch");
        s.execute("sequence.convertAudioStereo", json!({})).unwrap();
        assert_eq!(picks(&s), first, "{channels}ch back on stereo");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(picks(&s), vec![want], "{channels}ch: one undo brings the 5.1 clips back");
    }
}

/// A mono clip's one level ("Mono": Channel Volume's first) is on every channel once it is 5.1; a stereo clip's levels are left.
#[test]
fn a_mono_clips_level_goes_on_to_all_six_channels() {
    for (channels, carried) in [(1u16, true), (2, false)] {
        let mut s = Session::default();
        let item = import(&mut s, "clip.wav", channels);
        s.execute("file.newSequence", json!({"fromItem": item.0})).unwrap();
        let id = s.state.active_sequence.unwrap();
        let level = |s: &Session, k: &str| {
            let it = &s.project.sequence(id).unwrap().audio_tracks[0].items[0];
            it.effects.iter().find(|e| e.effect == "channel_volume").and_then(|e| e.params.get(k)).map(|p| p.value.clone())
        };
        s.edit("Set Level", |p, _| {
            let q = p.sequence_mut(id).unwrap();
            let e = q.audio_tracks[0].items[0].effects.iter_mut().find(|e| e.effect == "channel_volume").unwrap();
            e.params.get_mut("left").unwrap().value = filmcraft_project::ParamValue::Float(-6.0);
            Ok(())
        })
        .unwrap();
        s.execute("sequence.convertAudio51", json!({})).unwrap();
        let want = filmcraft_project::ParamValue::Float(-6.0);
        for k in ["left", "right", "center", "lfe", "left_surround", "right_surround"] {
            let got = level(&s, k);
            if carried || k == "left" {
                assert_eq!(got, Some(want.clone()), "{channels}ch {k}");
            } else {
                assert_ne!(got, Some(want.clone()), "{channels}ch {k} keeps its own level");
            }
        }
    }
}

#[test]
fn sequence_convert_audio_menu_commands_convert_the_mix_and_tracks() {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"mix": "Stereo", "audio": 2})).unwrap();
    s.execute("sequence.convertAudio51", json!({})).unwrap();
    assert_eq!(shape(&s).0, AudioChannels::Surround51);
    assert_eq!(shape(&s).1, vec![AudioChannels::Surround51; 2]);
    s.execute("sequence.convertAudioMono", json!({})).unwrap();
    assert_eq!((shape(&s).0, shape(&s).1), (AudioChannels::Mono, vec![AudioChannels::Mono; 2]));
    s.execute("sequence.convertAudioStereo", json!({})).unwrap();
    assert_eq!((shape(&s).0, shape(&s).1), (AudioChannels::Stereo, vec![AudioChannels::Stereo; 2]));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape(&s).0, AudioChannels::Mono, "each conversion is one undo step");
}
