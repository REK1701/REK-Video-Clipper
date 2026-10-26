//! REK project folders. A project is a self-contained folder:
//!
//! ```text
//! <Project>/
//!   Project Files/    the project file (.fcproj), transcripts, titles, thumbnails, backups
//!   Master Videos/    downloaded originals - never modified
//!   Finished Videos/  default export destination
//! ```
//! The whole folder can be moved to another drive; when the project opens and its media is missing,
//! the editor searches this folder for it (see the engine's `rek` module).
use std::path::{Path, PathBuf};

pub const DIR_FILES: &str = "Project Files";
pub const DIR_MASTER: &str = "Master Videos";
pub const DIR_FINISHED: &str = "Finished Videos";
pub const PROJECT_EXT: &str = "fcproj";

pub fn files_dir(root: &Path) -> PathBuf {
    root.join(DIR_FILES)
}
pub fn master_dir(root: &Path) -> PathBuf {
    root.join(DIR_MASTER)
}
pub fn finished_dir(root: &Path) -> PathBuf {
    root.join(DIR_FINISHED)
}

/// Whether `dir` holds any file (empty folders from an earlier attempt do not count).
fn has_files(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| match e.file_type() {
        Ok(t) if t.is_dir() => has_files(&e.path()),
        _ => true,
    })
}

/// Create the folders for a new project named `name` under `parent`.
/// Returns (project root, path of the project file to save).
pub fn create_folders(parent: &Path, name: &str) -> Result<(PathBuf, PathBuf), String> {
    let clean = crate::paths::safe_name(name);
    let root = parent.join(&clean);
    if root.exists() && has_files(&root) {
        return Err(format!("The folder \"{}\" already exists and is not empty. Choose another name or location.", root.display()));
    }
    for d in [DIR_FILES, DIR_MASTER, DIR_FINISHED] {
        std::fs::create_dir_all(root.join(d)).map_err(|e| format!("cannot create {}: {e}", root.join(d).display()))?;
    }
    for d in ["Transcripts", "Titles", "Thumbs"] {
        std::fs::create_dir_all(files_dir(&root).join(d)).map_err(|e| e.to_string())?;
    }
    let file = files_dir(&root).join(format!("{clean}.{PROJECT_EXT}"));
    Ok((root, file))
}

/// The project root for a project file: the folder above "Project Files".
pub fn root_of(project_file: &Path) -> Option<PathBuf> {
    let dir = project_file.parent()?;
    if dir.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(DIR_FILES)) {
        dir.parent().map(|p| p.to_path_buf())
    } else {
        None
    }
}

/// A path that does not exist yet: `name.ext`, `name (2).ext`, ...
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let stem = crate::paths::safe_name(stem);
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_the_three_folders_and_finds_the_root() {
        let dir = std::env::temp_dir().join(format!("rekfc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (root, file) = create_folders(&dir, "My Show").unwrap();
        assert!(master_dir(&root).is_dir() && finished_dir(&root).is_dir() && files_dir(&root).is_dir());
        assert!(file.ends_with("Project Files/My Show.fcproj") || file.ends_with("Project Files\\My Show.fcproj"));
        assert_eq!(root_of(&file).unwrap(), root);
        assert!(root_of(&root.join("x.fcproj")).is_none());
        assert!(create_folders(&dir, "My Show").is_ok(), "an empty-but-existing tree is fine");
        std::fs::write(master_dir(&root).join("v.mp4"), b"x").unwrap();
        assert!(create_folders(&dir, "My Show").is_err(), "a used folder is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
