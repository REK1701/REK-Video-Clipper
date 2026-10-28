//! The CPU cost of what a Source monitor frame goes through after decoding: `cargo run --release -p filmcraft-gpu --example source_cost -- <file> [threads]`
use filmcraft_media::FrameRequest;
use filmcraft_time::Tick;

fn time<R>(name: &str, n: usize, mut f: impl FnMut() -> R) {
    let _ = f();
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        let _ = f();
    }
    println!("  {name:<34} {:6.1} ms", t0.elapsed().as_secs_f64() * 1e3 / n as f64);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("file");
    if let Some(t) = args.get(2).and_then(|s| s.parse::<usize>().ok()) {
        rayon::ThreadPoolBuilder::new().num_threads(t).build_global().ok();
    }
    let src = filmcraft_media::open_path(std::path::Path::new(path), &filmcraft_codecs::openers()).expect("open");
    let t = Tick(254_016_000_000 * 10);
    let frame = src.video_frame(FrameRequest { time: t, scale: 1.0 }).expect("frame");
    println!("{}x{} frame, rayon threads {}", frame.width, frame.height, rayon::current_num_threads());
    time("decode (cache miss each time)", 5, || {
        let mut k = 0i64;
        k += 1;
        src.video_frame(FrameRequest { time: Tick(t.0 + 4_233_600_000 * (k + 100)), scale: 1.0 }).map(|f| f.width)
    });
    time("box_decimated(2)", 20, || frame.box_decimated(2));
    time("box_decimated(4)", 20, || frame.box_decimated(4));
    time("prepare_frame (full 4K planes)", 20, || filmcraft_gpu::prepare_frame(&frame));
    let half = frame.box_decimated(2).expect("half");
    time("prepare_frame (decimated by 2)", 20, || filmcraft_gpu::prepare_frame(&half));
    time("to_linear_f32_decimated(2) (CPU path)", 20, || frame.to_linear_f32_decimated(2));
}
