//! `transcript.applyText`: edit the sequence transcript as text, like a document.
//!
//! The Text panel's Edit mode shows the transcript as one block of text. When the editing is done,
//! the new text is compared word by word with the words the sequence transcript has, and only the
//! differences are applied: a word that was not touched keeps its time, speaker and confidence; a
//! changed run of words is replaced by the new words, which share the time the old ones had; a
//! deleted word is removed; a word typed in is placed in the pause after the word before it. The
//! words of the media items (a transcript belongs to the media, not to a clip) are what changes, in
//! one undo step.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::commands::{bad, str_p};
use crate::{Result, Session};
use filmcraft_edit::transcript::SeqWord;
use filmcraft_project::{ItemId, Word};
use filmcraft_time::{TICKS_PER_SECOND, Tick};

/// Most differences (inserted plus deleted words) one application compares: a text rewritten from
/// top to bottom is refused rather than compared for a long time.
const MAX_DIFFERENCES: usize = 2_000;

/// A pause given to a word typed in where the speech has none.
const NEW_WORD: Tick = Tick(TICKS_PER_SECOND / 5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Keep,
    /// The old word at this index is not in the new text.
    Delete(usize),
    /// The new word at this index is not in the old text.
    Insert(usize),
}

/// The shortest edit script from `a` to `b` (Myers' O(ND) algorithm), or `None` when it needs more
/// than `max` single-word edits.
fn diff(a: &[&str], b: &[&str], max: usize) -> Option<Vec<Edit>> {
    // what both ends share is no work
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a_mid, b_mid) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let mut out = vec![Edit::Keep; prefix];
    let middle = myers(a_mid, b_mid, max)?;
    out.extend(middle.into_iter().map(|e| match e {
        Edit::Keep => Edit::Keep,
        Edit::Delete(i) => Edit::Delete(i + prefix),
        Edit::Insert(j) => Edit::Insert(j + prefix),
    }));
    out.extend(std::iter::repeat_n(Edit::Keep, suffix));
    Some(out)
}

fn myers(a: &[&str], b: &[&str], max: usize) -> Option<Vec<Edit>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 {
        return Some((0..b.len()).map(Edit::Insert).collect());
    }
    if m == 0 {
        return Some((0..a.len()).map(Edit::Delete).collect());
    }
    let max_d = ((n + m) as usize).min(max) as isize;
    let off = max_d + 1;
    let mut v = vec![0isize; (2 * max_d + 3) as usize];
    // the furthest x on each diagonal as it was before each round
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max_d {
        // diagonals -d-1 ..= d+1 (what round d reads)
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let down = k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]);
            let mut x = if down { v[(off + k + 1) as usize] } else { v[(off + k - 1) as usize] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, a, b, d));
            }
        }
    }
    None
}

fn backtrack(trace: &[Vec<isize>], a: &[&str], b: &[&str], last: isize) -> Vec<Edit> {
    let (mut x, mut y) = (a.len() as isize, b.len() as isize);
    let mut edits = Vec::new();
    for d in (0..=last).rev() {
        let snapshot = &trace[d as usize];
        // snapshot[i] is the furthest x on diagonal i - d - 1
        let at = |k: isize| -> isize { snapshot.get((k + d + 1) as usize).copied().unwrap_or(0) };
        let k = x - y;
        let down = k == -d || (k != d && at(k - 1) < at(k + 1));
        let prev_k = if down { k + 1 } else { k - 1 };
        let (prev_x, prev_y) = if d == 0 { (0, 0) } else { (at(prev_k), at(prev_k) - prev_k) };
        while x > prev_x && y > prev_y {
            edits.push(Edit::Keep);
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            if x == prev_x {
                edits.push(Edit::Insert(prev_y as usize));
            } else {
                edits.push(Edit::Delete(prev_x as usize));
            }
        }
        x = prev_x;
        y = prev_y;
    }
    edits.reverse();
    edits
}

/// What to do with the words of one media item's transcript.
#[derive(Default)]
struct ItemChange {
    /// Words (by index in the item's transcript) to remove.
    remove: BTreeSet<usize>,
    /// New words placed before the word at this index (an index past the last word appends).
    before: BTreeMap<usize, Vec<Word>>,
    /// Words that end earlier than they did, to leave room for a word typed in after them.
    shorten: BTreeMap<usize, Tick>,
    /// Words that start later than they did, to leave room for a word typed in before them.
    delay: BTreeMap<usize, Tick>,
}

/// `n` new words sharing `[start, end]` in turn, copying the speaker of `like`.
fn spread(words: &[&str], start: Tick, end: Tick, like: Option<u32>) -> Vec<Word> {
    let k = words.len().max(1) as i128;
    let span = (i128::from(end.0) - i128::from(start.0)).max(0);
    words
        .iter()
        .enumerate()
        .map(|(j, text)| {
            let at = |m: i128| Tick(start.0 + (span * m / k) as i64);
            Word { text: (*text).to_string(), start: at(j as i128), end: at(j as i128 + 1), speaker: like, confidence: 1.0 }
        })
        .collect()
}

pub(crate) fn apply_text(s: &mut Session, p: &Value) -> Result<Value> {
    // (placed where the words are said: a word typed in goes into the pause there is, else takes a share of the word before it)
    const CMD: &str = "transcript.applyText";
    let text = str_p(p, "text").ok_or_else(|| bad(CMD, "`text` is required"))?;
    let old: Vec<SeqWord> = crate::transcript::sequence_words(s);
    if old.is_empty() {
        return Err(bad(CMD, "the sequence has no transcript"));
    }
    let new: Vec<&str> = text.split_whitespace().collect();
    apply_words(s, &old, &new, false)
}

/// The transcript words under a caption and what they become when the caption's text changes from what it was to
/// `new_text`: each difference between the old and the new text is made to the word it lines up with. The caption
/// does not have to be word for word what the transcript says (a word of it may have been corrected by hand before):
/// a change is carried to the words that still line up (case and punctuation aside), and one in a stretch that
/// does not (a word that has no counterpart) is left to the caption alone. `None` when no word is under the caption.
pub(crate) fn caption_edit_words(s: &Session, caption: filmcraft_project::ClipId, new_text: &str) -> Option<(Vec<SeqWord>, Vec<String>)> {
    let (_, c) = s.active_sequence()?.find_caption(caption)?;
    let (start, end) = (c.start, c.end());
    let words: Vec<SeqWord> = crate::transcript::sequence_words(s)
        .into_iter()
        .filter(|w| {
            let mid = Tick(w.start.0 + (w.end.0 - w.start.0) / 2);
            mid >= start && mid < end
        })
        .collect();
    if words.is_empty() {
        return None;
    }
    let old: Vec<&str> = c.text.split_whitespace().collect();
    let new: Vec<&str> = new_text.split_whitespace().collect();
    let core = |t: &str| t.trim_matches(|ch: char| !ch.is_alphanumeric()).to_lowercase();
    // which word each word of the old caption is: the longest run of matching words, found by the same diff
    let old_core: Vec<String> = old.iter().map(|t| core(t)).collect();
    let word_core: Vec<String> = words.iter().map(|w| core(&w.text)).collect();
    let (oc, wc): (Vec<&str>, Vec<&str>) = (old_core.iter().map(String::as_str).collect(), word_core.iter().map(String::as_str).collect());
    let mut word_of_old: Vec<Option<usize>> = vec![None; old.len()];
    let (mut o, mut w) = (0usize, 0usize);
    for e in diff(&oc, &wc, MAX_DIFFERENCES)? {
        match e {
            Edit::Keep => {
                word_of_old[o] = Some(w);
                o += 1;
                w += 1;
            }
            Edit::Delete(_) => o += 1,
            Edit::Insert(_) => w += 1,
        }
    }
    // nothing of the caption is in the transcript: its edits are the caption's own
    if word_of_old.iter().all(Option::is_none) {
        return None;
    }
    // the changes, old word by old word: words deleted, and words put before a word (or at the end)
    let mut deleted: BTreeSet<usize> = BTreeSet::new();
    let mut put_before: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let (mut o, mut last_mapped): (usize, Option<usize>) = (0, None);
    let edits = diff(&old, &new, MAX_DIFFERENCES)?;
    let mut i = 0;
    while i < edits.len() {
        if edits[i] == Edit::Keep {
            last_mapped = word_of_old[o].or(last_mapped);
            o += 1;
            i += 1;
            continue;
        }
        let (mut dels, mut ins) = (Vec::new(), Vec::new());
        while i < edits.len() {
            match edits[i] {
                Edit::Keep => break,
                Edit::Delete(x) => dels.push(x),
                Edit::Insert(y) => ins.push(new[y].to_string()),
            }
            i += 1;
        }
        let mapped: Vec<usize> = dels.iter().filter_map(|x| word_of_old[*x]).collect();
        // what was there is not the transcript's (it has no word): nothing to follow
        if !dels.is_empty() && mapped.is_empty() {
            o += dels.len();
            continue;
        }
        deleted.extend(mapped.iter().copied());
        if !ins.is_empty() {
            // a replacement goes where the first replaced word was; words put in go after the word before them, or, when that
            // has no counterpart, before the word after them, else after the nearest word before that has one
            let after_prev = o.checked_sub(1).and_then(|p| word_of_old[p]).map(|w| w + 1);
            let before_next = dels.last().map_or(o, |l| l + 1);
            let before_next = word_of_old.get(before_next).copied().flatten();
            let Some(before) = mapped.first().copied().or(after_prev).or(before_next) else {
                // no word beside it lines up: nothing says where in the transcript it goes
                o += dels.len();
                continue;
            };
            put_before.entry(before).or_default().extend(ins);
        }
        o += dels.len();
        last_mapped = dels.iter().rev().find_map(|x| word_of_old[*x]).or(last_mapped);
    }
    let mut after: Vec<String> = Vec::new();
    for (j, word) in words.iter().enumerate() {
        if let Some(extra) = put_before.get(&j) {
            after.extend(extra.iter().cloned());
        }
        if !deleted.contains(&j) {
            after.push(word.text.clone());
        }
    }
    if let Some(extra) = put_before.get(&words.len()) {
        after.extend(extra.iter().cloned());
    }
    Some((words, after))
}

/// Apply the words of a text to the words `old` stand for (see [`apply_text`]). With `inside`, a word typed in always takes
/// its time from the word beside it (never from the pause around the words), so that it stays inside the stretch `old`
/// covers: a caption's words stay under that caption.
pub(crate) fn apply_words(s: &mut Session, old: &[SeqWord], new: &[&str], inside: bool) -> Result<Value> {
    const CMD: &str = "transcript.applyText";
    let new: Vec<&str> = new.to_vec();
    let old_text: Vec<&str> = old.iter().map(|w| w.text.as_str()).collect();
    let edits = diff(&old_text, &new, MAX_DIFFERENCES)
        .ok_or_else(|| bad(CMD, format!("more than {MAX_DIFFERENCES} words changed at once: apply the text in smaller parts")))?;
    if edits.iter().all(|e| *e == Edit::Keep) {
        return Ok(json!({"changed": 0}));
    }
    // the media item's own words, with the times and speakers they have
    let source = |w: &SeqWord| s.project.transcripts.get(&w.item).and_then(|t| t.words.get(w.index)).cloned();

    let mut changes: BTreeMap<ItemId, ItemChange> = BTreeMap::new();
    let (mut replaced, mut removed, mut added) = (0usize, 0usize, 0usize);
    // hunks: runs of non-Keep edits, with the old word before them
    let mut i = 0;
    let mut prev_old: Option<usize> = None;
    let mut next_old = 0usize;
    while i < edits.len() {
        if edits[i] == Edit::Keep {
            prev_old = Some(next_old);
            next_old += 1;
            i += 1;
            continue;
        }
        let (mut dels, mut ins) = (Vec::new(), Vec::new());
        while i < edits.len() {
            match edits[i] {
                Edit::Keep => break,
                Edit::Delete(a) => dels.push(a),
                Edit::Insert(b) => ins.push(b),
            }
            i += 1;
        }
        next_old += dels.len();
        let new_words: Vec<&str> = ins.iter().map(|b| new[*b]).collect();
        removed += dels.len().saturating_sub(new_words.len());
        added += new_words.len().saturating_sub(dels.len());
        replaced += dels.len().min(new_words.len());
        if let Some(first) = dels.first().map(|a| &old[*a]) {
            // the new words take the place of the old ones, in the media of the first of them and in the time of its words
            let item = first.item;
            let mut group: Vec<&SeqWord> = dels.iter().map(|a| &old[*a]).filter(|w| w.item == item).collect();
            group.sort_by_key(|w| w.index);
            let (Some(a), Some(b)) = (group.first().and_then(|w| source(w)), group.last().and_then(|w| source(w))) else { continue };
            for w in &dels.iter().map(|a| &old[*a]).collect::<Vec<_>>() {
                changes.entry(w.item).or_default().remove.insert(w.index);
            }
            if !new_words.is_empty() {
                let at = group.first().map_or(0, |w| w.index);
                changes.entry(item).or_default().before.entry(at).or_default().extend(spread(&new_words, a.start, b.end.max(a.start), a.speaker));
            }
        } else {
            // words typed in between old ones: after the word before them (else before the word after them)
            let prev = prev_old.map(|p| &old[p]);
            let next = old.get(next_old);
            let (item, at) = match (prev, next) {
                (Some(p), _) => (p.item, p.index + 1),
                (None, Some(n)) => (n.item, n.index),
                (None, None) => continue,
            };
            let item_words = s.project.transcripts.get(&item).map(|t| &t.words);
            let before = prev.filter(|p| p.item == item).and_then(|p| item_words.and_then(|w| w.get(p.index)));
            let after = item_words.and_then(|w| w.get(at));
            let m = new_words.len() as i64;
            let want = Tick(NEW_WORD.0 * m);
            let (start, end, speaker) = match (before, after) {
                (Some(b), a) => {
                    let room = a.map_or(want, |a| Tick(a.start.0 - b.end.0));
                    if inside {
                        // the last part of the word before (half of it), which it gives up
                        let give = Tick((b.end.0 - b.start.0) / 2);
                        changes.entry(item).or_default().shorten.insert(at - 1, Tick(b.end.0 - give.0));
                        (Tick(b.end.0 - give.0), b.end, b.speaker)
                    } else if room.0 >= want.0 / 4 {
                        (b.end, Tick(b.end.0 + room.0.min(want.0)), b.speaker)
                    } else {
                        // no pause to speak of: the word before gives up the end of its time
                        let give = Tick((b.end.0 - b.start.0) / 2).min(want);
                        changes.entry(item).or_default().shorten.insert(at - 1, Tick(b.end.0 - give.0));
                        (Tick(b.end.0 - give.0), Tick(b.end.0 + room.0.max(0)), b.speaker)
                    }
                }
                (None, Some(a)) if inside => {
                    // the first part of the word after (half of it), which it gives up
                    let give = Tick((a.end.0 - a.start.0) / 2);
                    changes.entry(item).or_default().delay.insert(at, Tick(a.start.0 + give.0));
                    (a.start, Tick(a.start.0 + give.0), a.speaker)
                }
                (None, Some(a)) => {
                    // before the first word: not earlier than the clip starts, or it would not be heard
                    let clip_start = next.and_then(|n| s.active_sequence().and_then(|q| q.find_item(n.clip))).map_or(Tick::ZERO, |(_, it)| it.source_in);
                    (Tick((a.start.0 - want.0).max(clip_start.0).min(a.start.0)), a.start, a.speaker)
                }
                (None, None) => continue,
            };
            let end = end.max(Tick(start.0 + 1));
            changes.entry(item).or_default().before.entry(at).or_default().extend(spread(&new_words, start, end, speaker));
        }
    }
    if changes.is_empty() {
        return Ok(json!({"changed": 0}));
    }
    s.edit("Edit Transcript Text", |pr, _| {
        for (item, c) in changes {
            let Some(t) = pr.transcripts.get_mut(&item).map(Arc::make_mut) else { continue };
            let original = std::mem::take(&mut t.words);
            let original_len = original.len();
            let mut words: Vec<Word> = Vec::with_capacity(original_len + 8);
            for (idx, mut w) in original.into_iter().enumerate() {
                if let Some(extra) = c.before.get(&idx) {
                    words.extend(extra.iter().cloned());
                }
                if let Some(end) = c.shorten.get(&idx) {
                    w.end = *end;
                }
                if let Some(start) = c.delay.get(&idx) {
                    w.start = *start;
                }
                if !c.remove.contains(&idx) {
                    words.push(w);
                }
            }
            // words typed in after the last one
            for extra in c.before.range(original_len..).map(|(_, extra)| extra) {
                words.extend(extra.iter().cloned());
            }
            t.words = words;
            t.normalize();
        }
        Ok(())
    })?;
    Ok(json!({"changed": replaced + removed + added, "replaced": replaced, "removed": removed, "added": added}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(a: &[&str], edits: &[Edit], b: &[&str]) -> Vec<String> {
        // replay an edit script on `a`, taking inserted words from `b`
        let (mut out, mut i) = (Vec::new(), 0);
        for e in edits {
            match e {
                Edit::Keep => {
                    out.push(a[i].to_string());
                    i += 1;
                }
                Edit::Delete(x) => {
                    assert_eq!(*x, i, "deletes come in order");
                    i += 1;
                }
                Edit::Insert(j) => out.push(b[*j].to_string()),
            }
        }
        assert_eq!(i, a.len());
        out
    }

    #[test]
    fn the_edit_script_turns_the_old_words_into_the_new() {
        let cases: [(&str, &str); 8] = [
            ("a b c", "a b c"),
            ("a b c", "a x c"),
            ("a b c", "a c"),
            ("a b c", "a b x c"),
            ("", "a b"),
            ("a b", ""),
            ("a b c d e f", "x b y d e z q"),
            ("the quick brown fox", "quick the brown fox jumps"),
        ];
        for (a, b) in cases {
            let (a, b): (Vec<&str>, Vec<&str>) = (a.split_whitespace().collect(), b.split_whitespace().collect());
            let edits = diff(&a, &b, 1_000).expect("small");
            assert_eq!(apply(&a, &edits, &b), b, "{a:?} -> {b:?}: {edits:?}");
        }
    }

    #[test]
    fn the_script_is_as_short_as_the_best_one() {
        // one word changed is a delete and an insert, not a rewrite
        let a: Vec<&str> = "one two three four five six".split(' ').collect();
        let b: Vec<&str> = "one two 3 four five six".split(' ').collect();
        let edits = diff(&a, &b, 1_000).unwrap();
        assert_eq!(edits.iter().filter(|e| **e != Edit::Keep).count(), 2, "{edits:?}");
    }

    #[test]
    fn a_text_changed_beyond_the_limit_is_refused() {
        let a: Vec<String> = (0..60).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..60).map(|i| format!("b{i}")).collect();
        let (a, b): (Vec<&str>, Vec<&str>) = (a.iter().map(String::as_str).collect(), b.iter().map(String::as_str).collect());
        assert!(diff(&a, &b, 50).is_none());
        assert!(diff(&a, &b, 200).is_some());
    }
}

#[cfg(test)]
mod random_tests {
    use super::*;

    /// Random old and new word lists: replaying the script on the old words always gives the new ones, and its
    /// length is the true shortest (checked against a plain longest-common-subsequence).
    #[test]
    fn random_texts_are_diffed_correctly() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % n
        };
        for _ in 0..300 {
            let a: Vec<String> = (0..next(25)).map(|_| format!("w{}", next(6))).collect();
            let b: Vec<String> = (0..next(25)).map(|_| format!("w{}", next(6))).collect();
            let (a, b): (Vec<&str>, Vec<&str>) = (a.iter().map(String::as_str).collect(), b.iter().map(String::as_str).collect());
            let edits = diff(&a, &b, 1_000).expect("small");
            let (mut out, mut i) = (Vec::new(), 0);
            for e in &edits {
                match e {
                    Edit::Keep => {
                        out.push(a[i]);
                        i += 1;
                    }
                    Edit::Delete(x) => {
                        assert_eq!(*x, i);
                        i += 1;
                    }
                    Edit::Insert(j) => out.push(b[*j]),
                }
            }
            assert_eq!((i, out), (a.len(), b.clone()), "{a:?} -> {b:?}: {edits:?}");
            // LCS length
            let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
            for x in 0..a.len() {
                for y in 0..b.len() {
                    lcs[x + 1][y + 1] = if a[x] == b[y] { lcs[x][y] + 1 } else { lcs[x][y + 1].max(lcs[x + 1][y]) };
                }
            }
            let shortest = a.len() + b.len() - 2 * lcs[a.len()][b.len()];
            assert_eq!(edits.iter().filter(|e| **e != Edit::Keep).count(), shortest, "{a:?} -> {b:?}");
        }
    }
}
