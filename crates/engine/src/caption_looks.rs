//! Caption looks (`captions.applyLook`, `captions.saveLook`, `captions.deleteLook`, `captions.looks`) and the colours of
//! speakers (`captions.setSpeakerColor`, `captions.autoSpeakerColors`): the built-in looks come with the program
//! ([`filmcraft_project::built_in_looks`]); the ones a user saves are kept in the data directory beside the other
//! presets. A look is put on a caption track in one undoable step.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use filmcraft_project::{CaptionLook, CaptionStyle, SPEAKER_COLORS, built_in_looks, find_built_in_look};

use crate::captions::track_param;
use crate::commands::{CommandSpec, bad, bool_p, has_seq, str_p};
use crate::{EngineError, Result, Session};

const FILE_FORMAT: &str = "filmcraft.caption-looks";
const LIBRARY_FILE: &str = "caption-looks.json";
/// Most looks a user keeps (a hostile file must not make a long list to draw).
const MAX_USER_LOOKS: usize = 200;
/// Longest name of a look, characters.
const MAX_NAME: usize = 60;

#[derive(Serialize, Deserialize)]
struct LookFile {
    format: String,
    version: u32,
    looks: Vec<CaptionLook>,
}

/// The looks a user saved (and where they persist).
#[derive(Default)]
pub struct CaptionLookLibrary {
    pub user: Vec<CaptionLook>,
    dir: Option<PathBuf>,
}

impl CaptionLookLibrary {
    /// Persist in `data_dir` (and load what is there).
    pub fn set_dir(&mut self, data_dir: &Path) {
        self.dir = Some(data_dir.to_path_buf());
        let path = data_dir.join(LIBRARY_FILE);
        let Ok(bytes) = std::fs::read(&path) else { return };
        match serde_json::from_slice::<LookFile>(&bytes) {
            Ok(f) if f.format == FILE_FORMAT && f.version <= 1 => {
                self.user = f.looks.into_iter().filter(|l| !l.name.trim().is_empty()).take(MAX_USER_LOOKS).collect();
            }
            Ok(_) => log::warn!("{}: not a caption looks file this build reads", path.display()),
            Err(e) => log::warn!("{}: {e}", path.display()),
        }
    }

    fn persist(&self) -> std::result::Result<(), String> {
        let Some(d) = &self.dir else { return Ok(()) };
        let _ = std::fs::create_dir_all(d);
        let f = LookFile { format: FILE_FORMAT.into(), version: 1, looks: self.user.clone() };
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
        filmcraft_format::atomic_write(&d.join(LIBRARY_FILE), &bytes).map_err(|e| e.to_string())
    }

    /// The built-in looks, then the user's (a user look replaces a built-in one of the same name).
    pub fn all(&self) -> Vec<CaptionLook> {
        let mut v: Vec<CaptionLook> = built_in_looks().into_iter().filter(|b| !self.user.iter().any(|u| u.same_name(&b.name))).collect();
        v.extend(self.user.iter().cloned());
        v
    }

    pub fn find(&self, name: &str) -> Option<CaptionLook> {
        self.user.iter().find(|l| l.same_name(name)).cloned().or_else(|| find_built_in_look(name))
    }

    pub fn is_user(&self, name: &str) -> bool {
        self.user.iter().any(|l| l.same_name(name))
    }
}

fn look_json(l: &CaptionLook, custom: bool) -> Value {
    let mut v = serde_json::to_value(l).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("custom".into(), json!(custom));
    }
    v
}

fn track_of(s: &Session, p: &Value, cmd: &str) -> Result<filmcraft_project::TrackId> {
    track_param(s, p).ok_or_else(|| bad(cmd, "no such caption track (pass `track`, or add a caption track first)"))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let all = s.caption_looks.all();
    Ok(json!({"looks": all.iter().map(|l| look_json(l, s.caption_looks.is_user(&l.name))).collect::<Vec<_>>()}))
}

fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_p(p, "look").ok_or_else(|| bad("captions.applyLook", "need `look` (a name from captions.looks)"))?;
    let look = s.caption_looks.find(name).ok_or_else(|| bad("captions.applyLook", format!("no look called `{name}`")))?;
    let tid = track_of(s, p, "captions.applyLook")?;
    s.edit("Caption Look", |pr, st| {
        let seq = st.active_sequence.ok_or(EngineError::NoSequence)?;
        let t = pr.sequence_mut(seq).and_then(|q| q.caption_track_mut(tid)).ok_or(EngineError::NoSequence)?;
        look.apply_to(&mut t.style);
        Ok(())
    })?;
    Ok(json!({"look": look.name}))
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let name: String = str_p(p, "name").map(str::trim).unwrap_or_default().chars().take(MAX_NAME).collect();
    if name.is_empty() {
        return Err(bad("captions.saveLook", "need `name`"));
    }
    let tid = track_of(s, p, "captions.saveLook")?;
    let style = s.active_sequence().and_then(|q| q.caption_track(tid)).map(|t| t.style.clone()).ok_or(EngineError::NoSequence)?;
    let look = CaptionLook::from_style(&name, &style);
    let lib = &mut s.caption_looks;
    match lib.user.iter().position(|l| l.same_name(&name)) {
        Some(i) => lib.user[i] = look,
        None if lib.user.len() >= MAX_USER_LOOKS => return Err(bad("captions.saveLook", format!("at most {MAX_USER_LOOKS} saved looks; delete one first"))),
        None => lib.user.push(look),
    }
    lib.persist().map_err(|e| EngineError::Other(format!("could not save the look: {e}")))?;
    Ok(json!({"look": name}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_p(p, "name").ok_or_else(|| bad("captions.deleteLook", "need `name`"))?;
    let lib = &mut s.caption_looks;
    let before = lib.user.len();
    lib.user.retain(|l| !l.same_name(name));
    if lib.user.len() == before {
        return Err(bad("captions.deleteLook", format!("`{name}` is not one of your saved looks (the built-in looks stay)")));
    }
    lib.persist().map_err(|e| EngineError::Other(format!("could not save the looks: {e}")))?;
    Ok(Value::Null)
}

fn set_speaker_color(s: &mut Session, p: &Value) -> Result<Value> {
    let speaker = str_p(p, "speaker").map(str::to_string).filter(|n| !n.is_empty()).ok_or_else(|| bad("captions.setSpeakerColor", "need `speaker`"))?;
    let tid = track_of(s, p, "captions.setSpeakerColor")?;
    // null (or no colour) takes the speaker's colour away
    let color = match p.get("color") {
        None | Some(Value::Null) => None,
        Some(v) => Some(crate::captions::parse_color(v).ok_or_else(|| bad("captions.setSpeakerColor", "`color` is #rrggbb[aa] or [r,g,b,a]"))?),
    };
    // dragging a colour is one undo step
    let merge = format!("captions.speakerColor.{}.{speaker}", tid.0);
    s.edit_sequence_as("Speaker Colour", Some(&merge), |q, _, _| {
        let t = q.caption_track_mut(tid).ok_or(filmcraft_edit::EditError::NoTrack(tid))?;
        match color {
            Some(c) => {
                t.style.speaker_colors.insert(speaker.clone(), c);
            }
            None => {
                t.style.speaker_colors.remove(&speaker);
            }
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

/// The speakers of a track's captions, in the order they first speak.
pub fn track_speakers(style: &CaptionStyle, captions: &[filmcraft_project::Caption]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in captions {
        if let Some(n) = c.speaker.as_deref().filter(|n| !n.is_empty())
            && !out.iter().any(|o| o == n)
        {
            out.push(n.to_string());
        }
    }
    for n in style.speaker_colors.keys() {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

fn auto_speaker_colors(s: &mut Session, p: &Value) -> Result<Value> {
    let tid = track_of(s, p, "captions.autoSpeakerColors")?;
    let clear = bool_p(p, "clear").unwrap_or(false);
    let all = bool_p(p, "all").unwrap_or(false);
    let given = s.active_sequence().and_then(|q| q.caption_track(tid)).map(|t| track_speakers(&t.style, &t.captions)).ok_or(EngineError::NoSequence)?;
    if !clear && given.is_empty() {
        return Err(bad("captions.autoSpeakerColors", "the captions name no speaker (Transcribe with speaker labels first)"));
    }
    let n = s.edit_sequence_as("Speaker Colours", None, |q, _, _| {
        let t = q.caption_track_mut(tid).ok_or(filmcraft_edit::EditError::NoTrack(tid))?;
        if clear {
            t.style.speaker_colors.clear();
            return Ok(0);
        }
        // each speaker gets the next colour that no other speaker has, so two speakers are never alike
        let mut changed = 0;
        for name in &given {
            if t.style.speaker_colors.contains_key(name) && !all {
                continue;
            }
            if all {
                t.style.speaker_colors.remove(name);
            }
            let used: Vec<[u8; 4]> = t.style.speaker_colors.values().copied().collect();
            let pick =
                SPEAKER_COLORS.iter().find(|c| !used.contains(c)).copied().unwrap_or(SPEAKER_COLORS[t.style.speaker_colors.len() % SPEAKER_COLORS.len()]);
            t.style.speaker_colors.insert(name.clone(), pick);
            changed += 1;
        }
        Ok(changed)
    })?;
    Ok(json!({"speakers": given, "colored": n}))
}

pub fn commands() -> Vec<CommandSpec> {
    let spec = |id, label, menu, params, enabled, run, journal| CommandSpec { id, label, menu, shortcut: None, params, enabled, run, journal };
    vec![
        spec(
            "captions.showLooks",
            "Caption Looks…",
            &["Sequence", "Captions"],
            "{}",
            has_seq as fn(&Session) -> std::result::Result<(), String>,
            (|_, _| Ok(json!({"dialog": "captionLooks"}))) as fn(&mut Session, &Value) -> Result<Value>,
            false,
        ),
        spec("captions.looks", "List Caption Looks", &[], "{}", crate::commands::always, list, false),
        spec("captions.applyLook", "Apply Caption Look", &[], r#"{"look":str,"track":id|"C1"?}"#, has_seq, apply, true),
        spec("captions.saveLook", "Save Caption Look", &[], r#"{"name":str,"track":id|"C1"?}"#, has_seq, save, true),
        spec("captions.deleteLook", "Delete Caption Look", &[], r#"{"name":str}"#, crate::commands::always, delete, true),
        spec(
            "captions.setSpeakerColor",
            "Speaker Colour",
            &[],
            r##"{"speaker":str,"color":"#rrggbb[aa]"|null,"track":id|"C1"?}"##,
            has_seq,
            set_speaker_color,
            true,
        ),
        spec(
            "captions.autoSpeakerColors",
            "Colour the Speakers",
            &[],
            r#"{"track":id|"C1"?,"all":bool=false (give every speaker a new colour),"clear":bool=false (take all speaker colours away)}"#,
            has_seq,
            auto_speaker_colors,
            true,
        ),
    ]
}
