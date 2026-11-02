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

/// The folder of `parent` called `name`, by any capitalisation (what is there is used as it is).
fn find_dir(parent: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(parent).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name) && e.path().is_dir()).map(|e| e.path())
}

/// The three folders a project is made of.
const PROJECT_DIRS: [&str; 3] = [DIR_FILES, DIR_MASTER, DIR_FINISHED];

/// A new project's folders.
#[derive(Clone, Debug, PartialEq)]
pub struct Created {
    pub root: PathBuf,
    /// The project file to save.
    pub file: PathBuf,
    /// Which of the project's three folders were already there, and are used as they are.
    pub existing: Vec<String>,
}

/// Make the folders for a new project named `name` at `parent`, using the ones that are already there.
///
/// Where the project goes: the folder `name` in `parent` when that exists (a folder made first for the project, with or without
/// files and folders of its own in it); else `parent` itself when it already has one of the project's folders (the folder
/// picked is the project's); else a new folder `name` in `parent`. Folders the project needs that are not there are made,
/// the ones that are there are left as they are (with whatever is in them): nothing is refused because it exists, and nothing
/// is removed or overwritten. A project file of that name already in Project Files is not replaced: the new one gets `(2)`.
pub fn create_project_folders(parent: &Path, name: &str) -> Result<Created, String> {
    let clean = crate::paths::safe_name(name);
    let named = parent.join(&clean);
    let root = match find_dir(parent, &clean) {
        Some(existing) => existing,
        None if named.exists() => return Err(format!("\"{}\" is a file, not a folder. Choose another name or location.", named.display())),
        None if PROJECT_DIRS.iter().any(|d| find_dir(parent, d).is_some()) => parent.to_path_buf(),
        None => named,
    };
    let mut existing = Vec::new();
    let dir = |at: &Path, d: &str| -> Result<PathBuf, String> {
        match find_dir(at, d) {
            Some(p) => Ok(p),
            None => {
                let p = at.join(d);
                std::fs::create_dir_all(&p).map_err(|e| format!("cannot create {}: {e}", p.display()))?;
                Ok(p)
            }
        }
    };
    let mut files = root.join(DIR_FILES);
    for d in PROJECT_DIRS {
        let there = find_dir(&root, d).is_some();
        let p = dir(&root, d)?;
        if there {
            existing.push(d.to_string());
        }
        if d == DIR_FILES {
            files = p;
        }
    }
    for d in ["Transcripts", "Titles", "Thumbs"] {
        dir(&files, d)?;
    }
    let file = unique_path(&files, &clean, PROJECT_EXT);
    Ok(Created { root, file, existing })
}

/// [`create_project_folders`]: (project root, path of the project file to save).
pub fn create_folders(parent: &Path, name: &str) -> Result<(PathBuf, PathBuf), String> {
    create_project_folders(parent, name).map(|c| (c.root, c.file))
}

/// The project root for a project file: the folder above "Project Files".
pub fn root_of(project_file: &Path) -> Option<PathBuf> {
    let dir = project_file.parent()?;
    if dir.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(DIR_FILES)) { dir.parent().map(|p| p.to_path_buf()) } else { None }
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

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rekfc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_the_three_folders_and_finds_the_root() {
        let dir = scratch("new");
        let (root, file) = create_folders(&dir, "My Show").unwrap();
        assert!(master_dir(&root).is_dir() && finished_dir(&root).is_dir() && files_dir(&root).is_dir());
        assert!(file.ends_with("Project Files/My Show.fcproj") || file.ends_with("Project Files\\My Show.fcproj"));
        assert_eq!(root_of(&file).unwrap(), root);
        assert!(root_of(&root.join("x.fcproj")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder made first for the project, with the project's folders and files already in it, is used as it is.
    #[test]
    fn a_folder_that_already_has_the_projects_folders_is_used_and_only_what_is_missing_is_made() {
        let dir = scratch("used");
        let mine = dir.join("Sermon 11-01");
        std::fs::create_dir_all(mine.join("Master Videos")).unwrap();
        std::fs::write(mine.join("Master Videos").join("cam1.mp4"), b"x").unwrap();
        std::fs::create_dir_all(mine.join("Music")).unwrap();
        std::fs::write(mine.join("Music").join("song.wav"), b"x").unwrap();
        let c = create_project_folders(&dir, "Sermon 11-01").unwrap();
        assert_eq!(c.root, mine, "the folder that was there is the project");
        assert_eq!(c.existing, ["Master Videos"], "that one was used, the others made");
        assert!(files_dir(&mine).is_dir() && finished_dir(&mine).is_dir() && files_dir(&mine).join("Transcripts").is_dir());
        assert!(master_dir(&mine).join("cam1.mp4").exists() && mine.join("Music").join("song.wav").exists(), "nothing of theirs is touched");
        // again: everything is there now, nothing is refused and nothing is lost
        let again = create_project_folders(&dir, "Sermon 11-01").unwrap();
        assert_eq!((again.root.clone(), again.existing.len()), (mine.clone(), 3));
        assert!(master_dir(&mine).join("cam1.mp4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The folder picked as the location is the project when it already has the project's folders; the case of their names does not matter.
    #[test]
    fn the_picked_folder_is_the_project_when_it_already_has_the_projects_folders() {
        let dir = scratch("picked");
        std::fs::create_dir_all(dir.join("master videos")).unwrap();
        std::fs::create_dir_all(dir.join("Finished Videos")).unwrap();
        let c = create_project_folders(&dir, "Anything").unwrap();
        assert_eq!(c.root, dir, "not a new folder inside it");
        assert_eq!(c.existing.len(), 2);
        assert!(!dir.join("Anything").exists());
        assert!(
            dir.join("master videos").is_dir() && !dir.join("Master Videos").exists() || dir.join("Master Videos").is_dir(),
            "the name already there is kept"
        );
        assert!(files_dir(&dir).is_dir());
        // with no such folders in it, the project is a new folder inside
        let other = scratch("inside");
        std::fs::create_dir_all(other.join("Photos")).unwrap();
        assert_eq!(create_project_folders(&other, "Show").unwrap().root, other.join("Show"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    /// A project file that is already there is not replaced, and a name that is a file is refused.
    #[test]
    fn an_existing_project_file_is_kept_and_a_file_in_the_way_is_refused() {
        let dir = scratch("file");
        let first = create_project_folders(&dir, "Show").unwrap();
        std::fs::write(&first.file, b"{}").unwrap();
        let second = create_project_folders(&dir, "Show").unwrap();
        assert_eq!(second.root, first.root);
        assert_ne!(second.file, first.file, "the first project is not overwritten");
        assert!(second.file.to_string_lossy().contains("Show (2).fcproj"));
        std::fs::write(dir.join("Taken"), b"x").unwrap();
        assert!(create_project_folders(&dir, "Taken").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
