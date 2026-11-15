//! Render previews end to end: render → green, edit → stale, undo → green, save/open keeps them,
//! delete, audio previews, playback frames from previews.

use std::sync::Arc;

use filmcraft_media::Generator;
use filmcraft_media::generators::GeneratorSource;
use filmcraft_project::{ClipId, Label, ParamValue, SequenceSettings, TrackKind, find_effect};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};
use serde_json::{Value, json};

use crate::Session;
use crate::previews::BarState;

fn tmp(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("filmcraft-previews-test-{name}-{}-{nanos}", std::process::id()))
}

/// A 64×36 24 fps sequence: V1 = matte with Tint (0..24) + plain matte (24..48), A1 = tone (0..48).
fn session(name: &str) -> (Session, ClipId) {
    session_with(name, Generator::ColorMatte { color: [0.2, 0.5, 0.8, 1.0] })
}

/// [`session`] with `video` in place of the matte on V1.
fn session_with(name: &str, video: Generator) -> (Session, ClipId) {
    let mut s = Session::default();
    s.previews.set_dir(Some(tmp(name)));
    let r = FrameRate::FPS_24;
    let mut p = (*s.project).clone();
    let matte = crate::demo::add_generator(&mut p, &s.media, GeneratorSource::new(video, 64, 36, r, Tick(10 * TICKS_PER_SECOND)), "Matte", Label::Iris, None);
    let tone = crate::demo::add_generator(
        &mut p,
        &s.media,
        GeneratorSource::new(Generator::Tone { hz: 440.0, db: -12.0 }, 0, 0, r, Tick(10 * TICKS_PER_SECOND)),
        "Tone",
        Label::Iris,
        None,
    );
    let seq = p.new_sequence("Seq", SequenceSettings { width: 64, height: 36, frame_rate: r, ..Default::default() }, 2, 1, None);
    let mut a = p.make_track_item(matte, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, r.tick_of(24)), r).unwrap();
    let mut b = p.make_track_item(matte, TrackKind::Video, r.tick_of(24), TimeRange::new(r.tick_of(24), r.tick_of(24)), r).unwrap();
    let au = p.make_track_item(tone, TrackKind::Audio, Tick::ZERO, TimeRange::new(Tick::ZERO, r.tick_of(48)), r).unwrap();
    for e in a.effects.iter_mut().chain(b.effects.iter_mut()) {
        filmcraft_project::resolve_auto_points(e, (64, 36), (64, 36));
    }
    a.effects.push(find_effect("tint").unwrap().instance());
    let a_id = a.id;
    let q = p.sequence_mut(seq).unwrap();
    q.video_tracks[0].items = vec![a, b];
    q.audio_tracks[0].items = vec![au];
    s.project = Arc::new(p);
    s.state.active_sequence = Some(seq);
    s.state.open_sequences = vec![seq];
    (s, a_id)
}

fn states(s: &Session) -> Vec<String> {
    let v = crate::previews::bar_json(s).unwrap();
    v["segments"].as_array().unwrap().iter().map(|g| g["state"].as_str().unwrap().to_string()).collect()
}

fn job_ok(s: &Session, v: &Value) {
    let id = v["job"].as_u64().expect("a job was started");
    let j = s.jobs.iter().find(|j| j.id == id).unwrap().to_json();
    assert!(j["finished"].as_bool().unwrap(), "{j}");
    assert!(j["result"].get("error").is_none(), "{j}");
}

#[test]
fn render_turns_green_edit_invalidates_and_undo_restores() {
    let (mut s, a) = session("undo");
    assert_eq!(states(&s), vec!["yellow", "none"]);
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    assert_eq!(v["segments"], 1, "only the segment with an effect");
    job_ok(&s, &v);
    assert_eq!(states(&s), vec!["green", "none"]);
    assert_eq!(s.previews.count(), 1);
    // playback reads preview frames for the rendered segment only
    let seq = s.state.active_sequence.unwrap();
    let f = s.previews.frame(&s.media, &s.project, seq, 5, 1.0).expect("preview frame");
    assert_eq!((f.width, f.height), (64, 36));
    assert!(s.previews.frame(&s.media, &s.project, seq, 30, 1.0).is_none());
    // the preview frame matches the live render closely (ProRes 10-bit)
    let live = filmcraft_render::render_sequence(
        &s.project,
        seq,
        FrameRate::FPS_24.tick_of(5),
        Default::default(),
        &s.media.provider(s.project.clone(), s.services.clone()),
    );
    let live = live.over_black_rgba8();
    let prev = f.to_rgba8();
    let diff = live.iter().zip(&prev).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
    assert!(diff <= 4, "preview differs from live render by {diff}");
    // edit the effect → stale
    s.edit_sequence("Tint", |q, _, _| {
        let (_, it) = q.find_item_mut(a).unwrap();
        it.effect_mut("tint").unwrap().params.values_mut().find(|p| matches!(p.value, ParamValue::Float(_))).unwrap().value = ParamValue::Float(30.0);
        Ok(())
    })
    .unwrap();
    assert_eq!(states(&s), vec!["yellow", "none"]);
    // undo → the old content hash → green again
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(states(&s), vec!["green", "none"]);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(states(&s), vec!["yellow", "none"]);
    s.execute("edit.undo", json!({})).unwrap();
    // nothing left to render
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    assert!(v["job"].is_null());
    // Render In to Out also renders the no-bar segment
    let v = s.execute("sequence.renderInToOut", json!({"wait": true})).unwrap();
    assert_eq!(v["segments"], 1);
    assert_eq!(states(&s), vec!["green", "green"]);
    let bar = s.previews.bar(&s.project, s.state.active_sequence.unwrap());
    assert_eq!(bar.len(), 1, "adjacent green spans merge in the drawn bar");
    assert_eq!(bar[0].state, BarState::Green);
    // Delete Render Files In to Out (In/Out around the second clip only)
    s.edit_sequence("marks", |q, _, _| {
        q.mark_in = Some(FrameRate::FPS_24.tick_of(30));
        q.mark_out = Some(FrameRate::FPS_24.tick_of(40));
        Ok(())
    })
    .unwrap();
    s.execute("sequence.deleteRenderFilesInToOut", json!({})).unwrap();
    assert_eq!(states(&s), vec!["green", "none"]);
    s.execute("sequence.deleteRenderFiles", json!({})).unwrap();
    assert_eq!(states(&s), vec!["yellow", "none"]);
    assert_eq!(s.previews.count(), 0);
    assert!(!s.is_enabled("sequence.deleteRenderFiles"), "disabled with no files");
    let _ = std::fs::remove_dir_all(s.previews.dir().unwrap());
}

fn max_diff(a: &[u8], b: &[u8]) -> i32 {
    a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap()
}

fn set_marks(s: &mut Session, marks: Option<(i64, i64)>) {
    let r = FrameRate::FPS_24;
    s.edit_sequence("marks", |q, _, _| {
        q.mark_in = marks.map(|m| r.tick_of(m.0));
        q.mark_out = marks.map(|m| r.tick_of(m.1));
        Ok(())
    })
    .unwrap();
}

/// Render-bar spans as (first frame, end frame, state).
fn spans(s: &Session) -> Vec<(i64, i64, BarState)> {
    let r = FrameRate::FPS_24;
    s.previews.bar(&s.project, s.state.active_sequence.unwrap()).iter().map(|b| (r.frame_at(b.start), r.frame_at(b.end), b.state)).collect()
}

/// #424: Render Effects In to Out renders the frames between In and Out, not every segment that
/// In/Out touches; a later render fills only the gaps, and Delete Render Files In to Out removes
/// only the files holding marked frames.
#[test]
fn render_in_to_out_renders_only_the_marked_frames() {
    use BarState::{Green, None as NoBar, Yellow};
    let (mut s, _) = session_with("range", Generator::CountingLeader);
    let seq = s.state.active_sequence.unwrap();
    set_marks(&mut s, Some((6, 11)));
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    job_ok(&s, &v);
    assert_eq!(v["frames"], 6, "frames 6..=11, not the whole 24-frame segment: {v}");
    assert_eq!(spans(&s), vec![(0, 6, Yellow), (6, 12, Green), (12, 24, Yellow), (24, 48, NoBar)]);
    assert_eq!(states(&s), vec!["yellow", "none"], "a partly rendered segment is not green");
    assert_eq!(crate::previews::bar_json(&s).unwrap()["segments"][0]["renderedFrames"], 6);
    for f in [5, 12, 30] {
        assert!(s.previews.frame(&s.media, &s.project, seq, f, 1.0).is_none(), "frame {f} has no preview");
    }
    // the preview's frames line up with the sequence (the leader changes from frame to frame)
    let live = |s: &Session, f: i64| {
        filmcraft_render::render_sequence(
            &s.project,
            seq,
            FrameRate::FPS_24.tick_of(f),
            Default::default(),
            &s.media.provider(s.project.clone(), s.services.clone()),
        )
        .over_black_rgba8()
    };
    let prev = s.previews.frame(&s.media, &s.project, seq, 9, 1.0).expect("frame 9 has a preview").to_rgba8();
    assert!(max_diff(&live(&s, 9), &live(&s, 3)) > 16, "the test needs frames that differ");
    let d = max_diff(&live(&s, 9), &prev);
    assert!(d <= 4, "preview of frame 9 differs from the live frame 9 by {d}");
    // the files survive re-indexing the folder (as on reopening the project)
    s.previews.set_dir(s.previews.dir());
    assert_eq!(spans(&s)[1], (6, 12, Green));
    // In/Out over the whole sequence: only the two gaps around the part are rendered
    set_marks(&mut s, None);
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    job_ok(&s, &v);
    assert_eq!((v["segments"].as_i64(), v["frames"].as_i64()), (Some(2), Some(18)), "{v}");
    assert_eq!(states(&s), vec!["green", "none"]);
    assert_eq!(s.previews.count(), 3);
    let prev = s.previews.frame(&s.media, &s.project, seq, 20, 1.0).expect("frame 20 has a preview").to_rgba8();
    assert!(max_diff(&live(&s, 20), &prev) <= 4);
    // Delete Render Files In to Out keeps the parts outside In/Out
    set_marks(&mut s, Some((7, 8)));
    let v = s.execute("sequence.deleteRenderFilesInToOut", json!({})).unwrap();
    assert_eq!(v["deleted"], 1);
    assert_eq!(spans(&s), vec![(0, 6, Green), (6, 12, Yellow), (12, 24, Green), (24, 48, NoBar)]);
    let _ = std::fs::remove_dir_all(s.previews.dir().unwrap());
}

#[test]
fn previews_survive_save_and_open() {
    let (mut s, _) = session("save");
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    job_ok(&s, &v);
    let folder = tmp("save-project");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Film.fcproj").to_string_lossy().to_string();
    s.execute("file.save", json!({"path": path})).unwrap();
    // the unsaved project's previews moved next to the project
    assert_eq!(s.previews.dir().unwrap(), folder.join("Preview Files").join("Film"));
    assert_eq!(states(&s), vec!["green", "none"]);
    let mut t = Session::default();
    t.execute("file.open", json!({"path": path})).unwrap();
    assert_eq!(states(&t), vec!["green", "none"], "hashes are stable across save/load");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn saving_without_previews_creates_no_previews_folder() {
    // #2343: a project with nothing rendered leaves only the file it was asked to write
    let mut s = Session::default();
    let folder = tmp("save-empty");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Film.fcproj").to_string_lossy().to_string();
    s.execute("file.save", json!({"path": path})).unwrap();
    assert_eq!(s.previews.dir().unwrap(), folder.join("Preview Files").join("Film"));
    assert!(!folder.join("Preview Files").exists());
    // the first render creates it
    let (mut r, _) = session("save-empty-render");
    r.execute("file.save", json!({"path": path})).unwrap();
    assert!(!folder.join("Preview Files").exists());
    let v = r.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    job_ok(&r, &v);
    assert!(folder.join("Preview Files").join("Film").is_dir());
    assert_eq!(states(&r), vec!["green", "none"]);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn render_selection_and_audio_previews() {
    let (mut s, a) = session("sel");
    s.state.selection = vec![a];
    let v = s.execute("sequence.renderSelection", json!({"wait": true})).unwrap();
    assert_eq!(v["segments"], 1);
    job_ok(&s, &v);
    // audio: the preview mix equals the live mix
    let seq = s.state.active_sequence.unwrap();
    let provider = s.media.provider(s.project.clone(), s.services.clone());
    let q = s.project.sequence(seq).unwrap();
    let live = filmcraft_render::audio::mix_sequence(&s.project, q, 1000, 30_000, &provider);
    let v = s.execute("sequence.renderAudio", json!({"wait": true})).unwrap();
    job_ok(&s, &v);
    assert!(s.previews.audio_segments(&s.project, seq).iter().all(|g| s.previews.has_audio(&g.hash)));
    let mixed = s.previews.mix(&s.project, seq, 1000, 30_000, &provider);
    for c in 0..2 {
        for (x, y) in live.channels[c].iter().zip(&mixed.channels[c]) {
            assert!((x - y).abs() < 1e-6);
        }
    }
    assert!(mixed.channels[0].iter().any(|x| x.abs() > 0.05), "tone is audible");
    // muting the track changes the audio hash: the preview no longer applies
    s.edit_sequence("mute", |q, _, _| {
        q.audio_tracks[0].muted = true;
        Ok(())
    })
    .unwrap();
    assert!(!s.previews.audio_segments(&s.project, seq).iter().any(|g| s.previews.has_audio(&g.hash)));
    let _ = std::fs::remove_dir_all(s.previews.dir().unwrap());
}

#[test]
fn render_commands_are_registered_like_premiere() {
    let f = |id| crate::commands::find(id).unwrap();
    assert_eq!(f("sequence.renderEffectsInToOut").shortcut, Some("Enter"));
    for id in [
        "sequence.renderEffectsInToOut",
        "sequence.renderInToOut",
        "sequence.renderSelection",
        "sequence.renderAudio",
        "sequence.deleteRenderFiles",
        "sequence.deleteRenderFilesInToOut",
    ] {
        assert_eq!(f(id).menu, &["Sequence"]);
    }
}

#[test]
fn float_wav_round_trip() {
    let x: Vec<f32> = (0..200).map(|i| (i as f32 * 0.1).sin()).collect();
    assert_eq!(crate::previews::read_wav_f32(&crate::previews::write_wav_f32(&x, 48_000)).unwrap(), x);
}

#[test]
fn bar_state_serializes_lowercase() {
    assert_eq!(serde_json::to_value(BarState::Green).unwrap(), json!("green"));
}

/// #2185: preview files are read in place, never whole. Rendered previews still play from their
/// files, and a file only a whole-file reader could open is refused rather than loaded.
#[test]
fn preview_files_are_streamed_not_read_whole() {
    let (mut s, _) = session("stream");
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    job_ok(&s, &v);
    let seq = s.state.active_sequence.unwrap();
    assert!(s.previews.frame(&s.media, &s.project, seq, 5, 1.0).is_some(), "a rendered frame plays from its file");
    // a still image opens only from its whole bytes: as a preview file it is not opened
    let dir = s.previews.dir().unwrap();
    let png = dir.join("still.png");
    // a 1×1 PNG
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84,
        120, 218, 99, 100, 96, 248, 95, 15, 0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    std::fs::write(&png, PNG).unwrap();
    assert!(s.media.open_bytes("still.png", PNG.into()).is_ok(), "the image opens from its bytes");
    // (the web, without a file reader, still reads preview files whole)
    if cfg!(any(unix, windows)) {
        assert!(crate::previews::open_preview_file(&s.media, "still.png", &png).is_none());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_render_plan_says_how_far_each_stretch_has_got() {
    use crate::previews::RenderPlan;
    let rate = FrameRate::new(30, 1);
    let plan = RenderPlan { job: 1, rate, spans: vec![(0, 30), (100, 60)] };
    let at = |done| plan.progress(done).iter().map(|(_, made, len)| (*made, *len)).collect::<Vec<_>>();
    assert_eq!(at(0), [(0, 30), (0, 60)]);
    assert_eq!(at(45), [(30, 30), (15, 60)]);
    assert_eq!(at(1000), [(30, 30), (60, 60)], "more than all is all");
    let spans = plan.progress(0);
    assert_eq!(spans[1].0.start, rate.tick_of(100));
}

/// Opens the user's saved project (read-only: previews go to a scratch folder) and renders a preview of its Rolling Shutter
/// sequence, then asks the store for a frame as playback would. Prints what happened.
#[test]
#[ignore = "reads a local project"]
fn rolling_shutter_preview_probe() {
    let path = r"G:\REK Video Clipper Test\Project Files\Premiere import Test Project.fcproj";
    if !std::path::Path::new(path).exists() {
        return;
    }
    let mut s = Session::default();
    s.execute("file.open", json!({"path": path})).unwrap();
    let scratch = tmp("rs-probe");
    s.previews.set_dir(Some(scratch.clone()));
    let seqs: Vec<(u64, String)> = s.project.items.values().filter(|i| i.as_sequence().is_some()).map(|i| (i.id.0, i.name.clone())).collect();
    println!("SEQS {seqs:?}");
    let Some((id, name)) = seqs.iter().find(|(_, n)| n.to_lowercase().contains("rolling")).cloned() else { return };
    s.execute("sequence.open", json!({"item": id})).unwrap();
    let q = s.project.sequence(filmcraft_project::ItemId(id)).unwrap().clone();
    let first = q.video_tracks.iter().flat_map(|t| t.items.iter()).min_by_key(|c| c.start).cloned().unwrap();
    let rate = q.settings.frame_rate;
    println!(
        "SEQ {name}: {}x{} @ {}, first clip {} at {:.2}s len {:.2}s effects {:?}",
        q.settings.width,
        q.settings.height,
        rate.as_f64(),
        first.name,
        first.start.seconds(),
        first.duration.seconds(),
        first.effects.iter().map(|e| e.effect.clone()).collect::<Vec<_>>()
    );
    let a = first.start.seconds() + 0.2;
    s.execute("markers.markIn", json!({"seconds": a})).unwrap();
    s.execute("markers.markOut", json!({"seconds": a + 0.5})).unwrap();
    let t0 = std::time::Instant::now();
    let v = s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    println!("RENDER took {:?}: {v}", t0.elapsed());
    for e in std::fs::read_dir(&scratch).into_iter().flatten().flatten() {
        println!("FILE {} {}", e.file_name().to_string_lossy(), e.metadata().map(|m| m.len()).unwrap_or(0));
    }
    let pool = s.media.clone();
    let frame = rate.frame_at(Tick::from_seconds_f64(a + 0.1));
    let t1 = std::time::Instant::now();
    let f = s.previews.frame(&pool, &s.project, filmcraft_project::ItemId(id), frame, 1.0);
    println!("PLAYBACK FRAME from preview: {} in {:?}", f.is_some(), t1.elapsed());
    let t2 = std::time::Instant::now();
    let f2 = s.previews.frame(&pool, &s.project, filmcraft_project::ItemId(id), frame + 1, 1.0);
    println!("NEXT FRAME: {} in {:?}", f2.is_some(), t2.elapsed());
    // does the preview hold the effect? compare with the same frame rendered live (effect on) and with the effect switched off
    if let Some(pf) = f {
        let provider = s.media.provider(s.project.clone(), s.services.clone());
        let at = Tick::from_seconds_f64(a + 0.1);
        let live = filmcraft_render::render_sequence_rgba8(
            &s.project,
            filmcraft_project::ItemId(id),
            at,
            filmcraft_render::RenderOptions { scale: 1.0, ..Default::default() },
            &provider,
        );
        let prev = pf.to_rgba8();
        // what the monitor's CPU path does with a preview frame before it can show it
        let t3 = std::time::Instant::now();
        let lin = filmcraft_render::Image { w: pf.width as usize, h: pf.height as usize, px: pf.to_linear_f32() };
        let t_lin = t3.elapsed();
        let t4 = std::time::Instant::now();
        let half = lin.transformed(pf.width as usize / 2, pf.height as usize / 2, &filmcraft_geom::Affine::scale(0.5, 0.5));
        let t_scale = t4.elapsed();
        let t5 = std::time::Instant::now();
        let _rgba = half.over_black_with_alpha_rgba8();
        println!("MONITOR PATH: to_linear_f32 {:?}, scale to half {:?}, to rgba8 {:?}", t_lin, t_scale, t5.elapsed());
        let diff = |x: &[u8], y: &[u8]| {
            x.iter().zip(y).map(|(a, b)| (i32::from(*a) - i32::from(*b)).unsigned_abs() as u64).sum::<u64>() as f64 / x.len().max(1) as f64
        };
        println!("LIVE {}x{} PREVIEW {}x{} mean abs diff preview vs live {:.3}", live.0, live.1, pf.width, pf.height, diff(&live.2, &prev));
        let mut off = (*s.project).clone();
        for it in off.sequence_mut(filmcraft_project::ItemId(id)).into_iter() {
            for t in it.all_tracks_mut() {
                for c in &mut t.items {
                    for e in &mut c.effects {
                        if e.effect == "rolling_shutter" {
                            e.enabled = false;
                        }
                    }
                }
            }
        }
        let off = std::sync::Arc::new(off);
        let provider2 = s.media.provider(off.clone(), s.services.clone());
        let plain = filmcraft_render::render_sequence_rgba8(
            &off,
            filmcraft_project::ItemId(id),
            at,
            filmcraft_render::RenderOptions { scale: 1.0, ..Default::default() },
            &provider2,
        );
        println!("preview vs effect-off {:.3}; live vs effect-off {:.3}", diff(&plain.2, &prev), diff(&plain.2, &live.2));
    }
}

#[test]
fn previews_of_large_sequences_are_rendered_at_hd_size() {
    use crate::previews::preview_scale;
    assert_eq!(preview_scale(1920, 1080), 1.0);
    assert_eq!(preview_scale(1280, 720), 1.0);
    assert_eq!(preview_scale(3840, 2160), 0.5);
    assert_eq!(preview_scale(7680, 4320), 0.25);
    // a tall frame fits by its height
    assert_eq!(preview_scale(1080, 3840), 0.28125);
    assert_eq!(preview_scale(0, 0), 1.0);

    // and a rendered preview of a 4K sequence is a half-size file that still plays
    let mut s = Session::default();
    let dir = tmp("hd-preview");
    s.previews.set_dir(Some(dir.clone()));
    let r = FrameRate::FPS_24;
    let mut p = (*s.project).clone();
    let matte = crate::demo::add_generator(
        &mut p,
        &s.media,
        GeneratorSource::new(Generator::ColorMatte { color: [0.2, 0.5, 0.8, 1.0] }, 3840, 2160, r, Tick(10 * TICKS_PER_SECOND)),
        "Matte",
        Label::Iris,
        None,
    );
    let seq = p.new_sequence("Seq4K", SequenceSettings { width: 3840, height: 2160, frame_rate: r, ..Default::default() }, 1, 0, None);
    let range = TimeRange { start: Tick::ZERO, duration: r.tick_of(4) };
    let ti = p.make_track_item(matte, TrackKind::Video, Tick::ZERO, range, r).unwrap();
    let mut ti = ti;
    ti.effects.push(find_effect("gaussian_blur").unwrap().instance());
    p.sequence_mut(seq).unwrap().video_tracks[0].items.push(ti);
    s.project = Arc::new(p);
    s.execute("sequence.open", json!({"item": seq.0})).unwrap();
    s.execute("markers.markIn", json!({"seconds": 0.0})).unwrap();
    s.execute("markers.markOut", json!({"seconds": 0.1})).unwrap();
    s.execute("sequence.renderEffectsInToOut", json!({"wait": true})).unwrap();
    let f = s.previews.frame(&s.media.clone(), &s.project, seq, 1, 1.0).expect("the preview plays");
    assert_eq!((f.width, f.height), (1920, 1080));
    let _ = std::fs::remove_dir_all(dir);
}

/// Renders frames of the rolling-credits title imported from the user's Title Import project and reports how much is drawn.
#[test]
#[ignore = "reads a local project"]
fn rolling_credits_render_probe() {
    for min_layers in [1usize, 5] {
        let path = r"G:\REK Video Clipper Test\Project Files\Title Import test.prproj";
        let Ok(bytes) = std::fs::read(path) else { return };
        let (imp, _) = filmcraft_interchange::import(&bytes, filmcraft_interchange::Format::Prproj, None).unwrap();
        let project = Arc::new(imp.project);
        for sid in &imp.sequences {
            let seq = project.sequence(*sid).unwrap();
            for t in &seq.video_tracks {
                for c in &t.items {
                    let layers = c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).count();
                    if layers < min_layers {
                        continue;
                    }
                    let provider = |_id: filmcraft_project::ItemId| -> Option<filmcraft_media::SharedSource> { None };
                    for frac in [0.0, 0.25, 0.5, 0.9] {
                        let at = Tick(c.start.0 + (c.duration.0 as f64 * frac) as i64 + 1);
                        let (w, h, px) = filmcraft_render::render_sequence_rgba8(
                            &project,
                            *sid,
                            at,
                            filmcraft_render::RenderOptions { scale: 0.25, ..Default::default() },
                            &provider,
                        );
                        let lit = px.as_chunks::<4>().0.iter().filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 60).count();
                        println!("ROLLPROBE {} layers at {:.0}%: {w}x{h}, {:.2}% of pixels lit", layers, frac * 100.0, lit as f64 * 100.0 / (w * h) as f64);
                    }
                    // the first layers' text and position at the middle of the clip
                    for e in c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).take(3) {
                        let mid = e.params.get("position").map(|p| format!("{:?}", p.value_at(Tick(c.duration.0 / 2)))).unwrap_or_default();
                        println!(
                            "ROLLPROBE layer pos@mid {mid} size {:?} text {:?}",
                            e.params.get("size").map(|p| &p.value),
                            e.params.get("text").map(|p| format!("{:?}", p.value).chars().take(40).collect::<String>())
                        );
                    }
                    return;
                }
            }
        }
    }
}

#[test]
#[ignore = "reads a local project"]
fn rolling_credits_variants_probe() {
    let path = r"G:\REK Video Clipper Test\Project Files\Title Import test.prproj";
    let Ok(bytes) = std::fs::read(path) else { return };
    let (imp, _) = filmcraft_interchange::import(&bytes, filmcraft_interchange::Format::Prproj, None).unwrap();
    let provider = |_id: filmcraft_project::ItemId| -> Option<filmcraft_media::SharedSource> { None };
    for variant in ["as imported", "no position keyframes", "no leading", "first layer only", "no stroke/shadow"] {
        let mut p = imp.project.clone();
        let mut target = None;
        for sid in &imp.sequences {
            let Some(seq) = p.sequence_mut(*sid) else { continue };
            for t in seq.all_tracks_mut() {
                for c in &mut t.items {
                    let layers = c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).count();
                    if layers < 5 {
                        continue;
                    }
                    match variant {
                        "no position keyframes" => c.effects.iter_mut().filter(|e| filmcraft_project::graphic::is_layer(e)).for_each(|e| {
                            if let Some(pos) = e.params.get_mut("position") {
                                pos.keyframes.clear();
                            }
                        }),
                        "no leading" => c.effects.iter_mut().filter(|e| filmcraft_project::graphic::is_layer(e)).for_each(|e| {
                            e.params.remove("leading");
                        }),
                        "first layer only" => {
                            let mut seen = false;
                            c.effects.retain(|e| !filmcraft_project::graphic::is_layer(e) || !std::mem::replace(&mut seen, true));
                        }
                        "no stroke/shadow" => c.effects.iter_mut().filter(|e| filmcraft_project::graphic::is_layer(e)).for_each(|e| {
                            for k in ["stroke", "stroke2", "shadow"] {
                                e.params.remove(k);
                            }
                        }),
                        _ => {}
                    }
                    target = Some((*sid, c.start));
                }
            }
        }
        let Some((sid, start)) = target else { return };
        let at = Tick(start.0 + 3 * TICKS_PER_SECOND);
        let (w, h, px) = filmcraft_render::render_sequence_rgba8(&p, sid, at, filmcraft_render::RenderOptions { scale: 0.25, ..Default::default() }, &provider);
        let lit = px.as_chunks::<4>().0.iter().filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 60).count();
        println!("VARIANT {variant}: {:.2}% lit at 3 s", lit as f64 * 100.0 / (w * h) as f64);
    }
}

#[test]
#[ignore = "reads a local project"]
fn rolling_credits_eval_probe() {
    let path = r"G:\REK Video Clipper Test\Project Files\Title Import test.prproj";
    let Ok(bytes) = std::fs::read(path) else { return };
    let (imp, _) = filmcraft_interchange::import(&bytes, filmcraft_interchange::Format::Prproj, None).unwrap();
    for sid in &imp.sequences {
        for t in &imp.project.sequence(*sid).unwrap().video_tracks {
            for c in &t.items {
                let layers: Vec<_> = c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).collect();
                if layers.len() < 5 {
                    continue;
                }
                let e = layers[0];
                let p = e.params.get("position").unwrap();
                println!("EVAL clip source_in {:.2}s speed {} dur {:.1}s", c.source_in.seconds(), c.speed, c.duration.seconds());
                println!(
                    "EVAL keyframes {:?}",
                    p.keyframes.iter().map(|k| (k.time.0, format!("{:?}", k.value), format!("{:?}", k.interp))).collect::<Vec<_>>()
                );
                for secs in [0.0, 3.0, 20.0] {
                    let t = Tick::from_seconds_f64(secs);
                    let spec = filmcraft_project::graphic::eval_layer(e, t, (3840, 2160)).unwrap();
                    println!(
                        "EVAL t={secs}: value_at {:?} spec.position {:?} enabled {} opacity {}",
                        p.value_at(t),
                        spec.transform.position,
                        spec.enabled,
                        spec.transform.opacity
                    );
                }
                return;
            }
        }
    }
}
