//! Send to REK Media Converter Lite: the job and snapshot files written for Lite (`lite_handoff`).
//!
//! The end-to-end check against Lite's own inbox reader and queue worker lives in Lite
//! (`crates/rek-handoff/tests/clipper_sender.rs`); `e2e_jobs_for_lite` here writes the jobs it reads.

use std::path::{Path, PathBuf};

use filmcraft_media::DemoScene;
use filmcraft_project::Project;
use serde_json::{Value, json};

use crate::lite_handoff::{inbox_dir, read_status, state_of, status_dir};
use crate::media_test_util::{make_movie, session_with, tmp_dir};

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn is_uuid_v4(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
        && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && parts[2].starts_with('4')
        && matches!(parts[3].chars().next(), Some('8' | '9' | 'a' | 'b'))
}

/// A session with one short movie imported and a sequence made of it; hand-offs go to a folder of the test's own.
fn setup(name: &str) -> (crate::Session, PathBuf, PathBuf, filmcraft_project::ItemId, filmcraft_project::ItemId) {
    let d = tmp_dir(name);
    let movie = d.join("shot.mov");
    make_movie(&movie, DemoScene::Aurora, 64, 36, 24);
    let (mut s, items, seq) = session_with(&[movie.as_path()]);
    let root = d.join("handoff");
    s.lite_root = Some(root.clone());
    (s, d, root, items[0], seq)
}

#[test]
fn job_ids_are_random_version_4_uuids() {
    let ids: Vec<String> = (0..200).map(|_| crate::lite_handoff::new_job_id()).collect();
    assert!(ids.iter().all(|i| is_uuid_v4(i)), "{ids:?}");
    let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len());
}

#[test]
fn a_file_is_sent_as_a_flat_file_job_with_its_trim() {
    let (mut s, d, root, item, _) = setup("lite-file");
    let out_dir = d.join("proxies");
    let r = s
        .execute(
            "media.sendToLite",
            json!({"item": item.0, "preset": "Match Source - Adaptive High Bitrate", "settings": {"format": "prores", "proresProfile": "proxy", "scale": 0.5},
                   "path": format!("{}\\", out_dir.display()), "startSeconds": 0.25, "endSeconds": 0.75, "label": "Proxy"}),
        )
        .unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    assert!(is_uuid_v4(&id));
    // exactly the job file: no leftover .tmp, no snapshot for a file job
    assert_eq!(names(&inbox_dir(&root)), vec![format!("{id}.rekjob.json")]);
    let job = read_json(&inbox_dir(&root).join(format!("{id}.rekjob.json")));
    assert_eq!(job["schema"], "rek.handoff/1");
    assert_eq!(job["id"], id.as_str());
    assert_eq!(job["producer"]["app"], "REK Video Clipper");
    assert_eq!(job["source"]["kind"], "file");
    assert_eq!(Path::new(job["source"]["path"].as_str().unwrap()), d.join("shot.mov"));
    assert_eq!(job["trim"], json!({"startSeconds": 0.25, "endSeconds": 0.75}));
    assert_eq!(job["options"]["startImmediately"], false, "Lite never auto-starts; this must not ask it to");
    let out = &job["outputs"][0];
    assert_eq!(out["label"], "Proxy");
    let st = &out["settings"];
    assert_eq!(st["format"], "prores");
    assert_eq!(st["proresProfile"], "proxy");
    assert!(st["range"].is_null(), "a file job is trimmed by the top-level trim, not by a sequence range");
    assert_eq!(Path::new(st["path"].as_str().unwrap()), out_dir.join("shot.mov"));
    // the settings read back as this program's own ExportSettings
    let back: filmcraft_export::ExportSettings = serde_json::from_value(st.clone()).unwrap();
    assert_eq!(back.format, filmcraft_export::Format::ProRes);
    assert_eq!(s.lite_sent.len(), 1);
    assert_eq!(s.lite_sent[0].kind, "file");
}

#[test]
fn a_file_job_refuses_what_cannot_work() {
    let (mut s, d, root, item, _) = setup("lite-file-bad");
    let bad = |s: &mut crate::Session, p: Value| s.execute("media.sendToLite", p).unwrap_err().to_string();
    assert!(bad(&mut s, json!({})).contains("item"));
    assert!(bad(&mut s, json!({"source": d.join("nope.mov").to_string_lossy()})).contains("not found"));
    assert!(bad(&mut s, json!({"item": 999_999})).contains("no item"));
    assert!(bad(&mut s, json!({"item": item.0, "startSeconds": 2.0, "endSeconds": 1.0})).contains("trim"));
    assert!(bad(&mut s, json!({"item": item.0, "startSeconds": -1.0})).contains("trim"));
    assert!(bad(&mut s, json!({"item": item.0, "format": "not-a-format"})).contains("unknown format"));
    // the same file, same name, same format would overwrite the source
    let same = d.join("shot.mov").to_string_lossy().into_owned();
    assert!(bad(&mut s, json!({"item": item.0, "format": "prores", "path": same})).contains("overwrite"));
    assert!(names(&inbox_dir(&root)).is_empty(), "a refused send leaves nothing in the inbox");
    assert!(s.lite_sent.is_empty());
}

#[test]
fn a_sequence_is_sent_with_a_project_snapshot_written_beside_its_job() {
    let (mut s, d, root, _, seq) = setup("lite-seq");
    let out = d.join("out").join("Cut.mp4");
    let r = s.execute("export.sendToLite", json!({"format": "h264", "bitrateKbps": 4000, "path": out.to_string_lossy(), "range": "entire"})).unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!(names(&inbox_dir(&root)), vec![format!("{id}.project.json"), format!("{id}.rekjob.json")]);
    let job = read_json(&inbox_dir(&root).join(format!("{id}.rekjob.json")));
    assert_eq!(job["source"]["kind"], "sequence");
    assert_eq!(job["source"]["projectFile"], format!("{id}.project.json").as_str());
    assert_eq!(job["source"]["sequenceId"], seq.0);
    assert_eq!(Path::new(job["outputs"][0]["settings"]["path"].as_str().unwrap()), out);
    assert_eq!(job["outputs"][0]["settings"]["format"], "h264");
    assert!(job.get("trim").is_none());
    // the snapshot is the project as it is now, and the sequence it names is in it
    let text = std::fs::read_to_string(inbox_dir(&root).join(format!("{id}.project.json"))).unwrap();
    let snap = Project::from_json(&text).unwrap();
    assert!(snap.sequence(seq).is_some());
    assert_eq!(text, s.project.to_json());
    assert_eq!(s.lite_sent[0].kind, "sequence");
}

#[test]
fn unsaved_edits_are_in_the_snapshot_and_later_edits_do_not_change_it() {
    let (mut s, _, root, _, seq) = setup("lite-snapshot");
    s.execute("export.sendToLite", json!({"format": "h264", "path": "out.mp4"})).unwrap();
    let id = s.lite_sent[0].id.clone();
    let snap_path = inbox_dir(&root).join(format!("{id}.project.json"));
    let before = std::fs::read_to_string(&snap_path).unwrap();
    // an edit after sending
    let mut p = (*s.project).clone();
    p.item_mut(seq).unwrap().name = "Renamed afterwards".into();
    s.project = std::sync::Arc::new(p);
    assert_eq!(std::fs::read_to_string(&snap_path).unwrap(), before);
    assert!(!before.contains("Renamed afterwards"));
}

#[test]
fn a_sequence_whose_media_cannot_be_found_is_not_sent() {
    let (mut s, d, root, _, _) = setup("lite-missing");
    std::fs::remove_file(d.join("shot.mov")).unwrap();
    let e = s.execute("export.sendToLite", json!({"format": "h264", "path": "out.mp4"})).unwrap_err().to_string();
    assert!(e.contains("shot.mov") && e.contains("not found"), "{e}");
    assert!(names(&inbox_dir(&root)).is_empty());
    assert!(s.lite_sent.is_empty());
}

#[test]
fn status_follows_what_lite_wrote() {
    let (mut s, _, root, item, _) = setup("lite-status");
    s.execute("media.sendToLite", json!({"item": item.0, "format": "h264", "path": "out.mp4"})).unwrap();
    let id = s.lite_sent[0].id.clone();
    let listed = |s: &mut crate::Session| s.execute("export.lite.status", json!({})).unwrap();
    // still in the inbox: sent
    assert_eq!(listed(&mut s)["jobs"][0]["state"], "sent");
    assert!(crate::lite_handoff::any_open(&s));
    // Lite picked it up (job file moved away) but has not reported yet
    std::fs::remove_file(inbox_dir(&root).join(format!("{id}.rekjob.json"))).unwrap();
    assert_eq!(listed(&mut s)["jobs"][0]["state"], "waiting");
    // Lite reports
    std::fs::create_dir_all(status_dir(&root)).unwrap();
    let write = |state: &str| {
        let st = json!({"schema": "rek.handoff.status/1", "id": id, "state": state, "progress": 0.5, "updatedAt": "2026-11-07T14:03:40Z",
                        "outputs": [{"label": "H.264", "state": state, "progress": 0.5, "path": "G:\\out.mp4", "error": null}], "warnings": [], "error": null});
        std::fs::write(status_dir(&root).join(format!("{id}.status.json")), st.to_string()).unwrap();
    };
    write("running");
    let j = listed(&mut s);
    assert_eq!(j["jobs"][0]["state"], "running");
    assert_eq!(j["jobs"][0]["status"]["outputs"][0]["path"], "G:\\out.mp4");
    assert!(crate::lite_handoff::any_open(&s));
    write("done");
    assert_eq!(state_of(&root, &id, read_status(&root, &id).as_ref()), "done");
    assert!(!crate::lite_handoff::any_open(&s));
    // a hostile id never reads outside the status folder
    assert!(read_status(&root, "..\\..\\secret").is_none());
}

/// Writes the jobs Lite's own test reads (`rek-handoff/tests/clipper_sender.rs`). Only when `REK_LITE_E2E_OUT` names a
/// folder: media, a flat-file job and a timeline job (with its snapshot) are written under it, ready for Lite's inbox reader.
#[test]
fn e2e_jobs_for_lite() {
    let Some(out) = std::env::var_os("REK_LITE_E2E_OUT").map(PathBuf::from) else { return };
    let _ = std::fs::remove_dir_all(&out);
    let media = out.join("media");
    std::fs::create_dir_all(&media).unwrap();
    let a = media.join("a.mov");
    let b = media.join("b.mov");
    make_movie(&a, DemoScene::Aurora, 320, 180, 48);
    make_movie(&b, DemoScene::Plasma, 320, 180, 24);
    let (mut s, items, _seq) = session_with(&[a.as_path(), b.as_path()]);
    s.lite_root = Some(out.join("handoff"));
    let renders = out.join("renders");
    s.execute("media.sendToLite", json!({"item": items[0].0, "format": "h264", "bitrateKbps": 2000, "path": renders.join("flat.mp4").to_string_lossy(), "startSeconds": 0.5, "endSeconds": 1.5}))
        .unwrap();
    s.execute("export.sendToLite", json!({"format": "h264", "bitrateKbps": 2000, "path": renders.join("timeline.mp4").to_string_lossy(), "range": "entire"}))
        .unwrap();
    let sent: Vec<Value> = s.lite_sent.iter().map(|j| json!({"id": j.id, "kind": j.kind, "path": j.path})).collect();
    std::fs::write(out.join("sent.json"), serde_json::to_string_pretty(&sent).unwrap()).unwrap();
}

/// After Lite's test has reported, read what it wrote through this program's own status command.
#[test]
fn e2e_status_from_lite() {
    let Some(out) = std::env::var_os("REK_LITE_E2E_OUT").map(PathBuf::from) else { return };
    let sent = out.join("sent.json");
    let status = out.join("handoff").join("status");
    if !sent.is_file() || !status.is_dir() {
        return;
    }
    let ids: Vec<Value> = read_json(&sent).as_array().cloned().unwrap_or_default();
    let mut s = crate::Session { lite_root: Some(out.join("handoff")), ..Default::default() };
    let mut finished = 0;
    for j in &ids {
        let id = j["id"].as_str().unwrap();
        let r = s.execute("export.lite.status", json!({"id": id})).unwrap();
        let state = r["jobs"][0]["state"].as_str().unwrap_or("").to_string();
        eprintln!("{id}: {state}");
        if state == "done" {
            finished += 1;
            assert!(Path::new(r["jobs"][0]["status"]["outputs"][0]["path"].as_str().unwrap()).is_file());
        }
    }
    if finished > 0 {
        assert_eq!(finished, ids.len(), "Lite finished only some of the jobs");
    }
}

/// Puts two real jobs in Lite's real inbox (`%LOCALAPPDATA%\REK\HandOff\Lite\inbox`) so they can be looked at in the app:
/// only when `REK_LITE_SEND_DEMO` names a folder for the media and the renders. Nothing starts until Start is pressed in Lite.
/// With `REK_LITE_SEND_OPEN` set as well, the timeline job also opens the installed Lite, like the Send button.
#[test]
fn send_demo_jobs_to_the_real_inbox() {
    let Some(out) = std::env::var_os("REK_LITE_SEND_DEMO").map(PathBuf::from) else { return };
    let media = out.join("media");
    std::fs::create_dir_all(&media).unwrap();
    let (a, b) = (media.join("Aurora clip.mov"), media.join("Plasma clip.mov"));
    make_movie(&a, DemoScene::Aurora, 640, 360, 72);
    make_movie(&b, DemoScene::Plasma, 640, 360, 48);
    let (mut s, items, _) = session_with(&[a.as_path(), b.as_path()]);
    let renders = out.join("renders");
    let flat = s
        .execute("media.sendToLite", json!({"item": items[0].0, "format": "h264", "bitrateKbps": 4000, "path": renders.to_string_lossy().to_string() + "\\", "startSeconds": 0.5, "endSeconds": 2.5, "label": "Flat file, H.264, trimmed 0.5 to 2.5 s"}))
        .unwrap();
    let timeline = s
        .execute("export.sendToLite", json!({"format": "h264", "bitrateKbps": 4000, "path": renders.join("Demo timeline.mp4").to_string_lossy(), "range": "entire", "label": "Timeline, H.264", "openLite": std::env::var_os("REK_LITE_SEND_OPEN").is_some()}))
        .unwrap();
    eprintln!("{flat}\n{timeline}");
}

// ---- opening Media Converter Lite -----------------------------------------------------------------------------------

#[test]
fn lite_counts_as_open_only_while_its_running_file_is_fresh() {
    use crate::lite_handoff::{RUNNING_FILE, lite_running};
    let d = tmp_dir("lite-running");
    assert!(!lite_running(&d), "no file: closed");
    let file = d.join(RUNNING_FILE);
    std::fs::write(&file, b"{}").unwrap();
    assert!(lite_running(&d), "just written: open");
    // a file left behind by a Lite that is gone (a minute old)
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    assert!(!lite_running(&d), "stale: closed");
}

#[test]
fn lite_is_not_started_twice() {
    use crate::lite_handoff::{LiteOpen, RUNNING_FILE, open_exe};
    let d = tmp_dir("lite-twice");
    std::fs::write(d.join(RUNNING_FILE), b"{}").unwrap();
    // the program named is never run: Lite says it is open
    assert_eq!(open_exe(&d.join("does-not-matter.exe"), &d), LiteOpen::AlreadyOpen);
}

#[cfg(windows)]
#[test]
fn lite_is_started_when_it_is_not_running() {
    use crate::lite_handoff::{LiteOpen, open_exe};
    let d = tmp_dir("lite-open");
    let stand_in = d.join("REK Stand-in Lite.exe");
    std::fs::copy(r"C:\Windows\System32\hostname.exe", &stand_in).unwrap();
    assert_eq!(open_exe(&stand_in, &d), LiteOpen::Started);
    assert_eq!(open_exe(&d.join("missing.exe"), &d), LiteOpen::Failed);
}

#[test]
fn a_send_with_its_own_hand_off_folder_never_opens_a_program() {
    let (mut s, _d, _root, item, seq) = setup("lite-no-open");
    let a = s.execute("media.sendToLite", json!({"item": item.0, "openLite": true})).unwrap();
    assert!(a.get("lite").is_none(), "{a}");
    let b = s.execute("export.sendToLite", json!({"sequence": seq.0, "openLite": true})).unwrap();
    assert!(b.get("lite").is_none(), "{b}");
}

#[test]
fn what_the_person_is_told_for_each_outcome() {
    for k in ["started", "alreadyOpen", "notInstalled", "failed"] {
        assert!(crate::lite_handoff::lite_note(k).contains("Media Converter Lite"), "{k}");
    }
    assert_eq!(crate::lite_handoff::lite_note(""), "");
}
