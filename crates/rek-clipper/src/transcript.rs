//! Transcripts / captions: parse YouTube json3, WebVTT and SRT into timed words + readable segments.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// text
    pub t: String,
    /// start seconds (media time)
    pub s: f64,
    /// end seconds
    pub e: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    /// index of first / last word (inclusive)
    pub first: usize,
    pub last: usize,
    pub s: f64,
    pub e: f64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub language: String,
    /// "youtube-captions", "youtube-auto", "imported"...
    pub source: String,
    pub words: Vec<Word>,
    pub segments: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub first: usize,
    pub last: usize,
    pub segment: usize,
    pub s: f64,
}

impl Transcript {
    pub fn from_words(language: &str, source: &str, mut words: Vec<Word>) -> Self {
        clean_words(&mut words);
        let segments = build_segments(&words);
        Transcript { language: language.into(), source: source.into(), words, segments }
    }

    /// A transcript whose words are already clean (the editor's own), so word indices stay as given.
    pub fn from_cleaned(language: &str, source: &str, words: Vec<Word>) -> Self {
        let segments = build_segments(&words);
        Transcript { language: language.into(), source: source.into(), words, segments }
    }

    /// Word range (inclusive) -> media time (start of first, end of last).
    pub fn time_range(&self, first: usize, last: usize) -> Option<(f64, f64)> {
        let a = self.words.get(first)?;
        let b = self.words.get(last.max(first))?;
        Some((a.s, b.e.max(a.s)))
    }

    /// Index of the word being spoken at (or just before) media time `t`.
    pub fn word_at(&self, t: f64) -> Option<usize> {
        if self.words.is_empty() {
            return None;
        }
        let i = self.words.partition_point(|w| w.s <= t);
        Some(i.saturating_sub(1))
    }

    pub fn segment_of_word(&self, w: usize) -> Option<usize> {
        let i = self.segments.partition_point(|s| s.last < w);
        self.segments.get(i).map(|_| i)
    }

    /// Case-insensitive phrase search over words (punctuation ignored). Empty query -> no hits.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let q: Vec<String> = query.split_whitespace().map(norm).filter(|s| !s.is_empty()).collect();
        if q.is_empty() {
            return Vec::new();
        }
        let norms: Vec<String> = self.words.iter().map(|w| norm(&w.t)).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + q.len() <= norms.len() {
            let ok = q.iter().enumerate().all(|(k, qt)| {
                let n = &norms[i + k];
                if k + 1 == q.len() { n.contains(qt.as_str()) } else { n == qt }
            });
            if ok {
                let last = i + q.len() - 1;
                out.push(Hit { first: i, last, segment: self.segment_of_word(i).unwrap_or(0), s: self.words[i].s });
                i = last + 1;
            } else {
                i += 1;
            }
        }
        out
    }

    /// The editor's transcript JSON (`transcript.set`): words in media time as exact ticks
    /// (254 016 000 000 per second).
    pub fn to_engine_json(&self) -> serde_json::Value {
        const TPS: f64 = 254_016_000_000.0;
        let words: Vec<serde_json::Value> =
            self.words.iter().map(|w| serde_json::json!({ "text": w.t, "start": (w.s * TPS).round() as i64, "end": (w.e * TPS).round() as i64 })).collect();
        serde_json::json!({ "language": self.language, "source": self.source, "speakers": [], "words": words })
    }

    /// Plain text of words first..=last.
    pub fn text_of(&self, first: usize, last: usize) -> String {
        let last = last.min(self.words.len().saturating_sub(1));
        if self.words.is_empty() || first > last {
            return String::new();
        }
        self.words[first..=last].iter().map(|w| w.t.as_str()).collect::<Vec<_>>().join(" ")
    }
}

fn norm(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// Make words monotonic, non-overlapping, with sane durations; drop empties.
pub fn clean_words(words: &mut Vec<Word>) {
    words.retain(|w| !w.t.trim().is_empty() && w.s.is_finite() && w.e.is_finite());
    words.sort_by(|a, b| a.s.partial_cmp(&b.s).unwrap_or(std::cmp::Ordering::Equal));
    // drop exact repeats (rolling captions)
    words.dedup_by(|b, a| a.t == b.t && (a.s - b.s).abs() < 0.011);
    let n = words.len();
    for i in 0..n {
        if words[i].s < 0.0 {
            words[i].s = 0.0;
        }
        let next_s = if i + 1 < n { Some(words[i + 1].s) } else { None };
        if words[i].e < words[i].s + 0.04 {
            words[i].e = words[i].s + 0.04;
        }
        if let Some(ns) = next_s {
            if words[i].e > ns {
                words[i].e = ns.max(words[i].s);
            }
        }
    }
}

/// Group words into readable lines.
pub fn build_segments(words: &[Word]) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for i in 0..words.len() {
        let count = i + 1 - start;
        let gap_after = words.get(i + 1).map(|n| n.s - words[i].e).unwrap_or(f64::INFINITY);
        let sentence_end = words[i].t.ends_with(['.', '?', '!']);
        let brk = i + 1 == words.len() || gap_after > 0.9 || (sentence_end && count >= 6) || count >= 22;
        if brk {
            out.push(Segment {
                first: start,
                last: i,
                s: words[start].s,
                e: words[i].e,
                text: words[start..=i].iter().map(|w| w.t.as_str()).collect::<Vec<_>>().join(" "),
            });
            start = i + 1;
        }
    }
    out
}

// ---------------------------------------------------------------- json3

#[derive(Deserialize)]
struct J3 {
    #[serde(default)]
    events: Vec<J3Event>,
}
#[derive(Deserialize)]
struct J3Event {
    #[serde(default, rename = "tStartMs")]
    t_start: Option<f64>,
    #[serde(default, rename = "dDurationMs")]
    d_dur: Option<f64>,
    #[serde(default)]
    segs: Option<Vec<J3Seg>>,
}
#[derive(Deserialize)]
struct J3Seg {
    #[serde(default)]
    utf8: String,
    #[serde(default, rename = "tOffsetMs")]
    t_offset: Option<f64>,
}

/// YouTube `json3` captions (word-level timing for auto captions).
pub fn parse_json3(text: &str, language: &str, source: &str) -> Result<Transcript, String> {
    let j: J3 = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not a json3 caption file: {e}"))?;
    let mut words = Vec::new();
    for ev in &j.events {
        let (Some(t0), Some(segs)) = (ev.t_start, ev.segs.as_ref()) else { continue };
        let ev_end = t0 + ev.d_dur.unwrap_or(0.0);
        // (start_ms, text) pieces
        let mut pieces: Vec<(f64, &str)> = Vec::new();
        for s in segs {
            let u = s.utf8.as_str();
            if u.trim().is_empty() {
                continue;
            }
            pieces.push((t0 + s.t_offset.unwrap_or(0.0), u));
        }
        for (pi, (ps, ptxt)) in pieces.iter().enumerate() {
            let pe = pieces.get(pi + 1).map(|p| p.0).unwrap_or(ev_end.max(*ps));
            let toks: Vec<&str> = ptxt.split_whitespace().collect();
            let total: usize = toks.iter().map(|t| t.chars().count().max(1)).sum::<usize>().max(1);
            let mut acc = 0usize;
            for tk in toks {
                let len = tk.chars().count().max(1);
                let ws = ps + (pe - ps) * (acc as f64 / total as f64);
                acc += len;
                let we = ps + (pe - ps) * (acc as f64 / total as f64);
                words.push(Word { t: decode_entities(tk), s: ws / 1000.0, e: we / 1000.0 });
            }
        }
    }
    let t = Transcript::from_words(language, source, words);
    if t.words.is_empty() {
        return Err("caption file has no text".into());
    }
    Ok(t)
}

// ---------------------------------------------------------------- vtt / srt

fn decode_entities(s: &str) -> String {
    s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// "00:01:02.500" / "01:02.500" / "00:01:02,500" -> seconds
fn parse_ts(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + sec)
}

struct Cue {
    s: f64,
    e: f64,
    lines: Vec<String>,
}

fn parse_cues(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let mut it = lines[ti].split("-->");
        let a = it.next().and_then(|x| parse_ts(x.trim()));
        let b = it.next().and_then(|x| parse_ts(x.trim().split_whitespace().next().unwrap_or("")));
        let (Some(s), Some(e)) = (a, b) else { continue };
        let body: Vec<String> = lines[ti + 1..].iter().map(|l| l.to_string()).collect();
        cues.push(Cue { s, e, lines: body });
    }
    cues
}

/// Split a cue line with optional `<00:00:01.500>` word tags into (start, text) pieces.
fn line_pieces(line: &str, cue_start: f64) -> (Vec<(f64, String)>, bool) {
    let mut pieces: Vec<(f64, String)> = Vec::new();
    let mut cur_t = cue_start;
    let mut buf = String::new();
    let mut tagged = false;
    let mut rest = line;
    while let Some(i) = rest.find('<') {
        buf.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('>') else {
            buf.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let tag = &after[..j];
        if let Some(t) = parse_ts(tag).filter(|_| tag.chars().next().is_some_and(|c| c.is_ascii_digit())) {
            if !buf.trim().is_empty() {
                pieces.push((cur_t, std::mem::take(&mut buf)));
            } else {
                buf.clear();
            }
            cur_t = t;
            tagged = true;
        }
        rest = &after[j + 1..];
    }
    buf.push_str(rest);
    if !buf.trim().is_empty() {
        pieces.push((cur_t, buf));
    }
    (pieces, tagged)
}

fn words_from_text(text: &str, s: f64, e: f64, out: &mut Vec<Word>) {
    let toks: Vec<&str> = text.split_whitespace().collect();
    let total: usize = toks.iter().map(|t| t.chars().count().max(1)).sum::<usize>().max(1);
    let mut acc = 0usize;
    for tk in toks {
        let l = tk.chars().count().max(1);
        let ws = s + (e - s) * (acc as f64 / total as f64);
        acc += l;
        let we = s + (e - s) * (acc as f64 / total as f64);
        out.push(Word { t: decode_entities(tk), s: ws, e: we });
    }
}

/// WebVTT or SRT.
pub fn parse_vtt_or_srt(text: &str, language: &str, source: &str) -> Result<Transcript, String> {
    let cues = parse_cues(text);
    if cues.is_empty() {
        return Err("no caption cues found".into());
    }
    let mut words = Vec::new();
    let mut prev_lines: Vec<String> = Vec::new();
    for c in &cues {
        // rolling auto-captions: if any line carries word-timing tags, only tagged lines are new text.
        let any_tagged = c.lines.iter().any(|l| line_pieces(l, c.s).1);
        let mut cur_lines = Vec::new();
        for l in &c.lines {
            let plain = decode_entities(&strip_tags(l)).trim().to_string();
            if plain.is_empty() {
                continue;
            }
            cur_lines.push(plain.clone());
            let (pieces, tagged) = line_pieces(l, c.s);
            if any_tagged {
                if !tagged {
                    continue;
                }
                for (pi, (ps, ptxt)) in pieces.iter().enumerate() {
                    let pe = pieces.get(pi + 1).map(|p| p.0).unwrap_or(c.e.max(*ps));
                    words_from_text(ptxt, *ps, pe, &mut words);
                }
            } else {
                if prev_lines.contains(&plain) {
                    continue;
                }
                words_from_text(&plain, c.s, c.e, &mut words);
            }
        }
        prev_lines = cur_lines;
    }
    let t = Transcript::from_words(language, source, words);
    if t.words.is_empty() {
        return Err("caption file has no text".into());
    }
    Ok(t)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut depth = false;
    for c in s.chars() {
        match c {
            '<' => depth = true,
            '>' => depth = false,
            _ if !depth => out.push(c),
            _ => {}
        }
    }
    out
}

/// Pick a parser from the file name / contents.
pub fn parse_any(file_name: &str, content: &str, language: &str, source: &str) -> Result<Transcript, String> {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".json3") || lower.ends_with(".json") || content.trim_start().starts_with('{') {
        parse_json3(content, language, source)
    } else {
        parse_vtt_or_srt(content, language, source)
    }
}

/// `video.en.json3` -> "en"
pub fn language_from_name(file_name: &str) -> String {
    let stem = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let parts: Vec<&str> = stem.split('.').collect();
    if parts.len() >= 3 {
        parts[parts.len() - 2].to_string()
    } else {
        "en".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json3_words_get_offsets() {
        let j = r#"{"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"hello"},{"utf8":" big","tOffsetMs":500},{"utf8":" world","tOffsetMs":1200}]},{"tStartMs":3000,"dDurationMs":1000,"segs":[{"utf8":"again."}]}]}"#;
        let t = parse_json3(j, "en", "x").unwrap();
        assert_eq!(t.words.len(), 4);
        assert!((t.words[0].s - 1.0).abs() < 1e-9);
        assert!((t.words[1].s - 1.5).abs() < 1e-9);
        assert!((t.words[2].s - 2.2).abs() < 1e-9);
        assert!(t.words[2].e <= t.words[3].s + 1e-9);
        assert_eq!(t.words[3].t, "again.");
    }

    #[test]
    fn vtt_plain_interpolates() {
        let v = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nhello there world\n\n00:00:03.000 --> 00:00:04.000\nsecond cue\n";
        let t = parse_vtt_or_srt(v, "en", "x").unwrap();
        assert_eq!(t.words.len(), 5);
        assert!((t.words[0].s - 1.0).abs() < 1e-9);
        assert!(t.words[3].s >= 3.0);
    }

    #[test]
    fn vtt_rolling_auto_captions_dedupe() {
        let v = "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\n\n00:00:00.000 --> 00:00:02.000\nfirst<00:00:00.500><c> line</c><00:00:01.000><c> here</c>\n\n00:00:02.000 --> 00:00:04.000\nfirst line here\nsecond<00:00:02.500><c> line</c><00:00:03.000><c> now</c>\n";
        let t = parse_vtt_or_srt(v, "en", "x").unwrap();
        let txt = t.words.iter().map(|w| w.t.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(txt, "first line here second line now");
        assert!((t.words[1].s - 0.5).abs() < 1e-9);
    }

    #[test]
    fn engine_json_has_tick_times() {
        let j = r#"{"events":[{"tStartMs":1000,"dDurationMs":1000,"segs":[{"utf8":"hello"}]}]}"#;
        let t = parse_json3(j, "en", "x").unwrap();
        let v = t.to_engine_json();
        assert_eq!(v["words"][0]["text"], "hello");
        assert_eq!(v["words"][0]["start"], 254_016_000_000i64);
        assert_eq!(v["language"], "en");
    }

    #[test]
    fn srt_works() {
        let s = "1\n00:00:01,000 --> 00:00:02,000\nHi &amp; bye\n";
        let t = parse_any("a.srt", s, "en", "x").unwrap();
        assert_eq!(t.words[1].t, "&");
    }

    #[test]
    fn search_finds_phrase_and_partial() {
        let j = r#"{"events":[{"tStartMs":0,"dDurationMs":4000,"segs":[{"utf8":"The quick brown fox jumps."}]}]}"#;
        let t = parse_json3(j, "en", "x").unwrap();
        let h = t.search("brown fox");
        assert_eq!(h.len(), 1);
        assert_eq!((h[0].first, h[0].last), (2, 3));
        assert_eq!(t.search("QUICK").len(), 1);
        assert!(t.search("").is_empty());
        assert!(t.search("zebra").is_empty());
    }

    #[test]
    fn segments_and_ranges() {
        let words: Vec<Word> = (0..30).map(|i| Word { t: format!("w{i}"), s: i as f64, e: i as f64 + 0.9 }).collect();
        let t = Transcript::from_words("en", "x", words);
        assert!(t.segments.len() >= 2);
        let (s, e) = t.time_range(3, 5).unwrap();
        assert_eq!(s, 3.0);
        assert!((e - 5.9).abs() < 1e-9);
        assert_eq!(t.word_at(4.5), Some(4));
        assert_eq!(language_from_name("clip.en.json3"), "en");
    }
}
