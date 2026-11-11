//! Dragging a FOLDER from Windows Explorer into the window: it becomes a bin named after the folder (its sub-folders become bins in
//! it), the way the Media Browser's Import does. Files dropped alone still import as before.

use std::path::{Path, PathBuf};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;

/// A file the OS dropped on the window, as the native integration hands it to egui.
#[derive(Debug)]
struct OsFile(PathBuf);

impl egui::DroppedFile for OsFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// A short silent 16-bit mono WAV.
fn wav(path: &Path) {
    let samples = 4800u32;
    let data = samples * 2;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&48_000u32.to_le_bytes());
    b.extend_from_slice(&96_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.extend(std::iter::repeat_n(0u8, data as usize));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b).unwrap();
}

fn drop_paths(h: &mut Harness<'static, FilmcraftApp>, paths: &[&Path]) {
    for p in paths {
        h.input_mut().dropped_files.push(std::sync::Arc::new(OsFile(p.to_path_buf())));
    }
    h.step();
    h.input_mut().dropped_files.clear();
    for _ in 0..3 {
        h.step();
    }
}

fn app(name: &str) -> (Harness<'static, FilmcraftApp>, PathBuf) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/export-tests").join(format!("folder-drop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app = FilmcraftApp::new(Session::default());
    let h = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |_cc| app);
    (h, dir)
}

fn media_items(h: &Harness<'static, FilmcraftApp>) -> usize {
    h.state().session.project.items.values().filter(|i| i.as_media().is_some()).count()
}

fn bin_names(h: &Harness<'static, FilmcraftApp>) -> Vec<String> {
    fn walk(b: &filmcraft_engine::project::Bin, out: &mut Vec<String>) {
        for c in &b.children {
            if let filmcraft_engine::project::BinEntry::Bin(s) = c {
                out.push(s.name.clone());
                walk(s, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&h.state().session.project.root, &mut out);
    out
}

#[test]
fn a_dropped_folder_becomes_a_bin_with_its_files_and_sub_folders() {
    let (mut h, dir) = app("tree");
    let shoot = dir.join("Shoot 1");
    wav(&shoot.join("a.wav"));
    wav(&shoot.join("b.wav"));
    wav(&shoot.join("Day 2").join("c.wav"));
    std::fs::write(shoot.join("notes.txt"), b"not media").unwrap();
    drop_paths(&mut h, &[shoot.as_path()]);
    assert_eq!(media_items(&h), 3, "the three audio files came in; the text file did not");
    let bins = bin_names(&h);
    assert!(bins.contains(&"Shoot 1".to_string()) && bins.contains(&"Day 2".to_string()), "{bins:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn files_and_folders_dropped_together_both_import() {
    let (mut h, dir) = app("mixed");
    let loose = dir.join("loose.wav");
    wav(&loose);
    let folder = dir.join("Folder");
    wav(&folder.join("x.wav"));
    drop_paths(&mut h, &[loose.as_path(), folder.as_path()]);
    assert_eq!(media_items(&h), 2);
    assert!(bin_names(&h).contains(&"Folder".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_empty_folder_says_so_instead_of_importing_nothing_silently() {
    let (mut h, dir) = app("empty");
    let empty = dir.join("Empty");
    std::fs::create_dir_all(&empty).unwrap();
    drop_paths(&mut h, &[empty.as_path()]);
    assert_eq!(media_items(&h), 0);
    assert!(!h.state().ui.status.is_empty(), "the status line says what happened");
    let _ = std::fs::remove_dir_all(dir);
}
