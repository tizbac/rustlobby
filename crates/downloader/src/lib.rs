#[cfg(not(target_arch = "wasm32"))]
mod native {
// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Direct in-process downloader for Spring resources.
//!
//! Implements the same mechanisms as pr-downloader without spawning it:
//! * SpringFiles HTTP search/download with mirrors, resumable `.part` files and MD5 checks
//! * Rapid repositories (`repos.gz`, `versions.gz`, `.sdp` packages, `pool/` and the
//!   `streamer.cgi` gzipped bit-array protocol)
//! * Engine archive download and optional extraction (using `7z`/`unzip` when available)
//!
//! All network functions are synchronous and take a progress callback + cancel
//! flag; the GUI runs them on background threads.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::{Compression, Crc};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use url::Url;

pub mod replays;
pub mod fileindex;

pub const SPRINGFILES_JSON_URL: &str = "https://springfiles.springrts.com/json.php";
pub const RAPID_REPOS_URL: &str = "https://repos.springrts.com/repos.gz";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownloadProgress {
    pub bytes: u64,
    pub total: Option<u64>,
}

impl DownloadProgress {
    pub fn fraction(&self) -> Option<f32> {
        self.total.filter(|t| *t > 0).map(|t| (self.bytes as f32 / t as f32).clamp(0.0, 1.0))
    }
}

pub type ProgressFn<'a> = &'a mut dyn FnMut(DownloadProgress);

fn http_client() -> Result<reqwest::blocking::Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::blocking::Client::builder()
        .user_agent(concat!("rustlobby/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

fn sanitize_url(url: &str) -> String {
    url.replace(' ', "%20")
}

fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

/// Progress throttling helper so callbacks do not flood a channel.
struct ProgressThrottle {
    last: Option<Instant>,
    force_every: Duration,
}

impl ProgressThrottle {
    fn new() -> Self {
        Self {
            last: None,
            force_every: Duration::from_millis(150),
        }
    }
    fn emit(&mut self, f: &mut dyn FnMut(DownloadProgress), bytes: u64, total: Option<u64>, force: bool) {
        let now = Instant::now();
        if force
            || self
                .last
                .map(|t| now.duration_since(t) >= self.force_every)
                .unwrap_or(true)
        {
            self.last = Some(now);
            f(DownloadProgress { bytes, total });
        }
    }
}

pub fn md5_bytes(data: &[u8]) -> [u8; 16] {
    let d = Md5::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&d);
    out
}

pub fn md5_hex(data: &[u8]) -> String {
    md5_bytes(data).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn file_md5_hex(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Md5::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    Ok(())
}

fn copy_stream_with_progress(
    reader: &mut dyn Read,
    writer: &mut File,
    start: u64,
    total: Option<u64>,
    mut progress: impl FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<u64, String> {
    let mut buf = [0u8; 65536];
    let mut written = start;
    let mut throttle = ProgressThrottle::new();
    loop {
        if cancelled(cancel) {
            return Err("download cancelled".into());
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("read error: {e}")),
        };
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("write error: {e}"))?;
        written += n as u64;
        throttle.emit(&mut progress, written, total, false);
    }
    writer.flush().map_err(|e| format!("flush error: {e}"))?;
    throttle.emit(&mut progress, written, total, true);
    Ok(written)
}

/// Download a file from one of the mirror URLs to `dest`.
///
/// * skips the download when `expected_md5` matches an existing `dest`
/// * resumes from `<dest>.part` using HTTP Range when possible
/// * verifies the MD5 before atomically renaming into place
pub fn download_http_file(
    urls: &[String],
    dest: &Path,
    expected_md5: Option<&str>,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    if urls.is_empty() {
        return Err("no mirrors supplied".into());
    }
    if dest.is_file() {
        if let Some(md5) = expected_md5.filter(|m| !m.is_empty()) {
            if file_md5_hex(dest).map(|h| h.eq_ignore_ascii_case(md5)).unwrap_or(false) {
                let len = dest.metadata().map(|m| m.len()).unwrap_or(0);
                progress(DownloadProgress {
                    bytes: len,
                    total: Some(len),
                });
                return Ok(());
            }
        }
    }
    ensure_parent(dest)?;
    let part = part_path(dest);
    let client = http_client()?;
    let mut last_error = String::from("all mirrors failed");

    for url in urls {
        if cancelled(cancel) {
            return Err("download cancelled".into());
        }
        let clean = sanitize_url(url);
        let parsed = match Url::parse(&clean) {
            Ok(u) => u,
            Err(e) => {
                last_error = format!("invalid mirror URL {url}: {e}");
                continue;
            }
        };
        let existing = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let mut req = client.get(parsed);
        if existing > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
        }
        let resp = match req.send() {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("{url}: {e}");
                continue;
            }
        };
        let status = resp.status();
        if !(status.is_success() || status == reqwest::StatusCode::PARTIAL_CONTENT) {
            last_error = format!("{url}: HTTP {status}");
            continue;
        }
        let is_resume = status == reqwest::StatusCode::PARTIAL_CONTENT && existing > 0;
        let start = if is_resume { existing } else { 0 };
        let content_len = resp.content_length();
        let total = content_len.map(|c| c + start);
        let mut reader = resp;
        let mut file = OpenOptionsExt::open_append_or_truncate(&part, is_resume)?;
        let res = copy_stream_with_progress(
            &mut reader,
            &mut file,
            start,
            total,
            |p| progress(p),
            cancel,
        );
        drop(file);
        if let Err(e) = res {
            last_error = format!("{url}: {e}");
            continue;
        }

        let actual = file_md5_hex(&part)?;
        if let Some(want) = expected_md5.filter(|m| !m.is_empty()) {
            if !actual.eq_ignore_ascii_case(want) {
                let _ = fs::remove_file(&part);
                last_error = format!("{url}: MD5 mismatch (got {actual}, expected {want})");
                continue;
            }
        }
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        fs::rename(&part, dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
        return Ok(());
    }
    Err(last_error)
}

struct OpenOptionsExt;

impl OpenOptionsExt {
    fn open_append_or_truncate(path: &Path, append: bool) -> Result<File, String> {
        let mut opts = fs::OpenOptions::new();
        opts.create(true).write(true);
        if append {
            opts.append(true);
        } else {
            opts.truncate(true);
        }
        opts.open(path).map_err(|e| format!("open {}: {e}", path.display()))
    }
}

// ---------------------------------------------------------------------------
// SpringFiles search
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SpringFilesResult {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub md5: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub springname: String,
    #[serde(default)]
    pub sdp: String,
    #[serde(default)]
    pub timestamp: String,
}

pub const BAR_SPRING_RELEASES_URL: &str =
    "https://api.github.com/repos/beyond-all-reason/RecoilEngine/releases";

/// Architecture token used in BAR/RecoilEngine release asset names for the
/// architecture this binary targets.
pub fn engine_asset_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    }
}

/// OS token used in BAR/RecoilEngine release asset names for this target.
pub fn engine_asset_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

/// Whether an engine archive filename is built for the given OS/arch pair.
///
/// Recoil/BAR names its Linux/Windows builds `<name>_<arch>-<os>.7z`
/// (`amd64`/`arm64`), while SpringFiles packages often spell x86_64 as
/// `linux-64` or `linux64`. Matching this explicitly keeps arm64 Linux from
/// picking an amd64 archive (and vice versa).
pub fn engine_asset_filename_matches(filename: &str, os: &str, arch: &str) -> bool {
    let f = filename.to_ascii_lowercase();
    if !f.ends_with(".7z") || f.contains("dbgsym") || f.contains("tracy") {
        return false;
    }
    let looks_like_engine =
        f.starts_with("recoil_") || f.starts_with("spring_bar_") || f.starts_with("spring_");
    if !looks_like_engine {
        return false;
    }
    if os == "windows" {
        if !(f.contains("windows") || f.contains("win64") || f.contains("win32")) {
            return false;
        }
    } else if !f.contains("linux") {
        return false;
    }
    let arm = f.contains("arm64") || f.contains("aarch64");
    let x86 = f.contains("amd64")
        || f.contains("x86_64")
        || f.contains("linux64")
        || f.contains("linux-64");
    if arch == "arm64" {
        arm && !x86
    } else {
        !arm
    }
}

/// Whether an engine archive filename matches the binary's target platform.
pub fn engine_asset_matches_platform(filename: &str) -> bool {
    engine_asset_filename_matches(filename, engine_asset_os(), engine_asset_arch())
}

/// Keep only engine archives that match this binary's OS/architecture.
pub fn filter_engine_results(results: Vec<SpringFilesResult>) -> Vec<SpringFilesResult> {
    results
        .into_iter()
        .filter(|r| engine_asset_matches_platform(&r.filename))
        .collect()
}

fn bar_engine_asset_matches(filename: &str) -> bool {
    engine_asset_matches_platform(filename)
}

/// GitHub *API* calls are rate-limited per IP, but plain `github.com`
/// release URLs are not. Engine archives can therefore be addressed
/// deterministically as
/// `releases/<tag>/recoil_<tag>_<arch>-<os>.7z` without any API call.
pub const BAR_RELEASES_LATEST_URL: &str =
    "https://github.com/beyond-all-reason/RecoilEngine/releases/latest";

/// Resolve the latest BAR release tag without the rate-limited API by
/// following the `releases/latest` redirect.
pub fn bar_latest_tag() -> Option<String> {
    let client = http_client().ok()?;
    // Follow the redirect and read the final URL (.../releases/tag/<tag>).
    let resp = client.get(BAR_RELEASES_LATEST_URL).send().ok()?;
    let path = resp.url().path().to_string();
    // rsplit iterates right-to-left: the tag is the first segment.
    let tag = path.rsplit("/tag/").next()?.trim().to_string();
    if tag.is_empty() {
        None
    } else {
        Some(tag)
    }
}

/// Deterministic candidate download URLs for a BAR release tag on an explicit
/// OS/arch (exposed for tests and cross-arch verification).
pub fn bar_asset_urls_for(tag: &str, os: &str, arch: &str) -> Vec<String> {
    let t = tag.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let base = format!(
        "https://github.com/beyond-all-reason/RecoilEngine/releases/download/{t}"
    );
    vec![
        format!("{base}/recoil_{t}_{arch}-{os}.7z"),
        format!("{base}/spring_{t}_{arch}-{os}.7z"),
        format!("{base}/Recoil_{t}_{arch}-{os}.7z"),
    ]
}

/// Deterministic candidate download URLs for a BAR release tag, selecting the
/// asset matching the architecture and OS this binary was built for.
pub fn bar_asset_urls(tag: &str) -> Vec<String> {
    bar_asset_urls_for(tag, engine_asset_os(), engine_asset_arch())
}

/// HEAD-check a candidate URL (follows redirects) without the GitHub API.
fn bar_url_exists(url: &str) -> bool {
    let Ok(client) = http_client() else {
        return false;
    };
    client
        .head(url)
        .send()
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// Build an engine result for a version (empty = latest) purely from
/// deterministic URLs; no GitHub API involved, so rate limits cannot break
/// engine downloads.
pub fn bar_engine_result(version: &str) -> Option<SpringFilesResult> {
    let tag = if version.trim().is_empty() {
        bar_latest_tag()?
    } else {
        version.trim().to_string()
    };
    let mut candidates = bar_asset_urls(&tag);
    if !tag.starts_with('v') {
        candidates.extend(bar_asset_urls(&format!("v{tag}")));
    }
    for url in candidates {
        let filename = url.rsplit('/').next()?.to_string();
        if !bar_engine_asset_matches(&filename) {
            continue;
        }
        if !bar_url_exists(&url) {
            continue;
        }
        let category = if cfg!(windows) {
            "engine_windows64"
        } else {
            "engine_linux64"
        }
        .to_string();
        return Some(SpringFilesResult {
            name: format!("Recoil {tag}"),
            filename,
            category,
            md5: String::new(),
            size: 0,
            version: tag.clone(),
            mirrors: vec![url],
            depends: Vec::new(),
            springname: tag,
            sdp: String::new(),
            timestamp: String::new(),
        });
    }
    None
}

/// Search engine releases published on the BAR (beyond-all-reason/RecoilEngine)
/// GitHub releases, like SkyLobby does. Results use the same shape as
/// SpringFiles results so the downloader/UI can treat them uniformly.
pub fn search_bar_engines(query: &str) -> Result<Vec<SpringFilesResult>, String> {
    let client = http_client()?;
    let q = query.trim().to_lowercase();
    let category = if cfg!(windows) {
        "engine_windows64"
    } else {
        "engine_linux64"
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for page in 1..=4 {
        let url = format!("{BAR_SPRING_RELEASES_URL}?per_page=100&page={page}");
        let fallback = |e: String| -> Result<Vec<SpringFilesResult>, String> {
            if query.trim().is_empty() {
                if let Some(r) = bar_engine_result("") {
                    return Ok(vec![r]);
                }
            }
            Err(e)
        };
        let resp = match client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .send()
        {
            Ok(r) => r,
            Err(e) => return fallback(format!("GitHub API request failed: {e}")),
        };
        if !resp.status().is_success() {
            return fallback(format!("GitHub API HTTP {}", resp.status()));
        }
        let text = resp.text().map_err(|e| e.to_string())?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("invalid GitHub JSON: {e}"))?;
        let Some(releases) = value.as_array() else {
            return fallback("GitHub releases response is not an array".to_string());
        };
        if releases.is_empty() {
            break;
        }
        let page_len = releases.len();
        let mut page_matches = 0usize;
        for release in releases {
            let tag = release
                .get("tag_name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let name = release
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(tag);
            let created = release
                .get("created_at")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(assets) = release.get("assets").and_then(|v| v.as_array()) else {
                continue;
            };
            for asset in assets {
                let filename = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if !bar_engine_asset_matches(filename) {
                    continue;
                }
                if !q.is_empty() {
                    let hay = format!("{tag} {name} {filename}").to_lowercase();
                    if !hay.contains(&q) {
                        continue;
                    }
                }
                let Some(download_url) = asset
                    .get("browser_download_url")
                    .and_then(|v| v.as_str())
                else {
                    continue;
                };
                if !seen.insert(filename.to_string()) {
                    continue;
                }
                page_matches += 1;
                out.push(SpringFilesResult {
                    name: name.to_string(),
                    filename: filename.to_string(),
                    category: category.to_string(),
                    md5: String::new(),
                    size: asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                    version: tag.to_string(),
                    mirrors: vec![download_url.to_string()],
                    depends: Vec::new(),
                    springname: tag.to_string(),
                    sdp: String::new(),
                    timestamp: created.to_string(),
                });
            }
        }
        if !q.is_empty() && page_matches > 0 {
            break;
        }
        if page_len < 100 {
            break;
        }
    }
    if out.is_empty() && query.trim().is_empty() {
        if let Some(r) = bar_engine_result("") {
            out.push(r);
        }
    }
    Ok(out)
}

/// Search springfiles.springrts.com. Category examples: `map`, `game`,
/// `engine_linux64`. Pass `None`/`"**"` for all categories.
pub fn search_springfiles(query: &str, category: Option<&str>) -> Result<Vec<SpringFilesResult>, String> {
    let client = http_client()?;
    let mut url = Url::parse(SPRINGFILES_JSON_URL).map_err(|e| e.to_string())?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("springname", query);
        qp.append_pair("nosensitive", "on");
        qp.append_pair("category", category.unwrap_or("**"));
    }
    let resp = client
        .get(url)
        .send()
        .map_err(|e| format!("SpringFiles request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("SpringFiles HTTP {}", resp.status()));
    }
    let text = resp.text().map_err(|e| e.to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("invalid SpringFiles JSON: {e}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| "SpringFiles JSON is not an array".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        // Ignore error objects that have no mirrors/filename.
        let r: SpringFilesResult = serde_json::from_value(item.clone()).unwrap_or_default();
        if r.filename.is_empty() || r.mirrors.is_empty() {
            continue;
        }
        out.push(r);
    }
    Ok(out)
}

/// Download a SpringFiles result into the standard Spring directory layout.
pub fn download_springfiles_result(
    result: &SpringFilesResult,
    spring_root: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf, String> {
    let dest = springfiles_dest(result, spring_root)?;
    let mirrors: Vec<String> = result
        .mirrors
        .iter()
        .filter(|m| !m.contains("spring1.admin-box.com"))
        .cloned()
        .collect();
    let md5 = if result.md5.is_empty() {
        None
    } else {
        Some(result.md5.as_str())
    };
    download_http_file(&mirrors, &dest, md5, progress, cancel)?;
    Ok(dest)
}

pub fn springfiles_dest(result: &SpringFilesResult, spring_root: &Path) -> Result<PathBuf, String> {
    let filename = sanitize_filename(&result.filename);
    let cat = result.category.to_ascii_lowercase();
    let dir = if cat == "map" || cat == "maps" {
        spring_root.join("maps")
    } else if cat == "game" || cat == "games" {
        spring_root.join("games")
    } else if cat.starts_with("engine") {
        // Download archives into download/engine; the GUI extracts them into
        // spring_root/engine/<archive-filename> like SkyLobby does.
        spring_root.join("download").join("engine")
    } else {
        return Err(format!("unsupported SpringFiles category: {}", result.category));
    };
    Ok(dir.join(filename))
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            c => c,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Rapid
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RapidRepo {
    pub short_name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RapidPackage {
    /// Repository short name (e.g. `bar`, `ba`).
    pub repo: String,
    /// `short_name` column: usually the tag id like `ba:git:<commit>`.
    pub short_name: String,
    /// MD5 of the SDP file / package name.
    pub hash: String,
    /// Human readable name (e.g. `Beyond all Reason test-...`).
    pub name: String,
    /// Descriptive dependency name(s).
    pub depends: String,
    /// Base URL of the repository (for packages/ and streamer.cgi).
    pub base_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdpEntry {
    pub filename: String,
    pub md5: [u8; 16],
    pub crc32: u32,
    pub size: u32,
}

impl SdpEntry {
    pub fn md5_hex(&self) -> String {
        self.md5.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Convert a URL to the cache path pr-downloader uses:
/// `https://repos.springrts.com/bar` -> `repos.springrts.com/bar`.
pub fn url_to_cache_path(url: &str) -> String {
    let rest = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .trim_end_matches('/');
    let mut parts: Vec<String> = rest
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.replace(':', "-"))
        .collect();
    if parts.is_empty() {
        return "unknown".into();
    }
    let host = parts.remove(0);
    let mut path = PathBuf::from(host);
    for p in parts {
        path.push(p);
    }
    path.to_string_lossy().replace('\\', "/")
}

fn gz_decode_file(path: &Path) -> Result<Vec<u8>, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut dec = GzDecoder::new(BufReader::new(f));
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| format!("gzip {}: {e}", path.display()))?;
    Ok(out)
}

fn file_is_fresh(path: &Path, max_age: Duration) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .map(|age| age < max_age)
        .unwrap_or(false)
}

pub fn parse_rapid_repos(gz_bytes: &[u8]) -> Result<Vec<RapidRepo>, String> {
    let mut dec = GzDecoder::new(gz_bytes);
    let mut text = String::new();
    dec.read_to_string(&mut text)
        .map_err(|e| format!("repos.gz: {e}"))?;
    let mut repos = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 2 {
            continue;
        }
        let short_name = cols[0].trim();
        let url = cols[1].trim();
        if short_name.is_empty() || url.is_empty() {
            continue;
        }
        repos.push(RapidRepo {
            short_name: short_name.to_string(),
            url: url.to_string(),
        });
    }
    Ok(repos)
}

/// Fetch or load the cached master repository list.
pub fn load_rapid_repos(spring_root: &Path, force: bool) -> Result<Vec<RapidRepo>, String> {
    let cache_dir = spring_root
        .join("rapid")
        .join(url_to_cache_path(RAPID_REPOS_URL).rsplit_once('/').map(|(d, _)| d).unwrap_or("repos.springrts.com"));
    let cache_file = cache_dir.join("repos.gz");
    if !force && file_is_fresh(&cache_file, Duration::from_secs(86400)) {
        if let Ok(data) = fs::read(&cache_file) {
            if let Ok(repos) = parse_rapid_repos(&data) {
                return Ok(repos);
            }
        }
    }
    match download_small_file(RAPID_REPOS_URL, &cache_file) {
        Ok(data) => parse_rapid_repos(&data),
        Err(e) => {
            // Fall back to whatever cached copy exists.
            if let Ok(data) = fs::read(&cache_file) {
                if let Ok(repos) = parse_rapid_repos(&data) {
                    return Ok(repos);
                }
            }
            Err(e)
        }
    }
}

fn download_small_file(url: &str, dest: &Path) -> Result<Vec<u8>, String> {
    let client = http_client()?;
    let resp = client
        .get(sanitize_url(url))
        .send()
        .map_err(|e| format!("GET {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GET {url}: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().map_err(|e| format!("read {url}: {e}"))?.to_vec();
    ensure_parent(dest)?;
    let tmp = part_path(dest);
    fs::write(&tmp, &bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let _ = fs::remove_file(dest);
    fs::rename(&tmp, dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    Ok(bytes)
}

fn versions_cache_file(spring_root: &Path, repo: &RapidRepo) -> PathBuf {
    spring_root
        .join("rapid")
        .join(url_to_cache_path(&repo.url))
        .join("versions.gz")
}

fn fetch_repo_versions(spring_root: &Path, repo: &RapidRepo, force: bool) -> Result<Vec<RapidPackage>, String> {
    let cache = versions_cache_file(spring_root, repo);
    let need_download = force || !file_is_fresh(&cache, Duration::from_secs(600));
    let mut data = None;
    if need_download {
        let url = format!("{}/versions.gz", repo.url.trim_end_matches('/'));
        match download_small_file(&url, &cache) {
            Ok(bytes) => data = Some(bytes),
            Err(e) => {
                if !cache.is_file() {
                    return Err(e);
                }
            }
        }
    }
    let bytes = match data {
        Some(b) => b,
        None => fs::read(&cache).map_err(|e| format!("read {}: {e}", cache.display()))?,
    };
    parse_versions_gz(&bytes, repo)
}

pub fn parse_versions_gz(bytes: &[u8], repo: &RapidRepo) -> Result<Vec<RapidPackage>, String> {
    let mut dec = GzDecoder::new(bytes);
    let mut text = String::new();
    dec.read_to_string(&mut text)
        .map_err(|e| format!("versions.gz for {}: {e}", repo.short_name))?;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 4 {
            continue;
        }
        out.push(RapidPackage {
            repo: repo.short_name.clone(),
            short_name: cols[0].to_string(),
            hash: cols[1].to_string(),
            depends: cols[2].to_string(),
            name: cols[3].to_string(),
            base_url: repo.url.trim_end_matches('/').to_string(),
        });
    }
    Ok(out)
}

/// Fetch all packages from all rapid repositories, downloading versions.gz in
/// parallel. `repo_filter` limits to a single repo short name.
pub fn fetch_all_rapid_packages(
    spring_root: &Path,
    repo_filter: Option<&str>,
    force_repos: bool,
    force_versions: bool,
) -> Result<Vec<RapidPackage>, String> {
    let repos = load_rapid_repos(spring_root, force_repos)?;
    let repos: Vec<RapidRepo> = match repo_filter {
        Some(f) if !f.is_empty() => repos
            .into_iter()
            .filter(|r| r.short_name.eq_ignore_ascii_case(f))
            .collect(),
        _ => repos,
    };
    let results: Arc<Mutex<Vec<RapidPackage>>> = Arc::new(Mutex::new(Vec::new()));
    let errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let repo_list = Arc::new(repos);
    let nthreads = repo_list.len().clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..nthreads {
            let repo_list = repo_list.clone();
            let results = results.clone();
            let errors = errors.clone();
            let next = next.clone();
            scope.spawn(move || loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some(repo) = repo_list.get(idx) else {
                    break;
                };
                match fetch_repo_versions(spring_root, repo, force_versions) {
                    Ok(pkgs) => {
                        if let Ok(mut r) = results.lock() {
                            r.extend(pkgs);
                        }
                    }
                    Err(e) => {
                        if let Ok(mut er) = errors.lock() {
                            er.push(format!("{}: {e}", repo.short_name));
                        }
                    }
                }
            });
        }
    });
    let packages = results.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
    if packages.is_empty() {
        if let Ok(er) = errors.lock() {
            if !er.is_empty() {
                return Err(format!("no repositories reachable: {}", er.join("; ")));
            }
        }
    }
    Ok(packages)
}

/// Search rapid packages by name, short tag or hash (case-insensitive substring).
/// Supports `repo:query` to restrict the search to one repository.
pub fn search_rapid(
    spring_root: &Path,
    query: &str,
    force_versions: bool,
) -> Result<Vec<RapidPackage>, String> {
    let (repo_filter, needle) = match query.split_once(':') {
        Some((r, q)) if !r.is_empty() && !q.is_empty() && !r.contains(' ') => (Some(r), q.trim()),
        _ => (None, query.trim()),
    };
    let mut packages = fetch_all_rapid_packages(spring_root, repo_filter, false, force_versions)?;
    let needle_lc = needle.to_lowercase();
    if !needle_lc.is_empty() && needle_lc != "*" {
        packages.retain(|p| {
            p.name.to_lowercase().contains(&needle_lc)
                || p.short_name.to_lowercase().contains(&needle_lc)
                || p.hash.to_lowercase().contains(&needle_lc)
        });
    }
    packages.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.short_name.to_lowercase().cmp(&b.short_name.to_lowercase()))
    });
    Ok(packages)
}

/// Parse a gzipped `.sdp` index and verify its hash matches the filename hash.
pub fn parse_sdp_file(path: &Path, expected_hash: Option<&str>) -> Result<Vec<SdpEntry>, String> {
    let bytes = gz_decode_file(path)?;
    let mut entries = Vec::new();
    let mut i = 0usize;
    let mut sdp_hasher = Md5::new();
    while i < bytes.len() {
        let name_len = bytes[i] as usize;
        i += 1;
        if name_len == 0 || i + name_len + 24 > bytes.len() {
            return Err("truncated/corrupt sdp".into());
        }
        let name_bytes = &bytes[i..i + name_len];
        let filename = String::from_utf8_lossy(name_bytes).into_owned();
        i += name_len;
        let mut md5 = [0u8; 16];
        md5.copy_from_slice(&bytes[i..i + 16]);
        i += 16;
        let crc32 = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        i += 4;
        let size = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        i += 4;

        let name_md5 = md5_bytes(name_bytes);
        sdp_hasher.update(name_md5);
        sdp_hasher.update(md5);
        entries.push(SdpEntry {
            filename,
            md5,
            crc32,
            size,
        });
    }
    let actual: String = sdp_hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if let Some(expected) = expected_hash.filter(|h| !h.is_empty()) {
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "sdp hash mismatch: file {actual}, expected {expected}"
            ));
        }
    }
    Ok(entries)
}

pub fn pool_file_path(spring_root: &Path, md5_hex: &str) -> Result<PathBuf, String> {
    if md5_hex.len() < 3 {
        return Err(format!("invalid pool md5: {md5_hex}"));
    }
    Ok(spring_root
        .join("pool")
        .join(&md5_hex[..2])
        .join(format!("{}.gz", &md5_hex[2..])))
}

pub fn sdp_file_path(spring_root: &Path, hash: &str) -> PathBuf {
    spring_root.join("packages").join(format!("{hash}.sdp"))
}

fn download_sdp_if_needed(
    spring_root: &Path,
    package: &RapidPackage,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<Vec<SdpEntry>, String> {
    let dest = sdp_file_path(spring_root, &package.hash);
    if dest.is_file() {
        if let Ok(entries) = parse_sdp_file(&dest, Some(&package.hash)) {
            return Ok(entries);
        }
        let _ = fs::remove_file(&dest);
    }
    let url = format!("{}/packages/{}.sdp", package.base_url.trim_end_matches('/'), package.hash);
    let md5 = format!("{}.sdp", package.hash);
    // Validate using our sdp parser after download; HTTP md5 here is a check on
    // the compressed file if the server provides one, which it does not, so
    // pass None and validate the SDP content hash below.
    let _ = md5;
    download_http_file(&[url], &dest, None, progress, cancel)?;
    match parse_sdp_file(&dest, Some(&package.hash)) {
        Ok(entries) => Ok(entries),
        Err(e) => {
            let _ = fs::remove_file(&dest);
            Err(e)
        }
    }
}

fn crc32_file(path: &Path) -> Result<(u32, [u8; 16], u64), String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut dec = GzDecoder::new(BufReader::new(f));
    let mut buf = [0u8; 65536];
    let mut crc = Crc::new();
    let mut hasher = Md5::new();
    let mut total = 0u64;
    loop {
        let n = dec.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        crc.update(&buf[..n]);
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    let mut md5 = [0u8; 16];
    md5.copy_from_slice(&hasher.finalize());
    Ok((crc.sum(), md5, total))
}

fn validate_pool_file(path: &Path, entry: &SdpEntry) -> bool {
    match crc32_file(path) {
        Ok((crc, md5, size)) => {
            crc == entry.crc32 && md5 == entry.md5 && size as u32 == entry.size
        }
        Err(_) => false,
    }
}

/// Download all files of a rapid package through `streamer.cgi`.
pub fn download_rapid_package(
    spring_root: &Path,
    package: &RapidPackage,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let mut visited = HashSet::new();
    let mut packages_index: Option<Vec<RapidPackage>> = None;
    download_rapid_recursive(
        spring_root,
        package,
        progress,
        cancel,
        &mut visited,
        &mut packages_index,
        0,
    )
}

fn download_rapid_recursive(
    spring_root: &Path,
    package: &RapidPackage,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
    visited: &mut HashSet<String>,
    packages_index: &mut Option<Vec<RapidPackage>>,
    depth: usize,
) -> Result<(), String> {
    if depth > 8 {
        return Err("rapid dependency recursion too deep".into());
    }
    if !visited.insert(package.hash.to_lowercase()) {
        return Ok(());
    }
    if cancelled(cancel) {
        return Err("download cancelled".into());
    }
    fs::create_dir_all(spring_root.join("packages")).map_err(|e| e.to_string())?;

    let entries = download_sdp_if_needed(spring_root, package, progress, cancel)?;

    // Find missing pool files.
    let mut missing: Vec<usize> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let pool = pool_file_path(spring_root, &entry.md5_hex())?;
        if !pool.is_file() || !validate_pool_file(&pool, entry) {
            if pool.is_file() {
                let _ = fs::remove_file(&pool);
            }
            missing.push(idx);
        }
    }

    if !missing.is_empty() {
        // Build bit array: one bit per SDP entry, set for missing files.
        let mut bits = vec![0u8; (entries.len() + 7) / 8];
        for &idx in &missing {
            bits[idx / 8] |= 1u8 << (idx % 8);
        }
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&bits).map_err(|e| e.to_string())?;
        let body = enc.finish().map_err(|e| e.to_string())?;

        let url = format!(
            "{}/streamer.cgi?{}",
            package.base_url.trim_end_matches('/'),
            package.hash
        );
        let client = http_client()?;
        let resp = client
            .post(sanitize_url(&url))
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .map_err(|e| format!("rapid streamer request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("rapid streamer HTTP {}", resp.status()));
        }
        let total_compressed = resp.content_length();
        let mut reader = resp;
        let mut received = 0u64;
        let mut throttle = ProgressThrottle::new();
        let mut temp_files = Vec::new();
        for &idx in &missing {
            if cancelled(cancel) {
                cleanup_files(&temp_files);
                return Err("download cancelled".into());
            }
            let entry = &entries[idx];
            let mut len_buf = [0u8; 4];
            reader
                .read_exact(&mut len_buf)
                .map_err(|e| format!("streamer ended early: {e}"))?;
            received += 4;
            let comp_len = u32::from_be_bytes(len_buf) as u64;
            if comp_len == 0 || comp_len > 512 * 1024 * 1024 {
                cleanup_files(&temp_files);
                return Err(format!("invalid streamed file length {comp_len}"));
            }
            let pool = pool_file_path(spring_root, &entry.md5_hex())?;
            ensure_parent(&pool)?;
            let tmp = part_path(&pool);
            let mut file = File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
            let mut remaining = comp_len;
            let mut buf = [0u8; 65536];
            while remaining > 0 {
                if cancelled(cancel) {
                    drop(file);
                    cleanup_files(&temp_files);
                    return Err("download cancelled".into());
                }
                let want = remaining.min(buf.len() as u64) as usize;
                let n = reader
                    .read(&mut buf[..want])
                    .map_err(|e| format!("streamer read error: {e}"))?;
                if n == 0 {
                    cleanup_files(&temp_files);
                    return Err("streamer ended mid-file".into());
                }
                file.write_all(&buf[..n])
                    .map_err(|e| format!("write pool file: {e}"))?;
                remaining -= n as u64;
                received += n as u64;
                throttle.emit(progress, received, total_compressed, false);
            }
            file.flush().map_err(|e| e.to_string())?;
            drop(file);
            temp_files.push(tmp.clone());
            if !validate_pool_file(&tmp, entry) {
                cleanup_files(&temp_files);
                return Err(format!(
                    "downloaded pool file failed validation: {} (md5 {})",
                    entry.filename,
                    entry.md5_hex()
                ));
            }
            let _ = fs::remove_file(&pool);
            fs::rename(&tmp, &pool).map_err(|e| format!("rename pool file: {e}"))?;
            temp_files.pop();
        }
        throttle.emit(progress, received, total_compressed.or(Some(received)), true);
    } else {
        let total: u64 = entries.iter().map(|e| e.size as u64).sum();
        progress(DownloadProgress {
            bytes: total,
            total: Some(total),
        });
    }

    // Dependencies (e.g. "Spring Features v1.9") refer to package names.
    if !package.depends.trim().is_empty() {
        if packages_index.is_none() {
            *packages_index = fetch_all_rapid_packages(spring_root, None, false, false).ok();
        }
        let dep_pkgs: Vec<RapidPackage> = {
            let all = packages_index.as_ref();
            let mut found = Vec::new();
            for dep in package.depends.split(';').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if let Some(dep_pkg) = all.and_then(|all| {
                    all.iter().find(|p| p.name.eq_ignore_ascii_case(dep)).cloned()
                }) {
                    found.push(dep_pkg);
                }
            }
            found
        };
        for dep_pkg in dep_pkgs {
            download_rapid_recursive(
                spring_root,
                &dep_pkg,
                progress,
                cancel,
                visited,
                packages_index,
                depth + 1,
            )?;
        }
    }
    Ok(())
}

fn cleanup_files(files: &[PathBuf]) {
    for f in files {
        let _ = fs::remove_file(f);
    }
}

// ---------------------------------------------------------------------------
// Engine archive extraction (optional, uses system tools, never pr-downloader)
// ---------------------------------------------------------------------------

/// Extract an engine archive (.7z/.zip) into `dest`. Prefers the local `7z`
/// binary and falls back to `unzip` for zip archives.
pub fn extract_archive(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let is_7z = archive
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    #[cfg(not(target_arch = "wasm32"))]
    if is_7z {
        // Pure Rust 7z extraction so no external 7z binary is required.
        sevenz_rust2::decompress_file(archive, dest)
            .map_err(|e| format!("7z extraction failed for {}: {e}", archive.display()))?;
        make_engine_executables(dest);
        return Ok(());
    }
    #[cfg(target_arch = "wasm32")]
    if is_7z {
        return Err("7z extraction is handled by the native host".into());
    }
    let candidates: Vec<(&str, Vec<String>)> = {
        let name = archive.to_string_lossy().to_string();
        let out = dest.to_string_lossy().to_string();
        vec![
            ("7z", vec!["x".into(), "-y".into(), format!("-o{out}"), name.clone()]),
            ("7za", vec!["x".into(), "-y".into(), format!("-o{out}"), name.clone()]),
            ("unzip", vec!["-o".into(), name, "-d".into(), out]),
        ]
    };
    let mut last_err = String::from("no archive extractor found (install 7z or unzip)");
    for (prog, args) in candidates {
        match std::process::Command::new(prog).args(&args).status() {
            Ok(status) if status.success() => {
                make_engine_executables(dest);
                return Ok(());
            }
            Ok(status) => {
                last_err = format!("{prog} exited with {status}");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                last_err = format!("{prog}: {e}");
            }
        }
    }
    Err(last_err)
}

#[cfg(unix)]
fn make_engine_executables(dest: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for name in ["spring", "spring-headless", "spring-dedicated", "pr-downloader"] {
        let p = dest.join(name);
        if let Ok(meta) = fs::metadata(&p) {
            let mut perms = meta.permissions();
            perms.set_mode(perms.mode() | 0o755);
            let _ = fs::set_permissions(&p, perms);
        }
    }
    // Some archives put binaries in a bin/ subdirectory.
    if let Ok(entries) = fs::read_dir(dest) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                make_engine_executables(&p);
            }
        }
    }
}

#[cfg(not(unix))]
fn make_engine_executables(_dest: &Path) {}

/// Compute a map of filename -> info for a downloaded SDP (useful for tests/UI).
pub fn inspect_sdp(path: &Path) -> Result<(String, BTreeMap<String, SdpEntry>), String> {
    let entries = parse_sdp_file(path, None)?;
    let map = entries
        .into_iter()
        .map(|e| (e.filename.clone(), e))
        .collect::<BTreeMap<_, _>>();
    Ok((file_md5_hex(path)?, map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;

    #[test]
    #[ignore]
    fn bar_engine_result_resolves_without_api() {
        let r = bar_engine_result("").expect("latest BAR engine result");
        assert!(r.filename.ends_with(".7z"), "{}", r.filename);
        assert_eq!(r.mirrors.len(), 1);
        let pinned = bar_engine_result("2026.07.04").expect("pinned BAR engine result");
        assert!(pinned.filename.contains("2026.07.04"), "{}", pinned.filename);
    }

    #[test]
    #[ignore]
    fn bar_arm64_engine_asset_url_exists() {
        let urls = bar_asset_urls_for("2026.11.13", "linux", "arm64");
        assert_eq!(
            urls[0],
            "https://github.com/beyond-all-reason/RecoilEngine/releases/download/2026.11.13/recoil_2026.11.13_arm64-linux.7z"
        );
        assert!(bar_url_exists(&urls[0]), "arm64 asset not reachable: {}", urls[0]);
    }

    #[test]
    fn bar_asset_urls_pick_target_arch() {
        // arm64 Linux selects the arm64 release archive, not amd64.
        let arm = bar_asset_urls_for("2026.11.13", "linux", "arm64");
        assert_eq!(
            arm[0],
            "https://github.com/beyond-all-reason/RecoilEngine/releases/download/2026.11.13/recoil_2026.11.13_arm64-linux.7z"
        );
        let x86 = bar_asset_urls_for("2026.11.13", "linux", "amd64");
        assert_eq!(
            x86[0],
            "https://github.com/beyond-all-reason/RecoilEngine/releases/download/2026.11.13/recoil_2026.11.13_amd64-linux.7z"
        );
        let win = bar_asset_urls_for("2026.11.13", "windows", "amd64");
        assert_eq!(
            win[0],
            "https://github.com/beyond-all-reason/RecoilEngine/releases/download/2026.11.13/recoil_2026.11.13_amd64-windows.7z"
        );
        // Host function follows the compiled target's arch/os naming.
        let host = bar_asset_urls("2026.11.13");
        let expected_arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
        assert!(host[0].contains(&format!("recoil_2026.11.13_{expected_arch}-")), "{}", host[0]);
        assert!(host[0].contains(if cfg!(windows) { "-windows.7z" } else { "-linux.7z" }), "{}", host[0]);
    }

    #[test]
    fn engine_asset_filter_matches_platform() {
        let arm = "recoil_2026.11.13_arm64-linux.7z";
        let x86 = "recoil_2026.11.13_amd64-linux.7z";
        let win = "recoil_2026.11.13_amd64-windows.7z";
        let sf_x86 = "spring_bar_.rel2501.2025.01.6_linux-64-minimal-portable.7z";
        assert!(engine_asset_filename_matches(arm, "linux", "arm64"));
        assert!(!engine_asset_filename_matches(x86, "linux", "arm64"));
        assert!(!engine_asset_filename_matches(win, "linux", "arm64"));
        assert!(!engine_asset_filename_matches(sf_x86, "linux", "arm64"));
        assert!(!engine_asset_filename_matches(arm, "linux", "amd64"));
        assert!(engine_asset_filename_matches(x86, "linux", "amd64"));
        assert!(engine_asset_filename_matches(win, "windows", "amd64"));
        assert!(engine_asset_filename_matches(sf_x86, "linux", "amd64"));
        assert!(!engine_asset_filename_matches("recoil_2026.11.13_amd64-linux-tracy.7z", "linux", "amd64"));
    }

    #[test]
    fn cache_path_matches_pr_downloader_layout() {
        assert_eq!(
            url_to_cache_path("https://repos.springrts.com/bar"),
            "repos.springrts.com/bar"
        );
        assert_eq!(
            url_to_cache_path("https://rapid.techa-rts.com/techa"),
            "rapid.techa-rts.com/techa"
        );
    }

    #[test]
    fn parses_sdp_big_endian_records() {
        // Build a tiny single-entry SDP, hash it, write gzipped, parse it back.
        let name = b"maps/test.smf";
        let file_md5 = [7u8; 16];
        let crc: u32 = 0x1234abcd;
        let size: u32 = 4242;
        let mut raw = Vec::new();
        raw.push(name.len() as u8);
        raw.extend_from_slice(name);
        raw.extend_from_slice(&file_md5);
        raw.extend_from_slice(&crc.to_be_bytes());
        raw.extend_from_slice(&size.to_be_bytes());

        let mut h = Md5::new();
        h.update(md5_bytes(name));
        h.update(file_md5);
        let expected: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();

        let dir = std::env::temp_dir().join(format!("rustlobby-sdp-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{expected}.sdp"));
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).unwrap();
        fs::write(&path, enc.finish().unwrap()).unwrap();

        let entries = parse_sdp_file(&path, Some(&expected)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].filename, "maps/test.smf");
        assert_eq!(entries[0].md5, file_md5);
        assert_eq!(entries[0].crc32, crc);
        assert_eq!(entries[0].size, size);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_repos_and_versions() {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"bar,https://repos.springrts.com/bar,,\nba,https://repos.springrts.com/ba,,\n")
            .unwrap();
        let repos = parse_rapid_repos(&enc.finish().unwrap()).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].short_name, "bar");

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"bar:git:abc,0123456789abcdef0123456789abcdef,,Beyond all Reason test-1\n")
            .unwrap();
        let pkgs = parse_versions_gz(&enc.finish().unwrap(), &repos[0]).unwrap();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].hash, "0123456789abcdef0123456789abcdef");
        assert_eq!(pkgs[0].name, "Beyond all Reason test-1");
        assert_eq!(pkgs[0].base_url, "https://repos.springrts.com/bar");
    }
}

}

/// Web builds have no local filesystem: replay listing stays empty.
#[cfg(target_arch = "wasm32")]
pub mod replays {
    /// Replay metadata (same shape as the native module).
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct ReplayInfo {
        pub path: String,
        pub name: String,
        pub engine_version: String,
        pub map: String,
        pub game: String,
        pub unix_time: u64,
        pub num_players: i32,
    }

    pub fn list_replays(_root: &std::path::Path) -> Vec<ReplayInfo> {
        Vec::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(target_arch = "wasm32")]
mod wasm_types {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    pub struct SpringFilesResult {
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub filename: String,
        #[serde(default)]
        pub category: String,
        #[serde(default)]
        pub md5: String,
        #[serde(default)]
        pub size: u64,
        #[serde(default)]
        pub version: String,
        #[serde(default)]
        pub mirrors: Vec<String>,
        #[serde(default)]
        pub depends: Vec<String>,
        #[serde(default)]
        pub springname: String,
        #[serde(default)]
        pub sdp: String,
        #[serde(default)]
        pub timestamp: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct RapidPackage {
        pub repo: String,
        pub short_name: String,
        pub hash: String,
        pub name: String,
        pub depends: String,
        pub base_url: String,
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm_types::*;
