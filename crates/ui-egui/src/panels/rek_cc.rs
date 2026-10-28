//! Embedded subtitles and closed captions in the Source and Program monitors: a "CC" button next to
//! each monitor's settings wrench turns them on and off (right-click it to choose the track), and
//! the line spoken at the playhead is drawn over the picture.
//!
//! The first click on "CC" for a video whose captions have not been read yet reads them (a
//! background job: text subtitle tracks take a moment, closed captions in the video stream take as
//! long as it takes to decode the video) and keeps them in the project (`rek.captions.set`), where
//! they also become the video's transcript when it has none.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{Align2, Color32, Rect, Sense, pos2, vec2};
use filmcraft_project::ItemId;
use filmcraft_time::Tick;
use rek_clipper::{paths, subs};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::monitor::Which;
use crate::theme::Tokens;

enum Msg {
    Scanned(u64, Result<Vec<subs::TrackInfo>, String>),
    Read(u64, Which, Result<Vec<Value>, String>),
}

#[derive(Clone)]
enum Scan {
    Looking,
    Found(Vec<subs::TrackInfo>),
}

/// State of the caption buttons and overlays (lives in `RekUi::cc`).
#[derive(Default)]
pub struct CcUi {
    scans: HashMap<u64, Scan>,
    chan: Option<(Sender<Msg>, Receiver<Msg>)>,
    reading: Option<(u64, Arc<AtomicBool>)>,
    pub source_on: bool,
    pub program_on: bool,
    /// The track chosen for each media item (index into its kept tracks).
    track: HashMap<u64, usize>,
}

impl CcUi {
    fn sender(&mut self) -> Sender<Msg> {
        if self.chan.is_none() {
            self.chan = Some(channel());
        }
        self.chan.as_ref().map(|c| c.0.clone()).unwrap_or_else(|| channel().0)
    }
    pub fn flag(&mut self, w: Which) -> &mut bool {
        if w == Which::Source { &mut self.source_on } else { &mut self.program_on }
    }
}

/// The media item whose captions a monitor shows, and the media time at its playhead: the Source
/// clip, or the video clip on top at the Program playhead.
fn shown(app: &FilmcraftApp, w: Which) -> Option<(ItemId, Tick)> {
    match w {
        Which::Source => {
            let item = app.session.state.source_item?;
            let (root, _, _) = app.session.project.resolve_media(item)?;
            Some((root, app.session.state.source_playhead))
        }
        Which::Program => {
            let q = app.session.active_sequence()?;
            let t = app.session.playhead();
            let it = q.video_tracks.iter().rev().filter(|tr| tr.enabled).find_map(|tr| tr.item_at(t).filter(|i| i.enabled))?;
            let (root, _, _) = app.session.project.resolve_media(it.item)?;
            Some((root, it.source_time_at(t)))
        }
    }
}

/// Called every frame: collect the workers' answers and look into the videos on screen.
pub fn update(app: &mut FilmcraftApp, ctx: &egui::Context) {
    // answers
    let mut msgs = Vec::new();
    if let Some((_, rx)) = app.rek.cc.chan.as_ref() {
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
    }
    for m in msgs {
        match m {
            Msg::Scanned(id, r) => {
                app.rek.cc.scans.insert(id, Scan::Found(r.unwrap_or_default()));
            }
            Msg::Read(id, w, r) => {
                app.rek.cc.reading = None;
                match r {
                    Ok(tracks) => match app.session.execute("rek.captions.set", json!({"item": id, "tracks": tracks, "transcript": true})) {
                        Ok(_) => {
                            *app.rek.cc.flag(w) = true;
                            app.ui.status = "Embedded captions read. Use the CC button on the monitor to turn them on or off.".into();
                        }
                        Err(e) => app.ui.status = e.to_string(),
                    },
                    Err(e) if e == "cancelled" => {}
                    Err(e) => app.ui.status = format!("Could not read the captions: {e}"),
                }
            }
        }
    }
    if app.rek.cc.reading.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    // look into the videos the monitors show (once each)
    for w in [Which::Source, Which::Program] {
        let Some((root, _)) = shown(app, w) else { continue };
        if app.rek.cc.scans.contains_key(&root.0) || app.session.project.source_captions.contains_key(&root) {
            continue;
        }
        let Some((_, path, _)) = crate::panels::rek_cc::media_file(app, root) else { continue };
        app.rek.cc.scans.insert(root.0, Scan::Looking);
        let tx = app.rek.cc.sender();
        let ffprobe = paths::ffprobe();
        std::thread::spawn(move || {
            let r = match ffprobe {
                Some(p) => std::panic::catch_unwind(|| subs::probe(&p, std::path::Path::new(&path))).unwrap_or_else(|_| Err("probe crashed".into())),
                None => Err("ffprobe is missing".into()),
            };
            let _ = tx.send(Msg::Scanned(root.0, r));
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }
}

/// (item, file path, name) of a media item that is a file on disk.
fn media_file(app: &FilmcraftApp, root: ItemId) -> Option<(ItemId, String, String)> {
    let (_, path, name) = filmcraft_engine::proxies::media_path(&app.session.project, root)?;
    let file = app.session.media.follow(&path).ok()?;
    Some((root, file, name))
}

fn start_reading(app: &mut FilmcraftApp, root: ItemId, w: Which) {
    let Some(Scan::Found(tracks)) = app.rek.cc.scans.get(&root.0).cloned() else { return };
    let Some((_, file, _)) = media_file(app, root) else { return };
    let (Some(ffmpeg), true) = (paths::ffmpeg(), app.rek.cc.reading.is_none()) else { return };
    let cancel = Arc::new(AtomicBool::new(false));
    app.rek.cc.reading = Some((root.0, cancel.clone()));
    app.ui.status = "Reading the embedded captions...".into();
    let tx = app.rek.cc.sender();
    std::thread::spawn(move || {
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Vec<Value>, String> {
            let mut out = Vec::new();
            for t in tracks.iter().filter(|t| t.readable()) {
                let cues = subs::extract(&ffmpeg, std::path::Path::new(&file), t, &cancel)?;
                let cues: Vec<Value> = cues.iter().map(|c| json!({"start": c.start, "end": c.end, "text": c.text})).collect();
                if !cues.is_empty() {
                    out.push(json!({"label": t.label(), "language": t.language, "kind": t.kind, "cues": cues}));
                }
            }
            if out.is_empty() { Err("the captions in this video are empty".into()) } else { Ok(out) }
        }));
        let _ = tx.send(Msg::Read(root.0, w, run.unwrap_or_else(|_| Err("reading the captions crashed".into()))));
    });
}

/// The CC button of a monitor, in `r`.
pub fn button(app: &mut FilmcraftApp, ui: &mut egui::Ui, r: Rect, w: Which, prefix: &str) {
    let t = app.tokens;
    let Some((root, _)) = shown(app, w) else { return };
    let kept = app.session.project.source_captions.get(&root).cloned();
    let scan = app.rek.cc.scans.get(&root.0).cloned();
    let reading = app.rek.cc.reading.as_ref().is_some_and(|(id, _)| *id == root.0);
    let has_text = matches!(&scan, Some(Scan::Found(ts)) if ts.iter().any(|x| x.readable()));
    let usable = kept.is_some() || has_text;
    let resp = ui.interact(r, egui::Id::unique((prefix, "cc")), if usable { Sense::click() } else { Sense::hover() });
    let on = *app.rek.cc.flag(w) && kept.is_some();
    let fill = if !usable {
        Color32::TRANSPARENT
    } else if on {
        t.go_fill
    } else if resp.hovered() {
        t.btn_fill_hover
    } else {
        t.btn_fill
    };
    ui.painter().rect_filled(r, r.height() / 2.0, fill);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, if reading { "..." } else { "CC" }, Tokens::ui(11.0), if usable { t.btn_text } else { t.text_faint });
    app.auto.add(&format!("{prefix}.cc"), r, "Embedded captions");
    let tip = if reading {
        "Reading the captions...".to_string()
    } else if let Some(k) = &kept {
        format!(
            "Embedded captions: {} (click to turn {}; right-click to choose a track)",
            k.tracks.get(app.rek.cc.track.get(&root.0).copied().unwrap_or(0)).map_or("", |x| x.label.as_str()),
            if on { "off" } else { "on" }
        )
    } else if has_text {
        "This video has embedded captions: click to read them and show them here".to_string()
    } else if matches!(scan, Some(Scan::Looking)) {
        "Looking for embedded captions...".to_string()
    } else {
        "This video has no embedded subtitles or closed captions".to_string()
    };
    let resp = resp.on_hover_text(tip);
    if resp.clicked() && !reading {
        if kept.is_some() {
            let f = app.rek.cc.flag(w);
            *f = !*f;
        } else {
            start_reading(app, root, w);
        }
    }
    if let Some(k) = kept {
        egui::Popup::context_menu(&resp).show(|ui| {
            let cur = app.rek.cc.track.get(&root.0).copied().unwrap_or(0);
            if ui.selectable_label(!on, "Off").clicked() {
                *app.rek.cc.flag(w) = false;
                ui.close();
            }
            for (i, tr) in k.tracks.iter().enumerate() {
                if ui.selectable_label(on && i == cur, &tr.label).clicked() {
                    app.rek.cc.track.insert(root.0, i);
                    *app.rek.cc.flag(w) = true;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Forget these captions").clicked() {
                let _ = app.session.execute("rek.captions.clear", json!({"item": root.0}));
                app.rek.cc.scans.remove(&root.0);
                ui.close();
            }
        });
    }
}

/// The caption line at the monitor's playhead, over the picture `pic`.
pub fn overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, pic: Rect, w: Which) {
    if !*app.rek.cc.flag(w) {
        return;
    }
    let Some((root, mt)) = shown(app, w) else { return };
    let Some(k) = app.session.project.source_captions.get(&root) else { return };
    let idx = app.rek.cc.track.get(&root.0).copied().unwrap_or(0).min(k.tracks.len().saturating_sub(1));
    let Some(cue) = k.tracks.get(idx).and_then(|tr| tr.cue_at(mt)) else { return };
    let size = (pic.height() * 0.05).clamp(11.0, 44.0);
    let p = ui.painter().with_clip_rect(pic);
    let galley = p.layout(cue.text.clone(), egui::FontId::proportional(size), Color32::WHITE, pic.width() * 0.88);
    let box_rect =
        Rect::from_center_size(pos2(pic.center().x, pic.max.y - pic.height() * 0.08 - galley.size().y / 2.0), galley.size() + vec2(size * 0.8, size * 0.4));
    p.rect_filled(box_rect, 4.0, Color32::from_black_alpha(170));
    p.galley(box_rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
}
