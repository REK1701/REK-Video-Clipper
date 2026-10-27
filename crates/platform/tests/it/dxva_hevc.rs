//! HEVC decoding on the GPU's own decoder (DXVA, no Windows HEVC decoder MFT needed) against our
//! software decoder: every picture of an HEVC Main stream with B-frames (made here by the hardware
//! HEVC encoder, so no ffmpeg is needed) must be identical (bit-exact planes, colour, pixel aspect,
//! pts and presentation order), also after `reset` + reseek. Runs on the card named in
//! `REK_TEST_CARD` when set, else on the default adapter; skips where there is no hardware HEVC
//! encoder to make the stream or no DXVA HEVC decoder.
#![cfg(target_os = "windows")]

use crate::common::*;

use std::sync::Arc;

use filmcraft_codecs::VideoDecoder;
use filmcraft_codecs::hw::NalStreamInfo;
use filmcraft_export::{BitrateMode, ExportSettings, Format, Progress, export};
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{DemoScene, Generator, MediaSource};
use filmcraft_platform::media_foundation::dxva::DxvaDecoder;
use filmcraft_project::{ItemKind, Label, MediaClip, MediaRef, Project, SequenceSettings, TrackKind};
use filmcraft_render::SourceMap;
use filmcraft_time::{FrameRate, Tick, TimeRange};

fn project(w: u32, h: u32, frames: i64) -> (Arc<Project>, filmcraft_project::ItemId, SourceMap) {
    let rate = FrameRate::FPS_24;
    let mut p = Project::new("x");
    let g = GeneratorSource::new(Generator::Demo(DemoScene::OceanSunset), w, h, rate, rate.tick_of(frames));
    let info = g.info().clone();
    let clip = p.add_item(
        &info.name.clone(),
        Label::Iris,
        ItemKind::Media(MediaClip {
            media: MediaRef::Generator(g.generator.clone()),
            info,
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        }),
        None,
    );
    let seq = p.new_sequence("s", SequenceSettings { width: w, height: h, frame_rate: rate, ..Default::default() }, 1, 1, None);
    let v = p.make_track_item(clip, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(frames)), rate).unwrap();
    p.sequence_mut(seq).unwrap().video_tracks[0].items.push(v);
    let mut m = SourceMap::default();
    m.0.insert(clip, Arc::new(g));
    (Arc::new(p), seq, m)
}

#[test]
fn the_gpus_own_decoder_matches_the_software_decoder() {
    check("dxva-hevc-nvenc.mp4", 1280, 720, 72);
}

/// 4K: bigger surfaces and CTB grids than the small one.
#[test]
fn the_gpus_own_decoder_matches_the_software_decoder_at_4k() {
    check("dxva-hevc-nvenc-4k.mp4", 3840, 2160, 30);
}

fn check(name: &str, w: u32, h: u32, frames: usize) {
    let _one = crate::common::NVENC_SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Ok(card) = std::env::var("REK_TEST_CARD") {
        filmcraft_platform::media_foundation::set_preferred_adapter(Some(card));
    }
    filmcraft_platform::register();
    if !filmcraft_export::available(Format::Hevc) {
        eprintln!("SKIPPED: no hardware HEVC encoder here to make the stream");
        return;
    }
    // The stream is made by NVENC (B-frames) on the first run; a run on another card (REK_TEST_CARD)
    // reuses it, so that card decodes a stream it did not encode.
    let path = dir().join(name).to_string_lossy().to_string();
    let _ = std::fs::create_dir_all(dir());
    if !std::path::Path::new(&path).exists() {
        let (p, seq, m) = project(w, h, frames as i64);
        let s = ExportSettings {
            format: Format::Hevc,
            path: path.clone(),
            include_audio: false,
            bitrate_kbps: 4000,
            bitrate_mode: BitrateMode::Vbr1Pass,
            ..Default::default()
        };
        export(&p, seq, &s, &m, &Progress::default()).expect("the stream is made");
    }
    let stream = read_stream(std::path::Path::new(&path));

    let info = match NalStreamInfo::from_entry(&stream.entry) {
        Some(Ok(i)) => i,
        other => panic!("not an hvcC stream: {other:?}"),
    };
    let mut hw = match DxvaDecoder::new(info) {
        Ok(d) => d,
        Err(why) => {
            eprintln!("SKIPPED: no DXVA HEVC decoder here: {why}");
            return;
        }
    };
    let mut sw = filmcraft_codecs::software_video_decoder(&stream.entry).unwrap();
    eprintln!("decoding on: {}", hw.name());
    let a = decode_all(&mut hw, &stream.samples);
    let b = decode_all(sw.as_mut(), &stream.samples);
    assert_eq!(a.len(), frames);
    assert_same("DXVA HEVC", &a, &b);

    // reset + reseek to the later sync samples, and the whole stream again after the resets
    let syncs: Vec<usize> = (1..stream.samples.len()).filter(|&i| stream.sync[i]).collect();
    for &k in syncs.iter().rev() {
        let end = (k + 17).min(stream.samples.len());
        hw.reset();
        sw.reset();
        let a = decode_all(&mut hw, &stream.samples[k..end]);
        let b = decode_all(sw.as_mut(), &stream.samples[k..end]);
        assert!(!a.is_empty(), "pictures after seeking to {k}");
        assert_same(&format!("DXVA HEVC from sample {k}"), &a, &b);
    }
    hw.reset();
    sw.reset();
    assert_same("DXVA HEVC after resets", &decode_all(&mut hw, &stream.samples), &decode_all(sw.as_mut(), &stream.samples));
    for (smp, _) in &stream.samples {
        assert_eq!(hw.is_random_access(smp), sw.is_random_access(smp));
        assert_eq!(hw.is_disposable(smp), sw.is_disposable(smp));
    }
}
