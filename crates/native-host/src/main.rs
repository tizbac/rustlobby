// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Native messaging host for the RustLobby browser extension (Chromium and
//! Firefox). It bridges the WASM UI to a real TCP/STLS lobby connection,
//! UnitSync (via the isolated worker), downloads, engine discovery and game
//! launching. It can also act as the UnitSync worker (`--unitsync-worker`).

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use lobby_core::{spawn_detached, write_script, LaunchSpec, LobbyClient};
use lobby_downloader::{
    bar_engine_result, download_rapid_package, download_springfiles_result,
    engine_asset_matches_platform, extract_archive, filter_engine_results, search_bar_engines,
    search_rapid, search_springfiles, springfiles_dest, RapidPackage, SpringFilesResult,
};
use lobby_protocol::{ClientCommand, LobbyProtocol, SpringProtocol};
use lobby_unitsync::{discover_engines, UnitsyncClient, WorkerOp};
use serde_json::{json, Value};

fn read_message<R: Read>(r: &mut R) -> io::Result<Option<Value>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > 64 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let val = serde_json::from_slice::<Value>(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

fn write_message<W: Write>(w: &mut W, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(&bytes)?;
    w.flush()
}

fn resource_norm(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    let lower = lower
        .strip_suffix(".sd7")
        .or_else(|| lower.strip_suffix(".sdz"))
        .unwrap_or(&lower);
    lower.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn pick_best_map<'a>(name: &str, results: &'a [SpringFilesResult]) -> Option<&'a SpringFilesResult> {
    let target = resource_norm(name);
    results
        .iter()
        .find(|r| {
            resource_norm(&r.springname) == target
                || resource_norm(&r.filename) == target
                || resource_norm(&r.name) == target
        })
        .or_else(|| results.first())
}

fn pick_best_rapid(name: &str, packages: &[RapidPackage]) -> Option<RapidPackage> {
    let target = resource_norm(name);
    packages
        .iter()
        .find(|p| resource_norm(&p.name) == target || resource_norm(&p.short_name) == target)
        .or_else(|| {
            packages.iter().find(|p| {
                let n = resource_norm(&p.name);
                !n.is_empty() && (n.starts_with(&target) || target.starts_with(&n))
            })
        })
        .cloned()
}

fn pick_engine(version: &str, results: &[SpringFilesResult]) -> Option<SpringFilesResult> {
    let results: Vec<&SpringFilesResult> = results
        .iter()
        .filter(|r| engine_asset_matches_platform(&r.filename))
        .collect();
    let q = version.trim().to_lowercase();
    let token = q.split_whitespace().next().unwrap_or("");
    results
        .iter()
        .copied()
        .find(|r| r.filename.to_lowercase().contains(&q))
        .or_else(|| {
            results.iter().copied().find(|r| {
                let f = r.filename.to_lowercase();
                f.contains("linux") && !f.contains("dbgsym") && !f.contains("tracy")
            })
        })
        .or_else(|| {
            results.iter().copied().find(|r| {
                r.version.to_lowercase().contains(token)
                    || r.filename.to_lowercase().contains(token)
            })
        })
        .or_else(|| results.first().copied())
        .cloned()
}

fn spawn_download<F>(out_tx: Sender<Value>, id: u64, f: F)
where
    F: FnOnce(Sender<Value>, u64, &dyn Fn(Value)) -> Result<Value, String> + Send + 'static,
{
    std::thread::spawn(move || {
        let progress_tx = out_tx.clone();
        let emit_progress = move |val: Value| {
            let _ = progress_tx.send(val);
        };
        match f(out_tx.clone(), id, &emit_progress) {
            Ok(extra) => {
                let mut msg = json!({"kind": "download_finished", "id": id});
                if let (Some(obj), Some(extra_obj)) = (msg.as_object_mut(), extra.as_object()) {
                    for (k, v) in extra_obj {
                        obj.insert(k.clone(), v.clone());
                    }
                }
                let _ = out_tx.send(msg);
            }
            Err(error) => {
                let _ = out_tx.send(json!({"kind": "download_failed", "id": id, "error": error}));
            }
        }
    });
}

fn default_user_spring_root() -> PathBuf {
    if cfg!(windows) {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile)
                .join("Documents")
                .join("My Games")
                .join("Spring");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join("Documents")
                .join("My Games")
                .join("Spring");
        }
    } else {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".spring");
        }
    }
    PathBuf::from(".spring")
}

fn resolve_root(raw: &str) -> PathBuf {
    let p = PathBuf::from(raw.trim());
    if raw.trim().is_empty() || p.is_relative() {
        return default_user_spring_root();
    }
    p
}

fn progress_msg(id: u64, bytes: u64, total: Option<u64>) -> Value {
    json!({"kind": "download_progress", "id": id, "bytes": bytes, "total": total})
}

fn handle_download(out_tx: Sender<Value>, msg: &Value) {
    let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let id = msg.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
    let root = resolve_root(msg.get("root").and_then(|v| v.as_str()).unwrap_or(""));
    match kind {
        "download_map" => {
            let map = msg.get("map").and_then(|v| v.as_str()).unwrap_or("").to_string();
            spawn_download(out_tx, id, move |_tx, id, progress| {
                // Static file indexes (hakora maps) first, SpringFiles fallback.
                for idx in lobby_downloader::fileindex::FILE_INDEXES {
                    if !idx.category.eq_ignore_ascii_case("map") {
                        continue;
                    }
                    let entries =
                        lobby_downloader::fileindex::fetch_index(&root, idx, &mut |p| progress(progress_msg(id, p.bytes, p.total)), None)?;
                    if let Some(entry) =
                        lobby_downloader::fileindex::search_index(&entries, &map)
                            .into_iter()
                            .next()
                    {
                        let path = lobby_downloader::fileindex::download_index_entry(
                            &root, &entry, idx,
                            &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                            None,
                        )?;
                        return Ok(json!({
                            "message": format!("{} -> {} ({} index)", entry.filename, path.display(), idx.label),
                            "refresh_map": map,
                        }));
                    }
                }
                let results = search_springfiles(&map, Some("map"))?;
                let chosen = pick_best_map(&map, &results)
                    .ok_or_else(|| format!("No SpringFiles map found for '{map}'"))?;
                let path = download_springfiles_result(
                    &chosen,
                    &root,
                    &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                    None,
                )?;
                Ok(json!({
                    "message": format!("{} -> {}", chosen.filename, path.display()),
                    "refresh_map": map,
                }))
            });
        }
        "download_game" => {
            let game = msg.get("game").and_then(|v| v.as_str()).unwrap_or("").to_string();
            spawn_download(out_tx, id, move |_tx, id, progress| {
                let mut rapid_err = String::new();
                if let Ok(packages) = search_rapid(&root, &game, false) {
                    if let Some(pkg) = pick_best_rapid(&game, &packages) {
                        match download_rapid_package(
                            &root,
                            &pkg,
                            &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                            None,
                        ) {
                            Ok(()) => {
                                return Ok(json!({
                                    "message": format!("{} (rapid {})", pkg.name, pkg.hash),
                                    "refresh_game": game,
                                }));
                            }
                            Err(e) => rapid_err = format!("rapid download failed: {e}"),
                        }
                    } else {
                        rapid_err = "no matching rapid package".into();
                    }
                }
                let results = search_springfiles(&game, Some("game"))?;
                let chosen = pick_best_map(&game, &results).ok_or_else(|| {
                    format!("No game found (rapid: {rapid_err}; SpringFiles no match)")
                })?;
                let path = download_springfiles_result(
                    &chosen,
                    &root,
                    &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                    None,
                )?;
                Ok(json!({
                    "message": format!("{} -> {}", chosen.filename, path.display()),
                    "refresh_game": game,
                }))
            });
        }
        "download_engine" => {
            let version = msg.get("version").and_then(|v| v.as_str()).unwrap_or("").to_string();
            spawn_download(out_tx, id, move |_tx, id, progress| {
                // Deterministic release URLs first (no GitHub API rate limits).
                let mut chosen = bar_engine_result(&version);
                if chosen.is_none() {
                    chosen =
                        pick_engine(&version, &search_bar_engines(&version).unwrap_or_default());
                }
                if chosen.is_none() {
                    let cat = if cfg!(windows) { "engine_windows64" } else { "engine_linux64" };
                    let mut sf = filter_engine_results(
                        search_springfiles(&version, Some(cat)).unwrap_or_default(),
                    );
                    if sf.is_empty() {
                        sf = filter_engine_results(
                            search_springfiles(&version, Some("engine")).unwrap_or_default(),
                        );
                    }
                    chosen = pick_engine(&version, &sf);
                }
                let chosen = chosen.ok_or_else(|| {
                    if version.trim().is_empty() {
                        "No engine archive found (BAR GitHub and SpringFiles)".to_string()
                    } else {
                        format!("No engine archive found for '{version}'")
                    }
                })?;
                let path = download_springfiles_result(
                    &chosen,
                    &root,
                    &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                    None,
                )?;
                let filename = path.file_name().map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| chosen.filename.clone());
                if filename.to_lowercase().ends_with(".7z") || filename.to_lowercase().ends_with(".zip") {
                    let dest = root.join("engine").join(&filename);
                    extract_archive(&path, &dest)?;
                    Ok(json!({
                        "message": format!("{} extracted to {}", chosen.filename, dest.display()),
                        "refresh_engines": true,
                    }))
                } else {
                    Ok(json!({"message": format!("{} -> {}", chosen.filename, path.display()), "refresh_engines": true}))
                }
            });
        }
        "download_http" | "download_http_engine" => {
            let result: SpringFilesResult = match msg.get("result").cloned().map(serde_json::from_value) {
                Some(Ok(r)) => r,
                _ => {
                    let _ = out_tx.send(json!({"kind": "download_failed", "id": id, "error": "invalid result"}));
                    return;
                }
            };
            let is_engine = kind == "download_http_engine"
                || result.category.to_ascii_lowercase().starts_with("engine");
            spawn_download(out_tx, id, move |_tx, id, progress| {
                let dest = springfiles_dest(&result, &root)?;
                let path = download_springfiles_result(
                    &result,
                    &root,
                    &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                    None,
                )?;
                if is_engine {
                    let filename = path.file_name().map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| result.filename.clone());
                    if filename.to_lowercase().ends_with(".7z") || filename.to_lowercase().ends_with(".zip") {
                        extract_archive(&path, &root.join("engine").join(&filename))?;
                    }
                    return Ok(json!({
                        "message": format!("{} -> {}", result.filename, dest.display()),
                        "refresh_engines": true,
                    }));
                }
                let cat = result.category.to_ascii_lowercase();
                let name = if result.springname.is_empty() { result.name.clone() } else { result.springname.clone() };
                let mut extra = json!({"message": format!("{} -> {}", result.filename, path.display())});
                if cat == "map" || cat == "maps" {
                    extra["refresh_map"] = json!(name);
                } else if cat == "game" || cat == "games" {
                    extra["refresh_game"] = json!(name);
                }
                Ok(extra)
            });
        }
        "download_rapid" => {
            let package: RapidPackage = match msg.get("package").cloned().map(serde_json::from_value) {
                Some(Ok(p)) => p,
                _ => {
                    let _ = out_tx.send(json!({"kind": "download_failed", "id": id, "error": "invalid rapid package"}));
                    return;
                }
            };
            let pkg_name = package.name.clone();
            spawn_download(out_tx, id, move |_tx, id, progress| {
                download_rapid_package(
                    &root,
                    &package,
                    &mut |p| progress(progress_msg(id, p.bytes, p.total)),
                    None,
                )?;
                let sdp = root.join("packages").join(format!("{}.sdp", package.hash));
                Ok(json!({
                    "message": format!("{} ({} -> {})", package.name, package.hash, sdp.display()),
                    "refresh_game": pkg_name,
                }))
            });
        }
        _ => {}
    }
}

fn handle_search(out_tx: Sender<Value>, msg: &Value) {
    let token = msg.get("token").and_then(|v| v.as_u64()).unwrap_or(0);
    let category = msg.get("category").and_then(|v| v.as_str()).unwrap_or("map").to_string();
    let query = msg.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let root = resolve_root(msg.get("root").and_then(|v| v.as_str()).unwrap_or(""));
    std::thread::spawn(move || {
        let result: Result<Vec<Value>, String> = match category.as_str() {
            "map" => search_springfiles(&query, Some("map"))
                .map(|v| v.into_iter().map(|r| json!({"Http": r})).collect()),
            "game" => search_springfiles(&query, Some("game"))
                .map(|v| v.into_iter().map(|r| json!({"Http": r})).collect()),
            "engine" => {
                let cat = if cfg!(windows) { "engine_windows64" } else { "engine_linux64" };
                let mut items = search_bar_engines(&query).unwrap_or_default();
                if items.is_empty() {
                    let mut sf = filter_engine_results(
                        search_springfiles(&query, Some(cat)).unwrap_or_default(),
                    );
                    if sf.is_empty() {
                        sf = filter_engine_results(
                            search_springfiles(&query, Some("engine")).unwrap_or_default(),
                        );
                    }
                    items = sf;
                }
                Ok(items.into_iter().map(|r| json!({"Http": r})).collect())
            }
            "rapid" => search_rapid(&root, &query, false)
                .map(|v| v.into_iter().map(|p| json!({"Rapid": p})).collect()),
            _ => Err("unknown category".into()),
        };
        let out = match result {
            Ok(items) => json!({"kind": "search_result", "token": token, "items": items}),
            Err(error) => json!({"kind": "search_result", "token": token, "error": error}),
        };
        let _ = out_tx.send(out);
    });
}

fn handle_game_launch(out_tx: Sender<Value>, msg: &Value) {
    let root = resolve_root(msg.get("root").and_then(|v| v.as_str()).unwrap_or(""));
    let executable = msg.get("executable").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let script = msg.get("script").and_then(|v| v.as_str()).unwrap_or("").to_string();
    std::thread::spawn(move || {
        let res = (|| -> Result<u32, String> {
            let script_path = write_script(&root, &script)?;
            let spec = LaunchSpec {
                executable: PathBuf::from(executable),
                args: vec![script_path.to_string_lossy().into_owned()],
                working_dir: root.clone(),
                log_file: root.join("rustlobby-spring.log"),
            };
            let launched = spawn_detached(&spec)?;
            Ok(launched.pid)
        })();
        match res {
            Ok(pid) => {
                let _ = out_tx.send(json!({"kind": "game_launched", "ok": true, "pid": pid}));
            }
            Err(error) => {
                let _ = out_tx.send(json!({"kind": "game_launched", "ok": false, "error": error}));
            }
        }
    });
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--unitsync-worker") {
        lobby_unitsync::worker::run_worker();
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let (in_tx, in_rx): (Sender<Value>, Receiver<Value>) = unbounded();
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdin.lock());
        loop {
            match read_message(&mut reader) {
                Ok(Some(v)) => {
                    if in_tx.send(v).is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
    });
    let (out_tx, out_rx): (Sender<Value>, Receiver<Value>) = unbounded();
    let mut client: Option<LobbyClient> = None;
    let mut unitsync: Option<UnitsyncClient> = None;
    let mut out = io::BufWriter::new(stdout.lock());

    loop {
        // Poll background sources.
        if let Some(c) = client.as_ref() {
            for ev in c.drain() {
                if let Ok(v) = serde_json::to_value(&ev) {
                    let _ = out_tx.send(json!({"kind": "lobby_event", "event": v}));
                }
            }
        }
        if let Some(u) = unitsync.as_ref() {
            for ev in u.drain() {
                if let Ok(v) = serde_json::to_value(&ev) {
                    let _ = out_tx.send(json!({"kind": "unitsync_event", "event": v}));
                }
            }
        }
        while let Ok(v) = out_rx.try_recv() {
            if write_message(&mut out, &v).is_err() {
                if let Some(u) = unitsync.as_ref() {
                    u.shutdown();
                }
                return;
            }
        }
        let msg = match in_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(m) => m,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
            Err(_) => {
                if let Some(u) = unitsync.as_ref() {
                    u.shutdown();
                }
                return;
            }
        };
        let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "lobby_connect" => {
                if let Some(old) = client.as_mut() {
                    old.disconnect(Some("Reconnecting".into()));
                }
                let host = msg.get("host").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let port = msg.get("port").and_then(|v| v.as_u64()).unwrap_or(8200) as u16;
                let initial: Vec<ClientCommand> = msg
                    .get("initial")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect())
                    .unwrap_or_default();
                let protocol: Arc<dyn LobbyProtocol> = Arc::new(SpringProtocol::new());
                let mut c = LobbyClient::new(protocol);
                if let Some(Some(stls)) = msg.get("starttls").map(|v| v.as_str().map(str::to_string)) {
                    c.set_starttls(Some(stls));
                }
                if let Err(e) = c.connect(host, port, initial) {
                    let _ = out_tx.send(json!({"kind": "lobby_event", "event": {"Error": e}}));
                }
                client = Some(c);
            }
            "lobby_send" => {
                if let (Some(c), Some(cmd_val)) = (client.as_mut(), msg.get("command")) {
                    if let Ok(cmd) = serde_json::from_value::<ClientCommand>(cmd_val.clone()) {
                        if let Err(e) = c.send(cmd) {
                            let _ = out_tx.send(json!({"kind": "lobby_event", "event": {"Error": e}}));
                        }
                    }
                }
            }
            "lobby_disconnect" => {
                if let Some(c) = client.as_mut() {
                    let reason = msg.get("reason").and_then(|v| v.as_str()).map(str::to_string);
                    c.disconnect(reason);
                }
            }
            "unitsync_op" => {
                if unitsync.is_none() {
                    unitsync = Some(UnitsyncClient::spawn());
                }
                if let (Some(u), Some(op_val)) = (unitsync.as_ref(), msg.get("worker_op")) {
                    if let Ok(op) = serde_json::from_value::<WorkerOp>(op_val.clone()) {
                        u.request_op(op);
                    }
                }
            }
            "engines_scan" => {
                let root = resolve_root(msg.get("root").and_then(|v| v.as_str()).unwrap_or(""));
                let tx = out_tx.clone();
                std::thread::spawn(move || {
                    let engines = discover_engines(&root);
                    let _ = tx.send(json!({"kind": "engines_list", "engines": engines}));
                });
            }
            "search" => handle_search(out_tx.clone(), &msg),
            "download_map" | "download_game" | "download_engine" | "download_http"
            | "download_http_engine" | "download_rapid" => handle_download(out_tx.clone(), &msg),
            "game_launch" => handle_game_launch(out_tx.clone(), &msg),
            "play_bell" => {}
            _ => {}
        }
    }
}
