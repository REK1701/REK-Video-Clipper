use super::*;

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
    let run = move || {
        // a panic in the mix must not take the app down with it, nor leave the item pending for good
        let mixed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sequence_peaks(&project, item, &provider)));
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
    }
    // a sequence with nothing to mix still has one (silent) lane, so the clip has something to draw
    if lanes.is_empty() {
        lanes.push(Vec::new());
    }
    Some(lanes)
}

/// Min/max peaks (one per 256 samples at 48 kHz) of every channel of audio stream `stream` of
/// `src`, `dur` long: one list per source channel.
pub(super) fn source_peaks(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick) -> Vec<Vec<(f32, f32)>> {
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
    let run = move || {
        let per_channel = source_peaks(&*src, stream, dur);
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
