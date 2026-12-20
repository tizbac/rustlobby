// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Discovery of installed Spring engine versions.
//!
//! Mirrors SkyLobby's layout: engines live under `<spring-root>/engine`, either
//! directly (`engine/<name>/spring`) or grouped one level deeper
//! (`engine/<platform>/<name>/spring`). Each engine directory can contain its
//! own `libunitsync.so`, which is why one worker process only loads one engine's
//! unitsync at a time and the lobby lets the user switch between engines.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    /// Version string as sent in the lobby protocol (e.g. `2026.11.10`).
    pub version: String,
    pub directory: String,
    pub unitsync_path: Option<String>,
    pub executable_path: Option<String>,
    pub headless_path: Option<String>,
}

impl EngineInfo {
    pub fn label(&self) -> String {
        if self.version.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.version, self.name)
        }
    }
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

fn find_existing(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    for name in names {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn is_engine_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let spring = exe_name("spring");
    let headless = exe_name("spring-headless");
    dir.join(&spring).is_file() || dir.join(&headless).is_file()
}

fn run_capture_with_timeout(exe: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    let line = out
        .lines()
        .rev()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())?
        .to_string();
    Some(line)
}

pub fn normalize_engine_version(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let mut s = raw.to_string();
    if let Some(rest) = s.strip_prefix("spring version ") {
        s = rest.trim().to_string();
    } else if let Some(rest) = s.strip_prefix("Spring ") {
        if let Some(idx) = rest.find(" (") {
            s = rest[..idx].trim().to_string();
        } else {
            s = rest.trim().to_string();
        }
    }
    // Older engines printed a bare sync number without a dot, while the
    // protocol version is e.g. "103.0".
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        s.push_str(".0");
    }
    s
}

fn detect_version(headless: Option<&Path>, spring: Option<&Path>) -> String {
    if let Some(h) = headless {
        if let Some(v) = run_capture_with_timeout(h, &["--sync-version"], Duration::from_millis(1500)) {
            let norm = normalize_engine_version(&v);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    if let Some(s) = spring {
        if let Some(v) = run_capture_with_timeout(s, &["--version"], Duration::from_millis(1500)) {
            let norm = normalize_engine_version(&v);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    String::new()
}

fn engine_info(dir: &Path) -> Option<EngineInfo> {
    if !is_engine_dir(dir) {
        return None;
    }
    let spring = find_existing(dir, &[&exe_name("spring")]);
    let headless = find_existing(dir, &[&exe_name("spring-headless")]);
    let unitsync = find_existing(
        dir,
        &[
            if cfg!(windows) { "unitsync.dll" } else { "libunitsync.so" },
            if cfg!(windows) { "libunitsync.dll" } else { "unitsync.so" },
        ],
    );
    let version = detect_version(headless.as_deref(), spring.as_deref());
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(EngineInfo {
        name,
        version,
        directory: dir.to_string_lossy().into_owned(),
        unitsync_path: unitsync.map(|p| p.to_string_lossy().into_owned()),
        executable_path: spring.map(|p| p.to_string_lossy().into_owned()),
        headless_path: headless.map(|p| p.to_string_lossy().into_owned()),
    })
}

/// Scan `<spring-root>/engine` for installed engines (one or two directory
/// levels deep), detect their versions via `--sync-version` and return them
/// newest-version-first. Never loads unitsync itself.
pub fn discover_engines(spring_root: &Path) -> Vec<EngineInfo> {
    let engines_dir = spring_root.join("engine");
    let mut found: Vec<EngineInfo> = Vec::new();
    let Ok(read_dir) = fs::read_dir(&engines_dir) else {
        return found;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(info) = engine_info(&path) {
            found.push(info);
            continue;
        }
        if let Ok(sub) = fs::read_dir(&path) {
            for sub_entry in sub.flatten() {
                let sub_path = sub_entry.path();
                if !sub_path.is_dir() {
                    continue;
                }
                if let Some(info) = engine_info(&sub_path) {
                    found.push(info);
                }
            }
        }
    }
    // Deduplicate by canonical directory (symlinks may point at the same engine).
    found.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.name.cmp(&b.name)));
    let mut seen = HashSet::new();
    found.retain(|e| {
        let key = fs::canonicalize(&e.directory).unwrap_or_else(|_| PathBuf::from(&e.directory));
        seen.insert(key)
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_normalization() {
        assert_eq!(normalize_engine_version("2026.11.10"), "2026.11.10");
        assert_eq!(normalize_engine_version("spring version 2025.06.05"), "2025.06.05");
        assert_eq!(normalize_engine_version("103"), "103.0");
        assert_eq!(
            normalize_engine_version("Spring 0.79.1.2 (0.79.1.2-0-gbb45722)"),
            "0.79.1.2"
        );
    }
}
