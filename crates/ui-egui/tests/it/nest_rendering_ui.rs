//! Headless UI test of how nested sequences are shown in the Timeline: the waveform on a nest's
//! sound clip.

use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_engine::project::ItemId;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new() -> Self {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let (tx, rx) = channel();
        let app = FilmcraftApp::new(s).with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
        let mut d = Driver { harness, tx };
        d.frames(4);
        d
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            // the control channel's clicks and keys enter through the input hook
            let ctx = self.harness.ctx.clone();
            let mut raw = std::mem::take(self.harness.input_mut());
            eframe::App::raw_input_hook(self.harness.state_mut(), &ctx, &mut raw);
            *self.harness.input_mut() = raw;
            self.harness.step();
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                return v;
            }
        }
        panic!("no reply to {method} {params}");
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        let v = self.call(method, params.clone());
        assert_eq!(v["ok"], json!(true), "{method} {params} failed: {v}");
        v["result"].clone()
    }

    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.ok("engine.execute", json!({"command": command, "params": params}))
    }

    fn app(&mut self) -> &mut FilmcraftApp {
        self.harness.state_mut()
    }
}

impl Driver {
    /// The cached waveform peaks of `item`, once `ready` accepts them (they are made in the
    /// background; drawing the Timeline asks for them), for at most two minutes of wall-clock time.
    fn peaks_when(&mut self, item: u64, ready: impl Fn(&[(f32, f32)]) -> bool) -> Vec<(f32, f32)> {
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 120 {
            self.frames(1);
            let got = self.app().tl.peaks.lock().unwrap().get(&(ItemId(item), 0)).cloned();
            if let Some(p) = got.filter(|p| ready(p)) {
                return p.to_vec();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no waveform for item {item} that passes the check");
    }
}

fn loudest(peaks: &[(f32, f32)]) -> f32 {
    peaks.iter().fold(0.0, |m, (lo, hi)| m.max(lo.abs()).max(hi.abs()))
}

/// Premiere draws a waveform on the sound clip of a nest. Here it is the nested sequence's mix,
/// made in the background and made again when the sequence's sound changes.
#[test]
fn the_sound_clip_of_a_nest_gets_a_waveform_of_its_sequence() {
    let mut d = Driver::new();
    let outer = d.app().session.state.active_sequence.unwrap().0;
    let clip = d.app().session.active_sequence().unwrap().video_tracks[0].items[1].clone();
    d.exec("timeline.select", json!({"clips": [clip.id.0]}));
    let nested = d.exec("clip.nest", json!({"name": "Inner"}))["sequence"].as_u64().unwrap();
    // one peak per 256 samples at 48 kHz, for the nest's whole length, and not silent
    let peaks = d.peaks_when(nested, |p| !p.is_empty());
    let want = (clip.duration.seconds() * 48_000.0 / 256.0) as usize;
    assert!(peaks.len().abs_diff(want) <= 2, "{} peaks for {want}", peaks.len());
    assert!(loudest(&peaks) > 0.01, "the demo footage has sound");
    // turn the clip inside the nest off: the waveform follows
    d.exec("sequence.open", json!({"item": nested}));
    let sound = d.app().session.active_sequence().unwrap().audio_tracks[0].items[0].id.0;
    d.exec("timeline.select", json!({"clips": [sound]}));
    d.exec("clip.enable", json!({}));
    d.exec("sequence.open", json!({"item": outer}));
    let quiet = d.peaks_when(nested, |p| loudest(p) < 0.001);
    assert_eq!(quiet.len(), peaks.len());
}

impl Driver {
    /// The per-channel peaks of `item`, once `ready` accepts the lanes (made in the background).
    fn lanes_when(&mut self, item: u64, ready: impl Fn(&[Vec<(f32, f32)>]) -> bool) -> Vec<Vec<(f32, f32)>> {
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 120 {
            self.frames(1);
            let got = self.app().tl.peaks_ch.lock().unwrap().get(&(ItemId(item), 0)).cloned();
            if let Some(l) = got.filter(|l| ready(l)) {
                return l.to_vec();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no lanes for item {item} that pass the check");
    }
}

/// A nest shows what is in it, channel by channel, as a stereo file does: a lane for the left of its mix and one for the
/// right. (It used to show the left alone, whatever the right held.)
#[test]
fn the_waveform_of_a_nest_has_a_lane_for_each_channel_of_its_mix() {
    let mut d = Driver::new();
    let outer = d.app().session.state.active_sequence.unwrap().0;
    let clip = d.app().session.active_sequence().unwrap().video_tracks[0].items[1].clone();
    d.exec("timeline.select", json!({"clips": [clip.id.0]}));
    let nested = d.exec("clip.nest", json!({"name": "Inner"}))["sequence"].as_u64().unwrap();
    let lanes = d.lanes_when(nested, |l| l.len() == 2 && l.iter().all(|x| !x.is_empty()));
    assert_eq!(lanes[0].len(), lanes[1].len(), "the same length of picture for each");
    assert!(loudest(&lanes[0]) > 0.01 && loudest(&lanes[1]) > 0.01, "the demo clip plays on both sides");
    // pan its sound hard right inside the nest: the left lane goes quiet and the right keeps the sound
    d.exec("sequence.open", json!({"item": nested}));
    let sound = d.app().session.active_sequence().unwrap().audio_tracks[0].items[0].id.0;
    d.exec("effects.setParam", json!({"clip": sound, "effect": "panner", "param": "balance", "value": 100.0}));
    d.exec("sequence.open", json!({"item": outer}));
    let panned = d.lanes_when(nested, |l| l.len() == 2 && loudest(&l[0]) < 0.001);
    assert!(loudest(&panned[1]) > 0.01, "the right lane keeps the sound: {}", loudest(&panned[1]));
    // and what the single-lane places show (the loudest of both) is the right side too
    let combined = d.peaks_when(nested, |p| loudest(p) > 0.01);
    assert_eq!(combined.len(), panned[1].len());
}

/// The waveform of a nest is kept in the Media Cache, and its making is a job the status bar shows, finished when the waveform is.
#[test]
fn the_waveform_of_a_nest_is_cached_and_shown_as_a_job_in_the_status_bar() {
    let data = std::env::temp_dir().join(format!("rek-nest-wave-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let mut d = Driver::new();
    d.app().session.prefs_path = Some(data.join("preferences.json"));
    let clip = d.app().session.active_sequence().unwrap().video_tracks[0].items[1].clone();
    d.exec("timeline.select", json!({"clips": [clip.id.0]}));
    let nested = d.exec("clip.nest", json!({"name": "Inner"}))["sequence"].as_u64().unwrap();
    let made = d.peaks_when(nested, |p| !p.is_empty());
    // a file in the Media Cache's Peaks folder
    let peaks_dir = data.join("Media Cache").join("Peaks");
    let t0 = std::time::Instant::now();
    while std::fs::read_dir(&peaks_dir).map_or(0, |r| r.count()) == 0 && t0.elapsed().as_secs() < 120 {
        d.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let names: Vec<_> = std::fs::read_dir(&peaks_dir).map(|r| r.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert_eq!(names.len(), 1, "one peak file, for the nest: {names:?}");
    // the job: named for what it does, counted in audio, and over once nothing is waiting
    let job = loop {
        d.frames(1);
        let job = d.app().session.jobs.iter().find(|j| j.label == "Building waveform cache").cloned().expect("the waveform job");
        if job.progress.finished.load(std::sync::atomic::Ordering::Relaxed) || t0.elapsed().as_secs() > 120 {
            break job;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let pending = d.app().tl.peaks_pending_keys();
    assert!(job.progress.finished.load(std::sync::atomic::Ordering::Relaxed), "finished; still pending: {pending:?}");
    assert!(job.result.lock().unwrap().is_some(), "the job list calls it over");
    let (done, total) = (job.progress.done.load(std::sync::atomic::Ordering::Relaxed), job.progress.total.load(std::sync::atomic::Ordering::Relaxed));
    assert!(total > 0 && done == total, "{done} of {total}");
    // forget the peaks in memory (a project opened again): they come back from the file
    d.app().tl.reset_media_caches();
    let again = d.peaks_when(nested, |p| !p.is_empty());
    assert_eq!(again.len(), made.len());
    assert!((loudest(&again) - loudest(&made)).abs() < 0.01, "the same peaks from disk");
    let _ = std::fs::remove_dir_all(&data);
}
