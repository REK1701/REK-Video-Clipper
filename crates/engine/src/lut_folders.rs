//! LUT folders, laid out as Premiere lays out its own (`Lumetri\LUTs\Creative`, `Technical`, `Legacy`):
//!
//! * `<install folder>\Lumetri\LUTs` — the folders the installer creates next to the program (for everyone on the computer);
//! * `<data folder>\Lumetri\LUTs` — the same folders for the one user, created on first start (`My LUTs` is theirs to use).
//!
//! Any `.cube`, `.3dl`, `.itx` or `.look` file under either folder (four levels deep at most) is listed, grouped by its folder, in the
//! Lumetri Input LUT and Look menus. Choosing one imports it into the project's LUT library, so the project keeps working
//! on a computer that lacks the file. Nothing here ships with other companies' LUTs: the folders start empty.
//!
//! Command: `luts.folders` (`{"rescan": bool?}`) lists the roots and the files found.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::commands::{CommandSpec, always};
use crate::{Result, Session};

/// The subfolders made in each root.
pub const SUBFOLDERS: [&str; 4] = ["Creative", "Technical", "Legacy", "My LUTs"];
const MAX_DEPTH: usize = 4;
const MAX_FILES: usize = 4000;

/// One LUT file found in a LUT folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutFile {
    /// The folder it is in, relative to the root (`Creative`), or `LUTs` for a file straight in the root.
    pub group: String,
    /// The file name without its extension.
    pub name: String,
    pub path: PathBuf,
}

/// The folders searched: next to the program, then in the data folder.
pub fn roots(data_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(dir.join("Lumetri").join("LUTs"));
    }
    if let Some(d) = data_dir {
        v.push(d.join("Lumetri").join("LUTs"));
    }
    v
}

/// Make the data folder's subfolders so a user can find where to put LUTs (best effort).
pub fn make_user_folders(data_dir: &Path) {
    let root = data_dir.join("Lumetri").join("LUTs");
    for s in SUBFOLDERS {
        let _ = std::fs::create_dir_all(root.join(s));
    }
}

/// A file name for a built-in's label (no characters Windows refuses).
fn file_stem_of(label: &str) -> String {
    let s: String = label.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Write the program's own looks (`Creative`) and camera conversions (`Technical`) as `.itx` files, so they sit in the LUT folders
/// like any other LUT and can be used in other editors. Each goes in the first folder that can be written to (next to the program,
/// else the data folder); a file that is already in either is left alone, so edits and replacements are kept.
pub fn write_original_luts(roots: &[PathBuf]) {
    let all = filmcraft_render::luts::builtins();
    let looks = all.iter().filter(|b| b.id.starts_with("look-"));
    let inputs = filmcraft_render::luts::input_builtins();
    for (sub, items) in [("Creative", looks.collect::<Vec<_>>()), ("Technical", inputs.collect::<Vec<_>>())] {
        for b in items {
            let name = format!("{}.itx", file_stem_of(&b.label));
            if roots.iter().any(|r| r.join(sub).join(&name).exists()) {
                continue;
            }
            let text = b.generate().to_cube();
            for r in roots {
                let dir = r.join(sub);
                if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(dir.join(&name), &text).is_ok() {
                    break;
                }
            }
        }
    }
}

/// The first folder of a group (`Creative/Sub` → `Creative`).
pub fn top_folder(group: &str) -> &str {
    group.split('/').next().unwrap_or(group)
}

/// The files of one top folder (`Creative`, `Technical`), files directly in it first, then by sub-folder and name.
pub fn files_in<'a>(files: &'a [LutFile], top: &str) -> Vec<&'a LutFile> {
    let mut v: Vec<&LutFile> = files.iter().filter(|f| top_folder(&f.group).eq_ignore_ascii_case(top)).collect();
    v.sort_by_cached_key(|f| (f.group.to_lowercase(), f.name.to_lowercase()));
    v
}

fn is_lut(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["cube", "3dl", "itx", "look"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<LutFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= MAX_FILES {
            return;
        }
        let path = e.path();
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            if depth < MAX_DEPTH {
                walk(root, &path, depth + 1, out);
            }
        } else if meta.is_file() && is_lut(&path) && meta.len() as usize <= filmcraft_project::MAX_LUT_TEXT_BYTES {
            let group = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/"))
                .filter(|g| !g.is_empty())
                .unwrap_or_else(|| "LUTs".into());
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            out.push(LutFile { group, name, path });
        }
    }
}

/// Every LUT file under `roots`, folders in order and files by name.
pub fn scan(roots: &[PathBuf]) -> Vec<LutFile> {
    let mut out = Vec::new();
    for r in roots {
        walk(r, r, 0, &mut out);
    }
    out
}

pub fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "luts.folders",
        label: "List LUT Folders",
        menu: &[],
        shortcut: None,
        params: r#"{"rescan":bool?}"#,
        enabled: always,
        run: folders,
        journal: false,
    }]
}

fn folders(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("rescan").and_then(Value::as_bool).unwrap_or(false) {
        s.rescan_lut_folders();
    }
    let files: Vec<Value> = s.lut_files.iter().map(|f| json!({"group": f.group, "name": f.name, "path": f.path.to_string_lossy()})).collect();
    let roots: Vec<String> = s.lut_roots.iter().map(|r| r.to_string_lossy().to_string()).collect();
    Ok(json!({"roots": roots, "files": files}))
}

impl Session {
    /// Look in the LUT folders again (after files were added or removed).
    pub fn rescan_lut_folders(&mut self) {
        if self.lut_roots.is_empty() {
            self.lut_roots = roots(self.prefs_path.as_ref().and_then(|p| p.parent()));
        }
        self.lut_files = scan(&self.lut_roots);
        self.lut_scanned = Some(web_time::Instant::now());
    }

    /// Look again when the last look is more than a few seconds old (a menu opened after files were added shows them).
    pub fn refresh_lut_folders(&mut self) {
        if self.lut_scanned.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(3)) {
            self.rescan_lut_folders();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lut_files_are_found_by_folder_and_other_files_are_ignored() {
        let root = std::env::temp_dir().join(format!("fc-lutfolders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        make_user_folders(&root);
        let luts = root.join("Lumetri").join("LUTs");
        for (rel, body) in
            [("Creative/Warm.cube", "x"), ("Creative/Sub/Deep.ITX", "x"), ("Legacy/old.3dl", "x"), ("Creative/notes.txt", "x"), ("Top.cube", "x")]
        {
            let p = luts.join(rel);
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            std::fs::write(&p, body).unwrap();
        }
        let found = scan(std::slice::from_ref(&luts));
        let by: Vec<(String, String)> = found.iter().map(|f| (f.group.clone(), f.name.clone())).collect();
        assert!(by.contains(&("Creative".into(), "Warm".into())));
        assert!(by.contains(&("Creative/Sub".into(), "Deep".into())));
        assert!(by.contains(&("Legacy".into(), "old".into())));
        assert!(by.contains(&("LUTs".into(), "Top".into())));
        assert_eq!(found.len(), 4, "the .txt is not a LUT: {by:?}");
        for s in SUBFOLDERS {
            assert!(luts.join(s).is_dir(), "{s}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_programs_own_looks_and_conversions_are_written_as_itx_and_listed_by_folder() {
        let root = std::env::temp_dir().join(format!("fc-originals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let luts = root.join("Lumetri").join("LUTs");
        write_original_luts(std::slice::from_ref(&luts));
        let found = scan(std::slice::from_ref(&luts));
        let creative = files_in(&found, "Creative");
        let technical = files_in(&found, "technical");
        assert!(creative.iter().any(|f| f.name == "Teal & Orange"), "{:?}", creative.iter().map(|f| &f.name).collect::<Vec<_>>());
        assert!(creative.iter().all(|f| f.path.extension().is_some_and(|e| e == "itx")));
        assert!(!technical.is_empty() && technical.iter().all(|f| f.name.contains("Rec. 709")));
        assert_eq!(creative.len() + technical.len(), found.len(), "nothing else was written");
        // a file already there is left alone (an edit is kept)
        let p = luts.join("Creative").join("Teal & Orange.itx");
        std::fs::write(&p, "LUT_3D_SIZE 2\n").unwrap();
        write_original_luts(std::slice::from_ref(&luts));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "LUT_3D_SIZE 2\n");
        // and a written one is a LUT that loads
        let lut = filmcraft_color::Lut::parse(&std::fs::read_to_string(&technical[0].path).unwrap(), Some(filmcraft_color::LutFormat::Itx)).unwrap();
        assert_eq!(lut.cube.map(|c| c.size), Some(33));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_command_lists_what_was_found() {
        let mut s = Session::default();
        let r = s.execute("luts.folders", serde_json::json!({"rescan": true})).unwrap();
        assert!(r["files"].is_array() && r["roots"].is_array());
    }
}

#[cfg(test)]
mod itx_tests {
    use serde_json::json;

    use crate::Session;

    #[test]
    fn an_itx_file_imports_and_can_be_the_input_lut_of_a_clip() {
        let dir = std::env::temp_dir().join(format!("fc-itx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Warm Test.itx");
        let rows = "0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
        std::fs::write(&path, format!("# t\nLUT_3D_SIZE 2\n{rows}")).unwrap();
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let r = s.execute("lumetri.setInputLut", json!({"clip": clip, "path": path.to_string_lossy()})).unwrap();
        assert!(r["lut"].as_str().unwrap().starts_with("lib:"), "{r}");
        assert_eq!(r["name"], "Warm Test");
        assert_eq!(s.project.luts.len(), 1);
        assert_eq!(s.project.luts[0].format, "itx");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod look_tests {
    use serde_json::json;

    use crate::Session;

    #[test]
    fn a_look_file_is_listed_and_imports_as_the_look_of_a_clip() {
        let dir = std::env::temp_dir().join(format!("fc-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Creative")).unwrap();
        // the identity table of size 2: red fastest, values as little-endian floats in hex
        let rows = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0]];
        let hex: String = rows.iter().flatten().flat_map(|v| v.to_le_bytes()).map(|b| format!("{b:02X}")).collect();
        let path = dir.join("Creative").join("Warm Test.look");
        std::fs::write(&path, format!("<look><LUT><size>\"2\"</size><data>\"{hex}\"</data></LUT></look>")).unwrap();
        let found = super::scan(std::slice::from_ref(&dir));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Warm Test");
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let r = s.execute("lumetri.setLook", json!({"clip": clip, "path": path.to_string_lossy()})).unwrap();
        assert!(r["lut"].as_str().unwrap().starts_with("lib:"), "{r}");
        assert_eq!(s.project.luts[0].format, "look");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
