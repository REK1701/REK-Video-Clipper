//! The waveform cache: the min/max peaks drawn on audio clips, kept on disk (as Premiere's `.pek` files are) so a long
//! recording or a nest is decoded once, not on every open of the project.
//!
//! Each entry is a small file tied to what it was made from: the media file's path, size and modified time, the audio stream
//! and the length (for a nested sequence: the sound of the sequence and the stamp of every file it uses). A file that changed,
//! or a file this program did not write, is simply not used and the peaks are made again. Where the files go is Preferences ▸
//! Media Cache: its Location (by default `<data dir>/Media Cache`), or, with "next to original media files", beside the media
//! (falling back to the cache folder when that folder cannot be written).

use std::path::{Path, PathBuf};

use filmcraft_project::{ItemId, MediaRef, Project};

/// Peaks of every channel of a clip: one list of (min, max) per channel.
pub type Lanes = Vec<Vec<(f32, f32)>>;

/// Changes whenever the layout of the files or the meaning of the peaks does.
const VERSION: u64 = 1;
const MAGIC: &[u8; 8] = b"REKPEK01";
const HEADER: usize = 8 + 8 + 4 + 4;
/// Sub-folder of the media cache the peak files live in.
pub const PEAKS_FOLDER: &str = "Peaks";
/// Extension of a peak file.
pub const EXTENSION: &str = "pek";
/// More lanes or buckets than this are not a waveform we made.
const MAX_LANES: usize = 32;
const MAX_BUCKETS: usize = 100_000_000;
/// Deepest nest `sequence_key` follows.
const MAX_NEST_DEPTH: usize = 8;

/// FNV-1a, 64 bit: stable between versions of the program and of Rust, which `DefaultHasher` does not promise.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        for x in b {
            self.0 = (self.0 ^ u64::from(*x)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }
    fn num(&mut self, n: u64) -> &mut Self {
        self.bytes(&n.to_le_bytes())
    }
}

/// What a cached entry was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheKey {
    id: u64,
    /// The peak file beside the media file, for media with a file.
    sibling: Option<PathBuf>,
}

impl CacheKey {
    /// The hash that names the entry (and is checked inside it).
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// Size and modified time of `path` (None when it cannot be read: a drive that is not connected, a moved file).
fn stamp(path: &str) -> Option<(u64, u64)> {
    let md = std::fs::metadata(path).ok()?;
    let ns = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
    Some((md.len(), ns))
}

/// Key of the peaks of audio stream `stream` of the media file `path`, `duration_ticks` long. None when the file cannot be read.
pub fn media_key(path: &str, stream: usize, duration_ticks: i64) -> Option<CacheKey> {
    let (size, modified) = stamp(path)?;
    let mut h = Fnv::new();
    h.num(VERSION).bytes(b"media").bytes(path.to_lowercase().as_bytes()).num(size).num(modified).num(stream as u64).num(duration_ticks as u64);
    let p = Path::new(path);
    let sibling = p.file_name().map(|n| {
        let mut name = n.to_os_string();
        name.push(format!(".s{stream}.{EXTENSION}"));
        p.with_file_name(name)
    });
    Some(CacheKey { id: h.0, sibling })
}

/// Every media file the sound of sequence `item` is made of, nests followed.
fn files_of(project: &Project, item: ItemId, depth: usize, seen: &mut Vec<ItemId>, out: &mut Vec<String>) {
    if depth > MAX_NEST_DEPTH || seen.contains(&item) {
        return;
    }
    seen.push(item);
    let Some(seq) = project.sequence(item) else { return };
    for track in seq.video_tracks.iter().chain(seq.audio_tracks.iter()).flat_map(|t| t.items.iter()) {
        if project.sequence(track.item).is_some() {
            files_of(project, track.item, depth + 1, seen, out);
        } else if let Some((_, m, _)) = project.resolve_media(track.item)
            && let MediaRef::File { path } = &m.media
        {
            out.push(path.clone());
        }
    }
}

/// Key of the peaks of nested sequence `item`, given `audio_key`, the hash of its audio (clips, mixer, effects). The files it
/// plays are part of the key: the same clip arrangement over other footage is another sound.
pub fn sequence_key(project: &Project, item: ItemId, audio_key: u64, total_samples: usize) -> CacheKey {
    let mut files = Vec::new();
    files_of(project, item, 0, &mut Vec::new(), &mut files);
    files.sort();
    files.dedup();
    let mut h = Fnv::new();
    h.num(VERSION).bytes(b"sequence").num(audio_key).num(total_samples as u64);
    for f in &files {
        // a file that cannot be read stamps as nothing: the key still differs from the same file when it is there
        let (size, modified) = stamp(f).unwrap_or_default();
        h.bytes(f.to_lowercase().as_bytes()).num(size).num(modified);
    }
    CacheKey { id: h.0, sibling: None }
}

/// Where the peak files are kept; cheap to copy into a worker thread.
#[derive(Clone, Debug, Default)]
pub struct PeakCache {
    /// The media cache folder (None: no data directory, e.g. tests and the web).
    dir: Option<PathBuf>,
    /// Put the files of media beside the media when that folder can be written.
    next_to_media: bool,
}

impl PeakCache {
    pub fn new(media_cache_dir: Option<PathBuf>, next_to_media: bool) -> Self {
        if cfg!(target_arch = "wasm32") {
            return Self::default();
        }
        Self { dir: media_cache_dir, next_to_media }
    }

    fn in_cache(&self, key: &CacheKey) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(PEAKS_FOLDER).join(format!("{:016x}.{EXTENSION}", key.id)))
    }

    /// The places to look for `key`, the one the settings prefer first.
    fn places(&self, key: &CacheKey) -> Vec<PathBuf> {
        let beside = key.sibling.clone();
        let cache = self.in_cache(key);
        let (a, b) = if self.next_to_media { (beside, cache) } else { (cache, beside) };
        a.into_iter().chain(b).collect()
    }

    /// Whether anything can be kept at all (there is a cache folder, or files go beside the media).
    pub fn keeps(&self) -> bool {
        self.dir.is_some() || self.next_to_media
    }

    /// Whether `key` has a whole file here, at least `min_buckets` long, without reading the peaks.
    pub fn has(&self, key: &CacheKey, min_buckets: usize) -> bool {
        self.places(key).iter().any(|p| file_holds(p, key.id, min_buckets))
    }

    /// The peaks stored for `key`, if they are there, whole, and at least `min_buckets` long.
    pub fn load(&self, key: &CacheKey, min_buckets: usize) -> Option<Lanes> {
        self.places(key).iter().find_map(|p| read_file(p, key.id).filter(|l| l.first().is_some_and(|c| c.len() >= min_buckets)))
    }

    /// Keep `lanes` for `key`. A failure to write (a read-only folder, a full disk) only means they are made again next time.
    pub fn store(&self, key: &CacheKey, lanes: &Lanes) {
        let Some(bytes) = encode(key.id, lanes) else { return };
        let mut places = Vec::new();
        if self.next_to_media {
            places.extend(key.sibling.clone());
        }
        places.extend(self.in_cache(key));
        for p in places {
            if write_file(&p, &bytes).is_ok() {
                return;
            }
        }
    }

    /// The peaks for `key`: from disk when they are there, else `compute()`d (and kept, when they cover `min_buckets`, so a
    /// decode that stopped short is not remembered).
    pub fn get_or_compute(&self, key: Option<&CacheKey>, min_buckets: usize, compute: impl FnOnce() -> Lanes) -> Lanes {
        if let Some(k) = key
            && let Some(found) = self.load(k, min_buckets)
        {
            return found;
        }
        let lanes = compute();
        if let Some(k) = key
            && lanes.first().is_some_and(|c| !c.is_empty() && c.len() >= min_buckets)
        {
            self.store(k, &lanes);
        }
        lanes
    }
}

fn q(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn encode(id: u64, lanes: &Lanes) -> Option<Vec<u8>> {
    let n = lanes.first()?.len();
    if lanes.is_empty() || lanes.len() > MAX_LANES || n == 0 || n > MAX_BUCKETS || lanes.iter().any(|l| l.len() != n) {
        return None;
    }
    let mut out = Vec::with_capacity(HEADER + lanes.len() * n * 4);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&(lanes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for lane in lanes {
        for (lo, hi) in lane {
            out.extend_from_slice(&q(*lo).to_le_bytes());
            out.extend_from_slice(&q(*hi).to_le_bytes());
        }
    }
    Some(out)
}

/// The lanes and buckets a file's header declares, when it is a header of ours for entry `id`.
fn header(head: &[u8], id: u64) -> Option<(usize, usize)> {
    if head.get(..8)? != MAGIC || u64::from_le_bytes(head.get(8..16)?.try_into().ok()?) != id {
        return None;
    }
    let lanes = u32::from_le_bytes(head.get(16..20)?.try_into().ok()?) as usize;
    let n = u32::from_le_bytes(head.get(20..24)?.try_into().ok()?) as usize;
    (lanes > 0 && lanes <= MAX_LANES && n > 0 && n <= MAX_BUCKETS).then_some((lanes, n))
}

fn file_holds(path: &Path, id: u64, min_buckets: usize) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut head = [0u8; HEADER];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    let Some((lanes, n)) = header(&head, id) else { return false };
    n >= min_buckets && file.metadata().is_ok_and(|m| m.len() == (HEADER + lanes * n * 4) as u64)
}

fn decode(bytes: &[u8], id: u64) -> Option<Lanes> {
    let (lanes, n) = header(bytes.get(..HEADER)?, id)?;
    if bytes.len() != HEADER + lanes * n * 4 {
        return None;
    }
    let (words, _) = bytes.get(HEADER..)?.as_chunks::<4>();
    let mut body = words.iter();
    let mut out = Vec::with_capacity(lanes);
    for _ in 0..lanes {
        let mut lane = Vec::with_capacity(n);
        for c in body.by_ref().take(n) {
            let lo = i16::from_le_bytes([c[0], c[1]]);
            let hi = i16::from_le_bytes([c[2], c[3]]);
            lane.push((f32::from(lo) / 32767.0, f32::from(hi) / 32767.0));
        }
        out.push(lane);
    }
    Some(out)
}

fn read_file(path: &Path, id: u64) -> Option<Lanes> {
    // a file far larger than any waveform is not one of ours: do not read it
    let len = std::fs::metadata(path).ok()?.len();
    if len > (HEADER + MAX_LANES * MAX_BUCKETS * 4) as u64 {
        return None;
    }
    decode(&std::fs::read(path).ok()?, id)
}

/// Written whole under a temporary name and renamed, so a program that is closed mid-write leaves no half file to be read.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{EXTENSION}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

impl crate::Session {
    /// The waveform cache, as the Media Cache preferences place it.
    pub fn peak_cache(&self) -> PeakCache {
        PeakCache::new(self.media_cache_dir(), self.prefs.media_cache.save_next_to_media)
    }
}
