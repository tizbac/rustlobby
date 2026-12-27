// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! UnitSync worker process implementation.
//!
//! This code runs only in the helper process launched with
//! `--unitsync-worker`. `libloading::Library` is the only place `unitsync.so`
//! is mapped into memory.

use std::collections::BTreeMap;
use std::ffi::{c_char, CStr, CString};
use std::io::{self, BufRead, Cursor, Write};

use base64::Engine as _;
use libloading::Library;
use serde_json::{json, Value};

use crate::{
    unitdefs, GameEntry, GameInfo, LoadedData, MapEntry, MapInfo, MapLayer, MapPreview, SidePicture,
    SkirmishAIInfo, UnitInfo, WorkerOp, WorkerRequest, WorkerResponse,
};

type InitFn = unsafe extern "C" fn(bool, i32) -> i32;
type UnInitFn = unsafe extern "C" fn();
type GetStrFn = unsafe extern "C" fn() -> *const c_char;
type GetMapCountFn = unsafe extern "C" fn() -> i32;
type GetMapNameFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetMapChecksumFn = unsafe extern "C" fn(i32) -> u32;
type GetMapArchiveCountFn = unsafe extern "C" fn(*const c_char) -> i32;
type GetMapArchiveNameFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetModCountFn = unsafe extern "C" fn() -> i32;
type GetModInfoCountFn = unsafe extern "C" fn(i32) -> i32;
type GetSkirmishAICountFn = unsafe extern "C" fn() -> i32;
type GetSkirmishAIInfoCountFn = unsafe extern "C" fn(i32) -> i32;
type GetInfoKeyFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetInfoTypeFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetInfoValueStrFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetInfoValueIntFn = unsafe extern "C" fn(i32) -> i32;
type GetInfoValueFloatFn = unsafe extern "C" fn(i32) -> f32;
type GetInfoValueBoolFn = unsafe extern "C" fn(i32) -> bool;
type GetModArchiveFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetModChecksumFromNameFn = unsafe extern "C" fn(*const c_char) -> u32;
type GetModChecksumFn = unsafe extern "C" fn(i32) -> u32;
type GetDataDirFn = unsafe extern "C" fn() -> *const c_char;
type GetDataDirByIndexFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetDataDirCountFn = unsafe extern "C" fn() -> i32;
type GetNextErrorFn = unsafe extern "C" fn() -> *const c_char;
type GetModIndexFn = unsafe extern "C" fn(*const c_char) -> i32;
type AddAllArchivesFn = unsafe extern "C" fn(*const c_char);
type RemoveAllArchivesFn = unsafe extern "C" fn();
type GetSideCountFn = unsafe extern "C" fn() -> i32;
type GetSideNameFn = unsafe extern "C" fn(i32) -> *const c_char;
type GetMinimapFn = unsafe extern "C" fn(*const c_char, i32) -> *mut u16;
type GetInfoMapSizeFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *mut i32, *mut i32) -> i32;
type GetInfoMapFn = unsafe extern "C" fn(*const c_char, *const c_char, *mut u8, i32) -> i32;
type GetMapMinHeightFn = unsafe extern "C" fn(*const c_char) -> f32;
type GetMapMaxHeightFn = unsafe extern "C" fn(*const c_char) -> f32;
type OpenFileVfsFn = unsafe extern "C" fn(*const c_char) -> i32;
type CloseFileVfsFn = unsafe extern "C" fn(i32);
type ReadFileVfsFn = unsafe extern "C" fn(i32, *mut u8, i32) -> i32;
type FileSizeVfsFn = unsafe extern "C" fn(i32) -> i32;

fn cstr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn strip_log_timestamp(line: &str) -> &str {
    let line = line.trim_start_matches('\u{feff}').trim();
    if let Some(rest) = line.strip_prefix("[t=") {
        if let Some(pos) = rest.find("] ") {
            return rest[pos + 2..].trim();
        }
    }
    line
}

/// Recursively list files under `root` with `/`-separated relative paths.
fn list_dir_files(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(root: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(root) else {
            return;
        };
        for ent in rd.flatten() {
            let path = ent.path();
            let rel = path.strip_prefix(base).unwrap_or(&path);
            if path.is_dir() {
                walk(&path, base, out);
            } else if let Some(s) = rel.to_str() {
                out.push(s.replace('\\', "/"));
            }
        }
    }
    walk(root, root, &mut out);
    out
}

/// Game archive access: plain zip archives or Rapid/SDP packages (index in
/// `packages/*.sdp`, content gzipped in `pool/`).
enum GameArchive {
    Zip(zip::ZipArchive<std::fs::File>),
    /// Mod installed as a plain directory tree (symlinked .sdd/.sdz).
    Dir { root: std::path::PathBuf },
    Sdp {
        entries: Vec<(String, String)>,
        lower: std::collections::HashMap<String, usize>,
        root: std::path::PathBuf,
    },
}

impl GameArchive {
    fn names(&mut self) -> Vec<String> {
        match self {
            GameArchive::Zip(z) => {
                let mut out = Vec::new();
                for i in 0..z.len() {
                    if let Ok(f) = z.by_index(i) {
                        out.push(f.name().to_string());
                    }
                }
                out
            }
            GameArchive::Sdp { entries, .. } => {
                entries.iter().map(|(n, _)| n.clone()).collect()
            }
            GameArchive::Dir { root } => list_dir_files(root),
        }
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>, String> {
        match self {
            GameArchive::Zip(z) => {
                if let Ok(mut f) = z.by_name(name) {
                    let mut buf = Vec::new();
                    std::io::Read::read_to_end(&mut f, &mut buf)
                        .map_err(|e| e.to_string())?;
                    return Ok(buf);
                }
                let lower = name.to_lowercase();
                for i in 0..z.len() {
                    let n = z
                        .by_index(i)
                        .map(|f| f.name().to_string())
                        .unwrap_or_default();
                    if !n.is_empty() && n.to_lowercase() == lower {
                        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
                        let mut buf = Vec::new();
                        std::io::Read::read_to_end(&mut f, &mut buf)
                            .map_err(|e| e.to_string())?;
                        return Ok(buf);
                    }
                }
                Err(format!("file not found in archive: {name}"))
            }
            GameArchive::Dir { root } => {
                let cand = root.join(name);
                if cand.is_file() {
                    return std::fs::read(&cand).map_err(|e| e.to_string());
                }
                let lower = name.to_lowercase();
                let names = list_dir_files(root);
                for n in names {
                    if n.to_lowercase() == lower {
                        if let Ok(b) = std::fs::read(root.join(&n)) {
                            return Ok(b);
                        }
                    }
                }
                Err(format!("file not found in directory: {name}"))
            }
            GameArchive::Sdp { entries, lower, root } => {
                let idx = *lower
                    .get(&name.to_lowercase())
                    .ok_or_else(|| format!("file not found in package: {name}"))?;
                let (_, md5) = &entries[idx];
                let pool =
                    lobby_downloader::pool_file_path(root, md5).map_err(|e| e.to_string())?;
                let file = std::fs::File::open(&pool)
                    .map_err(|e| format!("pool {}: {e}", pool.display()))?;
                let mut dec = flate2::read::GzDecoder::new(file);
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut dec, &mut buf)
                    .map_err(|e| e.to_string())?;
                Ok(buf)
            }
        }
    }

    fn read_text(&mut self, name: &str) -> Result<String, String> {
        let bytes = self.read(name)?;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }

    /// Read several archive entries in one pass, building any filename index
    /// once instead of rescanning the archive for every missing texture
    /// candidate.
    fn read_many(&mut self, names: &[String]) -> Vec<Option<Vec<u8>>> {
        match self {
            GameArchive::Zip(z) => {
                let mut lower = std::collections::HashMap::with_capacity(z.len());
                for i in 0..z.len() {
                    if let Ok(f) = z.by_index(i) {
                        lower.insert(f.name().replace('\\', "/").to_lowercase(), i);
                    }
                }
                names
                    .iter()
                    .map(|name| {
                        let idx = *lower.get(&name.replace('\\', "/").to_lowercase())?;
                        let mut f = z.by_index(idx).ok()?;
                        let mut buf = Vec::new();
                        std::io::Read::read_to_end(&mut f, &mut buf).ok()?;
                        Some(buf)
                    })
                    .collect()
            }
            GameArchive::Dir { root } => {
                let files = list_dir_files(root);
                let index: std::collections::HashMap<String, String> = files
                    .into_iter()
                    .map(|n| (n.to_lowercase(), n))
                    .collect();
                names
                    .iter()
                    .map(|name| {
                        let rel = index.get(&name.replace('\\', "/").to_lowercase())?;
                        std::fs::read(root.join(rel)).ok()
                    })
                    .collect()
            }
            GameArchive::Sdp {
                entries,
                lower,
                root,
            } => names
                .iter()
                .map(|name| {
                    let idx = *lower.get(&name.replace('\\', "/").to_lowercase())?;
                    let (_, md5) = &entries[idx];
                    let pool = lobby_downloader::pool_file_path(root, md5).ok()?;
                    let file = std::fs::File::open(pool).ok()?;
                    let mut dec = flate2::read::GzDecoder::new(file);
                    let mut buf = Vec::new();
                    std::io::Read::read_to_end(&mut dec, &mut buf).ok()?;
                    Some(buf)
                })
                .collect(),
        }
    }
}

/// Lowercase basename -> archive path map for `unitpics/` files, used to find
/// icons even when a game stores them in per-faction subdirectories (TAP
/// keeps them in `unitpics/Bow/`, `unitpics/Kern/`, ...).
fn build_icon_index(names: &[String]) -> std::collections::HashMap<String, String> {
    let mut index: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for n in names {
        let norm = n.replace('\\', "/");
        let lower = norm.to_lowercase();
        if !lower.starts_with("unitpics/") || lower.ends_with('/') {
            continue;
        }
        let Some(file) = lower.rsplit('/').next() else {
            continue;
        };
        if file.is_empty() {
            continue;
        }
        index
            .entry(file.to_string())
            .and_modify(|existing| {
                if norm.len() < existing.len() {
                    *existing = n.clone();
                }
            })
            .or_insert_with(|| n.clone());
    }
    index
}

#[cfg(test)]
mod tests {
    use super::build_icon_index;

    #[test]
    fn icon_index_matches_nested_unitpics_basenames() {
        let names = vec![
            "unitpics/Bow/armaak.dds".to_string(),
            "unitpics/Kern/corcom.dds".to_string(),
            "unitpics/".to_string(),
        ];
        let icons = build_icon_index(&names);
        assert_eq!(icons.get("armaak.dds").unwrap(), "unitpics/Bow/armaak.dds");
        assert_eq!(icons.get("corcom.dds").unwrap(), "unitpics/Kern/corcom.dds");
        assert!(!icons.contains_key("bow"));
    }
}

/// Find and PNG-encode a unit's build icon (`unitpics/`), preferring the
/// explicit `buildPic` field from legacy FBI defs when present. Nested
/// per-faction `unitpics/<side>/<name>.<ext>` directories are matched by
/// basename.
fn unit_icon_b64(
    archive: &mut GameArchive,
    icons: &std::collections::HashMap<String, String>,
    unit: &str,
    build_pic: &str,
) -> Option<String> {
    let lower = unit.to_lowercase();
    let mut wanted: Vec<String> = Vec::new();
    let pic = build_pic
        .trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_lowercase();
    if !pic.is_empty() {
        let file = pic.rsplit('/').next().unwrap_or(&pic);
        if !file.is_empty() {
            wanted.push(file.to_string());
        }
        let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
        if !stem.is_empty() {
            for ext in ["dds", "tga", "png", "bmp"] {
                wanted.push(format!("{stem}.{ext}"));
            }
        }
    }
    for ext in ["dds", "tga", "png", "bmp"] {
        wanted.push(format!("{lower}.{ext}"));
    }
    let mut candidates: Vec<String> = Vec::new();
    for w in wanted {
        if let Some(path) = icons.get(&w) {
            if !candidates.contains(path) {
                candidates.push(path.clone());
            }
        }
    }
    candidates.into_iter().find_map(|path| {
        let bytes = archive.read(&path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let rgba = img.to_rgba8();
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(base64::engine::general_purpose::STANDARD.encode(png))
    })
}

struct UnitSyncLib {
    lib: Library,
    initialized: bool,
    path: String,
    /// Cache of decoded map info: GetMapInfoCount LZMA-decodes the map
    /// archive, which is far too expensive to repeat per preview request.
    info_cache: std::cell::RefCell<std::collections::HashMap<String, MapInfo>>,
}

/// Load the engine's unitsync library.
///
/// On Windows, Spring's `unitsync.dll` (MinGW build) depends on DLLs shipped
/// next to it in the engine directory (`zlib1.dll`, `libwinpthread-1.dll`,
/// ...). A plain `LoadLibraryExW(path, NULL, 0)` only searches the worker
/// executable's directory, System32 and PATH, so it fails with error 126
/// ("The specified module could not be found") unless the engine directory is
/// in PATH. `LOAD_WITH_ALTERED_SEARCH_PATH` makes the loader also search the
/// directory of the DLL being loaded.
fn load_unitsync_library(path: &str) -> Result<Library, String> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            Library as WindowsLibrary, LOAD_WITH_ALTERED_SEARCH_PATH,
        };
        // Also add the engine directory to the DLL search path for anything
        // unitsync.dll may load lazily after the initial LoadLibraryEx call.
        unsafe extern "system" {
            fn SetDllDirectoryW(lpPathName: *const u16) -> i32;
        }
        // Relative paths and bare file names are not affected by the altered
        // search path; resolve them against the current directory first.
        let full = std::path::Path::new(path);
        let load_path = if full.is_absolute() {
            full.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|d| d.join(full))
                .unwrap_or_else(|_| full.to_path_buf())
        };
        if let Some(dir) = load_path.parent() {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = dir
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                SetDllDirectoryW(wide.as_ptr());
            }
        }
        match unsafe {
            WindowsLibrary::load_with_flags(&load_path, LOAD_WITH_ALTERED_SEARCH_PATH)
        } {
            Ok(lib) => Ok(lib.into()),
            Err(e) => {
                // Fall back to the default search order just in case the
                // altered-search-path call is rejected for this path.
                unsafe { Library::new(path) }
                    .map_err(|_| format!("cannot load {path}: {e}"))
            }
        }
    }
    #[cfg(not(windows))]
    {
        unsafe { Library::new(path) }.map_err(|e| format!("cannot load {path}: {e}"))
    }
}

impl UnitSyncLib {
    fn open(path: &str) -> Result<Self, String> {
        unsafe {
            let lib = load_unitsync_library(path)?;
            let mut s = Self {
                lib,
                initialized: false,
                path: path.to_string(),
                info_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            };
            // Check the few core symbols before calling Init.
            s.init_fn()?;
            s.uninit_fn()?;
            s.get_version_fn()?;
            s.get_map_count_fn()?;
            s.get_mod_count_fn()?;

            let init = s.init_fn()?;
            let ok = init(false, 0);
            if ok == 0 {
                let errors = s.next_errors();
                return Err(format!(
                    "unitsync Init returned 0{}",
                    if errors.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", errors.join("; "))
                    }
                ));
            }
            s.initialized = true;
            Ok(s)
        }
    }

    fn get<T>(&self, name: &[u8]) -> Result<T, String>
    where
        T: Copy,
    {
        unsafe {
            self.lib
                .get::<T>(name)
                .map(|s| *s)
                .map_err(|e| format!("unitsync missing symbol {}: {e}", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])))
        }
    }

    fn get_optional<T>(&self, name: &[u8]) -> Option<T>
    where
        T: Copy,
    {
        unsafe { self.lib.get::<T>(name).ok().map(|s| *s) }
    }

    fn init_fn(&self) -> Result<InitFn, String> {
        self.get(b"Init\0")
    }
    fn uninit_fn(&self) -> Result<UnInitFn, String> {
        self.get(b"UnInit\0")
    }
    fn get_version_fn(&self) -> Result<GetStrFn, String> {
        self.get(b"GetSpringVersion\0")
    }
    fn get_map_count_fn(&self) -> Result<GetMapCountFn, String> {
        self.get(b"GetMapCount\0")
    }
    fn get_mod_count_fn(&self) -> Result<GetModCountFn, String> {
        self.get(b"GetPrimaryModCount\0")
    }

    fn next_errors(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(f) = self.get_optional::<GetNextErrorFn>(b"GetNextError\0") {
            unsafe {
                loop {
                    let p = f();
                    if p.is_null() {
                        break;
                    }
                    out.push(cstr_to_string(p));
                    if out.len() > 64 {
                        break;
                    }
                }
            }
        }
        out
    }

    fn version(&self) -> String {
        let Ok(f) = self.get_version_fn() else {
            return String::new();
        };
        let mut v = cstr_to_string(unsafe { f() });
        // For old engines like "103" + patchset "0" build "103.0"; modern
        // engines like "2026.11.10" already include the full version.
        if !v.contains('.') {
            if let Some(release) =
                self.get_optional::<unsafe extern "C" fn() -> bool>(b"IsSpringReleaseVersion\0")
            {
                if let Some(patch) = self.get_optional::<GetStrFn>(b"GetSpringVersionPatchset\0") {
                    if unsafe { release() } {
                        let p = cstr_to_string(unsafe { patch() });
                        if !p.is_empty() {
                            v.push('.');
                            v.push_str(&p);
                        }
                    }
                }
            }
        }
        v
    }

    fn maps(&self) -> Result<Vec<MapEntry>, String> {
        // Computing archive checksums for every map is expensive (it hashes all
        // map archives). List names only here; MapInfo computes the checksum and
        // archive name for the selected map on demand.
        let count_fn = self.get_map_count_fn()?;
        let name_fn = self.get::<GetMapNameFn>(b"GetMapName\0")?;
        let count = unsafe { count_fn() };
        let mut maps = Vec::with_capacity(count.max(0) as usize);
        for i in 0..count {
            let name = cstr_to_string(unsafe { name_fn(i) });
            if name.is_empty() {
                continue;
            }
            maps.push(MapEntry {
                name,
                checksum: 0,
                archive: String::new(),
            });
        }
        maps.sort_by_key(|m| m.name.to_lowercase());
        Ok(maps)
    }

    fn info_values(&self, count: i32) -> BTreeMap<String, String> {
        let mut info = BTreeMap::new();
        let key_fn = self.get_optional::<GetInfoKeyFn>(b"GetInfoKey\0");
        let type_fn = self.get_optional::<GetInfoTypeFn>(b"GetInfoType\0");
        let str_fn = self.get_optional::<GetInfoValueStrFn>(b"GetInfoValueString\0");
        let int_fn = self.get_optional::<GetInfoValueIntFn>(b"GetInfoValueInteger\0");
        let float_fn = self.get_optional::<GetInfoValueFloatFn>(b"GetInfoValueFloat\0");
        let bool_fn = self.get_optional::<GetInfoValueBoolFn>(b"GetInfoValueBool\0");
        let (Some(key_fn), Some(str_fn)) = (key_fn, str_fn) else {
            return info;
        };
        for i in 0..count.max(0) {
            let key = cstr_to_string(unsafe { key_fn(i) });
            if key.is_empty() {
                continue;
            }
            let ty = type_fn
                .map(|f| cstr_to_string(unsafe { f(i) }).to_ascii_lowercase())
                .unwrap_or_else(|| "string".into());
            let value = match ty.as_str() {
                "integer" | "int" => int_fn
                    .map(|f| unsafe { f(i) }.to_string())
                    .unwrap_or_else(|| cstr_to_string(unsafe { str_fn(i) })),
                "float" => float_fn
                    .map(|f| unsafe { f(i) }.to_string())
                    .unwrap_or_else(|| cstr_to_string(unsafe { str_fn(i) })),
                "bool" | "boolean" => bool_fn
                    .map(|f| unsafe { f(i) }.to_string())
                    .unwrap_or_else(|| cstr_to_string(unsafe { str_fn(i) })),
                _ => cstr_to_string(unsafe { str_fn(i) }),
            };
            info.insert(key, value);
        }
        info
    }

    fn games(&self) -> Result<Vec<GameEntry>, String> {
        let count_fn = self.get_mod_count_fn()?;
        let info_count_fn = self.get_optional::<GetModInfoCountFn>(b"GetPrimaryModInfoCount\0");
        let archive_fn = self.get_optional::<GetModArchiveFn>(b"GetPrimaryModArchive\0");
        let checksum_name_fn =
            self.get_optional::<GetModChecksumFromNameFn>(b"GetPrimaryModChecksumFromName\0");
        let checksum_fn = self.get_optional::<GetModChecksumFn>(b"GetPrimaryModChecksum\0");
        let count = unsafe { count_fn() };
        let mut games = Vec::with_capacity(count.max(0) as usize);
        for i in 0..count {
            let mut info = BTreeMap::new();
            if let Some(ic) = info_count_fn {
                let n = unsafe { ic(i) };
                info = self.info_values(n);
            }
            let archive = archive_fn
                .map(|f| cstr_to_string(unsafe { f(i) }))
                .unwrap_or_default();
            let name = info
                .get("name")
                .cloned()
                .filter(|s| !s.is_empty())
                .or_else(|| info.get("shortName").cloned().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| archive.clone());
            let short_name = info
                .get("shortName")
                .cloned()
                .or_else(|| info.get("shortname").cloned())
                .unwrap_or_default();
            let version = info
                .get("version")
                .cloned()
                .unwrap_or_default();
            let description = info
                .get("description")
                .cloned()
                .unwrap_or_default();
            let _ = (checksum_name_fn, checksum_fn);
            // Checksum is computed on demand in game_info() to keep initial
            // loading fast (hashing every game archive is expensive).
            let checksum = 0u32;
            if name.is_empty() {
                continue;
            }
            games.push(GameEntry {
                name,
                short_name,
                version,
                checksum,
                archive,
                description,
            });
        }
        games.sort_by_key(|g| g.name.to_lowercase());
        Ok(games)
    }

    fn map_info(&self, wanted: &str) -> Result<MapInfo, String> {
        let key = wanted.trim().to_lowercase();
        if let Some(cached) = self.info_cache.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let info = self.map_info_uncached(wanted)?;
        self.info_cache.borrow_mut().insert(key, info.clone());
        Ok(info)
    }

    fn map_info_uncached(&self, wanted: &str) -> Result<MapInfo, String> {
        let count = unsafe { self.get_map_count_fn()?() };
        let name_fn = self.get::<GetMapNameFn>(b"GetMapName\0")?;
        let checksum_fn = self.get::<GetMapChecksumFn>(b"GetMapChecksum\0")?;
        let mut found = None;
        for i in 0..count {
            let name = cstr_to_string(unsafe { name_fn(i) });
            if name == wanted || name.eq_ignore_ascii_case(wanted) {
                found = Some((i, name));
                break;
            }
        }
        let Some((index, name)) = found else {
            return Err(format!("map not found: {wanted}"));
        };
        let mut info = MapInfo {
            name: name.clone(),
            checksum: unsafe { checksum_fn(index) },
            ..Default::default()
        };
        if let Some(ac) = self.get_optional::<GetMapArchiveCountFn>(b"GetMapArchiveCount\0") {
            if let Ok(cname) = CString::new(name.as_str()) {
                if unsafe { ac(cname.as_ptr()) } > 0 {
                    if let Some(an) = self.get_optional::<GetMapArchiveNameFn>(b"GetMapArchiveName\0") {
                        info.archive = cstr_to_string(unsafe { an(0) });
                    }
                }
            }
        }
        let info_count_fn = self.get_optional::<GetModInfoCountFn>(b"GetMapInfoCount\0");
        if let Some(ic) = info_count_fn {
            let n = unsafe { ic(index) };
            let values = self.info_values(n);
            info.description = values.get("description").cloned().unwrap_or_default();
            info.author = values.get("author").cloned().unwrap_or_default();
            info.width = values.get("width").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.height = values.get("height").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.max_metal = values.get("maxMetal").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            info.tidal_strength = values.get("tidalStrength").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.min_wind = values.get("minWind").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.max_wind = values.get("maxWind").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.gravity = values.get("gravity").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.start_position_count = 0;
            let mut xs: Vec<f32> = Vec::new();
            let mut zs: Vec<f32> = Vec::new();
            if let Some(key_fn) = self.get_optional::<GetInfoKeyFn>(b"GetInfoKey\0") {
                let float_fn = self.get_optional::<GetInfoValueFloatFn>(b"GetInfoValueFloat\0");
                for i in 0..n.max(0) {
                    let key = cstr_to_string(unsafe { key_fn(i) });
                    if key == "xPos" {
                        info.start_position_count += 1;
                        if let Some(ff) = float_fn {
                            xs.push(unsafe { ff(i) });
                        }
                    } else if key == "zPos" {
                        if let Some(ff) = float_fn {
                            zs.push(unsafe { ff(i) });
                        }
                    }
                }
            }
            info.start_positions = xs.into_iter().zip(zs.into_iter()).collect();
        }
        Ok(info)
    }

    fn game_info(&self, wanted: &str) -> Result<GameInfo, String> {
        let count = unsafe { self.get_mod_count_fn()?() };
        let info_count_fn = self.get_optional::<GetModInfoCountFn>(b"GetPrimaryModInfoCount\0");
        let archive_fn = self.get_optional::<GetModArchiveFn>(b"GetPrimaryModArchive\0");
        let checksum_name_fn =
            self.get_optional::<GetModChecksumFromNameFn>(b"GetPrimaryModChecksumFromName\0");
        let checksum_fn = self.get_optional::<GetModChecksumFn>(b"GetPrimaryModChecksum\0");
        for i in 0..count {
            let info = match info_count_fn {
                Some(ic) => self.info_values(unsafe { ic(i) }),
                None => BTreeMap::new(),
            };
            let archive = archive_fn
                .map(|f| cstr_to_string(unsafe { f(i) }))
                .unwrap_or_default();
            let name = info
                .get("name")
                .cloned()
                .filter(|s| !s.is_empty())
                .or_else(|| info.get("shortName").cloned().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| archive.clone());
            let short_name = info
                .get("shortName")
                .or_else(|| info.get("shortname"))
                .cloned()
                .unwrap_or_default();
            if name == wanted
                || name.eq_ignore_ascii_case(wanted)
                || (!short_name.is_empty() && short_name.eq_ignore_ascii_case(wanted))
                || archive.eq_ignore_ascii_case(wanted)
            {
                let mut checksum = 0u32;
                if let Ok(cname) = CString::new(name.as_str()) {
                    if let Some(cf) = checksum_name_fn {
                        checksum = unsafe { cf(cname.as_ptr()) };
                    }
                }
                if checksum == 0 {
                    if let Some(cf) = checksum_fn {
                        checksum = unsafe { cf(i) };
                    }
                }
                return Ok(GameInfo {
                    name,
                    short_name,
                    version: info.get("version").cloned().unwrap_or_default(),
                    checksum,
                    archive,
                    info,
                });
            }
        }
        Err(format!("game not found: {wanted}"))
    }

    fn map_preview(&self, name: &str, mip_level: i32) -> Result<MapPreview, String> {
        let mip_level = mip_level.clamp(0, 8);
        let (map_width, map_height) = self
            .map_info(name)
            .map(|i| (i.width.max(0) as u32, i.height.max(0) as u32))
            .unwrap_or((0, 0));
        let get_minimap = self.get::<GetMinimapFn>(b"GetMinimap\0")?;
        let cname = CString::new(name).map_err(|_| "invalid map name".to_string())?;
        let dim = (1024u32 >> mip_level) as usize;
        unsafe {
            let ptr = get_minimap(cname.as_ptr(), mip_level);
            if ptr.is_null() {
                return Err(format!(
                    "GetMinimap failed for {name} (missing map or unsupported format)"
                ));
            }
            let pixels = std::slice::from_raw_parts(ptr, dim * dim);
            let mut bytes = Vec::with_capacity(dim * dim * 2);
            for px in pixels {
                bytes.extend_from_slice(&px.to_le_bytes());
            }
            Ok(MapPreview {
                name: name.to_string(),
                width: dim as u32,
                height: dim as u32,
                mip_level,
                map_width,
                map_height,
                rgb565_b64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                error: String::new(),
            })
        }
    }

    fn map_layer(&self, name: &str, kind: &str) -> Result<MapLayer, String> {
        let size_fn = self.get::<GetInfoMapSizeFn>(b"GetInfoMapSize\0")?;
        let map_fn = self.get::<GetInfoMapFn>(b"GetInfoMap\0")?;
        let cname = CString::new(name).map_err(|_| "invalid map name".to_string())?;
        let layer_cstr = match kind {
            "height" => CString::new("height").unwrap(),
            "metal" => CString::new("metal").unwrap(),
            other => return Err(format!("unknown map layer: {other}")),
        };
        let mut w: i32 = 0;
        let mut h: i32 = 0;
        let ok = unsafe { size_fn(cname.as_ptr(), layer_cstr.as_ptr(), &mut w, &mut h) };
        if ok <= 0 || w <= 0 || h <= 0 {
            return Err(format!(
                "infomap '{kind}' not available for map {name} (missing map or unsupported format)"
            ));
        }
        let w = w as usize;
        let h = h as usize;
        let count = w * h;
        let mut rgb565: Vec<u16> = Vec::with_capacity(count);
        let mut raw16_b64 = None;
        let mut min_height = 0.0f32;
        let mut max_height = 0.0f32;
        let (mut map_width, mut map_height) = (0u32, 0u32);
        if kind == "height" {
            if let Ok(info) = self.map_info(name) {
                map_width = info.width.max(0) as u32;
                map_height = info.height.max(0) as u32;
            }
            let mut buf = vec![0u8; count * 2];
            let read = unsafe {
                map_fn(cname.as_ptr(), layer_cstr.as_ptr(), buf.as_mut_ptr(), 2)
            };
            if read <= 0 {
                return Err(format!("GetInfoMap height failed for {name}"));
            }
            let bytes: Vec<u8> = buf
                .chunks_exact(2)
                .flat_map(|c| u16::from_le_bytes([c[0], c[1]]).to_le_bytes())
                .collect();
            raw16_b64 = Some(base64::engine::general_purpose::STANDARD.encode(&bytes));
            if let (Some(min_fn), Some(max_fn)) = (
                self.get_optional::<GetMapMinHeightFn>(b"GetMapMinHeight\0"),
                self.get_optional::<GetMapMaxHeightFn>(b"GetMapMaxHeight\0"),
            ) {
                unsafe {
                    min_height = min_fn(cname.as_ptr());
                    max_height = max_fn(cname.as_ptr());
                }
            }
            let mut vals = Vec::with_capacity(count);
            let mut min_v = u16::MAX;
            let mut max_v = 0u16;
            for c in buf.chunks_exact(2) {
                let v = u16::from_le_bytes([c[0], c[1]]);
                min_v = min_v.min(v);
                max_v = max_v.max(v);
                vals.push(v);
            }
            let range = (max_v.saturating_sub(min_v)).max(1) as u32;
            for v in vals {
                let g = (((v.saturating_sub(min_v)) as u32 * 255) / range).min(255) as u16;
                rgb565.push(((g >> 3) << 11) | ((g >> 2) << 5) | (g >> 3));
            }
        } else {
            let mut buf = vec![0u8; count];
            let read =
                unsafe { map_fn(cname.as_ptr(), layer_cstr.as_ptr(), buf.as_mut_ptr(), 1) };
            if read <= 0 {
                return Err(format!("GetInfoMap metal failed for {name}"));
            }
            for v in buf {
                let v = v as u16;
                let r = (v * 4).min(255) >> 3;
                let g = ((v * 3) / 4).min(255) >> 2;
                let b = (v / 4).min(255) >> 3;
                rgb565.push((r << 11) | (g << 5) | b);
            }
        }
        let mut color_bytes = Vec::with_capacity(count * 2);
        for px in rgb565 {
            color_bytes.extend_from_slice(&px.to_le_bytes());
        }
        Ok(MapLayer {
            name: name.to_string(),
            kind: kind.to_string(),
            width: w as u32,
            height: h as u32,
            rgb565_b64: base64::engine::general_purpose::STANDARD.encode(&color_bytes),
            raw16_b64,
            min_height,
            max_height,
            map_width,
            map_height,
        })
    }

    fn sides(&self, game: &str) -> Result<Vec<String>, String> {
        let index_fn = self.get::<GetModIndexFn>(b"GetPrimaryModIndex\0")?;
        let archive_fn = self.get::<GetModArchiveFn>(b"GetPrimaryModArchive\0")?;
        let count_fn = self.get::<GetSideCountFn>(b"GetSideCount\0")?;
        let name_fn = self.get::<GetSideNameFn>(b"GetSideName\0")?;
        let add_all_fn = self.get::<AddAllArchivesFn>(b"AddAllArchives\0")?;
        let remove_all_fn = self.get::<RemoveAllArchivesFn>(b"RemoveAllArchives\0")?;
        let cname = CString::new(game).map_err(|_| "invalid game name".to_string())?;
        let index = unsafe { index_fn(cname.as_ptr()) };
        if index < 0 {
            return Err(format!("game not found: {game}"));
        }
        let archive = cstr_to_string(unsafe { archive_fn(index) });
        if archive.is_empty() {
            return Err(format!("game has no primary archive: {game}"));
        }
        let carchive = CString::new(archive).map_err(|_| "invalid archive name".to_string())?;
        unsafe {
            remove_all_fn();
            add_all_fn(carchive.as_ptr());
            let mut sides = Vec::new();
            let count = count_fn();
            for i in 0..count.max(0) {
                let s = cstr_to_string(name_fn(i));
                if !s.is_empty() {
                    sides.push(s);
                }
            }
            remove_all_fn();
            Ok(sides)
        }
    }

    fn skirmish_ais(&self, game: &str) -> Result<Vec<SkirmishAIInfo>, String> {
        let count_fn = self.get::<GetSkirmishAICountFn>(b"GetSkirmishAICount\0")?;
        let info_count_fn =
            self.get::<GetSkirmishAIInfoCountFn>(b"GetSkirmishAIInfoCount\0")?;
        let add_all_fn = self.get_optional::<AddAllArchivesFn>(b"AddAllArchives\0");
        let remove_all_fn = self.get_optional::<RemoveAllArchivesFn>(b"RemoveAllArchives\0");
        let mut mapped = false;
        // Lua AIs live inside the game archive; map it before querying. Engine
        // AIs in AI/Skirmish are found without mapping anything.
        if !game.trim().is_empty() {
            if let (Some(add), Some(remove)) = (add_all_fn, remove_all_fn) {
                if let Ok(index_fn) = self.get::<GetModIndexFn>(b"GetPrimaryModIndex\0") {
                    if let Ok(archive_fn) = self.get::<GetModArchiveFn>(b"GetPrimaryModArchive\0") {
                        if let Ok(cgame) = CString::new(game) {
                            let index = unsafe { index_fn(cgame.as_ptr()) };
                            if index >= 0 {
                                let archive = cstr_to_string(unsafe { archive_fn(index) });
                                if let Ok(carchive) = CString::new(archive) {
                                    if !carchive.as_bytes().is_empty() {
                                        unsafe {
                                            remove();
                                            add(carchive.as_ptr());
                                        }
                                        mapped = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let result = (|| -> Result<Vec<SkirmishAIInfo>, String> {
            let count = unsafe { count_fn() };
            let mut out = Vec::new();
            for i in 0..count.max(0) {
                let n = unsafe { info_count_fn(i) };
                if n <= 0 {
                    continue;
                }
                let info = self.info_values(n);
                let short_name = info
                    .get("shortName")
                    .or_else(|| info.get("shortname"))
                    .cloned()
                    .unwrap_or_default();
                if short_name.trim().is_empty() {
                    continue;
                }
                let version = info.get("version").cloned().unwrap_or_default();
                let name = info
                    .get("name")
                    .cloned()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| short_name.clone());
                let load_supported = info
                    .get("loadSupported")
                    .map(|v| {
                        !matches!(
                            v.trim().to_ascii_lowercase().as_str(),
                            "false" | "0" | "no"
                        )
                    })
                    .unwrap_or(true);
                out.push(SkirmishAIInfo {
                    name,
                    short_name,
                    version,
                    description: info.get("description").cloned().unwrap_or_default(),
                    url: info.get("url").cloned().unwrap_or_default(),
                    load_supported,
                    interface_short_name: info
                        .get("interfaceShortName")
                        .cloned()
                        .unwrap_or_default(),
                    interface_version: info
                        .get("interfaceVersion")
                        .cloned()
                        .unwrap_or_default(),
                });
            }
            out.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.version.cmp(&b.version))
            });
            let mut seen = std::collections::HashSet::new();
            out.retain(|ai| seen.insert(ai.key().to_lowercase()));
            Ok(out)
        })();
        if mapped {
            if let Some(remove) = remove_all_fn {
                unsafe { remove() };
            }
        }
        result
    }

    /// Read UnitSync's own log and collect archive scan / cache failures from
    /// the current session (after the last "LogOutput initialized" marker).
    /// `GetNextError` only exposes the last API error, so broken or duplicate
    /// archives reported through LOG_L never reach the lobby otherwise.
    fn scan_log_warnings(&self, writable_data_dir: &str) -> Vec<String> {
        let mut candidates = Vec::new();
        if !writable_data_dir.trim().is_empty() {
            candidates.push(
                std::path::Path::new(writable_data_dir).join("unitsync.log"),
            );
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("unitsync.log"));
        }
        let text = candidates
            .into_iter()
            .find_map(|p| std::fs::read_to_string(p).ok());
        let Some(text) = text else {
            return Vec::new();
        };
        let fresh = match text.rfind("LogOutput initialized") {
            Some(pos) => &text[pos..],
            None => text.as_str(),
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for line in fresh.lines() {
            let msg = strip_log_timestamp(line);
            let lower = msg.to_ascii_lowercase();
            let is_failure = lower.contains("[as::scanarchive] unable to open archive")
                || lower.contains("[as::scanarchive] failed to scan")
                || lower.contains("[as::readcachedata] failed to parse archivecache")
                || lower.contains("[as::writecachedata] failed to write to")
                || lower.contains("failed rotating the log file")
                || (lower.contains("[as::checkcacheddata] found a ")
                    && lower.contains("already in"));
            if is_failure && seen.insert(msg.to_string()) && out.len() < 32 {
                out.push(msg.chars().take(300).collect());
            }
        }
        out
    }

    fn side_pictures(&self, game: &str) -> Result<Vec<SidePicture>, String> {
        let index_fn = self.get::<GetModIndexFn>(b"GetPrimaryModIndex\0")?;
        let archive_fn = self.get::<GetModArchiveFn>(b"GetPrimaryModArchive\0")?;
        let add_all_fn = self.get::<AddAllArchivesFn>(b"AddAllArchives\0")?;
        let remove_all_fn = self.get::<RemoveAllArchivesFn>(b"RemoveAllArchives\0")?;
        let count_fn = self.get::<GetSideCountFn>(b"GetSideCount\0")?;
        let name_fn = self.get::<GetSideNameFn>(b"GetSideName\0")?;
        let open_fn = self.get::<OpenFileVfsFn>(b"OpenFileVFS\0")?;
        let close_fn = self.get::<CloseFileVfsFn>(b"CloseFileVFS\0")?;
        let read_fn = self.get::<ReadFileVfsFn>(b"ReadFileVFS\0")?;
        let size_fn = self.get::<FileSizeVfsFn>(b"FileSizeVFS\0")?;
        let cname = CString::new(game).map_err(|_| "invalid game name".to_string())?;
        let index = unsafe { index_fn(cname.as_ptr()) };
        if index < 0 {
            return Err(format!("game not found: {game}"));
        }
        let archive = cstr_to_string(unsafe { archive_fn(index) });
        if archive.is_empty() {
            return Err(format!("game has no primary archive: {game}"));
        }
        let carchive = CString::new(archive).map_err(|_| "invalid archive name".to_string())?;
        let mut out = Vec::new();
        unsafe {
            remove_all_fn();
            add_all_fn(carchive.as_ptr());
            let count = count_fn();
            for i in 0..count.max(0) {
                let side = cstr_to_string(name_fn(i));
                if side.is_empty() {
                    continue;
                }
                let base = format!("sidepics/{}", side.to_lowercase());
                let mut found: Option<(String, Vec<u8>)> = None;
                for (ext, fmt) in [("png", "png"), ("bmp", "bmp")] {
                    let path = format!("{base}.{ext}");
                    let Ok(cpath) = CString::new(path) else {
                        continue;
                    };
                    let handle = open_fn(cpath.as_ptr());
                    if handle <= 0 {
                        continue;
                    }
                    let size = size_fn(handle);
                    if size > 0 && size <= 4 * 1024 * 1024 {
                        let mut buf = vec![0u8; size as usize];
                        let read = read_fn(handle, buf.as_mut_ptr(), size);
                        close_fn(handle);
                        if read > 0 {
                            buf.truncate(read as usize);
                            found = Some((fmt.to_string(), buf));
                            break;
                        }
                    } else {
                        close_fn(handle);
                    }
                }
                if let Some((format, data)) = found {
                    out.push(SidePicture {
                        side,
                        format,
                        data_b64: base64::engine::general_purpose::STANDARD.encode(&data),
                    });
                }
            }
            remove_all_fn();
        }
        Ok(out)
    }

    fn data_dirs(&self) -> (String, Vec<String>) {
        let writable = self
            .get_optional::<GetDataDirFn>(b"GetWritableDataDirectory\0")
            .map(|f| cstr_to_string(unsafe { f() }))
            .unwrap_or_default();
        let mut dirs = Vec::new();
        if let (Some(cf), Some(gf)) = (
            self.get_optional::<GetDataDirCountFn>(b"GetDataDirectoryCount\0"),
            self.get_optional::<GetDataDirByIndexFn>(b"GetDataDirectory\0"),
        ) {
            let n = unsafe { cf() };
            for i in 0..n.max(0) {
                let d = cstr_to_string(unsafe { gf(i) });
                if !d.is_empty() {
                    dirs.push(d);
                }
            }
        }
        (writable, dirs)
    }

    /// Resolve a game to its primary archive path (name, then archive fallback).
    fn resolve_archive(&self, game: &str, archive: &str) -> Result<String, String> {
        let index_fn = self.get::<GetModIndexFn>(b"GetPrimaryModIndex\0")?;
        let archive_fn = self.get::<GetModArchiveFn>(b"GetPrimaryModArchive\0")?;
        let cgame = CString::new(game).map_err(|_| "invalid game name".to_string())?;
        let mut index = unsafe { index_fn(cgame.as_ptr()) };
        if index < 0 && !archive.is_empty() {
            let carchive = CString::new(archive).map_err(|_| "invalid archive".to_string())?;
            index = unsafe { index_fn(carchive.as_ptr()) };
        }
        if index < 0 {
            return Err(format!("game not found: {game}"));
        }
        let path = cstr_to_string(unsafe { archive_fn(index) });
        if path.is_empty() {
            return Err(format!("game has no primary archive: {game}"));
        }
        Ok(path)
    }

    /// Absolute path of an archive path returned by unitsync, trying the
    /// usual spring-root layouts (games/, root, packages/).
    fn resolve_archive_path(&self, path: &str) -> std::path::PathBuf {
        let full = std::path::PathBuf::from(path);
        if full.is_absolute() {
            return full;
        }
        if let (Some(nf), Some(df)) = (
            self.get_optional::<GetDataDirCountFn>(b"GetDataDirectoryCount\0"),
            self.get_optional::<GetDataDirByIndexFn>(b"GetDataDirectory\0"),
        ) {
            let n = unsafe { nf() };
            let base = std::path::Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            for i in 0..n.max(0) {
                let dir = cstr_to_string(unsafe { df(i) });
                for cand in [
                    std::path::Path::new(&dir).join("games").join(path),
                    std::path::Path::new(&dir).join(path),
                    std::path::Path::new(&dir).join("packages").join(&base),
                ] {
                    if cand.is_file() || cand.is_dir() {
                        return cand;
                    }
                }
            }
        }
        full
    }

    /// Open a game's primary archive as zip or Rapid/SDP package.
    fn open_game_archive(
        &self,
        game: &str,
        archive: &str,
    ) -> Result<GameArchive, String> {
        let path = self.resolve_archive(game, archive)?;
        let full = self.resolve_archive_path(&path);
        let ext = full
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if full.is_dir() {
            return Ok(GameArchive::Dir { root: full });
        }
        if ext == "sdp" || ext == "sdpz" {
            let entries = lobby_downloader::parse_sdp_file(&full, None)?;
            let mut lower = std::collections::HashMap::new();
            let mut out = Vec::with_capacity(entries.len());
            for (i, e) in entries.iter().enumerate() {
                lower.insert(e.filename.to_lowercase(), i);
                out.push((e.filename.clone(), e.md5_hex()));
            }
            let root = full
                .parent()
                .and_then(|p| p.parent())
                .or_else(|| full.parent())
                .unwrap_or(full.as_path())
                .to_path_buf();
            return Ok(GameArchive::Sdp {
                entries: out,
                lower,
                root,
            });
        }
        let file = std::fs::File::open(&full)
            .map_err(|e| format!("open archive {}: {e}", full.display()))?;
        zip::ZipArchive::new(file)
            .map(GameArchive::Zip)
            .map_err(|e| format!("archive {}: {e}", full.display()))
    }

    /// (bytes, extension) of a unit's 3DO/S3O/DAE model, preferring the
    /// `objectname` path from the unit definition (games such as TAP keep
    /// models in per-faction folders like `objects3d/Units/Bow/armaak.s3o`).
    fn unit_model_bytes(
        &self,
        game: &str,
        unit: &str,
        objectname: &str,
    ) -> Result<(Vec<u8>, String), String> {
        fn ext_of(path: &str) -> String {
            std::path::Path::new(path)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        }
        let mut z = self.open_game_archive(game, "")?;
        let lower = unit.to_lowercase();
        let obj = objectname
            .trim()
            .replace('\\', "/")
            .trim_start_matches('/')
            .trim_start_matches("objects3d/")
            .to_lowercase();
        let mut bases: Vec<String> = Vec::new();
        if !obj.is_empty() {
            bases.push(obj);
        }
        if !bases.iter().any(|b| b == &lower) {
            bases.push(lower.clone());
        }
        let ext_pref = ["s3o", "3do", "dae"];
        for base in &bases {
            let has_model_ext = ["s3o", "3do", "dae"]
                .iter()
                .any(|e| base.ends_with(&format!(".{e}")));
            if has_model_ext {
                let path = format!("objects3d/{base}");
                if let Ok(buf) = z.read(&path) {
                    return Ok((buf, ext_of(&path)));
                }
            } else {
                for ext in ext_pref {
                    let path = format!("objects3d/{base}.{ext}");
                    if let Ok(buf) = z.read(&path) {
                        return Ok((buf, ext.to_string()));
                    }
                }
            }
        }
        // Fallback: exact basename match under objects3d/ (case-insensitive),
        // preferring S3O over legacy 3DO when a unit ships both.
        let mut names = z.names();
        names.retain(|n| {
            let l = n.replace('\\', "/").to_lowercase();
            if !l.starts_with("objects3d/") {
                return false;
            }
            let file = l.rsplit('/').next().unwrap_or(&l);
            let Some((stem, ext)) = file.rsplit_once('.') else {
                return false;
            };
            if !matches!(ext, "s3o" | "3do" | "dae") {
                return false;
            }
            bases
                .iter()
                .any(|b| stem == b || stem == b.rsplit('/').next().unwrap_or(b))
        });
        names.sort_by_key(|n| {
            let l = n.replace('\\', "/").to_lowercase();
            let rank = if l.ends_with(".s3o") {
                0
            } else if l.ends_with(".dae") {
                1
            } else {
                2
            };
            (rank, n.len())
        });
        if let Some(n) = names.first() {
            let buf = z.read(n)?;
            return Ok((buf, ext_of(n)));
        }
        // Legacy fuzzy fallback for models whose filename includes the unit
        // name as a prefix/suffix (e.g. `armcom1.s3o`).
        let mut fuzzy: Vec<String> = z
            .names()
            .into_iter()
            .filter(|n| {
                let l = n.replace('\\', "/").to_lowercase();
                l.starts_with("objects3d/")
                    && l.contains(&lower)
                    && (l.ends_with(".s3o") || l.ends_with(".3do") || l.ends_with(".dae"))
            })
            .collect();
        fuzzy.sort_by_key(|n| {
            let l = n.to_lowercase();
            let rank = if l.ends_with(".s3o") {
                0
            } else if l.ends_with(".dae") {
                1
            } else {
                2
            };
            (rank, n.len())
        });
        if let Some(n) = fuzzy.first() {
            let buf = z.read(n)?;
            return Ok((buf, ext_of(n)));
        }
        Err(format!("no model for unit {unit}"))
    }

    /// Read archive files (case-insensitive path match) in one archive pass.
    fn game_files_bytes(&self, game: &str, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        match self.open_game_archive(game, "") {
            Ok(mut z) => z.read_many(paths),
            Err(_) => vec![None; paths.len()],
        }
    }

    fn unit_browser(
        &self,
        game: &str,
        archive: &str,
        cache_dir: &str,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<Vec<UnitInfo>, String> {
        // Resolve the mod: display name first, then the archive file name
        // (unitsync's GetPrimaryModIndex matches its versioned name).
        let index_fn = self.get::<GetModIndexFn>(b"GetPrimaryModIndex\0")?;
        let archive_fn = self.get::<GetModArchiveFn>(b"GetPrimaryModArchive\0")?;
        let cgame = CString::new(game).map_err(|_| "invalid game name".to_string())?;
        let mut index = unsafe { index_fn(cgame.as_ptr()) };
        let mut resolved = game.to_string();
        if index < 0 && !archive.is_empty() {
            let carchive = CString::new(archive).map_err(|_| "invalid archive".to_string())?;
            index = unsafe { index_fn(carchive.as_ptr()) };
            if index >= 0 {
                resolved = archive.to_string();
            }
        }
        if index < 0 {
            return Err(format!("game not found: {game}"));
        }
        let archive_path = cstr_to_string(unsafe { archive_fn(index) });
        if archive_path.is_empty() {
            return Err(format!("game has no primary archive: {game}"));
        }
        // Cache key from the mod index checksum (stable across name/archive
        // spellings), falling back to the checksum-by-name lookup.
        let checksum = self
            .get_optional::<GetModChecksumFn>(b"GetModChecksum\0")
            .map(|f| unsafe { f(index) })
            .or_else(|| {
                self.get_optional::<GetModChecksumFromNameFn>(b"GetPrimaryModChecksumFromName\0")
                    .map(|f| {
                        let c = CString::new(resolved.as_str()).unwrap_or_default();
                        unsafe { f(c.as_ptr()) }
                    })
            })
            .unwrap_or(0);
        // Bump the cache filename whenever cached unit fields change (icons
        // now resolve nested unitpics directories and model lookup prefers
        // per-unit objectname paths).
        const UNIT_CACHE_VERSION: u32 = 2;
        let cache_path = if cache_dir.trim().is_empty() {
            None
        } else {
            Some(
                std::path::Path::new(cache_dir.trim())
                    .join(format!("units-v{UNIT_CACHE_VERSION}-{checksum}.json")),
            )
        };
        if let Some(cp) = cache_path.as_ref() {
            if let Ok(text) = std::fs::read_to_string(cp) {
                if let Ok(units) = serde_json::from_str::<Vec<UnitInfo>>(&text) {
                    if !units.is_empty() {
                        progress(1, 1);
                        return Ok(units);
                    }
                }
            }
        }

        // Enumerate unit definitions directly from the game archive (zip or
        // Rapid/SDP package): old TA-style mods ship `units/<name>.fbi`, newer
        // Spring games `units/<name>.lua` (possibly in subdirectories).
        let mut archive = self.open_game_archive(game, archive)?;
        let archive_names = archive.names();
        let icon_index = build_icon_index(&archive_names);
        let mut entries: Vec<(String, String, String)> = Vec::new();
        for n in archive_names.iter() {
            let norm = n.replace('\\', "/");
            let lower = norm.to_lowercase();
            if !lower.starts_with("units/") {
                continue;
            }
            let (kind, stripped) = if lower.ends_with(".lua") {
                ("lua", &norm[..norm.len() - 4])
            } else if lower.ends_with(".fbi") {
                ("fbi", &norm[..norm.len() - 4])
            } else {
                continue;
            };
            let Some(base) = stripped.rsplit('/').next() else {
                continue;
            };
            if base.is_empty() {
                continue;
            }
            entries.push((n.clone(), base.to_string(), kind.to_string()));
        }
        entries.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut seen_ids = std::collections::HashSet::new();
        let mut raws: Vec<(unitdefs::UnitRaw, Option<String>)> =
            Vec::with_capacity(entries.len());
        for (idx, (path, unit, kind)) in entries.iter().enumerate() {
            progress(idx + 1, entries.len());
            if !seen_ids.insert(unit.to_lowercase()) {
                continue;
            }
            let Ok(text) = archive.read_text(path) else {
                continue;
            };
            let parsed = if kind == "fbi" {
                unitdefs::parse_fbi_unit(unit, &text)
            } else {
                unitdefs::parse_unit_lua(&text).and_then(|lua| unitdefs::extract_unit(unit, &lua))
            };
            let Some(raw) = parsed else {
                continue;
            };
            let icon = unit_icon_b64(&mut archive, &icon_index, unit, &raw.build_pic);
            raws.push((raw, icon));
        }
        // Resolve legacy weapon TDF references (weapon1=... in FBI defs) so
        // DPS is available for TA-style mods like Metal Factions.
        let weapon_tdfs: Vec<String> = archive
            .names()
            .into_iter()
            .filter(|n| {
                let l = n.to_lowercase();
                l.ends_with(".tdf")
                    && (l.starts_with("weapons/")
                        || l.starts_with("weapon/")
                        || l.starts_with("gamedata/weapons/"))
            })
            .collect();
        if !weapon_tdfs.is_empty() {
            let mut weapon_defs: std::collections::HashMap<String, (f64, f64)> =
                std::collections::HashMap::new();
            for path in &weapon_tdfs {
                if let Ok(text) = archive.read_text(path) {
                    for (name, damage, reload) in unitdefs::parse_tdf_weapons(&text) {
                        weapon_defs.insert(name, (damage, reload));
                    }
                }
            }
            for (raw, _) in &mut raws {
                for w in &mut raw.weapons {
                    if w.damage <= 0.0 && w.reloadtime <= 0.0 {
                        if let Some((damage, reload)) =
                            weapon_defs.get(&w.name.to_lowercase())
                        {
                            w.damage = *damage;
                            w.reloadtime = *reload;
                        }
                    }
                }
            }
        }
        // Inverse build options: unit -> who can build it.
        let mut builders: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (raw, _) in &raws {
            for opt in &raw.build_options {
                builders
                    .entry(opt.clone())
                    .or_default()
                    .push(raw.name.clone());
            }
            // Legacy FBIs and Metal Factions declare the reverse edge in
            // CustomParams.builtBy instead of buildoptions on each builder.
            for builder in &raw.built_by {
                builders
                    .entry(raw.name.clone())
                    .or_default()
                    .push(builder.clone());
            }
        }
        // TA-style mods (Tech Annihilation) define morphs in
        // `luarules/configs/morph_defs*.lua` instead of the unit definitions.
        let morph_files: Vec<String> = archive
            .names()
            .into_iter()
            .filter(|n| {
                let lower = n.to_lowercase();
                lower.starts_with("luarules/configs/")
                    && lower.contains("morph")
                    && lower.ends_with(".lua")
            })
            .collect();
        for mf in &morph_files {
            let Ok(text) = archive.read_text(mf) else {
                continue;
            };
            for (unit, targets) in unitdefs::parse_morph_defs(&text).unwrap_or_default() {
                for (raw, _) in raws.iter_mut() {
                    if raw.name == unit {
                        for t in &targets {
                            if !raw.morphs.contains(t) {
                                raw.morphs.push(t.clone());
                            }
                        }
                    }
                }
            }
        }
        let units: Vec<UnitInfo> = raws
            .into_iter()
            .map(|(raw, icon)| {
                let dps = unitdefs::unit_dps(&raw);
                let mut bs = builders.get(&raw.name).cloned().unwrap_or_default();
                bs.sort();
                bs.dedup();
                UnitInfo {
                    name: raw.name,
                    human: raw.human,
                    health: raw.health,
                    dps,
                    build_energy: raw.build_energy,
                    build_metal: raw.build_metal,
                    build_time: raw.build_time,
                    builder: raw.builder,
                    category: raw.category,
                    objectname: raw.objectname,
                    footprintx: raw.footprintx,
                    footprintz: raw.footprintz,
                    build_options: raw.build_options,
                    morphs: raw.morphs.clone(),
                    builders: bs,
                    weapons: raw
                        .weapons
                        .into_iter()
                        .map(|w| crate::UnitWeaponInfo {
                            name: w.name,
                            damage: w.damage,
                            reloadtime: w.reloadtime,
                        })
                        .collect(),
                    icon_b64: icon,
                }
            })
            .collect();
        if let Some(cp) = cache_path.as_ref() {
            if let Some(parent) = cp.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(text) = serde_json::to_string(&units) {
                let _ = std::fs::write(cp, text);
            }
        }
        Ok(units)
    }

    fn load_data(&self) -> Result<LoadedData, String> {
        let version = self.version();
        let (writable_data_dir, data_dirs) = self.data_dirs();
        let maps = self.maps()?;
        let games = self.games()?;
        let mut scan_warnings = self.scan_log_warnings(&writable_data_dir);
        for err in self.next_errors() {
            let msg = format!("UnitSync error: {err}");
            if !scan_warnings.iter().any(|w| w == &msg) {
                scan_warnings.push(msg);
            }
        }
        Ok(LoadedData {
            path: self.path.clone(),
            version,
            writable_data_dir,
            data_dirs,
            maps,
            games,
            scan_warnings,
        })
    }
}

impl Drop for UnitSyncLib {
    fn drop(&mut self) {
        if self.initialized {
            if let Ok(uninit) = self.uninit_fn() {
                unsafe { uninit() };
            }
            self.initialized = false;
        }
    }
}

struct Worker {
    lib: Option<UnitSyncLib>,
    #[cfg(unix)]
    _preloaded: Vec<libloading::os::unix::Library>,
}

/// Some Spring engines leave `liblzma` symbols undefined in libunitsync.so
/// (the engine executable normally provides them). Preload liblzma with
/// RTLD_GLOBAL before dlopen so libunitsync resolves those symbols reliably.
#[cfg(unix)]
fn preload_dependencies() -> Vec<libloading::os::unix::Library> {
    let mut libs = Vec::new();
    use libloading::os::unix::{Library as UnixLibrary, RTLD_GLOBAL, RTLD_LAZY};
    for name in ["liblzma.so.5", "liblzma.so"] {
        if let Ok(lib) = unsafe { UnixLibrary::open(Some(name), RTLD_GLOBAL | RTLD_LAZY) } {
            libs.push(lib);
            break;
        }
    }
    libs
}

#[cfg(not(unix))]
fn preload_dependencies() -> Vec<()> {
    Vec::new()
}

impl Worker {
    fn handle(&mut self, op: WorkerOp, out: &mut dyn Write) -> Result<Value, String> {
        match op {
            WorkerOp::Load { path } => {
                // Drop old lib (UnInit is called in Drop) before loading the new one.
                self.lib = None;
                let lib = UnitSyncLib::open(&path)?;
                let data = lib.load_data()?;
                self.lib = Some(lib);
                if let Some(l) = self.lib.as_ref() {
                    l.info_cache.borrow_mut().clear();
                }
                Ok(serde_json::to_value(data).map_err(|e| e.to_string())?)
            }
            WorkerOp::Unload => {
                self.lib = None;
                Ok(Value::Null)
            }
            WorkerOp::Ping => Ok(json!({"pong": true})),
            WorkerOp::ListMaps => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                let mut maps = lib.maps()?;
                // Some archives list the same map twice; drop duplicates.
                let mut seen = std::collections::HashSet::new();
                maps.retain(|m| seen.insert(m.name.to_lowercase()));
                Ok(serde_json::to_value(maps).map_err(|e| e.to_string())?)
            }
            WorkerOp::ListGames => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.games()?).map_err(|e| e.to_string())?)
            }
            WorkerOp::MapInfo { name } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.map_info(&name)?).map_err(|e| e.to_string())?)
            }
            WorkerOp::MapPreview { name, mip_level } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                // Report failures as an empty preview with an error message
                // so the GUI can mark the map instead of waiting forever.
                let preview =
                    match lib.map_preview(&name, mip_level.unwrap_or(2)) {
                        Ok(preview) => preview,
                        Err(e) => MapPreview {
                            name: name.clone(),
                            width: 0,
                            height: 0,
                            mip_level: 0,
                            map_width: 0,
                            map_height: 0,
                            rgb565_b64: String::new(),
                            error: e,
                        },
                    };
                Ok(serde_json::to_value(preview).map_err(|e| e.to_string())?)
            }
            WorkerOp::MapLayer { name, kind } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.map_layer(&name, &kind)?)
                    .map_err(|e| e.to_string())?)
            }
            WorkerOp::GameInfo { name } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.game_info(&name)?).map_err(|e| e.to_string())?)
            }
            WorkerOp::UnitModel {
                game,
                unit,
                objectname,
            } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                let bytes =
                    lib.unit_model_bytes(&game, unit.as_str(), objectname.as_str())?;
                Ok(json!({
                    "ext": bytes.1,
                    "bytes": base64::engine::general_purpose::STANDARD.encode(&bytes.0),
                }))
            }
            WorkerOp::GameFiles { game, paths } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                let files = lib.game_files_bytes(&game, &paths);
                let out: Vec<Option<String>> = files
                    .into_iter()
                    .map(|b| {
                        b.map(|b| base64::engine::general_purpose::STANDARD.encode(b))
                    })
                    .collect();
                Ok(serde_json::to_value(out).map_err(|e| e.to_string())?)
            }
            WorkerOp::UnitBrowser { game, archive, cache_dir } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                let g = game.clone();
                let units = lib.unit_browser(&game, &archive, &cache_dir, |done, total| {
                    let _ = writeln!(
                        out,
                        "{}",
                        json!({"progress": true, "game": g, "done": done, "total": total})
                    );
                    let _ = out.flush();
                })?;
                Ok(serde_json::to_value(units).map_err(|e| e.to_string())?)
            }
            WorkerOp::ListSides { game } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.sides(&game)?).map_err(|e| e.to_string())?)
            }
            WorkerOp::ListSidePictures { game } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.side_pictures(&game)?).map_err(|e| e.to_string())?)
            }
            WorkerOp::ListSkirmishAIs { game } => {
                let lib = self.lib.as_ref().ok_or("unitsync not loaded")?;
                Ok(serde_json::to_value(lib.skirmish_ais(&game)?).map_err(|e| e.to_string())?)
            }
            WorkerOp::RefreshMap { name } => {
                if let Some(l) = self.lib.as_ref() {
                    l.info_cache.borrow_mut().remove(&name.to_lowercase());
                }
                let path = self
                    .lib
                    .as_ref()
                    .ok_or("unitsync not loaded")?
                    .path
                    .clone();
                // UnitSync caches its archive scan at Init; reopen the library
                // so a newly downloaded map/game is discovered, then report
                // only the requested entry to the GUI.
                let first = self
                    .lib
                    .as_ref()
                    .ok_or("unitsync not loaded")?
                    .map_info(&name);
                let info = if first.is_ok() {
                    first?
                } else {
                    self.lib = None;
                    let lib = UnitSyncLib::open(&path)?;
                    let retry = lib.map_info(&name);
                    self.lib = Some(lib);
                    retry?
                };
                let entry = MapEntry {
                    name: info.name,
                    checksum: info.checksum,
                    archive: info.archive,
                };
                Ok(serde_json::to_value(entry).map_err(|e| e.to_string())?)
            }
            WorkerOp::RefreshGame { name } => {
                let path = self
                    .lib
                    .as_ref()
                    .ok_or("unitsync not loaded")?
                    .path
                    .clone();
                let first = self
                    .lib
                    .as_ref()
                    .ok_or("unitsync not loaded")?
                    .game_info(&name);
                let info = if first.is_ok() {
                    first?
                } else {
                    self.lib = None;
                    let lib = UnitSyncLib::open(&path)?;
                    let retry = lib.game_info(&name);
                    self.lib = Some(lib);
                    retry?
                };
                let entry = GameEntry {
                    name: info.name,
                    short_name: info.short_name,
                    version: info.version,
                    checksum: info.checksum,
                    archive: info.archive,
                    description: info.info.get("description").cloned().unwrap_or_default(),
                };
                Ok(serde_json::to_value(entry).map_err(|e| e.to_string())?)
            }
        }
    }
}

/// Run the worker loop on stdin/stdout. Called from `main` when the process
/// was started with `--unitsync-worker`.
pub fn run_worker() -> ! {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    #[cfg(unix)]
    let preloaded = preload_dependencies();
    let mut worker = Worker {
        lib: None,
        #[cfg(unix)]
        _preloaded: preloaded,
    };

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<WorkerRequest>(&line) {
            Ok(req) => {
                let id = req.id;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker.handle(req.op, &mut out)
                }));
                match result {
                    Ok(Ok(value)) => WorkerResponse {
                        id,
                        ok: true,
                        result: value,
                        error: None,
                    },
                    Ok(Err(e)) => WorkerResponse {
                        id,
                        ok: false,
                        result: Value::Null,
                        error: Some(e),
                    },
                    Err(_) => WorkerResponse {
                        id,
                        ok: false,
                        result: Value::Null,
                        error: Some("panic in unitsync worker".into()),
                    },
                }
            }
            Err(e) => WorkerResponse {
                id: 0,
                ok: false,
                result: Value::Null,
                error: Some(format!("invalid request json: {e}")),
            },
        };
        if let Ok(s) = serde_json::to_string(&response) {
            let _ = writeln!(out, "{s}");
            let _ = out.flush();
        }
    }
    // Make sure unitsync is uninitialized cleanly.
    drop(worker);
    std::process::exit(0);
}


