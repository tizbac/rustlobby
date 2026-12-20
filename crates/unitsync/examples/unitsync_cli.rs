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
    let path = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("RUSTLOBBY_UNITSYNC_PATH").ok())
        .expect("pass libunitsync.so path as argument");
    let client = UnitsyncClient::spawn();
    client.load(path.clone());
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
    while start.elapsed() < deadline {
        if let Ok(ev) = client.recv_timeout(Duration::from_millis(200)) {
            match ev {
                UnitsyncEvent::Loaded(data) => {
                    println!(
                        "Loaded: version={} maps={} games={} data={}",
                        data.version,
                        data.maps.len(),
                        data.games.len(),
                        data.writable_data_dir
                    );
                    if saw_crash {
                        reloaded_after_crash = true;
                    }
                    if !loaded_once {
                        loaded_once = true;
                        if let Some(m) = data.maps.iter().find(|m| m.name.contains("DeltaSiege")) {
                            client.map_info(m.name.clone());
                            requested_info = true;
                        }
                        if let Some(g) = data.games.first() {
                            client.game_info(g.name.clone());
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
                UnitsyncEvent::Sides(sides) => println!("Sides: {:?}", sides),
                UnitsyncEvent::SidePictures(pics) => {
                    println!("SidePictures: {}", pics.len())
                }
                UnitsyncEvent::RefreshedMap(m) => println!("RefreshedMap: {:?}", m),
                UnitsyncEvent::RefreshedGame(g) => println!("RefreshedGame: {:?}", g),
                UnitsyncEvent::Error { op, message } => println!("Error {op}: {message}"),
            }
        }
        if std::env::var("UNITSYNC_CLI_EXIT_ON_LOAD").is_ok() && loaded_once {
            break;
        }
    }
    println!(
        "cli done: loaded_once={loaded_once} map_info_requested={requested_info} saw_crash={saw_crash} reloaded_after_crash={reloaded_after_crash}"
    );
}
