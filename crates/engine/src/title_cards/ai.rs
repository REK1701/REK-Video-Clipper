//! Title cards chosen by a language model.
//!
//! The model never sees or writes a time. It is given the narration as numbered sentences and answers with the numbers of the
//! sentences that deserve a card, the kind of card, and its words; every time in a card is then taken from the transcript's own
//! measured word times. What the model writes is checked before it is used: the sentence number must exist, the kind must be
//! known, the words must be short enough for a card, and a figure on a card must be in its sentence.
//!
//! This module only builds the prompt and reads the reply. Running the model is the host's business (the app talks to its local
//! `llama-server`), so everything here is plain data in, plain data out.

use std::collections::{BTreeMap, HashSet};

use filmcraft_project::gtemplate_cards::HEADLINE;

use super::*;

/// What the model is told it is.
pub const SYSTEM: &str =
    "You are a documentary video editor choosing the moments of a narration that deserve an animated full-screen title card. You answer with JSON only.";

/// The most characters of narration given to the model at once.
const MAX_CHARS: usize = 9_000;
/// The most characters of one sentence that go into the prompt.
const MAX_LINE_CHARS: usize = 400;

/// Longest wording of each field of a card, in characters (a reply a half over it is refused; shorter overruns are fitted).
const MAX_NUMBER: usize = 18;
const MAX_LABEL: usize = 48;
const MAX_LINE1: usize = 32;
const MAX_LINE2: usize = 52;
const MAX_TEXT: usize = 36;

/// One sentence of the narration, as the model sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct AiLine {
    /// The number the model refers to it by (counted from 1 over the whole narration).
    pub number: usize,
    pub start: Tick,
    pub end: Tick,
    pub text: String,
    /// Its words and when each starts.
    words: Vec<(String, Tick)>,
}

/// A part of the narration to ask about, with the prompt for it.
#[derive(Clone, Debug, PartialEq)]
pub struct AiChunk {
    pub system: &'static str,
    pub user: String,
    pub lines: Vec<AiLine>,
    /// About how many cards this part should get, and the most.
    pub target_cards: usize,
    pub max_cards: usize,
}

fn stamp(t: Tick) -> String {
    let s = t.seconds().max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// How many cards the model is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Density {
    /// Only the striking moments: about 3 cards a minute.
    KeyMoments,
    /// About 6 cards a minute, spread through the narration.
    Often,
    /// A card for every stretch of the narration: about 10 cards a minute, each staying until the next.
    #[default]
    Throughout,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::KeyMoments, Density::Often, Density::Throughout];

    pub fn label(self) -> &'static str {
        match self {
            Density::KeyMoments => "Key moments",
            Density::Often => "Often",
            Density::Throughout => "Throughout",
        }
    }

    /// What it means, for the window.
    pub fn hint(self) -> &'static str {
        match self {
            Density::KeyMoments => "about 3 cards a minute: the striking moments",
            Density::Often => "about 6 cards a minute, spread through the narration",
            Density::Throughout => "a card for every part of the narration, about 10 a minute",
        }
    }

    /// Cards for a minute of narration, as the model is asked for them.
    pub fn per_minute(self) -> f64 {
        match self {
            Density::KeyMoments => 3.0,
            Density::Often => 6.0,
            Density::Throughout => 10.0,
        }
    }

    /// The share of the sentences of a part that get a card at most (a card for nearly every sentence for Throughout).
    fn coverage(self) -> f64 {
        match self {
            Density::KeyMoments => 0.35,
            Density::Often => 0.65,
            Density::Throughout => 1.0,
        }
    }

    /// The most sentences asked about at once: a reply holds only so many cards.
    fn most_lines(self) -> usize {
        match self {
            Density::Throughout => 30,
            _ => usize::MAX,
        }
    }

    /// How the cards chosen for `narration` (its length) are merged: no more than this density can have asked for (with room), and for
    /// Throughout each card stays until the next begins.
    pub fn plan_options(self, narration: Tick) -> PlanOptions {
        let minutes = narration.seconds().max(0.0) / 60.0;
        PlanOptions {
            max_cards: ((minutes * self.per_minute() * 1.6).ceil() as usize).clamp(10, MAX_CARDS),
            min_gap: secs(if self == Density::KeyMoments { 0.5 } else { 0.2 }),
            kinds: Vec::new(),
            fill: self == Density::Throughout,
        }
    }
}

fn user_prompt(lines: &[AiLine], target: usize, max_cards: usize, density: Density) -> String {
    let mut p = String::from("Narration, one numbered sentence per line with its time:\n\n");
    for l in lines {
        let text: String = l.text.chars().take(MAX_LINE_CHARS).collect();
        p.push_str(&format!("{} [{}] {}\n", l.number, stamp(l.start), text));
    }
    let amount = match density {
        Density::KeyMoments => format!(
            "about {target} cards in this part (at most {max_cards}); skip filler, transitions and sentences with nothing striking in them; leave some sentences between cards"
        ),
        Density::Often => {
            format!("about {target} cards in this part (at most {max_cards}), spread evenly from its first sentence to its last; skip filler and transitions")
        }
        Density::Throughout => format!(
            "a card for nearly every one of the {} sentences above (about {target} cards, at most {max_cards}), so that every stretch of the narration has a card and none goes more than 12 seconds without one; where a sentence has no figure or place, use a statement that gives its point in at most 5 words; mix the three kinds",
            lines.len()
        ),
    };
    p.push_str(&format!(
        "\nChoose title cards for this narration and answer with JSON only: {{\"cards\":[ ... ]}}\n\
         Kinds of card:\n\
         - stat, a key figure: {{\"line\":N,\"kind\":\"stat\",\"number\":\"$66 MILLION\",\"label\":\"WORLD BANK LOAN TO THE PROGRAM\"}} (number: the figure with its unit, at most {MAX_NUMBER} characters; label: what it counts, at most 6 words)\n\
         - headline, a place or subject and what happened: {{\"line\":N,\"kind\":\"headline\",\"line1\":\"THE BALTIC SEA\",\"line2\":\"A RUSSIAN WARSHIP IS STRUCK\"}} (line1 at most 4 words, line2 at most 7 words)\n\
         - statement, one short dramatic sentence: {{\"line\":N,\"kind\":\"statement\",\"text\":\"NATO JETS SCRAMBLE\"}} (at most 5 words)\n\
         Rules: use only what the sentence says and never invent a fact or a number; write in capital letters; a label never repeats its number; no cards for questions, greetings, introductions or sign-offs; give {amount}; use a sentence at most once.\n"
    ));
    p
}

/// The narration cut into parts to ask the model about, each with its prompt. A part is no longer than the model can answer for
/// in one reply (the denser the cards, the shorter the part), so a long narration becomes several parts.
pub fn ai_chunks(words: &[SeqWord], density: Density) -> Vec<AiChunk> {
    let mut lines: Vec<AiLine> = Vec::new();
    for r in sentences(words) {
        let ws = &words[r];
        let (Some(first), Some(last)) = (ws.first(), ws.last()) else { continue };
        let text = ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if clean(&text).is_empty() {
            continue;
        }
        lines.push(AiLine {
            number: lines.len() + 1,
            start: first.start,
            end: last.end.max(first.start),
            text,
            words: ws.iter().map(|w| (w.text.clone(), w.start)).collect(),
        });
    }
    // about 20 cards in a reply: a part is as many seconds of narration as that many cards need
    let part_seconds = secs((20.0 / density.per_minute() * 60.0).clamp(60.0, 480.0));
    let mut chunks: Vec<AiChunk> = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let mut size = 0;
        let mut end = at;
        while end < lines.len()
            && (end == at
                || (size + lines[end].text.chars().count().min(MAX_LINE_CHARS) + 16 <= MAX_CHARS
                    && lines[end].end - lines[at].start <= part_seconds
                    && end - at < density.most_lines()))
        {
            size += lines[end].text.chars().count().min(MAX_LINE_CHARS) + 16;
            end += 1;
        }
        let part = lines[at..end].to_vec();
        let minutes = (part[part.len() - 1].end - part[0].start).seconds().max(0.0) / 60.0;
        // what the density asks for, but never more than the part has sentences to give cards to
        let by_time = (minutes * density.per_minute()).round() as usize;
        let by_lines = (part.len() as f64 * density.coverage()).ceil() as usize;
        let target_cards = by_time.min(by_lines).clamp(1, 40);
        let max_cards = (target_cards * 3 / 2 + 1).min(part.len().max(target_cards));
        chunks.push(AiChunk { system: SYSTEM, user: user_prompt(&part, target_cards, max_cards, density), lines: part, target_cards, max_cards });
        at = end;
    }
    chunks
}
/// The JSON in a reply: the model may wrap it in a code fence or add a sentence around it.
fn json_in(reply: &str) -> Option<Value> {
    let a = reply.find(['{', '['])?;
    let close = if reply[a..].starts_with('{') { '}' } else { ']' };
    let b = reply.rfind(close)?;
    serde_json::from_str(reply.get(a..=b)?).ok()
}

fn int_of(v: Option<&Value>) -> Option<usize> {
    match v? {
        Value::Number(n) => n.as_u64().map(|x| x as usize).or_else(|| n.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as usize)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A field of a card: one line of text, trimmed. `None` when it is missing, empty or far too long for a card.
fn field(item: &Value, key: &str, max: usize) -> Option<String> {
    let raw = match item.get(key)? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let one_line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = one_line.trim_matches(|c: char| c == '"' || c == '\'' || c == '“' || c == '”').trim().to_string();
    (!t.is_empty() && t.chars().count() <= max + max / 2).then_some(t)
}

/// The digit runs of a text (`$1,250.5` has 1, 250 and 5): the figures a card may show must come from its sentence.
fn digit_runs(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_digit()).filter(|r| !r.is_empty()).map(str::to_string).collect()
}

/// A number on a card is not made up: one of its digit runs is in the sentence (or the sentence has no digits, as when the
/// figure is spelled out).
fn number_is_in(number: &str, sentence: &str) -> bool {
    let theirs = digit_runs(sentence);
    let ours = digit_runs(number);
    theirs.is_empty() || ours.is_empty() || ours.iter().any(|o| theirs.contains(o))
}

/// When a card appears and how long it stays, from the sentence's word times.
fn times(kind: &str, line: &AiLine, number: &str) -> (Tick, Tick) {
    let start = if kind == "stat" {
        let run = digit_runs(number).into_iter().next();
        let at = run.and_then(|r| line.words.iter().find(|(w, _)| clean(w).contains(&r)).map(|(_, t)| *t)).unwrap_or(line.start);
        (at - secs(0.15)).max(line.start - secs(0.4)).max(Tick::ZERO)
    } else {
        line.start.max(Tick::ZERO)
    };
    let (after, least, most) = match kind {
        "stat" => (0.6, 2.6, 5.0),
        "headline" => (0.6, 2.4, 4.5),
        _ => (0.5, 1.8, 4.0),
    };
    let end = (line.end + secs(after)).max(start + secs(least)).min(start + secs(most));
    (start, end - start)
}

/// The cards the model asked for in `reply`, checked against `chunk`. Anything that does not hold up (a sentence that is not
/// there, a kind that is not known, wording that is missing or too long, a figure that is not in its sentence) is left out; a
/// reply that is not JSON gives no cards.
pub fn parse_ai_reply(reply: &str, chunk: &AiChunk) -> Vec<CardPlan> {
    let Some(v) = json_in(reply) else { return Vec::new() };
    let empty = Vec::new();
    let list = match &v {
        Value::Array(a) => a,
        Value::Object(o) => o.get("cards").and_then(Value::as_array).unwrap_or(&empty),
        _ => &empty,
    };
    let mut used: HashSet<usize> = HashSet::new();
    let mut out = Vec::new();
    for item in list.iter().take(200) {
        let Some(n) = int_of(item.get("line")) else { continue };
        let Some(line) = chunk.lines.iter().find(|l| l.number == n) else { continue };
        if used.contains(&n) {
            continue;
        }
        let kind = item.get("kind").and_then(Value::as_str).unwrap_or("").trim().to_lowercase();
        let (kind, template, values): (&str, &str, BTreeMap<String, String>) = match kind.as_str() {
            "stat" | "number" | "figure" => {
                let (Some(number), label) = (field(item, "number", MAX_NUMBER), field(item, "label", MAX_LABEL)) else { continue };
                if !number_is_in(&number, &line.text) {
                    continue;
                }
                ("stat", STAT, BTreeMap::from([("number".to_string(), number), ("label".to_string(), label.unwrap_or_default())]))
            }
            "headline" | "title" => {
                let (Some(l1), Some(l2)) = (field(item, "line1", MAX_LINE1), field(item, "line2", MAX_LINE2)) else { continue };
                ("headline", HEADLINE, BTreeMap::from([("line1".to_string(), l1), ("line2".to_string(), l2)]))
            }
            "statement" | "quote" => {
                let Some(text) = field(item, "text", MAX_TEXT) else { continue };
                ("statement", STATEMENT, BTreeMap::from([("text".to_string(), text)]))
            }
            _ => continue,
        };
        used.insert(n);
        let (start, duration) = times(kind, line, values.get("number").map(String::as_str).unwrap_or(""));
        out.push(CardPlan { kind: kind.to_string(), template: template.to_string(), values, start, duration, text: line.text.clone() });
    }
    out
}

/// The cards of every part of the narration, with those that clash dropped (a number first, then a headline, then a statement)
/// and no more than `opts.max_cards`, in time order. With `opts.fill` each card stays until the next begins.
pub fn merge_ai_plans(plans: Vec<CardPlan>, opts: &PlanOptions) -> Vec<CardPlan> {
    let want = |k: &str| opts.kinds.is_empty() || opts.kinds.iter().any(|x| x == k);
    let mut cards = choose(plans.into_iter().filter(|c| want(&c.kind)).map(|c| (priority(&c.kind), c)).collect(), opts);
    if opts.fill {
        fill_gaps(&mut cards, opts.min_gap);
    }
    cards
}

/// The longest a card is made to stay when it is filled out to the next.
const MOST_FILLED: f64 = 8.0;

/// Let each card stay until the next begins (less `gap`), never shorter than it was and never longer than [`MOST_FILLED`].
fn fill_gaps(cards: &mut [CardPlan], gap: Tick) {
    for i in 1..cards.len() {
        let next = cards[i].start;
        let prev = &mut cards[i - 1];
        let room = (next - prev.start - gap).min(secs(MOST_FILLED));
        if room > prev.duration {
            prev.duration = room;
        }
    }
}
