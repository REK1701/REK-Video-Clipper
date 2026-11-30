//! The waveform cache: peaks kept on disk so a long recording is decoded once, not on every open.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::Session;
use crate::peak_cache::{self, EXTENSION, Lanes, PEAKS_FOLDER, PeakCache};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rek-peak-cache-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A media file of no particular kind (only its path, size and time are looked at).
fn media_file(dir: &Path, name: &str, bytes: usize) -> String {
    let p = dir.join(name);
    std::fs::write(&p, vec![7u8; bytes]).unwrap();
    p.to_string_lossy().into_owned()
}

fn lanes(n: usize) -> Lanes {
    let wave = |phase: f32| (0..n).map(|i| (-(((i as f32 + phase) / 50.0).sin().abs()), ((i as f32 + phase) / 50.0).sin().abs())).collect::<Vec<_>>();
    vec![wave(0.0), wave(17.0)]
}

fn assert_close(a: &Lanes, b: &Lanes) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.len(), y.len());
        for (p, q) in x.iter().zip(y) {
            assert!((p.0 - q.0).abs() < 1e-4 && (p.1 - q.1).abs() < 1e-4, "{p:?} vs {q:?}");
        }
    }
}

/// What was made once is read back instead of made again, and says the same thing.
#[test]
fn peaks_are_kept_and_read_back_without_decoding_again() {
    let dir = scratch("roundtrip");
    let file = media_file(&dir, "sermon.mp4", 1000);
    let cache = PeakCache::new(Some(dir.join("cache")), false);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    let made = Cell::new(0);
    let want = lanes(400);
    let first = cache.get_or_compute(Some(&key), 400, || {
        made.set(made.get() + 1);
        want.clone()
    });
    assert_eq!(made.get(), 1);
    assert_close(&first, &want);
    let again = cache.get_or_compute(Some(&key), 400, || {
        made.set(made.get() + 1);
        Vec::new()
    });
    assert_eq!(made.get(), 1, "the second time comes from disk");
    assert_close(&again, &want);
    assert!(dir.join("cache").join(PEAKS_FOLDER).read_dir().unwrap().count() == 1, "one file, in the cache folder");
}

/// A changed file, another stream or another length is another entry; so is the same footage after it was edited in place.
#[test]
fn peaks_of_a_changed_file_are_not_used() {
    let dir = scratch("changed");
    let file = media_file(&dir, "a.wav", 1000);
    let cache = PeakCache::new(Some(dir.join("cache")), false);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    cache.store(&key, &lanes(100));
    assert!(cache.load(&key, 100).is_some());
    assert_ne!(peak_cache::media_key(&file, 1, 5000).unwrap().id(), key.id(), "another audio stream");
    assert_ne!(peak_cache::media_key(&file, 0, 5001).unwrap().id(), key.id(), "another length");
    // the file grows (a recording that was still going, a re-export over the same name)
    media_file(&dir, "a.wav", 2000);
    let now = peak_cache::media_key(&file, 0, 5000).unwrap();
    assert_ne!(now.id(), key.id());
    assert!(cache.load(&now, 100).is_none());
    // a file that is not there has no key at all
    assert!(peak_cache::media_key(&dir.join("gone.wav").to_string_lossy(), 0, 5000).is_none());
}

/// Peaks that stopped short (a decode that failed half way) are used for the picture but not remembered.
#[test]
fn peaks_that_are_short_or_empty_are_not_kept() {
    let dir = scratch("short");
    let file = media_file(&dir, "b.wav", 1000);
    let cache = PeakCache::new(Some(dir.join("cache")), false);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    let got = cache.get_or_compute(Some(&key), 400, || lanes(100));
    assert_eq!(got[0].len(), 100, "what there is is returned");
    assert!(cache.load(&key, 1).is_none(), "but not kept");
    cache.get_or_compute(Some(&key), 1, Vec::new);
    assert!(cache.load(&key, 1).is_none(), "nothing is not kept");
    // an entry shorter than the clip needs counts as missing
    cache.store(&key, &lanes(100));
    assert!(cache.load(&key, 101).is_none());
    assert!(cache.load(&key, 100).is_some());
}

/// Files that are cut short, damaged or somebody else's are not read as peaks, whatever they hold.
#[test]
fn damaged_cache_files_are_ignored_and_never_panic() {
    let dir = scratch("damaged");
    let file = media_file(&dir, "c.wav", 1000);
    let cache = PeakCache::new(Some(dir.join("cache")), false);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    cache.store(&key, &lanes(200));
    let stored = dir.join("cache").join(PEAKS_FOLDER).read_dir().unwrap().next().unwrap().unwrap().path();
    let good = std::fs::read(&stored).unwrap();
    for bad in [
        Vec::new(),
        good[..10].to_vec(),
        good[..good.len() - 3].to_vec(),
        [good.clone(), vec![0u8; 4]].concat(),
        {
            let mut v = good.clone();
            v[0] = b'X';
            v
        },
        {
            let mut v = good.clone();
            v[8] ^= 1;
            v
        },
        // absurd lane and bucket counts
        {
            let mut v = good.clone();
            v[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
            v
        },
        {
            let mut v = good.clone();
            v[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
            v
        },
        {
            let mut v = good.clone();
            v[16..24].copy_from_slice(&[0u8; 8]);
            v
        },
    ] {
        std::fs::write(&stored, &bad).unwrap();
        assert!(cache.load(&key, 1).is_none(), "{} bytes", bad.len());
    }
    // and the real thing is read again once it is back
    std::fs::write(&stored, &good).unwrap();
    assert!(cache.load(&key, 200).is_some());
}

/// "Save next to original media files": the file goes beside the media; the cache folder is used when that cannot be written.
#[test]
fn next_to_media_writes_beside_the_media_and_falls_back_to_the_cache_folder() {
    let dir = scratch("beside");
    let file = media_file(&dir, "d.mov", 1000);
    let key = peak_cache::media_key(&file, 2, 5000).unwrap();
    let beside = dir.join(format!("d.mov.s2.{EXTENSION}"));

    let cache = PeakCache::new(Some(dir.join("cache")), true);
    cache.store(&key, &lanes(50));
    assert!(beside.exists(), "beside the media");
    assert!(!dir.join("cache").exists(), "nothing in the cache folder");
    assert!(cache.load(&key, 50).is_some());
    // the setting off still finds what is beside the media, and writes to the cache folder
    let off = PeakCache::new(Some(dir.join("cache")), false);
    assert!(off.load(&key, 50).is_some());
    std::fs::remove_file(&beside).unwrap();
    off.store(&key, &lanes(50));
    assert!(!beside.exists() && dir.join("cache").join(PEAKS_FOLDER).exists());

    // beside the media cannot be written (a file is in the way): the cache folder is used
    let dir2 = scratch("beside-blocked");
    let file2 = media_file(&dir2, "e.mov", 1000);
    let key2 = peak_cache::media_key(&file2, 0, 5000).unwrap();
    std::fs::create_dir_all(dir2.join(format!("e.mov.s0.{EXTENSION}.tmp"))).unwrap();
    let cache2 = PeakCache::new(Some(dir2.join("cache")), true);
    cache2.store(&key2, &lanes(50));
    assert!(dir2.join("cache").join(PEAKS_FOLDER).exists(), "fell back to the cache folder");
    assert!(cache2.load(&key2, 50).is_some());
}

/// Without a data directory (tests, the web) and without the setting there is nowhere to keep anything, and nothing breaks.
#[test]
fn a_cache_with_nowhere_to_write_just_computes() {
    let dir = scratch("nowhere");
    let file = media_file(&dir, "f.wav", 1000);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    let cache = PeakCache::new(None, false);
    let made = Cell::new(0);
    for _ in 0..2 {
        cache.get_or_compute(Some(&key), 10, || {
            made.set(made.get() + 1);
            lanes(10)
        });
    }
    assert_eq!(made.get(), 2);
    // no key (the media has no file): computed every time as well
    cache.get_or_compute(None, 10, || {
        made.set(made.get() + 1);
        lanes(10)
    });
    assert_eq!(made.get(), 3);
}

/// The Media Cache preferences decide where it is kept: the default Media Cache folder, a chosen Location, next to the media.
#[test]
fn the_session_places_the_cache_by_the_media_cache_preferences() {
    let dir = scratch("session");
    let mut s = Session { prefs_path: Some(dir.join("data").join("preferences.json")), ..Session::default() };
    let file = media_file(&dir, "g.wav", 1000);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();

    s.peak_cache().store(&key, &lanes(30));
    let default = s.media_cache_dir().unwrap();
    assert_eq!(default, dir.join("data").join("Media Cache"));
    assert!(default.join(PEAKS_FOLDER).read_dir().unwrap().count() == 1, "the default Media Cache folder");

    let custom = dir.join("fast-disk");
    let mut p = s.prefs.clone();
    p.media_cache.location = custom.to_string_lossy().into_owned();
    s.set_prefs(p).unwrap();
    s.peak_cache().store(&key, &lanes(30));
    assert!(custom.join(crate::settings::CUSTOM_CACHE_FOLDER).join(PEAKS_FOLDER).read_dir().unwrap().count() == 1, "the chosen Location");

    let mut p = s.prefs.clone();
    p.media_cache.save_next_to_media = true;
    s.set_prefs(p).unwrap();
    let key2 = peak_cache::media_key(&file, 1, 5000).unwrap();
    s.peak_cache().store(&key2, &lanes(30));
    assert!(dir.join(format!("g.wav.s1.{EXTENSION}")).exists(), "next to the media");

    // "Delete…" in the Media Cache settings empties the cache, and the peaks are simply made again
    s.execute("mediaCache.clean", json!({"all": true})).unwrap();
    assert!(s.peak_cache().load(&key, 30).is_none());
}

/// A nest's peaks depend on the sound of the sequence and on the files it plays.
#[test]
fn a_nests_key_follows_its_sound_and_its_files() {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[1].clone();
    s.execute("timeline.select", json!({"clips": [clip.id.0]})).unwrap();
    let nest = crate::project::ItemId(s.execute("clip.nest", json!({"name": "Inner"})).unwrap()["sequence"].as_u64().unwrap());
    let a = peak_cache::sequence_key(&s.project, nest, 1, 48_000);
    assert_eq!(a, peak_cache::sequence_key(&s.project, nest, 1, 48_000), "the same sound, the same key");
    assert_ne!(a.id(), peak_cache::sequence_key(&s.project, nest, 2, 48_000).id(), "another mix");
    assert_ne!(a.id(), peak_cache::sequence_key(&s.project, nest, 1, 96_000).id(), "another length");
}

/// The check made when media is imported: it says a file is there only when a whole one, long enough, is.
#[test]
fn a_cache_file_is_found_only_when_it_is_whole_and_long_enough() {
    let dir = scratch("has");
    let file = media_file(&dir, "take.wav", 1000);
    let cache = PeakCache::new(Some(dir.join("cache")), false);
    let key = peak_cache::media_key(&file, 0, 5000).unwrap();
    assert!(cache.keeps() && !PeakCache::default().keeps());
    assert!(!cache.has(&key, 30), "nothing made yet");
    cache.store(&key, &lanes(30));
    assert!(cache.has(&key, 30));
    assert!(!cache.has(&key, 31), "shorter than the media");
    assert!(!cache.has(&peak_cache::media_key(&file, 1, 5000).unwrap(), 30), "another stream");
    let made = std::fs::read_dir(dir.join("cache").join(PEAKS_FOLDER)).unwrap().flatten().next().unwrap().path();
    let bytes = std::fs::read(&made).unwrap();
    std::fs::write(&made, &bytes[..bytes.len() - 2]).unwrap();
    assert!(!cache.has(&key, 30), "cut short");
    let _ = std::fs::remove_dir_all(&dir);
}
