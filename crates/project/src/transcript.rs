//! Transcripts of media clips (Text panel ▸ Transcript).
//!
//! A [`Transcript`] belongs to one media item (`Project::transcripts`, keyed by the item id) and
//! lists the spoken [`Word`]s with their **media-time** bounds, so it stays valid however the clip
//! is trimmed, moved or reused: the sequence transcript is derived from the clip transcripts by
//! mapping each word through the track items that show it (`filmcraft_edit::transcript`).
//!
//! Speakers are numbered per transcript (`Word::speaker` indexes [`Transcript::speakers`]); the
//! Text panel shows and renames them by name, so two clips whose speakers share a name read as one
//! speaker in the sequence transcript.

use filmcraft_time::{Tick, TimeRange};
use serde::{Deserialize, Serialize};

/// One transcribed word.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// The word as written, with attached punctuation (`"Hello,"`). No surrounding spaces.
    pub text: String,
    /// Media time of the word's first sample.
    pub start: Tick,
    /// Media time just after the word (exclusive).
    pub end: Tick,
    /// Index into [`Transcript::speakers`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<u32>,
    /// Recogniser confidence 0..1 (1 for hand-made or corrected words).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub confidence: f32,
}

fn one() -> f32 {
    1.0
}
fn is_one(v: &f32) -> bool {
    *v == 1.0
}

impl Word {
    pub fn new(text: impl Into<String>, start: Tick, end: Tick) -> Self {
        Self { text: text.into(), start, end, speaker: None, confidence: 1.0 }
    }
    pub fn range(&self) -> TimeRange {
        TimeRange::from_bounds(self.start, self.end.max(self.start))
    }
    /// Lower-case text without leading/trailing punctuation (`"Um,"` → `"um"`), for search and
    /// filler-word matching.
    pub fn normalized(&self) -> String {
        normalize_word(&self.text)
    }
}

/// Lower-case `s` and trim punctuation and symbols from both ends (apostrophes inside a word stay:
/// `"Don't!"` → `"don't"`).
pub fn normalize_word(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// A speaker label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    pub name: String,
}

/// Longest speaker name [`Transcript::speaker_name`] hands out, in bytes.
pub const MAX_SPEAKER_NAME_BYTES: usize = 256;

/// Distinct speakers one transcript can label; [`Transcript::normalize`] drops larger indices.
pub const MAX_SPEAKERS: u32 = 1024;

/// The transcript of one media item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transcript {
    /// ISO 639-1 code of the spoken language (`"en"`).
    pub language: String,
    /// What produced it: a model id (`"whisper-base"`), `"imported"` or `"manual"`.
    pub source: String,
    pub speakers: Vec<Speaker>,
    /// Words in time order, non-overlapping.
    pub words: Vec<Word>,
}

impl Transcript {
    /// The speaker name of `word` (`"Speaker 2"` when the label list is short; `None` when the word
    /// has no speaker).
    ///
    /// The name is cut to [`MAX_SPEAKER_NAME_BYTES`]: every word of a derived transcript carries a
    /// copy, so one huge stored name must not be copied into thousands of words.
    pub fn speaker_name(&self, word: &Word) -> Option<String> {
        let i = word.speaker? as usize;
        Some(match self.speakers.get(i) {
            Some(s) => {
                let end = (0..=MAX_SPEAKER_NAME_BYTES.min(s.name.len())).rev().find(|&e| s.name.is_char_boundary(e)).unwrap_or(0);
                s.name[..end].to_string()
            }
            None => format!("Speaker {}", i + 1),
        })
    }

    /// The text of all words joined by spaces.
    pub fn text(&self) -> String {
        self.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Indices of the words overlapping the media range.
    pub fn words_in(&self, r: TimeRange) -> std::ops::Range<usize> {
        let a = self.words.partition_point(|w| w.end <= r.start);
        let b = self.words.partition_point(|w| w.start < r.end());
        a..b.max(a)
    }

    /// Sort words by time and make the transcript well formed: empty words dropped, `end >= start`,
    /// no overlaps (a word ends at the next one's start at the latest), speaker indices in range
    /// (missing labels are added as "Speaker N").
    pub fn normalize(&mut self) {
        self.words.retain(|w| !w.text.trim().is_empty());
        for w in &mut self.words {
            w.text = w.text.trim().to_string();
            if w.end < w.start {
                w.end = w.start;
            }
            w.confidence = w.confidence.clamp(0.0, 1.0);
        }
        self.words.sort_by_key(|w| (w.start, w.end));
        for i in 1..self.words.len() {
            let s = self.words[i].start;
            if self.words[i - 1].end > s {
                self.words[i - 1].end = s.max(self.words[i - 1].start);
            }
        }
        // The largest index sizes the label table, so a single hostile word must not make it
        // allocate billions of labels: indices past the ceiling lose their speaker.
        for w in &mut self.words {
            if w.speaker.is_some_and(|s| s >= MAX_SPEAKERS) {
                w.speaker = None;
            }
        }
        let max = self.words.iter().filter_map(|w| w.speaker).max();
        if let Some(m) = max {
            while self.speakers.len() <= m as usize {
                let n = self.speakers.len() + 1;
                self.speakers.push(Speaker { name: format!("Speaker {n}") });
            }
        }
    }

    /// Replace `find` with `replacement` in the words. One word to find (no spaces) matches the whole
    /// word, punctuation aside ("Lexi" in "Lexi's" does not, "Lexi," does), or any part of a word when
    /// `whole_word` is false. Several words match that run of words and are replaced by the
    /// replacement's words (none removes them), which share the time the old ones had; the
    /// punctuation at the ends of the run stays where it was. Replaced words count as corrected
    /// (confidence 1). Returns how many places were replaced.
    pub fn replace_words(&mut self, find: &str, replacement: &str, match_case: bool, whole_word: bool) -> usize {
        let fold = |s: &str| if match_case { s.to_string() } else { s.to_lowercase() };
        let needle: Vec<String> = find.split_whitespace().map(fold).collect();
        if needle.is_empty() {
            return 0;
        }
        let new_words: Vec<&str> = replacement.split_whitespace().collect();
        let core = |w: &Word| fold(w.text.trim_matches(|c: char| !c.is_alphanumeric()));
        let mut count = 0;
        if needle.len() == 1 && !whole_word {
            // any part of any word
            let find = fold(find.trim());
            for w in &mut self.words {
                let hay = fold(&w.text);
                // positions in `hay` are valid for `w.text` only when lower-casing kept the length
                if hay.len() != w.text.len() || !hay.contains(&find) {
                    continue;
                }
                let mut out = String::new();
                let mut rest = 0;
                while let Some(at) = hay[rest..].find(&find) {
                    out.push_str(&w.text[rest..rest + at]);
                    out.push_str(replacement.trim());
                    rest += at + find.len();
                    count += 1;
                }
                out.push_str(&w.text[rest..]);
                w.text = out;
                w.confidence = 1.0;
            }
            self.words.retain(|w| !w.text.trim().is_empty());
            return count;
        }
        let mut out: Vec<Word> = Vec::with_capacity(self.words.len());
        let mut i = 0;
        while i < self.words.len() {
            let n = needle.len();
            if i + n <= self.words.len() && (0..n).all(|k| core(&self.words[i + k]) == needle[k]) {
                let (first, last) = (&self.words[i], &self.words[i + n - 1]);
                let lead: String = first.text.chars().take_while(|c| !c.is_alphanumeric()).collect();
                let trail: String = last.text.chars().rev().take_while(|c| !c.is_alphanumeric()).collect::<Vec<_>>().into_iter().rev().collect();
                let (start, end) = (first.start, last.end.max(first.start));
                let span = i128::from(end.0) - i128::from(start.0);
                let k = new_words.len();
                for (j, text) in new_words.iter().enumerate() {
                    let at = |m: usize| crate::Tick(start.0 + (span * m as i128 / k as i128) as i64);
                    let mut t = String::new();
                    if j == 0 {
                        t.push_str(&lead);
                    }
                    t.push_str(text);
                    if j == k - 1 {
                        t.push_str(&trail);
                    }
                    out.push(Word { text: t, start: at(j), end: at(j + 1), speaker: first.speaker, confidence: 1.0 });
                }
                count += 1;
                i += n;
            } else {
                out.push(self.words[i].clone());
                i += 1;
            }
        }
        self.words = out;
        count
    }

    /// Validate the invariants [`Transcript::normalize`] establishes.
    pub fn check(&self) -> Result<(), String> {
        for (i, w) in self.words.iter().enumerate() {
            if w.end < w.start {
                return Err(format!("word {i} ({:?}) ends before it starts", w.text));
            }
            if i > 0 && self.words[i - 1].end > w.start {
                return Err(format!("word {i} ({:?}) overlaps the word before it", w.text));
            }
            if let Some(s) = w.speaker
                && s as usize >= self.speakers.len()
            {
                return Err(format!("word {i} has speaker {s}, but there are {} speakers", self.speakers.len()));
            }
        }
        Ok(())
    }
}

/// One line of an embedded subtitle / closed-caption track: shown from `start` to `end` (media time).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceCue {
    pub start: Tick,
    pub end: Tick,
    pub text: String,
}

/// A subtitle or closed-caption track read from inside a media file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceCaptionTrack {
    /// What the menu shows: "English (subtitles)".
    pub label: String,
    pub language: String,
    /// `text` (a subtitle stream) or `closedCaption` (CEA-608/708).
    pub kind: String,
    pub cues: Vec<SourceCue>,
}

impl SourceCaptionTrack {
    /// The text shown at media time `t`, if any.
    pub fn cue_at(&self, t: Tick) -> Option<&SourceCue> {
        let i = self.cues.partition_point(|c| c.end <= t);
        self.cues.get(i).filter(|c| c.start <= t)
    }
}

/// The embedded caption tracks of a media item, read with Clip ▸ Read Embedded Captions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceCaptions {
    pub tracks: Vec<SourceCaptionTrack>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, a: i64, b: i64) -> Word {
        Word::new(t, Tick(a), Tick(b))
    }

    #[test]
    fn normalize_sorts_clamps_and_labels() {
        let mut t = Transcript { words: vec![w("b", 10, 30), w(" a ", 0, 15), w("", 40, 50), w("c", 35, 20)], ..Default::default() };
        t.words[0].speaker = Some(1);
        t.normalize();
        assert_eq!(t.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(t.words[0].end, Tick(10));
        assert_eq!(t.words[2].end, Tick(35));
        assert_eq!(t.speakers.len(), 2);
        assert_eq!(t.speaker_name(&t.words[1]).as_deref(), Some("Speaker 2"));
        t.check().unwrap();
    }

    #[test]
    fn a_huge_speaker_name_is_cut_at_a_character_boundary() {
        let name = "é".repeat(MAX_SPEAKER_NAME_BYTES); // two bytes each: the cut lands on a boundary
        let mut t = Transcript { words: vec![w("a", 0, 10)], speakers: vec![Speaker { name: name.clone() }], ..Default::default() };
        t.words[0].speaker = Some(0);
        let got = t.speaker_name(&t.words[0]).unwrap();
        assert_eq!(got.len(), MAX_SPEAKER_NAME_BYTES);
        assert!(name.starts_with(&got));
        t.speakers[0].name = "Ann".into();
        assert_eq!(t.speaker_name(&t.words[0]).as_deref(), Some("Ann"));
    }

    #[test]
    fn hostile_speaker_index_does_not_size_the_label_table() {
        let mut t = Transcript { words: vec![w("a", 0, 10), w("b", 10, 20)], ..Default::default() };
        t.words[0].speaker = Some(u32::MAX);
        t.words[1].speaker = Some(MAX_SPEAKERS - 1);
        t.normalize();
        assert_eq!(t.words[0].speaker, None);
        assert_eq!(t.speakers.len(), MAX_SPEAKERS as usize);
        t.check().unwrap();
    }

    #[test]
    fn words_in_range_and_normalized() {
        let t = Transcript { words: vec![w("Um,", 0, 10), w("Don't!", 10, 20), w("go", 25, 30)], ..Default::default() };
        assert_eq!(t.words_in(TimeRange::from_bounds(Tick(5), Tick(24))), 0..2);
        assert_eq!(t.words_in(TimeRange::from_bounds(Tick(20), Tick(25))), 2..2);
        assert_eq!(t.words[0].normalized(), "um");
        assert_eq!(t.words[1].normalized(), "don't");
        assert_eq!(t.text(), "Um, Don't! go");
    }

    fn spoken(text: &str) -> Transcript {
        let mut t = Transcript::default();
        for (i, w) in text.split_whitespace().enumerate() {
            t.words.push(Word::new(w, crate::Tick(i as i64 * 1000), crate::Tick(i as i64 * 1000 + 900)));
        }
        t
    }

    #[test]
    fn a_word_is_replaced_whole_with_its_punctuation_kept() {
        let mut t = spoken("Then Lyric, said Lyrical things.");
        assert_eq!(t.replace_words("lyric", "Lyra", false, true), 1, "only the whole word");
        assert_eq!(t.text(), "Then Lyra, said Lyrical things.");
        assert_eq!(t.replace_words("lyric", "Lyra", true, true), 0, "case matters when asked");
        // inside words too
        assert_eq!(t.replace_words("ical", "ic", true, false), 1);
        assert_eq!(t.text(), "Then Lyra, said Lyric things.");
        assert!(t.words.iter().filter(|w| w.text.starts_with("Lyr")).all(|w| w.confidence == 1.0 || w.text == "Lyric"));
    }

    #[test]
    fn a_phrase_is_replaced_by_other_words_sharing_its_time() {
        let mut t = spoken("so Nebuchadnezzar the king, said");
        assert_eq!(t.replace_words("the king", "his majesty the king", false, true), 1);
        assert_eq!(t.text(), "so Nebuchadnezzar his majesty the king, said");
        let words: Vec<_> = t.words.iter().map(|w| (w.start.0, w.end.0)).collect();
        // the two old words (2000..3900) became four words filling the same time, in order
        assert_eq!((words[2].0, words[5].1), (2000, 3900), "{words:?}");
        assert!(words.windows(2).all(|w| w[0].1 <= w[1].0));
        // none removes the words
        assert_eq!(t.replace_words("his majesty", "", false, true), 1);
        assert_eq!(t.text(), "so Nebuchadnezzar the king, said");
        assert_eq!(t.replace_words("", "x", false, true), 0);
    }
}
