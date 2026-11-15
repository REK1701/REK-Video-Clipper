//! Sequence Settings ▸ Channel Format on a sequence that already has sound: the audio tracks take the new format with it.
//!
//! The clips are remapped too ([`convert_clips`]): the mixer would play a stereo clip on a 5.1 track on the front speakers anyway,
//! but only a clip with its six channels spelled out can have each one edited and shows as 5.1 in Modify ▸ Audio Channels. (A 5.1
//! clip on a stereo or mono track is folded down, a clip's own channel picks are kept.) What belongs to the track is its pan: a stereo track's pan and its automation become the 5.1
//! panner's left-right position, and back.
//!
//! Adaptive tracks take any clip and stay as they are; an adaptive Mix leaves every track as it is.

use filmcraft_project::mixer::{LANE_PAN, LANE_PAN51_X};
use filmcraft_project::{AudioChannels, ItemId, Project, SILENT_CHANNEL, Sequence, Track};

/// Give every audio track and submix of `seq` the channel format `to`. Returns how many tracks changed.
pub fn convert_tracks(seq: &mut Sequence, to: AudioChannels) -> usize {
    if to == AudioChannels::Adaptive {
        return 0;
    }
    let mut n = 0;
    for t in seq.audio_tracks.iter_mut().chain(seq.submix_tracks.iter_mut()) {
        if t.channels == AudioChannels::Adaptive || t.channels == to {
            continue;
        }
        let from = t.channels;
        t.channels = to;
        carry_pan(t, from, to);
        n += 1;
    }
    n
}

/// What the clips on `seq`'s audio tracks play as, once the sequence is `to`: the same remapping Modify ▸ Audio Channels does for
/// one clip, for all of them. A clip on a 5.1 track gets its six channels spelled out (so Channel Volume and the clip's channel
/// map show L R C LFE Ls Rs) with sound on every one: a mono source on all six, a stereo one's left on L, C, LFE, Ls and its
/// right on R, Rs (so each speaker can be levelled and panned); a six-channel source already is 5.1. Going back to mono or
/// stereo undoes that. A clip's own channel picks are kept as the sources. Returns how many clips changed.
pub fn convert_clips(p: &mut Project, seq: ItemId, to: AudioChannels) -> usize {
    let Some(q) = p.sequence(seq) else { return 0 };
    let mut plan: Vec<(usize, usize, Vec<u16>, bool)> = Vec::new();
    for (ti, t) in q.audio_tracks.iter().enumerate() {
        for (ii, it) in t.items.iter().enumerate() {
            let Some(n) = p.resolve_media(it.item).and_then(|(_, m, _)| m.info.audio_streams.get(it.audio_stream).map(|a| a.channels)) else { continue };
            let n = u16::try_from(n).unwrap_or(u16::MAX);
            if let Some(new) = clip_channels(&it.source_channels, n, to).filter(|new| *new != it.source_channels) {
                // a mono clip has one level ("Mono": Channel Volume's first): it goes on to all six
                let mono = it.source_channels.len() == 1 || (it.source_channels.is_empty() && n == 1);
                plan.push((ti, ii, new, mono && to == AudioChannels::Surround51));
            }
        }
    }
    let count = plan.len();
    if let Some(q) = p.sequence_mut(seq) {
        for (ti, ii, new, carry_level) in plan {
            if let Some(it) = q.audio_tracks.get_mut(ti).and_then(|t| t.items.get_mut(ii)) {
                it.source_channels = new;
                if carry_level {
                    carry_mono_level(it);
                }
            }
        }
    }
    count
}

/// The mono clip's level (and its keyframes) on every channel of Channel Volume, as it had it on its one.
fn carry_mono_level(it: &mut filmcraft_project::TrackItem) {
    let Some(e) = it.effects.iter_mut().find(|e| e.effect == "channel_volume") else { return };
    let Some(mono) = e.params.get("left").cloned() else { return };
    for k in ["right", "center", "lfe", "left_surround", "right_surround"] {
        if let Some(p) = e.params.get_mut(k) {
            *p = mono.clone();
        }
    }
}

/// One clip's new channel picks (`cur`: what it plays now, `n`: the channels its source has), `None` = leave it.
fn clip_channels(cur: &[u16], n: u16, to: AudioChannels) -> Option<Vec<u16>> {
    const S: u16 = SILENT_CHANNEL;
    if n == 0 {
        return None;
    }
    match to {
        AudioChannels::Surround51 => match cur {
            // already six channels, or a six-channel file played as it is
            [_, _, _, _, _, _, ..] => None,
            [] if n >= 6 => None,
            // every speaker gets sound, so each one can be levelled (Channel Volume) and nothing is silent until the user
            // says so: a mono source plays on all six, a stereo one has its left on L, C, LFE and Ls and its right on R and Rs
            [] if n == 1 => Some(vec![0; 6]),
            [] => Some(vec![0, 1, 0, 0, 0, 1]),
            [c] => Some(vec![*c; 6]),
            [l, r, ..] => Some(vec![*l, *r, *l, *l, *l, *r]),
        },
        AudioChannels::Mono | AudioChannels::Stereo => match cur {
            // a file with six channels folds down as it is; a smaller one had its 5.1 picks made by the conversion
            // (the centre-only picks an earlier version made are undone too)
            [l, r, c, ..] if cur.len() == 6 && n < 6 => {
                let back = if *l == S && *r == S && *c != S {
                    vec![*c]
                } else if *l == S {
                    Vec::new()
                } else if cur.iter().all(|x| x == l) {
                    vec![*l]
                } else {
                    vec![*l, *r]
                };
                // what the file plays with no picks at all stays "no picks"
                let default: &[u16] = if n == 1 { &[0] } else { &[0, 1] };
                Some(if back == default { Vec::new() } else { back })
            }
            _ => None,
        },
        AudioChannels::Adaptive => None,
    }
}

/// A pan set on a track keeps its place across the change between the stereo panner and the 5.1 one.
fn carry_pan(t: &mut Track, from: AudioChannels, to: AudioChannels) {
    let (src, dst) = match (from == AudioChannels::Surround51, to == AudioChannels::Surround51) {
        (false, true) => (LANE_PAN, LANE_PAN51_X),
        (true, false) => (LANE_PAN51_X, LANE_PAN),
        _ => return,
    };
    // automation moves with it (the 5.1 panner already has its own when the track was 5.1 before: that one wins)
    if let Some(lane) = t.mixer.lanes.get(src).filter(|p| p.is_animated()).cloned() {
        t.mixer.lanes.insert(dst.to_string(), lane);
    }
    if let Some(v) = t.lane_static(src).filter(|v| v.abs() > f64::EPSILON) {
        t.set_lane_static(dst, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{Keyframe, Param, ParamValue};
    use filmcraft_time::Tick;

    fn seq() -> Sequence {
        let mut p = filmcraft_project::Project::new("t");
        let s = p.new_sequence("s", filmcraft_project::SequenceSettings::default(), 1, 0, None);
        let mut q = p.sequence(s).unwrap().clone();
        q.audio_tracks.clear();
        for (i, c) in [AudioChannels::Stereo, AudioChannels::Mono, AudioChannels::Adaptive, AudioChannels::Surround51].into_iter().enumerate() {
            let mut t = Track::new(filmcraft_project::TrackId(i as u64 + 1), filmcraft_project::TrackKind::Audio, format!("A{}", i + 1));
            t.channels = c;
            q.audio_tracks.push(t);
        }
        q
    }

    #[test]
    fn tracks_take_the_new_format_but_adaptive_ones_stay() {
        let mut q = seq();
        assert_eq!(convert_tracks(&mut q, AudioChannels::Surround51), 2);
        let f: Vec<_> = q.audio_tracks.iter().map(|t| t.channels).collect();
        assert_eq!(f, vec![AudioChannels::Surround51, AudioChannels::Surround51, AudioChannels::Adaptive, AudioChannels::Surround51]);
        assert_eq!(convert_tracks(&mut q, AudioChannels::Surround51), 0, "already there");
        assert_eq!(convert_tracks(&mut q, AudioChannels::Adaptive), 0, "an adaptive Mix leaves them");
        assert_eq!(convert_tracks(&mut q, AudioChannels::Mono), 3, "the three that are 5.1 now");
    }

    #[test]
    fn clips_get_their_six_channels_spelled_out_on_5_1_and_lose_them_going_back() {
        const S: u16 = SILENT_CHANNEL;
        let to51 = |cur: &[u16], n| clip_channels(cur, n, AudioChannels::Surround51);
        assert_eq!(to51(&[], 2), Some(vec![0, 1, 0, 0, 0, 1]), "a stereo clip: sound on every channel");
        assert_eq!(to51(&[], 1), Some(vec![0; 6]), "a mono clip: on all six");
        assert_eq!(to51(&[1], 2), Some(vec![1; 6]), "a picked channel: on all six");
        assert_eq!(to51(&[1, 0], 2), Some(vec![1, 0, 1, 1, 1, 0]), "a swapped pair stays swapped");
        assert_eq!(to51(&[], 6), None, "a 5.1 file already is");
        assert_eq!(to51(&[0, 1, 2, 3, 4, 5], 6), None);
        assert_eq!(to51(&[], 0), None, "no audio, nothing to map");
        // and back
        let back = |cur: &[u16], n| clip_channels(cur, n, AudioChannels::Stereo);
        assert_eq!(back(&[0, 1, 0, 0, 0, 1], 2), Some(vec![]));
        assert_eq!(back(&[0; 6], 1), Some(vec![]));
        assert_eq!(back(&[1; 6], 2), Some(vec![1]));
        assert_eq!(back(&[1, 0, 1, 1, 1, 0], 2), Some(vec![1, 0]));
        assert_eq!(back(&[S, S, 0, S, S, S], 1), Some(vec![]), "an earlier version's centre-only mapping");
        assert_eq!(back(&[0, 1, S, S, S, S], 2), Some(vec![]));
        assert_eq!(back(&[0, 1, 2, 3, 4, 5], 6), None, "a 5.1 file folds down as it is");
        assert_eq!(back(&[1], 2), None, "a pick of the user's own is left");
    }

    #[test]
    fn a_pan_and_its_automation_follow_the_track_to_5_1_and_back() {
        let mut q = seq();
        q.audio_tracks[0].pan = -40.0;
        let mut lane = Param::new(ParamValue::Float(-40.0));
        lane.keyframes.push(Keyframe::new(Tick(0), ParamValue::Float(-40.0)));
        lane.keyframes.push(Keyframe::new(Tick::from_seconds_f64(1.0), ParamValue::Float(60.0)));
        q.audio_tracks[0].mixer.lanes.insert(LANE_PAN.into(), lane);
        convert_tracks(&mut q, AudioChannels::Surround51);
        let t = &q.audio_tracks[0];
        assert_eq!(t.lane_static(LANE_PAN51_X), Some(-40.0));
        assert_eq!(t.lane_keyframes(LANE_PAN51_X).len(), 2, "the automation is on the 5.1 panner now");
        convert_tracks(&mut q, AudioChannels::Stereo);
        assert_eq!(q.audio_tracks[0].lane_static(LANE_PAN), Some(-40.0));
    }
}
