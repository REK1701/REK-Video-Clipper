//! Framing commands: the sequence's aspect-ratio bars and timeline timecode (`filmcraft_project::framing`).
//!
//! A sequence has one bar set: `framing.setBar` switches it on or off and changes its ratio and colour (a ratio and a
//! colour picked while it is off are kept), `framing.setVisible` is the eye of the Framing track, `framing.setTimecode`
//! the timeline timecode burn-in (a track of its own, with its own eye: `visible`), `framing.inspect` reads it all back (with the extent of the bars on the sequence's own
//! frame). Bars and timecode are drawn in the Program monitor and, unless `burnFraming` is false, into exports.

use serde_json::{Value, json};

use filmcraft_project::{Framing, TimecodePosition, framing as fr};

use crate::captions::parse_color;
use crate::commands::{CommandSpec, bad, bool_p, has_seq, str_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, run: Run, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled: has_seq, run, journal }
}

/// A ratio given as a number (`2.35`), text (`"2.35:1"`, `"16:9"`) or the name of a preset (`preset`).
fn ratio_param(cmd: &str, p: &Value) -> Result<Option<f32>> {
    if let Some(name) = str_p(p, "preset") {
        return fr::PRESETS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
            .map(|(_, r)| Some(*r))
            .or_else(|| fr::parse_ratio(name).map(Some))
            .ok_or_else(|| bad(cmd, format!("no preset or ratio \"{name}\"")));
    }
    match p.get("ratio") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(r) if r.is_finite() && r > 0.0 => Ok(Some(r as f32)),
            _ => Err(bad(cmd, "`ratio` must be a positive number")),
        },
        Some(Value::String(s)) => fr::parse_ratio(s).map(Some).ok_or_else(|| bad(cmd, format!("`ratio` \"{s}\" is not a ratio like 2.35, 2.35:1 or 16:9"))),
        Some(_) => Err(bad(cmd, "`ratio` is a number or text")),
    }
}

fn color_param(cmd: &str, p: &Value, key: &str) -> Result<Option<[u8; 4]>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_color(v).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` is a colour like \"#000000\", \"#00000080\" or [r, g, b, a]"))),
    }
}

fn describe(s: &Session) -> Result<Value> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let f = &q.framing;
    let e = f.extent(q.settings.width as f32 / q.settings.height.max(1) as f32);
    Ok(json!({
        "visible": f.visible,
        "timecodeVisible": f.timecode.visible,
        "bar": {"ratio": f.bar.ratio, "name": f.bar.name(), "enabled": f.bar.enabled, "color": f.bar.color},
        "timecode": f.timecode,
        "extent": {"vertical": e.vertical, "horizontal": e.horizontal},
        "presets": fr::PRESETS.iter().map(|(n, r)| json!({"name": n, "ratio": r})).collect::<Vec<_>>(),
        "colors": fr::COLORS.iter().map(|(n, c)| json!({"name": n, "color": c})).collect::<Vec<_>>(),
    }))
}

fn set_bar(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.setBar";
    let ratio = ratio_param(cmd, p)?;
    let color = color_param(cmd, p, "color")?;
    let enabled = bool_p(p, "enabled");
    if ratio.is_none() && color.is_none() && enabled.is_none() {
        return Err(bad(cmd, "pass `enabled`, `ratio` (or `preset`) and / or `color`"));
    }
    // dragging a colour or typing a ratio is one undo step; switching the bars on or off is its own
    let merge = enabled.is_none().then_some("framing.bar");
    s.edit_sequence_as("Framing Bars", merge, move |q, _, _| {
        let b = &mut q.framing.bar;
        if let Some(r) = ratio {
            b.ratio = fr::clamp_ratio(r);
        }
        if let Some(c) = color {
            b.color = c;
        }
        if let Some(e) = enabled {
            b.enabled = e;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn set_visible(s: &mut Session, p: &Value) -> Result<Value> {
    let now = s.active_sequence().map(|q| q.framing.visible).unwrap_or(true);
    let visible = bool_p(p, "visible").unwrap_or(!now);
    s.edit_sequence("Framing Visibility", move |q, _, _| {
        q.framing.visible = visible;
        Ok(())
    })?;
    Ok(json!({"visible": visible}))
}

fn position(cmd: &str, name: &str) -> Result<TimecodePosition> {
    Ok(match name {
        "topLeft" => TimecodePosition::TopLeft,
        "topCenter" => TimecodePosition::TopCenter,
        "topRight" => TimecodePosition::TopRight,
        "bottomLeft" => TimecodePosition::BottomLeft,
        "bottomCenter" => TimecodePosition::BottomCenter,
        "bottomRight" => TimecodePosition::BottomRight,
        o => return Err(bad(cmd, format!("unknown position `{o}` (topLeft, topCenter, topRight, bottomLeft, bottomCenter, bottomRight)"))),
    })
}

/// A finite number `key` of `p` brought into `lo..=hi`; an error when it is there but is not a number.
fn number_param(cmd: &str, p: &Value, key: &str, lo: f32, hi: f32) -> Result<Option<f32>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(|x| Some((x as f32).clamp(lo, hi))).ok_or_else(|| bad(cmd, format!("`{key}` is not a number"))),
    }
}

fn set_timecode(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.setTimecode";
    let pos = str_p(p, "position").map(|n| position(cmd, n)).transpose()?;
    let color = color_param(cmd, p, "color")?;
    let outline_color = color_param(cmd, p, "outlineColor")?;
    let (enabled, inside, background) = (bool_p(p, "enabled"), bool_p(p, "insideBars"), bool_p(p, "background"));
    let visible = bool_p(p, "visible");
    let font = str_p(p, "font").map(str::to_string);
    let size = number_param(cmd, p, "size", 6.0, 300.0)?;
    let outline = number_param(cmd, p, "outline", 0.0, 40.0)?;
    let offset = match p.get("offset") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = |i: usize| v.get(i).and_then(Value::as_f64).filter(|x| x.is_finite());
            match (n(0), n(1)) {
                (Some(x), Some(y)) => {
                    let m = fr::OverlayMotion::MAX_OFFSET as f64;
                    Some([x.clamp(-m, m) as f32, y.clamp(-m, m) as f32])
                }
                _ => return Err(bad(cmd, "`offset` is [across, down] as fractions of the frame")),
            }
        }
    };
    let scale = number_param(cmd, p, "scale", 1.0, fr::OverlayMotion::MAX_SCALE)?;
    let rotation = number_param(cmd, p, "rotation", -36000.0, 36000.0)?;
    let opacity = number_param(cmd, p, "opacity", 0.0, 100.0)?;
    let reset_motion = bool_p(p, "resetMotion").unwrap_or(false);
    // a drag of a number is one undo step; switching, picking a font or a place is its own
    let numbers_only = enabled.is_none()
        && visible.is_none()
        && pos.is_none()
        && inside.is_none()
        && background.is_none()
        && font.is_none()
        && color.is_none()
        && outline_color.is_none();
    let merge = numbers_only.then_some("framing.timecode");
    s.edit_sequence_as("Framing Timecode", merge, move |q, _, _| {
        let t = &mut q.framing.timecode;
        if let Some(v) = enabled {
            t.enabled = v;
        }
        if let Some(v) = visible {
            t.visible = v;
        }
        if let Some(v) = pos {
            t.position = v;
            // a corner picked from the list puts it there, not there plus an earlier move
            t.motion.offset = [0.0, 0.0];
        }
        if let Some(v) = inside {
            t.inside_bars = v;
        }
        if let Some(v) = size {
            t.size = v;
        }
        if let Some(c) = color {
            t.color = c;
        }
        if let Some(v) = background {
            t.background = v;
        }
        if let Some(f) = font {
            t.font = if f.trim().is_empty() { fr::TIMECODE_FONT.into() } else { f.trim().to_string() };
        }
        if let Some(v) = outline {
            t.outline = v;
        }
        if let Some(c) = outline_color {
            t.outline_color = c;
        }
        if reset_motion {
            t.motion = Default::default();
        }
        if let Some(v) = offset {
            t.motion.offset = v;
        }
        if let Some(v) = scale {
            t.motion.scale = v;
        }
        if let Some(v) = rotation {
            t.motion.rotation = v;
        }
        if let Some(v) = opacity {
            t.motion.opacity = v;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

/// The framing of the active sequence, or the default one when there is no sequence (UI helper).
pub fn framing_of(s: &Session) -> Framing {
    s.active_sequence().map(|q| q.framing.clone()).unwrap_or_default()
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec(
            "framing.setBar",
            "Framing Bars",
            &[],
            r##"{"enabled":bool?,"ratio":2.35|"2.35:1"|"16:9"?,"preset":"2.35:1"?,"color":"#rrggbb[aa]"|[r,g,b,a]?}"##,
            set_bar,
            true,
        ),
        spec("framing.setVisible", "Framing Track Visible", &["Sequence", "Framing"], r#"{"visible":bool? (omitted: toggle)}"#, set_visible, true),
        spec(
            "framing.setTimecode",
            "Framing Timecode",
            &[],
            r##"{"enabled":bool?,"visible":bool? (the eye of the Timecode track),"position":"topLeft|topCenter|topRight|bottomLeft|bottomCenter|bottomRight"?,"insideBars":bool?,"size":px at 1080 lines?,"color":"#rrggbb[aa]"?,"background":bool?,"font":name?,"outline":px?,"outlineColor":"#rrggbb[aa]"?,"offset":[across,down] as fractions of the frame?,"scale":percent?,"rotation":degrees?,"opacity":percent?,"resetMotion":bool?}"##,
            set_timecode,
            true,
        ),
        spec("framing.inspect", "Inspect Framing", &[], "{}", |s, _| describe(s), false),
    ]
}
