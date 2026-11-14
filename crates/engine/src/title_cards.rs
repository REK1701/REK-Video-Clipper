//! Title cards from a narration.
//!
//! `graphics.cards.plan` reads the sequence transcript and proposes cards for its key moments (a number
//! with what it counts, a short punchy sentence); `graphics.cards.place` puts chosen cards on a
//! "Title Cards" video track; `graphics.cards.generate` does both. A card is an ordinary graphic clip
//! made from one of the built-in title card templates (`filmcraft_project::gtemplate_cards`), so it
//! can be edited afterwards in Essential Graphics or the Legacy Title Designer.
//!
//! Times always come from the transcript's own measured word times. A plan is plain data
//! ([`CardPlan`]) so that other planners (a language model reading the transcript) can produce the
//! same thing and share the review and placing steps.

use std::collections::BTreeMap;

use filmcraft_edit::transcript::SeqWord;
use filmcraft_project::graphic::{self, layer_indices};
use filmcraft_project::gtemplate_cards::{STAT, STATEMENT};
use filmcraft_project::{ClipId, Track, TrackId, TrackItem, TrackKind};
use filmcraft_render::graphic_clip::{item_layer_specs, layer_bounds};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad, f64_p, has_seq, str_p};
use crate::graphics::set_props;
use crate::{EngineError, Result, Session};

/// The video track the cards go on.
pub const CARDS_TRACK: &str = "Title Cards";

/// Most cards one command places, and the most values a card takes.
const MAX_CARDS: usize = 1000;
const MAX_VALUES: usize = 32;
const MAX_VALUE_CHARS: usize = 400;

/// A card's text is held to this share of the frame's width (it shrinks to fit).
const FIT_WIDTH: f64 = 0.9;

/// One proposed card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPlan {
    /// `stat`, `headline` or `statement`.
    pub kind: String,
    /// The template id (`builtin:card-stat`, ...).
    pub template: String,
    /// The template's controls to set (`number`, `label`, ...).
    pub values: BTreeMap<String, String>,
    /// Sequence time the card appears, and how long it stays.
    pub start: Tick,
    pub duration: Tick,
    /// The words it was made from.
    pub text: String,
}

/// What a planner is asked for.
#[derive(Clone, Debug)]
pub struct PlanOptions {
    pub max_cards: usize,
    /// The least time between one card and the next.
    pub min_gap: Tick,
    /// Which kinds to propose (empty: all).
    pub kinds: Vec<String>,
    /// Each card stays until the next begins (at most 8 seconds), so that the cards cover the narration.
    pub fill: bool,
}

impl Default for PlanOptions {
    fn default() -> Self {
        PlanOptions { max_cards: 40, min_gap: Tick::from_seconds_f64(0.5), kinds: Vec::new(), fill: false }
    }
}

// ------------------------------------------------------------------------------------------------
// planning
// ------------------------------------------------------------------------------------------------

fn secs(s: f64) -> Tick {
    Tick::from_seconds_f64(s)
}

/// A word without the punctuation round it (a currency symbol before a number and a percent sign after it stay).
fn clean(t: &str) -> String {
    let t = t.trim_matches(|c: char| !(c.is_alphanumeric() || c == '$' || c == '€' || c == '£' || c == '%'));
    t.to_string()
}

fn ends_sentence(t: &str) -> bool {
    let t = t.trim_end_matches(['"', '\'', ')', '”', '’']);
    if t.ends_with('!') || t.ends_with('?') {
        return true;
    }
    if !t.ends_with('.') {
        return false;
    }
    // "U.S." and "Dr." end no sentence
    let body = &t[..t.len() - 1];
    let lower = body.to_lowercase();
    !(body.contains('.') || matches!(lower.as_str(), "mr" | "mrs" | "ms" | "dr" | "st" | "vs" | "no" | "inc" | "jr" | "sr"))
}

/// The word ranges of the sentences: at its end punctuation, at a long pause, and at forty words.
fn sentences(words: &[SeqWord]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut a = 0;
    for i in 0..words.len() {
        let pause = words.get(i + 1).is_some_and(|n| n.start - words[i].end > secs(1.2));
        if ends_sentence(&words[i].text) || pause || i + 1 - a >= 40 || i + 1 == words.len() {
            out.push(a..i + 1);
            a = i + 1;
        }
    }
    out
}

const MAGNITUDES: [&str; 5] = ["thousand", "million", "billion", "trillion", "hundred"];

/// A number worth a card, in sentence words `first..=last`, written as it is shown.
struct NumberHit {
    first: usize,
    last: usize,
    shown: String,
}

fn currency_of(word: &str) -> Option<char> {
    match word {
        "dollars" | "dollar" | "usd" => Some('$'),
        "euros" | "euro" => Some('€'),
        "pounds" | "pound" => Some('£'),
        _ => None,
    }
}

/// The first number of the sentence that a card would be about: money, percentages, a magnitude (millions), or a big number.
fn find_number(ws: &[&SeqWord]) -> Option<NumberHit> {
    for (i, w) in ws.iter().enumerate() {
        let tok = clean(&w.text);
        let (cur, rest) = match tok.chars().next() {
            Some(c @ ('$' | '€' | '£')) => (Some(c), &tok[c.len_utf8()..]),
            _ => (None, tok.as_str()),
        };
        let (digits, pct) = match rest.strip_suffix('%') {
            Some(d) => (d, true),
            None => (rest, false),
        };
        if digits.is_empty() || !digits.starts_with(|c: char| c.is_ascii_digit()) || !digits.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.') {
            continue;
        }
        let next = ws.get(i + 1).map(|n| clean(&n.text).to_lowercase());
        let mut last = i;
        let mut cur = cur;
        let mut shown = format!("{}{digits}", cur.map(String::from).unwrap_or_default());
        let mut magnitude = false;
        if pct {
            shown.push('%');
        } else if let Some(n) = next.as_deref() {
            if MAGNITUDES.contains(&n) {
                shown.push(' ');
                shown.push_str(&n.to_uppercase());
                magnitude = true;
                last = i + 1;
            } else if n == "percent" || n == "per" && ws.get(i + 2).is_some_and(|x| clean(&x.text).eq_ignore_ascii_case("cent")) {
                shown.push('%');
                last = if n == "percent" { i + 1 } else { i + 2 };
            }
        }
        // "66 million dollars": the currency comes after
        if cur.is_none()
            && let Some(c) = ws.get(last + 1).and_then(|x| currency_of(&clean(&x.text).to_lowercase()))
        {
            cur = Some(c);
            shown.insert(0, c);
            last += 1;
        }
        let plain: String = digits.chars().filter(char::is_ascii_digit).collect();
        let value: u64 = plain.parse().unwrap_or(0);
        let year = digits.len() == 4 && !digits.contains([',', '.']) && (1900..=2100).contains(&value);
        let big = value >= 1000 && !year;
        if cur.is_some() || pct || magnitude || shown.ends_with('%') || big {
            return Some(NumberHit { first: i, last, shown });
        }
    }
    None
}

fn is_article(w: &str) -> bool {
    matches!(w.to_lowercase().as_str(), "the" | "a" | "an")
}

/// What a number counts, from the words round it: a few before it (without a leading article) and a few after.
fn label_of(before: &[String], after: &[String]) -> String {
    let mut b: Vec<&String> = before.iter().collect();
    while b.first().is_some_and(|w| is_article(w)) {
        b.remove(0);
    }
    let b = &b[b.len().saturating_sub(4)..];
    let a = &after[..after.len().min(5)];
    b.iter().map(|s| s.as_str()).chain(a.iter().map(|s| s.as_str())).collect::<Vec<_>>().join(" ")
}

const FILLERS: [&str; 10] = ["um", "uh", "so", "and", "but", "yeah", "okay", "well", "like", "oh"];

/// The proposals of the transcript. Money, percentages and big numbers become number cards; short, punchy sentences become
/// statement cards. Cards never overlap and keep `min_gap` between them; number cards win over statements.
pub fn plan_cards(words: &[SeqWord], opts: &PlanOptions) -> Vec<CardPlan> {
    let want = |k: &str| opts.kinds.is_empty() || opts.kinds.iter().any(|x| x == k);
    // (priority, plan)
    let mut found: Vec<(u8, CardPlan)> = Vec::new();
    for r in sentences(words) {
        let ws: Vec<&SeqWord> = words[r.clone()].iter().collect();
        let (Some(first), Some(last)) = (ws.first(), ws.last()) else { continue };
        let sentence = ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if want("stat")
            && let Some(hit) = find_number(&ws)
        {
            let clean_all: Vec<String> = ws.iter().map(|w| clean(&w.text)).collect();
            let before: Vec<String> = clean_all[..hit.first].iter().filter(|w| !w.is_empty()).cloned().collect();
            let after: Vec<String> = clean_all[hit.last + 1..].iter().filter(|w| !w.is_empty()).cloned().collect();
            let label = label_of(&before, &after);
            let start = (ws[hit.first].start - secs(0.15)).max(first.start - secs(0.4)).max(Tick::ZERO);
            let end = (last.end + secs(0.6)).max(start + secs(2.6)).min(start + secs(5.0));
            let mut values = BTreeMap::from([("number".to_string(), hit.shown)]);
            values.insert("label".into(), label);
            found.push((2, CardPlan { kind: "stat".into(), template: STAT.into(), values, start, duration: end - start, text: sentence.clone() }));
            continue;
        }
        let n = ws.iter().filter(|w| !clean(&w.text).is_empty()).count();
        let text: String = ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let text = text.trim().trim_end_matches(['.', '!', ',', ';', ':']).to_string();
        let lead = clean(&first.text).to_lowercase();
        if want("statement") && (2..=5).contains(&n) && text.chars().count() >= 8 && !FILLERS.contains(&lead.as_str()) && !ends_with_question(&sentence) {
            let start = first.start.max(Tick::ZERO);
            let end = (last.end + secs(0.5)).max(start + secs(1.8)).min(start + secs(4.0));
            found.push((
                1,
                CardPlan {
                    kind: "statement".into(),
                    template: STATEMENT.into(),
                    values: BTreeMap::from([("text".to_string(), text)]),
                    start,
                    duration: end - start,
                    text: sentence,
                },
            ));
        }
    }
    choose(found, opts)
}

/// How much a kind of card is wanted when two would overlap: a number first, then a headline, then a statement.
fn priority(kind: &str) -> u8 {
    match kind {
        "stat" => 3,
        "headline" => 2,
        _ => 1,
    }
}

/// From candidate cards `(priority, card)` keep the best first, never more than `max_cards`, none overlapping another or
/// closer than `min_gap`; in time order.
fn choose(found: Vec<(u8, CardPlan)>, opts: &PlanOptions) -> Vec<CardPlan> {
    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(found[i].0), found[i].1.start));
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        if kept.len() >= opts.max_cards {
            break;
        }
        let a = &found[i].1;
        let clash = kept.iter().any(|&k| {
            let b = &found[k].1;
            a.start < b.start + b.duration + opts.min_gap && b.start < a.start + a.duration + opts.min_gap
        });
        if !clash {
            kept.push(i);
        }
    }
    kept.sort_by_key(|&i| found[i].1.start);
    kept.into_iter().map(|i| found[i].1.clone()).collect()
}

/// Cards chosen by a language model: the prompt to give it and how to read its reply.
pub mod ai;
pub use ai::{AiChunk, AiLine, Density, ai_chunks, merge_ai_plans, parse_ai_reply};

fn ends_with_question(s: &str) -> bool {
    s.trim_end().trim_end_matches(['"', '\'', ')']).ends_with('?')
}

/// The planned cards of the active sequence, from its transcript.
fn plan_of(s: &Session, p: &Value) -> Result<Vec<CardPlan>> {
    let words = crate::transcript::sequence_words(s);
    let mut opts = PlanOptions::default();
    if let Some(n) = f64_p(p, "maxCards") {
        opts.max_cards = (n.max(0.0) as usize).min(MAX_CARDS);
    }
    if let Some(g) = f64_p(p, "gapSeconds") {
        opts.min_gap = secs(g.clamp(0.0, 60.0));
    }
    if let Some(Value::Array(k)) = p.get("kinds") {
        opts.kinds = k.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
    }
    Ok(plan_cards(&words, &opts))
}

fn plan(s: &mut Session, p: &Value) -> Result<Value> {
    let words = crate::transcript::sequence_words(s);
    let cards = plan_of(s, p)?;
    let message = if words.is_empty() { Some("There is no transcript to read: make one in the Text panel first.") } else { None };
    Ok(json!({"cards": cards, "words": words.len(), "message": message}))
}

// ------------------------------------------------------------------------------------------------
// placing
// ------------------------------------------------------------------------------------------------

struct CardSpec {
    template: String,
    values: serde_json::Map<String, Value>,
    start: Tick,
    duration: Option<Tick>,
}

fn parse_cards(p: &Value, cmd: &str) -> Result<Vec<CardSpec>> {
    let list = p.get("cards").and_then(Value::as_array).ok_or_else(|| bad(cmd, "need `cards`: a list of {template, values, start, duration}"))?;
    if list.is_empty() || list.len() > MAX_CARDS {
        return Err(bad(cmd, format!("`cards` holds 1 to {MAX_CARDS} cards")));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, c) in list.iter().enumerate() {
        let template = str_p(c, "template").ok_or_else(|| bad(cmd, format!("card {i}: need `template`")))?.to_string();
        let mut values = serde_json::Map::new();
        if let Some(v) = c.get("values") {
            let o = v.as_object().ok_or_else(|| bad(cmd, format!("card {i}: `values` is not an object")))?;
            if o.len() > MAX_VALUES {
                return Err(bad(cmd, format!("card {i}: at most {MAX_VALUES} values")));
            }
            for (k, x) in o {
                match x {
                    Value::String(t) if t.chars().count() > MAX_VALUE_CHARS => return Err(bad(cmd, format!("card {i}: `{k}` is too long"))),
                    Value::String(_) | Value::Bool(_) | Value::Number(_) => {
                        values.insert(k.clone(), x.clone());
                    }
                    _ => return Err(bad(cmd, format!("card {i}: `{k}` is not text, a number or a switch"))),
                }
            }
        }
        let start = match (c.get("start").and_then(Value::as_i64), f64_p(c, "seconds")) {
            (Some(t), _) if t >= 0 => Tick(t),
            (_, Some(sec)) if sec.is_finite() && sec >= 0.0 => secs(sec.min(1.0e6)),
            _ => return Err(bad(cmd, format!("card {i}: need `start` (ticks, not negative) or `seconds`"))),
        };
        let duration = match (c.get("duration").and_then(Value::as_i64), f64_p(c, "durationSeconds")) {
            (Some(t), _) if t > 0 => Some(Tick(t)),
            (_, Some(sec)) if sec.is_finite() && sec > 0.0 => Some(secs(sec.min(86_400.0))),
            _ => None,
        };
        out.push(CardSpec { template, values, start, duration });
    }
    Ok(out)
}

/// The index of the "Title Cards" video track, added on top when the sequence has none that can be used.
fn ensure_track(s: &mut Session) -> Result<usize> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    if let Some(i) = q.video_tracks.iter().position(|t| t.name == CARDS_TRACK && !t.locked) {
        return Ok(i);
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Add Title Cards Track", move |pr, _| {
        let id = TrackId(pr.alloc_id());
        let q = pr.sequence_mut(seq).ok_or(EngineError::NoSequence)?;
        q.video_tracks.push(Track::new(id, TrackKind::Video, CARDS_TRACK.to_string()));
        Ok(q.video_tracks.len() - 1)
    })
}

fn layer_name(it: &TrackItem, ei: usize) -> String {
    it.effects.get(ei).and_then(|e| e.params.get("name")).and_then(|p| p.text_ref_at(Tick::ZERO)).unwrap_or("").to_string()
}

/// The widest a text may be in a card.
fn max_width(canvas: (u32, u32)) -> f64 {
    f64::from(canvas.0) * FIT_WIDTH
}

/// Make the text of a new card fit the frame: shrink what is too wide, and break a line that would have to shrink a lot.
fn fit_card(s: &mut Session, clip: ClipId) -> Result<()> {
    let canvas = s.active_sequence().map(|q| (q.settings.width, q.settings.height)).ok_or(EngineError::NoSequence)?;
    let measure = |s: &Session, ei: usize| -> Option<f64> {
        let q = s.active_sequence()?;
        let (_, it) = q.find_item(clip)?;
        let mid = it.source_time_at(it.start + Tick(it.duration.0 / 2));
        let spec = item_layer_specs(it, mid, canvas).into_iter().find(|(i, _)| *i == ei)?.1;
        let b = layer_bounds(&spec);
        Some(b[2] - b[0])
    };
    let it = s.active_sequence().and_then(|q| q.find_item(clip)).map(|(_, it)| it.clone()).ok_or_else(|| bad("graphics.cards.place", "no such clip"))?;
    let tl = it.start + Tick(it.duration.0 / 2);
    for ei in layer_indices(&it.effects) {
        let e = &it.effects[ei];
        if e.effect != graphic::TEXT_LAYER || !e.enabled || layer_name(&it, ei) == "Source" {
            continue;
        }
        let size = e.params.get("size").and_then(|p| p.value.as_f64()).unwrap_or(100.0);
        let Some(w) = measure(s, ei) else { continue };
        let limit = max_width(canvas);
        if w <= limit {
            continue;
        }
        let mut new_size = size * limit / w;
        let mut props = serde_json::Map::new();
        if new_size < size * 0.55 {
            // too long for one line: two lines, then shrink what is still too wide
            let text = e.params.get("text").and_then(|p| p.text_ref_at(Tick::ZERO)).unwrap_or("").to_string();
            if let Some(broken) = break_in_two(&text) {
                props.insert("text".into(), json!(broken));
                new_size = size * 0.8;
            }
        }
        props.insert("size".into(), json!(new_size.max(8.0)));
        set_props(s, clip, ei, &props, tl, "Fit Title Card", None)?;
        // a broken line may still be wide: shrink to fit
        if props.contains_key("text")
            && let Some(w2) = measure(s, ei)
            && w2 > limit
        {
            let mut p2 = serde_json::Map::new();
            p2.insert("size".into(), json!((new_size * limit / w2).max(8.0)));
            set_props(s, clip, ei, &p2, tl, "Fit Title Card", None)?;
        }
    }
    Ok(())
}

/// `text` with a line break at the space nearest its middle.
fn break_in_two(text: &str) -> Option<String> {
    if text.contains('\n') {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mid = chars.len() / 2;
    let at = (0..chars.len()).filter(|&i| chars[i] == ' ').min_by_key(|&i| i.abs_diff(mid))?;
    let (a, b) = (chars[..at].iter().collect::<String>(), chars[at + 1..].iter().collect::<String>());
    Some(format!("{}\n{}", a.trim_end(), b.trim_start()))
}

fn place(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "graphics.cards.place";
    let mut cards = parse_cards(p, ID)?;
    for (i, c) in cards.iter().enumerate() {
        let t = crate::graphic_templates::find_template(s, &c.template)?.template;
        // (a control the card does not have is the caller's mistake: refused before anything is placed)
        if let Some(k) = c.values.keys().find(|k| !t.controls.iter().any(|x| x.id == **k || x.name.eq_ignore_ascii_case(k))) {
            return Err(bad(ID, format!("card {i}: the template `{}` has no property `{k}`", t.name)));
        }
    }
    cards.sort_by_key(|c| c.start);
    let mut ends: Vec<Tick> = Vec::with_capacity(cards.len());
    for (i, c) in cards.iter().enumerate() {
        let dur = match c.duration {
            Some(d) => d,
            None => crate::graphic_templates::find_template(s, &c.template)?.template.duration,
        };
        let mut end = c.start + dur;
        if let Some(next) = cards.get(i + 1) {
            end = end.min(next.start);
        }
        ends.push(end);
    }
    let min = secs(0.5);
    s.edit_group("Add Title Cards", |s| {
        let track = ensure_track(s)?;
        let mut placed = Vec::new();
        let mut skipped = Vec::new();
        for (i, c) in cards.iter().enumerate() {
            let dur = ends[i] - c.start;
            if dur < min {
                skipped.push(json!({"index": i, "reason": "it would overlap the next card"}));
                continue;
            }
            let params = json!({
                "template": c.template,
                "values": c.values,
                "time": c.start.0,
                "duration": dur.seconds(),
                "track": track,
            });
            match s.execute("graphics.template.apply", params) {
                Ok(r) => {
                    let Some(clip) = r.get("clip").and_then(Value::as_u64).map(ClipId) else { continue };
                    fit_card(s, clip)?;
                    placed.push(json!({"index": i, "clip": clip.0, "template": c.template, "start": c.start.0, "duration": dur.0}));
                }
                Err(e) => skipped.push(json!({"index": i, "reason": e.to_string()})),
            }
        }
        s.state.selection = placed.iter().filter_map(|x| x["clip"].as_u64().map(ClipId)).collect();
        Ok(json!({"track": track, "placed": placed, "skipped": skipped}))
    })
}

fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    let cards = plan_of(s, p)?;
    if cards.is_empty() {
        return Ok(json!({"placed": [], "skipped": [], "message": "No moments for cards were found in the transcript."}));
    }
    let list: Vec<Value> = cards.iter().map(|c| json!({"template": c.template, "values": c.values, "start": c.start.0, "duration": c.duration.0})).collect();
    place(s, &json!({"cards": list}))
}

pub fn commands() -> Vec<CommandSpec> {
    let spec = |id: &'static str, label: &'static str, params: &'static str, journal: bool, run: crate::commands::Run| CommandSpec {
        id,
        label,
        menu: &[],
        shortcut: None,
        params,
        enabled: has_seq,
        run,
        journal,
    };
    vec![
        spec(
            "graphics.cards.plan",
            "Plan Title Cards",
            r#"{"maxCards":n=40?,"gapSeconds":s=0.5?,"kinds":["stat","statement"]?} -> {cards:[{kind,template,values,start,duration,text}]}: proposals from the sequence transcript, nothing is placed"#,
            false,
            plan,
        ),
        spec(
            "graphics.cards.place",
            "Add Title Cards",
            r#"{"cards":[{"template":id,"values":{control:text|number|bool}?,"start":ticks|"seconds":s,"duration":ticks|"durationSeconds":s?}]}: one graphic clip per card on the "Title Cards" video track; text is fitted to the frame; one undo step"#,
            true,
            place,
        ),
        spec(
            "graphics.cards.generate",
            "Generate Title Cards",
            r#"{"maxCards":n?,"gapSeconds":s?,"kinds":[..]?}: plan from the transcript and place every card"#,
            true,
            generate,
        ),
    ]
}

#[cfg(test)]
mod tests;
