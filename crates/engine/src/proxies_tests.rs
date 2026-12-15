//! Proxies end to end: create (background job) + attach + toggle gives the same composite modulo
//! resolution (scale-aware effects and Motion), attach checks, export ignores proxies, toggling
//! doesn't dirty the project, ingest copies on import.

use filmcraft_media::DemoScene;
use filmcraft_project::{ParamValue, find_effect};
use serde_json::json;

use crate::Session;
use crate::media_test_util::{frame_rgba, make_movie, psnr, session_with, tmp_dir};

const W: u32 = 320;
const H: u32 = 180;

/// Give V1's clip a Motion move and a blur, so proxies must render effects scale-aware.
fn add_effects(s: &mut Session) {
    let seq = s.state.active_sequence.unwrap();
    let mut p = (*s.project).clone();
    let q = p.sequence_mut(seq).unwrap();
    let it = &mut q.video_tracks[0].items[0];
    let m = it.effect_mut("motion").unwrap();
    m.params.get_mut("scale").unwrap().value = ParamValue::Float(70.0);
    m.params.get_mut("rotation").unwrap().value = ParamValue::Float(8.0);
    let mut blur = find_effect("gaussian_blur").unwrap().instance();
    if let Some(b) = blur.params.get_mut("blurriness") {
        b.value = ParamValue::Float(6.0);
    }
    it.effects.push(blur);
    s.project = std::sync::Arc::new(p);
}

#[test]
fn create_attach_toggle_renders_the_same_picture() {
    let root = tmp_dir("proxy-create");
    let a = root.join("a.mov");
    make_movie(&a, DemoScene::OceanSunset, W, H, 12);
    let (mut s, items, _) = session_with(&[&a]);
    add_effects(&mut s);
    let full = frame_rgba(&mut s, 5, 1.0);
    let full_half = frame_rgba(&mut s, 5, 0.5);
    let r = s.execute("media.createProxies", json!({"items": [items[0].0], "preset": "prores_proxy_half", "wait": true})).unwrap();
    let out = r["outputs"][0]["path"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&out).ends_with(std::path::Path::new("Proxies").join("a_Proxy.mov")), "{out}");
    let job = s.execute("jobs.list", json!({})).unwrap();
    assert_eq!(job[0]["finished"], json!(true), "{job}");
    let m = s.project.item(items[0]).unwrap().as_media().unwrap().clone();
    assert_eq!(m.proxy, Some(filmcraft_project::MediaRef::File { path: out.clone() }), "attached when the job finished");
    // proxies off: unchanged
    assert_eq!(frame_rgba(&mut s, 5, 1.0), full);
    let rev = s.revision;
    let dirty = s.is_dirty();
    s.execute("media.toggleProxies", json!({"enabled": true})).unwrap();
    assert!(s.revision > rev, "frame caches refresh");
    assert_eq!(s.is_dirty(), dirty, "toggling proxies is not an edit");
    let px = frame_rgba(&mut s, 5, 1.0);
    assert_eq!((px.0, px.1), (full.0, full.1));
    assert_ne!(px.2, full.2, "the proxy is really used");
    let q = psnr(&px.2, &full.2);
    let q_half = psnr(&frame_rgba(&mut s, 5, 0.5).2, &full_half.2);
    eprintln!("proxy vs full: {q:.1} dB at full scale, {q_half:.1} dB at ½");
    assert!(q > 30.0, "proxy composite matches full res modulo resolution: {q:.1} dB");
    assert!(q_half > 33.0, "at ½ playback resolution the proxy is near-identical: {q_half:.1} dB");
    let _ = std::fs::remove_dir_all(&root);
}
/// #1831: proxies asked for while another job runs wait their turn, one at a time in the order they
/// were asked for, instead of all encoding at once.
#[test]
fn proxy_jobs_wait_in_line_and_run_in_order() {
    let root = tmp_dir("proxy-queue");
    let (a, b) = (root.join("a.mov"), root.join("b.mov"));
    make_movie(&a, DemoScene::OceanSunset, W, H, 12);
    make_movie(&b, DemoScene::Aurora, W, H, 12);
    let (mut s, items, _) = session_with(&[&a, &b]);
    // something else is running: it holds the front of the line until it is dropped
    let busy = crate::media_queue::MEDIA_JOBS.ticket();
    let mut jobs = Vec::new();
    for it in &items {
        let r = s.execute("media.createProxies", json!({"items": [it.0], "preset": "prores_proxy_half"})).unwrap();
        jobs.push(r["job"]["job"].as_u64().or_else(|| r["job"].as_u64()).unwrap_or_else(|| panic!("{r}")));
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    let listed = s.execute("jobs.list", json!({})).unwrap();
    for id in &jobs {
        let j = listed.as_array().unwrap().iter().find(|j| j["id"] == json!(id)).unwrap();
        assert_eq!(j["finished"], json!(false), "{j}");
        assert_eq!(j["done"], json!(0), "nothing is encoded while another job holds the line: {j}");
        assert!(j["status"].as_str().unwrap().starts_with("Waiting for"), "{j}");
    }
    drop(busy);
    let all_done = |s: &Session| jobs.iter().all(|id| s.jobs.iter().any(|j| j.id == *id && j.progress.finished.load(std::sync::atomic::Ordering::Relaxed)));
    for _ in 0..1200 {
        if all_done(&s) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(all_done(&s), "both proxies finish once the line moves");
    s.poll_persistence();
    for it in &items {
        let proxy = &s.project.item(*it).unwrap().as_media().unwrap().proxy;
        assert!(matches!(proxy, Some(filmcraft_project::MediaRef::File { .. })), "proxy not attached: {proxy:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn attach_checks_duration_and_export_ignores_proxies() {
    let root = tmp_dir("proxy-attach");
    let a = root.join("a.mov");
    make_movie(&a, DemoScene::Aurora, W, H, 12);
    let short = root.join("short.mov");
    make_movie(&short, DemoScene::Aurora, W / 2, H / 2, 6);
    // a "proxy" with other pictures but the right duration and rate
    let other = root.join("other.mp4");
    make_movie(&other, DemoScene::Plasma, W / 4, H / 4, 12);
    let (mut s, items, _) = session_with(&[&a]);
    let e = s.execute("media.attachProxies", json!({"item": items[0].0, "path": short.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("long"), "{e}");
    s.execute("media.attachProxies", json!({"item": items[0].0, "path": other.to_string_lossy()})).unwrap();
    let full = frame_rgba(&mut s, 4, 1.0);
    s.execute("media.toggleProxies", json!({"enabled": true})).unwrap();
    assert!(psnr(&frame_rgba(&mut s, 4, 1.0).2, &full.2) < 20.0, "monitors show the (different) proxy");
    let png = root.join("out.png").to_string_lossy().into_owned();
    s.execute("file.exportMedia", json!({"path": png, "format": "png", "wait": true})).unwrap();
    let jobs = s.execute("jobs.list", json!({})).unwrap();
    assert!(jobs.as_array().unwrap().iter().all(|j| j["result"].get("error").is_none()), "{jobs}");
    let f = image::open(root.join("out004.png")).unwrap().to_rgba8();
    assert_eq!(psnr(f.as_raw(), &full.2), f64::INFINITY, "export renders full-resolution media");
    s.execute("media.detachProxies", json!({"items": [items[0].0]})).unwrap();
    assert_eq!(frame_rgba(&mut s, 4, 1.0), full);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ingest_copies_and_creates_proxies_on_import() {
    let root = tmp_dir("proxy-ingest");
    let cards = root.join("Card");
    std::fs::create_dir_all(&cards).unwrap();
    let a = cards.join("A001.mov");
    make_movie(&a, DemoScene::Forest, W, H, 8);
    let dest = root.join("Ingest");
    let mut s = Session::default();
    s.execute(
        "project.ingestSettings",
        json!({"enabled": true, "action": "copyAndCreateProxies", "destination": dest.to_string_lossy(), "preset": "h264_quarter"}),
    )
    .unwrap();
    let r = s.execute("file.import", json!({"paths": [a.to_string_lossy()]})).unwrap();
    let item = filmcraft_project::ItemId(r["items"][0].as_u64().unwrap());
    let job = r["ingest"]["job"]["job"].as_u64().unwrap_or_else(|| panic!("{r}"));
    // wait for the background proxy job, then let the session apply it
    for _ in 0..600 {
        if s.jobs.iter().any(|j| j.id == job && j.progress.finished.load(std::sync::atomic::Ordering::Relaxed)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    s.poll_persistence();
    let m = s.project.item(item).unwrap().as_media().unwrap();
    let copy = dest.join("A001.mov").to_string_lossy().into_owned();
    assert_eq!(m.media, filmcraft_project::MediaRef::File { path: copy.clone() }, "the clip uses the verified copy");
    assert_eq!(m.identity, Some(crate::relink::identity_of(&crate::FsServices, &a.to_string_lossy()).unwrap()));
    assert_eq!(m.proxy, Some(filmcraft_project::MediaRef::File { path: dest.join("A001_Proxy.mp4").to_string_lossy().into_owned() }));
    let _ = std::fs::remove_dir_all(&root);
}

/// Import two different camera takes with the same basename into a folder that already has
/// that name. Check the saved project with a new media pool so cached decoders cannot hide a
/// replaced file.
fn check_ingest_collision(action: &str) {
    use filmcraft_media::FrameRequest;
    use filmcraft_project::{ItemId, MediaRef};
    use filmcraft_time::FrameRate;
    use std::collections::BTreeSet;
    use std::sync::atomic::Ordering;

    let root = tmp_dir(&format!("ingest-collision-{action}"));
    let paths = [root.join("Card A/A001.mov"), root.join("Card B/A001.mov")];
    for (path, scene) in paths.iter().zip([DemoScene::Aurora, DemoScene::Plasma]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        make_movie(path, scene, 160, 96, 4);
    }
    let original: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    assert_ne!(original[0], original[1], "different source takes");
    let dest = root.join("Ingest");
    std::fs::create_dir_all(&dest).unwrap();
    let existing = dest.join("A001.mov");
    let existing_bytes = b"existing destination must survive ingest";
    std::fs::write(&existing, existing_bytes).unwrap();
    let mut s = Session::default();
    s.execute("project.ingestSettings", json!({"enabled": true, "action": action, "destination": dest.to_string_lossy(), "preset": "prores_proxy_half"}))
        .unwrap();
    let result = s.execute("file.import", json!({"paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>()})).unwrap();
    assert_eq!(result["errors"], json!([]), "{result}");
    let items: Vec<ItemId> = result["items"].as_array().unwrap().iter().map(|i| ItemId(i.as_u64().unwrap())).collect();
    assert_eq!(items.len(), 2, "both takes imported");
    if let Some(id) = result["ingest"]["job"]["job"].as_u64() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let job = s.jobs.iter().find(|j| j.id == id).unwrap();
            if job.progress.finished.load(Ordering::Relaxed) && job.result.lock().unwrap().is_some() {
                assert!(job.result.lock().unwrap().as_ref().unwrap().is_ok(), "ingest job failed");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "ingest job did not finish");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        s.poll_persistence();
    }
    assert_eq!(std::fs::read(&existing).unwrap(), existing_bytes, "ingest must preserve existing destination files");
    let project_path = root.join("ingested.fcproj");
    s.execute("file.save", json!({"path": project_path.to_string_lossy()})).unwrap();
    let mut reopened = Session::default();
    reopened.execute("file.open", json!({"path": project_path.to_string_lossy()})).unwrap();
    let request = FrameRequest { time: FrameRate::FPS_24.tick_of(2), scale: 1.0 };
    let mut linked = BTreeSet::new();
    let mut proxies = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let media = reopened.project.item(*item).unwrap().as_media().unwrap();
        let MediaRef::File { path } = &media.media else { panic!("ingest must retain file media") };
        assert!(linked.insert(path.clone()), "different takes must have different ingest paths");
        assert_eq!(std::path::Path::new(path).parent(), Some(dest.as_path()));
        assert_eq!(std::fs::read(&paths[index]).unwrap(), original[index], "source card is unchanged");
        if action != "transcode" {
            assert_eq!(std::fs::read(path).unwrap(), original[index], "each copy retains its own take");
            assert_eq!(media.identity, Some(crate::relink::identity_of_bytes(&original[index])));
        }
        let source = reopened.media.open_file(&paths[index].to_string_lossy(), &*reopened.services).unwrap();
        let expected = source.video_frame(request).unwrap();
        let ingested = reopened.source(*item).unwrap().video_frame(request).unwrap();
        let quality = |frame: &filmcraft_frame::VideoFrame| {
            let rgba = image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba8()).unwrap();
            let expected = image::RgbaImage::from_raw(expected.width, expected.height, expected.to_rgba8()).unwrap();
            let expected = image::imageops::resize(&expected, frame.width, frame.height, image::imageops::FilterType::Triangle);
            psnr(rgba.as_raw(), expected.as_raw())
        };
        assert!(quality(&ingested) > 30.0, "saved project retains the correct picture for take {index}");
        if action == "copyAndCreateProxies" {
            let Some(MediaRef::File { path }) = &media.proxy else { panic!("copy should have its proxy attached") };
            assert!(proxies.insert(path.clone()), "different takes must have different proxy paths");
            let proxy = reopened.media.open_file(path, &*reopened.services).unwrap().video_frame(request).unwrap();
            assert!(quality(&proxy) > 30.0, "proxy retains the correct picture for take {index}");
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ingest_copy_preserves_same_named_takes_and_existing_files() {
    check_ingest_collision("copy");
}

#[test]
fn ingest_copy_and_proxy_preserves_same_named_takes_and_existing_files() {
    check_ingest_collision("copyAndCreateProxies");
}

#[test]
fn ingest_transcode_preserves_same_named_takes_and_existing_files() {
    check_ingest_collision("transcode");
}

#[test]
fn ingest_copy_keeps_sources_already_at_destination_and_extensionless_names() {
    use filmcraft_project::{ItemId, MediaRef};

    for (name, numbered) in [("Take.wav", "Take 2.wav"), ("Take", "Take 2")] {
        let root = tmp_dir("ingest-copy-existing-source");
        let dest = root.join("Ingest");
        let card = root.join("Card");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&card).unwrap();
        let paths = [dest.join(name), card.join(name)];
        let takes = [filmcraft_media::wav::write_wav16(&[0.25; 960], 1, 48_000), filmcraft_media::wav::write_wav16(&[-0.25; 960], 1, 48_000)];
        for (path, bytes) in paths.iter().zip(&takes) {
            std::fs::write(path, bytes).unwrap();
        }
        let mut s = Session::default();
        s.execute("project.ingestSettings", json!({"enabled": true, "action": "copy", "destination": dest.to_string_lossy()})).unwrap();
        let result = s.execute("file.import", json!({"paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>()})).unwrap();
        assert_eq!(result["errors"], json!([]), "{result}");
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        assert_eq!(result["ingest"]["copied"].as_array().unwrap().len(), 1, "source already at destination is kept");
        for (index, path) in [dest.join(name), dest.join(numbered)].iter().enumerate() {
            let item = ItemId(result["items"][index].as_u64().unwrap());
            let media = s.project.item(item).unwrap().as_media().unwrap();
            assert_eq!(media.media, MediaRef::File { path: path.to_string_lossy().into_owned() });
            assert_eq!(std::fs::read(path).unwrap(), takes[index]);
            assert_eq!(std::fs::read(&paths[index]).unwrap(), takes[index]);
        }
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 2, "no unnecessary copies or trailing-dot filenames");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn ingest_copy_does_not_create_a_destination_when_the_source_is_missing() {
    use filmcraft_project::ItemId;

    let root = tmp_dir("ingest-copy-missing-source");
    let source = root.join("Take.wav");
    std::fs::write(&source, filmcraft_media::wav::write_wav16(&[0.25; 960], 1, 48_000)).unwrap();
    let mut s = Session::default();
    let imported = s.execute("file.import", json!({"paths": [source.to_string_lossy()]})).unwrap();
    let item = ItemId(imported["items"][0].as_u64().unwrap());
    let dest = root.join("Ingest");
    s.execute("project.ingestSettings", json!({"enabled": true, "action": "copy", "destination": dest.to_string_lossy()})).unwrap();
    let before = s.project.clone();
    std::fs::rename(&source, root.join("Moved.wav")).unwrap();
    assert!(crate::proxies::ingest(&mut s, &[item]).is_err());
    assert_eq!(s.project, before, "failed copy does not relink the item");
    assert!(!dest.exists(), "no destination is created before the source can be opened");
    let _ = std::fs::remove_dir_all(root);
}

/// Measure: Program-monitor playback cost of 4K H.264 with and without proxies (sequential frames
/// at ½ resolution). Run with `RAYON_NUM_THREADS=1` so wall time ≈ CPU time:
/// `cargo test --release -p filmcraft-engine proxy_playback_perf_4k -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: 4K fixture via ffmpeg"]
fn proxy_playback_perf_4k() {
    let Some(ffmpeg) = filmcraft_testkit::oracle::ffmpeg_or_skip("proxy_playback_perf_4k") else { return };
    let out = filmcraft_testkit::fixtures_dir("proxies").join("uhd_h264.mp4");
    let src = filmcraft_testkit::fixtures::generate(&out, |tmp| {
        std::process::Command::new(&ffmpeg)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=3840x2160:rate=24:duration=2",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-pix_fmt",
                "yuv420p",
                "-g",
                "48",
            ])
            .arg(tmp)
            .status()
            .is_ok_and(|s| s.success())
    })
    .expect("fixture");
    let dir = tmp_dir("proxy-perf");
    let media = dir.join("uhd.mp4");
    std::fs::copy(&src, &media).unwrap();
    let (mut s, items, _) = session_with(&[&media]);
    let n = 24;
    // (decode ms/frame as the GPU playback path pays it, CPU composite ms/frame at ½ and ¼)
    let measure = |s: &mut Session| {
        let rate = s.sequence_rate();
        let src = s.source(items[0]).unwrap();
        let _ = src.video_frame(filmcraft_media::FrameRequest { time: rate.tick_of(0), scale: 0.5 });
        let t0 = std::time::Instant::now();
        for f in 1..n {
            let _ = src.video_frame(filmcraft_media::FrameRequest { time: rate.tick_of(f), scale: 0.5 }).unwrap();
        }
        let decode = t0.elapsed().as_secs_f64() * 1000.0 / (n - 1) as f64;
        let mut comp = [0.0; 2];
        for (k, scale) in [0.5f32, 0.25].into_iter().enumerate() {
            s.media.clear();
            frame_rgba(s, 0, scale);
            let t0 = std::time::Instant::now();
            for f in 1..n {
                frame_rgba(s, f, scale);
            }
            comp[k] = t0.elapsed().as_secs_f64() * 1000.0 / (n - 1) as f64;
        }
        (decode, comp[0], comp[1])
    };
    let full = measure(&mut s);
    eprintln!("4K H.264, full res: decode {:.1} ms/frame; CPU composite {:.1} ms/frame at 1/2, {:.1} at 1/4", full.0, full.1, full.2);
    for preset in ["prores_proxy_quarter", "h264_quarter"] {
        let t0 = std::time::Instant::now();
        s.execute("media.createProxies", json!({"items": [items[0].0], "preset": preset, "wait": true})).unwrap();
        let make = t0.elapsed().as_secs_f64();
        s.execute("media.toggleProxies", json!({"enabled": true})).unwrap();
        let px = measure(&mut s);
        s.execute("media.toggleProxies", json!({"enabled": false})).unwrap();
        eprintln!(
            "{preset} proxy (made in {make:.1}s): decode {:.1} ms/frame ({:.1}x less); CPU composite {:.1} ms/frame at 1/2 ({:.1}x less), {:.1} at 1/4 ({:.1}x less)",
            px.0,
            full.0 / px.0,
            px.1,
            full.1 / px.1,
            px.2,
            full.2 / px.2
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Render previews are cached by content and reused whether proxies are on or off, so they are
/// always rendered from full-resolution media (like export).
#[test]
fn render_previews_ignore_proxies() {
    let root = tmp_dir("proxy-previews");
    let a = root.join("a.mov");
    make_movie(&a, DemoScene::Aurora, W, H, 12);
    let other = root.join("other.mp4");
    make_movie(&other, DemoScene::Plasma, W / 4, H / 4, 12);
    let (mut s, items, _) = session_with(&[&a]);
    add_effects(&mut s);
    let full = frame_rgba(&mut s, 4, 1.0);
    s.execute("media.attachProxies", json!({"item": items[0].0, "path": other.to_string_lossy()})).unwrap();
    s.execute("media.toggleProxies", json!({"enabled": true})).unwrap();
    s.execute("sequence.renderInToOut", json!({"wait": true})).unwrap();
    let seq = s.state.active_sequence.unwrap();
    let f = s.previews.frame(&s.media, &s.project, seq, 4, 1.0).expect("frame 4 has a preview");
    let q = psnr(&f.to_rgba8(), &full.2);
    assert!(q > 30.0, "preview rendered from full-resolution media, not the (different) proxy: {q:.1} dB");
    let _ = std::fs::remove_dir_all(&root);
}

/// Run the session until the running proxy job is done and its result is applied.
fn finish_proxy_jobs(s: &mut Session) {
    for _ in 0..1200 {
        s.poll_persistence();
        if s.media_jobs.is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the proxy job did not finish");
}

fn proxy_of(s: &Session, item: filmcraft_project::ItemId) -> Option<String> {
    match &s.project.item(item)?.as_media()?.proxy {
        Some(filmcraft_project::MediaRef::File { path }) => Some(path.clone()),
        _ => None,
    }
}

#[test]
fn auto_proxy_covers_existing_and_imported_files_in_a_proxies_folder() {
    let root = tmp_dir("proxy-auto");
    let a = root.join("a.mov");
    let b = root.join("sub").join("b.mov");
    std::fs::create_dir_all(b.parent().unwrap()).unwrap();
    make_movie(&a, DemoScene::OceanSunset, W, H, 8);
    make_movie(&b, DemoScene::Forest, W, H, 8);
    let (mut s, items, _) = session_with(&[&a]);
    // off: nothing is made
    s.poll_persistence();
    assert!(proxy_of(&s, items[0]).is_none());
    assert!(!root.join("Proxies").exists());
    // switching on proxies what is already in the project, with the lightweight H.264 default
    let r = s.execute("media.autoProxy", json!({"enabled": true})).unwrap();
    assert_eq!(r["preset"], json!("h264_quarter"), "{r}");
    assert!(s.prefs.media.enable_proxies, "playback reads the proxies");
    finish_proxy_jobs(&mut s);
    let pa = proxy_of(&s, items[0]).expect("the file already in the project gets a proxy");
    assert!(std::path::Path::new(&pa).ends_with(std::path::Path::new("Proxies").join("a_Proxy.mp4")), "{pa}");
    assert!(std::path::Path::new(&pa).starts_with(&root), "next to the original: {pa}");
    // a file imported while it is on gets one in its own folder
    let r = s.execute("file.import", json!({"paths": [b.to_string_lossy()]})).unwrap();
    let ib = filmcraft_project::ItemId(r["items"][0].as_u64().unwrap());
    finish_proxy_jobs(&mut s);
    let pb = proxy_of(&s, ib).expect("an imported file gets a proxy");
    assert!(std::path::Path::new(&pb).ends_with(std::path::Path::new("sub").join("Proxies").join("b_Proxy.mp4")), "{pb}");
    // the proxies are not proxied themselves when imported
    s.execute("file.import", json!({"paths": [pa.clone()]})).unwrap();
    finish_proxy_jobs(&mut s);
    assert!(!root.join("Proxies").join("a_Proxy_Proxy.mp4").exists());
    assert_eq!(std::fs::read_dir(root.join("Proxies")).unwrap().count(), 1);
    // off again: a new import is left alone
    s.execute("media.autoProxy", json!({"enabled": false})).unwrap();
    let c = root.join("c.mov");
    make_movie(&c, DemoScene::Aurora, W, H, 8);
    let r = s.execute("file.import", json!({"paths": [c.to_string_lossy()]})).unwrap();
    let ic = filmcraft_project::ItemId(r["items"][0].as_u64().unwrap());
    finish_proxy_jobs(&mut s);
    assert!(proxy_of(&s, ic).is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn auto_proxy_reuses_an_existing_proxy_and_follows_the_preferences() {
    let root = tmp_dir("proxy-auto-reuse");
    let a = root.join("a.mov");
    make_movie(&a, DemoScene::Plasma, W, H, 8);
    let (mut s, items, _) = session_with(&[&a]);
    s.execute("media.autoProxy", json!({"enabled": true})).unwrap();
    finish_proxy_jobs(&mut s);
    let made = proxy_of(&s, items[0]).unwrap();
    // detach and switch on again: the proxy file from before is attached, not encoded a second time
    s.execute("media.detachProxies", json!({"items": [items[0].0]})).unwrap();
    s.execute("media.autoProxy", json!({"enabled": false})).unwrap();
    s.execute("media.autoProxy", json!({"enabled": true})).unwrap();
    finish_proxy_jobs(&mut s);
    assert_eq!(proxy_of(&s, items[0]), Some(made));
    assert_eq!(std::fs::read_dir(root.join("Proxies")).unwrap().count(), 1, "no _Proxy 2");
    // type, size and quality choose the preset
    for (ty, size, quality, want) in [
        ("h264", "quarter", "standard", "h264_quarter"),
        ("h264", "half", "low", "h264_half_low"),
        ("h264", "quarter", "high", "h264_quarter_high"),
        ("proresProxy", "half", "high", "prores_proxy_half"),
        ("proresLt", "quarter", "low", "prores_lt_quarter"),
        ("nonsense", "nonsense", "nonsense", "h264_quarter"),
    ] {
        let m =
            crate::autosave::MediaPrefs { auto_proxy_type: ty.into(), auto_proxy_size: size.into(), auto_proxy_quality: quality.into(), ..Default::default() };
        assert_eq!(crate::proxies::auto_preset(&m).id, want);
    }
    let mut prefs = s.prefs.clone();
    prefs.set("media.autoProxyType", json!("proresLt")).unwrap();
    prefs.set("media.autoProxySize", json!("half")).unwrap();
    assert_eq!(crate::proxies::auto_preset(&prefs.media).id, "prores_lt_half");
    assert!(prefs.set("media.autoProxyType", json!("avi")).is_err(), "only the listed types");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn timeline_proxies_cover_only_the_videos_on_the_timeline_and_keep_or_replace_old_ones() {
    let root = tmp_dir("proxy-timeline");
    let (a, b, c) = (root.join("a.mov"), root.join("b.mov"), root.join("c.mov"));
    for (path, scene) in [(&a, DemoScene::OceanSunset), (&b, DemoScene::OceanSunset), (&c, DemoScene::OceanSunset)] {
        make_movie(path, scene, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b]);
    let seq = s.state.active_sequence.unwrap();
    // c is in the project but on no timeline
    s.execute("file.import", json!({"paths": [c.to_string_lossy()]})).unwrap();
    let found = crate::proxies::timeline_videos(&s, seq);
    assert_eq!(found.without_proxy.len(), 2, "{found:?}");
    assert!(found.with_proxy.is_empty());

    // one already has a proxy: it is left alone unless asked to replace it
    s.execute("media.createProxies", json!({"items": [items[0].0], "preset": "prores_proxy_half", "wait": true})).unwrap();
    let proxy_of = |s: &Session, i: usize| s.project.item(items[i]).unwrap().as_media().unwrap().proxy.clone();
    let first = proxy_of(&s, 0).unwrap();
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_half", "wait": true})).unwrap();
    assert_eq!(r["keptExisting"], json!(1), "{r}");
    assert_eq!(r["outputs"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(proxy_of(&s, 0), Some(first.clone()));
    assert!(proxy_of(&s, 1).is_some());
    assert!(s.prefs.media.enable_proxies, "monitors read the new proxies");

    // nothing left to do
    let r = s.execute("sequence.createProxies", json!({"wait": true})).unwrap();
    assert_eq!(r["job"], json!(null), "{r}");
    assert_eq!(r["keptExisting"], json!(2), "{r}");

    let r = s.execute("sequence.createProxies", json!({"sequence": seq.0, "preset": "h264_quarter", "replace": true, "wait": true})).unwrap();
    assert_eq!(r["outputs"].as_array().unwrap().len(), 2, "{r}");
    assert_ne!(proxy_of(&s, 0), Some(first.clone()), "replaced");
    let filmcraft_project::MediaRef::File { path: old } = first else { panic!("a file proxy") };
    assert!(std::path::Path::new(&old).is_file(), "the old proxy file is not deleted");
    assert!(!root.join("Proxies").join("c_Proxy.mp4").exists(), "a file that is on no timeline gets no proxy");
}

#[test]
fn one_unreadable_file_does_not_stop_the_other_proxies() {
    let root = tmp_dir("proxy-bad-file");
    let (a, b, c) = (root.join("a.mov"), root.join("b.mov"), root.join("c.mov"));
    for path in [&a, &b, &c] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b, &c]);
    // the middle file is no longer a movie (a project file imported as one, say); nothing has opened it yet
    std::fs::write(&b, b"not a movie at all").unwrap();
    s.media = Default::default();
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    assert_eq!(r["outputs"].as_array().unwrap().len(), 3, "{r}");
    let proxy_of = |s: &Session, i: usize| s.project.item(items[i]).unwrap().as_media().unwrap().proxy.clone();
    assert!(proxy_of(&s, 0).is_some() && proxy_of(&s, 2).is_some(), "the good files got their proxies");
    assert!(proxy_of(&s, 1).is_none());
    assert!(!root.join("Proxies").join("b_Proxy.mp4").exists(), "no proxy of an offline picture is left");
    let jobs = s.execute("jobs.list", json!({})).unwrap();
    assert!(jobs.to_string().contains("1 of 3 file(s) could not be done: b.mov"), "{jobs}");

    // the next run leaves it out instead of failing
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    assert_eq!((r["job"].clone(), r["offline"].clone()), (json!(null), json!(1)), "{r}");
}

#[test]
fn each_proxy_is_attached_as_it_is_made_in_one_undo_step() {
    let root = tmp_dir("proxy-as-made");
    let (a, b) = (root.join("a.mov"), root.join("b.mov"));
    for path in [&a, &b] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b]);
    // the outputs of a job that is still running: the first file done, then the second
    for path in [&a, &b] {
        let copy = root.join(format!("{}-proxy.mov", path.file_stem().unwrap().to_string_lossy()));
        std::fs::copy(path, copy).unwrap();
    }
    let outputs: std::sync::Arc<std::sync::Mutex<Vec<(filmcraft_project::ItemId, String)>>> = Default::default();
    let job = crate::Job { id: 7, label: "Create Proxies".into(), progress: Default::default(), result: Default::default() };
    s.jobs.push(job.clone());
    s.media_jobs.push(crate::proxies::PendingJob { job: 7, on_done: crate::proxies::OnDone::AttachProxies, items: items.clone(), outputs: outputs.clone() });
    let steps = s.history.undo.len();
    let attached = |s: &Session| items.iter().filter(|i| s.project.item(**i).unwrap().as_media().unwrap().proxy.is_some()).count();
    for (k, name) in ["a-proxy.mov", "b-proxy.mov"].iter().enumerate() {
        outputs.lock().unwrap().push((items[k], root.join(name).to_string_lossy().into_owned()));
        crate::proxies::poll(&mut s);
        assert_eq!(attached(&s), k + 1);
        assert_eq!(s.media_jobs.len(), 1, "still running");
    }
    assert_eq!(s.history.undo.len(), steps + 1, "one undo step for the whole job");
    job.progress.finished.store(true, std::sync::atomic::Ordering::Release);
    crate::proxies::poll(&mut s);
    assert!(s.media_jobs.is_empty());
}

#[test]
fn transparent_video_gets_no_timeline_or_auto_proxy() {
    let root = tmp_dir("proxy-alpha");
    let (a, b) = (root.join("a.mov"), root.join("overlay.mov"));
    for path in [&a, &b] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b]);
    let mut p = (*s.project).clone();
    p.item_mut(items[1]).unwrap().as_media_mut().unwrap().info.video.as_mut().unwrap().has_alpha = true;
    s.project = std::sync::Arc::new(p);
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    assert_eq!((r["outputs"].as_array().unwrap().len(), r["transparent"].clone()), (1, json!(1)), "{r}");
    s.execute("media.autoProxy", json!({"enabled": true})).unwrap();
    assert!(!root.join("Proxies").join("overlay_Proxy.mp4").exists());
    assert!(s.project.item(items[1]).unwrap().as_media().unwrap().proxy.is_none());
}

#[test]
fn deleting_proxies_takes_the_files_and_leftovers_but_never_originals_or_other_peoples_files() {
    let root = tmp_dir("proxy-delete");
    let (a, b) = (root.join("a.mov"), root.join("b.mov"));
    for path in [&a, &b] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b]);
    s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    let proxies = root.join("Proxies");
    // a replaced proxy left on disk, a file that only looks similar, and a hand-attached proxy of another name
    std::fs::copy(proxies.join("a_Proxy.mp4"), proxies.join("a_Proxy 2.mp4")).unwrap();
    std::fs::copy(proxies.join("a_Proxy.mp4"), proxies.join("a_Proxy notes.mp4")).unwrap();
    let own = root.join("my low res b.mp4");
    std::fs::copy(proxies.join("b_Proxy.mp4"), &own).unwrap();
    s.execute("media.attachProxies", json!({"item": items[1].0, "path": own.to_string_lossy()})).unwrap();

    let found = crate::proxies::proxy_removal(&s, &items);
    // a's replaced copy and b's earlier proxy are attached to nothing now
    assert_eq!((found.items.len(), found.files.len(), found.unattached.len(), found.kept.len()), (2, 1, 2, 1), "{found:?}");
    assert!(found.bytes > 0);
    // the frames were read, so a reader may hold a proxy open
    assert!(s.media.source_for(&s.project, items[0], &*s.services).is_some());

    // unless asked, only attached files go
    let r = s.execute("sequence.deleteProxies", json!({})).unwrap();
    assert_eq!((r["detached"].clone(), r["deleted"].clone()), (json!(2), json!(1)), "{r}");
    assert!(!proxies.join("a_Proxy.mp4").exists() && proxies.join("a_Proxy 2.mp4").exists() && proxies.join("b_Proxy.mp4").exists());
    let r = s.execute("sequence.deleteProxies", json!({"unattached": true})).unwrap();
    assert_eq!((r["detached"].clone(), r["deleted"].clone()), (json!(0), json!(2)), "{r}");
    assert!(proxy_of(&s, items[0]).is_none() && proxy_of(&s, items[1]).is_none());
    assert!(!proxies.join("a_Proxy.mp4").exists() && !proxies.join("a_Proxy 2.mp4").exists() && !proxies.join("b_Proxy.mp4").exists());
    assert!(proxies.join("a_Proxy notes.mp4").exists() && own.exists() && a.exists() && b.exists(), "only proxies made here go");
    // one undo step brings the links back (the second run added none); a deleted file is then no proxy at all
    s.execute("edit.undo", json!({})).unwrap();
    assert!(proxy_of(&s, items[0]).is_some());
    let seq = s.state.active_sequence.unwrap();
    assert_eq!(crate::proxies::timeline_videos(&s, seq).without_proxy, vec![items[0]]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_project_naming_an_original_as_a_proxy_cannot_get_it_deleted() {
    let root = tmp_dir("proxy-hostile");
    let (a, b) = (root.join("a.mov"), root.join("b_Proxy.mov"));
    for path in [&a, &b] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    let (mut s, items, _) = session_with(&[&a, &b]);
    s.execute("media.attachProxies", json!({"item": items[0].0, "path": b.to_string_lossy(), "force": true})).unwrap();
    let r = s.execute("media.deleteProxies", json!({"items": [items[0].0]})).unwrap();
    assert_eq!((r["detached"].clone(), r["deleted"].clone()), (json!(1), json!(0)), "{r}");
    assert!(b.exists(), "another clip's own file is never deleted");
    assert!(s.execute("media.deleteProxies", json!({"items": [items[0].0]})).is_err(), "nothing left to delete");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn keeping_the_files_and_finding_them_again_without_encoding() {
    let root = tmp_dir("proxy-reuse");
    let (a, b) = (root.join("a.mov"), root.join("b.mov"));
    for path in [&a, &b] {
        make_movie(path, DemoScene::OceanSunset, W, H, 12);
    }
    // a take's sound recorded beside it under the same name must not get in the way
    let sound = root.join("a.wav");
    let samples = 4000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for field in [16u32, 0x0001_0001, 8000, 16000, 0x0010_0002] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    std::fs::write(&sound, wav).unwrap();
    let (mut s, items, _) = session_with(&[&a, &b]);
    let imported = s.execute("file.import", json!({"paths": [sound.to_string_lossy()]})).unwrap();
    assert_eq!(imported["items"].as_array().map(Vec::len), Some(1), "{imported}");
    s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    let made = (proxy_of(&s, items[0]).unwrap(), proxy_of(&s, items[1]).unwrap());
    s.execute("media.deleteProxies", json!({"items": [items[0].0, items[1].0], "files": false})).unwrap();
    assert!(std::path::Path::new(&made.0).is_file() && proxy_of(&s, items[0]).is_none());

    // b's file is cut short, as an interrupted run leaves it: it is encoded again, a's is attached as it is
    std::fs::write(&made.1, b"half a file").unwrap();
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_quarter", "wait": true})).unwrap();
    assert_eq!((r["reused"].clone(), r["outputs"].as_array().unwrap().len()), (json!(1), 1), "{r}");
    assert_eq!(proxy_of(&s, items[0]), Some(made.0.clone()));
    assert_ne!(proxy_of(&s, items[1]), Some(made.1), "the broken file is not used");
    // another size is asked for: a file of the wrong size is not reused
    s.execute("media.deleteProxies", json!({"items": [items[0].0], "files": false})).unwrap();
    let r = s.execute("sequence.createProxies", json!({"preset": "h264_half", "wait": true})).unwrap();
    assert_eq!(r["reused"], json!(0), "{r}");
    let _ = std::fs::remove_dir_all(&root);
}
