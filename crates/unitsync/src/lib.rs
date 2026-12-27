// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! UnitSync isolation layer.
//!
//! `unitsync.so` is never loaded into the lobby process. Instead the lobby
//! spawns itself with `--unitsync-worker` (or the program named by
//! `RUSTLOBBY_UNITSYNC_WORKER`) and speaks newline-delimited JSON over
//! stdin/stdout. If unitsync crashes, the worker process dies and the lobby
//! stays alive; the worker is restarted and the last library reloaded.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
pub mod engines;
#[cfg(target_arch = "wasm32")]
mod engines_wasm;
pub mod model3do;
pub mod unitdefs;
#[cfg(not(target_arch = "wasm32"))]
pub mod worker;

#[cfg(not(target_arch = "wasm32"))]
pub use engines::{discover_engines, EngineInfo};
#[cfg(target_arch = "wasm32")]
pub use engines_wasm::{discover_engines, EngineInfo};

/// One map as reported by unitsync.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MapEntry {
    pub name: String,
    pub checksum: u32,
    pub archive: String,
}

/// One game/mod as reported by unitsync.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GameEntry {
    pub name: String,
    pub short_name: String,
    pub version: String,
    pub checksum: u32,
    pub archive: String,
    pub description: String,
}

/// One skirmish AI reported by UnitSync (engine AI/Skirmish dir or Lua AI in
/// the currently mapped game archive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SkirmishAIInfo {
    pub name: String,
    pub short_name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_true")]
    pub load_supported: bool,
    #[serde(default)]
    pub interface_short_name: String,
    #[serde(default)]
    pub interface_version: String,
}

fn default_true() -> bool {
    true
}

impl SkirmishAIInfo {
    pub fn key(&self) -> String {
        if self.version.trim().is_empty() {
            self.short_name.clone()
        } else {
            format!("{}|{}", self.short_name, self.version)
        }
    }

    pub fn label(&self) -> String {
        if self.name.trim().is_empty() {
            self.key()
        } else if self.version.trim().is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.version)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapPreview {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub mip_level: i32,
    /// Actual map dimensions (for preserving aspect ratio; 0 if unknown).
    #[serde(default)]
    pub map_width: u32,
    #[serde(default)]
    pub map_height: u32,
    /// Base64 of raw little-endian RGB565 pixels (width*height*2 bytes).
    pub rgb565_b64: String,
    /// Set when unitsync could not produce a preview (map has no minimap).
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapLayer {
    pub name: String,
    pub kind: String,
    pub width: u32,
    pub height: u32,
    /// Base64 of raw little-endian RGB565 pixels.
    pub rgb565_b64: String,
    /// Optional raw 16-bit data (heightmap), base64 little-endian u16.
    pub raw16_b64: Option<String>,
    /// Map min/max height in Spring world units (height layer only).
    #[serde(default)]
    pub min_height: f32,
    #[serde(default)]
    pub max_height: f32,
    /// Map world dimensions in Spring height units (width/height layer metadata).
    #[serde(default)]
    pub map_width: u32,
    #[serde(default)]
    pub map_height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MapInfo {
    pub name: String,
    pub checksum: u32,
    pub archive: String,
    pub description: String,
    pub author: String,
    pub width: i32,
    pub height: i32,
    pub max_metal: f32,
    pub tidal_strength: i32,
    pub min_wind: i32,
    pub max_wind: i32,
    pub gravity: i32,
    pub start_position_count: i32,
    /// Start positions in map coordinates (x, z), for browser overlays.
    #[serde(default)]
    pub start_positions: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GameInfo {
    pub name: String,
    pub short_name: String,
    pub version: String,
    pub checksum: u32,
    pub archive: String,
    pub info: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidePicture {
    pub side: String,
    /// "png" or "bmp"
    pub format: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadedData {
    pub path: String,
    pub version: String,
    pub writable_data_dir: String,
    pub data_dirs: Vec<String>,
    pub maps: Vec<MapEntry>,
    pub games: Vec<GameEntry>,
    /// Archive scan failures/warnings detected in UnitSync's log (broken
    /// archives, duplicate archives ignored, failed cache read/write, ...).
    #[serde(default)]
    pub scan_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerOp {
    Load { path: String },
    Unload,
    Ping,
    ListMaps,
    ListGames,
    MapInfo { name: String },
    MapPreview { name: String, mip_level: Option<i32> },
    MapLayer { name: String, kind: String },
    GameInfo { name: String },
    ListSides { game: String },
    ListSidePictures { game: String },
    /// Enumerate skirmish AIs (engine AIs plus Lua AIs from the game archive).
    ListSkirmishAIs { game: String },
    /// Full unit browser data for a game (definitions, icons, builders),
    /// cached on disk per game checksum.
    UnitBrowser { game: String, archive: String, cache_dir: String },
    /// Raw bytes of a unit's 3DO/DAE model (objects3d/<unit>.*).
    UnitModel {
        game: String,
        unit: String,
        /// `objectname` from the unit definition (e.g. `Units/Bow/ARMAAK`).
        #[serde(default)]
        objectname: String,
    },
    /// Raw bytes of several game archive files (textures etc.), by path.
    GameFiles { game: String, paths: Vec<String> },
    RefreshMap { name: String },
    RefreshGame { name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerRequest {
    pub id: u64,
    #[serde(flatten)]
    pub op: WorkerOp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<String>,
}

/// Events sent from the worker manager thread to the UI.
/// One weapon of a unit, as shown in the local game browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitWeaponInfo {
    pub name: String,
    pub damage: f64,
    pub reloadtime: f64,
}

/// One unit of a game/mod, as shown in the local game browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitInfo {
    pub name: String,
    pub human: String,
    pub health: f64,
    pub dps: f64,
    pub build_energy: f64,
    pub build_metal: f64,
    pub build_time: f64,
    pub builder: bool,
    pub category: String,
    pub objectname: String,
    pub footprintx: u32,
    pub footprintz: u32,
    pub build_options: Vec<String>,
    /// Units whose build options include this unit.
    pub builders: Vec<String>,
    /// Morph targets (TA-style mods such as Tech Annihilation).
    pub morphs: Vec<String>,
    pub weapons: Vec<UnitWeaponInfo>,
    /// PNG bytes (base64) of the unit's build icon, if found.
    pub icon_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UnitsyncEvent {
    Loaded(LoadedData),
    LoadFailed(String),
    Maps(Vec<MapEntry>),
    Games(Vec<GameEntry>),
    MapInfo(MapInfo),
    MapPreview(MapPreview),
    MapLayer(MapLayer),
    GameInfo(GameInfo),
    Sides { game: String, sides: Vec<String> },
    SidePictures(Vec<SidePicture>),
    SkirmishAIs { game: String, ais: Vec<SkirmishAIInfo> },
    /// Progress of the unit browser data load (0..=total).
    UnitProgress { game: String, done: usize, total: usize },
    Units { game: String, units: Vec<UnitInfo> },
    /// 3DO/DAE model bytes (base64) + extension for a unit.
    UnitModel { game: String, unit: String, ext: String, bytes: String },
    /// Game archive file bytes (base64), aligned with the requested paths.
    GameFiles { files: Vec<Option<String>> },
    RefreshedMap(MapEntry),
    RefreshedGame(GameEntry),
    Pong,
    Unloaded,
    Crashed(String),
    Error { op: String, message: String },
}

#[cfg(not(target_arch = "wasm32"))]
mod native_client {
    use super::*;
/// Handle to the out-of-process unitsync worker.
#[derive(Clone)]
pub struct UnitsyncClient {
    tx: Sender<ManagerMsg>,
    rx: Receiver<UnitsyncEvent>,
    next_id: Arc<AtomicU64>,
}

#[derive(Debug)]
enum ManagerMsg {
    Request(WorkerOp),
    Line { generation: u64, line: String },
    Exited { generation: u64, reason: String },
    Shutdown { ack: Sender<()> },
}

struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
}

impl WorkerProcess {
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

fn worker_command() -> Command {
    if let Ok(path) = std::env::var("RUSTLOBBY_UNITSYNC_WORKER") {
        if !path.trim().is_empty() {
            return Command::new(path);
        }
    }
    // Preferred: a companion binary next to the lobby executable.
    if let Ok(exe) = std::env::current_exe() {
        let dir = exe.parent().map(PathBuf::from);
        if let Some(dir) = dir {
            let mut sibling = dir.join("unitsync-worker");
            if cfg!(windows) {
                sibling.set_extension("exe");
            }
            if sibling.is_file() {
                return Command::new(sibling);
            }
        }
        // Always available fallback: re-exec this executable in worker mode.
        let mut cmd = Command::new(exe);
        cmd.arg("--unitsync-worker");
        return cmd;
    }
    let mut cmd = Command::new("rustlobby");
    cmd.arg("--unitsync-worker");
    cmd
}

/// Channel sender that notifies the UI event loop after enqueuing an event.
#[derive(Clone)]
struct EventSender {
    tx: Sender<UnitsyncEvent>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl EventSender {
    fn send(&self, ev: UnitsyncEvent) -> Result<(), crossbeam_channel::SendError<UnitsyncEvent>> {
        let result = self.tx.send(ev);
        if result.is_ok() {
            if let Some(wake) = &self.wake {
                wake();
            }
        }
        result
    }
}

impl UnitsyncClient {
    pub fn spawn() -> Self {
        Self::spawn_with_optional_wake(None)
    }

    /// Spawn a client whose manager thread wakes the given callback whenever
    /// an event is queued for the UI.
    pub fn spawn_with_wake(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::spawn_with_optional_wake(Some(wake))
    }

    fn spawn_with_optional_wake(wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let (tx, rx_msg) = unbounded::<ManagerMsg>();
        let (evt_tx, evt_rx) = unbounded::<UnitsyncEvent>();
        let evt_tx = EventSender { tx: evt_tx, wake };
        let mgr_tx = tx.clone();
        thread::Builder::new()
            .name("unitsync-manager".into())
            .spawn(move || manager_loop(mgr_tx, rx_msg, evt_tx))
            .expect("spawn unitsync manager thread");
        Self {
            tx,
            rx: evt_rx,
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn request_op(&self, op: WorkerOp) {
        let _ = self.tx.send(ManagerMsg::Request(op));
    }
    pub fn load(&self, path: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::Load {
            path: path.into(),
        }));
    }
    pub fn unload(&self) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::Unload));
    }

    /// Stop the manager thread and kill the worker process, waiting briefly
    /// for confirmation so no orphaned worker survives lobby exit.
    pub fn shutdown(&self) {
        let (ack_tx, ack_rx) = unbounded();
        if self
            .tx
            .send(ManagerMsg::Shutdown { ack: ack_tx })
            .is_ok()
        {
            let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        }
    }
    pub fn ping(&self) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::Ping));
    }
    pub fn list_maps(&self) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::ListMaps));
    }
    pub fn list_games(&self) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::ListGames));
    }
    pub fn map_info(&self, name: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::MapInfo {
            name: name.into(),
        }));
    }
    pub fn map_preview(&self, name: impl Into<String>, mip_level: Option<i32>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::MapPreview {
            name: name.into(),
            mip_level,
        }));
    }
    pub fn map_layer(&self, name: impl Into<String>, kind: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::MapLayer {
            name: name.into(),
            kind: kind.into(),
        }));
    }
    pub fn game_info(&self, name: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::GameInfo {
            name: name.into(),
        }));
    }
    pub fn list_sides(&self, game: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::ListSides {
            game: game.into(),
        }));
    }
    pub fn list_side_pictures(&self, game: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::ListSidePictures {
            game: game.into(),
        }));
    }
    pub fn list_skirmish_ais(&self, game: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::ListSkirmishAIs {
            game: game.into(),
        }));
    }
    pub fn unit_model(
        &self,
        game: impl Into<String>,
        unit: impl Into<String>,
        objectname: impl Into<String>,
    ) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::UnitModel {
            game: game.into(),
            unit: unit.into(),
            objectname: objectname.into(),
        }));
    }
    pub fn game_files(&self, game: impl Into<String>, paths: Vec<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::GameFiles {
            game: game.into(),
            paths,
        }));
    }
    pub fn unit_browser(
        &self,
        game: impl Into<String>,
        archive: impl Into<String>,
        cache_dir: impl Into<String>,
    ) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::UnitBrowser {
            game: game.into(),
            archive: archive.into(),
            cache_dir: cache_dir.into(),
        }));
    }
    pub fn refresh_map(&self, name: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::RefreshMap {
            name: name.into(),
        }));
    }
    pub fn refresh_game(&self, name: impl Into<String>) {
        let _ = self.tx.send(ManagerMsg::Request(WorkerOp::RefreshGame {
            name: name.into(),
        }));
    }

    pub fn try_recv(&self) -> Result<UnitsyncEvent, crossbeam_channel::TryRecvError> {
        self.rx.try_recv()
    }

    /// Drain all currently available events.
    pub fn drain(&self) -> Vec<UnitsyncEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Helper for tests/CLI callers: returns the next event, blocking up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<UnitsyncEvent, crossbeam_channel::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
}

struct ManagerState {
    worker: Option<WorkerProcess>,
    /// Monotonic worker process generation. Events from a replaced/killed
    /// worker carry an older generation and are ignored.
    generation: u64,
    pending: HashMap<u64, WorkerOp>,
    next_id: u64,
    /// Last requested/loaded library path (kept across crashes for recovery).
    last_load: Option<String>,
    loaded_in_worker: bool,
    restoring: bool,
    deferred: VecDeque<WorkerOp>,
    crash_retries: u32,
    stderr_tail: Arc<std::sync::Mutex<String>>,
}

fn manager_loop(tx: Sender<ManagerMsg>, rx: Receiver<ManagerMsg>, evt: EventSender) {
    let mut st = ManagerState {
        worker: None,
        generation: 0,
        pending: HashMap::new(),
        next_id: 1,
        last_load: None,
        loaded_in_worker: false,
        restoring: false,
        deferred: VecDeque::new(),
        crash_retries: 0,
        stderr_tail: Arc::new(std::sync::Mutex::new(String::new())),
    };

    loop {
        let msg = match rx.recv() {
            Ok(m) => m,
            Err(_) => break,
        };
        match msg {
            ManagerMsg::Shutdown { ack } => {
                if let Some(mut w) = st.worker.take() {
                    w.kill();
                }
                let _ = ack.send(());
                break;
            }
            ManagerMsg::Request(WorkerOp::Load { path }) => {
                // Switching engines always gets a brand-new worker process.
                // Unloading one libunitsync and dlopening another in the same
                // process can segfault (shared global state in different
                // engine builds), while a fresh process is fully isolated.
                start_explicit_load(&tx, &mut st, path, &evt);
            }
            ManagerMsg::Request(op) => {
                if st.worker.is_none() {
                    if let Err(e) = spawn_worker(&tx, &mut st) {
                        let op_name = op_name(&op).to_string();
                        let _ = evt.send(UnitsyncEvent::Error {
                            op: op_name,
                            message: format!("failed to start unitsync worker: {e}"),
                        });
                        continue;
                    }
                }
                let load_in_flight = st
                    .pending
                    .values()
                    .any(|op| matches!(op, WorkerOp::Load { .. }));
                // Queue requests behind an in-progress load or crash restore.
                if st.restoring || load_in_flight {
                    st.deferred.push_back(op);
                } else if st.last_load.is_some() && !st.loaded_in_worker {
                    st.deferred.push_back(op);
                    start_restore(&mut st, &evt);
                } else {
                    send_op(&mut st, op, &evt);
                }
            }
            ManagerMsg::Line { generation, line } => {
                if generation != st.generation {
                    continue;
                }
                let line = line.trim_end_matches('\r');
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(value) => {
                        if value.get("progress").and_then(|p| p.as_bool()) == Some(true) {
                            let _ = evt.send(UnitsyncEvent::UnitProgress {
                                game: value
                                    .get("game")
                                    .and_then(|g| g.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                done: value.get("done").and_then(|d| d.as_u64()).unwrap_or(0) as usize,
                                total: value
                                    .get("total")
                                    .and_then(|d| d.as_u64())
                                    .unwrap_or(0) as usize,
                            });
                            continue;
                        }
                        match serde_json::from_value::<WorkerResponse>(value) {
                            Ok(resp) => handle_response(&mut st, resp, &evt, &tx),
                            Err(e) => {
                                let _ = evt.send(UnitsyncEvent::Error {
                                    op: "worker".into(),
                                    message: format!(
                                        "invalid response from unitsync worker: {e}: {line}"
                                    ),
                                });
                            }
                        }
                    }
                    Err(e) => {
                        let _ = evt.send(UnitsyncEvent::Error {
                            op: "worker".into(),
                            message: format!(
                                "invalid response from unitsync worker: {e}: {line}"
                            ),
                        });
                    }
                }
            }
            ManagerMsg::Exited { generation, reason } => {
                if generation != st.generation {
                    // Exit of a worker we intentionally replaced during an
                    // engine switch; ignore its delayed EOF message.
                    continue;
                }
                handle_worker_exit(&tx, &mut st, &reason, &evt);
            }
        }
    }
    if let Some(mut w) = st.worker.take() {
        let _ = w.stdin.write_all(b"{\"id\":0,\"op\":\"unload\"}\n");
        let _ = w.child.kill();
        let _ = w.child.wait();
    }
}

fn spawn_worker(tx: &Sender<ManagerMsg>, st: &mut ManagerState) -> anyhow::Result<()> {
    // Kill and reap any previous worker before starting a replacement.
    if let Some(mut old) = st.worker.take() {
        old.kill();
    }
    st.generation = st.generation.wrapping_add(1);
    let generation = st.generation;
    let mut cmd = worker_command();
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent_pid = std::process::id() as libc::pid_t;
        unsafe {
            cmd.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                if libc::getppid() != parent_pid {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().expect("worker stdin piped");
    let stdout = child.stdout.take().expect("worker stdout piped");
    let stderr = child.stderr.take().expect("worker stderr piped");

    let line_tx = tx.clone();
    thread::Builder::new()
        .name("unitsync-stdout".into())
        .spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if line_tx
                            .send(ManagerMsg::Line {
                                generation,
                                line: l,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = line_tx.send(ManagerMsg::Exited {
                            generation,
                            reason: format!("unitsync worker stdout error: {e}"),
                        });
                        return;
                    }
                }
            }
            let _ = line_tx.send(ManagerMsg::Exited {
                generation,
                reason: "unitsync worker exited".into(),
            });
        })?;

    let stderr_tail = Arc::new(std::sync::Mutex::new(String::new()));
    st.stderr_tail = stderr_tail.clone();
    thread::Builder::new()
        .name("unitsync-stderr".into())
        .spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut buf) = stderr_tail.lock() {
                    if buf.len() > 4096 {
                        let cut = buf.len() - 2048;
                        buf.drain(..cut);
                    }
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        })?;

    st.worker = Some(WorkerProcess { child, stdin });
    st.loaded_in_worker = false;
    st.restoring = false;
    st.pending.clear();
    Ok(())
}

fn start_explicit_load(
    tx: &Sender<ManagerMsg>,
    st: &mut ManagerState,
    path: String,
    evt: &EventSender,
) {
    // A new explicit load supersedes any pending state from the previous
    // engine/worker.
    fail_deferred(st, evt, "unitsync load superseded");
    st.deferred.clear();
    st.restoring = false;
    st.loaded_in_worker = false;
    st.crash_retries = 0;
    st.pending.clear();
    st.last_load = Some(path.clone());
    if let Err(e) = spawn_worker(tx, st) {
        st.last_load = None;
        let _ = evt.send(UnitsyncEvent::LoadFailed(format!(
            "failed to start unitsync worker: {e}"
        )));
        return;
    }
    let id = st.next_id;
    st.next_id += 1;
    let op = WorkerOp::Load { path };
    st.pending.insert(id, op.clone());
    if let Err(e) = write_request(st, id, &op) {
        st.pending.remove(&id);
        st.last_load = None;
        st.loaded_in_worker = false;
        st.restoring = false;
        if let Some(mut w) = st.worker.take() {
            w.kill();
        }
        fail_deferred(st, evt, "unitsync not loaded");
        let _ = evt.send(UnitsyncEvent::LoadFailed(format!(
            "failed to send load request to unitsync worker: {e}"
        )));
    }
}

fn handle_worker_exit(
    tx: &Sender<ManagerMsg>,
    st: &mut ManagerState,
    reason: &str,
    evt: &EventSender,
) {
    if let Some(mut w) = st.worker.take() {
        let _ = w.child.wait();
    }
    let was_loaded = st.loaded_in_worker;
    let had_pending_load = st
        .pending
        .values()
        .any(|op| matches!(op, WorkerOp::Load { .. }));
    st.loaded_in_worker = false;
    st.restoring = false;
    st.pending.clear();
    let stderr = st
        .stderr_tail
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let detail = if stderr.trim().is_empty() {
        reason.to_string()
    } else {
        format!("{reason}; worker stderr: {}", stderr.trim())
    };
    let Some(path) = st.last_load.clone() else {
        fail_deferred(st, evt, "unitsync worker exited");
        let _ = evt.send(UnitsyncEvent::Crashed(detail));
        return;
    };

    if st.crash_retries < 1 {
        st.crash_retries += 1;
        // Once a library was loaded, report the crash; the internal reload
        // below restores it. During an engine switch, retry quietly first so
        // a transient failure does not look like the switch was abandoned.
        if was_loaded {
            let _ = evt.send(UnitsyncEvent::Crashed(detail.clone()));
        }
        if let Err(e) = spawn_worker(tx, st) {
            st.last_load = None;
            st.crash_retries = 0;
            fail_deferred(st, evt, "unitsync not loaded");
            let _ = evt.send(UnitsyncEvent::LoadFailed(format!(
                "failed to restart unitsync worker: {e}"
            )));
            return;
        }
        let id = st.next_id;
        st.next_id += 1;
        let op = WorkerOp::Load { path: path.clone() };
        st.pending.insert(id, op.clone());
        st.restoring = true;
        if let Err(e) = write_request(st, id, &op) {
            st.restoring = false;
            st.pending.remove(&id);
            st.last_load = None;
            st.crash_retries = 0;
            if let Some(mut w) = st.worker.take() {
                w.kill();
            }
            fail_deferred(st, evt, "unitsync not loaded");
            let _ = evt.send(UnitsyncEvent::LoadFailed(format!(
                "failed to reload unitsync after crash: {e}"
            )));
        }
    } else {
        st.last_load = None;
        st.crash_retries = 0;
        fail_deferred(st, evt, "unitsync not loaded");
        let msg = if was_loaded && !had_pending_load {
            format!("unitsync crashed repeatedly while loading {path}: {detail}")
        } else {
            format!("unitsync crashed while loading {path}: {detail}")
        };
        let _ = evt.send(UnitsyncEvent::LoadFailed(msg));
    }
}

fn start_restore(st: &mut ManagerState, evt: &EventSender) {
    let Some(path) = st.last_load.clone() else {
        return;
    };
    let op = WorkerOp::Load { path };
    let id = st.next_id;
    st.next_id += 1;
    st.pending.insert(id, op.clone());
    st.restoring = true;
    if let Err(e) = write_request(st, id, &op) {
        st.restoring = false;
        let _ = evt.send(UnitsyncEvent::Error {
            op: "load".into(),
            message: format!("failed to reload unitsync: {e}"),
        });
        fail_deferred(st, evt, "unitsync not loaded");
    }
}

fn send_op(st: &mut ManagerState, op: WorkerOp, evt: &EventSender) {
    let id = st.next_id;
    st.next_id += 1;
    st.pending.insert(id, op.clone());
    if let Err(e) = write_request(st, id, &op) {
        st.pending.remove(&id);
        let _ = evt.send(UnitsyncEvent::Error {
            op: op_name(&op).to_string(),
            message: format!("failed to send request to unitsync worker: {e}"),
        });
        if matches!(op, WorkerOp::Load { .. }) {
            fail_deferred(st, evt, "unitsync load failed");
        }
    }
}

fn write_request(st: &mut ManagerState, id: u64, op: &WorkerOp) -> anyhow::Result<()> {
    let req = WorkerRequest {
        id,
        op: op.clone(),
    };
    let mut line = serde_json::to_string(&req)?;
    line.push('\n');
    let worker = st
        .worker
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("worker not running"))?;
    worker.stdin.write_all(line.as_bytes())?;
    worker.stdin.flush()?;
    Ok(())
}

fn fail_deferred(st: &mut ManagerState, evt: &EventSender, message: &str) {
    while let Some(op) = st.deferred.pop_front() {
        let _ = evt.send(UnitsyncEvent::Error {
            op: op_name(&op).to_string(),
            message: message.to_string(),
        });
    }
}

fn handle_response(
    st: &mut ManagerState,
    resp: WorkerResponse,
    evt: &EventSender,
    tx: &Sender<ManagerMsg>,
) {
    let Some(op) = st.pending.remove(&resp.id) else {
        return;
    };

    if let WorkerOp::Load { path } = &op {
        if resp.ok {
            st.last_load = Some(path.clone());
            st.loaded_in_worker = true;
            st.crash_retries = 0;
            st.restoring = false;
            match serde_json::from_value::<LoadedData>(resp.result) {
                Ok(data) => {
                    let _ = evt.send(UnitsyncEvent::Loaded(data));
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::LoadFailed(format!(
                        "invalid load response: {e}"
                    )));
                }
            }
            // Flush deferred requests now that unitsync is loaded.
            let deferred: Vec<WorkerOp> = st.deferred.drain(..).collect();
            for op in deferred {
                match op {
                    WorkerOp::Unload => {
                        st.last_load = None;
                        send_op(st, op, evt);
                    }
                    other => send_op(st, other, evt),
                }
            }
        } else {
            st.restoring = false;
            st.last_load = None;
            st.loaded_in_worker = false;
            let _ = evt.send(UnitsyncEvent::LoadFailed(
                resp.error.unwrap_or_else(|| "unitsync load failed".into()),
            ));
            fail_deferred(st, evt, "unitsync not loaded");
        }
        return;
    }

    if !resp.ok {
        let message = resp.error.unwrap_or_else(|| "unitsync call failed".into());
        let _ = evt.send(UnitsyncEvent::Error {
            op: op_name(&op).to_string(),
            message,
        });
        return;
    }

    match op {
        WorkerOp::Load { .. } => {}
        WorkerOp::Unload => {
            st.last_load = None;
            st.loaded_in_worker = false;
            let _ = evt.send(UnitsyncEvent::Unloaded);
        }
        WorkerOp::Ping => {
            let _ = evt.send(UnitsyncEvent::Pong);
        }
        WorkerOp::ListMaps => match serde_json::from_value::<Vec<MapEntry>>(resp.result) {
            Ok(maps) => {
                let _ = evt.send(UnitsyncEvent::Maps(maps));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "list_maps".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::ListGames => match serde_json::from_value::<Vec<GameEntry>>(resp.result) {
            Ok(games) => {
                let _ = evt.send(UnitsyncEvent::Games(games));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "list_games".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::MapInfo { .. } => match serde_json::from_value::<MapInfo>(resp.result) {
            Ok(info) => {
                let _ = evt.send(UnitsyncEvent::MapInfo(info));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "map_info".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::MapPreview { .. } => match serde_json::from_value::<MapPreview>(resp.result) {
            Ok(preview) => {
                let _ = evt.send(UnitsyncEvent::MapPreview(preview));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "map_preview".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::MapLayer { .. } => match serde_json::from_value::<MapLayer>(resp.result) {
            Ok(layer) => {
                let _ = evt.send(UnitsyncEvent::MapLayer(layer));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "map_layer".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::GameInfo { .. } => match serde_json::from_value::<GameInfo>(resp.result) {
            Ok(info) => {
                let _ = evt.send(UnitsyncEvent::GameInfo(info));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "game_info".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::ListSides { game, .. } => match serde_json::from_value::<Vec<String>>(resp.result) {
            Ok(sides) => {
                let _ = evt.send(UnitsyncEvent::Sides {
                    game: game.clone(),
                    sides,
                });
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "list_sides".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::ListSidePictures { .. } => {
            match serde_json::from_value::<Vec<SidePicture>>(resp.result) {
                Ok(pics) => {
                    let _ = evt.send(UnitsyncEvent::SidePictures(pics));
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::Error {
                        op: "list_side_pictures".into(),
                        message: format!("invalid response: {e}"),
                    });
                }
            }
        }
        WorkerOp::ListSkirmishAIs { game } => {
            match serde_json::from_value::<Vec<SkirmishAIInfo>>(resp.result) {
                Ok(ais) => {
                    let _ = evt.send(UnitsyncEvent::SkirmishAIs {
                        game: game.clone(),
                        ais,
                    });
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::Error {
                        op: "list_skirmish_ais".into(),
                        message: format!("invalid response: {e}"),
                    });
                }
            }
        }
        WorkerOp::UnitModel { game, unit, .. } => {
            match serde_json::from_value::<serde_json::Value>(resp.result) {
                Ok(v) => {
                    let _ = evt.send(UnitsyncEvent::UnitModel {
                        game: game.clone(),
                        unit: unit.clone(),
                        ext: v.get("ext").and_then(|b| b.as_str()).unwrap_or("").to_string(),
                        bytes: v.get("bytes").and_then(|b| b.as_str()).unwrap_or("").to_string(),
                    });
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::Error {
                        op: "unit_model".into(),
                        message: format!("invalid response: {e}"),
                    });
                }
            }
        }
        WorkerOp::GameFiles { .. } => {
            match serde_json::from_value::<Vec<Option<String>>>(resp.result) {
                Ok(files) => {
                    let _ = evt.send(UnitsyncEvent::GameFiles { files });
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::Error {
                        op: "game_files".into(),
                        message: format!("invalid response: {e}"),
                    });
                }
            }
        }
        WorkerOp::UnitBrowser { game, .. } => {
            match serde_json::from_value::<Vec<UnitInfo>>(resp.result) {
                Ok(units) => {
                    let _ = evt.send(UnitsyncEvent::Units {
                        game: game.clone(),
                        units,
                    });
                }
                Err(e) => {
                    let _ = evt.send(UnitsyncEvent::Error {
                        op: "unit_browser".into(),
                        message: format!("invalid response: {e}"),
                    });
                }
            }
        }
        WorkerOp::RefreshMap { .. } => match serde_json::from_value::<MapEntry>(resp.result) {
            Ok(entry) => {
                let _ = evt.send(UnitsyncEvent::RefreshedMap(entry));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "refresh_map".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
        WorkerOp::RefreshGame { .. } => match serde_json::from_value::<GameEntry>(resp.result) {
            Ok(entry) => {
                let _ = evt.send(UnitsyncEvent::RefreshedGame(entry));
            }
            Err(e) => {
                let _ = evt.send(UnitsyncEvent::Error {
                    op: "refresh_game".into(),
                    message: format!("invalid response: {e}"),
                });
            }
        },
    }
    let _ = tx;
}

fn op_name(op: &WorkerOp) -> &'static str {
    match op {
        WorkerOp::Load { .. } => "load",
        WorkerOp::Unload => "unload",
        WorkerOp::Ping => "ping",
        WorkerOp::ListMaps => "list_maps",
        WorkerOp::ListGames => "list_games",
        WorkerOp::MapInfo { .. } => "map_info",
        WorkerOp::MapPreview { .. } => "map_preview",
        WorkerOp::MapLayer { .. } => "map_layer",
        WorkerOp::GameInfo { .. } => "game_info",
        WorkerOp::ListSides { .. } => "list_sides",
        WorkerOp::ListSidePictures { .. } => "list_side_pictures",
        WorkerOp::ListSkirmishAIs { .. } => "list_skirmish_ais",
        WorkerOp::UnitBrowser { .. } => "unit_browser",
        WorkerOp::UnitModel { .. } => "unit_model",
        WorkerOp::GameFiles { .. } => "game_files",
        WorkerOp::RefreshMap { .. } => "refresh_map",
        WorkerOp::RefreshGame { .. } => "refresh_game",
    }
}

}

#[cfg(not(target_arch = "wasm32"))]
pub use native_client::UnitsyncClient;

#[cfg(target_arch = "wasm32")]
mod wasm_client {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::{UnitsyncEvent, WorkerOp};

    thread_local! {
        static INBOX: RefCell<VecDeque<UnitsyncEvent>> = const { RefCell::new(VecDeque::new()) };
    }

    #[derive(Clone)]
    pub struct UnitsyncClient;

    fn poll_events() {
        for msg in lobby_web_bridge::poll_matching(&["unitsync_event"]) {
            if let Some(ev_val) = msg.get("event") {
                if let Ok(ev) = serde_json::from_value::<UnitsyncEvent>(ev_val.clone()) {
                    INBOX.with(|q| q.borrow_mut().push_back(ev));
                }
            }
        }
    }

    impl UnitsyncClient {
        pub fn spawn() -> Self {
            lobby_web_bridge::init();
            Self
        }
        pub fn spawn_with_wake(_wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Self {
            Self::spawn()
        }
        fn send_op(&self, op: WorkerOp) {
            if let Ok(op_val) = serde_json::to_value(&op) {
                lobby_web_bridge::send(serde_json::json!({
                    "kind": "unitsync_op",
                    "worker_op": op_val,
                }));
            }
        }
        pub fn load(&self, path: impl Into<String>) {
            // The extension/native host handles choosing the engine library;
            // forward the path for display/debugging compatibility.
            self.send_op(WorkerOp::Load { path: path.into() });
        }
        pub fn unload(&self) { self.send_op(WorkerOp::Unload); }
        pub fn shutdown(&self) {}
        pub fn ping(&self) { self.send_op(WorkerOp::Ping); }
        pub fn list_maps(&self) { self.send_op(WorkerOp::ListMaps); }
        pub fn list_games(&self) { self.send_op(WorkerOp::ListGames); }
        pub fn map_info(&self, name: impl Into<String>) {
            self.send_op(WorkerOp::MapInfo { name: name.into() });
        }
        pub fn map_preview(&self, name: impl Into<String>, mip_level: Option<i32>) {
            self.send_op(WorkerOp::MapPreview { name: name.into(), mip_level });
        }
        pub fn map_layer(&self, name: impl Into<String>, kind: impl Into<String>) {
            self.send_op(WorkerOp::MapLayer { name: name.into(), kind: kind.into() });
        }
        pub fn game_info(&self, name: impl Into<String>) {
            self.send_op(WorkerOp::GameInfo { name: name.into() });
        }
        pub fn list_sides(&self, game: impl Into<String>) {
            self.send_op(WorkerOp::ListSides { game: game.into() });
        }
        pub fn list_side_pictures(&self, game: impl Into<String>) {
            self.send_op(WorkerOp::ListSidePictures { game: game.into() });
        }
        pub fn list_skirmish_ais(&self, game: impl Into<String>) {
            self.send_op(WorkerOp::ListSkirmishAIs { game: game.into() });
        }
        pub fn refresh_map(&self, name: impl Into<String>) {
            self.send_op(WorkerOp::RefreshMap { name: name.into() });
        }
        pub fn unit_browser(
            &self,
            game: impl Into<String>,
            archive: impl Into<String>,
            cache_dir: impl Into<String>,
        ) {
            self.send_op(WorkerOp::UnitBrowser {
                game: game.into(),
                archive: archive.into(),
                cache_dir: cache_dir.into(),
            });
        }
        pub fn unit_model(
            &self,
            game: impl Into<String>,
            unit: impl Into<String>,
            objectname: impl Into<String>,
        ) {
            self.send_op(WorkerOp::UnitModel {
                game: game.into(),
                unit: unit.into(),
                objectname: objectname.into(),
            });
        }
        pub fn game_files(&self, game: impl Into<String>, paths: Vec<String>) {
            self.send_op(WorkerOp::GameFiles {
                game: game.into(),
                paths,
            });
        }
        pub fn refresh_game(&self, name: impl Into<String>) {
            self.send_op(WorkerOp::RefreshGame { name: name.into() });
        }
        pub fn try_recv(&self) -> Result<UnitsyncEvent, crossbeam_channel::TryRecvError> {
            poll_events();
            INBOX.with(|q| q.borrow_mut().pop_front().ok_or(crossbeam_channel::TryRecvError::Empty))
        }
        pub fn drain(&self) -> Vec<UnitsyncEvent> {
            poll_events();
            INBOX.with(|q| q.borrow_mut().drain(..).collect())
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm_client::UnitsyncClient;
