// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Generic static file-index download sources (e.g. hakora.xyz map indexes).
//!
//! A source is a JSON index listing files of one category plus the folder the
//! files live in. The index is cached on disk (`<root>/cache/<cache_file>`)
//! and revalidated with `If-Modified-Since` / `Last-Modified` so unchanged
//! indexes cost a single 304 response. Adding another mirror/index in the
//! future is one entry in [`FILE_INDEXES`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Deserialize;

use crate::{download_http_file, DownloadProgress};

/// One static index source.
#[derive(Debug, Clone, Copy)]
pub struct FileIndex {
    /// Stable id (used for logs/toasts).
    pub id: &'static str,
    /// Human-readable label.
    pub label: &'static str,
    /// URL of the JSON index.
    pub index_url: &'static str,
    /// Resource category of the listed files (`map`, `game`, ...).
    pub category: &'static str,
    /// Cache file name under `<root>/cache/`.
    pub cache_file: &'static str,
}

/// Index sources tried before/alongside SpringFiles. Add new entries here.
pub const FILE_INDEXES: &[FileIndex] = &[FileIndex {
    id: "hakora-maps",
    label: "Hakora",
    index_url: "https://www.hakora.xyz/files/springrts/maps/index.json",
    category: "map",
    cache_file: "hakoraindex.json",
}];

/// One entry of a file index.
#[derive(Debug, Clone, Deserialize)]
pub struct IndexEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub filename: String,
    /// Fully resolved download URL (same folder as the index).
    #[serde(default, skip)]
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Deserialize)]
struct IndexFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    map_name: Option<String>,
    #[serde(default)]
    filename: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IndexDoc {
    #[serde(default)]
    maps: Option<Vec<IndexFile>>,
    #[serde(default)]
    games: Option<Vec<IndexFile>>,
    #[serde(default)]
    files: Option<Vec<IndexFile>>,
}

/// Folder the index lives in (everything up to the last '/').
fn index_base(index_url: &str) -> String {
    match index_url.rfind('/') {
        Some(i) => index_url[..i].to_string(),
        None => index_url.to_string(),
    }
}

fn cache_paths(root: &Path, idx: &FileIndex) -> (PathBuf, PathBuf) {
    let cache = root.join("cache").join(idx.cache_file);
    let meta = root
        .join("cache")
        .join(format!("{}.lastmodified", idx.cache_file));
    (cache, meta)
}

/// Parse an index document into entries with resolved URLs.
fn parse_index(doc_text: &str, idx: &FileIndex) -> Result<Vec<IndexEntry>, String> {
    let doc: IndexDoc =
        serde_json::from_str(doc_text).map_err(|e| format!("invalid index json: {e}"))?;
    let base = index_base(idx.index_url);
    let files = doc
        .maps
        .or(doc.games)
        .or(doc.files)
        .unwrap_or_default();
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let Some(filename) = f.filename else { continue };
        if filename.is_empty() {
            continue;
        }
        let url = if filename.starts_with("http://") || filename.starts_with("https://") {
            filename.clone()
        } else {
            format!("{}/{}", base, filename.trim_start_matches('/'))
        };
        out.push(IndexEntry {
            name: f
                .map_name
                .or(f.name)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| filename.clone()),
            filename,
            url,
            size: 0,
        });
    }
    Ok(out)
}

/// Fetch (and cache) a file index, revalidating with If-Modified-Since.
pub fn fetch_index(
    root: &Path,
    idx: &FileIndex,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<Vec<IndexEntry>, String> {
    let (cache, meta) = cache_paths(root, idx);
    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(last_mod) = fs::read_to_string(&meta) {
        let last_mod = last_mod.trim();
        if !last_mod.is_empty() {
            if let Ok(v) = last_mod.parse::<reqwest::header::HeaderValue>() {
                headers.insert(reqwest::header::IF_MODIFIED_SINCE, v);
            }
        }
    }
    let client = super::http_client()?;
    let mut req = client.get(idx.index_url);
    if headers.contains_key(reqwest::header::IF_MODIFIED_SINCE) {
        req = req.headers(headers);
    }
    let resp = req
        .send()
        .map_err(|e| format!("index request failed: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 304 {
        // Not modified: use the cached copy.
        if cache.is_file() {
            let text = fs::read_to_string(&cache).map_err(|e| e.to_string())?;
            return parse_index(&text, idx);
        }
        return Err("index not modified but no cache present".into());
    }
    if !status.is_success() {
        // Fall back to a stale cache rather than failing the download.
        if cache.is_file() {
            let text = fs::read_to_string(&cache).map_err(|e| e.to_string())?;
            return parse_index(&text, idx);
        }
        return Err(format!("index HTTP {status}"));
    }
    let last_modified = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    fs::create_dir_all(root.join("cache")).map_err(|e| e.to_string())?;
    fs::write(&cache, &text).map_err(|e| e.to_string())?;
    if !last_modified.is_empty() {
        let _ = fs::write(&meta, last_modified);
    }
    let _ = progress;
    let _ = cancel;
    parse_index(&text, idx)
}

/// Normalized lookup key (lowercase alphanumeric only).
fn norm(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    let lower = lower
        .strip_suffix(".sd7")
        .or_else(|| lower.strip_suffix(".sdz"))
        .unwrap_or(&lower);
    lower.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Search cached index entries by name (exact normalized match first, then
/// containment).
pub fn search_index(entries: &[IndexEntry], query: &str) -> Vec<IndexEntry> {
    let q = norm(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut exact = Vec::new();
    let mut partial = Vec::new();
    for e in entries {
        let n = norm(&e.name);
        let f = norm(&e.filename);
        if n == q || f == q {
            exact.push(e.clone());
        } else if n.contains(&q) || f.contains(&q) {
            partial.push(e.clone());
        }
    }
    exact.into_iter().chain(partial).collect()
}

/// Download an index entry into the standard spring directory layout.
pub fn download_index_entry(
    root: &Path,
    entry: &IndexEntry,
    idx: &FileIndex,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf, String> {
    let filename = entry.filename.trim_start_matches('/');
    let dir = match idx.category {
        "map" | "maps" => root.join("maps"),
        "game" | "games" => root.join("games"),
        c if c.starts_with("engine") => root.join("download").join("engine"),
        _ => return Err(format!("unsupported category {}", idx.category)),
    };
    let dest = dir.join(filename);
    download_http_file(&[entry.url.clone()], &dest, None, progress, cancel)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn hakora_index_fetch_and_search() {
        let root = std::path::PathBuf::from(
            std::env::var("HOME").unwrap_or_default(),
        )
        .join(".spring");
        let idx = &FILE_INDEXES[0];
        let entries = fetch_index(
            &root,
            idx,
            &mut |_p| {},
            None,
        )
        .expect("fetch index");
        assert!(!entries.is_empty());
        let hits = search_index(&entries, "DeltaSiegeDry");
        assert!(!hits.is_empty(), "expected DeltaSiegeDry in index");
        let h = &hits[0];
        assert!(h.url.contains("hakora.xyz"), "{}", h.url);
        // Second fetch revalidates via If-Modified-Since (304) and still works.
        let entries2 = fetch_index(&root, idx, &mut |_p| {}, None).expect("refetch");
        assert_eq!(entries2.len(), entries.len());
    }

    #[test]
    fn parses_index_documents() {
        let idx = FileIndex {
            id: "t",
            label: "t",
            index_url: "https://example.com/files/maps/index.json",
            category: "map",
            cache_file: "t.json",
        };
        let doc = r#"{"maps":[{"filename":"a.sd7","map_name":"Alpha Map"}]}"#;
        let entries = parse_index(doc, &idx).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url, "https://example.com/files/maps/a.sd7");
        assert_eq!(entries[0].name, "Alpha Map");
        let hits = search_index(&entries, "alpha_map");
        assert_eq!(hits.len(), 1);
    }
}