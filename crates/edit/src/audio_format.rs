//! Sequence Settings ▸ Channel Format on a sequence that already has sound: the audio tracks take the new format with it.
//!
//! A clip needs nothing done to it: the mixer plays whatever channels a clip has as the format of the track it is on (a mono or
//! stereo clip on a 5.1 track is upmixed onto the front speakers, a 5.1 clip on a stereo or mono track is folded down, a clip's
//! own channel picks are kept). What belongs to the track is its pan: a stereo track's pan and its automation become the 5.1
//! panner's left-right position, and back.
//!
//! Adaptive tracks take any clip and stay as they are; an adaptive Mix leaves every track as it is.

use filmcraft_project::mixer::{LANE_PAN, LANE_PAN51_X};
use filmcraft_project::{AudioChannels, Sequence, Track};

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
