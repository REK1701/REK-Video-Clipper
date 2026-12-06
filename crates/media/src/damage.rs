//! Remembering sound that would not decode. A codec source plays such a stretch as silence so that
//! playback and export carry on; this keeps that silence from being passed off as the file's own.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::MediaSource;

/// Different packets that must fail before a source counts as incomplete: one or two bad packets
/// are ordinary damage (a cut-off capture, a splice), not a format we cannot read.
pub const FAILED_PACKETS_LIMIT: usize = 3;

/// [`audio_decodes`] reads a file this long or shorter from end to end, a longer one in
/// `SAMPLES` stretches of `SAMPLE_SECONDS` spread along it.
const SAMPLES: i64 = 20;
const SAMPLE_SECONDS: i64 = 3;
/// A damaged header can claim any length; positions are not taken past this.
const MAX_CHECKED_SECONDS: i64 = 48 * 60 * 60;

/// What a source has failed to decode of its sound, for as long as it is open.
#[derive(Debug, Default)]
pub struct AudioDamage {
    /// `(stream, packet)` of failed packets; no more are kept once the limit is reached.
    failed: Mutex<BTreeSet<(usize, usize)>>,
    unreadable: AtomicBool,
}

impl AudioDamage {
    /// Packet `packet` of stream `stream` did not decode.
    pub fn packet_failed(&self, stream: usize, packet: usize) {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if failed.len() < FAILED_PACKETS_LIMIT {
            failed.insert((stream, packet));
        }
    }

    /// A stream cannot be decoded at all (no decoder for its format, or its data cannot be read).
    pub fn cannot_decode(&self) {
        self.unreadable.store(true, Ordering::Relaxed);
    }

    pub fn is_incomplete(&self) -> bool {
        self.unreadable.load(Ordering::Relaxed) || self.failed.lock().unwrap_or_else(PoisonError::into_inner).len() >= FAILED_PACKETS_LIMIT
    }
}

/// A quick look at whether every audio stream of `src` decodes: `Some(false)` when some of what was
/// read does not, `Some(true)` when all of it does, `None` when `keep_going` said stop. A short file
/// is read whole, a long one in stretches along it, so a fault confined to one spot between them can
/// be missed (a render still sees it: [`MediaSource::audio_incomplete`]).
pub fn audio_decodes(src: &dyn MediaSource, keep_going: &mut dyn FnMut() -> bool) -> Option<bool> {
    let info = src.info();
    let seconds = info.duration.seconds();
    let seconds = if seconds.is_finite() { (seconds.ceil().max(0.0) as i64).min(MAX_CHECKED_SECONDS) } else { 0 };
    for (stream, a) in info.audio_streams.iter().enumerate() {
        let rate = a.sample_rate.max(1);
        // one second at a time, so memory stays flat and a stop is answered quickly
        for second in checked_seconds(seconds) {
            if !keep_going() {
                return None;
            }
            if src.audio_stream(stream, second.saturating_mul(i64::from(rate)), rate as usize, rate).is_err() || src.audio_incomplete() {
                return Some(false);
            }
        }
    }
    Some(!src.audio_incomplete())
}

/// The seconds of a file `seconds` long that [`audio_decodes`] reads.
fn checked_seconds(seconds: i64) -> Vec<i64> {
    if seconds <= SAMPLES * SAMPLE_SECONDS {
        return (0..seconds).collect();
    }
    // the first stretch starts the file, the last one ends it
    let step = (seconds - SAMPLE_SECONDS) / (SAMPLES - 1);
    (0..SAMPLES).flat_map(|k| (0..SAMPLE_SECONDS).map(move |s| k * step + s)).collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_or_two_bad_packets_are_ordinary_damage() {
        let d = AudioDamage::default();
        assert!(!d.is_incomplete());
        d.packet_failed(0, 4);
        d.packet_failed(0, 4);
        d.packet_failed(0, 5);
        assert!(!d.is_incomplete(), "the same packet counts once");
        d.packet_failed(0, 9);
        assert!(d.is_incomplete());
    }

    #[test]
    fn a_long_file_is_sampled_from_its_start_to_its_end() {
        assert_eq!(checked_seconds(0), Vec::<i64>::new());
        assert_eq!(checked_seconds(45), (0..45).collect::<Vec<_>>());
        let long = checked_seconds(7263);
        assert_eq!(long.len(), 60);
        assert_eq!(long.first(), Some(&0));
        assert!(long.windows(2).all(|w| w[0] < w[1]), "{long:?}");
        assert!(long.last().is_some_and(|&s| (7200..7263).contains(&s)), "{long:?}");
    }

    #[test]
    fn a_stream_without_a_decoder_is_incomplete_at_once() {
        let d = AudioDamage::default();
        d.cannot_decode();
        assert!(d.is_incomplete());
    }
}
