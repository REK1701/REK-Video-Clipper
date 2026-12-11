//! Interchange documents (EDL, FCP7 XML, AAF, …) imported while a bin is open in the Project
//! panel land in that bin, as media files do, not at the project root (#2036).

use filmcraft_project::{BinId, ItemId};
use serde_json::{Value, json};

use crate::Session;
use crate::media_test_util::{make_movie, session_with, tmp_dir};

const RATE: &str = "<rate><timebase>24</timebase><ntsc>FALSE</ntsc></rate>";

/// A one-clip FCP7 XML sequence of `shot.mov`.
fn fcp7_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xmeml>
<xmeml version="4">
  <sequence id="sequence-1">
    <name>Cut</name>
    <duration>24</duration>
    {RATE}
    <media>
      <video>
        <format><samplecharacteristics>{RATE}<width>1920</width><height>1080</height></samplecharacteristics></format>
        <track>
          <clipitem id="clipitem-1">
            <name>shot</name>
            {RATE}
            <start>0</start><end>24</end><in>0</in><out>24</out>
            <file id="file-1">
              <name>shot.mov</name>
              <pathurl>shot.mov</pathurl>
              {RATE}
              <duration>24</duration>
            </file>
          </clipitem>
        </track>
      </video>
    </media>
  </sequence>
</xmeml>
"#
    )
}

const EDL: &str = "TITLE: Cut\nFCM: NON-DROP FRAME\n\n001  AX       V     C        00:00:00:00 00:00:01:00 01:00:00:00 01:00:01:00\n* FROM CLIP NAME: shot.mov\n* SOURCE FILE: shot.mov\n";

/// Bins "Avis" ▸ "Kordex", as in the report.
fn nested_bins(s: &mut Session) -> (BinId, BinId) {
    let outer = s.execute("file.newBin", json!({"name": "Avis"})).unwrap()["bin"].as_u64().unwrap();
    let inner = s.execute("file.newBin", json!({"name": "Kordex", "parent": outer})).unwrap()["bin"].as_u64().unwrap();
    (BinId(outer), BinId(inner))
}

/// The items an import added (every one of them: the sequences and the media they use).
fn added(s: &Session, before: &[ItemId]) -> Vec<ItemId> {
    s.project.items.keys().copied().filter(|i| !before.contains(i)).collect()
}

/// Whether `id` is in `bin` or one of its sub-bins (a document's own bins come along inside it).
fn within(s: &Session, bin: BinId, id: ItemId) -> bool {
    let mut all = Vec::new();
    if let Some(b) = s.project.root.find_bin(bin) {
        b.all_items(&mut all);
    }
    all.contains(&id)
}

fn sequences_of(r: &Value) -> Vec<ItemId> {
    let docs = r["documents"].as_array().cloned().unwrap_or_default();
    let mut seqs: Vec<ItemId> = r["sequences"].as_array().cloned().unwrap_or_default().iter().filter_map(Value::as_u64).map(ItemId).collect();
    if seqs.is_empty() {
        seqs = docs.iter().flat_map(|d| d["sequences"].as_array().cloned().unwrap_or_default()).filter_map(|v| v.as_u64()).map(ItemId).collect();
    }
    seqs
}

#[test]
fn an_interchange_document_lands_in_the_bin_it_was_imported_into() {
    let d = tmp_dir("ix-bin");
    make_movie(&d.join("shot.mov"), filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    std::fs::write(d.join("cut.xml"), fcp7_xml()).unwrap();
    std::fs::write(d.join("cut.edl"), EDL).unwrap();
    for doc in ["cut.xml", "cut.edl"] {
        let mut s = Session::default();
        let (_, kordex) = nested_bins(&mut s);
        let before_items: Vec<ItemId> = s.project.items.keys().copied().collect();
        let before = s.project.clone();
        let path = d.join(doc).to_string_lossy().into_owned();
        let r = s.execute("file.import", json!({"paths": [path], "bin": kordex.0})).unwrap();
        let seqs = sequences_of(&r);
        assert_eq!(seqs.len(), 1, "{doc}: {r}");
        let new = added(&s, &before_items);
        assert!(new.len() >= 2, "{doc}: a sequence and its media: {new:?}");
        for id in &new {
            assert!(within(&s, kordex, *id), "{doc}: item {id:?} is in the bin the import was aimed at");
        }
        // the import (and Link Media) undo back to the project as it was
        while *s.project != *before {
            s.execute("edit.undo", json!({})).unwrap();
        }
        assert!(s.project.root.find_bin(kordex).is_some_and(|b| b.children.is_empty()), "{doc}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_interchange_document_aimed_at_an_unknown_bin_lands_at_the_root() {
    let d = tmp_dir("ix-bin-unknown");
    std::fs::write(d.join("cut.xml"), fcp7_xml()).unwrap();
    let mut s = Session::default();
    let (avis, _) = nested_bins(&mut s);
    let before: Vec<ItemId> = s.project.items.keys().copied().collect();
    let path = d.join("cut.xml").to_string_lossy().into_owned();
    s.execute("file.import", json!({"paths": [path], "bin": 987_654_321u64})).unwrap();
    let new = added(&s, &before);
    assert!(!new.is_empty());
    for id in new {
        assert!(!within(&s, avis, id), "item {id:?} is not in a bin it wasn't aimed at");
        assert!(within(&s, s.project.root.id, id), "item {id:?} is in the project");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// AAF goes through the same import, from `file.import` and from `file.importAaf`.
#[test]
fn an_aaf_lands_in_the_bin_from_file_import_and_file_import_aaf() {
    let d = tmp_dir("ix-bin-aaf");
    let a = d.join("a.mov");
    make_movie(&a, filmcraft_media::DemoScene::Aurora, 64, 36, 24);
    let (mut s, _, seq) = session_with(&[&a]);
    let aaf = d.join("cut.aaf").to_string_lossy().into_owned();
    s.execute("file.exportAaf", json!({"path": aaf, "audio": "embedded", "sequence": seq.0})).unwrap();
    for (cmd, params) in [("file.import", json!({"paths": [aaf]})), ("file.importAaf", json!({"path": aaf}))] {
        let mut t = Session::default();
        let (_, kordex) = nested_bins(&mut t);
        let before: Vec<ItemId> = t.project.items.keys().copied().collect();
        let mut params = params;
        params["bin"] = json!(kordex.0);
        let r = t.execute(cmd, params).unwrap();
        assert_eq!(sequences_of(&r).len(), 1, "{cmd}: {r}");
        let new = added(&t, &before);
        assert!(new.len() >= 2, "{cmd}: {new:?}");
        for id in new {
            assert!(within(&t, kordex, id), "{cmd}: item {id:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_import_with_missing_media_asks_for_it_like_opening_a_project_does() {
    let d = tmp_dir("ix-relink-prompt");
    std::fs::write(d.join("cut.xml"), fcp7_xml()).unwrap();
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("cut.xml").to_string_lossy()]})).unwrap();
    assert!(s.offline.prompt, "shot.mov is not there: the Link Media dialog opens");
    assert_eq!(s.offline.missing.len(), 1);

    // with the media in place nothing is asked
    make_movie(&d.join("shot.mov"), filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("cut.xml").to_string_lossy()]})).unwrap();
    assert!(!s.offline.prompt, "everything linked");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn media_a_document_describes_differently_still_links_to_its_file() {
    // The document says the file is 100 frames at 12 per second (interpreted or retimed in the editor's project); the real
    // file is 1 s at 24. Nothing has measured the file yet, so the document's numbers must not refuse it.
    let d = tmp_dir("ix-claimed");
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<xmeml version="4"><sequence id="sequence-1"><name>Cut</name><duration>24</duration><rate><timebase>24</timebase><ntsc>FALSE</ntsc></rate>
<media><video><format><samplecharacteristics><rate><timebase>24</timebase><ntsc>FALSE</ntsc></rate><width>1920</width><height>1080</height></samplecharacteristics></format>
<track><clipitem id="clipitem-1"><name>shot</name><rate><timebase>24</timebase><ntsc>FALSE</ntsc></rate><start>0</start><end>24</end><in>0</in><out>24</out>
<file id="file-1"><name>shot.mov</name><pathurl>file://localhost/Nowhere/shot.mov</pathurl><rate><timebase>12</timebase><ntsc>FALSE</ntsc></rate><duration>100</duration>
<media><video><samplecharacteristics><rate><timebase>12</timebase><ntsc>FALSE</ntsc></rate><width>64</width><height>36</height></samplecharacteristics></video></media></file>
</clipitem></track></video></media></sequence></xmeml>"#;
    std::fs::write(d.join("cut.xml"), xml).unwrap();
    let real = d.join("shot.mov");
    make_movie(&real, filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("cut.xml").to_string_lossy()]})).unwrap();
    let item = s.offline.missing[0];
    let r = s.execute("media.relink", json!({"item": item.0, "path": real.to_string_lossy()})).unwrap();
    assert_eq!(r["relinked"].as_array().map(Vec::len), Some(1), "linked without forcing: {r}");
    assert!(s.offline.missing.is_empty());
    // the file's own numbers replace the document's
    let m = s.project.item(item).unwrap().as_media().unwrap();
    assert!(m.identity.is_some() && (m.info.duration.seconds() - 1.0).abs() < 0.05, "{:?}", m.info.duration);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_premiere_project_imports_and_asks_for_its_missing_media() {
    // the project names its media on a drive that is not here (a project is plain text or gzip: both are read)
    let text = include_str!("../../interchange/tests/fixtures/mini.prproj.xml");
    let d = tmp_dir("ix-prproj");
    std::fs::write(d.join("cut.prproj"), text).unwrap();
    let mut s = Session::default();
    let r = s.execute("file.import", json!({"paths": [d.join("cut.prproj").to_string_lossy()]})).unwrap();
    assert_eq!(r["sequences"].as_array().map(Vec::len), Some(1), "{r}");
    assert_eq!(r["documents"][0]["format"], "Premiere Pro project", "{r}");
    assert!(s.offline.prompt && s.offline.missing.len() == 1, "shot.mp4 is not there: the Link Media dialog opens");
    let seq = s.project.sequence(s.state.active_sequence.unwrap()).unwrap();
    assert_eq!(seq.video_tracks[0].items.len(), 2);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_premiere_project_opens_only_the_media_its_sequences_use() {
    let d = tmp_dir("ix-prproj-used");
    let real = d.join("shot.mov");
    make_movie(&real, filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    let text = include_str!("../../interchange/tests/fixtures/mini.prproj.xml").replace(r"Q:\Nowhere\shot.mp4", &real.to_string_lossy());
    // with a sequence that plays the file it is linked; without one it is only found to be there
    for (name, body, linked) in [("used.prproj", text.clone(), 1), ("unused.prproj", text.replace("<Item Index=\"1\" ObjectURef=\"cpi-seq\"/>", ""), 0)] {
        std::fs::write(d.join(name), body).unwrap();
        let mut s = Session::default();
        let r = s.execute("file.import", json!({"paths": [d.join(name).to_string_lossy()]})).unwrap();
        assert_eq!(r["documents"][0]["linkedMedia"], linked, "{name}: {r}");
        assert_eq!(r["documents"][0]["offlineMedia"].as_array().map(Vec::len), Some(0), "{name}: {r}");
        assert!(!s.offline.prompt, "{name}: the file is there");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_export_check_lists_the_offline_media_a_sequence_plays() {
    let d = tmp_dir("ix-offline-check");
    // a project whose media is not there: the check names it and says why
    std::fs::write(d.join("cut.prproj"), include_str!("../../interchange/tests/fixtures/mini.prproj.xml")).unwrap();
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("cut.prproj").to_string_lossy()]})).unwrap();
    let r = s.execute("export.offlineCheck", json!({})).unwrap();
    let list = r["offline"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{r}");
    assert_eq!((list[0]["status"].as_str(), list[0]["name"].as_str()), (Some("missing"), Some("shot.mp4")), "{r}");
    // with the file in place and readable, nothing is listed
    let real = d.join("shot.mov");
    make_movie(&real, filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    let text = include_str!("../../interchange/tests/fixtures/mini.prproj.xml").replace(r"Q:\Nowhere\shot.mp4", &real.to_string_lossy());
    std::fs::write(d.join("ok.prproj"), text).unwrap();
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("ok.prproj").to_string_lossy()]})).unwrap();
    assert_eq!(s.execute("export.offlineCheck", json!({})).unwrap()["offline"], json!([]));
    // a file that is there but cannot be read is listed as unreadable
    std::fs::write(&real, b"not a movie at all").unwrap();
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("ok.prproj").to_string_lossy()]})).unwrap();
    let r = s.execute("export.offlineCheck", json!({})).unwrap();
    assert_eq!(r["offline"][0]["status"], "unreadable", "{r}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_premiere_projects_bins_come_into_the_project() {
    let d = tmp_dir("ix-prproj-bins");
    std::fs::write(d.join("cut.prproj"), include_str!("../../interchange/tests/fixtures/mini.prproj.xml")).unwrap();
    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [d.join("cut.prproj").to_string_lossy()]})).unwrap();
    let names: Vec<String> =
        s.project.root.children.iter().filter_map(|c| if let filmcraft_project::BinEntry::Bin(b) = c { Some(b.name.clone()) } else { None }).collect();
    assert!(names.iter().any(|n| n == "Footage"), "the Footage bin is in the project: {names:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Poll the background imports until one ends (the worker threads need a moment).
fn wait_for_import(s: &mut Session) -> (String, crate::Result<Value>) {
    for _ in 0..2_000 {
        if let Some(done) = s.poll_document_imports().into_iter().next() {
            return done;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the background import did not end");
}

/// A document imported in the background (File ▸ Import in the app: a Premiere project can take a minute) comes in as
/// the same import does before it returns, with a job on the status bar that counts its media files.
#[test]
fn a_background_import_brings_in_what_an_import_does_with_a_job_for_its_progress() {
    let d = tmp_dir("ix-background");
    make_movie(&d.join("shot.mov"), filmcraft_media::DemoScene::OceanSunset, 64, 36, 24);
    std::fs::write(d.join("cut.xml"), fcp7_xml()).unwrap();
    let path = d.join("cut.xml").to_string_lossy().into_owned();

    let mut now = Session::default();
    let at_once = now.execute("file.import", json!({"paths": [path]})).unwrap();

    let mut s = Session::default();
    let before: Vec<ItemId> = s.project.items.keys().copied().collect();
    let r = s.execute("file.import", json!({"paths": [path], "background": true})).unwrap();
    let job = r["importing"][0]["job"].as_u64().unwrap();
    assert!(sequences_of(&r).is_empty(), "nothing is in yet: {r}");
    let (ended, result) = wait_for_import(&mut s);
    assert_eq!(ended, path);
    let doc = result.unwrap();
    let first = &at_once["documents"][0];
    for k in ["format", "linkedMedia", "offlineMedia", "report"] {
        assert_eq!(doc[k], first[k], "{k}");
    }
    assert_eq!(doc["linkedMedia"], json!(1));
    let seqs: Vec<ItemId> = doc["sequences"].as_array().unwrap().iter().filter_map(Value::as_u64).map(ItemId).collect();
    assert_eq!(seqs.len(), 1);
    assert_eq!(s.state.active_sequence, seqs.first().copied(), "its sequence is opened");
    assert_eq!(added(&s, &before).len(), now.project.items.len() - Session::default().project.items.len(), "the same items came in");
    let j = s.jobs.iter().find(|j| j.id == job).unwrap();
    assert!(j.label.starts_with("Importing cut.xml"));
    assert!(j.progress.finished.load(std::sync::atomic::Ordering::Relaxed));
    assert!((j.progress.fraction() - 1.0).abs() < 1e-6, "{}", j.progress.fraction());
    assert!(matches!(&*j.result.lock().unwrap(), Some(Ok(_))));
    assert!(s.document_imports.is_empty());
    // its import and Link Media undo as one import does
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(added(&s, &before).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// Cancel while the document is read ends the import with nothing brought in; a project opened while it is read does
/// not get it; a document that can't be read says why.
#[test]
fn a_background_import_cancelled_or_overtaken_by_another_project_brings_nothing_in() {
    let d = tmp_dir("ix-background-cancel");
    std::fs::write(d.join("cut.xml"), fcp7_xml()).unwrap();
    std::fs::write(d.join("bad.xml"), "<?xml version=\"1.0\"?><xmeml version=\"4\"><sequence><rate><timebase>0</timebase></rate>").unwrap();
    let path = d.join("cut.xml").to_string_lossy().into_owned();

    let mut s = Session::default();
    let before: Vec<ItemId> = s.project.items.keys().copied().collect();
    let r = s.execute("file.import", json!({"paths": [path], "background": true})).unwrap();
    let job = r["importing"][0]["job"].as_u64().unwrap();
    s.jobs.iter().find(|j| j.id == job).unwrap().progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let (_, result) = wait_for_import(&mut s);
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert!(added(&s, &before).is_empty());
    assert!(s.jobs.iter().find(|j| j.id == job).unwrap().progress.finished.load(std::sync::atomic::Ordering::Relaxed));

    let mut s = Session::default();
    s.execute("file.import", json!({"paths": [path], "background": true})).unwrap();
    s.execute("file.newProject", json!({"name": "Other"})).unwrap();
    let before: Vec<ItemId> = s.project.items.keys().copied().collect();
    let (_, result) = wait_for_import(&mut s);
    assert!(result.unwrap_err().to_string().contains("another project"));
    assert!(added(&s, &before).is_empty(), "the other project does not get it");

    let mut s = Session::default();
    let bad = d.join("bad.xml").to_string_lossy().into_owned();
    match s.execute("file.import", json!({"paths": [bad], "background": true})) {
        // refused before it starts
        Err(e) => assert!(e.to_string().contains("bad.xml"), "{e}"),
        Ok(r) if r["importing"].is_array() => {
            let (_, result) = wait_for_import(&mut s);
            assert!(result.unwrap_err().to_string().contains("bad.xml"));
        }
        Ok(r) => assert!(!r["errors"].as_array().unwrap().is_empty(), "{r}"),
    }
    let _ = std::fs::remove_dir_all(&d);
}
