//! Energy-based tightening of word bounds.
//!
//! Attention alignment places every word boundary on the next word's start, so silence between
//! words is absorbed into the word before it (and leading silence into the first word). Pause
//! detection and text-based editing need the silences, so each word's start and end are moved
//! inward past 10 ms frames whose level is below a threshold set between the clip's noise floor
//! (10th percentile of the levels of frames above −100 dBFS) and its speech level (95th percentile): 30 % of the way up,
//! and at least 6 dB above the floor. A word keeps at least 60 ms.

use filmcraft_project::Word;

use crate::{SAMPLE_RATE, TICKS_PER_SAMPLE};

const FRAME: usize = (SAMPLE_RATE / 100) as usize;
const MIN_WORD_FRAMES: usize = 6;

/// Frame levels in dBFS (10 ms RMS).
pub fn frame_db(audio: &[f32]) -> Vec<f32> {
    audio
        .chunks(FRAME)
        .map(|c| {
            let e = c.iter().map(|v| v * v).sum::<f32>() / c.len().max(1) as f32;
            10.0 * (e + 1e-12).log10()
        })
        .collect()
}

/// The speech/silence threshold in dBFS.
pub fn threshold(db: &[f32]) -> f32 {
    if db.is_empty() {
        return -60.0;
    }
    // digital silence (< −100 dBFS) would drag the floor far below the recording's own noise
    let mut s: Vec<f32> = db.iter().copied().filter(|v| *v > -100.0).collect();
    if s.is_empty() {
        return -60.0;
    }
    s.sort_by(f32::total_cmp);
    let q = |p: f32| s[((s.len() - 1) as f32 * p) as usize];
    let (floor, speech) = (q(0.10), q(0.95));
    (floor + 0.3 * (speech - floor)).max(floor + 6.0)
}

/// The level (dBFS) a 10 ms frame has to reach to count as voiced: 9 dB over the clip's noise floor (its 5th percentile
/// among frames above −100 dBFS, so a clip of unbroken talk has its quietest speech for a floor and still counts the
/// rest), and never below −65 dBFS. Infinity when the clip is digital silence: nothing in it is voiced. A recognizer
/// given a stretch with nothing voiced in it makes words up ("you", "Thank you."), so it is not given one.
pub fn voiced_level(db: &[f32]) -> f32 {
    let mut s: Vec<f32> = db.iter().copied().filter(|v| *v > -100.0).collect();
    if s.is_empty() {
        return f32::INFINITY;
    }
    s.sort_by(f32::total_cmp);
    let floor = s.get(((s.len() - 1) as f32 * 0.05) as usize).copied().unwrap_or(-100.0);
    (floor + 9.0).max(-65.0)
}

/// How many frames of `db` from `start` for `len` frames are voiced (at `level`, see [`voiced_level`]).
pub fn voiced_frames(db: &[f32], level: f32, start: usize, len: usize) -> usize {
    let end = start.saturating_add(len).min(db.len());
    db.get(start..end).map_or(0, |f| f.iter().filter(|v| **v >= level).count())
}

/// Remove the words that sit on nothing voiced (no frame at the voiced level within 30 ms of them): a recognizer's
/// inventions over silence. Returns how many went.
pub fn drop_unvoiced(audio: &[f32], words: &mut Vec<Word>) -> usize {
    let db = frame_db(audio);
    let level = voiced_level(&db);
    let frame_ticks = TICKS_PER_SAMPLE * FRAME as i64;
    let before = words.len();
    words.retain(|w| {
        let a = (w.start.0 / frame_ticks).max(0) as usize;
        let b = (((w.end.0 + frame_ticks - 1) / frame_ticks).max(0) as usize).max(a + 1);
        voiced_frames(&db, level, a.saturating_sub(3), b - a.saturating_sub(3) + 3) > 0
    });
    before - words.len()
}

/// Move word bounds inward past silent frames (see the module docs).
pub fn tighten_words(audio: &[f32], words: &mut [Word]) {
    let db = frame_db(audio);
    if db.is_empty() {
        return;
    }
    let th = threshold(&db);
    let frame_ticks = TICKS_PER_SAMPLE * FRAME as i64;
    for w in words {
        let a = (w.start.0 / frame_ticks).max(0) as usize;
        let b = (((w.end.0 + frame_ticks - 1) / frame_ticks).max(0) as usize).min(db.len());
        if b <= a + MIN_WORD_FRAMES {
            continue;
        }
        let mut s = a;
        while s + MIN_WORD_FRAMES < b && db[s] < th {
            s += 1;
        }
        let mut e = b;
        while e > s + MIN_WORD_FRAMES && db[e - 1] < th {
            e -= 1;
        }
        // nothing voiced at all: leave the word alone
        if (s..e).all(|f| db[f] < th) {
            continue;
        }
        if s > a {
            w.start = filmcraft_time::Tick(s as i64 * frame_ticks);
        }
        if e < b {
            w.end = filmcraft_time::Tick(e as i64 * frame_ticks).max(w.start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seconds_tick;

    #[test]
    fn silence_is_trimmed_from_words() {
        // 0.0–0.5 silence, 0.5–1.0 tone, 1.0–2.0 silence, 2.0–2.5 tone
        let mut audio: Vec<f32> = (0..40_000).map(|i| if i % 2 == 0 { 0.0001 } else { 0.0 }).collect();
        for i in (8_000..16_000).chain(32_000..40_000) {
            audio[i] = 0.3 * (i as f32 * 0.2).sin();
        }
        let mut w = vec![Word::new("a", seconds_tick(0.0), seconds_tick(2.0)), Word::new("b", seconds_tick(2.0), seconds_tick(2.5))];
        tighten_words(&audio, &mut w);
        assert_eq!(w[0].start, seconds_tick(0.5));
        assert_eq!(w[0].end, seconds_tick(1.0));
        assert_eq!((w[1].start, w[1].end), (seconds_tick(2.0), seconds_tick(2.5)));
    }
}

#[cfg(test)]
mod voiced_tests {
    use super::*;
    use crate::seconds_tick;

    /// 1 s of quiet noise, 1 s of a tone, 3 s of quiet noise (16 kHz).
    fn clip() -> Vec<f32> {
        let mut audio: Vec<f32> = (0..80_000).map(|i| if i % 2 == 0 { 0.0003 } else { -0.0003 }).collect();
        for (i, v) in audio.iter_mut().enumerate().take(32_000).skip(16_000) {
            *v = 0.3 * (i as f32 * 0.2).sin();
        }
        audio
    }

    #[test]
    fn digital_silence_has_nothing_voiced() {
        let db = frame_db(&vec![0.0; 32_000]);
        assert_eq!(voiced_frames(&db, voiced_level(&db), 0, db.len()), 0);
    }

    #[test]
    fn only_the_tone_is_voiced() {
        let db = frame_db(&clip());
        let level = voiced_level(&db);
        assert_eq!(voiced_frames(&db, level, 0, 100), 0, "the noise before it");
        assert_eq!(voiced_frames(&db, level, 100, 100), 100, "the tone");
        assert_eq!(voiced_frames(&db, level, 200, 300), 0, "the noise after it");
    }

    #[test]
    fn words_over_silence_go_and_words_over_sound_stay() {
        let mut w = vec![
            Word::new("said", seconds_tick(1.0), seconds_tick(1.8)),
            Word::new("you", seconds_tick(2.5), seconds_tick(3.5)),
            Word::new("edge", seconds_tick(2.1), seconds_tick(2.3)),
        ];
        w.sort_by_key(|x| x.start);
        // "edge" starts 0.1 s after the tone ends: more than 30 ms away, so it sits on silence too
        let gone = drop_unvoiced(&clip(), &mut w);
        assert_eq!(gone, 2);
        assert_eq!(w.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["said"]);
        // a word touching the sound stays (within 30 ms of it)
        let mut near = vec![Word::new("near", seconds_tick(2.02), seconds_tick(2.5))];
        assert_eq!(drop_unvoiced(&clip(), &mut near), 0);
    }
}
