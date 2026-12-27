// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Manual test/tool for the isolated UnitSync worker client.
//!
//! Example:
//!   RUSTLOBBY_UNITSYNC_WORKER=/path/to/rustlobby cargo run -p lobby-unitsync --example unitsync_cli -- /path/to/libunitsync.so
//! (the worker path may instead be a wrapper script running `rustlobby --unitsync-worker`)

use std::time::{Duration, Instant};

use lobby_unitsync::{UnitsyncClient, UnitsyncEvent};

fn main() {
    let mut paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        if let Ok(path) = std::env::var("RUSTLOBBY_UNITSYNC_PATH") {
            paths.push(path);
        }
    }
    let first_path = paths
        .first()
        .cloned()
        .expect("pass one or more libunitsync.so paths as arguments");
    let client = UnitsyncClient::spawn();
    client.load(first_path.clone());
    let mut path_index = 0usize;
    let start = Instant::now();
    let mut loaded_once = false;
    let mut requested_info = false;
    let mut saw_crash = false;
    let mut reloaded_after_crash = false;
    let deadline = std::env::var("UNITSYNC_CLI_SECONDS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(8));
    let mut last_loaded_path = String::new();
    while start.elapsed() < deadline {
        if let Ok(ev) = client.recv_timeout(Duration::from_millis(200)) {
            match ev {
                UnitsyncEvent::Loaded(data) => {
                    println!(
                        "Loaded: path={} version={} maps={} games={} data={} scan_warnings={}",
                        data.path,
                        data.version,
                        data.maps.len(),
                        data.games.len(),
                        data.writable_data_dir,
                        data.scan_warnings.len()
                    );
                    for w in &data.scan_warnings {
                        println!("  ScanWarning: {w}");
                    }
                    if saw_crash {
                        reloaded_after_crash = true;
                        saw_crash = false;
                    }
                    if !loaded_once {
                        loaded_once = true;
                        if let Some(m) = data.maps.iter().find(|m| m.name.contains("DeltaSiege")) {
                            client.map_info(m.name.clone());
                            requested_info = true;
                        }
                        if let Some(g) = data.games.first() {
                            client.game_info(g.name.clone());
                            client.list_skirmish_ais(g.name.clone());
                            client.list_sides(g.name.clone());
                        }
                    }
                    if data.path != last_loaded_path {
                        last_loaded_path = data.path.clone();
                        if path_index + 1 < paths.len() {
                            path_index += 1;
                            let next = paths[path_index].clone();
                            println!("Switching to: {next}");
                            client.load(next);
                        }
                    }
                }
                UnitsyncEvent::LoadFailed(e) => println!("LoadFailed: {e}"),
                UnitsyncEvent::Maps(m) => println!("Maps: {}", m.len()),
                UnitsyncEvent::Games(g) => println!("Games: {}", g.len()),
                UnitsyncEvent::MapInfo(i) => println!(
                    "MapInfo: name={} hash={} archive={} desc={}",
                    i.name, i.checksum as i32, i.archive, i.description
                ),
                UnitsyncEvent::GameInfo(i) => println!(
                    "GameInfo: name={} short={} hash={} archive={}",
                    i.name, i.short_name, i.checksum as i32, i.archive
                ),
                UnitsyncEvent::Pong => println!("Pong"),
                UnitsyncEvent::Unloaded => println!("Unloaded"),
                UnitsyncEvent::Crashed(msg) => {
                    println!("Crashed (lobby alive): {msg}");
                    saw_crash = true;
                }
                UnitsyncEvent::MapPreview(p) => println!(
                    "MapPreview: name={} {}x{} (mip {}) b64_len={}",
                    p.name, p.width, p.height, p.mip_level, p.rgb565_b64.len()
                ),
                UnitsyncEvent::MapLayer(layer) => println!(
                    "MapLayer: name={} kind={} {}x{} raw16={}",
                    layer.name,
                    layer.kind,
                    layer.width,
                    layer.height,
                    layer.raw16_b64.is_some()
                ),
                UnitsyncEvent::Sides { game, sides } => {
                    println!("Sides {game}: {:?}", sides)
                }
                UnitsyncEvent::UnitModel { .. } => {
                    println!("unit model received")
                }
                UnitsyncEvent::GameFiles { .. } => {
                    println!("game files received")
                }
                UnitsyncEvent::SidePictures(pics) => {
                    println!("SidePictures: {}", pics.len())
                }
                UnitsyncEvent::SkirmishAIs { game, ais } => {
                    println!("SkirmishAIs {game}: {}", ais.len());
                    for ai in &ais {
                        println!(
                            "  AI key={} name={} short={} version={} load={} interface={} {}",
                            ai.key(),
                            ai.name,
                            ai.short_name,
                            ai.version,
                            ai.load_supported,
                            ai.interface_short_name,
                            ai.interface_version
                        );
                    }
                }
                UnitsyncEvent::UnitProgress { game, done, total } => {
                    println!("UnitProgress {game}: {done}/{total}")
                }
                UnitsyncEvent::Units { game, units } => {
                    println!("Units {game}: {}", units.len())
                }
                UnitsyncEvent::RefreshedMap(m) => println!("RefreshedMap: {:?}", m),
                UnitsyncEvent::RefreshedGame(g) => println!("RefreshedGame: {:?}", g),
                UnitsyncEvent::Error { op, message } => println!("Error {op}: {message}"),
            }
        }
        if std::env::var("UNITSYNC_CLI_EXIT_ON_LOAD").is_ok()
            && loaded_once
            && path_index + 1 >= paths.len()
            && last_loaded_path == paths[path_index]
        {
            break;
        }
    }
    println!(
        "cli done: loaded_once={loaded_once} map_info_requested={requested_info} saw_crash={saw_crash} reloaded_after_crash={reloaded_after_crash}"
    );
}
