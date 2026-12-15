//! Adobe Premiere Pro project (`.prproj`) import.
//!
//! A project file is a gzip-compressed XML document that is a flat list of objects. Each object
//! has an `ObjectID` (a number) or an `ObjectUID` (a GUID), and refers to others with `ObjectRef` /
//! `ObjectURef` elements. Times are in Premiere's ticks, which are our [`Tick`]s (254 016 000 000
//! per second): a frame rate is "ticks per frame", an audio sample rate "ticks per sample".
//!
//! The chain this reads:
//!
//! * the root bin → bins and project items; a `ClipProjectItem` names a master clip, whose clips
//!   have a source: a media file (`Media`, with its path and stream descriptions) or a sequence;
//! * a `Sequence` → its track groups (video, audio) → tracks → track items. A track item has its
//!   start and end on the timeline and a sub clip, whose clip carries the source range (`InPoint`,
//!   `OutPoint`), the constant speed (`PlaybackSpeed`) and its source;
//! * a track item's component chain holds the effects: Motion, Opacity, Volume (Level), Lumetri
//!   Color (read onto our Color Grading) and others by name. Parameters are text
//!   (`time,value,…`, a point is `x:y` as a fraction of the frame), keyframes are `time,value,…;`.
//!
//! Lumetri's curves and colour wheels are read from Premiere's binary parameters (`prproj_lumetri`).
//!
//! Opacity masks (path, feather, opacity, expansion, inverted; a keyed path comes in keyed) are read from the Opacity
//! component's sub-components (`prproj_mask`).
//!
//! Lumetri HSL Secondary comes in too (key, switch and correction; `prproj_lumetri`).
//!
//! Variable speed (time remapping) comes in as speed keys (`prproj_remap`; a curve with a freeze or a reverse in it is left at
//! its average speed).
//!
//! Not read:
//! legacy titles and Dynamic Link compositions (they come in as placeholders and the report says
//! so), and anything else Premiere keeps in blobs.

use std::collections::{HashMap, HashSet};

use filmcraft_geom::Vec2;
use filmcraft_media::{Generator, MediaKind};
use filmcraft_project::graphic_design::{GraphicMeta, Roll, RollMode, SourceGraphic};
use filmcraft_project::mixer::LANE_VOLUME;
use filmcraft_project::{
    AudioChannels, BinId, ClipId, Interpolation, ItemId, ItemKind, Keyframe, Label, Marker, MarkerId, MarkerKind, Mask, MaskMode, MaskPath, Param, ParamValue,
    SILENT_CHANNEL, Sequence, TrackItem, TrackKind, Transition, TransitionAlign, TransitionId, effect::find_effect_by_name, find_effect,
};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};
use roxmltree::Node;

use crate::common::{
    Builder, MAX_IMPORTED_TRACKS, MediaSpec, empty_sequence, gain_to_db, kind_from_ext, plausible_rate, resolve_path, set_param, settings_for,
    transition_effect,
};
use crate::fcp7::lumetri_param;
use crate::xml::{child, child_bool, child_f64, child_i64, child_text, children, elements, path_text};
use crate::{Error, Format, ImportOptions, Imported, Report, Result};
use crate::{prproj_audio, prproj_lumetri, prproj_mask, prproj_remap, prproj_title};

/// The most keyframes read for one parameter.
const MAX_KEYFRAMES: usize = 20_000;
/// Masks read from one clip (a damaged file must not make a clip carry thousands).
const MAX_MASKS: usize = 64;
/// Deepest bin nesting followed.
const MAX_DEPTH: usize = 64;
/// Premiere's identifiers of the video and audio track groups of a sequence.
const GROUP_VIDEO: &str = "228cda18-3625-4d2d-951e-348879e4ed93";
const GROUP_AUDIO: &str = "80b8e3d5-6dca-4195-aefb-cb5f407ab009";
/// `ImplementationID` of a synthetic media item (black video, mattes, captions) and of a legacy title.
const IMPL_SYNTHETIC: &str = "42008e7a-de6f-4270-96de-7e287abb9b4b";
const IMPL_TITLE: &str = "ad0be7ce-e015-4877-9777-93c98f30dcac";

type N<'a> = Node<'a, 'a>;

/// Most bytes a project file may unpack to.
pub(crate) const MAX_UNPACKED: usize = 1 << 31;

/// The XML text of a project file: gzip-compressed (what Premiere writes) or plain.
pub(crate) fn unpack(bytes: &[u8]) -> Result<String> {
    let raw = if bytes.starts_with(&[0x1f, 0x8b]) {
        filmcraft_media::still::exr::inflate::gunzip(bytes, MAX_UNPACKED)
            .map_err(|e| Error::parse(Format::Prproj, format!("the project file is damaged: {e}")))?
    } else {
        bytes.to_vec()
    };
    String::from_utf8(raw).map_err(|_| Error::parse(Format::Prproj, "the project file is not text"))
}

/// Whether the bytes are a Premiere project (plain XML; a gzip file is told by its extension).
pub(crate) fn sniff_text(head: &str) -> bool {
    head.contains("<PremiereData")
}

/// The descendant at `path` below `n`.
fn at<'a>(n: N<'a>, path: &[&str]) -> Option<N<'a>> {
    let mut cur = n;
    for p in path {
        cur = child(cur, p)?;
    }
    Some(cur)
}

/// The `Component` of an effect: an audio effect (`AudioFilterComponent`) keeps it inside an `AudioComponent`.
fn comp_of<'a>(c: N<'a>) -> Option<N<'a>> {
    child(c, "Component").or_else(|| at(c, &["AudioComponent", "Component"]))
}

/// The objects of the document, by number and by GUID.
struct Doc<'a> {
    ids: HashMap<u64, N<'a>>,
    uids: HashMap<&'a str, N<'a>>,
    /// The base64 of each binary parameter value and `ImporterPrefs` by its `BinaryHash`: Premiere writes bytes once, and
    /// the next place holding the same ones carries only the hash.
    blobs: HashMap<&'a str, &'a str>,
}

impl<'a> Doc<'a> {
    fn new(root: N<'a>) -> Doc<'a> {
        let mut ids = HashMap::new();
        let mut uids = HashMap::new();
        let mut blobs = HashMap::new();
        for n in elements(root) {
            if let Some(id) = n.attribute("ObjectID").and_then(|v| v.parse().ok()) {
                ids.insert(id, n);
            } else if let Some(uid) = n.attribute("ObjectUID") {
                uids.insert(uid, n);
            }
        }
        // Bytes that several places share (a parameter's value, a title's layout) are written once, in the first of them;
        // the others carry only the `BinaryHash`. They sit inside the objects, so this looks at every element, not just the
        // objects.
        for n in root.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "StartKeyframeValue" | "ImporterPrefs")) {
            if let (Some(hash), Some(text)) = (n.attribute("BinaryHash"), n.text().map(str::trim).filter(|t| !t.is_empty())) {
                blobs.entry(hash).or_insert(text);
            }
        }
        Doc { ids, uids, blobs }
    }

    /// The bytes of a binary parameter value (`par.blob_hash` / `par.blob`).
    fn blob(&self, p: &Par<'a>) -> Option<Vec<u8>> {
        let text = if p.blob.is_empty() { self.blobs.get(p.blob_hash).copied()? } else { p.blob };
        // (a blob is a few kilobytes; a damaged file must not make one large)
        (text.len() <= 1 << 20).then(|| prproj_title::base64(text)).flatten()
    }

    /// A media object's `ImporterPrefs`: its own, else the shared copy its `BinaryHash` names.
    fn importer_prefs(&self, media: N<'a>) -> Option<&'a str> {
        let prefs = child(media, "ImporterPrefs")?;
        match prefs.text().map(str::trim).filter(|t| !t.is_empty()) {
            Some(own) => Some(own),
            None => self.blobs.get(prefs.attribute("BinaryHash")?).copied(),
        }
    }

    /// The object a reference element points at.
    fn target(&self, r: N<'a>) -> Option<N<'a>> {
        match r.attribute("ObjectRef").and_then(|v| v.parse::<u64>().ok()) {
            Some(id) => self.ids.get(&id).copied(),
            None => r.attribute("ObjectURef").and_then(|u| self.uids.get(u).copied()),
        }
    }

    /// The object `n`'s child `tag` refers to.
    fn via(&self, n: N<'a>, tag: &str) -> Option<N<'a>> {
        self.target(child(n, tag)?)
    }

    /// The objects a list element refers to, in order.
    fn list(&self, n: N<'a>) -> Vec<N<'a>> {
        elements(n).filter_map(|e| self.target(e)).collect()
    }
}

/// What a clip's source is.
enum Source<'a> {
    Media(N<'a>),
    Sequence(N<'a>),
}

/// The size and rate of the sequence being read.
#[derive(Clone, Copy)]
struct Frame {
    w: u32,
    h: u32,
    rate: FrameRate,
}

/// One parameter of an effect.
struct Par<'a> {
    name: &'a str,
    id: i64,
    /// `StartKeyframe`: `time,value,…`.
    first: &'a str,
    /// `Keyframes` (only when the parameter varies): `time,value,…;…`.
    keys: &'a str,
    /// What to take off a keyframe's time to make it clip time: Premiere keeps a title's keys in its media's time, which starts an hour in.
    base: i64,
    /// A binary value (`StartKeyframeValue`): its `BinaryHash` and, where this parameter is the first with that value,
    /// its base64.
    blob_hash: &'a str,
    blob: &'a str,
}

struct TitleMaster<'a> {
    /// The media object of the title (its `ObjectUID`).
    uid: &'a str,
    media: N<'a>,
    name: String,
    bin: Option<BinId>,
}

struct Imp<'a, 'r> {
    b: Builder,
    opts: &'r ImportOptions,
    report: &'r mut Report,
    doc: Doc<'a>,
    /// The item of each media object (`None`: it has none).
    media: HashMap<&'a str, Option<ItemId>>,
    seqs: HashMap<&'a str, ItemId>,
    in_progress: HashSet<&'a str>,
    /// Sequences met in the bins, to read once every media item is in its bin.
    pending: Vec<(N<'a>, Option<BinId>)>,
    adjustment: HashMap<(u32, u32), ItemId>,
    /// The graphic source (a transparent canvas) the titles of a frame size are clips of.
    /// Premiere's title master clips, in the order of its bins.
    title_masters: Vec<TitleMaster<'a>>,
    /// The bin item made for a title at a frame size (media `ObjectUID`, width, height).
    title_sources: HashMap<(&'a str, u32, u32), ItemId>,
    titles_read: usize,
    title_shapes_skipped: usize,
    /// Rolling credits (a title whose text runs past its canvas).
    rolls: usize,
    titles: usize,
    comps: usize,
    mattes: usize,
    lumetri_warned: HashSet<&'static str>,
    /// Masks whose path could not be read.
    masks_unread: usize,
    variable_speed: usize,
    speed_ramps: usize,
    blends_unknown: usize,
    fast_blurs: usize,
    /// `Par::base` of the clip being read.
    key_base: i64,
}

pub(crate) fn import(text: &str, opts: &ImportOptions, report: &mut Report) -> Result<Imported> {
    let doc = crate::xml::parse(text).map_err(|e| Error::parse(Format::Prproj, e))?;
    let root = doc.root_element();
    if root.tag_name().name() != "PremiereData" {
        return Err(Error::parse(Format::Prproj, "root element is not <PremiereData>"));
    }
    let name = opts.name.clone().unwrap_or_else(|| "Premiere project".to_string());
    let mut imp = Imp {
        b: Builder::new(&name),
        opts,
        report,
        doc: Doc::new(root),
        media: HashMap::new(),
        seqs: HashMap::new(),
        in_progress: HashSet::new(),
        pending: Vec::new(),
        adjustment: HashMap::new(),
        title_masters: Vec::new(),
        title_sources: HashMap::new(),
        titles_read: 0,
        title_shapes_skipped: 0,
        rolls: 0,
        titles: 0,
        comps: 0,
        mattes: 0,
        lumetri_warned: HashSet::new(),
        masks_unread: 0,
        key_base: 0,
        variable_speed: 0,
        speed_ramps: 0,
        blends_unknown: 0,
        fast_blurs: 0,
    };
    let Some(top) = elements(root).find(|n| n.has_tag_name("RootProjectItem")) else {
        return Err(Error::parse(Format::Prproj, "the project has no root bin"));
    };
    imp.walk_bin(top, None, 0);
    for (s, bin) in std::mem::take(&mut imp.pending) {
        if let Some(id) = imp.sequence(s, bin) {
            // a sequence another one nested was made first, at the top: its bin is its home
            if let Some(b) = bin
                && imp.b.p.root.parent_of(id) == Some(imp.b.p.root.id)
            {
                imp.b.p.move_to_bin(&[id], Some(b));
            }
            if !imp.b.top.contains(&id) {
                imp.b.top.push(id);
            }
        }
    }
    imp.unused_titles();
    imp.summary();
    if imp.b.p.items.is_empty() {
        return Err(Error::Empty);
    }
    Ok(imp.b.finish())
}

/// A frame rate from "ticks per frame". Premiere stores the rate of variable-rate footage (phones) as it measured it, e.g.
/// 2118899866 ticks for 119.88 fps, which is no fraction a sequence can hold (its parts must fit 32 bits): such a rate is
/// taken as the standard rate it is within 0.2 % of, else to the nearest 1/1000 fps.
fn rate_of(ticks: i64) -> Option<FrameRate> {
    let exact = (ticks > 0).then(|| FrameRate::new(TICKS_PER_SECOND, ticks)).filter(|r| plausible_rate(*r) && r.as_f64() >= 1.0)?;
    let fits = |r: FrameRate| r.num <= i64::from(u32::MAX) && r.den <= i64::from(u32::MAX);
    if fits(exact) {
        return Some(exact);
    }
    Some(FrameRate::from_f64_within(exact.as_f64(), 0.002)).filter(|r| fits(*r) && plausible_rate(*r))
}

/// A sample rate from "ticks per sample".
fn sample_rate_of(ticks: i64) -> Option<u32> {
    let sr = TICKS_PER_SECOND.checked_div(ticks)?;
    (8_000..=768_000).contains(&sr).then_some(sr as u32)
}

/// The picture size of a `0,0,w,h` rectangle.
fn rect_size(s: &str) -> Option<(u32, u32)> {
    let v: Vec<i64> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    match v[..] {
        [x0, y0, x1, y1] if x1 > x0 && y1 > y0 && x1 - x0 <= 65_536 && y1 - y0 <= 65_536 => Some(((x1 - x0) as u32, (y1 - y0) as u32)),
        _ => None,
    }
}

/// The value of a parameter's `time,value,…` text.
fn value_token(first: &str) -> Option<&str> {
    first.split(',').nth(1).map(str::trim)
}

/// A point `x:y`.
fn point_of(tok: &str) -> Option<(f64, f64)> {
    let (x, y) = tok.split_once(':')?;
    let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

/// The keyframes of a parameter as `(time, value text)`.
fn keyframes_of(keys: &str) -> impl Iterator<Item = (i64, &str)> {
    keys.split(';')
        .filter_map(|e| {
            let mut it = e.split(',');
            let t = it.next()?.trim().parse::<i64>().ok()?;
            Some((t, it.next()?.trim()))
        })
        .take(MAX_KEYFRAMES)
}

/// How Premiere shapes the curve at a keyframe: after `time,value` come the interpolation code (0 linear, 4 hold, 5 bezier;
/// 6, 7 and 8 belong to time remapping), a flag, then the incoming handle's slope (value units per second) and influence
/// (a fraction of the segment) and the outgoing handle's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct KeyShape {
    code: i64,
    slope_in: f64,
    influence_in: f64,
    slope_out: f64,
    influence_out: f64,
}

impl KeyShape {
    fn parse(entry: &str) -> Self {
        let f: Vec<f64> = entry.split(',').skip(2).map(|v| v.trim().parse::<f64>().unwrap_or(f64::NAN)).collect();
        let at = |i: usize| f.get(i).copied().filter(|v| v.is_finite());
        KeyShape {
            code: at(0).map_or(0, |c| c as i64),
            slope_in: at(2).unwrap_or(0.0),
            influence_in: at(3).unwrap_or(1.0 / 3.0).clamp(0.01, 1.0),
            slope_out: at(4).unwrap_or(0.0),
            influence_out: at(5).unwrap_or(1.0 / 3.0).clamp(0.01, 1.0),
        }
    }

    fn interpolation(&self) -> Interpolation {
        match self.code {
            4 => Interpolation::Hold,
            5 => Interpolation::Bezier,
            _ => Interpolation::Linear,
        }
    }
}

/// The shapes of a parameter's keyframes, in the order `keyframes_of` gives them.
fn key_shapes(keys: &str) -> Vec<KeyShape> {
    keys.split(';')
        .filter(|e| {
            let mut it = e.split(',');
            it.next().is_some_and(|t| t.trim().parse::<i64>().is_ok()) && it.next().is_some()
        })
        .map(KeyShape::parse)
        .take(MAX_KEYFRAMES)
        .collect()
}

/// Premiere's stored numbers for Opacity's Blend Mode, by our name for the mode. Only Normal (18) has been checked against a
/// project (the user's own; every one of its 16 blended clips holds 18 and is Normal); the rest of the list is in an order
/// that nothing here documents, so a clip using another mode is reported, not guessed at. Add a pair as each is learnt.
const PREMIERE_BLEND_MODES: &[(i64, &str)] = &[(18, "Normal")];

/// Premiere's `ChannelType` numbers for a track or the Mix that need saying here (stereo, 1, and mono, 0, are what a
/// new track already plays).
fn premiere_channels(kind: Option<i64>) -> Option<AudioChannels> {
    match kind {
        Some(2) => Some(AudioChannels::Surround51),
        Some(3) => Some(AudioChannels::Adaptive),
        _ => None,
    }
}

/// Premiere keeps a clip's Volume and Channel Volume as a gain where 1.0 is its +15 dB top, so 0 dB is 0.1778.
fn premiere_level_db(g: f64) -> f64 {
    if g <= 1e-15 {
        return gain_to_db(g);
    }
    // the stored number is a single-precision one: round off what that adds, so 0 dB reads 0
    // (+ 0.0 turns a "-0" into 0)
    ((gain_to_db(g) + 15.0) * 1e4).round() / 1e4 + 0.0
}

fn float_param(p: &Par, map: impl Fn(f64) -> f64) -> Option<Param> {
    let v = value_token(p.first)?.parse::<f64>().ok().filter(|v| v.is_finite())?;
    let mut pr = Param::new(ParamValue::Float(map(v)));
    let shapes = key_shapes(p.keys);
    // (time, raw value, shape) of every key whose value is a number
    let mut raw: Vec<(i64, f64, KeyShape)> = keyframes_of(p.keys)
        .zip(shapes.into_iter().chain(std::iter::repeat(KeyShape::parse(""))))
        .filter_map(|((t, tok), shape)| Some((t.saturating_sub(p.base).max(0), tok.parse::<f64>().ok().filter(|v| v.is_finite())?, shape)))
        .collect();
    raw.sort_by_key(|k| k.0);
    for (i, (t, kv, shape)) in raw.iter().enumerate() {
        let mut key = Keyframe::new(Tick(*t), ParamValue::Float(map(*kv)));
        key.interp = shape.interpolation();
        key.out_influence = shape.influence_out;
        key.in_influence = shape.influence_in;
        if shape.code == 5 {
            // handle slopes as multiples of the straight line of the segment they lead into / come out of
            let rate = |a: usize, b: usize| {
                let (ta, va) = (raw[a].0, raw[a].1);
                let (tb, vb) = (raw[b].0, raw[b].1);
                let secs = (tb - ta) as f64 / TICKS_PER_SECOND as f64;
                (secs > 0.0).then(|| (vb - va) / secs).filter(|r| r.abs() > 1e-12)
            };
            key.out_speed = raw.get(i + 1).and_then(|_| rate(i, i + 1)).map_or(0.0, |r| shape.slope_out / r);
            key.in_speed = i.checked_sub(1).and_then(|prev| rate(prev, i)).map_or(0.0, |r| shape.slope_in / r);
        }
        pr.keyframes.push(key);
    }
    if let Some(k) = pr.keyframes.first() {
        pr.value = k.value.clone();
    }
    Some(pr)
}

fn point_param(p: &Par, map: impl Fn(f64, f64) -> Vec2) -> Option<Param> {
    let (x, y) = point_of(value_token(p.first)?)?;
    let mut pr = Param::new(ParamValue::Vec2(map(x, y)));
    for ((t, tok), shape) in keyframes_of(p.keys).zip(key_shapes(p.keys).into_iter().chain(std::iter::repeat(KeyShape::parse("")))) {
        if let Some((kx, ky)) = point_of(tok) {
            let mut key = Keyframe::new(Tick(t.saturating_sub(p.base).max(0)), ParamValue::Vec2(map(kx, ky)));
            // (a point's curve comes in two parts, one per axis; only a hold is the same for both)
            if shape.interpolation() == Interpolation::Hold {
                key.interp = Interpolation::Hold;
            }
            pr.keyframes.push(key);
        }
    }
    pr.keyframes.sort_by_key(|k| k.time);
    if let Some(k) = pr.keyframes.first() {
        pr.value = k.value.clone();
    }
    Some(pr)
}

impl<'a> Imp<'a, '_> {
    // -----------------------------------------------------------------------------------------
    // The project panel
    // -----------------------------------------------------------------------------------------

    fn walk_bin(&mut self, container: N<'a>, bin: Option<BinId>, depth: usize) {
        if depth > MAX_DEPTH {
            self.report.warn("bins nested too deeply were skipped");
            return;
        }
        let Some(items) = at(container, &["ProjectItemContainer", "Items"]) else { return };
        for item in self.doc.list(items) {
            match item.tag_name().name() {
                "BinProjectItem" => {
                    let name = path_text(item, &["ProjectItem", "Name"]).filter(|n| !n.is_empty()).unwrap_or("Bin");
                    let b = self.b.bin(name, bin);
                    self.walk_bin(item, Some(b), depth + 1);
                }
                "ClipProjectItem" => self.master_clip(item, bin),
                _ => {}
            }
        }
    }

    /// A master clip in a bin: its media file becomes a media item, its sequence a sequence.
    fn master_clip(&mut self, item: N<'a>, bin: Option<BinId>) {
        let Some(master) = self.doc.via(item, "MasterClip") else { return };
        let name = path_text(item, &["ProjectItem", "Name"]).filter(|n| !n.is_empty()).or_else(|| child_text(master, "Name")).unwrap_or("Clip").to_string();
        let Some(clips) = child(master, "Clips") else { return };
        for clip in self.doc.list(clips) {
            match self.source(clip) {
                Some(Source::Sequence(s)) => {
                    self.pending.push((s, bin));
                    return;
                }
                Some(Source::Media(m)) => {
                    // a title is made when a sequence says how big it is: remember where Premiere keeps it
                    if let Some(uid) = m.attribute("ObjectUID")
                        && child_text(m, "ImplementationID") == Some(IMPL_TITLE)
                        && self.title_masters.iter().all(|t| t.uid != uid)
                    {
                        self.title_masters.push(TitleMaster { uid, media: m, name: name.clone(), bin });
                    }
                    self.media_item(m, &name, bin, None);
                    return;
                }
                None => {}
            }
        }
    }

    /// What a clip plays.
    fn source(&self, clip: N<'a>) -> Option<Source<'a>> {
        let src = self.doc.via(at(clip, &["Clip"])?, "Source")?;
        if let Some(m) = at(src, &["MediaSource"]).and_then(|s| self.doc.via(s, "Media")) {
            return Some(Source::Media(m));
        }
        at(src, &["SequenceSource"]).and_then(|s| self.doc.via(s, "Sequence")).map(Source::Sequence)
    }

    // -----------------------------------------------------------------------------------------
    // Media
    // -----------------------------------------------------------------------------------------

    /// The media item of a `Media` object. `frame` is the size and rate of the sequence that uses it: media
    /// made by Premiere itself (black video, mattes, titles) exists only where a sequence uses it.
    fn media_item(&mut self, m: N<'a>, fallback: &str, bin: Option<BinId>, frame: Option<Frame>) -> Option<ItemId> {
        let uid = m.attribute("ObjectUID")?;
        if let Some(done) = self.media.get(uid) {
            return *done;
        }
        let made = self.make_media(m, uid, fallback, bin, frame);
        // synthetic media waits for a sequence that says how big it is
        if made.is_some() || frame.is_some() || self.is_file(m) {
            self.media.insert(uid, made);
        }
        made
    }

    fn is_file(&self, m: N<'a>) -> bool {
        let path = child_text(m, "FilePath").unwrap_or("");
        path.is_empty() || !path.bytes().all(|b| b.is_ascii_digit())
    }

    fn make_media(&mut self, m: N<'a>, uid: &str, fallback: &str, bin: Option<BinId>, frame: Option<Frame>) -> Option<ItemId> {
        let title = child_text(m, "Title").filter(|t| !t.is_empty()).unwrap_or(fallback).to_string();
        let path = child_text(m, "ActualMediaFilePath").filter(|p| !p.is_empty()).or_else(|| child_text(m, "FilePath")).unwrap_or("");
        let implementation = child_text(m, "ImplementationID").unwrap_or("");
        let video = self.doc.via(m, "VideoStream");
        let audio = self.doc.via(m, "AudioStream");

        // Premiere's own media has a four-character code where the path would be
        if !self.is_file(m) || implementation == IMPL_SYNTHETIC || implementation == IMPL_TITLE {
            let frame = frame?;
            let spec = MediaSpec { video: Some((frame.w, frame.h, frame.rate)), ..Default::default() };
            let code = path.parse::<u32>().map(u32::to_be_bytes).unwrap_or_default();
            let (key, generator) = match (&code, implementation) {
                (_, IMPL_TITLE) => {
                    self.titles += 1;
                    (format!("title:{uid}"), Generator::TransparentVideo)
                }
                (b"BLAK", _) => ("black".to_string(), Generator::BlackVideo),
                (b"COLR", _) => {
                    self.mattes += 1;
                    (format!("matte:{uid}"), Generator::ColorMatte { color: [0.0, 0.0, 0.0, 1.0] })
                }
                (b"capt", _) => return None,
                _ => {
                    self.report.warn(format!("\"{title}\" is media Premiere makes itself that has no equivalent; imported as Black Video"));
                    (format!("synthetic:{uid}"), Generator::BlackVideo)
                }
            };
            let label = if matches!(generator, Generator::BlackVideo) { generator.label() } else { title };
            return Some(self.b.generator_media(&format!("gen:{key}:{}x{}", frame.w, frame.h), &label, generator, &spec, bin));
        }

        let rate = video.and_then(|v| child_i64(v, "FrameRate")).and_then(rate_of);
        let size = video.and_then(|v| child_text(v, "FrameRect")).and_then(rect_size);
        let channels = audio.and_then(|a| child_text(a, "AudioChannelLayout")).map(|l| l.matches("channellabel").count().clamp(1, 64) as u32);
        let sample_rate = audio.and_then(|a| child_i64(a, "FrameRate")).and_then(sample_rate_of);
        let duration = [video, audio].into_iter().flatten().filter_map(|s| child_i64(s, "Duration")).filter(|d| *d > 0).max().map(Tick);
        let start_tc = child_i64(m, "Start").zip(rate).map(|(s, r)| r.frame_at(Tick(s)));
        let mut spec = MediaSpec {
            duration,
            video: video.map(|_| {
                let (w, h) = size.unwrap_or((1920, 1080));
                (w, h, rate.unwrap_or_default())
            }),
            audio: audio.map(|_| (sample_rate.unwrap_or(48_000), channels.unwrap_or(2))),
            start_tc: start_tc.filter(|_| video.is_some()),
            kind: None,
        };
        if spec.video.is_none() && spec.audio.is_none() {
            match kind_from_ext(path) {
                MediaKind::AudioOnly => spec.audio = Some((48_000, 2)),
                k => {
                    spec.video = Some((1920, 1080, FrameRate::default()));
                    spec.kind = Some(k);
                }
            }
        }
        let resolved = resolve_path(path, self.opts.base_dir.as_deref());
        let name = match resolved.rsplit(['/', '\\']).next() {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => title,
        };
        if path.to_ascii_lowercase().ends_with(".aep") {
            self.comps += 1;
        }
        Some(self.b.file_media(&format!("file:{resolved}"), &name, &resolved, &spec, bin))
    }

    // -----------------------------------------------------------------------------------------
    // Sequences
    // -----------------------------------------------------------------------------------------

    fn sequence(&mut self, s: N<'a>, bin: Option<BinId>) -> Option<ItemId> {
        let uid = s.attribute("ObjectUID")?;
        if let Some(id) = self.seqs.get(uid) {
            return Some(*id);
        }
        if !self.in_progress.insert(uid) {
            self.report.warn("recursive nested sequence ignored");
            return None;
        }
        let name = child_text(s, "Name").filter(|n| !n.is_empty()).unwrap_or("Sequence").to_string();
        let mut groups: HashMap<&str, N<'a>> = HashMap::new();
        if let Some(tg) = child(s, "TrackGroups") {
            for g in children(tg, "TrackGroup") {
                if let (Some(kind), Some(group)) = (child_text(g, "First"), self.doc.via(g, "Second")) {
                    groups.insert(kind, group);
                }
            }
        }
        let video_group = groups.get(GROUP_VIDEO).copied();
        let audio_group = groups.get(GROUP_AUDIO).copied();
        let rate = video_group.and_then(|g| at(g, &["TrackGroup"])).and_then(|g| child_i64(g, "FrameRate")).and_then(rate_of).unwrap_or_default();
        let (w, h) = video_group.and_then(|g| child_text(g, "FrameRect")).and_then(rect_size).unwrap_or((1920, 1080));
        let mut settings = settings_for(rate, w, h, false);
        if let Some(sr) = audio_group.and_then(|g| at(g, &["TrackGroup"])).and_then(|g| child_i64(g, "FrameRate")).and_then(sample_rate_of) {
            settings.sample_rate = sr;
        }
        let frame = Frame { w, h, rate };
        // the Mix: its channel format is the sequence's, its fader the sequence's level
        let mix = audio_group.and_then(|g| self.doc.via(g, "MasterTrack")).and_then(|m| child(m, "AudioTrack"));
        if premiere_channels(mix.and_then(|t| child_i64(t, "ChannelType"))) == Some(AudioChannels::Surround51) {
            settings.audio_master = AudioChannels::Surround51;
        }
        let id = self.b.reserve_sequence(&name, settings.clone(), bin);
        self.seqs.insert(uid, id);
        let mut seq = empty_sequence(settings);
        let mut clip_of: HashMap<u64, ClipId> = HashMap::new();
        for (kind, group) in [(TrackKind::Video, video_group), (TrackKind::Audio, audio_group)] {
            let Some(tracks) = group.and_then(|g| at(g, &["TrackGroup", "Tracks"])) else { continue };
            for (ti, tn) in self.doc.list(tracks).into_iter().enumerate() {
                if !self.b.ensure_tracks(&mut seq, kind, ti + 1) {
                    self.report.warn(format!("Premiere {kind:?} tracks beyond {MAX_IMPORTED_TRACKS} were skipped"));
                    break;
                }
                self.track(&mut seq, kind, ti, tn, frame, &mut clip_of);
            }
        }
        if let Some(db) = mix.and_then(|t| self.fader_db(t)) {
            seq.master_volume_db = db;
        }
        self.links(&mut seq, s, &clip_of);
        seq.markers = self.markers(s);
        if seq.video_tracks.is_empty() {
            self.b.ensure_tracks(&mut seq, TrackKind::Video, 1);
        }
        if seq.audio_tracks.is_empty() {
            self.b.ensure_tracks(&mut seq, TrackKind::Audio, 1);
        }
        self.b.put_sequence(id, seq);
        self.in_progress.remove(uid);
        Some(id)
    }

    fn track(&mut self, seq: &mut Sequence, kind: TrackKind, ti: usize, tn: N<'a>, frame: Frame, clip_of: &mut HashMap<u64, ClipId>) {
        let Some(ct) = child(tn, "ClipTrack") else { return };
        if let Some(t) = child(ct, "Track")
            && let Some(track) = seq.tracks_mut(kind).get_mut(ti)
        {
            track.enabled = !child_bool(t, "IsMuted").unwrap_or(false);
            track.locked = child_bool(t, "IsLocked").unwrap_or(false);
        }
        // an audio track's channel format and its mixer fader
        if kind == TrackKind::Audio
            && let Some(at) = child(tn, "AudioTrack")
        {
            let channels = premiere_channels(child_i64(at, "ChannelType"));
            let db = self.fader_db(at);
            if let Some(track) = seq.tracks_mut(kind).get_mut(ti) {
                if let Some(c) = channels {
                    track.channels = c;
                }
                if let Some(db) = db {
                    track.set_lane_static(LANE_VOLUME, db);
                }
            }
        }
        if let Some(items) = at(ct, &["ClipItems", "TrackItems"]) {
            for n in self.doc.list(items) {
                let Some(item) = self.clip_item(n, kind, frame) else { continue };
                if let Some(oid) = n.attribute("ObjectID").and_then(|v| v.parse::<u64>().ok()) {
                    clip_of.insert(oid, item.id);
                }
                let overlaps = seq.tracks_mut(kind).get(ti).is_some_and(|t| t.items.iter().any(|o| o.start < item.end() && item.start < o.end()));
                if overlaps {
                    self.report.warn("overlapping clips on one track; the later one was moved to a new track");
                    if self.b.place(seq, kind, ti + 1, item).is_none() {
                        self.report.warn(format!("Premiere {kind:?} track exceeds the {MAX_IMPORTED_TRACKS}-track import limit; clip was skipped"));
                    }
                } else if let Some(t) = seq.tracks_mut(kind).get_mut(ti) {
                    t.items.push(item);
                }
            }
        }
        if let Some(t) = seq.tracks_mut(kind).get_mut(ti) {
            t.sort();
        }
        if let Some(items) = at(ct, &["TransitionItems", "TrackItems"]) {
            for n in self.doc.list(items) {
                self.transition(seq, kind, ti, n);
            }
        }
    }

    /// A track item as a clip.
    fn clip_item(&mut self, n: N<'a>, kind: TrackKind, frame: Frame) -> Option<TrackItem> {
        let cti = child(n, "ClipTrackItem")?;
        let span = child(cti, "TrackItem")?;
        let (start, end) = (child_i64(span, "Start")?, child_i64(span, "End")?);
        if end <= start {
            return None;
        }
        let sub = self.doc.via(cti, "SubClip")?;
        let clip = self.doc.via(sub, "Clip")?;
        let c = child(clip, "Clip")?;
        let mut name = child_text(sub, "Name").unwrap_or("").to_string();
        let mut in_point = child_i64(c, "InPoint").unwrap_or(0).max(0);
        let mut speed_raw = child_f64(c, "PlaybackSpeed").filter(|s| s.is_finite() && *s != 0.0).unwrap_or(1.0);
        // Time remapping (variable speed): the remap curve becomes speed keys (`prproj_remap`). A curve we cannot follow (it
        // freezes or reverses) leaves the clip at its average speed, so it starts and ends on the same frames.
        let mut remap = None;
        if let Some(tr) = self.doc.via(c, "TimeRemapping") {
            let out = child_i64(c, "OutPoint").filter(|o| *o > in_point);
            let curve = self.doc.via(tr, "Keyframes").and_then(|k| child_text(k, "Keyframes")).map(prproj_remap::parse).unwrap_or_default();
            remap = out.and_then(|out| prproj_remap::remap(&curve, in_point, out));
            if remap.is_some() {
                self.speed_ramps += 1;
            } else {
                self.variable_speed += 1;
                // the In and Out points are positions on the retimed curve: the media they show comes from the curve
                if let Some(out) = out
                    && let (Some(s_in), Some(s_out)) = (prproj_remap::media_at(&curve, in_point), prproj_remap::media_at(&curve, out))
                    && s_in >= 0.0
                    && s_out.is_finite()
                {
                    in_point = s_in.round() as i64;
                    speed_raw = ((s_out - s_in) / (end - start) as f64 * 10_000.0).round() / 10_000.0;
                    if speed_raw == 0.0 {
                        speed_raw = 1.0;
                    }
                }
            }
        }

        let adjustment = kind == TrackKind::Video && self.is_adjustment(clip, &name);
        // a legacy title whose text can be read becomes a graphic clip with that text on it
        let source = if adjustment { None } else { Some(self.source(clip)?) };
        let title = match &source {
            Some(Source::Media(m)) if kind == TrackKind::Video && child_text(*m, "ImplementationID") == Some(IMPL_TITLE) => {
                self.doc.importer_prefs(*m).and_then(prproj_title::read).zip(m.attribute("ObjectUID"))
            }
            _ => None,
        };
        let item = if adjustment {
            self.adjustment_layer(frame)
        } else if let Some((title, uid)) = &title {
            self.title_source(uid, &name, frame, title)
        } else {
            match source? {
                Source::Sequence(s) => self.sequence(s, None)?,
                Source::Media(m) => self.media_item(m, &name, None, Some(frame))?,
            }
        };
        if name.is_empty() {
            name = self.b.p.item(item).map(|i| i.name.clone()).unwrap_or_default();
        }
        let mut ti = self.b.clip(item, kind, if name.is_empty() { "Clip" } else { &name }, Tick(start), Tick(end - start), Tick(in_point));
        if adjustment {
            ti.source_in = Tick::ZERO;
        } else {
            ti.speed = speed_raw.abs();
            ti.reverse = speed_raw < 0.0;
            if let Some(r) = &remap {
                // the clip's own speed is the average over its length; the speed keys carry the ramp
                ti.source_in = Tick(r.source_in);
                ti.speed = ((r.source_out - r.source_in) as f64 / (end - start) as f64).max(1e-6);
                ti.reverse = false;
                if kind == TrackKind::Video
                    && let (Some(fx), Some(first)) = (ti.effect_mut("time_remap"), r.keys.first())
                {
                    let mut speed = Param::new(ParamValue::Float(first.percent));
                    speed.keyframes = r
                        .keys
                        .iter()
                        .map(|k| {
                            let mut key = Keyframe::new(Tick(k.s), ParamValue::Float(k.percent));
                            if k.hold {
                                key.interp = filmcraft_project::Interpolation::Hold;
                            }
                            key
                        })
                        .collect();
                    fx.params.insert("speed".into(), speed);
                }
            }
        }
        if let Some(l) = path_text(c, &["Node", "Properties", "asl.clip.label.name"]).and_then(label_of) {
            ti.label = l;
        }
        if kind == TrackKind::Audio {
            self.audio_details(&mut ti, clip, item);
        }
        if let Some((title, _)) = &title {
            self.titles_read += 1;
            self.title_shapes_skipped += title.shapes_skipped;
            // a graphic has no source time: Premiere starts a title one hour in, which would put every keyframe of the layers past their end
            ti.source_in = Tick::ZERO;
            self.rolls += usize::from(title.is_roll());
            // the clip shows what its bin item holds: the same objects (and roll), so an edit reaches every clip of the title
            if let Some(master) = self.b.p.source_graphics.get(&item) {
                ti.graphic = master.meta.clone().map(Box::new);
                ti.effects.extend(master.layers.iter().cloned());
            }
        }
        let src = self.source_size(item).unwrap_or((frame.w, frame.h));
        self.key_base = if title.is_some() { in_point } else { 0 };
        self.components(&mut ti, cti, kind, frame, src);
        self.key_base = 0;
        Some(ti)
    }

    /// The level set on a track's (or the Mix's) mixer fader, in dB: a gain where 1.0 is 0 dB (its top is +15 dB).
    /// `None` when it was left at 0 dB.
    fn fader_db(&mut self, audio_track: N<'a>) -> Option<f64> {
        let chain = child(audio_track, "ComponentOwner").and_then(|o| self.doc.via(o, "Components"))?;
        let list = at(chain, &["ComponentChain", "Components"])?;
        let fader = self.doc.list(list).into_iter().find(|c| c.tag_name().name() == "AudioFader")?;
        let params = self.params_of(fader);
        let volume = params.iter().find(|p| p.name.eq_ignore_ascii_case("Volume"))?;
        if !volume.keys.is_empty() {
            self.report.warn("mixer fader automation was not imported (the fader's starting level was)");
        }
        let gain = value_token(volume.first)?.parse::<f64>().ok().filter(|g| g.is_finite() && *g >= 0.0)?;
        ((gain - 1.0).abs() > 1e-6).then(|| gain_to_db(gain))
    }

    /// The master clip gain and which source channels the clip plays: one channel of a stereo file, or the six speakers
    /// of a 5.1 clip.
    fn audio_details(&mut self, ti: &mut TrackItem, clip: N<'a>, item: ItemId) {
        if let Some(g) = child_f64(clip, "Gain").filter(|g| g.is_finite() && *g > 0.0 && (*g - 1.0).abs() > 1e-6) {
            ti.gain_db = gain_to_db(g);
        }
        let Some(list) = child(clip, "SecondaryContents") else { return };
        let contents = self.doc.list(list);
        if let [only] = contents[..]
            && let Some(ch) = child_i64(only, "ChannelIndex").and_then(|c| u16::try_from(c).ok())
            && matches!(self.b.p.item(item).map(|i| &i.kind), Some(ItemKind::Media(m)) if m.info.audio().is_some_and(|a| a.channels > 1))
        {
            ti.source_channels = vec![ch];
            return;
        }
        if !matches!(contents.len(), 2 | 6) {
            return;
        }
        let Some(ItemKind::Media(m)) = self.b.p.item(item).map(|i| &i.kind) else { return };
        let Some(have) = m.info.audio().map(|a| u64::from(a.channels)).filter(|n| *n > 0) else { return };
        // (Premiere writes "no source" as the largest unsigned number)
        let picks: Vec<u64> = contents.iter().filter_map(|c| child_text(*c, "ChannelIndex").and_then(|t| t.trim().parse().ok())).collect();
        let in_order = picks.iter().enumerate().all(|(i, p)| u64::try_from(i) == Ok(*p));
        if picks.len() != contents.len() || in_order || picks.iter().any(|p| *p >= have && *p != u64::MAX) {
            return;
        }
        ti.source_channels = picks.iter().map(|p| u16::try_from(*p).unwrap_or(SILENT_CHANNEL)).collect();
    }

    fn source_size(&self, item: ItemId) -> Option<(u32, u32)> {
        match &self.b.p.item(item)?.kind {
            ItemKind::Media(m) => m.info.video.as_ref().map(|v| (v.width, v.height)),
            ItemKind::Sequence(s) => Some((s.settings.width, s.settings.height)),
            _ => None,
        }
    }

    /// Premiere makes an adjustment layer from black video; the project item is named "Adjustment Layer".
    fn is_adjustment(&self, clip: N<'a>, name: &str) -> bool {
        let Some(Source::Media(m)) = self.source(clip) else { return false };
        let black = child_text(m, "FilePath").and_then(|p| p.parse::<u32>().ok()).is_some_and(|c| &c.to_be_bytes() == b"BLAK");
        black && name.trim().to_ascii_lowercase().starts_with("adjustment layer")
    }

    /// The bin item of a title at a frame size: a source graphic with Premiere's name, in Premiere's bin.
    fn title_source(&mut self, uid: &'a str, clip_name: &str, frame: Frame, title: &prproj_title::Title) -> ItemId {
        if let Some(id) = self.title_sources.get(&(uid, frame.w, frame.h)) {
            return *id;
        }
        let (name, bin) = self.title_masters.iter().find(|t| t.uid == uid).map_or((clip_name, None), |t| (t.name.as_str(), t.bin));
        let mut name = if name.is_empty() { "Title".to_string() } else { name.to_string() };
        // one title used at two picture sizes is two titles here: the later one says which size it is
        if self.title_sources.keys().any(|k| k.0 == uid) {
            name = format!("{name} ({}x{})", frame.w, frame.h);
        }
        let mut layers = title_layers(title, frame);
        filmcraft_project::graphic::ensure_layer_uids(&mut layers);
        let meta = title.is_roll().then(|| roll_meta(title, frame.rate));
        let id = self.b.p.add_item(&name, Label::Rose, ItemKind::Graphic { width: frame.w, height: frame.h, rate: frame.rate }, bin);
        self.b.p.source_graphics.insert(id, SourceGraphic { layers, meta });
        self.title_sources.insert((uid, frame.w, frame.h), id);
        id
    }

    /// Titles in Premiere's bins that no sequence uses belong in our bins too, at their own size.
    fn unused_titles(&mut self) {
        let rate = self.b.p.sequences().find_map(|q| q.as_sequence().map(|s| s.settings.frame_rate));
        let unused: Vec<(&'a str, N<'a>)> =
            self.title_masters.iter().filter(|t| self.title_sources.keys().all(|k| k.0 != t.uid)).map(|t| (t.uid, t.media)).collect();
        for (uid, media) in unused {
            let Some(title) = self.doc.importer_prefs(media).and_then(prproj_title::read) else { continue };
            // (the reader only returns positive sizes; a damaged one is held to what a sequence can be)
            let side = |v: f64| v.round().clamp(1.0, 16_384.0) as u32;
            let frame = Frame { w: side(title.width), h: side(title.height), rate: rate.unwrap_or_default() };
            self.title_source(uid, "", frame, &title);
        }
    }

    fn adjustment_layer(&mut self, frame: Frame) -> ItemId {
        if let Some(id) = self.adjustment.get(&(frame.w, frame.h)) {
            return *id;
        }
        let kind = ItemKind::AdjustmentLayer { width: frame.w, height: frame.h, rate: frame.rate, duration: frame.rate.tick_of(108_000) };
        let id = self.b.p.add_item("Adjustment Layer", Label::Lavender, kind, None);
        self.adjustment.insert((frame.w, frame.h), id);
        id
    }

    // -----------------------------------------------------------------------------------------
    // Effects
    // -----------------------------------------------------------------------------------------

    fn params_of(&self, c: N<'a>) -> Vec<Par<'a>> {
        let Some(list) = comp_of(c).and_then(|k| child(k, "Params")) else { return Vec::new() };
        self.doc
            .list(list)
            .into_iter()
            .map(|p| Par {
                name: child_text(p, "Name").unwrap_or(""),
                id: child_i64(p, "ParameterID").unwrap_or(-1),
                first: child_text(p, "StartKeyframe").unwrap_or(""),
                // (Premiere leaves the flag out of some parameters that do have keys: only an explicit "false" means none)
                keys: if child_bool(p, "IsTimeVarying").unwrap_or(true) { child_text(p, "Keyframes").unwrap_or("") } else { "" },
                base: self.key_base,
                blob_hash: child(p, "StartKeyframeValue").and_then(|n| n.attribute("BinaryHash")).unwrap_or(""),
                blob: child(p, "StartKeyframeValue").and_then(|n| n.text()).map_or("", str::trim),
            })
            .collect()
    }

    fn components(&mut self, ti: &mut TrackItem, cti: N<'a>, kind: TrackKind, frame: Frame, src: (u32, u32)) {
        let Some(chain) = child(cti, "ComponentOwner").and_then(|o| self.doc.via(o, "Components")) else { return };
        let Some(list) = at(chain, &["ComponentChain", "Components"]) else { return };
        for c in self.doc.list(list) {
            self.component(ti, c, kind, frame, src);
        }
    }

    fn component(&mut self, ti: &mut TrackItem, c: N<'a>, kind: TrackKind, frame: Frame, src: (u32, u32)) {
        let Some(comp) = comp_of(c) else { return };
        let display = child_text(comp, "DisplayName").unwrap_or("");
        let bypass = child_bool(comp, "Bypass").unwrap_or(false);
        let match_name = child_text(c, "MatchName").unwrap_or(display);
        let params = self.params_of(c);
        let find = |name: &str| params.iter().find(|p| p.name.eq_ignore_ascii_case(name));
        let (fw, fh) = (f64::from(frame.w), f64::from(frame.h));
        let (sw, sh) = (f64::from(src.0), f64::from(src.1));
        if kind == TrackKind::Audio {
            self.audio_component(ti, display, bypass, &params);
            return;
        }
        match match_name {
            "AE.ADBE Motion" => {
                if let Some(p) = find("Position").and_then(|p| point_param(p, |x, y| Vec2::new(x * fw, y * fh))) {
                    let centred = p.value.as_vec2().is_some_and(|v| (v.x - fw / 2.0).abs() < 1e-6 && (v.y - fh / 2.0).abs() < 1e-6);
                    if p.is_animated() || !centred {
                        set_param(ti, "motion", "position", p);
                    }
                }
                for (name, key) in [("Scale", "scale"), ("Scale Width", "scale_width"), ("Rotation", "rotation"), ("Anti-flicker Filter", "anti_flicker")] {
                    if let Some(p) = find(name).and_then(|p| float_param(p, |v| v)) {
                        set_param(ti, "motion", key, p);
                    }
                }
                if let Some(p) = params.iter().find(|p| p.id == 4)
                    && let Some(tok) = value_token(p.first)
                {
                    set_param(ti, "motion", "uniform_scale", Param::new(ParamValue::Bool(!tok.eq_ignore_ascii_case("false"))));
                }
                if let Some(p) = find("Anchor Point").and_then(|p| point_param(p, |x, y| Vec2::new(x * sw, y * sh))) {
                    let centred = p.value.as_vec2().is_some_and(|v| (v.x - sw / 2.0).abs() < 1e-6 && (v.y - sh / 2.0).abs() < 1e-6);
                    if p.is_animated() || !centred {
                        set_param(ti, "motion", "anchor", p);
                    }
                }
                if let Some(e) = ti.effect_mut("motion") {
                    e.enabled = !bypass;
                }
            }
            "AE.ADBE Opacity" => {
                if let Some(p) = find("Opacity").and_then(|p| float_param(p, |v| v)) {
                    set_param(ti, "opacity", "opacity", p);
                }
                // Blend Mode (ParameterID 2): Premiere numbers its list in an order of its own
                if let Some(n) =
                    params.iter().find(|p| p.id == 2 && p.name.eq_ignore_ascii_case("Blend Mode")).and_then(|p| value_token(p.first)?.parse::<f64>().ok())
                {
                    match PREMIERE_BLEND_MODES.iter().find(|(v, _)| *v as f64 == n) {
                        Some((_, name)) => {
                            if let Some(ix) = filmcraft_project::effect::BLEND_MODES.iter().position(|m| m == name) {
                                set_param(ti, "opacity", "blend", Param::new(ParamValue::Choice(ix as u32)));
                            }
                        }
                        None => self.blends_unknown += 1,
                    }
                }
                self.masks(ti, c, bypass, src);
            }
            "AE.ADBE Lumetri" => self.lumetri(ti, &params, bypass),
            _ => self.generic_effect(ti, display, &params, bypass),
        }
    }

    /// The masks of an Opacity component (its `SubComponents`) onto the clip's Opacity: path (keyframed paths too), feather,
    /// opacity, expansion and inverted. A bypassed Opacity or mask comes in switched off (mode None) so it can be turned back on.
    fn masks(&mut self, ti: &mut TrackItem, opacity: N<'a>, opacity_bypass: bool, src: (u32, u32)) {
        let Some(subs) = child(opacity, "SubComponents") else { return };
        let (w, h) = (f64::from(src.0), f64::from(src.1));
        let mut found = Vec::new();
        for sub in self.doc.list(subs).into_iter().take(MAX_MASKS) {
            if child_text(sub, "MatchName") != Some("AE.ADBE AEMask") {
                continue;
            }
            let params = self.params_of(sub);
            let find = |name: &str| params.iter().find(|p| p.name.eq_ignore_ascii_case(name));
            let Some(path) = find("Mask Path").and_then(|p| self.mask_path(p, w, h)) else {
                self.masks_unread += 1;
                continue;
            };
            let comp = child(sub, "Component");
            let label = comp
                .and_then(|c| child_text(c, "InstanceName"))
                .filter(|n| !n.is_empty())
                .map_or_else(|| found.len() + 1, |n| n.parse().unwrap_or(found.len() + 1));
            let mut mask = Mask::new(format!("Mask ({label})"), MaskPath::default());
            mask.path = path;
            if let Some(p) = find("Mask Feather").and_then(|p| float_param(p, |v| v.max(0.0))) {
                mask.feather = p;
            }
            if let Some(p) = find("Mask Opacity").and_then(|p| float_param(p, |v| v.clamp(0.0, 100.0))) {
                mask.opacity = p;
            }
            if let Some(p) = find("Mask Expansion").and_then(|p| float_param(p, |v| v)) {
                mask.expansion = p;
            }
            // (the boolean among the mask's parameters, ParameterID 10)
            mask.inverted = params.iter().find(|p| p.id == 10).and_then(|p| value_token(p.first)).is_some_and(|t| t.eq_ignore_ascii_case("true"));
            if opacity_bypass || comp.and_then(|c| child_bool(c, "Bypass")).unwrap_or(false) {
                mask.mode = MaskMode::None;
            }
            found.push(mask);
        }
        if found.is_empty() {
            return;
        }
        if ti.effect("opacity").is_none()
            && let Some(d) = find_effect("opacity")
        {
            ti.effects.push(d.instance());
        }
        if let Some(e) = ti.effect_mut("opacity") {
            e.masks.extend(found);
        }
    }

    /// A `Mask Path` parameter as ours (in the picture's pixels): its value, and a key for each of its keyframes. `None` when no
    /// path in it could be read.
    fn mask_path(&self, p: &Par<'a>, w: f64, h: f64) -> Option<Param> {
        let mut keys: Vec<Keyframe> = keyframes_of(p.keys)
            .filter_map(|(t, tok)| {
                let path = prproj_title::base64(tok).and_then(|b| prproj_mask::path_from_blob(&b, w, h))?;
                Some(Keyframe::new(Tick(t.saturating_sub(p.base).max(0)), ParamValue::Path(path)))
            })
            .collect();
        keys.sort_by_key(|k| k.time);
        let value = match keys.first() {
            Some(k) => k.value.clone(),
            None => ParamValue::Path(self.doc.blob(p).and_then(|b| prproj_mask::path_from_blob(&b, w, h))?),
        };
        let mut param = Param::new(value);
        param.keyframes = keys;
        Some(param)
    }

    /// Lumetri Color onto Color Grading: the sliders, and the curves and colour wheels Premiere keeps in binary
    /// parameters ([`prproj_lumetri`]), and HSL Secondary: its key (a binary parameter), its switch and its correction.
    fn lumetri(&mut self, ti: &mut TrackItem, params: &[Par<'a>], bypass: bool) {
        let Some(def) = find_effect("lumetri") else { return };
        let mut inst = def.instance();
        inst.enabled = !bypass;
        // HSL Secondary's own switch (parameter 68): off keeps the key but not its effect
        let mut hsl_switch = true;
        for p in params {
            if !p.blob_hash.is_empty() || !p.blob.is_empty() {
                if prproj_lumetri::is_blob(p.id)
                    && let Some(data) = self.doc.blob(p)
                {
                    match prproj_lumetri::apply(&mut inst, p.id, &data) {
                        prproj_lumetri::Read::Done => {}
                        prproj_lumetri::Read::Unreadable => {
                            if self.lumetri_warned.insert("unreadable") {
                                self.report.warn("Lumetri HSL Secondary is stored by Premiere in a form that cannot be read; it was left off");
                            }
                        }
                        prproj_lumetri::Read::Partly(what) => {
                            if self.lumetri_warned.insert(what) {
                                self.report.warn(format!("Lumetri HSL Secondary's {what} has no equivalent in Color Grading and was left open"));
                            }
                        }
                    }
                }
                continue;
            }
            if p.id == prproj_lumetri::HSL_SWITCH {
                hsl_switch = value_token(p.first).is_some_and(|t| t.eq_ignore_ascii_case("true") || t.parse::<f64>().is_ok_and(|n| n != 0.0));
                continue;
            }
            if let Some(tok) = value_token(p.first)
                && let Some(what) = lumetri_param(&mut inst, p.id, tok)
            {
                self.report.warn(format!("Lumetri {what} from Premiere's own list has no equivalent and was left off"));
            }
        }
        if !hsl_switch && let Some(on) = inst.params.get_mut("hsl_on") {
            *on = Param::new(ParamValue::Bool(false));
        }
        ti.effects.push(inst);
    }

    /// An audio effect: Volume and Channel Volume (kept as real gains), the others normalised (see `prproj_audio`).
    fn audio_component(&mut self, ti: &mut TrackItem, display: &str, bypass: bool, params: &[Par<'a>]) {
        let find = |name: &str| params.iter().find(|p| p.name.eq_ignore_ascii_case(name));
        match display {
            "Volume" => {
                if let Some(pr) = find("Level").and_then(|p| float_param(p, premiere_level_db)) {
                    set_param(ti, "volume", "level", pr);
                }
                if let Some(e) = ti.effect_mut("volume") {
                    e.enabled = !bypass;
                }
            }
            "Channel Volume" => {
                // (a 5.1 clip has the other four as well)
                let channels = [
                    ("Left", "left"),
                    ("Right", "right"),
                    ("Center", "center"),
                    ("LFE", "lfe"),
                    ("Left Surround", "left_surround"),
                    ("Right Surround", "right_surround"),
                ];
                for (name, key) in channels {
                    if let Some(pr) = find(name).and_then(|p| float_param(p, premiere_level_db)) {
                        set_param(ti, "channel_volume", key, pr);
                    }
                }
                if let Some(e) = ti.effect_mut("channel_volume") {
                    e.enabled = !bypass;
                }
            }
            _ => self.audio_filter(ti, display, bypass, params),
        }
    }

    /// One of Premiere's audio effects as ours, with its settings converted (`prproj_audio`).
    fn audio_filter(&mut self, ti: &mut TrackItem, display: &str, bypass: bool, params: &[Par<'a>]) {
        use filmcraft_project::effect::{EffectKind, ParamKind};
        use prproj_audio::{Applied, Quality};
        let value = |name: &str| {
            params
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
                .and_then(|p| value_token(p.first))
                .and_then(|t| t.parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        let Some(plan) = prproj_audio::plan(display, &value) else {
            // an effect of ours with the same name comes in on its defaults, anything else is left out
            match find_effect_by_name(display).filter(|d| !d.intrinsic && d.kind == EffectKind::Audio) {
                Some(def) => {
                    let mut inst = def.instance();
                    inst.enabled = !bypass;
                    ti.effects.push(inst);
                    self.report.warn(format!("audio effect \"{display}\" came in with its default settings (its own could not be read)"));
                }
                None => self.report.warn(format!("audio effect \"{display}\" is not supported and was skipped")),
            }
            return;
        };
        let Some(def) = find_effect(plan.ours) else { return };
        let mut inst = def.instance();
        inst.enabled = !bypass;
        for r in &plan.rules {
            let (Some(pd), Some(p)) = (def.param(r.to), params.iter().find(|p| p.name.eq_ignore_ascii_case(r.from))) else { continue };
            let (lo, hi) = match &pd.kind {
                ParamKind::Float { min, max, .. } => (*min, *max),
                _ => (f64::MIN, f64::MAX),
            };
            let pr = match r.conv.apply(0.0) {
                Applied::Bool(_) => value_token(p.first)
                    .and_then(|t| t.parse::<f64>().ok())
                    .map(|v| Param::new(ParamValue::Bool(matches!(r.conv.apply(v), Applied::Bool(true))))),
                Applied::Float(_) => float_param(p, |v| match r.conv.apply(v) {
                    Applied::Float(x) => x.clamp(lo, hi),
                    Applied::Bool(_) => 0.0,
                }),
            };
            if let Some(pr) = pr {
                inst.params.insert(r.to.to_string(), pr);
            }
        }
        ti.effects.push(inst);
        let note = match plan.quality {
            Quality::Exact => return,
            Quality::Estimated => format!("audio effect \"{display}\" came in as {}; its settings are estimated from Premiere's stored values", def.name),
            Quality::Similar => format!("audio effect \"{display}\" has no equal here; it came in as {} with its strength carried over", def.name),
            Quality::DefaultsOnly => format!("audio effect \"{display}\" came in as {} with its default settings (its own could not be read)", def.name),
        };
        self.report.warn(note);
    }

    /// An effect we have by name, with the parameters that carry the same name.
    fn generic_effect(&mut self, ti: &mut TrackItem, display: &str, params: &[Par<'a>], bypass: bool) {
        // Fast Blur has the controls of Gaussian Blur (Blurriness, Blur Dimensions, Repeat Edge Pixels)
        let fast = display.eq_ignore_ascii_case("Fast Blur");
        let def = find_effect_by_name(if fast { "Gaussian Blur" } else { display }).filter(|d| !d.intrinsic);
        self.fast_blurs += usize::from(fast && def.is_some());
        let Some(def) = def else {
            self.report.warn(format!("effect \"{display}\" is not supported and was skipped"));
            return;
        };
        let mut inst = def.instance();
        inst.enabled = !bypass;
        for pd in &def.params {
            let Some(p) = params.iter().find(|p| p.name.eq_ignore_ascii_case(pd.label)) else { continue };
            let pr = match &pd.default {
                ParamValue::Float(_) => float_param(p, |v| v),
                ParamValue::Bool(_) => value_token(p.first).map(|t| Param::new(ParamValue::Bool(t.eq_ignore_ascii_case("true") || t == "1"))),
                ParamValue::Choice(_) => value_token(p.first).and_then(|t| t.parse::<f64>().ok()).map(|v| Param::new(ParamValue::Choice(v.max(0.0) as u32))),
                _ => None,
            };
            if let Some(pr) = pr {
                inst.params.insert(pd.id.to_string(), pr);
            }
        }
        ti.effects.push(inst);
    }

    // -----------------------------------------------------------------------------------------
    // Transitions, links, markers
    // -----------------------------------------------------------------------------------------

    fn transition(&mut self, seq: &mut Sequence, kind: TrackKind, ti: usize, n: N<'a>) {
        let Some(t) = child(n, "TransitionTrackItem") else { return };
        let Some(span) = child(t, "TrackItem") else { return };
        let (Some(start), Some(end)) = (child_i64(span, "Start"), child_i64(span, "End")) else { return };
        if end <= start {
            return;
        }
        let (s, e) = (Tick(start), Tick(end));
        let name = child_text(t, "DisplayName").filter(|n| !n.is_empty()).unwrap_or("Cross Dissolve");
        let effect = transition_effect(name, kind == TrackKind::Audio, self.report);
        // the offset of the cut from the start of the transition
        let cut = Tick(start.saturating_add(child_i64(t, "Alignment").unwrap_or(0).clamp(0, end - start)));
        let (outgoing, incoming) = (child_bool(t, "HasOutgoingClip").unwrap_or(true), child_bool(t, "HasIncomingClip").unwrap_or(true));
        let Some(track) = seq.tracks_mut(kind).get_mut(ti) else { return };
        let from =
            outgoing.then(|| track.items.iter().filter(|i| i.end() >= s && i.end() <= e).max_by_key(|i| (i.end() == cut, i.end())).map(|i| i.id)).flatten();
        let to =
            incoming.then(|| track.items.iter().filter(|i| i.start >= s && i.start <= e).min_by_key(|i| (i.start != cut, i.start)).map(|i| i.id)).flatten();
        if from.is_none() && to.is_none() {
            self.report.warn(format!("transition \"{name}\" has no adjacent clip; skipped"));
            return;
        }
        let align = if cut <= s {
            TransitionAlign::StartAtCut
        } else if cut >= e {
            TransitionAlign::EndAtCut
        } else {
            TransitionAlign::CenterAtCut
        };
        if track.transitions.iter().any(|x| x.start == s && x.duration == e - s) {
            return;
        }
        let id = TransitionId(self.b.alloc());
        let reverse = child_bool(n, "Reverse").unwrap_or(false);
        track.transitions.push(Transition { id, effect, start: s, duration: e - s, from, to, align, reverse });
        track.sort();
    }

    /// Premiere's link groups: a clip and the clips of its other half (picture and sound).
    fn links(&mut self, seq: &mut Sequence, s: N<'a>, clip_of: &HashMap<u64, ClipId>) {
        let Some(links) = at(s, &["PersistentGroupContainer", "LinkContainer", "Links"]) else { return };
        for link in self.doc.list(links) {
            let Some(items) = at(link, &["TrackItemGroup", "TrackItems"]) else { continue };
            let members: Vec<ClipId> =
                elements(items).filter_map(|e| e.attribute("ObjectRef")?.parse::<u64>().ok()).filter_map(|oid| clip_of.get(&oid).copied()).collect();
            if members.len() < 2 {
                continue;
            }
            let group = self.b.link_id();
            for m in members {
                if let Some((_, it)) = seq.find_item_mut(m) {
                    it.link = Some(group);
                }
            }
        }
    }

    fn markers(&mut self, s: N<'a>) -> Vec<Marker> {
        let Some(list) = at(s, &["MarkerOwner"]).and_then(|o| self.doc.via(o, "Markers")).and_then(|m| at(m, &["Markers"])) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in children(list, "Marker") {
            let Some(marker) = self.doc.via(entry, "Second") else { continue };
            let Some(json) = child_text(marker, "DVAMarker").and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok()) else { continue };
            let dva = json.get("DVAMarker").unwrap_or(&json);
            let ticks = |key: &str| dva.get(key).and_then(|t| t.get("ticks")).and_then(serde_json::Value::as_i64);
            let text = |key: &str| dva.get(key).and_then(serde_json::Value::as_str).unwrap_or("").to_string();
            let Some(start) = ticks("mStartTime") else { continue };
            out.push(Marker {
                url: String::new(),
                author: String::new(),
                custom_color: None,
                id: MarkerId(self.b.alloc()),
                start: Tick(start.max(0)),
                duration: Tick(ticks("mDuration").unwrap_or(0).max(0)),
                name: text("mName"),
                comment: text("mComment"),
                kind: MarkerKind::Comment,
                color: Label::Green,
            });
        }
        out.sort_by_key(|m| m.start);
        out
    }

    /// What could not be read, said once each.
    fn summary(&mut self) {
        let say = |report: &mut Report, n: usize, what: &str| {
            if n > 0 {
                report.warn(what.replace("{n}", &n.to_string()));
            }
        };
        say(
            self.report,
            self.rolls,
            "{n} of those are rolling credits: they came in as a Roll title (Title type in the designer) with Premiere's start, end, pre-roll, post-roll and ease settings",
        );
        say(
            self.report,
            self.titles_read,
            "{n} Premiere title(s) came in as editable text and shapes (text, font, size, alignment, position, fill, outlines, shadow and rectangles); a four-corner fill came in as a top to bottom ramp, and bevels and textures were not read",
        );
        say(self.report, self.title_shapes_skipped, "{n} shape(s) in Premiere titles (ellipses, polygons, paths) were not read");
        say(
            self.report,
            self.titles,
            "{n} Premiere title(s) cannot be read from a project file; they came in as empty transparent clips named after the title",
        );
        say(self.report, self.comps, "{n} After Effects Dynamic Link composition(s) came in as offline media: link them to a render of the composition");
        say(self.report, self.mattes, "{n} colour matte(s) came in black: Premiere keeps a matte's colour where it cannot be read");
        say(self.report, self.masks_unread, "{n} mask(s) could not be read (an unfamiliar path format) and were left off");
        say(self.report, self.fast_blurs, "{n} Fast Blur effect(s) came in as Gaussian Blur (the same controls; the blur is a little smoother)");
        say(self.report, self.blends_unknown, "{n} clip(s) use a blend mode whose number in Premiere's list is not known here; they came in as Normal");
        say(
            self.report,
            self.speed_ramps,
            "{n} clip(s) use variable speed (time remapping): it came in as speed keys on Time Remapping, ramping linearly between them",
        );
        say(
            self.report,
            self.variable_speed,
            "{n} clip(s) use variable speed (time remapping) with a freeze or a reverse in it, which is not supported; their average speed was used",
        );
    }
}

/// The label of Premiere's `BE.Prefs.LabelColors.N` (N is the index in the default list).
fn label_of(name: &str) -> Option<Label> {
    let n = name.strip_prefix("BE.Prefs.LabelColors.")?.parse::<usize>().ok()?;
    Label::ALL.get(n).copied()
}

/// The roll of a rolling title: the designer's own Roll title type (the layers keep their layout, the clip rolls them up).
fn roll_meta(title: &prproj_title::Title, rate: FrameRate) -> GraphicMeta {
    let frames = |n: f64| rate.tick_of(n.max(0.0).round() as i64);
    GraphicMeta {
        roll: Roll {
            mode: RollMode::Roll,
            start_off_screen: title.start_off_screen,
            end_off_screen: title.end_off_screen,
            preroll: frames(title.pre_roll),
            postroll: frames(title.post_roll),
            ease_in: frames(title.ease_in),
            ease_out: frames(title.ease_out),
        },
        ..Default::default()
    }
}

/// The text layers of a title, positioned for a frame of `frame`'s size (the layout's pixels scaled to it).
fn title_layers(title: &prproj_title::Title, frame: Frame) -> Vec<filmcraft_project::EffectInstance> {
    let (sx, sy) = (f64::from(frame.w) / title.width, f64::from(frame.h) / title.height);
    let set = |e: &mut filmcraft_project::EffectInstance, id: &str, v: ParamValue| {
        e.params.insert(id.to_string(), Param::new(v));
    };
    // the face of a layer: a solid colour, or a top to bottom ramp
    let paint = |e: &mut filmcraft_project::EffectInstance, fill: [f32; 4], gradient: Option<([f32; 4], [f32; 4])>| {
        e.params.insert("fill_color".to_string(), Param::new(ParamValue::Color(fill)));
        if let Some((top, bottom)) = gradient {
            e.params.insert("fill_kind".to_string(), Param::new(ParamValue::Choice(1)));
            e.params.insert("gradient_start".to_string(), Param::new(ParamValue::Color(top)));
            e.params.insert("gradient_end".to_string(), Param::new(ParamValue::Color(bottom)));
            // (0 runs left to right, 90 top to bottom)
            e.params.insert("gradient_angle".to_string(), Param::new(ParamValue::Float(90.0)));
        }
    };
    let shapes = title.shapes.iter().map(|sh| {
        let (size, centre) = (Vec2::new(sh.w * sx, sh.h * sy), Vec2::new((sh.x + sh.w / 2.0) * sx, (sh.y + sh.h / 2.0) * sy));
        let mut e = filmcraft_project::graphic::new_shape_layer(0, centre, size, Vec::new());
        paint(&mut e, sh.fill, sh.gradient);
        e
    });
    shapes
        .chain(title.blocks.iter().map(|b| {
            let mut e = filmcraft_project::graphic::new_text_layer(&b.text, Vec2::new(b.x * sx, b.baseline * sy), b.size * sy);
            if !b.font.is_empty() {
                set(&mut e, "font", ParamValue::Text(b.font.clone()));
            }
            if !b.style.is_empty() {
                set(&mut e, "font_style", ParamValue::Text(b.style.clone()));
            }
            set(&mut e, "align", ParamValue::Choice(b.align));
            // lines at a pitch: our leading is added to the font's own line height (taken as 1.2 times its size)
            if let Some(pitch) = b.pitch {
                set(&mut e, "leading", ParamValue::Float((pitch - 1.2 * b.size) * sy));
            }
            if b.small_caps {
                set(&mut e, "caps", ParamValue::Choice(2));
            }
            paint(&mut e, b.fill, b.gradient);
            for (i, s) in b.strokes.iter().enumerate() {
                let (on, colour, width, kind) = if i == 0 {
                    ("stroke", "stroke_color", "stroke_width", "stroke_type")
                } else {
                    ("stroke2", "stroke2_color", "stroke2_width", "stroke2_type")
                };
                set(&mut e, on, ParamValue::Bool(true));
                set(&mut e, colour, ParamValue::Color(s.colour));
                set(&mut e, width, ParamValue::Float(s.width * sy));
                // Outer 0, Center 1, Inner 2
                set(&mut e, kind, ParamValue::Choice(if s.inner { 2 } else { 0 }));
            }
            if let Some(sh) = &b.shadow {
                set(&mut e, "shadow", ParamValue::Bool(true));
                set(&mut e, "shadow_color", ParamValue::Color([sh.colour[0], sh.colour[1], sh.colour[2], 1.0]));
                set(&mut e, "shadow_opacity", ParamValue::Float(f64::from(sh.colour[3]) * 100.0));
                // Premiere measures the angle counter-clockwise from the right (315 is down and to the right), ours clockwise from the left
                set(&mut e, "shadow_angle", ParamValue::Float((sh.angle + 180.0).rem_euclid(360.0)));
                set(&mut e, "shadow_distance", ParamValue::Float(sh.distance * sx));
                set(&mut e, "shadow_blur", ParamValue::Float(sh.softness * sx));
            }
            e
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A title's keys are in its media's time (an hour in): they come in as clip time, and a parameter with keys and no
    /// `IsTimeVarying` flag keeps them.
    #[test]
    fn measured_phone_rates_become_rates_a_sequence_can_hold() {
        // ticks per frame Premiere wrote for variable-rate phone clips
        for (ticks, want) in [
            (2_118_899_866, FrameRate::new(120_000, 1001)),
            (2_118_918_918, FrameRate::new(120_000, 1001)),
            (8_467_191_533, FrameRate::new(30, 1)),
            (8_475_650_266, FrameRate::new(30_000, 1001)),
            (4_237_799_731, FrameRate::new(60_000, 1001)),
        ] {
            assert_eq!(rate_of(ticks), Some(want), "{ticks}");
        }
        // an off rate with no standard one near it stays close
        let r = rate_of(1_058_916_499).unwrap();
        assert!((r.as_f64() - 239.883).abs() < 0.001 && r.num <= i64::from(u32::MAX), "{r:?}");
        // exact rates are kept exactly
        assert_eq!(rate_of(8_475_667_200), Some(FrameRate::new(30_000, 1001)));
        assert_eq!(rate_of(8_475_624_864), Some(FrameRate::new(2_000_000, 66_733)));
        assert_eq!(rate_of(0), None);
        assert_eq!(rate_of(-5), None);
    }

    #[test]
    fn a_titles_keyframes_are_clip_time() {
        let hour = 3600 * TICKS_PER_SECOND;
        let keys = format!("{},92.,0,0,0,0,0,0;{},100.,0,0,0,0,0,0;", hour - 914_400, hour + 5 * TICKS_PER_SECOND);
        let par = |base| Par { name: "Scale", id: 1, first: "-91445760000000000,100.,0,0,0,0,0,0", keys: &keys, base, blob_hash: "", blob: "" };
        let p = float_param(&par(hour), |v| v).expect("scale");
        let times: Vec<i64> = p.keyframes.iter().map(|k| k.time.0).collect();
        assert_eq!(times, vec![0, 5 * TICKS_PER_SECOND], "the first key (just before the clip) clamps to its start");
        assert_eq!(p.value, ParamValue::Float(92.0));
        // a clip that is not a title keeps its times as they are
        let q = float_param(&par(0), |v| v).expect("scale");
        assert_eq!(q.keyframes.len(), 2);
        assert_eq!(q.keyframes.first().map(|k| k.time.0), Some(hour - 914_400));
    }
}

#[cfg(test)]
mod level_tests {
    #[test]
    fn premiere_volume_levels_are_read_on_its_scale() {
        let db = super::premiere_level_db;
        assert_eq!(db(0.177_827_939_3), 0.0);
        assert_eq!(db(0.017_782_794_3), -20.0);
        assert_eq!(db(1.0), 15.0);
        assert!(db(0.0) <= -287.0, "silence");
    }
}
