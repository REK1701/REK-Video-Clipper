//! Media paths stored in a document (a project, a project template, an interchange file) reach
//! the file system only through [`resolve`]: a relative path is taken from the document's folder,
//! and only local files, or files on the network share the document itself is on, are opened (see
//! `craft_docpath`). A refused path is handled like a missing file: the item renders the offline
//! slate and File ▸ Link Media… can reconnect it.
//!
//! Paths the user picks in this session (import, Link Media, file dialogs, the control channel)
//! are not stored-document paths and are followed as given. The media pool tells them apart
//! ([`crate::MediaPool::follow`]): it records the paths of each document it loads, with that
//! document, and forgets a path once the user picks it again.
//!
//! A saved project stores media beside it relative to the project file, so a project and its media move together between
//! drives, shares and computers ([`project_for_document`]), and keeps each one's full path as the fallback for a project
//! file copied away from its media. Opening turns them back into full paths ([`absolutize`]): a loaded project always
//! holds paths that can be opened.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use filmcraft_project::{MediaRef, Project, SavedMediaPaths};

pub use craft_docpath::Refused;

/// Why a stored path is not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotFollowed {
    /// The path is not a local file, or is not on the document's own share.
    Refused(Refused),
    /// The path is relative and the document has no file to take it from.
    NoDocumentFolder,
}

impl fmt::Display for NotFollowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(r) => r.fmt(f),
            Self::NoDocumentFolder => f.write_str("the path is relative and the project has not been saved"),
        }
    }
}

impl std::error::Error for NotFollowed {}

/// Settings ▸ Media ▸ Find media: which of a media file's two saved paths a project tries first
/// when it opens, the one relative to the project file or the absolute one (#5568). The other is
/// the fallback. It matters only when both name a file, e.g. a template folder copied whole while
/// the original is still in place: relative first uses the copy's media.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FindMedia {
    #[default]
    RelativeFirst,
    SavedLocationFirst,
}

impl FindMedia {
    /// The preference value (`media.findMedia`); anything unknown is the default.
    pub fn from_pref(value: &str) -> Self {
        if value == "savedLocationFirst" { Self::SavedLocationFirst } else { Self::RelativeFirst }
    }

    /// The session's choice.
    pub(crate) fn of(s: &crate::Session) -> Self {
        Self::from_pref(&s.prefs.media.find_media)
    }
}

/// The file to open for `stored`, a path or `file:` URL stored in the document at `document`
/// (None: a document without a file). A relative `document` is taken from the working directory,
/// where it was opened from.
pub fn resolve(stored: &str, document: Option<&Path>) -> Result<String, NotFollowed> {
    let document = document.filter(|d| !d.as_os_str().is_empty()).map(|d| std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()));
    let path: PathBuf = match craft_docpath::resolve_absolute(stored, document.as_deref()) {
        Ok(path) => path,
        // Without a document, a relative path resolves but stays relative.
        Err(Refused::Invalid) if document.is_none() && craft_docpath::resolve(stored, None).is_ok_and(|p| !foreign_root(&p)) => {
            return Err(NotFollowed::NoDocumentFolder);
        }
        Err(r) => return Err(NotFollowed::Refused(r)),
    };
    path.into_os_string().into_string().map_err(|_| NotFollowed::Refused(Refused::Invalid))
}

/// `p` with every media and proxy `File` path in its stored form for a document written to
/// `document` (see `store_with_absolute`): paths beside the document are stored relative to its folder, so a
/// project and its media move together between drives, shares and machines. `document` = None (a
/// document without a file) keeps the paths as they are.
pub(crate) fn project_for_document<'p>(
    p: &'p Project,
    document: Option<&str>,
    follow: impl Fn(&str) -> Result<String, NotFollowed>,
) -> std::borrow::Cow<'p, Project> {
    // The web host opens only the files the user gave it, under their own virtual paths: a stored
    // path is the key, so it is stored as given.
    if cfg!(target_arch = "wasm32") {
        return std::borrow::Cow::Borrowed(p);
    }
    let Some(document) = document.filter(|d| !d.is_empty()).map(PathBuf::from) else {
        return std::borrow::Cow::Borrowed(p);
    };
    let document = std::path::absolute(&document).unwrap_or(document);
    let mut out = p.clone();
    let mut saved = BTreeMap::new();
    for (id, it) in &mut out.items {
        let Some(m) = it.as_media_mut() else { continue };
        let mut entry = SavedMediaPaths::default();
        if let MediaRef::File { path } = &mut m.media {
            (*path, entry.media) = store_with_absolute(path, &document, &follow);
        }
        if let Some(MediaRef::File { path }) = &mut m.proxy {
            (*path, entry.proxy) = store_with_absolute(path, &document, &follow);
        }
        if entry != SavedMediaPaths::default() {
            saved.insert(*id, entry);
        }
    }
    out.saved_media_paths = saved;
    std::borrow::Cow::Owned(out)
}

/// Give each stored `File` path of `p` its file, resolved against `document` ([`resolve`]): a
/// loaded project holds openable paths, the stored form is only what a document writes. Where the
/// document also saved an absolute path ([`Project::saved_media_paths`]), the two are tried in the
/// `find` order and the first that names an existing file wins; with neither there, the relative
/// one is kept. A path that cannot be followed stays as stored — the media pool records it with
/// the document and refuses it, so the item reads as missing rather than opening something else.
pub(crate) fn absolutize(p: &mut Project, document: Option<&str>, find: FindMedia) {
    // The saved paths are used up here on every host: a project that kept them in memory would
    // write them back beside paths relinked since, and a later open could pick the old file.
    let saved = std::mem::take(&mut p.saved_media_paths);
    // Web stored paths are the keys of the files the user gave the host: they stay as stored.
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let document = document.filter(|d| !d.is_empty()).map(PathBuf::from);
    // Only a regular file counts, as in the missing-media check (`Services::file_size`): a folder
    // at one path must not stop the other from being tried.
    let exists = |file: &str| Path::new(file).is_file();
    for (id, it) in &mut p.items {
        let Some(m) = it.as_media_mut() else { continue };
        let entry = saved.get(id);
        if let MediaRef::File { path } = &mut m.media
            && let Some(file) = open_path(path, entry.and_then(|e| e.media.as_deref()), document.as_deref(), find, exists)
        {
            *path = file;
        }
        if let Some(MediaRef::File { path }) = &mut m.proxy
            && let Some(file) = open_path(path, entry.and_then(|e| e.proxy.as_deref()), document.as_deref(), find, exists)
        {
            *path = file;
        }
    }
}

/// The file to open for media `stored` in the document at `document`, with `saved`, the absolute
/// path the document kept for it, as the other choice (`absolutize`). Both go through
/// [`resolve`], so the fallback follows the same rules as any stored path. None: `stored` cannot
/// be followed and nothing else names a file.
fn open_path(stored: &str, saved: Option<&str>, document: Option<&Path>, find: FindMedia, exists: impl Fn(&str) -> bool) -> Option<String> {
    let relative = resolve(stored, document).ok();
    let Some(saved) = saved.and_then(|a| resolve(a, document).ok()) else {
        return relative;
    };
    let order = match find {
        FindMedia::RelativeFirst => [relative.clone(), Some(saved)],
        FindMedia::SavedLocationFirst => [Some(saved), relative.clone()],
    };
    order.into_iter().flatten().find(|f| exists(f)).or(relative)
}

/// The string to store for `path` in a document at `document` (made absolute by the caller):
/// `follow` resolves the path against the document it was stored in ([`crate::MediaPool::follow`],
/// which knows each stored path's document), then the resolved file is written relative to
/// `document`'s folder when [`resolve`] takes it back to the same file — the form that survives
/// the project and its media moving together. Anything else keeps an absolute path: a file on
/// another drive or share cannot be reached relatively, and a path `follow` cannot resolve is
/// stored as it was. With it comes the absolute path of the file when the stored form is
/// relative: the document keeps it as the fallback for a copy of the file that lands away from
/// its media (#5568).
pub(crate) fn store_with_absolute(path: &str, document: &Path, follow: impl Fn(&str) -> Result<String, NotFollowed>) -> (String, Option<String>) {
    let Ok(file) = follow(path) else { return (path.to_string(), None) };
    if !Path::new(&file).is_absolute() {
        return (path.to_string(), None);
    }
    // `follow` returns stored paths already normalised; a path the user gave is normalised here so
    // the round-trip check below compares like with like (`resolve` renders `.`/`..` away).
    let file = resolve(&file, None).unwrap_or(file);
    if let Some(rel) = relative(Path::new(&file), document)
        && resolve(&rel, Some(document)).as_deref() == Ok(file.as_str())
    {
        return (rel, Some(file));
    }
    (file, None)
}

/// `target` relative to `document`'s folder, `..` climbing out of it; `None` when they share no
/// root: a file cannot be reached relatively from another drive or share. The result uses `/`,
/// which [`resolve`] reads as a separator on every platform.
fn relative(target: &Path, document: &Path) -> Option<String> {
    let t: Vec<_> = target.components().collect();
    let d: Vec<_> = document.parent()?.components().collect();
    let common = t.iter().zip(d.iter()).take_while(|(a, b)| same_root_comp(a, b)).count();
    if common == 0 {
        return None;
    }
    let mut rel = String::new();
    for _ in common..d.len() {
        rel.push_str("../");
    }
    for (i, c) in t.iter().enumerate().skip(common) {
        if i > common {
            rel.push('/');
        }
        rel.push_str(&c.as_os_str().to_string_lossy());
    }
    (!rel.is_empty()).then_some(rel)
}

/// Component equality for the shared-prefix walk of [`relative`]: the two leading components are
/// the same root — on Windows also when drive letters differ only in case (`C:` and `c:` are the
/// same drive). Compared case-insensitively there only; a name that differs in case still points
/// to a different folder where the filesystem says so.
fn same_root_comp(a: &Component, b: &Component) -> bool {
    use std::path::Prefix;
    match (a, b) {
        (Component::Prefix(x), Component::Prefix(y)) => match (x.kind(), y.kind()) {
            (Prefix::Disk(l), Prefix::Disk(m)) | (Prefix::VerbatimDisk(l), Prefix::VerbatimDisk(m)) => l.eq_ignore_ascii_case(&m),
            _ => x == y,
        },
        _ => a == b,
    }
}

/// Whether an unresolved `craft_docpath::resolve` result starts with a drive (`C:`) or a share
/// root (`\\`) outside Windows. Such a path names no file here, and no document folder makes it one.
fn foreign_root(path: &Path) -> bool {
    if cfg!(windows) {
        return false;
    }
    let b = path.as_os_str().as_encoded_bytes();
    b.starts_with(br"\\") || matches!((b.first(), b.get(1)), (Some(l), Some(b':')) if l.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_taken_from_the_document_folder() {
        let dir = std::env::temp_dir().join("films");
        let doc = dir.join("cut.fcproj");
        assert_eq!(resolve("clip.mp4", Some(&doc)), Ok(dir.join("clip.mp4").to_string_lossy().into_owned()));
        assert_eq!(resolve("clip.mp4", None), Err(NotFollowed::NoDocumentFolder));
        assert_eq!(resolve(r"\\192.0.2.1\share\x.mp4", Some(&doc)), Err(NotFollowed::Refused(Refused::Network)));
        assert_eq!(resolve("file://192.0.2.1/s/x.mp4", Some(&doc)), Err(NotFollowed::Refused(Refused::Network)));
        assert_eq!(resolve("jar:take.mp4", Some(&doc)), Err(NotFollowed::Refused(Refused::Url)));
        // Colons in names: an alternate data stream or a URL on Windows, a plain character elsewhere.
        if cfg!(windows) {
            assert_eq!(resolve("media/take:2.mp4", Some(&doc)), Err(NotFollowed::Refused(Refused::Invalid)));
            assert_eq!(resolve("take:2.mp4", Some(&doc)), Err(NotFollowed::Refused(Refused::Url)));
        } else {
            assert_eq!(resolve("media/take:2.mp4", Some(&doc)), Ok(dir.join("media").join("take:2.mp4").to_string_lossy().into_owned()));
            assert_eq!(resolve("take:2.mp4", Some(&doc)), Ok(dir.join("take:2.mp4").to_string_lossy().into_owned()));
        }
    }

    /// Without a document a relative path waits for the document's folder; outside Windows a
    /// drive path names no file and is refused.
    #[test]
    fn foreign_drive_paths_without_a_document_are_refused() {
        for stored in ["clip.mp4", "../clip.mp4"] {
            assert_eq!(resolve(stored, None), Err(NotFollowed::NoDocumentFolder), "{stored}");
        }
        #[cfg(unix)]
        for stored in [r"C:\x", r"C:x", "file:///C:/x/clip.mp4"] {
            assert_eq!(resolve(stored, None), Err(NotFollowed::Refused(Refused::Invalid)), "{stored}");
        }
    }
}
