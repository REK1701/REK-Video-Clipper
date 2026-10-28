//! Getting AI models: a short list of recommended ones, a search of Hugging Face, and a download
//! into the shared REK LLM folder that can be resumed and is checked against the checksum Hugging
//! Face publishes. Nothing is stored in this program: sizes and checksums come from Hugging Face
//! at the moment of the download.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const HF: &str = "https://huggingface.co";

// ------------------------------------------------------------------ recommended models

/// A model offered in the "Recommended" list.
#[derive(Clone, Copy, Debug)]
pub struct CatalogEntry {
    pub name: &'static str,
    pub blurb: &'static str,
    pub repo: &'static str,
    pub file: &'static str,
    /// Approximate size in MiB, for the list; the real size is read from Hugging Face.
    pub size_mb: u64,
    pub recommended: bool,
}

pub fn catalog() -> &'static [CatalogEntry] {
    &[
        CatalogEntry {
            name: "Gemma 4 E4B",
            blurb: "Fast and accurate at finding sections. A good first choice for a card with 6 GB or more.",
            repo: "unsloth/gemma-4-E4B-it-GGUF",
            file: "gemma-4-E4B-it-Q4_K_M.gguf",
            size_mb: 4750,
            recommended: true,
        },
        CatalogEntry {
            name: "Qwen 3.5 9B",
            blurb: "A larger model: slower, and better with long or tricky requests. Wants about 8 GB of card memory.",
            repo: "unsloth/Qwen3.5-9B-GGUF",
            file: "Qwen3.5-9B-Q4_K_M.gguf",
            size_mb: 5417,
            recommended: false,
        },
        CatalogEntry {
            name: "Gemma 4 12B",
            blurb: "The most capable of the list. Needs a card with 12 GB or more to run well.",
            repo: "unsloth/gemma-4-12b-it-GGUF",
            file: "gemma-4-12b-it-Q4_K_M.gguf",
            size_mb: 6790,
            recommended: false,
        },
        CatalogEntry {
            name: "Qwen 3.5 4B",
            blurb: "Small and quick. Runs on modest cards, or on the CPU alone.",
            repo: "unsloth/Qwen3.5-4B-GGUF",
            file: "Qwen3.5-4B-Q4_K_M.gguf",
            size_mb: 2613,
            recommended: false,
        },
        CatalogEntry {
            name: "Qwen 3.5 2B",
            blurb: "Tiny. For computers with little memory; expect simpler answers.",
            repo: "unsloth/Qwen3.5-2B-GGUF",
            file: "Qwen3.5-2B-Q4_K_M.gguf",
            size_mb: 1221,
            recommended: false,
        },
        CatalogEntry {
            name: "Gemma 4 E4B Uncensored",
            blurb: "The Gemma 4 E4B variant this app was built and tested with.",
            repo: "HauhauCS/Gemma-4-E4B-Uncensored-HauhauCS-Aggressive",
            file: "Gemma-4-E4B-Uncensored-HauhauCS-Aggressive-IQ3_M.gguf",
            size_mb: 4496,
            recommended: false,
        },
    ]
}

// ------------------------------------------------------------------ Hugging Face

/// One `.gguf` file of a Hugging Face repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoFile {
    /// The path inside the repository (it can be in a folder).
    pub path: String,
    /// The file name alone, which is what is saved.
    pub name: String,
    pub size: u64,
    /// The SHA-256 Hugging Face lists for the file.
    pub sha256: Option<String>,
    /// A vision projector (`mmproj`), not a model by itself.
    pub projector: bool,
}

/// A repository found by a search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoHit {
    pub id: String,
    pub downloads: u64,
    pub likes: u64,
}

fn agent() -> ureq3::Agent {
    let provider = std::sync::Arc::new(rustls_rustcrypto::provider());
    ureq3::Agent::config_builder()
        .tls_config(
            ureq3::tls::TlsConfig::builder()
                .provider(ureq3::tls::TlsProvider::Rustls)
                .root_certs(ureq3::tls::RootCerts::PlatformVerifier)
                .unversioned_rustls_crypto_provider(provider)
                .build(),
        )
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .build()
        .into()
}

fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    repo.split_once('/').is_some_and(|(a, b)| ok(a) && ok(b))
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|s| {
            !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '(' | ')' | '+' | ' '))
        })
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn get_json(url: &str) -> Result<Value, String> {
    let mut resp = agent().get(url).call().map_err(|e| format!("Could not reach Hugging Face: {e}"))?;
    let text = resp.body_mut().read_to_string().map_err(|e| format!("Hugging Face sent an unreadable answer: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("Hugging Face sent an unreadable answer: {e}"))
}

/// The `.gguf` files of `repo`, without the pieces of split models (their parts cannot be used one
/// at a time).
pub fn repo_files(repo: &str) -> Result<Vec<RepoFile>, String> {
    if !valid_repo(repo) {
        return Err(format!("`{repo}` is not a Hugging Face repository name (owner/name)."));
    }
    let v = get_json(&format!("{HF}/api/models/{repo}/tree/main?recursive=true"))?;
    Ok(parse_tree(&v))
}

pub fn parse_tree(v: &Value) -> Vec<RepoFile> {
    let mut out: Vec<RepoFile> = Vec::new();
    for e in v.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        if e.get("type").and_then(Value::as_str) != Some("file") {
            continue;
        }
        let Some(path) = e.get("path").and_then(Value::as_str) else { continue };
        if !path.to_ascii_lowercase().ends_with(".gguf") || !valid_path(path) {
            continue;
        }
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        // model-00001-of-00003.gguf
        let lower = name.to_ascii_lowercase();
        if lower.contains("-of-0") && lower.split("-of-").next().is_some_and(|p| p.ends_with(|c: char| c.is_ascii_digit())) {
            continue;
        }
        let size = e.pointer("/lfs/size").and_then(Value::as_u64).or_else(|| e.get("size").and_then(Value::as_u64)).unwrap_or(0);
        let sha256 = e.pointer("/lfs/oid").and_then(Value::as_str).filter(|s| s.len() == 64).map(str::to_string);
        out.push(RepoFile { projector: lower.contains("mmproj"), path: path.to_string(), name, size, sha256 });
    }
    out.sort_by(|a, b| a.projector.cmp(&b.projector).then(a.size.cmp(&b.size)).then(a.name.cmp(&b.name)));
    out
}

/// Repositories of GGUF models matching `query`, most downloaded first.
pub fn search(query: &str) -> Result<Vec<RepoHit>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let v = get_json(&format!("{HF}/api/models?search={}&filter=gguf&sort=downloads&limit=20", percent_encode(q)))?;
    Ok(parse_search(&v))
}

pub fn parse_search(v: &Value) -> Vec<RepoHit> {
    v.as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?;
            valid_repo(id).then(|| RepoHit {
                id: id.to_string(),
                downloads: m.get("downloads").and_then(Value::as_u64).unwrap_or(0),
                likes: m.get("likes").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect()
}

/// A pasted address or `owner/name`: the repository, and the file when the link names one
/// (`.../blob/main/x.gguf`, `.../resolve/main/x.gguf`).
pub fn parse_link(text: &str) -> Option<(String, Option<String>)> {
    let t = text.trim().trim_matches('"');
    let t = t.split(['?', '#']).next().unwrap_or(t);
    let rest = t
        .strip_prefix("https://huggingface.co/")
        .or_else(|| t.strip_prefix("http://huggingface.co/"))
        .or_else(|| t.strip_prefix("huggingface.co/"))
        .unwrap_or(t);
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let repo = format!("{owner}/{name}");
    if !valid_repo(&repo) {
        return None;
    }
    let file = match parts.next() {
        Some("blob" | "resolve") => {
            let _branch = parts.next()?;
            let path: Vec<&str> = parts.collect();
            let path = path.join("/");
            (path.to_ascii_lowercase().ends_with(".gguf") && valid_path(&path)).then_some(path)
        }
        _ => None,
    };
    Some((repo, file))
}

// ------------------------------------------------------------------ downloading

/// Free space on the drive that holds `dir`, in bytes, when Windows will say (None otherwise).
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let drive = dir.to_string_lossy().chars().next().filter(|c| c.is_ascii_alphabetic())?;
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &format!("(Get-PSDrive -Name {drive}).Free")])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// Download `file` of `repo` into `dest_dir` as `<name>.part`, then check it and give it its name.
/// A `.part` left by an earlier try is continued. `on(done, total)` reports the bytes so far.
pub fn download(repo: &str, file: &RepoFile, dest_dir: &Path, cancel: &AtomicBool, on: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    if !valid_repo(repo) || !valid_path(&file.path) {
        return Err("That is not a valid Hugging Face file.".into());
    }
    let url = format!("{HF}/{repo}/resolve/main/{}", percent_encode(&file.path));
    download_from(&url, &file.name, file.size, file.sha256.as_deref(), dest_dir, cancel, on)
}

/// [`download`] from any address (tests use a local one).
pub fn download_from(
    url: &str,
    name: &str,
    size: u64,
    sha256: Option<&str>,
    dest_dir: &Path,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') || !name.to_ascii_lowercase().ends_with(".gguf") {
        return Err("The file name is not usable.".into());
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("Could not create {}: {e}", dest_dir.display()))?;
    let dest = dest_dir.join(name);
    if dest.exists() {
        return Err(format!("{name} is already downloaded."));
    }
    let part = dest_dir.join(format!("{name}.part"));

    // what an earlier try left: hash it again so the final check covers the whole file
    let mut hasher = Sha256::new();
    let mut have = 0u64;
    if let Ok(mut f) = std::fs::File::open(&part) {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            have += n as u64;
        }
    }
    if size > 0 && have > size {
        let _ = std::fs::remove_file(&part);
        hasher = Sha256::new();
        have = 0;
    }

    let mut total = size;
    if size == 0 || have < size {
        let mut req = agent().get(url);
        if have > 0 {
            req = req.header("Range", &format!("bytes={have}-"));
        }
        let mut resp = match req.call() {
            Ok(r) => r,
            Err(e) => return Err(format!("The download could not start: {e}")),
        };
        let status = resp.status().as_u16();
        if have > 0 && status != 206 {
            // the server sent the whole file again: start over
            have = 0;
            hasher = Sha256::new();
        }
        if total == 0 {
            total = resp.body().content_length().map(|l| l + have).unwrap_or(0);
        }
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(have == 0)
            .open(&part)
            .map_err(|e| format!("Could not write {}: {e}", part.display()))?;
        out.seek(SeekFrom::Start(have)).map_err(|e| e.to_string())?;
        let mut reader = resp.body_mut().as_reader();
        let mut buf = vec![0u8; 1 << 20];
        let mut last = std::time::Instant::now();
        on(have, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = out.flush();
                return Err("cancelled".into());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("The connection broke ({e}). Start the download again to continue where it stopped."))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| format!("Could not write the file: {e}"))?;
            hasher.update(&buf[..n]);
            have += n as u64;
            if last.elapsed() > Duration::from_millis(200) {
                on(have, total);
                last = std::time::Instant::now();
            }
        }
        out.flush().map_err(|e| e.to_string())?;
    }
    on(have, total.max(have));
    if size > 0 && have != size {
        return Err(format!("The download stopped early ({have} of {size} bytes). Start it again to continue."));
    }
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if let Some(want) = sha256
        && !got.eq_ignore_ascii_case(want)
    {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The downloaded file is damaged (checksum {got}, expected {want}). It was deleted; try again."));
    }
    std::fs::rename(&part, &dest).map_err(|e| format!("Could not save {name}: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    #[test]
    fn links_and_names() {
        assert_eq!(parse_link("unsloth/Qwen3.5-4B-GGUF"), Some(("unsloth/Qwen3.5-4B-GGUF".into(), None)));
        assert_eq!(parse_link("https://huggingface.co/unsloth/Qwen3.5-4B-GGUF"), Some(("unsloth/Qwen3.5-4B-GGUF".into(), None)));
        assert_eq!(
            parse_link("https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/blob/main/Qwen3.5-4B-Q4_K_M.gguf?download=true"),
            Some(("unsloth/Qwen3.5-4B-GGUF".into(), Some("Qwen3.5-4B-Q4_K_M.gguf".into())))
        );
        assert_eq!(parse_link("https://huggingface.co/a/b/resolve/main/sub/x.gguf").unwrap().1.as_deref(), Some("sub/x.gguf"));
        assert_eq!(parse_link("https://huggingface.co/a/b/blob/main/readme.md").unwrap().1, None);
        assert!(parse_link("not a link").is_none());
        assert!(parse_link("../etc/passwd").is_none());
        assert!(!valid_path("../x.gguf") && !valid_path("a//b.gguf") && !valid_path("a/../b.gguf"));
    }

    #[test]
    fn catalog_entries_name_real_looking_files() {
        for c in catalog() {
            assert!(valid_repo(c.repo), "{}", c.repo);
            assert!(valid_path(c.file) && c.file.ends_with(".gguf") && !c.file.to_lowercase().contains("mmproj"), "{}", c.file);
            assert!(c.size_mb > 500);
        }
        assert_eq!(catalog().iter().filter(|c| c.recommended).count(), 1);
    }

    #[test]
    fn tree_listing_keeps_models_and_drops_split_parts() {
        let v = json!([
            {"type": "directory", "path": "MTP", "size": 0},
            {"type": "file", "path": "README.md", "size": 10},
            {"type": "file", "path": "m-Q4_K_M.gguf", "size": 5, "lfs": {"oid": "a".repeat(64), "size": 5000}},
            {"type": "file", "path": "mmproj-F16.gguf", "size": 900, "lfs": {"oid": "b".repeat(64), "size": 900}},
            {"type": "file", "path": "big-00001-of-00003.gguf", "size": 1, "lfs": {"oid": "c".repeat(64), "size": 9}},
            {"type": "file", "path": "sub/n-Q8_0.gguf", "size": 7000, "lfs": {"oid": "d".repeat(64), "size": 7000}},
            {"type": "file", "path": "../evil.gguf", "size": 1}
        ]);
        let f = parse_tree(&v);
        let names: Vec<&str> = f.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["m-Q4_K_M.gguf", "n-Q8_0.gguf", "mmproj-F16.gguf"], "models first, the projector last");
        assert_eq!(f[0].size, 5000, "the real size is the LFS one");
        assert_eq!(f[0].sha256.as_deref(), Some("a".repeat(64).as_str()));
        assert!(f[2].projector);
        assert_eq!(f[1].path, "sub/n-Q8_0.gguf");
    }

    #[test]
    fn search_results() {
        let v = json!([{"id": "unsloth/x-GGUF", "downloads": 5, "likes": 2}, {"id": "bad id", "downloads": 1}]);
        assert_eq!(parse_search(&v), vec![RepoHit { id: "unsloth/x-GGUF".into(), downloads: 5, likes: 2 }]);
        assert_eq!(percent_encode("gemma 4/12b"), "gemma%204/12b");
    }

    /// A tiny web server for `data` that answers `Range: bytes=N-`; `fail_after` closes the first
    /// answer early, as a dropped connection does.
    fn serve(data: Arc<Vec<u8>>, fail_after: Option<usize>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.gguf", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut first = true;
            for s in l.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut start = 0usize;
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 2 {
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        start = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let body = &data[start..];
                let head = if start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        data.len() - 1,
                        data.len()
                    )
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                };
                let mut s = s;
                let _ = s.write_all(head.as_bytes());
                let cut = if first { fail_after.unwrap_or(body.len()) } else { body.len() };
                first = false;
                let _ = s.write_all(&body[..cut.min(body.len())]);
                let _ = s.flush();
            }
        });
        url
    }

    fn sha(d: &[u8]) -> String {
        Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn download_resumes_after_a_broken_connection_and_checks_the_checksum() {
        let data: Arc<Vec<u8>> = Arc::new((0..3_000_000u32).map(|i| (i % 251) as u8).collect());
        let url = serve(data.clone(), Some(1_200_000));
        let dir = std::env::temp_dir().join(format!("rekmodels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = AtomicBool::new(false);
        let mut seen = 0u64;
        // the first try breaks half way
        let r = download_from(&url, "m.gguf", data.len() as u64, Some(&sha(&data)), &dir, &cancel, &mut |d, _| seen = d);
        assert!(r.is_err(), "{r:?}");
        let part = dir.join("m.gguf.part");
        let kept = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        assert!(kept > 0 && kept < data.len() as u64, "kept {kept}");
        // the second continues and finishes
        let ok = download_from(&url, "m.gguf", data.len() as u64, Some(&sha(&data)), &dir, &cancel, &mut |d, _| seen = d).unwrap();
        assert_eq!(std::fs::read(&ok).unwrap(), *data);
        assert_eq!(seen, data.len() as u64);
        assert!(!part.exists());
        // it will not overwrite
        assert!(download_from(&url, "m.gguf", data.len() as u64, None, &dir, &cancel, &mut |_, _| {}).unwrap_err().contains("already"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_checksum_deletes_the_download_and_odd_names_are_refused() {
        let data: Arc<Vec<u8>> = Arc::new(vec![7u8; 50_000]);
        let url = serve(data.clone(), None);
        let dir = std::env::temp_dir().join(format!("rekmodels-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = AtomicBool::new(false);
        let e = download_from(&url, "x.gguf", data.len() as u64, Some(&"0".repeat(64)), &dir, &cancel, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        assert!(!dir.join("x.gguf").exists() && !dir.join("x.gguf.part").exists());
        for bad in ["../x.gguf", "a\\b.gguf", "x.exe", "", ".hidden.gguf"] {
            assert!(download_from(&url, bad, 0, None, &dir, &cancel, &mut |_, _| {}).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Needs the internet: lists a real repository, starts a real download and stops it.
    #[test]
    #[ignore = "network"]
    fn live_hugging_face() {
        let hits = search("qwen3.5 2b").unwrap();
        assert!(!hits.is_empty());
        let c = catalog().iter().find(|c| c.name == "Qwen 3.5 2B").unwrap();
        let files = repo_files(c.repo).unwrap();
        let f = files.iter().find(|f| f.name == c.file).expect("the catalogue file exists");
        assert!(f.sha256.is_some() && (f.size / 1_048_576).abs_diff(c.size_mb) < 120, "{} MiB vs {}", f.size / 1_048_576, c.size_mb);
        let dir = std::env::temp_dir().join(format!("rekmodels-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = AtomicBool::new(false);
        let mut last = 0;
        let r = download(c.repo, f, &dir, &cancel, &mut |d, t| {
            last = d;
            assert_eq!(t, f.size);
            if d > 20_000_000 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(r.unwrap_err(), "cancelled");
        assert!(last > 20_000_000 && dir.join(format!("{}.part", f.name)).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_a_download() {
        let data: Arc<Vec<u8>> = Arc::new(vec![1u8; 4_000_000]);
        let url = serve(data.clone(), None);
        let dir = std::env::temp_dir().join(format!("rekmodels-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = AtomicBool::new(true);
        let e = download_from(&url, "c.gguf", data.len() as u64, None, &dir, &cancel, &mut |_, _| {}).unwrap_err();
        assert_eq!(e, "cancelled");
        assert!(!dir.join("c.gguf").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
