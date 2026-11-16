//! Transition presets: a named set of a transition's settings (angle, easing, plateaus…), shown in Effect Controls as a
//! grid of thumbnails you can scrub, and applied to a transition on the timeline.
//!
//! - **Built-in** presets are authored here ([`builtin_presets`]; eleven for Designer Wipe, grouped by the angle of the wipe).
//! - **User** presets are saved from a transition's current settings and persist in `<data dir>/transition-presets.json`.
//! - A preset holds only parameter values (by id, in the JSON shape `sequence.setTransition` takes), never the transition's
//!   length, alignment or Reverse: applying one changes how a transition looks, not where it sits.
//!
//! Commands: `transitionPresets.list`, `transitionPresets.save`, `transitionPresets.apply` (undoable, through
//! `sequence.setTransition`), `transitionPresets.delete`.

use std::path::{Path, PathBuf};

use filmcraft_project::TransitionId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::commands::{CommandSpec, always, bad, has_seq, str_p};
use crate::{EngineError, Result, Session};

const FILE_FORMAT: &str = "filmcraft.transition-presets";
const LIBRARY_FILE: &str = "transition-presets.json";
/// Where a user's own presets go unless they say otherwise.
pub const USER_GROUP: &str = "My Presets";
const MAX_USER_PRESETS: usize = 500;

/// One saved look of a transition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionPreset {
    pub name: String,
    /// The heading it is listed under (for the built-in ones, the direction of the wipe).
    pub group: String,
    /// The transition effect id it belongs to (`designer_wipe`).
    pub effect: String,
    /// Parameter values by id.
    pub params: Map<String, Value>,
    #[serde(skip)]
    pub builtin: bool,
}

#[derive(Serialize, Deserialize)]
struct LibraryFile {
    format: String,
    version: u32,
    presets: Vec<TransitionPreset>,
}

/// The built-in presets plus the user's, which are kept in the data directory.
#[derive(Default)]
pub struct TransitionPresetLibrary {
    pub user: Vec<TransitionPreset>,
    /// Bumped whenever the user presets change (thumbnails are cached by it).
    pub revision: u64,
    dir: Option<PathBuf>,
    load_failed: bool,
}

impl TransitionPresetLibrary {
    /// Persist user presets in `data_dir` and load the ones already there.
    pub fn set_dir(&mut self, data_dir: &Path) {
        self.dir = Some(data_dir.to_path_buf());
        let path = data_dir.join(LIBRARY_FILE);
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<LibraryFile>(&bytes) {
                Ok(f) if f.format == FILE_FORMAT && f.version <= 1 => self.user = f.presets.into_iter().take(MAX_USER_PRESETS).collect(),
                _ => {
                    log::warn!("{}: unreadable transition presets; kept on disk and not overwritten", path.display());
                    self.load_failed = true;
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn persist(&mut self) -> std::result::Result<(), String> {
        if self.load_failed {
            return Err("refusing to overwrite the transition presets file that failed to load".into());
        }
        self.revision = self.revision.wrapping_add(1);
        let Some(d) = &self.dir else { return Ok(()) };
        let _ = std::fs::create_dir_all(d);
        let f = LibraryFile { format: FILE_FORMAT.into(), version: 1, presets: self.user.clone() };
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
        filmcraft_format::atomic_write(&d.join(LIBRARY_FILE), &bytes).map_err(|e| e.to_string())
    }

    /// Built-in presets then the user's, optionally only those of one transition.
    pub fn all(&self, effect: Option<&str>) -> Vec<TransitionPreset> {
        builtin_presets().into_iter().chain(self.user.iter().cloned()).filter(|p| effect.is_none_or(|e| p.effect == e)).collect()
    }

    pub fn find(&self, effect: &str, name: &str) -> Option<TransitionPreset> {
        self.all(Some(effect)).into_iter().find(|p| p.name == name)
    }
}

// Colours are display-encoded RGBA, as `sequence.setTransition` takes them.
const WARM: [f32; 4] = [1.0, 0.6, 0.25, 1.0];
const WHITE_HOT: [f32; 4] = [1.0, 0.97, 0.9, 1.0];
const COOL: [f32; 4] = [0.75, 0.88, 1.0, 1.0];
const MAGENTA: [f32; 4] = [1.0, 0.25, 0.7, 1.0];
const CYAN: [f32; 4] = [0.2, 0.9, 1.0, 1.0];
const EMBER: [f32; 4] = [1.0, 0.32, 0.12, 1.0];
const AMBER: [f32; 4] = [1.0, 0.75, 0.3, 1.0];
const FLASH: [f32; 4] = [0.94, 0.93, 0.92, 1.0];

/// Easing choices of Designer Wipe: 0 Linear, 1 Ease In, 2 Ease Out, 3 Ease In-Out, 4 Smooth.
#[allow(clippy::too_many_arguments)]
fn designer(
    name: &str,
    group: &str,
    angle: f64,
    easing: u32,
    plateaus: f64,
    depth: f64,
    feather: f64,
    streaks: f64,
    push: f64,
    light: [f32; 4],
    leak: f64,
    glow: f64,
    glow_amount: f64,
    seed: f64,
) -> TransitionPreset {
    let params = json!({
        "angle": angle, "easing": easing, "plateaus": plateaus, "plateau_depth": depth, "feather": feather, "streaks": streaks,
        "push": push, "light_color": light, "leak_amount": leak, "glow": glow, "glow_amount": glow_amount, "seed": seed,
    });
    TransitionPreset {
        name: name.into(),
        group: group.into(),
        effect: "designer_wipe".into(),
        params: params.as_object().cloned().unwrap_or_default(),
        builtin: true,
    }
}

/// Eleven Designer Wipe looks by direction: from a clean single-edge sweep to stepped, streaked and burning ones, and the
/// FlashPoint pair (a very soft, streaked flash: In sweeps up the frame, Out sweeps back down).
pub fn builtin_presets() -> Vec<TransitionPreset> {
    const H: &str = "Horizontal (90° / 270°)";
    const V: &str = "Vertical (0° / 180°)";
    const D: &str = "Diagonal (45° / 135° / 315°)";
    vec![
        //        name               group angle ease plat depth feather streak push light       leak glow gl% seed
        designer("Clean Sweep", H, 90.0, 4, 1.0, 0.0, 60.0, 40.0, 0.0, WHITE_HOT, 0.0, 30.0, 25.0, 1.0),
        designer("Staircase Streak", H, 90.0, 3, 8.0, 100.0, 120.0, 300.0, 90.0, WARM, 60.0, 70.0, 40.0, 3.0),
        designer("Whip Pan", H, 270.0, 1, 1.0, 0.0, 40.0, 700.0, 400.0, WHITE_HOT, 20.0, 40.0, 30.0, 5.0),
        designer("Rising Haze", V, 0.0, 4, 1.0, 0.0, 420.0, 150.0, 40.0, AMBER, 50.0, 160.0, 50.0, 2.0),
        designer("Venetian Drop", V, 180.0, 2, 16.0, 70.0, 80.0, 260.0, 120.0, COOL, 30.0, 60.0, 35.0, 8.0),
        designer("Curtain Fall", V, 180.0, 3, 3.0, 100.0, 220.0, 400.0, 200.0, MAGENTA, 70.0, 100.0, 50.0, 4.0),
        designer("FlashPoint In", V, 0.0, 0, 1.0, 0.0, 1515.0, 1000.0, 180.0, FLASH, 22.5, 107.0, 0.0, 0.0),
        designer("FlashPoint Out", V, 180.0, 0, 1.0, 0.0, 1515.0, 450.0, 180.0, FLASH, 10.0, 0.0, 0.0, 0.0),
        designer("Diagonal Flash", D, 45.0, 3, 1.0, 0.0, 30.0, 900.0, 0.0, WHITE_HOT, 100.0, 120.0, 90.0, 6.0),
        designer("Neon Shards", D, 135.0, 0, 6.0, 100.0, 50.0, 180.0, 60.0, CYAN, 80.0, 140.0, 70.0, 9.0),
        designer("Sunset Burn", D, 315.0, 4, 2.0, 60.0, 500.0, 350.0, 150.0, EMBER, 100.0, 200.0, 60.0, 7.0),
    ]
}

pub fn commands() -> Vec<CommandSpec> {
    let spec = |id, label, params, enabled, run, journal| CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal };
    vec![
        spec("transitionPresets.list", "List Transition Presets", r#"{"effect":str?}"#, always, list, false),
        spec("transitionPresets.save", "Save Transition Preset", r#"{"transition":id,"name":str,"group":str?}"#, has_seq, save, true),
        spec("transitionPresets.apply", "Apply Transition Preset", r#"{"transition":id,"preset":str}"#, has_seq, apply, true),
        spec("transitionPresets.delete", "Delete Transition Preset", r#"{"effect":str,"name":str}"#, always, delete, true),
    ]
}

fn preset_json(p: &TransitionPreset) -> Value {
    json!({"name": p.name, "group": p.group, "effect": p.effect, "builtin": p.builtin, "params": p.params})
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    Ok(Value::Array(s.transition_presets.all(str_p(p, "effect")).iter().map(preset_json).collect()))
}

/// The transition `id` of the active sequence: its effect id and its settings as JSON.
fn current(s: &Session, id: u64, cmd: &str) -> Result<(String, Map<String, Value>)> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let tid = TransitionId(id);
    let x = q.all_tracks().find_map(|t| t.transitions.iter().find(|x| x.id == tid)).ok_or_else(|| bad(cmd, format!("no transition {id}")))?;
    let def = x.effect.def().ok_or_else(|| bad(cmd, "unknown transition"))?;
    let mut params = Map::new();
    for pd in &def.params {
        let v = x.effect.params.get(pd.id).map_or(&pd.default, |p| &p.value);
        params.insert(pd.id.to_string(), crate::commands::param_value_to_json(v));
    }
    Ok((x.effect.effect.clone(), params))
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "transitionPresets.save";
    let id = p.get("transition").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "need `transition`"))?;
    let name =
        str_p(p, "name").map(str::trim).filter(|n| !n.is_empty() && n.chars().count() <= 80).ok_or_else(|| bad(CMD, "need a `name` of 1–80 characters"))?;
    let group = str_p(p, "group").map(str::trim).filter(|g| !g.is_empty() && g.chars().count() <= 80).unwrap_or(USER_GROUP);
    let (effect, params) = current(s, id, CMD)?;
    if builtin_presets().iter().any(|b| b.effect == effect && b.name == name) {
        return Err(bad(CMD, format!("`{name}` is a built-in preset; choose another name")));
    }
    let preset = TransitionPreset { name: name.into(), group: group.into(), effect: effect.clone(), params, builtin: false };
    let user = &mut s.transition_presets.user;
    if let Some(old) = user.iter_mut().find(|x| x.effect == effect && x.name == name) {
        *old = preset;
    } else if user.len() >= MAX_USER_PRESETS {
        return Err(bad(CMD, "too many saved transition presets"));
    } else {
        user.push(preset);
    }
    s.transition_presets.persist().map_err(EngineError::Other)?;
    Ok(json!({"name": name, "group": group}))
}

fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "transitionPresets.apply";
    let id = p.get("transition").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "need `transition`"))?;
    let name = str_p(p, "preset").ok_or_else(|| bad(CMD, "need `preset`"))?;
    let (effect, _) = current(s, id, CMD)?;
    let preset = s.transition_presets.find(&effect, name).ok_or_else(|| bad(CMD, format!("no preset `{name}` for this transition")))?;
    // from the transition's defaults, so a preset made before a setting existed still gives a complete look
    s.execute("sequence.setTransition", json!({"transition": id, "reset": true, "params": preset.params}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "transitionPresets.delete";
    let effect = str_p(p, "effect").ok_or_else(|| bad(CMD, "need `effect`"))?;
    let name = str_p(p, "name").ok_or_else(|| bad(CMD, "need `name`"))?;
    let before = s.transition_presets.user.len();
    s.transition_presets.user.retain(|x| !(x.effect == effect && x.name == name));
    if s.transition_presets.user.len() == before {
        return Err(bad(
            CMD,
            if builtin_presets().iter().any(|b| b.effect == effect && b.name == name) { "built-in presets cannot be deleted" } else { "no such preset" },
        ));
    }
    s.transition_presets.persist().map_err(EngineError::Other)?;
    Ok(Value::Null)
}

/// The transition a preset describes: its effect with the preset's values on top of the defaults (for drawing thumbnails).
pub fn instance_of(p: &TransitionPreset) -> Option<filmcraft_project::EffectInstance> {
    let def = filmcraft_project::find_effect(&p.effect)?;
    let mut e = def.instance();
    for (k, v) in &p.params {
        let pd = def.param(k)?;
        let value = crate::commands::json_to_param(&pd.default, v)?;
        match e.param_mut(k) {
            Some(prm) => prm.value = value,
            None => {
                e.params.insert(k.clone(), filmcraft_project::Param::new(value));
            }
        }
    }
    Some(e)
}
