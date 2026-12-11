//! Interchange documents (CMX 3600 EDL, FCP7 XML, FCPXML, OTIO, AAF, OMF) ↔ the session's project.

use serde_json::{Value, json};

use filmcraft_interchange::{ExportOptions, Format, ImportOptions};
use filmcraft_project::{BinId, ItemId, ItemKind, MediaRef};

use crate::{EngineError, Result, Session};

/// File extensions of the interchange documents `file.import` reads (lower case). The Media
/// Browser lists the same set.
pub const EXTENSIONS: [&str; 8] = ["edl", "xml", "fcpxml", "otio", "aaf", "omf", "omfi", "prproj"];

/// The interchange format of a file, if it is one (by content, with the extension as a hint).
pub fn detect(path: &str, bytes: &[u8]) -> Option<Format> {
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !ext.as_deref().is_some_and(|e| EXTENSIONS.contains(&e)) {
        return None;
    }
    filmcraft_interchange::detect(bytes, ext.as_deref())
}

fn report_json(r: &filmcraft_interchange::Report) -> Vec<String> {
    r.entries.iter().map(|e| if e.count > 1 { format!("{} (×{})", e.message, e.count) } else { e.message.clone() }).collect()
}

/// The items the sequences added by an import play (the ones not in `before`).
fn used_items(p: &filmcraft_project::Project, before: &std::collections::HashSet<ItemId>) -> std::collections::HashSet<ItemId> {
    p.items
        .values()
        .filter(|i| !before.contains(&i.id))
        .filter_map(|i| i.as_sequence())
        .flat_map(|seq| seq.all_tracks())
        .flat_map(|t| t.items.iter().map(|c| c.item))
        .collect()
}

fn is_file_media(item: &filmcraft_project::ProjectItem) -> bool {
    matches!(&item.kind, ItemKind::Media(m) if matches!(m.media, MediaRef::File { .. }))
}

/// Write embedded audio without replacing an occupied path; return the path used. A numbered
/// name changes only the file name: the folder keeps its separators as written (`/` or `\`).
fn write_embedded_audio(services: &dyn crate::Services, path: &str, wav: &[u8]) -> Result<String> {
    let (folder, name) = path.split_at(path.rfind(['/', '\\']).map_or(0, |i| i + 1));
    if matches!(name, "" | "." | "..") {
        return Err(EngineError::Other(format!("{path}: missing audio file name")));
    }
    let (stem, extension) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    for number in 1..=1_000 {
        let candidate = if number == 1 { path.to_owned() } else { format!("{folder}{stem} ({number}){extension}") };
        match services.write_file_new(&candidate, wav) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(EngineError::Other(format!("{candidate}: {e}"))),
        }
    }
    Err(EngineError::Other(format!("{path}: no unused embedded-audio filename after 1000 attempts")))
}

/// A document read and checked, not yet in the project (the slow part of reading it, which needs no session).
pub struct Parsed {
    path: String,
    format: Format,
    name: String,
    fragment: filmcraft_interchange::Imported,
    report: filmcraft_interchange::Report,
}

/// A document merged into the project whose media files are still to be opened.
pub struct Merged {
    format: Format,
    seqs: Vec<ItemId>,
    before: std::collections::HashSet<ItemId>,
    report: filmcraft_interchange::Report,
    /// (item, path as the document names it, the file it was followed to)
    to_open: Vec<(ItemId, String, String)>,
    offline: Vec<String>,
}

/// A media file opened for a [`Merged`] document.
pub struct Opened {
    id: ItemId,
    path: String,
    src: filmcraft_media::SharedSource,
    info: filmcraft_media::MediaInfo,
    identity: Option<filmcraft_project::MediaIdentity>,
}

impl Merged {
    /// How many media files are still to be opened.
    pub fn files(&self) -> usize {
        self.to_open.len()
    }
}

/// Read a document (no session needed: this runs on a worker thread for a background import). AAF and OMF may embed
/// audio: it is written next to the document, where its media items point.
pub fn parse(services: &dyn crate::Services, path: &str, bytes: &[u8], format: Format) -> Result<Parsed> {
    let p = std::path::Path::new(path);
    // A relative document is taken from the working directory, as `doc_path::resolve` takes it.
    // Its media paths then come out absolute, and following them as paths stored in the document
    // doesn't join its folder a second time (#4001).
    let document = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let opts = ImportOptions {
        base_dir: document.parent().map(|d| d.to_string_lossy().to_string()),
        name: p.file_stem().map(|n| n.to_string_lossy().to_string()),
        ..Default::default()
    };
    let (fragment, report) = match format {
        // AAF / OMF may embed audio: write it next to the document (the media items point there)
        Format::Aaf | Format::Omf => {
            let r = if format == Format::Aaf { filmcraft_interchange::aaf::import(bytes, &opts) } else { filmcraft_interchange::omf::import(bytes, &opts) };
            let (mut fragment, extracted, report) = r.map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
            for m in extracted {
                let media = fragment
                    .project
                    .item_mut(m.item)
                    .and_then(|item| item.as_media_mut())
                    .ok_or_else(|| EngineError::Other(format!("{}: embedded audio has no media item", m.path)))?;
                let written_path = write_embedded_audio(services, &m.path, &m.wav)?;
                if written_path != m.path {
                    media.media = MediaRef::File { path: written_path };
                }
            }
            (fragment, report)
        }
        _ => filmcraft_interchange::import_with(bytes, format, &opts).map_err(|e| EngineError::Other(format!("{path}: {e}")))?,
    };
    for item in fragment.project.items.values() {
        if let ItemKind::Sequence(sequence) = &item.kind {
            sequence.settings.validate().map_err(|e| EngineError::Other(format!("{path}: invalid imported sequence settings: {e}")))?;
        }
    }
    let name = opts.name.clone().unwrap_or_else(|| format.name().to_string());
    Ok(Parsed { path: path.to_string(), format, name, fragment, report })
}

/// Merge a read document into the project (one undo step) and list the media files to open: the ones its
/// sequences use. The rest are only checked to be there.
pub fn merge(s: &mut Session, parsed: Parsed, bin: Option<BinId>) -> Result<Merged> {
    let Parsed { path, format, name, fragment, report } = parsed;
    let before: std::collections::HashSet<ItemId> = s.project.items.keys().copied().collect();
    let seqs = s.edit(&format!("Import {name}"), |proj, _| {
        let seqs = filmcraft_interchange::merge_into(proj, fragment, bin);
        // A document that sets only some Motion parameters leaves the others at their "auto"
        // (NaN) defaults. Resolve them as placing a clip does, for every format. A media file's
        // picture size is only what the document says so far (an EDL says nothing: the importer
        // assumes the sequence size), so its clips' anchors wait for Link Media below.
        proj.resolve_placed_auto_points(|seq| !before.contains(&seq), |source| !is_file_media(source));
        Ok(seqs)
    })?;
    // Link media: probe each new file-backed item that exists, through the host's reader as a
    // direct import does (only the container index is read now, not the whole file: #461).
    let new_media: Vec<(ItemId, String)> = s
        .project
        .items
        .values()
        .filter(|i| !before.contains(&i.id))
        .filter_map(|i| match &i.kind {
            ItemKind::Media(m) => match &m.media {
                MediaRef::File { path } => Some((i.id, path.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // The document's media paths are opened as stored paths of the document.
    s.media.add_stored_paths(new_media.iter().map(|(_, p)| p.clone()), Some(&path));
    // A Premiere project lists every file in its bins (thousands on a long project, most of them unused): the files the
    // sequences use are opened now; the rest are only checked to be there, and open when something uses them (opening
    // them all would read the whole media drive).
    let used = (format == Format::Prproj).then(|| used_items(&s.project, &before));
    let mut to_open = Vec::new();
    let mut offline = Vec::new();
    for (id, mpath) in new_media {
        let file = match s.media.follow(&mpath) {
            Ok(file) => file,
            Err(why) => {
                log::warn!("{mpath} is not opened: {why}");
                offline.push(mpath);
                continue;
            }
        };
        if used.as_ref().is_some_and(|u| !u.contains(&id)) {
            if s.services.file_size(&file).is_err() {
                offline.push(mpath);
            }
            continue;
        }
        to_open.push((id, mpath, file));
    }
    Ok(Merged { format, seqs, before, report, to_open, offline })
}

/// Open a merged document's media files (no session needed: this runs on a worker thread for a background import).
/// `progress` counts the files; when it is cancelled the files not reached yet are left to open when something uses
/// them, as the ones no sequence uses are.
pub fn open_media(
    pool: &crate::media_pool::MediaPool,
    services: &dyn crate::Services,
    merged: &mut Merged,
    progress: Option<&filmcraft_export::Progress>,
) -> Vec<Opened> {
    use std::sync::atomic::Ordering;
    let mut opened = Vec::new();
    for (id, mpath, file) in std::mem::take(&mut merged.to_open) {
        if progress.is_some_and(|p| p.cancel.load(Ordering::Relaxed)) {
            continue;
        }
        match pool.open_file(&file, services).ok() {
            Some(src) => {
                let info = src.info().clone();
                let identity = crate::relink::identity_of(services, &file).ok();
                opened.push(Opened { id, path: mpath, src, info, identity });
            }
            None => merged.offline.push(mpath),
        }
        if let Some(p) = progress {
            p.done.fetch_add(1, Ordering::Relaxed);
        }
    }
    opened
}

/// Take a merged document's opened media files into the project (one edit for all of them: an edit per file copied the
/// whole project and its undo step once a file, which took minutes on a project of a few hundred sequences), ask for
/// the missing ones, and open its first sequence. Returns what `file.import` reports for the document.
pub fn finish(s: &mut Session, merged: Merged, opened: Vec<Opened>) -> Result<Value> {
    let Merged { format, seqs, before, report, offline, .. } = merged;
    // an item the document brought in that is gone by now (undone while its files were opened) is not linked
    let opened: Vec<Opened> = opened.into_iter().filter(|o| s.project.items.contains_key(&o.id)).collect();
    let linked = opened.len();
    if !opened.is_empty() {
        let ids: std::collections::HashSet<ItemId> = opened.iter().map(|o| o.id).collect();
        s.edit("Link Media", |proj, _| {
            for o in &opened {
                let rebase = (format == Format::Edl).then_some(o.info.start_timecode).flatten();
                if let Some(item) = proj.items.get_mut(&o.id)
                    && let ItemKind::Media(m) = &mut item.kind
                {
                    let rate = o.info.video.as_ref().map(|v| v.frame_rate);
                    m.info = o.info.clone();
                    m.offline = false;
                    m.identity = o.identity;
                    if let (Some(tc), Some(rate)) = (rebase, rate) {
                        filmcraft_interchange::rebase_source_timecode(proj, o.id, tc, rate);
                    }
                }
            }
            // the picture sizes are now the files' own: centre the anchors of their clips in them
            proj.resolve_placed_auto_points(|seq| !before.contains(&seq), |source| ids.contains(&source.id));
            Ok(())
        })?;
        for o in opened {
            s.media.insert_file(o.id, &o.path, o.src);
        }
    }
    // Media the document names that is not where it says: ask for it, as opening a project does (Link Media searches a
    // chosen folder for the files by name and relinks the rest of them in one go).
    if !offline.is_empty() {
        crate::relink::refresh(s);
        s.offline.prompt = !s.offline.missing.is_empty();
    }
    let seqs: Vec<ItemId> = seqs.into_iter().filter(|q| s.project.items.contains_key(q)).collect();
    if let Some(&first) = seqs.first() {
        s.state.active_sequence = Some(first);
        if !s.state.open_sequences.contains(&first) {
            s.state.open_sequences.push(first);
        }
    }
    Ok(json!({
        "format": format.name(),
        "sequences": seqs.iter().map(|i| i.0).collect::<Vec<_>>(),
        "linkedMedia": linked,
        "offlineMedia": offline,
        "report": report_json(&report),
    }))
}

/// Import a document: merge its bins, media and sequences into the project (one undo step), then
/// link each media file that exists on disk. Returns the new sequences. The document's items go
/// into `bin` (the Project panel's current bin, as for media files); the root when it is `None`
/// or no longer exists.
pub fn import(s: &mut Session, path: &str, bytes: &[u8], format: Format, bin: Option<BinId>) -> Result<Value> {
    let parsed = parse(&*s.services, path, bytes, format)?;
    let mut merged = merge(s, parsed, bin)?;
    let media = s.media.clone();
    let services = s.services.clone();
    let opened = open_media(&media, &*services, &mut merged, None);
    finish(s, merged, opened)
}

/// A document import running in the background ([`start_import`]): read on a worker thread, merged into the project
/// between frames, its media files opened on a worker thread, then taken in ([`Session::poll_document_imports`]).
pub struct BackgroundImport {
    pub job: crate::Job,
    path: String,
    bin: Option<BinId>,
    /// The project it goes into: a project opened or started meanwhile does not get it.
    epoch: u64,
    stage: Stage,
}

type Slot<T> = std::sync::Arc<std::sync::Mutex<Option<T>>>;

enum Stage {
    Reading(Slot<Result<Parsed>>),
    Opening(Slot<(Merged, Vec<Opened>)>),
}

/// The share of the progress bar reading the document takes (opening its media files takes the rest).
const READ_SHARE: u64 = 20;

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
}

/// Run `work` on a worker thread (at once where there are none: the web app), its result in the returned slot; a
/// panic in it ends the job with an error instead of the app.
fn on_worker<T: Send + 'static>(job: &crate::Job, work: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Default::default();
    let out = slot.clone();
    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), move || {
        let r = work();
        *out.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(r);
    });
    if cfg!(target_arch = "wasm32") {
        run();
    } else if let Err(e) = std::thread::Builder::new().name("document-import".into()).spawn(run) {
        let e = format!("could not start the import: {e}");
        *job.progress.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(e.clone());
        job.progress.finished.store(true, std::sync::atomic::Ordering::Relaxed);
        *job.result.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Err(e));
    }
    slot
}

/// Start importing a document in the background, with a job on the status bar (progress and Cancel). Returns the job.
pub fn start_import(s: &mut Session, path: &str, bytes: Vec<u8>, format: Format, bin: Option<BinId>) -> u64 {
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let job = crate::Job { id, label: format!("Importing {name}"), progress: Default::default(), result: Default::default() };
    job.progress.total.store(READ_SHARE, std::sync::atomic::Ordering::Relaxed);
    *job.progress.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = "Reading the project".into();
    let services = s.services.clone();
    let doc = path.to_string();
    let slot = on_worker(&job, move || parse(&*services, &doc, &bytes, format));
    s.jobs.push(job.clone());
    s.document_imports.push(BackgroundImport { job, path: path.to_string(), bin, epoch: s.document_epoch, stage: Stage::Reading(slot) });
    id
}

fn end_job(job: &crate::Job, r: &Result<Value>) {
    use std::sync::PoisonError;
    let res = match r {
        Ok(_) => Ok(filmcraft_export::Report { path: String::new(), frames: 0, seconds: 0.0, bytes: 0, render_fps: 0.0, extra_files: Vec::new() }),
        Err(e) => {
            *job.progress.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.to_string());
            Err(e.to_string())
        }
    };
    job.progress.finished.store(true, std::sync::atomic::Ordering::Relaxed);
    *job.result.lock().unwrap_or_else(PoisonError::into_inner) = Some(res);
}

impl Session {
    /// Advance the background document imports; returns each one that ended: its path and what `file.import`
    /// reports for it (or why it failed or was cancelled). The host calls this between frames.
    pub fn poll_document_imports(&mut self) -> Vec<(String, Result<Value>)> {
        use std::sync::atomic::Ordering;
        let mut ended = Vec::new();
        let mut i = 0;
        while i < self.document_imports.len() {
            let Some(imp) = self.document_imports.get(i) else { break };
            let job = imp.job.clone();
            // a worker that panicked (or could not start) has ended the job already: the import ends with its error
            if job.progress.finished.load(Ordering::Relaxed) {
                let imp = self.document_imports.remove(i);
                let e = job.progress.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone().unwrap_or_else(|| "the import stopped".into());
                let r = Err(EngineError::Other(format!("{}: {e}", imp.path)));
                ended.push((imp.path, r));
                continue;
            }
            // Cancel while the document is read ends it at once (the worker's result is dropped when it comes); once
            // it is in the project, Cancel stops opening its files and the rest open when something uses them
            if matches!(imp.stage, Stage::Reading(_)) && job.progress.cancel.load(Ordering::Relaxed) {
                let imp = self.document_imports.remove(i);
                let r = Err(EngineError::Other(format!("{}: import cancelled", imp.path)));
                end_job(&job, &r);
                ended.push((imp.path, r));
                continue;
            }
            let step = match &imp.stage {
                Stage::Reading(slot) => take(slot).map(|r| (Some(r), None)),
                Stage::Opening(slot) => take(slot).map(|r| (None, Some(r))),
            };
            let Some((read, opened)) = step else {
                i += 1;
                continue;
            };
            let (path, bin, epoch) = (imp.path.clone(), imp.bin, imp.epoch);
            if let Some(read) = read {
                let merged = read.and_then(|parsed| {
                    if epoch != self.document_epoch {
                        return Err(EngineError::Other(format!("{path}: not imported: another project was opened while it was read")));
                    }
                    merge(self, parsed, bin)
                });
                match merged {
                    Ok(mut merged) => {
                        let files = merged.files() as u64;
                        job.progress.total.store(READ_SHARE + files, Ordering::Relaxed);
                        job.progress.done.store(READ_SHARE, Ordering::Relaxed);
                        *job.progress.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = format!("Linking {files} media files");
                        let (pool, services, worker_job) = (self.media.clone(), self.services.clone(), job.clone());
                        let slot = on_worker(&job, move || {
                            let opened = open_media(&pool, &*services, &mut merged, Some(&worker_job.progress));
                            (merged, opened)
                        });
                        if let Some(imp) = self.document_imports.get_mut(i) {
                            imp.stage = Stage::Opening(slot);
                        }
                        i += 1;
                    }
                    Err(e) => {
                        let r = Err(e);
                        end_job(&job, &r);
                        self.document_imports.remove(i);
                        ended.push((path, r));
                    }
                }
                continue;
            }
            let Some((merged, opened)) = opened else { continue };
            self.document_imports.remove(i);
            let r = if epoch == self.document_epoch {
                finish(self, merged, opened)
            } else {
                Err(EngineError::Other(format!("{path}: its media was not linked: another project was opened meanwhile")))
            };
            end_job(&job, &r);
            ended.push((path, r));
        }
        ended
    }
}

/// `file.exportInterchange {format: "edl"|"xml"|"fcpxml"|"otio"|"aaf"|"omf" = "xml", path, sequence?}`
pub fn export(s: &mut Session, p: &Value) -> Result<Value> {
    // FCP7 XML only when no format is asked for: a format we don't know is an error, not XML.
    // The names are the documented ones (each format's extension, in either case) and nothing
    // else, so the error can list exactly what is accepted.
    let format = match p.get("format") {
        None | Some(Value::Null) => Format::Fcp7Xml,
        Some(v) => v
            .as_str()
            .and_then(|name| Format::ALL.into_iter().filter(|f| f.can_export()).find(|f| f.extension().eq_ignore_ascii_case(name)))
            .ok_or_else(|| {
                let names: Vec<&str> = Format::ALL.iter().filter(|f| f.can_export()).map(|f| f.extension()).collect();
                crate::commands::bad("file.exportInterchange", format!("unknown format {v}: use one of {}", names.join(", ")))
            })?,
    };
    let path = p.get("path").and_then(Value::as_str).ok_or_else(|| EngineError::Other("need `path`".into()))?.to_string();
    let seq = p.get("sequence").and_then(Value::as_u64).map(ItemId).or(s.state.active_sequence).ok_or(EngineError::NoSequence)?;
    let opts = ExportOptions {
        relative_to: std::path::Path::new(&path).parent().map(|d| d.to_string_lossy().to_string()),
        name: s.project.item(seq).map(|i| i.name.clone()),
        ..Default::default()
    };
    let (bytes, report) = filmcraft_interchange::export(&s.project, seq, format, &opts).map_err(|e| EngineError::Other(e.to_string()))?;
    s.services.write_file(&path, &bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(json!({"path": path, "bytes": bytes.len(), "report": report_json(&report)}))
}

#[cfg(test)]
mod embedded_audio_tests {
    use std::collections::HashMap;
    use std::io;
    use std::sync::{Arc, Mutex};

    use crate::{Services, Session};

    use super::write_embedded_audio;

    #[derive(Default)]
    struct VirtualFiles(Mutex<HashMap<String, Vec<u8>>>);

    impl Services for VirtualFiles {
        fn read_file(&self, path: &str) -> io::Result<Vec<u8>> {
            self.0.lock().unwrap().get(path).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
        }

        fn write_file(&self, path: &str, data: &[u8]) -> io::Result<()> {
            self.0.lock().unwrap().insert(path.to_owned(), data.to_vec());
            Ok(())
        }

        fn write_file_new(&self, path: &str, data: &[u8]) -> io::Result<()> {
            let mut files = self.0.lock().unwrap();
            if files.contains_key(path) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            files.insert(path.to_owned(), data.to_vec());
            Ok(())
        }
    }

    #[test]
    fn virtual_extraction_keeps_existing_media() {
        let files = Arc::new(VirtualFiles::default());
        files.0.lock().unwrap().insert("/files/cut Audio.wav".into(), b"first".to_vec());
        files.0.lock().unwrap().insert("/files/cut Audio (2).wav".into(), b"second".to_vec());
        let session = Session::new(files.clone());
        let path = write_embedded_audio(&*session.services, "/files/cut Audio.wav", b"new audio").unwrap();
        assert_eq!(path, "/files/cut Audio (3).wav");
        let stored = files.0.lock().unwrap();
        assert_eq!(stored["/files/cut Audio.wav"], b"first");
        assert_eq!(stored["/files/cut Audio (2).wav"], b"second");
        assert_eq!(stored["/files/cut Audio (3).wav"], b"new audio");
    }

    #[test]
    fn numbered_names_keep_the_path_separators() {
        for path in ["C:/files/cut Audio.wav", "C:\\files\\cut Audio.wav"] {
            let files = Arc::new(VirtualFiles::default());
            files.0.lock().unwrap().insert(path.into(), b"first".to_vec());
            let session = Session::new(files.clone());
            let numbered = write_embedded_audio(&*session.services, path, b"new audio").unwrap();
            assert_eq!(numbered, path.replace("cut Audio.wav", "cut Audio (2).wav"));
            assert_eq!(files.0.lock().unwrap()[path], b"first");
        }
    }
}
