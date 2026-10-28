//! Times sequential video decoding of a file: `cargo run --release -p filmcraft-codecs --example decode_bench -- <file> [frames] [threads]`
//! Prints the wall time per frame (one stream, frames in order); with one thread that is the CPU cost of a frame.
use filmcraft_media::FrameRequest;
use filmcraft_time::Tick;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("file");
    let frames: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    if let Some(t) = args.get(3).and_then(|s| s.parse::<usize>().ok()) {
        rayon::ThreadPoolBuilder::new().num_threads(t).build_global().ok();
    }
    let src = filmcraft_media::open_path(std::path::Path::new(path), &filmcraft_codecs::openers()).expect("open");
    let info = src.info().clone();
    let v = info.video.as_ref().expect("video");
    println!("{} {}x{} {:?} fps, rayon threads {}", path, v.width, v.height, v.frame_rate, rayon::current_num_threads());
    let step = Tick((254_016_000_000f64 / v.frame_rate.as_f64()) as i64);
    // warm up (decoder creation, first touch of the file)
    let start = Tick(step.0 * 600);
    let _ = src.video_frame(FrameRequest { time: start, scale: 1.0 });
    for scale in [1.0f32, 0.5] {
        let t0 = std::time::Instant::now();
        for i in 0..frames {
            let _ = src.video_frame(FrameRequest { time: Tick(start.0 + step.0 * (i as i64 + 1)), scale }).expect("frame");
        }
        let wall = t0.elapsed().as_secs_f64();
        println!("scale {scale}: {:.1} ms / frame ({:.0} fps, one stream)", wall * 1e3 / frames as f64, frames as f64 / wall);
    }
}
