//! A saved project and its media move together: paths are stored relative to the project file, with each full path kept
//! as the fallback (`doc_path`).

use std::path::{Path, PathBuf};

use filmcraft_project::{MediaRef, Project};
use serde_json::json;

use crate::Session;

/// A tenth of a second of silence.
fn wav(path: &Path) {
    let data = vec![0u8; 9600];
    let mut b = b"RIFF".to_vec();
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(48_000u32.to_le_bytes());
    b.extend(96_000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    std::fs::write(path, b).unwrap();
}

fn fresh(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-portable-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The media paths of a project, sorted.
fn paths(p: &Project) -> Vec<String> {
    let mut v: Vec<String> = p
        .items
        .values()
        .filter_map(|i| match &i.as_media()?.media {
            MediaRef::File { path } => Some(path.clone()),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn open(file: &Path) -> Session {
    let mut s = Session::default();
    s.execute("file.open", json!({"path": text(file)})).unwrap();
    s
}

/// `root/job/cut.fcproj` with one file beside it (`job/media`) and one in a neighbouring folder (`root/library`).
fn saved_job(root: &Path) -> (Session, PathBuf, Vec<String>) {
    let job = root.join("job");
    let library = root.join("library");
    std::fs::create_dir_all(job.join("media")).unwrap();
    std::fs::create_dir_all(&library).unwrap();
    wav(&job.join("media").join("take.wav"));
    wav(&library.join("music.wav"));
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [text(&job.join("media").join("take.wav")), text(&library.join("music.wav"))]})).unwrap();
    let full = paths(&s.project);
    let file = job.join("cut.fcproj");
    s.execute("file.saveAs", json!({"path": text(&file)})).unwrap();
    (s, file, full)
}

#[test]
fn a_saved_project_stores_media_relative_to_itself_and_keeps_the_full_paths() {
    let root = fresh("store");
    let (s, file, full) = saved_job(&root);
    assert_eq!(paths(&s.project), full, "the open project keeps its full paths");
    let stored = filmcraft_format::decode(&std::fs::read(&file).unwrap()).unwrap().project;
    assert_eq!(paths(&stored), ["../library/music.wav", "media/take.wav"]);
    let mut fallback: Vec<String> = stored.saved_media_paths.values().filter_map(|p| p.media.clone()).collect();
    fallback.sort();
    assert_eq!(fallback, full);
    let again = open(&file);
    assert_eq!(paths(&again.project), full);
    assert!(again.project.saved_media_paths.is_empty(), "used up on open");
}

#[test]
fn a_moved_folder_opens_with_its_media() {
    let root = fresh("move");
    let (_, _, _) = saved_job(&root.join("before"));
    let after = root.join("after");
    std::fs::rename(root.join("before"), &after).unwrap();
    let s = open(&after.join("job").join("cut.fcproj"));
    let found = paths(&s.project);
    assert_eq!(found.len(), 2);
    for p in &found {
        assert!(Path::new(p).starts_with(&after) && Path::new(p).is_file(), "{p}");
    }
}

#[test]
fn a_project_file_copied_away_from_its_media_still_finds_it() {
    let root = fresh("copy");
    let (_, file, full) = saved_job(&root);
    let elsewhere = root.join("a").join("b").join("c");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let copy = elsewhere.join("cut.fcproj");
    std::fs::copy(&file, &copy).unwrap();
    assert_eq!(paths(&open(&copy).project), full);
}

#[test]
fn find_media_says_which_copy_wins() {
    let root = fresh("which");
    let (_, file, full) = saved_job(&root.join("original"));
    // a whole copy of the job, while the original is still there
    let copy = root.join("copy");
    for rel in ["job/cut.fcproj", "job/media/take.wav", "library/music.wav"] {
        std::fs::create_dir_all(copy.join(rel).parent().unwrap()).unwrap();
        std::fs::copy(root.join("original").join(rel), copy.join(rel)).unwrap();
    }
    let beside = open(&copy.join("job").join("cut.fcproj"));
    assert!(paths(&beside.project).iter().all(|p| Path::new(p).starts_with(&copy)), "relative first by default");
    let mut s = Session::default();
    s.prefs.media.find_media = "savedLocationFirst".into();
    s.execute("file.open", json!({"path": text(&copy.join("job").join("cut.fcproj"))})).unwrap();
    assert_eq!(paths(&s.project), full);
    let _ = file;
}

#[test]
fn a_template_and_an_older_file_with_full_paths_open_as_before() {
    let root = fresh("old");
    let (mut s, file, full) = saved_job(&root);
    let template = root.join("start.fcproj");
    s.execute("file.saveAsTemplate", json!({"name": "start", "path": text(&template)})).unwrap();
    let mut t = Session::default();
    t.execute("file.newProjectFromTemplate", json!({"template": text(&template)})).unwrap();
    assert_eq!(paths(&t.project), full);
    // a file as earlier versions wrote it: full paths, no fallback list
    std::fs::write(&file, filmcraft_format::encode(&s.project, false)).unwrap();
    assert_eq!(paths(&open(&file).project), full);
}

/// The fallback list is read from the file like any stored path: it cannot send the app to another computer.
#[test]
fn a_fallback_path_on_another_computer_is_not_followed() {
    let root = fresh("hostile");
    let (_, file, _) = saved_job(&root);
    let mut p = filmcraft_format::decode(&std::fs::read(&file).unwrap()).unwrap().project;
    for saved in p.saved_media_paths.values_mut() {
        saved.media = Some(r"\\192.0.2.1\share\take.wav".to_string());
    }
    let away = root.join("away");
    std::fs::create_dir_all(&away).unwrap();
    let copy = away.join("cut.fcproj");
    std::fs::write(&copy, filmcraft_format::encode(&p, false)).unwrap();
    let s = open(&copy);
    assert!(paths(&s.project).iter().all(|p| !p.contains("192.0.2.1")), "{:?}", paths(&s.project));
}
