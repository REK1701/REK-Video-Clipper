//! The main window remembers where it was: size, position (so which monitor) and maximized, saved as it
//! changes and when it is closed, restored at the next start.
//!
//! The record is `<data dir>/window.json`, in physical pixels with the scale it was taken at. A position that
//! is no longer on any connected monitor (unplugged, resolution changed) is dropped and the window opens at
//! the system's default place, with its size kept but never larger than the screen. A run with its own
//! `--data-dir` (the private test runs) has its own record, so it leaves the user's window alone.

use filmcraft_platform::displays::WorkArea;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FILE: &str = "window.json";
/// The window never opens smaller than this (points), as `native_options` also demands.
const MIN_POINTS: [f32; 2] = [900.0, 560.0];
/// How much of the window has to be on a monitor for the saved position to count as visible (pixels).
const VISIBLE_PX: [f32; 2] = [160.0, 80.0];
/// A change has to hold this long before it is written, so dragging does not write on every frame.
const SETTLE: Duration = Duration::from_secs(1);

/// The window as last seen: outer top-left and inner size of the normal (not maximized) window, in physical
/// pixels, the pixels per point they were measured at, and whether it was maximized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub scale: f32,
    pub maximized: bool,
}

/// What to start the window with, and what to check it against once it exists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// Inner size and outer position in points at the saved scale; the window layer may read them at another
    /// scale, which [`Tracker`] corrects once the window exists.
    pub size_points: [f32; 2],
    pub pos_points: Option<[f32; 2]>,
    pub maximized: bool,
    /// The same in physical pixels: what the window should end up as.
    pub size_px: [f32; 2],
    pub pos_px: Option<[f32; 2]>,
}

pub fn load(dir: &Path) -> Option<Saved> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()?;
    let n = |k: &str, i: usize| v.get(k)?.get(i)?.as_f64().filter(|x| x.is_finite()).map(|x| x as f32);
    let scale = v.get("scale")?.as_f64().filter(|s| s.is_finite())? as f32;
    Some(Saved { pos: [n("pos", 0)?, n("pos", 1)?], size: [n("size", 0)?, n("size", 1)?], scale, maximized: v.get("maximized")?.as_bool()? })
}

pub fn save(dir: &Path, s: &Saved) -> std::io::Result<()> {
    let body = json!({"pos": s.pos, "size": s.size, "scale": s.scale, "maximized": s.maximized});
    std::fs::create_dir_all(dir)?;
    // whole file or nothing: a crash in the middle leaves the previous one
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, body.to_string())?;
    std::fs::rename(&tmp, dir.join(FILE))
}

/// The placement to open with for what was saved, given the monitors (empty when they are not known).
pub fn fit(saved: &Saved, areas: &[WorkArea]) -> Placement {
    let scale = if saved.scale.is_finite() { saved.scale.clamp(0.5, 4.0) } else { 1.0 };
    let min = [MIN_POINTS[0] * scale, MIN_POINTS[1] * scale];
    let mut size = [saved.size[0].max(min[0]), saved.size[1].max(min[1])];
    let mut pos = Some(saved.pos).filter(|p| p.iter().all(|v| v.is_finite() && v.abs() < 32_000.0));
    if !areas.is_empty() {
        let rect = pos.map(|p| (p[0], p[1], size[0], size[1]));
        let overlap = |a: &WorkArea| {
            let (x, y, w, h) = rect?;
            let ox = (x + w).min((a.x + a.width) as f32) - x.max(a.x as f32);
            let oy = (y + h).min((a.y + a.height) as f32) - y.max(a.y as f32);
            (ox >= VISIBLE_PX[0] && oy >= VISIBLE_PX[1]).then_some(ox * oy)
        };
        // the monitor the window is mostly on, else (it is on none) the main one at the default place
        let home = areas.iter().filter_map(|a| overlap(a).map(|o| (o, a))).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, a)| a);
        if home.is_none() {
            pos = None;
        }
        let area = home.or(areas.first());
        if let Some(a) = area {
            size = [size[0].min(a.width as f32).max(min[0].min(a.width as f32)), size[1].min(a.height as f32).max(min[1].min(a.height as f32))];
        }
    }
    let pts = |v: [f32; 2]| [v[0] / scale, v[1] / scale];
    Placement { size_points: pts(size), pos_points: pos.map(pts), maximized: saved.maximized, size_px: size, pos_px: pos }
}

/// Watches the window each frame: writes its geometry when it settles and when it is closed, and, in the
/// first moments, moves it onto the saved place if the window layer put it somewhere else (another scale on
/// the monitor it opened on).
pub struct Tracker {
    dir: std::path::PathBuf,
    inner: Mutex<State>,
}

struct State {
    want: Option<Placement>,
    fixes: u8,
    normal: Option<([f32; 2], [f32; 2])>,
    latest: Option<Saved>,
    changed: Instant,
    written: Option<Saved>,
}

impl Tracker {
    pub fn new(dir: std::path::PathBuf, placement: Option<Placement>, written: Option<Saved>) -> Self {
        let state = State { want: placement, fixes: 0, normal: None, latest: None, changed: Instant::now(), written };
        Self { dir, inner: Mutex::new(state) }
    }

    /// One call per frame, at the end of the pass.
    pub fn frame(&self, ctx: &egui::Context) {
        let mut st = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (info, closing) = ctx.input(|i| (i.viewport().clone(), i.viewport().close_requested()));
        if info.minimized == Some(true) || info.fullscreen == Some(true) {
            return;
        }
        let (Some(outer), Some(inner)) = (info.outer_rect, info.inner_rect) else { return };
        let scale = info.native_pixels_per_point.unwrap_or_else(|| ctx.pixels_per_point());
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        let maximized = info.maximized == Some(true);
        let at = |p: egui::Pos2| [p.x * scale, p.y * scale];
        if !maximized {
            st.normal = Some((at(outer.min), [inner.width() * scale, inner.height() * scale]));
            if let Some(want) = st.want {
                if ctx.cumulative_frame_nr() > 60 || st.fixes >= 2 || want.maximized {
                    st.want = None;
                } else {
                    let (pos, size) = st.normal.unwrap_or_default();
                    let off = |a: f32, b: f32| (a - b).abs() > 6.0;
                    let wrong_size = want.size_px.iter().zip(size).any(|(a, b)| off(*a, b));
                    let wrong_pos = want.pos_px.is_some_and(|p| p.iter().zip(pos).any(|(a, b)| off(*a, b)));
                    if wrong_size {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(want.size_px[0] / scale, want.size_px[1] / scale)));
                    }
                    if let (true, Some(p)) = (wrong_pos, want.pos_px) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(p[0] / scale, p[1] / scale)));
                    }
                    if wrong_size || wrong_pos {
                        st.fixes += 1;
                    } else {
                        st.want = None;
                    }
                }
            }
        }
        let Some((pos, size)) = st.normal else { return };
        let now = Saved { pos, size, scale, maximized };
        if st.latest != Some(now) {
            st.latest = Some(now);
            st.changed = Instant::now();
        }
        if st.written == Some(now) {
            return;
        }
        if closing || st.changed.elapsed() >= SETTLE {
            match save(&self.dir, &now) {
                Ok(()) => st.written = Some(now),
                Err(e) => log::warn!("window position not saved: {e}"),
            }
        } else {
            ctx.request_repaint_after(SETTLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, w: i32, h: i32) -> WorkArea {
        WorkArea { x, y, width: w, height: h }
    }

    fn saved(pos: [f32; 2], size: [f32; 2]) -> Saved {
        Saved { pos, size, scale: 1.0, maximized: false }
    }

    #[test]
    fn a_saved_window_round_trips_through_its_file() {
        let dir = std::env::temp_dir().join(format!("rek-window-{}", std::process::id()));
        let s = Saved { pos: [-1800.0, 40.0], size: [1500.0, 900.0], scale: 1.5, maximized: true };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir), Some(s));
        std::fs::write(dir.join(FILE), "{ not json").unwrap();
        assert_eq!(load(&dir), None, "a damaged file is no record, not a crash");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_window_on_a_second_monitor_comes_back_there() {
        let areas = [area(0, 0, 1920, 1040), area(1920, 0, 2560, 1400)];
        let p = fit(&saved([2200.0, 100.0], [1600.0, 980.0]), &areas);
        assert_eq!(p.pos_px, Some([2200.0, 100.0]));
        assert_eq!(p.size_px, [1600.0, 980.0]);
    }

    #[test]
    fn a_window_left_on_a_monitor_that_is_gone_opens_at_the_default_place_and_fits_the_screen() {
        let p = fit(&saved([2200.0, 100.0], [3000.0, 1600.0]), &[area(0, 0, 1920, 1040)]);
        assert_eq!(p.pos_px, None);
        assert_eq!(p.size_px, [1920.0, 1040.0]);
    }

    #[test]
    fn a_window_to_the_left_of_the_main_monitor_counts_when_a_monitor_is_there() {
        let areas = [area(0, 0, 1920, 1040), area(-1920, 0, 1920, 1080)];
        assert_eq!(fit(&saved([-1500.0, 60.0], [1200.0, 800.0]), &areas).pos_px, Some([-1500.0, 60.0]));
        // only a sliver of the window still shows: not enough to count
        assert_eq!(fit(&saved([1850.0, 60.0], [1200.0, 800.0]), &[area(0, 0, 1920, 1040)]).pos_px, None);
    }

    #[test]
    fn unknown_monitors_keep_a_sane_position_and_drop_nonsense() {
        assert_eq!(fit(&saved([300.0, 200.0], [1200.0, 800.0]), &[]).pos_px, Some([300.0, 200.0]));
        assert_eq!(fit(&saved([f32::NAN, 0.0], [1200.0, 800.0]), &[]).pos_px, None);
        assert_eq!(fit(&saved([1.0e9, 0.0], [1200.0, 800.0]), &[]).pos_px, None);
    }

    #[test]
    fn the_size_is_never_below_the_minimum_and_points_follow_the_saved_scale() {
        let s = Saved { pos: [0.0, 0.0], size: [10.0, 10.0], scale: 2.0, maximized: false };
        let p = fit(&s, &[]);
        assert_eq!(p.size_px, [1800.0, 1120.0]);
        assert_eq!(p.size_points, [900.0, 560.0]);
    }
}
