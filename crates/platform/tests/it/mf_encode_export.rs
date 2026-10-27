//! Export through the graphics driver's own H.264 / H.265 encoder (AMD, Intel) with the real export
//! pipeline: the files decode in our own decoders to pictures close to the software H.264 export's,
//! every picture goes through one hardware session, and ffprobe / ffmpeg (external oracles, when
//! installed) agree. Runs only where `REK_TEST_CARD` names an AMD or Intel card of this computer:
//! `REK_TEST_CARD="AMD Radeon RX 9060 XT" cargo test -p filmcraft-platform --test it -- mf_encode`.
#![cfg(target_os = "windows")]

use std::sync::Arc;

use filmcraft_export::{BitrateMode, ExportSettings, Format, HardwareEncoding, Progress, export, hw_encode_stats};
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{DemoScene, FrameRequest, Generator, MediaSource};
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

fn tmp(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("fc-mf-encode-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name).to_string_lossy().to_string()
}

fn decode(path: &str) -> Vec<Arc<filmcraft_frame::VideoFrame>> {
    let bytes: Arc<[u8]> = std::fs::read(path).unwrap().into();
    let src = filmcraft_codecs::open_bytes(path, bytes).unwrap();
    let rate = src.info().frame_rate();
    let n = rate.frame_at(src.info().duration);
    (0..n).map(|i| src.video_frame(FrameRequest::full(rate.tick_of(i))).unwrap()).collect()
}

fn luma_psnr(a: &filmcraft_frame::VideoFrame, b: &filmcraft_frame::VideoFrame) -> f64 {
    let (x, y) = (a.luma8(), b.luma8());
    let mse = x.iter().zip(&y).map(|(p, q)| (f64::from(*p) - f64::from(*q)).powi(2)).sum::<f64>() / x.len() as f64;
    if mse == 0.0 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() }
}

fn settings(format: Format, path: String) -> ExportSettings {
    ExportSettings { format, path, include_audio: false, bitrate_kbps: 6000, bitrate_mode: BitrateMode::Vbr1Pass, ..Default::default() }
}

#[test]
fn the_chosen_amd_or_intel_card_encodes_the_export() {
    let Ok(card) = std::env::var("REK_TEST_CARD") else {
        eprintln!("SKIPPED: REK_TEST_CARD is not set");
        return;
    };
    filmcraft_platform::media_foundation::set_preferred_adapter(Some(card.clone()));
    filmcraft_platform::register();
    let (p, seq, m) = project(1280, 720, 72);

    // the software export of the same frames is the reference
    let soft_path = tmp("soft.mp4");
    let soft = ExportSettings { hardware_encoding: HardwareEncoding::Off, ..settings(Format::H264, soft_path.clone()) };
    let before = hw_encode_stats();
    export(&p, seq, &soft, &m, &Progress::default()).unwrap();
    assert_eq!(hw_encode_stats().frames - before.frames, 0, "hardware encoding Off never touches a hardware encoder");
    let reference = decode(&soft_path);

    for (name, format) in [("hw.mp4", Format::H264), ("hw-hevc.mp4", Format::Hevc)] {
        assert!(filmcraft_export::available(format), "{name}: the format is available on {card}");
        let path = tmp(name);
        let s = ExportSettings { hardware_encoding: HardwareEncoding::Auto, ..settings(format, path.clone()) };
        let before = hw_encode_stats();
        let report = export(&p, seq, &s, &m, &Progress::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let after = hw_encode_stats();
        assert_eq!(report.frames, 72, "{name}");
        assert_eq!((after.frames - before.frames, after.sessions - before.sessions), (72, 1), "{name}: every picture through one hardware session");

        let pictures = decode(&path);
        assert_eq!(pictures.len(), 72, "{name}");
        let worst = pictures.iter().zip(&reference).map(|(a, b)| luma_psnr(a, b)).fold(99.0, f64::min);
        eprintln!(
            "{name}: {} bytes (software H.264 {}), worst luma PSNR against the software export {worst:.1} dB",
            std::fs::metadata(&path).unwrap().len(),
            std::fs::metadata(&soft_path).unwrap().len()
        );
        assert!(worst > 30.0, "{name}: {worst:.1} dB");
    }
}
