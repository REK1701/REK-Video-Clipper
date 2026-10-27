//! A 4:2:2 10-bit camera file (Sony XAVC HS and the like) through the registered hardware decoders:
//! NVIDIA's NVDEC takes what Media Foundation and DXVA decline. Runs only where `REK_TEST_422_FILE`
//! names such a file (they are large: the test reads it through the streaming reader the app uses)
//! on a computer with a GPU that decodes 4:2:2; `REK_TEST_422_OUT` is a PPM the 30th picture is
//! written to (a quarter size), for looking at.
#![cfg(target_os = "windows")]

use std::sync::Arc;
use std::time::Instant;

use filmcraft_frame::{Chroma, PixelData};
use filmcraft_media::FrameRequest;
use filmcraft_media::reader::{FileReader, SharedReader, open_reader};

#[test]
fn a_422_camera_file_decodes_on_the_gpu() {
    let Ok(path) = std::env::var("REK_TEST_422_FILE") else {
        eprintln!("SKIPPED: REK_TEST_422_FILE is not set");
        return;
    };
    filmcraft_platform::register();
    let reader: SharedReader = Arc::new(FileReader::open(std::path::Path::new(&path)).expect("the file opens"));
    let src = open_reader("clip.mp4", reader, &filmcraft_codecs::reader_openers(), &filmcraft_codecs::openers()).expect("the container opens");
    let info = src.info().video.clone().expect("a video stream");
    let rate = src.info().frame_rate();
    eprintln!("{}x{} at {rate:?}", info.width, info.height);
    let t0 = Instant::now();
    let mut last = None;
    for i in 0..60 {
        let f = src.video_frame(FrameRequest { time: rate.tick_of(i), scale: 1.0 }).unwrap_or_else(|e| panic!("frame {i}: {e}"));
        last = Some(f);
    }
    eprintln!("60 pictures in {:.2} s", t0.elapsed().as_secs_f64());
    let frame = last.expect("pictures");
    match &frame.data {
        PixelData::Yuv16 { chroma, bits, .. } => {
            eprintln!("picture: {}x{} {chroma:?} {bits}-bit", frame.width, frame.height);
            assert_eq!(*chroma, Chroma::C422);
        }
        PixelData::Yuv8 { chroma, .. } => eprintln!("picture: 8-bit {chroma:?}"),
        _ => eprintln!("picture: RGB"),
    }
    if let Ok(out) = std::env::var("REK_TEST_422_OUT") {
        write_ppm(&frame, &out);
    }
}

/// BT.709 limited-range Y'CbCr to a PPM at a quarter of the size.
fn write_ppm(f: &filmcraft_frame::VideoFrame, out: &str) {
    let PixelData::Yuv16 { planes, chroma, bits, .. } = &f.data else { return };
    let (w, h) = (f.width as usize, f.height as usize);
    let (sx, sy) = chroma.shifts();
    let cw = w.div_ceil(1 << sx);
    let scale = f64::from((1u32 << *bits) - 1) / 255.0;
    let (ow, oh) = (w / 4, h / 4);
    let mut ppm = format!("P6\n{ow} {oh}\n255\n").into_bytes();
    for y in 0..oh {
        for x in 0..ow {
            let (px, py) = (x * 4, y * 4);
            let yy = f64::from(planes[0][py * w + px]) / scale;
            let ci = (py >> sy) * cw + (px >> sx);
            let cb = f64::from(planes[1][ci]) / scale - 128.0;
            let cr = f64::from(planes[2][ci]) / scale - 128.0;
            let yl = (yy - 16.0) * 255.0 / 219.0;
            let r = yl + 1.5748 * cr * 255.0 / 224.0;
            let g = yl - 0.1873 * cb * 255.0 / 224.0 - 0.4681 * cr * 255.0 / 224.0;
            let b = yl + 1.8556 * cb * 255.0 / 224.0;
            ppm.extend([r, g, b].map(|v| v.clamp(0.0, 255.0) as u8));
        }
    }
    std::fs::write(out, ppm).expect("the picture is written");
}
