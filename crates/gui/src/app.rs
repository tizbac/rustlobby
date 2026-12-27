// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use crossbeam_channel::{unbounded, Receiver};
use eframe::egui::{self, Color32, RichText};
use lobby_core::{
    build_start_script, spawn_detached, write_script, ClientCommand, ConnectionState, LaunchSpec,
    LobbyClient, LobbyState, NetEvent,
};
use lobby_downloader::{RapidPackage, SpringFilesResult};
use lobby_protocol::{LobbyProtocol, SpringProtocol};
use lobby_unitsync::{
    discover_engines, EngineInfo, GameEntry, GameInfo, MapEntry, MapInfo, MapPreview, UnitInfo,
    UnitsyncClient, UnitsyncEvent,
};
use base64::Engine as _;

use crate::settings::{self, AppSettings};
use crate::util::{default_spring_root, setup_style, WakeFn, WakeSender};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Chat,
    Battles,
    BattleRoom,
    Downloads,
    Unitsync,
    Local,
    Console,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalTab {
    #[default]
    Maps,
    Games,
    Replays,
    TechTree,
}

/// State for the local map/game browsers and single-player launcher.
pub struct LocalBrowserUi {
    pub tab: LocalTab,
    pub game: String,
    pub engine: String,
    pub map_selected: Option<String>,
    pub map_filter: String,
    pub map_infos: HashMap<String, MapInfo>,
    pub unit_filter: String,
    pub unit_selected: Option<String>,
    pub units: Vec<UnitInfo>,
    pub units_game: String,
    pub units_loading: bool,
    pub units_error: Option<String>,
    pub unit_progress: Option<(usize, usize)>,
    pub unit_icons: HashMap<String, egui::TextureHandle>,
    pub replays: Vec<lobby_downloader::replays::ReplayInfo>,
    pub replays_scanning: bool,
    pub replay_scan_rx: Option<Receiver<Vec<lobby_downloader::replays::ReplayInfo>>>,
    /// Pan/zoom state of the tech tree canvas (graph-space offset + scale).
    pub tech_pan: (f32, f32),
    pub tech_zoom: f32,
    pub tech_hover: Option<String>,
    pub tech_fitted: bool,
    /// Selected faction tab of the tech tree ("" = first available).
    pub tech_faction: String,
    /// Tech tree layout: false = rank columns left-to-right, true = rank rows
    /// top-down.
    pub tech_vertical: bool,
    /// 3D unit model viewer state.
    pub model_unit: Option<String>,
    pub model: Option<lobby_unitsync::model3do::Mesh3d>,
    pub model_atlas: Option<crate::model_view::Atlas>,
    pub model_loading: bool,
    pub model_error: Option<String>,
    pub model_yaw: f32,
    pub model_pitch: f32,
    pub model_zoom: f32,
    pub model_req: Vec<(String, String)>,
    pub sides: Vec<String>,
    /// Game for which `sides` was requested (independent of the unit browser).
    pub sides_game: String,
    /// Single-player AI skirmish bots (empty = plain sandbox game).
    pub bots: Vec<lobby_core::LocalBot>,
    /// Skirmish AIs reported by UnitSync for `skirmish_ais_game`.
    pub skirmish_ais: Vec<lobby_unitsync::SkirmishAIInfo>,
    pub skirmish_ais_game: String,
    pub skirmish_ais_loading: bool,
    pub skirmish_ais_error: Option<String>,
}

impl Default for LocalBrowserUi {
    fn default() -> Self {
        Self {
            tab: LocalTab::Maps,
            game: String::new(),
            engine: String::new(),
            map_selected: None,
            map_filter: String::new(),
            map_infos: HashMap::new(),
            unit_filter: String::new(),
            unit_selected: None,
            units: Vec::new(),
            units_game: String::new(),
            units_loading: false,
            units_error: None,
            unit_progress: None,
            unit_icons: HashMap::new(),
            replays: Vec::new(),
            replays_scanning: false,
            replay_scan_rx: None,
            tech_pan: (0.0, 0.0),
            tech_zoom: 1.0,
            tech_hover: None,
            tech_fitted: false,
            tech_faction: String::new(),
            tech_vertical: false,
            model_unit: None,
            model: None,
            model_atlas: None,
            model_loading: false,
            model_error: None,
            model_yaw: 0.6,
            model_pitch: 0.5,
            model_zoom: 1.0,
            model_req: Vec::new(),
            sides: Vec::new(),
            sides_game: String::new(),
            bots: Vec::new(),
            skirmish_ais: Vec::new(),
            skirmish_ais_game: String::new(),
            skirmish_ais_loading: false,
            skirmish_ais_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChatTab {
    Server,
    Channel(String),
    Private(String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum SearchItem {
    Http(SpringFilesResult),
    Rapid(RapidPackage),
}

pub enum SearchMsg {
    Done {
        token: u64,
        result: Result<Vec<SearchItem>, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchCategory {
    SpringFilesMap,
    SpringFilesGame,
    SpringFilesEngine,
    Rapid,
}

impl SearchCategory {
    pub fn label(self) -> &'static str {
        match self {
            SearchCategory::SpringFilesMap => "SpringFiles: Map",
            SearchCategory::SpringFilesGame => "SpringFiles: Game",
            SearchCategory::SpringFilesEngine => "SpringFiles: Engine",
            SearchCategory::Rapid => "Rapid packages",
        }
    }
}

pub struct SearchUi {
    pub query: String,
    pub category: SearchCategory,
    pub results: Vec<SearchItem>,
    pub searching: bool,
    pub error: Option<String>,
    pub rx: Option<Receiver<SearchMsg>>,
    pub token: u64,
}

impl Default for SearchUi {
    fn default() -> Self {
        Self {
            query: String::new(),
            category: SearchCategory::SpringFilesMap,
            results: Vec::new(),
            searching: false,
            error: None,
            rx: None,
            token: 0,
        }
    }
}

pub enum DownloadMsg {
    Progress {
        id: u64,
        bytes: u64,
        total: Option<u64>,
    },
    Finished {
        id: u64,
        message: String,
        refresh_unitsync: bool,
        refresh_engines: bool,
        refresh_map: Option<String>,
        refresh_game: Option<String>,
    },
    Failed {
        id: u64,
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    Done,
    Failed,
}

pub struct DownloadJob {
    pub id: u64,
    pub label: String,
    pub bytes: u64,
    pub total: Option<u64>,
    pub state: JobState,
    pub message: String,
    pub cancel: Arc<AtomicBool>,
    pub resource_key: Option<String>,
}

pub struct DownloadsUi {
    pub root: String,
    pub search: SearchUi,
    pub jobs: Vec<DownloadJob>,
    pub next_job_id: u64,
    pub event_tx: WakeSender<DownloadMsg>,
    pub event_rx: Receiver<DownloadMsg>,
    pub direct_url: String,
    pub direct_filename: String,
    pub direct_category: SearchCategory,
}

impl DownloadsUi {
    pub fn new(root: String, wake: WakeFn) -> Self {
        let (event_tx, event_rx) = unbounded();
        Self {
            root,
            search: SearchUi::default(),
            jobs: Vec::new(),
            next_job_id: 1,
            event_tx: WakeSender::new(event_tx, wake),
            event_rx,
            direct_url: String::new(),
            direct_filename: String::new(),
            direct_category: SearchCategory::SpringFilesMap,
        }
    }
}

#[derive(Default)]
pub struct BattleListUi {
    pub filter: String,
    pub join_password: String,
    pub selected_battle: Option<i32>,
}

pub struct HostBattleForm {
    pub open: bool,
    pub title: String,
    pub map_name: String,
    pub map_hash: String,
    pub map_filter: String,
    pub mod_name: String,
    pub mod_hash: String,
    pub mod_filter: String,
    pub engine_name: String,
    pub engine_version: String,
    pub port: String,
    pub max_players: String,
    pub password: String,
    pub nat_type: String,
    pub rank: String,
}

impl Default for HostBattleForm {
    fn default() -> Self {
        Self {
            open: false,
            title: String::new(),
            map_name: String::new(),
            map_hash: String::new(),
            map_filter: String::new(),
            mod_name: String::new(),
            mod_hash: String::new(),
            mod_filter: String::new(),
            engine_name: "spring".into(),
            engine_version: String::new(),
            port: "8452".into(),
            max_players: "8".into(),
            password: String::new(),
            nat_type: "0".into(),
            rank: "0".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapPreviewTab {
    Map,
    Height,
    Metal,
    Preview3D,
}

impl MapPreviewTab {
    pub fn label(self) -> &'static str {
        match self {
            MapPreviewTab::Map => "Map",
            MapPreviewTab::Height => "Height",
            MapPreviewTab::Metal => "Metal",
            MapPreviewTab::Preview3D => "3D",
        }
    }
}

pub struct BattleRoomUi {
    pub script_key: String,
    pub script_value: String,
    pub rect_ally: u8,
    pub rect_left: u32,
    pub rect_top: u32,
    pub rect_right: u32,
    pub rect_bottom: u32,
    pub bot_name: String,
    pub bot_ai: String,
    pub bot_ally: u8,
    pub bot_team: u8,
    pub bot_color_idx: usize,
    pub chat_input: String,
    pub map_query: String,
    pub preview_tab: MapPreviewTab,
    pub terrain_yaw: f32,
    pub terrain_pitch: f32,
    pub terrain_zoom: f32,
    pub startrect_drag: Option<(f32, f32)>,
    pub add_bot_open: bool,
    pub focus_chat_input: bool,
}

impl Default for BattleRoomUi {
    fn default() -> Self {
        Self {
            script_key: String::new(),
            script_value: String::new(),
            rect_ally: 0,
            rect_left: 0,
            rect_top: 0,
            rect_right: 100,
            rect_bottom: 100,
            bot_name: "AI 1".into(),
            bot_ai: "NullAI|0.1".into(),
            bot_ally: 1,
            bot_team: 1,
            bot_color_idx: 1,
            chat_input: String::new(),
            map_query: String::new(),
            preview_tab: MapPreviewTab::Map,
            terrain_yaw: 0.6,
            terrain_pitch: 0.75,
            terrain_zoom: 1.0,
            startrect_drag: None,
            add_bot_open: false,
            focus_chat_input: false,
        }
    }
}

#[derive(Default)]
pub struct ChatUi {
    pub tabs: Vec<ChatTab>,
    pub active: Option<ChatTab>,
    pub input: String,
    pub show_irc_colors: bool,
    pub user_filter: String,
    pub join_channel: String,
    pub unread: HashMap<ChatTab, u32>,
    pub input_history: Vec<String>,
    pub last_pm_event: u64,
    pub focus_input: bool,
}

pub struct UnitsyncUi {
    pub path: String,
    pub status: String,
    pub loaded: bool,
    pub loading: bool,
    pub version: String,
    pub data_dir: String,
    pub maps: Vec<MapEntry>,
    pub games: Vec<GameEntry>,
    pub map_filter: String,
    pub game_filter: String,
    pub selected_map: Option<MapInfo>,
    pub selected_game: Option<GameInfo>,
    pub engines: Vec<EngineInfo>,
    pub engine_scan_rx: Option<Receiver<Vec<EngineInfo>>>,
    pub scanning_engines: bool,
    pub active_engine_dir: Option<String>,
    pub auto_load_unitsync: bool,
    /// Archive scan / cache problems reported by UnitSync during the last load.
    pub scan_warnings: Vec<String>,
}

impl Default for UnitsyncUi {
    fn default() -> Self {
        Self {
            path: String::new(),
            status: "No unitsync loaded".into(),
            loaded: false,
            loading: false,
            version: String::new(),
            data_dir: String::new(),
            maps: Vec::new(),
            games: Vec::new(),
            map_filter: String::new(),
            game_filter: String::new(),
            selected_map: None,
            selected_game: None,
            engines: Vec::new(),
            engine_scan_rx: None,
            scanning_engines: false,
            active_engine_dir: None,
            auto_load_unitsync: true,
            scan_warnings: Vec::new(),
        }
    }
}

pub enum GameExitMsg {
    Exited {
        pid: u32,
        code: Option<i32>,
        success: bool,
    },
    WaitError {
        pid: u32,
        error: String,
    },
}

#[derive(Clone)]
pub struct MapPreviewTex {
    pub texture: egui::TextureHandle,
    /// width / height of the actual map (1.0 for square/unknown).
    pub aspect: f32,
}

pub fn map_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn rank_name(rank: u8) -> &'static str {
    match rank {
        0 => "Newbie",
        1 => "Beginner",
        2 => "Average",
        3 => "Above average",
        4 => "Experienced",
        5 => "Highly experienced",
        6 => "Veteran",
        7 => "Badly needs to get laid",
        _ => "Unknown",
    }
}

impl LobbyApp {
    pub fn rank_texture(&mut self, ctx: &egui::Context, rank: u8) -> egui::TextureHandle {
        let key = if rank <= 7 { rank } else { 8 };
        if let Some(tex) = self.rank_textures.get(&key) {
            return tex.clone();
        }
        let bytes: &[u8] = match key {
            0 => include_bytes!("../assets/ranks/rank0.png"),
            1 => include_bytes!("../assets/ranks/rank1.png"),
            2 => include_bytes!("../assets/ranks/rank2.png"),
            3 => include_bytes!("../assets/ranks/rank3.png"),
            4 => include_bytes!("../assets/ranks/rank4.png"),
            5 => include_bytes!("../assets/ranks/rank5.png"),
            6 => include_bytes!("../assets/ranks/rank6.png"),
            7 => include_bytes!("../assets/ranks/rank7.png"),
            _ => include_bytes!("../assets/ranks/unknown.png"),
        };
        let img = image::load_from_memory(bytes)
            .expect("embedded rank icon")
            .to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        );
        let tex = ctx.load_texture(
            format!("rank_icon_{key}"),
            color,
            egui::TextureOptions::LINEAR,
        );
        self.rank_textures.insert(key, tex.clone());
        tex
    }

    pub fn flag_texture(&mut self, ctx: &egui::Context, country: &str) -> egui::TextureHandle {
        let code = country.trim().to_ascii_uppercase();
        let key = if crate::flags::flag_known(&code) {
            code
        } else {
            "unknown".to_string()
        };
        if let Some(tex) = self.flag_textures.get(&key) {
            return tex.clone();
        }
        let bytes = crate::flags::flag_png(&key);
        let img = image::load_from_memory(bytes)
            .expect("embedded flag icon")
            .to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        );
        let tex = ctx.load_texture(
            format!("flag_icon_{key}"),
            color,
            egui::TextureOptions::LINEAR,
        );
        self.flag_textures.insert(key, tex.clone());
        tex
    }

    pub fn country_tooltip(country: &str) -> String {
        let code = country.trim().to_ascii_uppercase();
        if code.is_empty() {
            "Unknown country".to_string()
        } else {
            format!("{} ({})", crate::flags::country_name(&code), code)
        }
    }

    /// Fraction downloaded (0..=1) for a currently running map download, if any.
    pub fn map_download_progress(&self, map_name: &str) -> Option<f32> {
        let key = format!("map:{}", map_key(map_name));
        let job = self.downloads.jobs.iter().rev().find(|j| {
            j.resource_key.as_deref() == Some(key.as_str()) && j.state == crate::app::JobState::Running
        })?;
        Some(
            job.total
                .filter(|t| *t > 0)
                .map(|t| (job.bytes as f32 / t as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0),
        )
    }
}

#[derive(Clone)]
pub struct HeightmapRaw {
    pub width: u32,
    pub height: u32,
    /// Raw little-endian u16 height samples.
    pub values: Vec<u16>,
    pub min_height: f32,
    pub max_height: f32,
    /// Map world size in Spring height units (0 if unknown).
    pub map_width: u32,
    pub map_height: u32,
}

pub struct LobbyApp {
    pub protocol: Arc<dyn LobbyProtocol>,
    pub client: LobbyClient,
    pub state: LobbyState,
    pub unitsync: UnitsyncClient,
    pub main_tab: MainTab,

    pub login_host: String,
    pub login_port: String,
    pub login_user: String,
    pub login_pass: String,
    pub register_mode: bool,
    pub register_email: String,

    pub chat: ChatUi,
    pub battle_list: BattleListUi,
    pub host_form: HostBattleForm,
    pub battle_room: BattleRoomUi,
    pub downloads: DownloadsUi,
    pub usync: UnitsyncUi,
    pub local: LocalBrowserUi,
    pub console_filter: String,

    pub agreement_code: String,
    pub last_ping_at: Instant,
    pub pending_switch_to_battle: bool,
    pub toast: Option<(String, Instant)>,
    pub pending_host_map: Option<String>,
    pub pending_host_game: Option<String>,
    pub pending_battle_map: Option<String>,
    pub battle_sides: Vec<String>,
    pub battle_sides_game: Option<String>,
    pub battle_side_pictures: HashMap<String, egui::TextureHandle>,
    pub game_event_tx: WakeSender<GameExitMsg>,
    pub game_event_rx: Receiver<GameExitMsg>,
    pub game_pid: Option<u32>,
    /// Wakes the native egui event loop from background threads.
    pub wake: WakeFn,

    pub save_credentials: bool,
    pub credential_message: Option<String>,
    pub map_previews: HashMap<String, MapPreviewTex>,
    pub map_preview_requested: HashSet<String>,
    pub map_preview_pending: VecDeque<String>,
    pub map_preview_failed: HashSet<String>,
    pub map_layers: HashMap<(String, String), MapPreviewTex>,
    pub map_layers_requested: HashSet<(String, String)>,
    pub map_layers_pending: VecDeque<(String, String)>,
    pub map_layers_failed: HashSet<(String, String)>,
    pub map_height_raw: HashMap<String, HeightmapRaw>,
    pub auto_download_started: HashSet<String>,
    pub resource_downloads_running: HashSet<String>,
    pub content_dir_prompt_open: bool,
    pub content_dir_draft: String,
    pub content_dir_error: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub control: Option<crate::control::ControlServer>,
    pub rank_textures: HashMap<u8, egui::TextureHandle>,
    pub flag_textures: HashMap<String, egui::TextureHandle>,
    pub last_ring_event: u64,
    pub battle_sync_key: Option<(i32, String, String)>,
    pub battle_sync_engine_for: Option<String>,
    pub battle_map_checksum_ok: Option<bool>,
    pub autostart_game: bool,
    pub auto_launch_done: bool,
    pub last_good_unitsync_path: Option<String>,
    /// Low-disk warning for the temp/UnitSync scratch directory.
    pub low_disk_warning: Option<String>,
    pub last_disk_check: Option<Instant>,
}

impl LobbyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        let wake_ctx = cc.egui_ctx.clone();
        let wake: WakeFn = Arc::new(move || wake_ctx.request_repaint());
        let protocol: Arc<dyn LobbyProtocol> = Arc::new(SpringProtocol::new());
        let client = LobbyClient::new_with_wake(protocol.clone(), wake.clone());
        let state = LobbyState::new();
        let unitsync = UnitsyncClient::spawn_with_wake(wake.clone());
        let saved = AppSettings::load();
        let root = if saved.spring_root.trim().is_empty() {
            default_spring_root()
        } else {
            PathBuf::from(saved.spring_root.trim())
        };
        let mut usync = UnitsyncUi::default();
        if !saved.unitsync_path.trim().is_empty() {
            usync.path = saved.unitsync_path.trim().to_string();
            usync.auto_load_unitsync = false;
        }
        if let Ok(path) = std::env::var("RUSTLOBBY_UNITSYNC_PATH") {
            usync.path = path;
            usync.auto_load_unitsync = false;
        }
        let mut chat = ChatUi::default();
        chat.show_irc_colors = saved.show_irc_colors;
        chat.tabs.push(ChatTab::Server);
        chat.active = Some(ChatTab::Server);
        let mut state = state;
        state.auto_accept_join_requests = saved.auto_accept_join_requests;
        state.join_battle_as_player = saved.join_battle_as_player;
        let (game_event_tx_raw, game_event_rx) = unbounded();
        let game_event_tx = WakeSender::new(game_event_tx_raw, wake.clone());
        let mut app = Self {
            protocol,
            client,
            state,
            unitsync,
            main_tab: MainTab::Chat,
            login_host: if saved.server_host.trim().is_empty() {
                "lobby.springrts.com".into()
            } else {
                saved.server_host.clone()
            },
            login_port: if saved.server_port.trim().is_empty() {
                "8200".into()
            } else {
                saved.server_port.clone()
            },
            login_user: saved.username.clone(),
            login_pass: String::new(),
            register_mode: false,
            register_email: saved.email.clone(),
            chat,
            battle_list: BattleListUi::default(),
            host_form: HostBattleForm::default(),
            battle_room: BattleRoomUi::default(),
            downloads: DownloadsUi::new(root.to_string_lossy().into_owned(), wake.clone()),
            usync,
            local: LocalBrowserUi::default(),
            console_filter: String::new(),
            agreement_code: String::new(),
            last_ping_at: Instant::now(),
            pending_switch_to_battle: false,
            toast: None,
            pending_host_map: None,
            pending_host_game: None,
            pending_battle_map: None,
            battle_sides: Vec::new(),
            battle_sides_game: None,
            battle_side_pictures: HashMap::new(),
            game_event_tx,
            game_event_rx,
            game_pid: None,
            wake,
            save_credentials: saved.save_credentials,
            credential_message: None,
            map_previews: HashMap::new(),
            map_preview_requested: HashSet::new(),
            map_preview_pending: VecDeque::new(),
            map_preview_failed: HashSet::new(),
            map_layers: HashMap::new(),
            map_layers_requested: HashSet::new(),
            map_layers_pending: VecDeque::new(),
            map_layers_failed: HashSet::new(),
            map_height_raw: HashMap::new(),
            auto_download_started: HashSet::new(),
            resource_downloads_running: HashSet::new(),
            content_dir_prompt_open: saved.spring_root.trim().is_empty(),
            content_dir_draft: root.to_string_lossy().into_owned(),
            content_dir_error: None,
            #[cfg(not(target_arch = "wasm32"))]
            control: crate::control::ControlServer::maybe_start(),
            rank_textures: HashMap::new(),
            flag_textures: HashMap::new(),
            last_ring_event: 0,
            battle_sync_key: None,
            battle_sync_engine_for: None,
            battle_map_checksum_ok: None,
            autostart_game: saved.autostart_game,
            auto_launch_done: false,
            last_good_unitsync_path: None,
            low_disk_warning: None,
            last_disk_check: None,
        };
        if app.save_credentials && !app.login_user.trim().is_empty() {
            match settings::keyring_load(&app.login_host, &app.login_port, app.login_user.trim()) {
                Ok(pw) => {
                    app.login_pass = pw;
                    app.credential_message = Some("Credentials loaded from system keyring".into());
                }
                Err(e) => {
                    app.credential_message = Some(e);
                }
            }
        }
        app.start_engine_scan();
        #[cfg(target_arch = "wasm32")]
        {
            // Ask the extension whether the native host is installed so the
            // page can degrade gracefully instead of hanging.
            lobby_web_bridge::send(serde_json::json!({"kind": "bridge_probe"}));
        }
        if app.usync.path.is_empty() {
            // Try common locations immediately; engine scan will refine later.
            for candidate in [
                "/usr/lib/spring/libunitsync.so",
                "/usr/share/games/spring/libunitsync.so",
            ] {
                if std::path::Path::new(candidate).is_file() {
                    app.usync.path = candidate.into();
                    break;
                }
            }
        }
        if !app.usync.path.is_empty() {
            app.load_unitsync(app.usync.path.clone());
            app.usync.auto_load_unitsync = false;
        }
        app
    }

    pub fn save_settings(&mut self) -> Result<(), String> {
        let settings = AppSettings {
            server_host: self.login_host.trim().to_string(),
            server_port: self.login_port.trim().to_string(),
            username: self.login_user.trim().to_string(),
            email: self.register_email.trim().to_string(),
            save_credentials: self.save_credentials,
            spring_root: self.downloads.root.clone(),
            unitsync_path: self.usync.path.clone(),
            show_irc_colors: self.chat.show_irc_colors,
            auto_accept_join_requests: self.state.auto_accept_join_requests,
            join_battle_as_player: self.state.join_battle_as_player,
            autostart_game: self.autostart_game,
        };
        let mut result = settings.save();
        let username = self.login_user.trim().to_string();
        if !username.is_empty() && !self.login_host.trim().is_empty() {
            if self.save_credentials {
                if !self.login_pass.is_empty() {
                    if let Err(e) = settings::keyring_save(
                        self.login_host.trim(),
                        self.login_port.trim(),
                        &username,
                        &self.login_pass,
                    ) {
                        if result.is_ok() {
                            result = Err(e);
                        }
                    }
                }
            } else if let Err(e) = settings::keyring_delete(
                self.login_host.trim(),
                self.login_port.trim(),
                &username,
            ) {
                self.state.log_console(format!("keyring delete: {e}"));
            }
        }
        result
    }

    /// False on wasm when the native host bridge is unavailable.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn native_ok(&self) -> bool {
        true
    }
    #[cfg(target_arch = "wasm32")]
    pub fn native_ok(&self) -> bool {
        self.client.native_available()
    }

    /// Shown instead of native-host-dependent tabs when the bridge is absent.
    pub fn native_required_notice(&mut self, ui: &mut egui::Ui) {
        ui.heading("Native host not installed");
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(RichText::new(
                "The RustLobby native host (or a lobby relay) is required for game data, \
                 downloads and game launching. Without it the web app cannot load UnitSync, \
                 download maps/games/engines or start Spring.\n\n\
                 Install the native host from the extension's native-host folder, or reload \
                 the page after installing it.",
            ))
            .wrap(),
        );
        ui.add_space(8.0);
        if ui.button("Re-check").clicked() {
            #[cfg(target_arch = "wasm32")]
            lobby_web_bridge::send(serde_json::json!({"kind": "bridge_probe"}));
        }
    }

    pub fn open_content_dir_prompt(&mut self) {
        self.content_dir_draft = self.downloads.root.clone();
        self.content_dir_error = None;
        self.content_dir_prompt_open = true;
    }

    /// Set the user's Spring content directory (maps/games/engines), creating
    /// it when necessary. This is asked on first launch for new installations.
    pub fn choose_content_dir(&mut self, raw: &str) {
        let input = raw.trim();
        if input.is_empty() {
            self.content_dir_error = Some("Enter a directory path first".into());
            return;
        }
        let mut root = PathBuf::from(input);
        if input == "~" {
            if let Ok(home) = std::env::var("HOME") {
                root = PathBuf::from(home);
            }
        } else if let Some(rest) = input.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                root = PathBuf::from(home).join(rest);
            }
        }
        if root.as_os_str().is_empty() {
            self.content_dir_error = Some("Enter a directory path first".into());
            return;
        }
        if root.is_relative() {
            self.content_dir_error = Some(
                "Enter an absolute path (for example ~/.spring or a full Windows path)".into(),
            );
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&root) {
            self.content_dir_error = Some(format!("Could not create {root:?}: {e}"));
            return;
        }
        self.downloads.root = root.to_string_lossy().into_owned();
        self.content_dir_draft = self.downloads.root.clone();
        self.content_dir_error = None;
        self.content_dir_prompt_open = false;
        self.clear_map_caches();
        self.usync.engines.clear();
        self.usync.version.clear();
        self.usync.data_dir.clear();
        self.usync.selected_map = None;
        self.usync.selected_game = None;
        self.usync.loaded = false;
        self.usync.loading = false;
        self.usync.path.clear();
        self.usync.auto_load_unitsync = true;
        self.usync.status = "Scanning for installed engines...".into();
        self.state
            .log_console(format!("game files directory: {}", self.downloads.root));
        self.show_toast(format!("Game files directory: {}", self.downloads.root));
        if let Err(e) = self.save_settings() {
            self.state.log_console(format!("could not save content directory: {e}"));
        }
        self.start_engine_scan();
    }

    /// Show a call-to-action when the content directory contains no Spring
    /// engine. Returns true when the user requested a latest-engine download.
    pub fn show_install_latest_engine_ui(&mut self, ui: &mut egui::Ui) -> bool {
        if self.usync.scanning_engines || !self.usync.engines.is_empty() {
            return false;
        }
        let mut requested = false;
        egui::Frame::NONE
            .fill(Color32::from_rgb(28, 34, 46))
            .corner_radius(5.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(RichText::new("Spring engine not installed").strong());
                ui.label(
                    RichText::new(format!(
                        "No engine was found in {}.\
                         \nDownload the latest available engine; it is extracted into \
                         {}/engine and loaded automatically.",
                        self.downloads.root, self.downloads.root
                    )),

                );
                ui.add_space(4.0);
                let running = self.resource_downloads_running.contains("engine:");
                if running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Downloading latest engine...");
                    });
                } else if ui
                    .add(egui::Button::new(RichText::new("Download latest engine").strong()))
                    .clicked()
                {
                    self.start_engine_download(String::new(), true);
                    requested = true;
                }
            });
        requested
    }

    pub fn on_save_credentials_toggled(&mut self) {
        match self.save_settings() {
            Ok(()) => {
                self.credential_message = Some(if self.save_credentials {
                    "Credentials saved in the system keyring".into()
                } else {
                    "Saved credentials removed from the system keyring".into()
                });
            }
            Err(e) => {
                self.credential_message = Some(format!("Could not use system keyring: {e}"));
                self.show_toast(format!("Keyring error: {e}"));
            }
        }
    }

    pub fn resolve_map_name(&self, name: &str) -> Option<String> {
        let key = map_key(name);
        if key.is_empty() {
            return None;
        }
        self.usync
            .maps
            .iter()
            .find(|m| map_key(&m.name) == key)
            .map(|m| m.name.clone())
    }

    pub fn request_map_preview(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || !self.usync.loaded {
            return;
        }
        let key = map_key(name);
        if self.map_previews.contains_key(&key)
            || self.map_preview_requested.contains(&key)
            || self.map_preview_failed.contains(&key)
        {
            return;
        }
        let Some(canonical) = self.resolve_map_name(name) else {
            self.map_preview_failed.insert(key);
            return;
        };
        self.map_preview_requested.insert(key.clone());
        self.map_preview_pending.push_back(key);
        self.unitsync.map_preview(canonical, Some(2));
    }

    pub fn request_map_layer(&mut self, name: &str, kind: &str) {
        let name = name.trim();
        if name.is_empty() || !self.usync.loaded {
            return;
        }
        let key = (map_key(name), kind.to_string());
        if self.map_layers.contains_key(&key)
            || self.map_layers_requested.contains(&key)
            || self.map_layers_failed.contains(&key)
        {
            return;
        }
        let Some(canonical) = self.resolve_map_name(name) else {
            self.map_layers_failed.insert(key);
            return;
        };
        self.map_layers_requested.insert(key.clone());
        self.map_layers_pending.push_back(key);
        self.unitsync.map_layer(canonical, kind.to_string());
    }

    pub fn map_layer_texture(&self, name: &str, kind: &str) -> Option<&MapPreviewTex> {
        self.map_layers.get(&(map_key(name), kind.to_string()))
    }

    pub fn map_height_raw(&self, name: &str) -> Option<&HeightmapRaw> {
        self.map_height_raw.get(&map_key(name))
    }

    pub fn map_preview_failed_for(&self, name: &str) -> bool {
        self.map_preview_failed.contains(&map_key(name))
    }

    pub fn clear_map_caches(&mut self) {
        self.map_previews.clear();
        self.map_preview_requested.clear();
        self.map_preview_pending.clear();
        self.map_preview_failed.clear();
        self.map_layers.clear();
        self.map_layers_requested.clear();
        self.map_layers_pending.clear();
        self.map_layers_failed.clear();
        self.map_height_raw.clear();
    }

    pub fn map_preview(&self, name: &str) -> Option<&MapPreviewTex> {
        self.map_previews.get(&map_key(name))
    }

    /// Check free space in the temp directory used by UnitSync/archives.
    /// Runs at startup and every 30s; warns once on transition below 1 GiB.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn check_disk_space(&mut self) {
        let due = self
            .last_disk_check
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30));
        if !due {
            return;
        }
        self.last_disk_check = Some(Instant::now());
        self.refresh_disk_warning();
    }

    pub fn refresh_disk_warning(&mut self) {
        #[cfg(unix)]
        {
            const MIN_FREE: u64 = 1024 * 1024 * 1024;
            let dir = std::env::temp_dir();
            let free = crate::util::free_space_bytes(&dir);
            let warning = free
                .filter(|free| *free < MIN_FREE)
                .map(|free| {
                    format!(
                        "Low disk space: {} free in {} — UnitSync/archive extraction needs at least 1.0 GiB of scratch space; free up space or point TMPDIR elsewhere",
                        crate::util::format_bytes(free),
                        dir.display()
                    )
                });
            if warning != self.low_disk_warning {
                if let Some(msg) = &warning {
                    self.state.log_console(msg.clone());
                    self.show_toast(msg.clone());
                } else if self.low_disk_warning.is_some() {
                    self.state.log_console(format!(
                        "Disk space in {} is back above 1.0 GiB",
                        dir.display()
                    ));
                }
                self.low_disk_warning = warning;
            }
        }
        #[cfg(not(unix))]
        {
            let _ = &self.low_disk_warning;
        }
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn start_engine_scan(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            self.usync.scanning_engines = true;
            lobby_web_bridge::send(serde_json::json!({
                "kind": "engines_scan",
                "root": self.downloads.root,
            }));
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
        let root = PathBuf::from(&self.downloads.root);
        let wake = self.wake.clone();
        let (tx, rx) = unbounded::<Vec<EngineInfo>>();
        std::thread::spawn(move || {
            let engines = discover_engines(&root);
            let _ = tx.send(engines);
            wake();
        });
        self.usync.engine_scan_rx = Some(rx);
        self.usync.scanning_engines = true;
        }
    }

    pub fn load_unitsync(&mut self, path: String) {
        if path.trim().is_empty() {
            self.usync.status = "Enter a path to libunitsync.so first".into();
            return;
        }
        self.usync.path = path.clone();
        self.usync.loading = true;
        self.usync.loaded = false;
        self.usync.status = format!("Loading {path} ...");
        // Keep the previous map/game list visible until the new engine's
        // UnitSync finishes loading; the Loaded event replaces it atomically.
        self.usync.selected_map = None;
        self.usync.selected_game = None;
        self.state.log_console(format!("unitsync worker: load {path}"));
        self.unitsync.load(path);
    }

    pub fn send_cmd(&mut self, cmd: ClientCommand) {
        if let Err(e) = self.client.send(cmd) {
            self.state.log_console(format!("send failed: {e}"));
            self.state.last_failed = Some(e.clone());
            self.show_toast(e);
        }
    }

    pub fn send_cmds(&mut self, cmds: Vec<ClientCommand>) {
        for cmd in cmds {
            self.send_cmd(cmd);
        }
    }

    fn handle_net_event(&mut self, ev: NetEvent) {
        match ev {
            NetEvent::Connected => {
                self.state.connection = ConnectionState::Connected;
                self.state.log_console("connected");
            }
            NetEvent::Outgoing(cmd) => {
                self.state.log_outgoing(self.protocol.as_ref(), &cmd);
                self.state.apply_outgoing_locally(&cmd);
                if matches!(cmd, ClientCommand::Ping { .. }) {
                    self.state.last_ping_sent = Some(Instant::now());
                    self.last_ping_at = Instant::now();
                }
            }
            NetEvent::IncomingRaw(line) => {
                self.state.log_incoming_raw(&line);
            }
            NetEvent::Message(msg) => {
                let registration_accepted =
                    matches!(msg, lobby_protocol::ServerMessage::RegistrationAccepted);
                let login_failed = matches!(
                    &msg,
                    lobby_protocol::ServerMessage::Denied { .. }
                        | lobby_protocol::ServerMessage::Redirect(_)
                );
                let replies = self.state.apply(msg);
                self.send_cmds(replies);
                if login_failed {
                    // Some servers keep the socket open after DENIED; close it
                    // so the user can retry login immediately.
                    self.client.disconnect(Some("Login failed".into()));
                }
                if registration_accepted && self.register_mode {
                    // Registration succeeded; log in next so the server sends
                    // the agreement (if any) and the normal login info.
                    self.register_mode = false;
                    let password = self.login_pass.clone();
                    let login = self.state.login_command(self.protocol.as_ref(), &password);
                    self.send_cmd(login);
                }
            }
            NetEvent::Disconnected(reason) => {
                self.client.clear_connection();
                self.state.connection = ConnectionState::Disconnected;
                let was_logged_in = self.state.logged_in;
                self.state.logged_in = false;
                self.state.login_complete = false;
                self.state.log_console(format!("disconnected: {reason}"));
                if !was_logged_in && self.state.login_error.is_none() {
                    self.state.login_error = Some(reason.clone());
                }
                self.show_toast(format!("Disconnected: {reason}"));
                self.chat.tabs.retain(|t| matches!(t, ChatTab::Server));
                self.chat.active = Some(ChatTab::Server);
                self.chat.unread.clear();
            }
            NetEvent::Error(e) => {
                self.state.log_console(format!("network error: {e}"));
                self.show_toast(e);
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn poll_wasm_bridge(&mut self) {
        for msg in lobby_web_bridge::poll_matching(&[
            "download_progress",
            "download_finished",
            "download_failed",
            "search_result",
            "engines_list",
            "game_launched",
        ]) {
            match msg.get("kind").and_then(|v| v.as_str()).unwrap_or("") {
                "download_progress" => {
                    if let (Some(id), Some(bytes)) = (
                        msg.get("id").and_then(|v| v.as_u64()),
                        msg.get("bytes").and_then(|v| v.as_u64()),
                    ) {
                        let total = msg.get("total").and_then(|v| v.as_u64());
                        self.handle_download_msg(DownloadMsg::Progress { id, bytes, total });
                    }
                }
                "download_finished" => {
                    if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                        let message = msg
                            .get("message")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let refresh_map = msg
                            .get("refresh_map")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let refresh_game = msg
                            .get("refresh_game")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let refresh_engines = msg
                            .get("refresh_engines")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        self.handle_download_msg(DownloadMsg::Finished {
                            id,
                            message,
                            refresh_unitsync: false,
                            refresh_engines,
                            refresh_map,
                            refresh_game,
                        });
                    }
                }
                "download_failed" => {
                    if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                        let error = msg
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or("download failed")
                            .to_string();
                        self.handle_download_msg(DownloadMsg::Failed { id, error });
                    }
                }
                "search_result" => {
                    if let Some(token) = msg.get("token").and_then(|v| v.as_u64()) {
                        if token == self.downloads.search.token {
                            self.downloads.search.searching = false;
                            self.downloads.search.rx = None;
                            if let Some(items) = msg.get("items") {
                                match serde_json::from_value::<Vec<SearchItem>>(items.clone()) {
                                    Ok(list) => {
                                        self.downloads.search.results = list;
                                        self.downloads.search.error = None;
                                    }
                                    Err(e) => {
                                        self.downloads.search.error = Some(format!(
                                            "invalid search response: {e}"
                                        ));
                                    }
                                }
                            } else {
                                self.downloads.search.error = msg
                                    .get("error")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string);
                            }
                        }
                    }
                }
                "engines_list" => {
                    if let Ok(engines) = serde_json::from_value::<
                        Vec<lobby_unitsync::EngineInfo>,
                    >(msg.get("engines").cloned().unwrap_or_default())
                    {
                        self.usync.engines = engines;
                        self.usync.scanning_engines = false;
                        if self.usync.auto_load_unitsync
                            && !self.usync.loaded
                            && !self.usync.loading
                        {
                            if let Some(engine) = self
                                .usync
                                .engines
                                .iter()
                                .find(|e| e.unitsync_path.is_some())
                                .cloned()
                            {
                                if let Some(path) = engine.unitsync_path {
                                    self.usync.active_engine_dir = Some(engine.directory);
                                    self.load_unitsync(path);
                                }
                            }
                        }
                    }
                }
                "game_launched" => {
                    let ok = msg.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    if ok {
                        let pid = msg.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        self.game_pid = Some(pid);
                        self.state.log_console(format!("game launched by native host (pid {pid})"));
                        self.show_toast(format!("Game started (pid {pid})"));
                        if self.state.logged_in {
                            let username = self.state.username.clone();
                            let mut st = self.state.my_status_bits();
                            st.ingame = true;
                            if let Some(u) = self.state.users.get_mut(&username) {
                                u.status.ingame = true;
                            }
                            self.send_cmd(ClientCommand::MyStatus { status: st });
                        }
                    } else {
                        self.game_pid = None;
                        let error = msg.get("error").and_then(|v| v.as_str()).unwrap_or("launch failed");
                        self.show_toast(format!("Failed to launch game: {error}"));
                    }
                }
                _ => {}
            }
        }
    }

    fn handle_unitsync_event(&mut self, ctx: &egui::Context, ev: UnitsyncEvent) {
        match ev {
            UnitsyncEvent::Loaded(data) => {
                if !self.usync.path.is_empty() && data.path != self.usync.path {
                    // Stale response from an earlier engine switch.
                    return;
                }
                // A worker restart can drop in-flight preview responses;
                // re-request anything that never arrived once the new map
                // list is known. Map previews are otherwise requested lazily
                // for the rows visible in the map browser.
                let stale: Vec<String> = self
                    .map_preview_requested
                    .iter()
                    .filter(|k| !self.map_previews.contains_key(*k))
                    .cloned()
                    .collect();
                self.last_good_unitsync_path = Some(data.path.clone());
                self.usync.loaded = true;
                self.usync.loading = false;
                self.usync.version = data.version.clone();
                self.usync.data_dir = data.writable_data_dir.clone();
                self.usync.scan_warnings = data.scan_warnings.clone();
                self.local.skirmish_ais_game.clear();
                self.local.skirmish_ais.clear();
                self.local.skirmish_ais_loading = false;
                self.local.skirmish_ais_error = None;
                self.local.sides_game.clear();
                if !self.usync.scan_warnings.is_empty() {
                    self.state.log_console(format!(
                        "unitsync reported {} archive scan problem(s):",
                        self.usync.scan_warnings.len()
                    ));
                    for w in &self.usync.scan_warnings {
                        self.state.log_console(format!("  {w}"));
                    }
                    self.show_toast(format!(
                        "Game data scan finished with {} problem(s) — see Maps & Games",
                        self.usync.scan_warnings.len()
                    ));
                }
                self.refresh_disk_warning();
                let mut seen = std::collections::HashSet::new();
                self.usync.maps = data
                    .maps
                    .into_iter()
                    .filter(|m| seen.insert(m.name.to_lowercase()))
                    .collect();
                self.usync.games = data.games;
                self.usync.status = format!(
                    "Loaded Spring {} — {} maps, {} games",
                    data.version,
                    self.usync.maps.len(),
                    self.usync.games.len()
                );
                self.usync.auto_load_unitsync = false;
                self.battle_sides.clear();
                self.battle_sides_game = None;
                self.battle_map_checksum_ok = None;
                for key in stale {
                    self.map_preview_requested.remove(&key);
                    self.map_preview_pending.retain(|k| *k != key);
                    if let Some(name) = self
                        .usync
                        .maps
                        .iter()
                        .find(|m| map_key(&m.name) == key)
                        .map(|m| m.name.clone())
                    {
                        self.request_map_preview(&name);
                    }
                }
                self.state.log_console(format!(
                    "unitsync loaded: {} ({})",
                    data.path, data.version
                ));
            }
            UnitsyncEvent::LoadFailed(e) => {
                self.usync.loading = false;
                self.state.log_console(format!("unitsync load failed: {e}"));
                if let Some(good) = self.last_good_unitsync_path.clone() {
                    if good != self.usync.path {
                        self.state.log_console(format!(
                            "reverting to previous UnitSync: {good}"
                        ));
                        self.load_unitsync(good);
                        return;
                    }
                }
                self.usync.loaded = false;
                self.usync.status = format!("Load failed: {e}");
                self.show_toast(format!("Failed to load game data: {e}"));
            }
            UnitsyncEvent::Maps(maps) => {
                let mut seen = std::collections::HashSet::new();
                self.usync.maps = maps
                    .into_iter()
                    .filter(|m| seen.insert(m.name.to_lowercase()))
                    .collect();
                self.usync.status = format!("Loaded {} maps", self.usync.maps.len());
            }
            UnitsyncEvent::Games(games) => {
                self.usync.games = games;
                self.usync.status = format!("Loaded {} games", self.usync.games.len());
            }
            UnitsyncEvent::MapInfo(info) => {
                self.local.map_infos.insert(info.name.clone(), info.clone());
                write_map_cache_info(&map_key(&info.name), &info);
                if let Some(entry) = self
                    .usync
                    .maps
                    .iter_mut()
                    .find(|m| m.name.eq_ignore_ascii_case(&info.name))
                {
                    entry.checksum = info.checksum;
                    entry.archive = info.archive.clone();
                }
                if self
                    .pending_host_map
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&info.name))
                    && self.host_form.open
                {
                    self.host_form.map_hash = (info.checksum as i32).to_string();
                    self.host_form.map_name = info.name.clone();
                    self.pending_host_map = None;
                }
                if self
                    .pending_battle_map
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&info.name))
                {
                    self.pending_battle_map = None;
                    if let Some(cb) = self.state.current_battle.clone() {
                        if cb.am_host {
                            let battle = self.state.battles.get(&cb.battle_id).cloned().unwrap_or_default();
                            self.send_cmd(ClientCommand::UpdateBattleInfo {
                                spectators: battle.spectators,
                                locked: battle.locked,
                                map_hash: info.checksum as i32,
                                map_name: info.name.clone(),
                            });
                        }
                    }
                }
                if let Some(battle) = self.state.current_battle_info().cloned() {
                    if map_key(&battle.map) == map_key(&info.name) {
                        if battle.map_hash != 0 {
                            self.battle_map_checksum_ok =
                                Some(info.checksum as i32 == battle.map_hash);
                        } else {
                            self.battle_map_checksum_ok = Some(true);
                        }
                    }
                }
                self.usync.selected_map = Some(info);
            }
            UnitsyncEvent::MapPreview(preview) => {
                let key = map_key(&preview.name);
                self.map_preview_requested.remove(&key);
                self.map_preview_pending.retain(|k| k != &key);
                if !preview.error.is_empty() {
                    // Map has no usable minimap: mark it so lists stop
                    // re-querying UnitSync for it.
                    self.map_preview_failed.insert(key);
                    self.state
                        .log_console(format!("map preview unavailable: {}", preview.error));
                    return;
                }
                match decode_map_preview(&preview) {
                    Ok(image) => {
                        let png = color_image_to_png(&image);
                        if !png.is_empty() {
                            write_map_cache_png("minimap", &key, &png);
                        }
                        let texture = ctx.load_texture(
                            format!("map_preview_{key}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        let aspect = if preview.map_width > 0 && preview.map_height > 0 {
                            preview.map_width as f32 / preview.map_height as f32
                        } else {
                            1.0
                        };
                        self.map_previews.insert(key, MapPreviewTex { texture, aspect });
                    }
                    Err(e) => {
                        self.map_preview_failed.insert(key);
                        self.state
                            .log_console(format!("map preview decode failed: {e}"));
                    }
                }
            }
            UnitsyncEvent::MapLayer(layer) => {
                let mkey = map_key(&layer.name);
                let key = (mkey.clone(), layer.kind.clone());
                self.map_layers_requested.remove(&key);
                self.map_layers_pending.retain(|k| k != &key);
                match decode_rgb565(&layer.rgb565_b64, layer.width, layer.height) {
                    Ok(image) => {
                        let png = if layer.kind == "metal" {
                            color_image_to_png(&image)
                        } else {
                            Vec::new()
                        };
                        let texture = ctx.load_texture(
                            format!("map_layer_{mkey}_{}", layer.kind),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        if !png.is_empty() {
                            write_map_cache_png("metal", &mkey, &png);
                        }
                        let aspect = if layer.height > 0 {
                            layer.width as f32 / layer.height as f32
                        } else {
                            1.0
                        };
                        self.map_layers
                            .insert(key.clone(), MapPreviewTex { texture, aspect });
                        if layer.kind == "height" {
                            if let Some(raw_b64) = &layer.raw16_b64 {
                                if let Ok(raw) = base64::engine::general_purpose::STANDARD
                                    .decode(raw_b64.as_bytes())
                                {
                                    let values: Vec<u16> = raw
                                        .chunks_exact(2)
                                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                        .collect();
                                    if values.len() == (layer.width * layer.height) as usize {
                                        self.map_height_raw.insert(
                                            mkey.clone(),
                                            HeightmapRaw {
                                                width: layer.width,
                                                height: layer.height,
                                                values,
                                                min_height: layer.min_height,
                                                max_height: layer.max_height,
                                                map_width: layer.map_width,
                                                map_height: layer.map_height,
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        self.map_layers_failed.insert(key);
                        self.state.log_console(format!("map layer decode failed: {e}"));
                    }
                }
            }
            UnitsyncEvent::Sides { game, sides } => {
                if self.local.units_game == game || self.local.sides_game == game {
                    self.local.sides = sides.clone();
                }
                if self.state.current_battle_info().map(|i| i.mod_name.as_str()) == Some(game.as_str()) {
                    self.battle_sides = sides;
                }
                self.state.log_console(format!(
                    "loaded {} sides for battle game",
                    self.battle_sides.len()
                ));
            }
            UnitsyncEvent::SidePictures(pics) => {
                self.battle_side_pictures.clear();
                for pic in pics {
                    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(&pic.data_b64)
                    else {
                        continue;
                    };
                    let Ok(img) = image::load_from_memory(&raw) else {
                        continue;
                    };
                    let rgba = img.to_rgba8();
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [rgba.width() as usize, rgba.height() as usize],
                        rgba.as_raw(),
                    );
                    let tex = ctx.load_texture(
                        format!("side_pic_{}", pic.side),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    self.battle_side_pictures
                        .insert(pic.side.to_lowercase(), tex);
                }
                self.state.log_console(format!(
                    "loaded {} side pictures for battle game",
                    self.battle_side_pictures.len()
                ));
            }
            UnitsyncEvent::SkirmishAIs { game, ais } => {
                if self.local.skirmish_ais_game == game {
                    self.local.skirmish_ais_loading = false;
                    self.local.skirmish_ais_error = None;
                    self.local.skirmish_ais = ais;
                }
                self.state.log_console(format!(
                    "loaded {} skirmish AI(s) for {game}",
                    self.local.skirmish_ais.len()
                ));
            }
            UnitsyncEvent::RefreshedMap(entry) => {
                let key = map_key(&entry.name);
                clear_map_cache(&key);
                if let Some(existing) = self.usync.maps.iter_mut().find(|m| {
                    map_key(&m.name) == key
                        || (!entry.archive.is_empty()
                            && map_key(&m.archive) == map_key(&entry.archive))
                }) {
                    *existing = entry.clone();
                } else {
                    self.usync.maps.push(entry.clone());
                    self.usync.maps.sort_by_key(|m| m.name.to_lowercase());
                }
                self.map_preview_failed.remove(&key);
                self.map_preview_requested.remove(&key);
                self.map_preview_pending.retain(|k| k != &key);
                self.map_layers_failed.retain(|(k, _)| k != &key);
                if let Some(battle) = self.state.current_battle_info() {
                    if map_key(&battle.map) == key {
                        self.battle_map_checksum_ok = None;
                    }
                }
                // Only refresh battles that actually use this map.
                let mut maps_in_battles: Vec<String> = self
                    .state
                    .battles
                    .values()
                    .filter(|b| {
                        map_key(&b.map) == key
                            || (!entry.archive.is_empty()
                                && map_key(&b.map) == map_key(&entry.archive))
                    })
                    .map(|b| b.map.clone())
                    .collect();
                if let Some(info) = self.state.current_battle_info() {
                    if map_key(&info.map) == key {
                        maps_in_battles.push(info.map.clone());
                    }
                }
                maps_in_battles.sort();
                maps_in_battles.dedup();
                for map in maps_in_battles {
                    self.request_map_preview(&map);
                }
                self.state
                    .log_console(format!("map now available: {}", entry.name));
            }
            UnitsyncEvent::RefreshedGame(entry) => {
                let key = map_key(&entry.name);
                if let Some(existing) = self.usync.games.iter_mut().find(|g| {
                    map_key(&g.name) == key
                        || map_key(&g.short_name) == key
                        || (!entry.archive.is_empty()
                            && map_key(&g.archive) == map_key(&entry.archive))
                }) {
                    *existing = entry.clone();
                } else {
                    self.usync.games.push(entry.clone());
                    self.usync.games.sort_by_key(|g| g.name.to_lowercase());
                }
                self.state
                    .log_console(format!("game now available: {}", entry.name));
            }
            UnitsyncEvent::GameInfo(info) => {
                if let Some(entry) = self
                    .usync
                    .games
                    .iter_mut()
                    .find(|g| g.name.eq_ignore_ascii_case(&info.name))
                {
                    entry.checksum = info.checksum;
                    entry.archive = info.archive.clone();
                }
                if self
                    .pending_host_game
                    .as_deref()
                    .is_some_and(|n| {
                        n.eq_ignore_ascii_case(&info.name)
                            || (!info.short_name.is_empty() && n.eq_ignore_ascii_case(&info.short_name))
                    })
                    && self.host_form.open
                {
                    self.host_form.mod_hash = (info.checksum as i32).to_string();
                    self.host_form.mod_name = info.name.clone();
                    self.pending_host_game = None;
                }
                self.usync.selected_game = Some(info);
            }
            UnitsyncEvent::Pong => {}
            UnitsyncEvent::UnitProgress { game, done, total } => {
                if self.local.units_game == game {
                    self.local.unit_progress = Some((done, total));
                }
            }
            UnitsyncEvent::UnitModel { game, unit, ext, bytes } => {
                let _ = game;
                if self.local.model_unit.as_deref() != Some(unit.as_str()) {
                    return;
                }
                let Ok(raw) = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    bytes.as_bytes(),
                ) else {
                    self.local.model_loading = false;
                    self.local.model_error = Some("invalid model bytes".into());
                    return;
                };
                let parsed = match ext.as_str() {
                    "dae" => lobby_unitsync::model3do::parse_dae(&raw),
                    "s3o" => lobby_unitsync::model3do::parse_s3o(&raw),
                    _ => lobby_unitsync::model3do::parse_3do(&raw)
                        .map(|p| lobby_unitsync::model3do::pieces_to_mesh(&p)),
                };
                match parsed {
                    Ok(mesh) => {
                        let mut names: Vec<String> = Vec::new();
                        for t in &mesh.tris {
                            if !t.texture.is_empty() && !names.contains(&t.texture) {
                                names.push(t.texture.clone());
                            }
                        }
                        names.truncate(6);
                        self.local.model = Some(mesh);
                        self.local.model_atlas = None;
                        if names.is_empty() {
                            self.local.model_loading = false;
                            self.local.model_error = None;
                            self.local.model_req.clear();
                        } else {
                            self.local.model_loading = true;
                            let mut paths: Vec<String> = Vec::new();
                            let mut req: Vec<(String, String)> = Vec::new();
                            for n in &names {
                                for cand in model_texture_candidates(n) {
                                    if paths.len() >= 128 {
                                        break;
                                    }
                                    paths.push(cand.clone());
                                    req.push((n.clone(), cand));
                                }
                            }
                            self.local.model_req = req;
                            self.unitsync.game_files(self.local.game.clone(), paths);
                        }
                    }
                    Err(e) => {
                        self.local.model = None;
                        self.local.model_loading = false;
                        self.local.model_error = Some(e);
                    }
                }
            }
            UnitsyncEvent::GameFiles { files } => {
                if self.local.model_req.is_empty() {
                    return;
                }
                let mut images: Vec<(String, egui::ColorImage)> = Vec::new();
                let mut seen: std::collections::HashSet<String> = Default::default();
                for (i, f) in files.iter().enumerate() {
                    let Some(b64) = f else { continue };
                    let Ok(raw) = base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        b64.as_bytes(),
                    ) else {
                        continue;
                    };
                    let Ok(img) = image::load_from_memory(&raw) else {
                        continue;
                    };
                    let (name, _) = &self.local.model_req[i.min(self.local.model_req.len() - 1)];
                    if seen.contains(name) {
                        continue;
                    }
                    seen.insert(name.clone());
                    let mut rgba = img.to_rgba8();
                    // Model textures are opaque in the 3DO/S3O/DAE preview.
                    // S3O specifically stores the team-color mask in the
                    // diffuse texture's alpha channel (and some TA .dds files
                    // ship an empty alpha), so using it as transparency makes
                    // most of a unit disappear.
                    for p in rgba.pixels_mut() {
                        p[3] = 255;
                    }
                    images.push((
                        name.clone(),
                        egui::ColorImage::from_rgba_unmultiplied(
                            [rgba.width() as usize, rgba.height() as usize],
                            rgba.as_raw(),
                        ),
                    ));
                }
                self.local.model_loading = false;
                self.local.model_req.clear();
                let tex_count = images.len();
                if !images.is_empty() {
                    self.local.model_atlas =
                        crate::model_view::build_atlas(ctx, images);
                }
                self.state
                    .log_console(format!("unit model textures: {tex_count}"));
            }
            UnitsyncEvent::Units { game, units } => {
                self.local.units_loading = false;
                self.local.unit_progress = None;
                self.local.units_error = None;
                self.local.units = units;
                self.local.units_game = game.clone();
                self.local.unit_icons.clear();
                for u in self.local.units.iter() {
                    let Some(b64) = &u.icon_b64 else {
                        continue;
                    };
                    let Ok(raw) = base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        b64.as_bytes(),
                    ) else {
                        continue;
                    };
                    let Ok(img) = image::load_from_memory(&raw) else {
                        continue;
                    };
                    let rgba = img.to_rgba8();
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [rgba.width() as usize, rgba.height() as usize],
                        rgba.as_raw(),
                    );
                    let tex = ctx.load_texture(
                        format!("unit_icon_{}", u.name),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    self.local.unit_icons.insert(u.name.clone(), tex);
                }
                self.state
                    .log_console(format!("loaded {} units for {game}", self.local.units.len()));
            }
            UnitsyncEvent::Unloaded => {
                self.usync.loaded = false;
                self.usync.loading = false;
                self.usync.maps.clear();
                self.usync.games.clear();
                self.usync.scan_warnings.clear();
                self.usync.status = "Unloaded".into();
            }
            UnitsyncEvent::Crashed(msg) => {
                // The manager automatically restarts with a fresh worker and
                // reloads the library; show progress until Loaded/LoadFailed.
                self.usync.loaded = false;
                self.usync.loading = true;
                self.usync.status = format!("Game data worker crashed; reloading... ({msg})");
                self.state.log_console(format!("unitsync worker crashed: {msg}"));
                self.show_toast("Game data worker crashed; reloading...");
            }
            UnitsyncEvent::Error { op, message } => {
                self.state
                    .log_console(format!("unitsync {op} error: {message}"));
                if op == "map_preview" {
                    if let Some(key) = self.map_preview_pending.pop_front() {
                        self.map_preview_requested.remove(&key);
                        self.map_preview_failed.insert(key);
                    }
                } else if op == "map_layer" {
                    if let Some(key) = self.map_layers_pending.pop_front() {
                        self.map_layers_requested.remove(&key);
                        self.map_layers_failed.insert(key);
                    }
                }
                if op == "unit_browser" {
                    self.local.units_loading = false;
                    self.local.unit_progress = None;
                    self.local.units_error = Some(message.clone());
                    self.show_toast(format!("Game data error: {message}"));
                }
                if op == "list_skirmish_ais" {
                    self.local.skirmish_ais_loading = false;
                    self.local.skirmish_ais_error = Some(message.clone());
                }
                if op == "load" {
                    self.usync.loading = false;
                    self.usync.loaded = false;
                    self.usync.status = format!("Game data error: {message}");
                    self.show_toast(format!("Game data error: {message}"));
                }
                if (op == "refresh_map" || op == "refresh_game")
                    && self.usync.loaded
                    && !self.usync.path.is_empty()
                {
                    // Incremental rescan failed: fall back to a full reload so the
                    // downloaded resource is not stuck as "missing".
                    let path = self.usync.path.clone();
                    self.load_unitsync(path);
                }
            }
        }
    }

    fn handle_download_msg(&mut self, msg: DownloadMsg) {
        match msg {
            DownloadMsg::Progress { id, bytes, total } => {
                if let Some(job) = self.downloads.jobs.iter_mut().find(|j| j.id == id) {
                    job.bytes = bytes;
                    job.total = total;
                }
            }
            DownloadMsg::Finished {
                id,
                message,
                refresh_unitsync,
                refresh_engines,
                refresh_map,
                refresh_game,
            } => {
                let mut finished_key = None;
                if let Some(job) = self.downloads.jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Done;
                    job.message = message.clone();
                    if let Some(total) = job.total {
                        job.bytes = total;
                    }
                    finished_key = job.resource_key.clone();
                }
                if let Some(key) = finished_key {
                    self.resource_downloads_running.remove(&key);
                }
                self.state.log_console(format!("download finished: {message}"));
                self.show_toast(format!("Downloaded: {message}"));
                if refresh_engines {
                    self.start_engine_scan();
                }
                let incremental = refresh_map.is_some() || refresh_game.is_some();
                if let Some(map) = refresh_map {
                    self.unitsync.refresh_map(map);
                }
                if let Some(game) = refresh_game {
                    self.unitsync.refresh_game(game);
                }
                // Fallback full reload only when no incremental target is known.
                if refresh_unitsync
                    && !incremental
                    && self.usync.loaded
                    && !self.usync.path.is_empty()
                {
                    let path = self.usync.path.clone();
                    self.load_unitsync(path);
                }
            }
            DownloadMsg::Failed { id, error } => {
                let mut failed_key = None;
                if let Some(job) = self.downloads.jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Failed;
                    job.message = error.clone();
                    failed_key = job.resource_key.clone();
                }
                if let Some(key) = failed_key {
                    self.resource_downloads_running.remove(&key);
                }
                self.state.log_console(format!("download failed: {error}"));
                self.show_toast(format!("Download failed: {error}"));
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        self.poll_wasm_bridge();
        // Network events
        let events = self.client.drain();
        for ev in events {
            self.handle_net_event(ev);
        }
        // UnitSync events
        let uevents = self.unitsync.drain();
        for ev in uevents {
            self.handle_unitsync_event(ctx, ev);
        }
        // Download events
        while let Ok(msg) = self.downloads.event_rx.try_recv() {
            self.handle_download_msg(msg);
        }
        // Search results
        let mut search_done = None;
        if let Some(rx) = self.downloads.search.rx.as_ref() {
            if let Ok(msg) = rx.try_recv() {
                search_done = Some(msg);
            }
        }
        if let Some(SearchMsg::Done { token, result }) = search_done {
            if token == self.downloads.search.token {
                self.downloads.search.searching = false;
                self.downloads.search.rx = None;
                match result {
                    Ok(items) => {
                        self.downloads.search.results = items;
                        self.downloads.search.error = None;
                    }
                    Err(e) => {
                        self.downloads.search.results.clear();
                        self.downloads.search.error = Some(e.clone());
                        self.show_toast(format!("Search failed: {e}"));
                    }
                }
            }
        }
        // Engine scan
        let mut engine_result = None;
        if let Some(rx) = self.usync.engine_scan_rx.as_ref() {
            if let Ok(engines) = rx.try_recv() {
                engine_result = Some(engines);
            }
        }
        if let Some(mut engines) = engine_result {
            self.usync.engine_scan_rx = None;
            self.usync.scanning_engines = false;
            engines.retain(|e| e.unitsync_path.is_some() || e.executable_path.is_some());
            self.usync.engines = engines;
            self.state.log_console(format!(
                "found {} installed engine(s)",
                self.usync.engines.len()
            ));
            if self.usync.auto_load_unitsync
                && !self.usync.loaded
                && !self.usync.loading
                && self.usync.path.trim().is_empty()
            {
                if let Some(engine) = self
                    .usync
                    .engines
                    .iter()
                    .find(|e| e.unitsync_path.is_some())
                    .cloned()
                {
                    self.usync.active_engine_dir = Some(engine.directory.clone());
                    if let Some(path) = engine.unitsync_path {
                        self.load_unitsync(path);
                    }
                }
            }
        }

        // Keep chat tabs in sync with joined channels and private chats.
        let joined: Vec<String> = self
            .state
            .channels
            .values()
            .filter(|c| c.joined)
            .map(|c| c.name.clone())
            .collect();
        for ch in joined {
            let tab = ChatTab::Channel(ch);
            if !self.chat.tabs.contains(&tab) {
                self.chat.tabs.push(tab.clone());
                if self.chat.active.is_none() || self.chat.active == Some(ChatTab::Server) {
                    self.chat.active = Some(tab);
                }
            }
        }
        if let Some((user, seq)) = self.state.private_message_event.clone() {
            if seq != self.chat.last_pm_event {
                self.chat.last_pm_event = seq;
                let tab = ChatTab::Private(user);
                if !self.chat.tabs.contains(&tab) {
                    self.chat.tabs.push(tab.clone());
                }
                if !matches!(self.chat.active, Some(ChatTab::Private(_)) | Some(ChatTab::Channel(_))) {
                    self.chat.active = Some(tab);
                } else if self.chat.active.as_ref() != Some(&tab) && self.main_tab == MainTab::Chat {
                    *self.chat.unread.entry(tab).or_insert(0) += 1;
                }
            }
        }
        // Remove tabs for channels we left.
        let state = &self.state;
        let active = self.chat.active.clone();
        self.chat.tabs.retain(|t| match t {
            ChatTab::Channel(c) => state.channels.get(c).is_some_and(|ch| ch.joined),
            _ => true,
        });
        if let Some(a) = active {
            if !self.chat.tabs.contains(&a) {
                self.chat.active = self.chat.tabs.last().cloned();
            }
        }
        if self.chat.active.is_none() {
            self.chat.active = Some(ChatTab::Server);
        }

        // Auto-switch to the battle room after joining/hosting a battle.
        if self.pending_switch_to_battle && self.state.current_battle.is_some() {
            self.pending_switch_to_battle = false;
            self.main_tab = MainTab::BattleRoom;
        }

        // Fetch faction/side names for the current battle's game when possible.
        if let Some(info) = self.state.current_battle_info().cloned() {
            if self.usync.loaded
                && self.battle_sides_game.as_deref() != Some(info.mod_name.as_str())
            {
                self.battle_sides_game = Some(info.mod_name.clone());
                self.battle_sides.clear();
                self.battle_side_pictures.clear();
                self.unitsync.list_sides(info.mod_name.clone());
                self.unitsync.list_side_pictures(info.mod_name.clone());
            }
        } else if self.state.current_battle.is_none() {
            self.battle_sides.clear();
            self.battle_sides_game = None;
            self.battle_side_pictures.clear();
            self.battle_sync_key = None;
            self.battle_sync_engine_for = None;
            self.battle_map_checksum_ok = None;
        }

        // Keep our battle sync flag accurate using the host engine's UnitSync.
        if let Some(info) = self.state.current_battle_info().cloned() {
            let battle_id = self
                .state
                .current_battle
                .as_ref()
                .map(|cb| cb.battle_id)
                .unwrap_or(info.id);
            let sig = (battle_id, info.map.clone(), info.mod_name.clone());
            if self.battle_sync_key.as_ref() != Some(&sig) {
                self.battle_sync_key = Some(sig);
                self.battle_map_checksum_ok = None;
            }
            let engine_key = format!("{battle_id}:{}", info.version);
            if self.battle_sync_engine_for.as_deref() != Some(engine_key.as_str()) {
                if self.usync.loaded && self.usync.version == info.version {
                    self.battle_sync_engine_for = Some(engine_key);
                } else if let Some(engine) = self
                    .usync
                    .engines
                    .iter()
                    .find(|e| e.version == info.version)
                    .cloned()
                {
                    self.battle_sync_engine_for = Some(engine_key);
                    if let Some(path) = engine.unitsync_path.clone() {
                        if path != self.usync.path || !self.usync.loaded {
                            self.usync.active_engine_dir = Some(engine.directory.clone());
                            self.load_unitsync(path);
                        }
                    }
                }
            }
            if self.usync.loaded && self.battle_map_checksum_ok.is_none() {
                if let Some(canonical) = self.resolve_map_name(&info.map) {
                    self.unitsync.map_info(canonical);
                } else {
                    self.battle_map_checksum_ok = Some(false);
                }
            }
            let map_ok = self.battle_map_checksum_ok.unwrap_or(true)
                && self.map_is_installed(&info.map);
            let game_ok = self.game_is_installed(&info.mod_name);
            let sync_ok = map_ok && game_ok;
            let mut pending_sync: Option<(lobby_core::BattleStatus, i32)> = None;
            if let Some(cb_state) = self.state.current_battle.as_mut() {
                if let Some(me) = cb_state.members.get_mut(&self.state.username) {
                    let desired = if sync_ok { 1 } else { 2 };
                    if me.status.sync != desired {
                        me.status.sync = desired;
                        pending_sync = Some((me.status, me.team_color));
                    }
                }
            }
            if let Some((status, team_color)) = pending_sync {
                self.send_cmd(ClientCommand::MyBattleStatus { status, team_color });
            }
        }

        self.maybe_auto_launch_on_host_start();

        // Auto-download missing map/game for the battle we are currently in
        // (SkyLobby-style resource sync, using our built-in SpringFiles/Rapid downloader).
        self.maybe_auto_download_battle_resources();

        // Detached game process exit notifications.
        while let Ok(ev) = self.game_event_rx.try_recv() {
            self.handle_game_exit(ev);
        }

        if let Some((who, seq)) = self.state.ring_event.clone() {
            if seq != self.last_ring_event {
                self.last_ring_event = seq;
                crate::sound::play_bell();
                self.show_toast(format!("{who} rang you!"));
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        self.check_disk_space();

        // Clear expired toast.
        if let Some((_, t)) = &self.toast {
            if t.elapsed() > Duration::from_secs(7) {
                self.toast = None;
            }
        }

        // Periodic ping.
        if self.state.logged_in && !self.state.login_complete {
            // waiting for login state
        } else if self.state.logged_in && self.last_ping_at.elapsed() >= Duration::from_secs(30) {
            self.state.ping_counter = self.state.ping_counter.wrapping_add(1);
            let payload = format!("rl{}", self.state.ping_counter);
            self.last_ping_at = Instant::now();
            self.send_cmd(ClientCommand::Ping {
                reply: Some(payload),
            });
        }
    }

    fn warning_banner(&mut self, ui: &mut egui::Ui) {
        let disk = self.low_disk_warning.clone();
        let scan = self.usync.scan_warnings.clone();
        if disk.is_none() && scan.is_empty() {
            return;
        }
        egui::Panel::top("warning_banner").show(ui, |ui| {
            if let Some(msg) = disk {
                ui.colored_label(
                    Color32::from_rgb(245, 170, 70),
                    RichText::new(msg).strong(),
                );
            }
            if !scan.is_empty() {
                let first = scan.first().cloned().unwrap_or_default();
                let extra = if scan.len() > 1 {
                    format!(" (+{} more)", scan.len() - 1)
                } else {
                    String::new()
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        Color32::from_rgb(240, 120, 100),
                        format!("UnitSync archive scan problems:{extra} {first}"),
                    );
                    if ui.small_button("Show").clicked() {
                        self.main_tab = MainTab::Unitsync;
                    }
                });
            }
        });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("RustLobby");
                ui.separator();
                let (dot_color, status_text) = match self.state.connection {
                    ConnectionState::Disconnected => {
                        (egui::Color32::from_rgb(190, 70, 70), "Disconnected")
                    }
                    ConnectionState::Connecting => {
                        (egui::Color32::from_rgb(220, 170, 60), "Connecting")
                    }
                    ConnectionState::Connected => {
                        if self.state.logged_in {
                            (egui::Color32::from_rgb(80, 190, 110), "Online")
                        } else {
                            (egui::Color32::from_rgb(220, 170, 60), "Connected")
                        }
                    }
                };
                ui.label(egui::RichText::new(status_text).color(dot_color).strong());
                if self.state.logged_in {
                    ui.separator();
                    ui.label(format!("{}@{}", self.state.username, self.login_host));
                    ui.separator();
                    if let Some(rtt) = self.state.rtt_ms {
                        ui.label(format!("RTT {rtt} ms"));
                    } else {
                        ui.label("RTT --");
                    }
                    ui.separator();
                    ui.label(format!(
                        "Users {}  Channels {}  Battles {}",
                        self.state.users.len(),
                        self.state.channels.values().filter(|c| c.joined).count(),
                        self.state.battles.len()
                    ));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.state.logged_in {
                        if ui.button("Logout").clicked() {
                            self.client.disconnect(Some("Leaving".into()));
                        }
                    }
                    if let Some((msg, _)) = self.toast.clone() {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&msg)
                                    .color(egui::Color32::from_rgb(245, 200, 110)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(msg);
                    }
                });
            });
        });
    }

    fn side_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("nav_panel")
            .resizable(false)
            .exact_size(165.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Navigation").strong());
                });
                ui.separator();
                let tabs = [
                    (MainTab::Chat, "Chat"),
                    (MainTab::Battles, "Battles"),
                    (MainTab::BattleRoom, "Battle Room"),
                    (MainTab::Downloads, "Downloads"),
                    (MainTab::Unitsync, "Maps & Games"),
                    (MainTab::Local, "Single Player"),
                    (MainTab::Console, "Console"),
                ];
                for (tab, label) in tabs {
                    let text = match tab {
                        MainTab::Battles => format!("{label} ({})", self.state.battles.len()),
                        MainTab::BattleRoom => {
                            if self.state.current_battle.is_some() {
                                format!("{label} *")
                            } else {
                                label.to_string()
                            }
                        }
                        MainTab::Downloads => {
                            let running = self
                                .downloads
                                .jobs
                                .iter()
                                .filter(|j| j.state == JobState::Running)
                                .count();
                            if running > 0 {
                                format!("{label} ({running})")
                            } else {
                                label.to_string()
                            }
                        }
                        _ => label.to_string(),
                    };
                    if ui
                        .add_sized(
                            [ui.available_width(), 26.0],
                            egui::Button::selectable(self.main_tab == tab, text),
                        )
                        .clicked()
                    {
                        self.main_tab = tab;
                    }
                }
                ui.separator();
                if ui
                    .checkbox(&mut self.chat.show_irc_colors, "IRC colors")
                    .changed()
                {
                    let _ = self.save_settings();
                }
                if ui
                    .checkbox(
                        &mut self.state.auto_accept_join_requests,
                        "Auto-accept battles",
                    )
                    .changed()
                {
                    let _ = self.save_settings();
                }
                if ui
                    .checkbox(&mut self.state.join_battle_as_player, "Join as player")
                    .changed()
                {
                    let _ = self.save_settings();
                }
                if ui
                    .checkbox(&mut self.autostart_game, "Autostart game")
                    .on_hover_text(
                        "Start the game when the host starts it, even while spectating",
                    )
                    .changed()
                {
                    let _ = self.save_settings();
                }
                ui.add_space(8.0);
                if self.state.logged_in {
                    ui.label(egui::RichText::new("Session").strong());
                    ui.label(format!("Server: {}", self.state.server_name));
                    ui.label(format!("Version: {}", self.state.server_version));
                    let friends = self.state.friends.len();
                    let ignores = self.state.ignores.len();
                    ui.label(format!("Friends: {friends}  Ignored: {ignores}"));
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.label(
                        egui::RichText::new("GPLv3 © Tiziano Bacocco")
                            .size(10.0)
                            .weak(),
                    );
                    ui.label(
                        egui::RichText::new(concat!("rustlobby ", env!("CARGO_PKG_VERSION")))
                            .size(10.0)
                            .weak(),
                    );
                });
            });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        if self.content_dir_prompt_open {
            let mut open = true;
            let default_root = default_spring_root().to_string_lossy().into_owned();
            egui::Window::new("Choose game files directory")
                .collapsible(false)
                .resizable(false)
                .default_width(560.0)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "No RustLobby game files directory has been selected yet.\n\
                             Maps, games and engine builds are downloaded here. You can change \
                             this later under Downloads."
                        ),

                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Directory:");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.content_dir_draft)
                                .desired_width(430.0)
                                .hint_text(&default_root),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.choose_content_dir(&self.content_dir_draft.clone());
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Use default").clicked() {
                            self.content_dir_draft = default_root.clone();
                        }
                        if ui
                            .add(egui::Button::new(RichText::new("Use this directory").strong()))
                            .clicked()
                        {
                            self.choose_content_dir(&self.content_dir_draft.clone());
                        }
                    });
                    if let Some(err) = self.content_dir_error.clone() {
                        ui.add_space(4.0);
                        ui.colored_label(Color32::from_rgb(245, 100, 100), err);
                    }
                });
            // Closing the window without explicitly choosing still accepts the
            // default/current directory, so the prompt never gets stuck.
            if !open && self.content_dir_prompt_open {
                let draft = if self.content_dir_draft.trim().is_empty() {
                    default_root
                } else {
                    self.content_dir_draft.clone()
                };
                self.choose_content_dir(&draft);
            }
        }
        if self.state.agreement_open && !self.state.agreement.is_empty() {
            let mut open = true;
            egui::Window::new("Server Agreement")
                .collapsible(false)
                .resizable(false)
                .default_width(520.0)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("Before continuing you must accept the server agreement:");
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .id_salt("agreement_scroll")
                        .show(ui, |ui| {
                            for line in &self.state.agreement {
                                ui.label(line);
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Verification code (if required):");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.agreement_code)
                                .desired_width(120.0),
                        );
                    });
                    if ui.button("Accept / Confirm agreement").clicked() {
                        let code = self.agreement_code.trim().to_string();
                        self.state.agreement_open = false;
                        self.send_cmd(ClientCommand::ConfirmAgreement { code });
                    }
                });
            if !open {
                self.state.agreement_open = false;
            }
        }
        if self.host_form.open {
            self.host_battle_window(ctx);
        }
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| match self.main_tab {
            MainTab::Chat => {
                if self.state.logged_in || self.state.connection != ConnectionState::Disconnected
                {
                    if self.state.logged_in {
                        self.chat_view(ui);
                    } else {
                        self.login_view(ui);
                    }
                } else {
                    self.login_view(ui);
                }
            }
            MainTab::Battles => {
                if self.state.logged_in {
                    self.battles_view(ui);
                } else {
                    self.need_login(ui);
                }
            }
            MainTab::BattleRoom => {
                if self.state.logged_in {
                    self.battle_room_view(ui);
                } else {
                    self.need_login(ui);
                }
            }
            MainTab::Downloads => {
                if self.native_ok() {
                    self.downloads_view(ui);
                } else {
                    self.native_required_notice(ui);
                }
            }
            MainTab::Unitsync => {
                if self.native_ok() {
                    self.unitsync_view(ui);
                } else {
                    self.native_required_notice(ui);
                }
            }
            MainTab::Local => self.local_view(ui),
            MainTab::Console => self.console_view(ui),
        });
    }

    fn maybe_auto_launch_on_host_start(&mut self) {
        let Some(cb) = self.state.current_battle.clone() else {
            self.auto_launch_done = false;
            return;
        };
        let Some(info) = self.state.battles.get(&cb.battle_id).cloned() else {
            return;
        };
        let host_ingame = self
            .state
            .users
            .get(&info.host)
            .is_some_and(|u| u.status.ingame);
        if !host_ingame {
            self.auto_launch_done = false;
            return;
        }
        // The host launches their own game from the button.
        if info.host == self.state.username {
            return;
        }
        if self.auto_launch_done || self.game_pid.is_some() {
            return;
        }
        let Some(me) = cb.members.get(&self.state.username) else {
            return;
        };
        if me.status.sync != 1 {
            return;
        }
        let playing = me.status.mode;
        // Checked: launch even when spectating. Unchecked: only when playing.
        if !self.autostart_game && !playing {
            return;
        }
        if !self.map_is_installed(&info.map) || !self.game_is_installed(&info.mod_name) {
            return;
        }
        self.auto_launch_done = true;
        self.state
            .log_console("host started the battle; auto-launching game");
        self.launch_game();
    }

    pub fn launch_game(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = self.launch_game_wasm();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
        let Some(cb) = self.state.current_battle.clone() else {
            self.show_toast("Not in a battle");
            return;
        };
        let Some(info) = self.state.battles.get(&cb.battle_id).cloned() else {
            self.show_toast("Battle info is not available");
            return;
        };
        if !cb.am_host {
            let host_ingame = self
                .state
                .users
                .get(&info.host)
                .is_some_and(|u| u.status.ingame);
            if !host_ingame {
                self.show_toast("Waiting for the battle host to start the game");
                return;
            }
        }
        if self.game_pid.is_some() {
            self.show_toast("A game process is already running from this lobby");
            return;
        }
        let Some(engine) = self
            .usync
            .engines
            .iter()
            .find(|e| e.version == info.version)
            .cloned()
        else {
            self.show_toast(format!(
                "Engine {} is not installed; download it or pick an installed engine",
                info.version
            ));
            return;
        };
        let Some(exe) = engine
            .executable_path
            .clone()
            .or_else(|| engine.headless_path.clone())
        else {
            self.show_toast("Detected engine has no spring executable");
            return;
        };
        let script = match build_start_script(&self.state, &self.battle_sides) {
            Ok(s) => s,
            Err(e) => {
                self.show_toast(format!("Could not build start script: {e}"));
                self.state.log_console(format!("script generation failed: {e}"));
                return;
            }
        };
        let root = PathBuf::from(&self.downloads.root);
        let script_path = match write_script(&root, &script) {
            Ok(p) => p,
            Err(e) => {
                self.show_toast(format!("Could not write start script: {e}"));
                return;
            }
        };
        let spec = LaunchSpec {
            executable: PathBuf::from(&exe),
            args: vec![script_path.to_string_lossy().into_owned()],
            working_dir: root.clone(),
            log_file: root.join("rustlobby-spring.log"),
        };
        match spawn_detached(&spec) {
            Ok(mut game) => {
                let pid = game.pid;
                self.game_pid = Some(pid);
                self.state.log_console(format!(
                    "launched game pid {pid} detached: {} {} (log: {})",
                    spec.executable.display(),
                    spec.args.join(" "),
                    spec.log_file.display()
                ));
                self.show_toast(format!("Game started (detached pid {pid})"));
                let tx = self.game_event_tx.clone();
                std::thread::spawn(move || {
                    match game.child.wait() {
                        Ok(status) => {
                            let _ = tx.send(GameExitMsg::Exited {
                                pid,
                                code: status.code(),
                                success: status.success(),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(GameExitMsg::WaitError {
                                pid,
                                error: e.to_string(),
                            });
                        }
                    }
                });
                if self.state.logged_in {
                    let username = self.state.username.clone();
                    let mut st = self.state.my_status_bits();
                    st.ingame = true;
                    if let Some(u) = self.state.users.get_mut(&username) {
                        u.status.ingame = true;
                    }
                    self.send_cmd(ClientCommand::MyStatus { status: st });
                    self.state.log_console("started game; informed server we are ingame");
                }
            }
            Err(e) => {
                self.show_toast(format!("Failed to launch game: {e}"));
                self.state.log_console(format!("game launch failed: {e}"));
            }
        }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn launch_game_wasm(&mut self) -> Result<(), String> {
        let Some(cb) = self.state.current_battle.clone() else {
            self.show_toast("Not in a battle");
            return Ok(());
        };
        let Some(info) = self.state.battles.get(&cb.battle_id).cloned() else {
            self.show_toast("Battle info is not available");
            return Ok(());
        };
        if !cb.am_host {
            let host_ingame = self
                .state
                .users
                .get(&info.host)
                .is_some_and(|u| u.status.ingame);
            if !host_ingame {
                self.show_toast("Waiting for the battle host to start the game");
                return Ok(());
            }
        }
        if self.game_pid.is_some() {
            self.show_toast("A game process is already running from this lobby");
            return Ok(());
        }
        let Some(engine) = self
            .usync
            .engines
            .iter()
            .find(|e| e.version == info.version)
            .cloned()
        else {
            self.show_toast(format!(
                "Engine {} is not installed; download it or pick an installed engine",
                info.version
            ));
            return Ok(());
        };
        let Some(exe) = engine
            .executable_path
            .clone()
            .or_else(|| engine.headless_path.clone())
        else {
            self.show_toast("Detected engine has no spring executable");
            return Ok(());
        };
        let script = build_start_script(&self.state, &self.battle_sides)?;
        lobby_web_bridge::send(serde_json::json!({
            "kind": "game_launch",
            "root": self.downloads.root,
            "executable": exe,
            "script": script,
            "engine_version": info.version,
        }));
        self.game_pid = Some(0);
        self.state.log_console("requested native host to launch game");
        self.show_toast("Launching game via native host");
        Ok(())
    }

    fn handle_game_exit(&mut self, ev: GameExitMsg) {
        match ev {
            GameExitMsg::Exited {
                pid,
                code,
                success,
            } => {
                if self.game_pid == Some(pid) {
                    self.game_pid = None;
                }
                self.state.log_console(format!(
                    "game pid {pid} exited ({}, code {:?})",
                    if success { "ok" } else { "non-zero" },
                    code
                ));
                self.show_toast(format!("Game exited (pid {pid})"));
                if self.state.logged_in {
                    let username = self.state.username.clone();
                    let mut st = self.state.my_status_bits();
                    st.ingame = false;
                    if let Some(u) = self.state.users.get_mut(&username) {
                        u.status.ingame = false;
                    }
                    self.send_cmd(ClientCommand::MyStatus { status: st });
                }
            }
            GameExitMsg::WaitError { pid, error } => {
                if self.game_pid == Some(pid) {
                    self.game_pid = None;
                }
                self.state.log_console(format!(
                    "game process waiter error for pid {pid}: {error}"
                ));
            }
        }
    }

    fn need_login(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.heading("Not logged in");
            ui.label("Log in to the lobby server to use battles and chat.");
            if ui.button("Go to Login").clicked() {
                self.main_tab = MainTab::Chat;
            }
        });
    }
}

impl eframe::App for LobbyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(not(target_arch = "wasm32"))]
        self.process_control_commands(&ctx);
        self.poll_background(&ctx);
        self.top_bar(ui);
        self.warning_banner(ui);
        self.side_bar(ui);
        self.central(ui);
        self.modals(&ctx);
        #[cfg(target_arch = "wasm32")]
        ctx.request_repaint_after(Duration::from_millis(100));
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native background threads call `self.wake` whenever events are
            // queued. Only schedule delayed repaints for timers that need to
            // fire while the lobby is idle.
            let mut next: Option<Duration> = None;
            let mut consider = |d: Duration| {
                next = Some(match next {
                    Some(current) => current.min(d),
                    None => d,
                });
            };
            if let Some((_, since)) = &self.toast {
                consider(Duration::from_secs(7).saturating_sub(since.elapsed()));
            }
            if self.state.logged_in && self.state.login_complete {
                consider(Duration::from_secs(30).saturating_sub(self.last_ping_at.elapsed()));
            }
            if let Some(t) = self.last_disk_check {
                consider(Duration::from_secs(30).saturating_sub(t.elapsed()));
            }
            if let Some(d) = next {
                if d.is_zero() {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(d);
                }
            }
        }
    }
}


impl Drop for LobbyApp {
    fn drop(&mut self) {
        self.unitsync.shutdown();
        let _ = self.save_settings();
    }
}

fn decode_map_preview(preview: &MapPreview) -> Result<egui::ColorImage, String> {
    decode_rgb565(&preview.rgb565_b64, preview.width, preview.height)
}

fn decode_rgb565(b64: &str, width: u32, height: u32) -> Result<egui::ColorImage, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("base64: {e}"))?;
    let w = width as usize;
    let h = height as usize;
    if raw.len() != w * h * 2 {
        return Err(format!(
            "unexpected minimap byte length {} (expected {})",
            raw.len(),
            w * h * 2
        ));
    }
    let mut pixels = Vec::with_capacity(w * h);
    for chunk in raw.chunks_exact(2) {
        let c = u16::from_le_bytes([chunk[0], chunk[1]]);
        let r5 = ((c >> 11) & 0x1f) as u32;
        let g6 = ((c >> 5) & 0x3f) as u32;
        let b5 = (c & 0x1f) as u32;
        let r = ((r5 * 255 + 15) / 31) as u8;
        let g = ((g6 * 255 + 31) / 63) as u8;
        let b = ((b5 * 255 + 15) / 31) as u8;
        pixels.push(egui::Color32::from_rgb(r, g, b));
    }
    Ok(egui::ColorImage::new([w, h], pixels))
}

/// Candidate archive paths for a model texture reference.
///
/// TA-style games (Tech Annihilation, Metal Factions) often store 3DO
/// textures in `unittextures/tatex/` with a `00` suffix
/// (`graynoise2` -> `unittextures/tatex/graynoise200.bmp`), while S3O models
/// usually reference files directly under `unittextures/`. Try the direct
/// paths first, then classic tatex variants.
pub fn model_texture_candidates(name: &str) -> Vec<String> {
    let raw = name.trim().replace('\\', "/");
    if raw.is_empty() {
        return Vec::new();
    }
    let lower = raw.to_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    let mut out = Vec::new();
    out.push(raw.clone());
    if !lower.starts_with("unittextures/") && !lower.starts_with("textures/") {
        out.push(format!("unittextures/{lower}"));
    }
    if file == lower {
        for ext in ["tga", "dds", "bmp", "png"] {
            out.push(format!("unittextures/{stem}.{ext}"));
        }
    }
    for ext in ["tga", "dds", "bmp", "png"] {
        // Classic TA texture naming: tatex/<name>00.<ext>.
        out.push(format!("unittextures/tatex/{stem}00.{ext}"));
        out.push(format!("unittextures/tatex/{stem}.{ext}"));
        if !lower.contains('/') {
            out.push(format!("{stem}.{ext}"));
        }
    }
    out.dedup();
    out
}

/// Kick off loading the 3D model for a unit (games tab / details pane).
pub fn start_unit_model(app: &mut LobbyApp, unit: &str) {
    if app.local.model_unit.as_deref() == Some(unit) && app.local.model.is_some() {
        return;
    }
    app.local.model_unit = Some(unit.to_string());
    app.local.model = None;
    app.local.model_atlas = None;
    app.local.model_error = None;
    app.local.model_req.clear();
    app.local.model_loading = true;
    let objectname = app
        .local
        .units
        .iter()
        .find(|u| u.name == unit)
        .map(|u| u.objectname.clone())
        .unwrap_or_default();
    app.unitsync.unit_model(app.local.game.clone(), unit, objectname);
}

/// Map metadata/preview cache in the lobby (settings) directory so lists and
/// details don't re-query UnitSync (and re-decode archives) every time.
pub fn map_cache_dir() -> PathBuf {
    settings::config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mapcache")
}

pub fn map_cache_info(key: &str) -> Option<MapInfo> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = key;
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let text = std::fs::read_to_string(map_cache_dir().join(format!("{key}.json"))).ok()?;
        serde_json::from_str(&text).ok()
    }
}

pub fn write_map_cache_info(key: &str, info: &MapInfo) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (key, info);
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        write_map_cache_info_native(key, info);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_map_cache_info_native(key: &str, info: &MapInfo) {
    let dir = map_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(info) {
        let _ = std::fs::write(dir.join(format!("{key}.json")), text);
    }
}

pub fn map_cache_png(kind: &str, key: &str) -> Option<Vec<u8>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (kind, key);
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read(map_cache_dir().join(format!("{key}.{kind}.png"))).ok()
    }
}

pub fn write_map_cache_png(kind: &str, key: &str, bytes: &[u8]) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (kind, key, bytes);
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        write_map_cache_png_native(kind, key, bytes);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_map_cache_png_native(kind: &str, key: &str, bytes: &[u8]) {
    let dir = map_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{key}.{kind}.png")), bytes);
}

pub fn clear_map_cache(key: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = key;
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        clear_map_cache_native(key);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn clear_map_cache_native(key: &str) {
    let dir = map_cache_dir();
    let _ = std::fs::remove_file(dir.join(format!("{key}.json")));
    let _ = std::fs::remove_file(dir.join(format!("{key}.minimap.png")));
    let _ = std::fs::remove_file(dir.join(format!("{key}.metal.png")));
}

/// Load a map preview from the on-disk cache; true when it was loaded.
pub fn load_map_preview_cached(
    app: &mut LobbyApp,
    ctx: &egui::Context,
    name: &str,
) -> bool {
    let key = map_key(name);
    if app.map_previews.contains_key(&key) {
        return true;
    }
    let Some(bytes) = map_cache_png("minimap", &key) else {
        return false;
    };
    let Ok(img) = image::load_from_memory(&bytes) else {
        return false;
    };
    let rgba = img.to_rgba8();
    let color = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    let texture = ctx.load_texture(
        format!("map_preview_{key}"),
        color,
        egui::TextureOptions::LINEAR,
    );
    let cached_info = app.local.map_infos.get(&key).cloned().or_else(|| map_cache_info(&key));
    let aspect = cached_info
        .map(|i| {
            if i.width > 0 && i.height > 0 {
                i.width as f32 / i.height as f32
            } else {
                1.0
            }
        })
        .unwrap_or(1.0);
    app.map_previews
        .insert(key, MapPreviewTex { texture, aspect });
    true
}

/// Encode an egui ColorImage as PNG bytes (for the map cache).
pub fn color_image_to_png(ci: &egui::ColorImage) -> Vec<u8> {
    let (w, h) = (ci.width() as u32, ci.height() as u32);
    let rgba = match image::RgbaImage::from_raw(w, h, ci.as_raw().to_vec()) {
        Some(r) => r,
        None => return Vec::new(),
    };
    let mut p = Vec::new();
    let _ = image::DynamicImage::ImageRgba8(rgba).write_to(
        &mut std::io::Cursor::new(&mut p),
        image::ImageFormat::Png,
    );
    p
}

#[cfg(test)]
mod tests {
    use super::model_texture_candidates;

    #[test]
    fn model_texture_candidates_cover_unittextures_and_tatex() {
        let s3o = model_texture_candidates("bow_bot_texture1.dds");
        assert!(s3o.contains(&"unittextures/bow_bot_texture1.dds".to_string()));
        let ta3do = model_texture_candidates("graynoise2");
        assert!(ta3do.contains(&"unittextures/tatex/graynoise200.bmp".to_string()));
        assert!(ta3do.contains(&"unittextures/tatex/graynoise200.tga".to_string()));
    }
}
