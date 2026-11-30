use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The source channels whose waveforms a clip on a track of format `track_ch` shows, one lane
/// each: what the mixer plays (Modify ▸ Audio Channels picks, else the file's channels).
/// The lane that stands for all the clip's channels together (the clip is too small for one each).
const COMBINED_LANE: usize = usize::MAX - 1;

pub(super) fn waveform_lanes(it: &TrackItem, track_ch: filmcraft_project::AudioChannels, available: usize) -> Vec<usize> {
    use filmcraft_project::AudioChannels as A;
    let available = available.max(1);
    match track_ch {
        A::Surround51 => filmcraft_render::audio::source_51(it, available),
        A::Adaptive => {
            if it.source_channels.is_empty() {
                (0..available.min(32)).collect()
            } else {
                it.source_channels.iter().map(|&c| if c == filmcraft_project::SILENT_CHANNEL { usize::MAX } else { (c as usize).min(available - 1) }).collect()
            }
        }
        A::Mono | A::Stereo => {
            let (l, r) = filmcraft_render::audio::source_pair(it, available);
            if track_ch == A::Mono || l == r { vec![l] } else { vec![l, r] }
        }
    }
}

pub(super) fn draw_waveform(app: &mut FilmcraftApp, p: &egui::Painter, body: Rect, it: &TrackItem, track_ch: filmcraft_project::AudioChannels, col: Color32) {
    let Some(chans) = request_channel_peaks(app, it.item, it.audio_stream) else { return };
    let Some(combined) = request_peaks(app, it.item, it.audio_stream) else { return };
    let pkey = (it.item, it.audio_stream);
    let spp = 256.0;
    let sr = 48_000.0;
    // the lanes: the name bar stays clear of them when the clip is tall enough
    let top = if body.height() >= 34.0 { body.min.y + 16.0 } else { body.min.y + body.height() * 0.58 };
    let region = Rect::from_min_max(pos2(body.min.x + 1.0, top), pos2(body.max.x - 1.0, body.max.y - 1.0));
    let mut lanes = waveform_lanes(it, track_ch, chans.len());
    let lane_h = |n: usize| (region.height() - (n.saturating_sub(1)) as f32) / n.max(1) as f32;
    if lane_h(lanes.len()) < 4.0 {
        // too small to tell the channels apart: one lane of all of them
        lanes = vec![COMBINED_LANE];
    }
    let n = lanes.len();
    let clip = p.clip_rect().intersect(region);
    if clip.width() <= 0.0 || region.height() <= 0.0 {
        return;
    }
    let key = Arc::as_ptr(&combined) as usize;
    let peak = match app.tl.peak_max.get(&pkey) {
        Some(&(k, v)) if k == key => v,
        _ => {
            let v = combined.iter().fold(0f32, |m, (a, b)| m.max(a.abs()).max(b.abs()));
            app.tl.peak_max.insert(pkey, (key, v));
            v
        }
    };
    let gain = waveform_display_gain(peak, it.gain_db);
    let dynamic = app.ui.extras.dynamic_waveforms;
    let dur_px = body.width().max(1.0);
    // amplitude (0..1, already gained) to a fraction of the half-lane height
    let level = |a: f32| -> f32 { if dynamic { ((20.0 * a.max(1e-5).log10() + 48.0) / 48.0).clamp(0.0, 1.0) } else { a.clamp(0.0, 1.0) } };
    let h = lane_h(n);
    let centred = h >= 12.0;
    let mut mesh = egui::Mesh::default();
    for (li, &ch) in lanes.iter().enumerate() {
        // a channel set to no source (usize::MAX) draws nothing
        let list: &[(f32, f32)] = if ch == COMBINED_LANE {
            combined.as_slice()
        } else if ch == usize::MAX {
            &[]
        } else {
            chans.get(ch).map(Vec::as_slice).unwrap_or(combined.as_slice())
        };
        let lane = Rect::from_min_size(pos2(region.min.x, region.min.y + li as f32 * (h + 1.0)), vec2(region.width(), h));
        let mid = lane.center().y;
        for x in (clip.min.x.floor() as i32)..(clip.max.x.ceil() as i32) {
            let f0 = (x as f32 - body.min.x) / dur_px;
            let f1 = (x as f32 + 1.0 - body.min.x) / dur_px;
            let t0 = it.start + Tick((it.duration.0 as f64 * f0 as f64) as i64);
            let t1 = it.start + Tick((it.duration.0 as f64 * f1 as f64) as i64);
            let s0 = (it.source_time_at(t0).seconds() * sr / spp) as usize;
            let s1 = ((it.source_time_at(t1).seconds() * sr / spp) as usize).max(s0 + 1);
            let (mut lo, mut hi) = (0f32, 0f32);
            for (a, b) in list.iter().skip(s0).take(s1 - s0) {
                lo = lo.min(*a);
                hi = hi.max(*b);
            }
            // as in Premiere, the waveform shows the clip's Volume
            let g = crate::panels::timeline_volume::gain_at(it, t0) * gain;
            if centred {
                let up = level(hi * g) * (h * 0.5);
                let down = level(-lo * g) * (h * 0.5);
                if up + down > 0.3 {
                    mesh.add_colored_rect(Rect::from_min_max(pos2(x as f32, mid - up.max(0.5)), pos2(x as f32 + 1.0, mid + down.max(0.5))), col);
                }
            } else {
                let m = level(hi.max(-lo) * g) * h;
                if m > 0.3 {
                    mesh.add_colored_rect(Rect::from_min_max(pos2(x as f32, lane.max.y - m), pos2(x as f32 + 1.0, lane.max.y)), col);
                }
            }
        }
        // channel number box, as on a Premiere clip
        if body.width() > 30.0 && h >= 9.0 && ch != COMBINED_LANE {
            let cb = Rect::from_min_size(pos2(body.min.x + 3.0, lane.max.y - 10.0), vec2(8.0, 9.0));
            p.rect_filled(cb, 1.0, Color32::from_black_alpha(160));
            p.text(cb.center(), Align2::CENTER_CENTER, (li + 1).to_string(), Tokens::ui(7.5), Color32::from_rgb(0xd9, 0xd9, 0xd9));
        }
        if n > 1 && li + 1 < n {
            p.line_segment([pos2(region.min.x, lane.max.y + 0.5), pos2(region.max.x, lane.max.y + 0.5)], Stroke::new(1.0, Color32::from_black_alpha(90)));
        }
    }
    p.add(mesh);
}

/// Display gain for a clip's waveform: clip gain, plus normalisation of the source to full scale
/// so quiet recordings stay readable, but by at most +12 dB, so a near-silent track (room tone at
/// −50 dBFS, a silent film's empty audio stream) does not look like a loud one.
pub(super) fn waveform_display_gain(source_peak: f32, clip_gain_db: f64) -> f32 {
    const MAX_BOOST: f32 = 3.981_072; // +12 dB
    let boost = (1.0 / source_peak.max(1e-9)).min(MAX_BOOST);
    filmcraft_render::audio::db_to_gain(clip_gain_db) * boost
}

/// A key that changes when the sound of sequence `item` does: its audio segments (clips,
/// transitions, mixer state; see `filmcraft_render::preview::audio_segments`) and its length.
fn sequence_audio_key(project: &filmcraft_project::Project, item: ItemId) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for seg in filmcraft_render::preview::audio_segments(project, item) {
        (seg.first_sample, seg.samples, seg.hash).hash(&mut h);
    }
    project.sequence(item).map(|q| (q.duration().0, q.settings.sample_rate)).hash(&mut h);
    h.finish()
}

/// Waveform peaks of a nested sequence's mix, in the same form as a media item's (min, max per
/// 256 samples at 48 kHz). They are mixed in the background, and again whenever the sequence's
/// sound changes; until the new ones are ready the old ones stay on show.
fn request_sequence_peaks(app: &mut FilmcraftApp, item: ItemId) -> Option<Arc<Vec<(f32, f32)>>> {
    let revision = app.session.revision;
    let key = match app.tl.seq_keys_seen.get(&item) {
        Some(&(rev, key)) if rev == revision => key,
        _ => {
            let key = sequence_audio_key(&app.session.project, item);
            app.tl.seq_keys_seen.insert(item, (revision, key));
            key
        }
    };
    let pkey = (item, 0);
    let have = app.tl.peaks.lock().unwrap_or_else(|e| e.into_inner()).get(&pkey).cloned();
    let current = app.tl.seq_peak_keys.lock().unwrap_or_else(|e| e.into_inner()).get(&item) == Some(&key);
    if current && have.is_some() {
        return have;
    }
    {
        let mut pend = app.tl.peaks_pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.contains(&pkey) {
            return have;
        }
        pend.push(pkey);
    }
    let (peaks, peaks_ch, keys, pending) = (app.tl.peaks.clone(), app.tl.peaks_ch.clone(), app.tl.seq_peak_keys.clone(), app.tl.peaks_pending.clone());
    let project = app.session.project.clone();
    let provider = app.session.media.provider(project.clone(), app.session.services.clone());
    let cache = app.session.peak_cache();
    let work = Work::start(app, (project.sequence(item).map_or(0.0, |q| q.duration().seconds()).max(0.0) * 1000.0) as u64);
    let run = move || {
        // a panic in the mix must not take the app down with it, nor leave the item pending for good
        let mixed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (samples, bucket) = project.sequence(item).map_or((0, 1), |q| {
                let sr = q.settings.sample_rate.max(1);
                (q.duration().to_units_floor(sr as i64).max(0) as usize, ((256u64 * sr as u64) / 48_000).max(1) as usize)
            });
            let ckey = filmcraft_engine::peak_cache::sequence_key(&project, item, key, samples);
            let lanes = cache.get_or_compute(Some(&ckey), samples.div_ceil(bucket), || {
                let _slot = PeakSlot::take();
                let sr = project.sequence(item).map_or(48_000, |q| q.settings.sample_rate.max(1)) as u64;
                sequence_peaks(&project, item, &provider, &mut |samples| work.at(samples as u64 * 1000 / sr)).unwrap_or_default()
            });
            (!lanes.is_empty()).then_some(lanes)
        }));
        drop(work);
        if let Ok(Some(per_channel)) = mixed {
            // the lanes first, then the combined peaks the key vouches for
            let combined = combine_channels(&per_channel);
            peaks_ch.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(per_channel));
            peaks.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(combined));
            keys.lock().unwrap_or_else(|e| e.into_inner()).insert(item, key);
        }
        pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
    };
    #[cfg(not(target_arch = "wasm32"))]
    super::spawn_worker("filmcraft-peaks", run);
    #[cfg(target_arch = "wasm32")]
    run();
    have
}

/// The mix of sequence `item` as min/max peaks, one list per channel of the mix (a stereo sequence has a left and a right,
/// as a stereo file does), one peak per 256 samples at 48 kHz whatever the sequence's own rate.
pub(super) fn sequence_peaks(
    project: &filmcraft_project::Project,
    item: ItemId,
    provider: &dyn filmcraft_render::SourceProvider,
    seen: &mut dyn FnMut(usize),
) -> Option<Vec<Vec<(f32, f32)>>> {
    let seq = project.sequence(item)?;
    let sr = seq.settings.sample_rate.max(1);
    let total = seq.duration().to_units_floor(sr as i64).max(0) as usize;
    let bucket = ((256u64 * sr as u64) / 48_000).max(1) as usize;
    let chunk = (bucket * 750).max(1);
    let mut lanes: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut s = 0usize;
    while s < total {
        let n = chunk.min(total - s);
        let buf = filmcraft_render::audio::mix_sequence(project, seq, s as i64, n, provider);
        if lanes.is_empty() {
            lanes = (0..buf.channels.len().clamp(1, 32)).map(|_| Vec::with_capacity(total / bucket + 1)).collect();
        }
        for (ci, lane) in lanes.iter_mut().enumerate() {
            let ch = buf.channels.get(ci).map(Vec::as_slice).unwrap_or(&[]);
            for c in ch.chunks(bucket) {
                let (lo, hi) = c.iter().fold((0f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
                lane.push((lo, hi));
            }
        }
        s += n;
        seen(s);
    }
    // a sequence with nothing to mix still has one (silent) lane, so the clip has something to draw
    if lanes.is_empty() {
        lanes.push(Vec::new());
    }
    Some(lanes)
}

/// What the status bar calls the job of making waveforms (see [`Work`]).
pub(crate) const WAVEFORM_JOB: &str = "Building waveform cache";

/// The one status-bar job all the waveforms being made count towards (its progress is milliseconds of audio read); a new one
/// is started when the last has finished.
fn waveform_progress(app: &mut FilmcraftApp) -> Arc<filmcraft_export::Progress> {
    use std::sync::atomic::Ordering;
    let running = |j: &filmcraft_engine::Job| j.label == WAVEFORM_JOB && !j.progress.finished.load(Ordering::Relaxed);
    if let Some(j) = app.session.jobs.iter().rev().find(|j| running(j)) {
        return j.progress.clone();
    }
    // the finished ones of earlier opens are not kept
    app.session.jobs.retain(|j| j.label != WAVEFORM_JOB);
    let id = app.session.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let job = filmcraft_engine::Job { id, label: WAVEFORM_JOB.into(), progress: Default::default(), result: Default::default() };
    let progress = job.progress.clone();
    app.session.jobs.push(job);
    progress
}

/// Every frame: the waveform job is over once no waveform is waiting to be made.
pub(crate) fn settle_waveform_job(app: &FilmcraftApp) {
    if app.tl.import_peaks.busy() || !app.tl.peaks_pending.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    for j in app.session.jobs.iter().filter(|j| j.label == WAVEFORM_JOB) {
        let total = j.progress.total.load(Ordering::Relaxed);
        j.progress.done.fetch_max(total, Ordering::Relaxed);
        j.progress.finished.store(true, Ordering::Relaxed);
        // (the job list and the performance statistics call a job over when it has a result)
        let mut result = j.result.lock().unwrap_or_else(|e| e.into_inner());
        if result.is_none() {
            let report = filmcraft_export::Report { path: String::new(), frames: 0, seconds: 0.0, bytes: 0, render_fps: 0.0, extra_files: Vec::new() };
            *result = Some(Ok(report));
        }
    }
}

/// How many threads make the waveforms of new media. Fewer than the decoding turns there are (see [`peak_slots`]) where
/// there are more than two, so a clip drawn in the meantime does not wait behind a whole import.
const IMPORT_MAKERS: usize = 2;

/// An audio stream of a media file in the project, whose waveform may still have to be made.
struct NewMedia {
    key: PeakKey,
    path: String,
    /// The length the project knows the media by.
    duration: Tick,
}

/// The waveform cache of media is made as soon as the media is in the project (import, or a project being opened), so it
/// is there before a clip is ever placed (see [`cache_project_media`]). The files are only made: the peaks are read into
/// memory when something draws them.
#[derive(Default)]
pub(crate) struct ImportPeaks {
    /// The document and the revision last looked through.
    looked: Option<(u64, u64)>,
    /// The file each audio stream of this document was last looked at with: a relinked one is looked at again.
    seen: HashMap<PeakKey, String>,
    /// Lists still being compared with the cache.
    checking: Arc<AtomicUsize>,
    /// Not in the cache, and not yet counted into the status-bar job.
    missing: Arc<Mutex<Vec<NewMedia>>>,
    /// Waiting to be made.
    queue: Arc<Mutex<VecDeque<(NewMedia, Work)>>>,
    /// Threads making them.
    makers: Arc<AtomicUsize>,
}

impl ImportPeaks {
    /// Whether any waveform of new media is still to be found or made.
    fn busy(&self) -> bool {
        // (a check leaves what it found before it counts itself done, so the order of these matters)
        self.checking.load(Ordering::SeqCst) > 0
            || self.makers.load(Ordering::SeqCst) > 0
            || !self.missing.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
            || !self.queue.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// Forget everything (another document). What is being made now is finished; the rest is dropped.
    pub(super) fn restart(&mut self) {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).clear();
        *self = Self::default();
    }

    /// The audio streams of the project's media files that have not been looked at yet.
    fn new_media(&mut self, project: &filmcraft_project::Project) -> Vec<NewMedia> {
        let mut found = Vec::new();
        for (&item, entry) in &project.items {
            let Some(media) = entry.as_media() else { continue };
            let filmcraft_project::MediaRef::File { path } = &media.media else { continue };
            if media.offline {
                continue;
            }
            for stream in 0..media.info.audio_streams.len() {
                let key = (item, stream);
                if self.seen.get(&key) != Some(path) {
                    self.seen.insert(key, path.clone());
                    found.push(NewMedia { key, path: path.clone(), duration: media.info.duration });
                }
            }
        }
        found
    }
}

/// One of a counted set of threads; counted out when dropped, also when the thread could not be started.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Counted(count.clone())
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Peaks buckets a whole waveform of `duration` has (one per 256 samples at 48 kHz).
fn buckets(duration: Tick) -> usize {
    (duration.to_units_floor(48_000).max(0) as usize).div_ceil(256)
}

/// Every frame: media that has come into the project is compared with the waveform cache, and what is not there is made in
/// the background, counted in the status bar's waveform job.
pub(crate) fn cache_project_media(app: &mut FilmcraftApp, ctx: &egui::Context) {
    // (the web build has no files to keep them in, and no threads)
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let cache = app.session.peak_cache();
    if !cache.keeps() {
        return;
    }
    let now = (app.session.document_epoch, app.session.revision);
    if app.tl.import_peaks.looked != Some(now) {
        if app.tl.import_peaks.looked.is_some_and(|(document, _)| document != now.0) {
            app.tl.import_peaks.restart();
        }
        app.tl.import_peaks.looked = Some(now);
        let new = app.tl.import_peaks.new_media(&app.session.project);
        if !new.is_empty() {
            let counted = Counted::new(&app.tl.import_peaks.checking);
            let (missing, pool, cache, ctx) = (app.tl.import_peaks.missing.clone(), app.session.media.clone(), cache.clone(), ctx.clone());
            let check = move || {
                for m in new {
                    // a path the project may not open, or a file that is not there, has nothing to make
                    if pool.follow(&m.path).is_err() {
                        continue;
                    }
                    let Some(key) = filmcraft_engine::peak_cache::media_key(&m.path, m.key.1, m.duration.0) else { continue };
                    if buckets(m.duration) > 0 && !cache.has(&key, buckets(m.duration)) {
                        missing.lock().unwrap_or_else(|e| e.into_inner()).push(m);
                    }
                }
                drop(counted);
                ctx.request_repaint();
            };
            #[cfg(not(target_arch = "wasm32"))]
            super::spawn_worker("filmcraft-peaks-check", check);
            #[cfg(target_arch = "wasm32")]
            check();
        }
    }
    let missing: Vec<NewMedia> = std::mem::take(&mut *app.tl.import_peaks.missing.lock().unwrap_or_else(|e| e.into_inner()));
    for m in missing {
        let work = Work::start(app, (m.duration.seconds().max(0.0) * 1000.0) as u64);
        app.tl.import_peaks.queue.lock().unwrap_or_else(|e| e.into_inner()).push_back((m, work));
    }
    if app.tl.import_peaks.queue.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    for _ in app.tl.import_peaks.makers.load(Ordering::SeqCst)..IMPORT_MAKERS {
        let counted = Counted::new(&app.tl.import_peaks.makers);
        let queue = app.tl.import_peaks.queue.clone();
        let (peaks, pending) = (app.tl.peaks.clone(), app.tl.peaks_pending.clone());
        let (pool, services, cache, ctx) = (app.session.media.clone(), app.session.services.clone(), cache.clone(), ctx.clone());
        let make = move || {
            loop {
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some((m, work)) = next else { break };
                // a clip drawn in the meantime has asked for this one itself
                if peaks.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&m.key) {
                    continue;
                }
                {
                    let mut pend = pending.lock().unwrap_or_else(|e| e.into_inner());
                    if pend.contains(&m.key) {
                        continue;
                    }
                    pend.push(m.key);
                }
                // a panic in a decoder must not take the app down, nor leave the item pending for good
                let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // opened for this alone and closed after: the monitors' decoder is left where it is, and a large
                    // import does not stay in memory
                    let Ok(file) = pool.follow(&m.path) else { return };
                    let Ok(src) = pool.open_file(&file, &*services) else { return };
                    let duration = src.info().duration;
                    let Some(key) = filmcraft_engine::peak_cache::media_key(&m.path, m.key.1, duration.0) else { return };
                    cache.get_or_compute(Some(&key), buckets(duration), || {
                        let _slot = PeakSlot::take();
                        source_peaks_with(&*src, m.key.1, duration, &mut |samples| work.at(samples as u64 * 1000 / 48_000))
                    });
                }));
                if made.is_err() {
                    log::warn!("waveform of {} could not be made", m.path);
                }
                pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != m.key);
                drop(work);
                ctx.request_repaint();
            }
            drop(counted);
            ctx.request_repaint();
        };
        #[cfg(not(target_arch = "wasm32"))]
        super::spawn_worker("filmcraft-peaks-import", make);
        #[cfg(target_arch = "wasm32")]
        make();
    }
}

/// One waveform's share of the waveform job, in milliseconds of audio. It counts as all done when it is dropped, whether the
/// peaks were read from disk, made, or lost to a failure.
struct Work {
    progress: Arc<filmcraft_export::Progress>,
    ms: u64,
    seen: std::sync::atomic::AtomicU64,
}

impl Work {
    fn start(app: &mut FilmcraftApp, ms: u64) -> Self {
        let progress = waveform_progress(app);
        progress.total.fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
        Work { progress, ms, seen: Default::default() }
    }
    /// `ms` of its audio have been read.
    fn at(&self, ms: u64) {
        use std::sync::atomic::Ordering;
        let ms = ms.min(self.ms);
        let before = self.seen.fetch_max(ms, Ordering::Relaxed);
        if ms > before {
            self.progress.done.fetch_add(ms - before, Ordering::Relaxed);
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.at(self.ms);
    }
}

/// How many waveforms are decoded at once. Each one reads a whole recording, and the first open of a project with hours of
/// footage would otherwise start all of them together, against playback and the interface.
fn peak_slots() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).clamp(2, 4))
}

/// A turn at decoding (see [`peak_slots`]); given back when dropped.
struct PeakSlot;

static PEAK_BUSY: (std::sync::Mutex<usize>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

impl PeakSlot {
    fn take() -> Self {
        let mut busy = PEAK_BUSY.0.lock().unwrap_or_else(|e| e.into_inner());
        while *busy >= peak_slots() {
            busy = PEAK_BUSY.1.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy += 1;
        PeakSlot
    }
}

impl Drop for PeakSlot {
    fn drop(&mut self) {
        let mut busy = PEAK_BUSY.0.lock().unwrap_or_else(|e| e.into_inner());
        *busy = busy.saturating_sub(1);
        PEAK_BUSY.1.notify_one();
    }
}

/// Min/max peaks (one per 256 samples at 48 kHz) of every channel of audio stream `stream` of
/// `src`, `dur` long: one list per source channel.
#[cfg(test)]
pub(super) fn source_peaks(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick) -> Vec<Vec<(f32, f32)>> {
    source_peaks_with(src, stream, dur, &mut |_| {})
}

/// [`source_peaks`], telling `seen` how many samples (at 48 kHz) it has read after each stretch.
fn source_peaks_with(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick, seen: &mut dyn FnMut(usize)) -> Vec<Vec<(f32, f32)>> {
    let sr = 48_000u32;
    let total = dur.to_units_floor(sr as i64).max(0) as usize;
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let chunk = 48_000 * 4;
    let mut s = 0usize;
    while s < total {
        let n = chunk.min(total - s);
        match src.audio_stream(stream, s as i64, n, sr) {
            Ok(buf) => {
                let nch = buf.channels.len().clamp(1, 32);
                if out.is_empty() {
                    out = (0..nch).map(|_| Vec::with_capacity(total / 256 + 1)).collect();
                }
                for (ci, lane) in out.iter_mut().enumerate() {
                    let ch = buf.channels.get(ci).map(Vec::as_slice).unwrap_or(&[]);
                    for c in ch.chunks(256) {
                        let (lo, hi) = c.iter().fold((0f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
                        lane.push((lo, hi));
                    }
                }
            }
            Err(_) => break,
        }
        s += n;
        seen(s);
    }
    out
}

/// The loudest of all channels per bucket (what a single-lane display shows).
pub(super) fn combine_channels(ch: &[Vec<(f32, f32)>]) -> Vec<(f32, f32)> {
    let n = ch.iter().map(Vec::len).max().unwrap_or(0);
    (0..n).map(|i| ch.iter().filter_map(|c| c.get(i)).fold((0f32, 0f32), |(l, h), (a, b)| (l.min(*a), h.max(*b)))).collect()
}

/// The audio track format of `track` (stereo when it is not an audio track).
pub(super) fn track_channels(seq: &Sequence, track: TrackId) -> filmcraft_project::AudioChannels {
    seq.audio_tracks.iter().find(|t| t.id == track).map_or(filmcraft_project::AudioChannels::Stereo, |t| t.channels)
}

/// Per-channel waveform peaks of audio stream `stream` of `item` (see [`request_peaks`]); a nested
/// sequence has the lanes of its mix.
pub(crate) fn request_channel_peaks(app: &mut FilmcraftApp, item: ItemId, stream: usize) -> Option<Arc<Vec<Vec<(f32, f32)>>>> {
    let combined = request_peaks(app, item, stream)?;
    if app.session.project.sequence(item).is_some() {
        // a nest has the lanes of its mix: left and right for a stereo sequence
        let found = app.tl.peaks_ch.lock().unwrap_or_else(|e| e.into_inner()).get(&(item, 0)).cloned();
        return found.or_else(|| Some(Arc::new(vec![(*combined).clone()])));
    }
    let found = app.tl.peaks_ch.lock().unwrap_or_else(|e| e.into_inner()).get(&(item, stream)).cloned();
    found.or_else(|| Some(Arc::new(vec![(*combined).clone()])))
}

/// Waveform peaks of audio stream `stream` of `item` (a clip's `audio_stream`).
pub(crate) fn request_peaks(app: &mut FilmcraftApp, item: ItemId, stream: usize) -> Option<Arc<Vec<(f32, f32)>>> {
    if app.session.project.sequence(item).is_some() {
        return request_sequence_peaks(app, item);
    }
    let pkey = (item, stream);
    if let Some(p) = app.tl.peaks.lock().unwrap_or_else(|e| e.into_inner()).get(&pkey) {
        return Some(p.clone());
    }
    // No source: try again on a later frame instead of leaving the item pending forever.
    let src = app.session.source(item)?;
    {
        let mut pend = app.tl.peaks_pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.contains(&pkey) {
            return None;
        }
        pend.push(pkey);
    }
    let peaks = app.tl.peaks.clone();
    let peaks_ch = app.tl.peaks_ch.clone();
    let pending = app.tl.peaks_pending.clone();
    let dur = src.info().duration;
    let cache = app.session.peak_cache();
    let work = Work::start(app, (dur.seconds().max(0.0) * 1000.0) as u64);
    let file = app.session.project.resolve_media(item).and_then(|(_, m, _)| match &m.media {
        filmcraft_project::MediaRef::File { path } => Some(path.clone()),
        _ => None,
    });
    let run = move || {
        // kept on disk: a long recording is decoded once, not on every open of the project
        let key = file.and_then(|f| filmcraft_engine::peak_cache::media_key(&f, stream, dur.0));
        let wanted = (dur.to_units_floor(48_000).max(0) as usize).div_ceil(256);
        let per_channel = cache.get_or_compute(key.as_ref(), wanted, || {
            let _slot = PeakSlot::take();
            source_peaks_with(&*src, stream, dur, &mut |samples| work.at(samples as u64 * 1000 / 48_000))
        });
        drop(work);
        let out = combine_channels(&per_channel);
        peaks_ch.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(per_channel));
        peaks.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(out));
        pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
    };
    #[cfg(not(target_arch = "wasm32"))]
    super::spawn_worker("filmcraft-peaks", run);
    #[cfg(target_arch = "wasm32")]
    run();
    None
}
