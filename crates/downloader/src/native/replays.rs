// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Spring replay (demo) discovery and header parsing.
//!
//! Replays live in `<spring-root>/demos` as gzip-compressed demofiles
//! (`.sdfz`, or `.barreplay` for BAR). The layout follows the engine's
//! `demofile.h`:
//!
//! ```text
//! char magic[16]          "spring demofile\0"
//! int  version            DEMOFILE_VERSION
//! int  headerSize         sizeof(DemoFileHeader)
//! char versionString[256] engine version that recorded it
//! u8   gameID[16]
//! u64  unixTime
//! int  scriptSize         start script length
//! int  demoStreamSize
//! ...
//! <start script>          (scriptSize bytes, INI-like)
//! ```
//!
//! The start script carries the map (`MapName`) and game (`GameType`), and
//! `versionString` tells which engine built the replay so the lobby can offer
//! to download it.

use std::fs;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;

/// Replay extensions accepted when listing (engine config default + BAR).
const REPLAY_EXTS: &[&str] = &["sdfz", "barreplay", "smf"];

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReplayInfo {
    pub path: String,
    pub name: String,
    /// Engine version string recorded in the replay (e.g. "105", "2026.11.13").
    pub engine_version: String,
    pub map: String,
    pub game: String,
    pub unix_time: u64,
    pub num_players: i32,
}

fn read_le_i32(b: &[u8], off: usize) -> i32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[off..off + 4]);
    i32::from_le_bytes(a)
}

fn read_le_u64(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

/// Parse one replay file's header + start script. Returns None when the file
/// is not a Spring demofile.
pub fn read_replay_info(path: &Path) -> Option<ReplayInfo> {
    let file = fs::File::open(path).ok()?;
    let mut dec = GzDecoder::new(file);
    // Header is a few hundred bytes; the start script follows it directly.
    let mut head = Vec::new();
    dec.by_ref()
        .take(512)
        .read_to_end(&mut head)
        .ok()?;
    if head.len() < 16 || &head[..16] != b"spring demofile\0" {
        return None;
    }
    // offsets per demofile.h (packed)
    let version = read_le_i32(&head, 16);
    let header_size = read_le_i32(&head, 20);
    if header_size <= 0 || version <= 0 {
        return None;
    }
    let version_string = String::from_utf8_lossy(&head[24..24 + 256])
        .trim_matches('\0')
        .trim()
        .to_string();
    // unixTime at 24+256+16 = 296; scriptSize at 304; demoStreamSize 308;
    // gameTime 312; wallclock 316; numPlayers 320.
    let unix_time = if head.len() >= 304 {
        read_le_u64(&head, 296)
    } else {
        0
    };
    let script_size = if head.len() >= 308 {
        read_le_i32(&head, 304)
    } else {
        0
    };
    let num_players = if head.len() >= 324 {
        read_le_i32(&head, 320)
    } else {
        0
    };
    // Read the start script: it starts at stream offset `header_size`. The
    // first 512 bytes are already buffered in `head`, so reuse the tail of
    // them and decompress only what is still missing.
    let mut script = Vec::new();
    if script_size > 0 {
        let header_end = header_size as usize;
        if header_end < head.len() {
            script.extend_from_slice(&head[header_end..]);
        } else if header_end > head.len() {
            let mut sink = vec![0u8; header_end - head.len()];
            dec.read_exact(&mut sink).ok()?;
        }
        let remaining = (script_size as usize).saturating_sub(script.len());
        if remaining > 0 {
            dec.by_ref()
                .take(remaining as u64)
                .read_to_end(&mut script)
                .ok()?;
        }
        script.truncate(script_size as usize);
    }
    let script_text = String::from_utf8_lossy(&script).to_string();
    let mut map = String::new();
    let mut game = String::new();
    for line in script_text.lines() {
        // Start-script keys are lowercase TDF keys.
        let line = line.trim().to_lowercase();
        if let Some(v) = line.strip_prefix("mapname=") {
            map = v.trim_end_matches(';').trim().to_string();
        } else if let Some(v) = line.strip_prefix("gametype=") {
            game = v.trim_end_matches(';').trim().to_string();
        }
    }
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    Some(ReplayInfo {
        path: path.to_string_lossy().into_owned(),
        name,
        engine_version: version_string,
        map,
        game,
        unix_time,
        num_players,
    })
}

/// List replays in `<root>/demos`, newest first.
pub fn list_replays(root: &Path) -> Vec<ReplayInfo> {
    let dir = root.join("demos");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) else {
            continue;
        };
        if !REPLAY_EXTS.contains(&ext.as_str()) {
            continue;
        }
        if let Some(info) = read_replay_info(&path) {
            out.push(info);
        }
    }
    out.sort_by(|a, b| b.unix_time.cmp(&a.unix_time));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn lists_local_replays() {
        let root = std::path::PathBuf::from(std::env::var("SPRING_ROOT").unwrap_or_else(|_| {
            format!("{}/.spring", std::env::var("HOME").unwrap_or_default())
        }));
        let replays = list_replays(&root);
        assert!(!replays.is_empty(), "expected replays in {}", root.display());
        let r = &replays[0];
        println!("{:?} engine={} map={} game={}", r.name, r.engine_version, r.map, r.game);
    }
}