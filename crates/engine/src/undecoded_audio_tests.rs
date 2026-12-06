//! An export that had to leave sound silent because it would not decode says so.

use filmcraft_isobmff::{Brand, Mp4Writer, SampleEntry, TrackConfig, WriteSample, WriterOptions};
use serde_json::json;

use crate::Session;
use crate::media_test_util::tmp_dir;

/// A stereo AAC file of `units` access units.
fn m4a(path: &std::path::Path, units: &[Vec<u8>]) {
    let mut mux = Mp4Writer::new(std::io::Cursor::new(Vec::new()), WriterOptions::new(Brand::Mp4)).unwrap();
    let track = mux.add_track(TrackConfig::new(SampleEntry::aac(vec![0x11, 0x90], 2, 48_000), 48_000)).unwrap();
    for u in units {
        mux.write_sample(track, WriteSample { data: u, duration: 1024, composition_offset: 0, is_sync: true }).unwrap();
    }
    std::fs::write(path, mux.finish().unwrap().into_inner()).unwrap();
}

/// Import `file`, make a sequence from it and export its sound; the result and the warnings logged.
fn export_sound(root: &std::path::Path, file: &std::path::Path) -> (serde_json::Value, Vec<String>) {
    let mut s = Session::default();
    let r = s.execute("file.import", json!({"paths": [file.to_string_lossy()]})).unwrap();
    s.execute("file.newSequenceFromClip", json!({"items": r["items"]})).unwrap();
    let out = root.join("out.wav");
    let r = s.execute("file.exportMedia", json!({"path": out.to_string_lossy(), "format": "wav", "wait": true})).unwrap();
    let events = s.execute("events.list", json!({"level": "warning"})).unwrap();
    let warnings = events["entries"].as_array().unwrap().iter().filter_map(|e| e["message"].as_str().map(String::from)).collect();
    (r, warnings)
}

#[test]
fn sound_that_will_not_decode_is_named_after_the_export() {
    let root = tmp_dir("undecoded-audio");
    let file = root.join("silent-gaps.m4a");
    // empty access units cannot decode
    m4a(&file, &vec![Vec::new(); 60]);
    let (r, warnings) = export_sound(&root, &file);
    assert_eq!(r["undecodedAudio"], json!(["silent-gaps.m4a"]), "{r}");
    assert!(warnings.iter().any(|w| w.contains("silent-gaps.m4a") && w.contains("could not be decoded")), "{warnings:?}");
}

#[test]
fn an_export_that_decoded_everything_says_nothing() {
    let root = tmp_dir("decoded-audio");
    let file = root.join("tone.m4a");
    let tone: Vec<f32> = (0..48_000).map(|i| 0.3 * (i as f32 * 0.13).sin()).collect();
    let mut encoder = filmcraft_aac::Encoder::new(filmcraft_aac::EncoderConfig::cbr(48_000, 2, 128_000)).unwrap();
    let mut units = encoder.encode(&[&tone, &tone]);
    units.extend(encoder.flush());
    m4a(&file, &units);
    let (r, warnings) = export_sound(&root, &file);
    assert_eq!(r["undecodedAudio"], json!([]), "{r}");
    assert!(warnings.is_empty(), "{warnings:?}");
}
