//! Framing commands: the sequence's aspect-ratio bars and timeline timecode (`filmcraft_project::framing`).
//!
//! `framing.addBar` / `framing.setBar` / `framing.removeBar` edit the bar sets, `framing.setVisible` is the eye of
//! the Framing track, `framing.setTimecode` the timeline timecode burn-in, `framing.inspect` reads it all back
//! (with the extent of the bars on the sequence's own frame). Bars and timecode are drawn in the Program monitor and,
//! unless `burnFraming` is false, into exports.

use serde_json::{Value, json};

use filmcraft_project::{Framing, TimecodePosition, framing as fr};

use crate::captions::parse_color;
use crate::commands::{CommandSpec, bad, bool_p, f64_p, has_seq, str_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, run: Run, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled: has_seq, run, journal }
}

/// A ratio given as a number (`2.35`) or text (`"2.35:1"`, `"16:9"`).
fn ratio_param(cmd: &str, p: &Value) -> Result<Option<f32>> {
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

fn bar_json(b: &fr::FramingBar) -> Value {
    json!({"id": b.id, "name": b.name, "ratio": b.ratio, "enabled": b.enabled, "color": b.color})
}

fn describe(s: &Session) -> Result<Value> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let f = &q.framing;
    let e = f.extent(q.settings.width as f32 / q.settings.height.max(1) as f32);
    Ok(json!({
        "visible": f.visible,
        "bars": f.bars.iter().map(bar_json).collect::<Vec<_>>(),
        "timecode": f.timecode,
        "extent": {"vertical": e.vertical, "horizontal": e.horizontal},
        "presets": fr::PRESETS.iter().map(|(n, r)| json!({"name": n, "ratio": r})).collect::<Vec<_>>(),
    }))
}

fn add_bar(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.addBar";
    let ratio = match (ratio_param(cmd, p)?, str_p(p, "preset")) {
        (Some(r), _) => r,
        (None, Some(name)) => fr::PRESETS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
            .map(|(_, r)| *r)
            .or_else(|| fr::parse_ratio(name))
            .ok_or_else(|| bad(cmd, format!("no preset or ratio \"{name}\"")))?,
        (None, None) => return Err(bad(cmd, "pass `ratio` (2.35, \"2.35:1\") or `preset`")),
    };
    let color = color_param(cmd, p, "color")?.unwrap_or([0, 0, 0, 255]);
    let name = str_p(p, "name").unwrap_or("").to_string();
    let id = s.edit_sequence("Add Framing Bar", move |q, _, _| Ok(q.framing.add(&name, ratio, color)))?;
    Ok(json!({"bar": id}))
}

fn bar_id(cmd: &str, p: &Value) -> Result<u32> {
    u64_p(p, "bar").and_then(|v| u32::try_from(v).ok()).ok_or_else(|| bad(cmd, "`bar` (the id from framing.inspect) is required"))
}

fn set_bar(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.setBar";
    let id = bar_id(cmd, p)?;
    let ratio = ratio_param(cmd, p)?;
    let color = color_param(cmd, p, "color")?;
    let enabled = bool_p(p, "enabled");
    let name = str_p(p, "name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    if s.active_sequence().is_none_or(|q| q.framing.bar(id).is_none()) {
        return Err(bad(cmd, format!("no framing bar {id}")));
    }
    // dragging a colour or typing a ratio is one undo step; switching a bar on or off is its own
    let merge = enabled.is_none().then(|| format!("framing.bar.{id}"));
    s.edit_sequence_as("Framing Bar", merge.as_deref(), move |q, _, _| {
        let Some(b) = q.framing.bar_mut(id) else { return Err(EngineError::Other(format!("no framing bar {id}"))) };
        if let Some(r) = ratio {
            // a name that was just the ratio follows it; one the user typed stays
            let followed = b.name == fr::ratio_name(b.ratio);
            b.ratio = fr::clamp_ratio(r);
            if followed {
                b.name = fr::ratio_name(b.ratio);
            }
        }
        if let Some(c) = color {
            b.color = c;
        }
        if let Some(e) = enabled {
            b.enabled = e;
        }
        if let Some(n) = name {
            b.name = n;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn remove_bar(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.removeBar";
    let id = bar_id(cmd, p)?;
    if s.active_sequence().is_none_or(|q| q.framing.bar(id).is_none()) {
        return Err(bad(cmd, format!("no framing bar {id}")));
    }
    s.edit_sequence("Remove Framing Bar", move |q, _, _| {
        q.framing.bars.retain(|b| b.id != id);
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

fn set_timecode(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "framing.setTimecode";
    let pos = str_p(p, "position").map(|n| position(cmd, n)).transpose()?;
    let color = color_param(cmd, p, "color")?;
    let (enabled, inside, background) = (bool_p(p, "enabled"), bool_p(p, "insideBars"), bool_p(p, "background"));
    let size = f64_p(p, "size").map(|v| v as f32);
    if size.is_some_and(|v| !v.is_finite()) {
        return Err(bad(cmd, "`size` is not a number"));
    }
    s.edit_sequence("Framing Timecode", move |q, _, _| {
        let t = &mut q.framing.timecode;
        if let Some(v) = enabled {
            t.enabled = v;
        }
        if let Some(v) = pos {
            t.position = v;
        }
        if let Some(v) = inside {
            t.inside_bars = v;
        }
        if let Some(v) = size {
            t.size = v.clamp(6.0, 300.0);
        }
        if let Some(c) = color {
            t.color = c;
        }
        if let Some(v) = background {
            t.background = v;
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
            "framing.addBar",
            "Add Framing Bar",
            &[],
            r##"{"ratio":2.35|"2.35:1"|"16:9"?,"preset":"2.35:1"?,"name":str?,"color":"#rrggbb[aa]"|[r,g,b,a]?=black}"##,
            add_bar,
            true,
        ),
        spec("framing.setBar", "Edit Framing Bar", &[], r##"{"bar":id,"enabled":bool?,"ratio":2.35?,"name":str?,"color":"#rrggbb[aa]"?}"##, set_bar, true),
        spec("framing.removeBar", "Remove Framing Bar", &[], r#"{"bar":id}"#, remove_bar, true),
        spec("framing.setVisible", "Framing Track Visible", &["Sequence", "Framing"], r#"{"visible":bool? (omitted: toggle)}"#, set_visible, true),
        spec(
            "framing.setTimecode",
            "Framing Timecode",
            &[],
            r##"{"enabled":bool?,"position":"topLeft|topCenter|topRight|bottomLeft|bottomCenter|bottomRight"?,"insideBars":bool?,"size":px at 1080 lines?,"color":"#rrggbb[aa]"?,"background":bool?}"##,
            set_timecode,
            true,
        ),
        spec("framing.inspect", "Inspect Framing", &[], "{}", |s, _| describe(s), false),
    ]
}
