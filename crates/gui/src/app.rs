// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui;
use lobby_core::{
    build_start_script, spawn_detached, write_script, ClientCommand, ConnectionState, LaunchSpec,
    LobbyClient, LobbyState, NetEvent,
};
use lobby_downloader::{RapidPackage, SpringFilesResult};
use lobby_protocol::{LobbyProtocol, SpringProtocol};
use lobby_unitsync::{
    discover_engines, EngineInfo, GameEntry, GameInfo, MapEntry, MapInfo, UnitsyncClient,
    UnitsyncEvent,
};

use crate::util::{default_spring_root, setup_style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Chat,
    Battles,
    BattleRoom,
    Downloads,
    Unitsync,
    Console,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChatTab {
    Server,
    Channel(String),
    Private(String),
}

#[derive(Debug, Clone)]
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
}

pub struct DownloadsUi {
    pub root: String,
    pub search: SearchUi,
    pub jobs: Vec<DownloadJob>,
    pub next_job_id: u64,
    pub event_tx: Sender<DownloadMsg>,
    pub event_rx: Receiver<DownloadMsg>,
    pub direct_url: String,
    pub direct_filename: String,
    pub direct_category: SearchCategory,
}

impl DownloadsUi {
    pub fn new(root: String) -> Self {
        let (event_tx, event_rx) = unbounded();
        Self {
            root,
            search: SearchUi::default(),
            jobs: Vec::new(),
            next_job_id: 1,
            event_tx,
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
    pub game_event_tx: Sender<GameExitMsg>,
    pub game_event_rx: Receiver<GameExitMsg>,
    pub game_pid: Option<u32>,
}

impl LobbyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        let protocol: Arc<dyn LobbyProtocol> = Arc::new(SpringProtocol::new());
        let client = LobbyClient::new(protocol.clone());
        let state = LobbyState::new();
        let unitsync = UnitsyncClient::spawn();
        let root = default_spring_root();
        let mut usync = UnitsyncUi::default();
        if let Ok(path) = std::env::var("RUSTLOBBY_UNITSYNC_PATH") {
            usync.path = path;
            usync.auto_load_unitsync = false;
        }
        let mut chat = ChatUi::default();
        chat.show_irc_colors = true;
        chat.tabs.push(ChatTab::Server);
        chat.active = Some(ChatTab::Server);
        let (game_event_tx, game_event_rx) = unbounded();
        let mut app = Self {
            protocol,
            client,
            state,
            unitsync,
            main_tab: MainTab::Chat,
            login_host: "lobby.springrts.com".into(),
            login_port: "8200".into(),
            login_user: String::new(),
            login_pass: String::new(),
            register_mode: false,
            register_email: String::new(),
            chat,
            battle_list: BattleListUi::default(),
            host_form: HostBattleForm::default(),
            battle_room: BattleRoomUi::default(),
            downloads: DownloadsUi::new(root.to_string_lossy().into_owned()),
            usync,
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
            game_event_tx,
            game_event_rx,
            game_pid: None,
        };
        app.start_engine_scan();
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

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn start_engine_scan(&mut self) {
        let root = PathBuf::from(&self.downloads.root);
        let (tx, rx) = unbounded::<Vec<EngineInfo>>();
        std::thread::spawn(move || {
            let engines = discover_engines(&root);
            let _ = tx.send(engines);
        });
        self.usync.engine_scan_rx = Some(rx);
        self.usync.scanning_engines = true;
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
        self.usync.maps.clear();
        self.usync.games.clear();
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
                let replies = self.state.apply(msg);
                self.send_cmds(replies);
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

    fn handle_unitsync_event(&mut self, ev: UnitsyncEvent) {
        match ev {
            UnitsyncEvent::Loaded(data) => {
                self.usync.loaded = true;
                self.usync.loading = false;
                self.usync.version = data.version.clone();
                self.usync.data_dir = data.writable_data_dir.clone();
                self.usync.maps = data.maps;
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
                self.state.log_console(format!(
                    "unitsync loaded: {} ({})",
                    data.path, data.version
                ));
            }
            UnitsyncEvent::LoadFailed(e) => {
                self.usync.loaded = false;
                self.usync.loading = false;
                self.usync.status = format!("Load failed: {e}");
                self.state.log_console(format!("unitsync load failed: {e}"));
                self.show_toast(format!("UnitSync load failed: {e}"));
            }
            UnitsyncEvent::Maps(maps) => {
                self.usync.maps = maps;
                self.usync.status = format!("Loaded {} maps", self.usync.maps.len());
            }
            UnitsyncEvent::Games(games) => {
                self.usync.games = games;
                self.usync.status = format!("Loaded {} games", self.usync.games.len());
            }
            UnitsyncEvent::MapInfo(info) => {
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
                self.usync.selected_map = Some(info);
            }
            UnitsyncEvent::Sides(sides) => {
                self.battle_sides = sides;
                self.state.log_console(format!(
                    "loaded {} sides for battle game",
                    self.battle_sides.len()
                ));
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
            UnitsyncEvent::Unloaded => {
                self.usync.loaded = false;
                self.usync.loading = false;
                self.usync.maps.clear();
                self.usync.games.clear();
                self.usync.status = "UnitSync unloaded".into();
            }
            UnitsyncEvent::Crashed(msg) => {
                self.usync.loaded = false;
                self.usync.loading = false;
                self.usync.status = format!("UnitSync worker crashed: {msg}");
                self.state.log_console(format!("unitsync worker crashed: {msg}"));
                self.show_toast(format!("UnitSync worker crashed (lobby is safe): {msg}"));
            }
            UnitsyncEvent::Error { op, message } => {
                self.state
                    .log_console(format!("unitsync {op} error: {message}"));
                if op == "load" {
                    self.usync.loading = false;
                    self.usync.loaded = false;
                    self.usync.status = format!("UnitSync error: {message}");
                    self.show_toast(format!("UnitSync {op}: {message}"));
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
            } => {
                if let Some(job) = self.downloads.jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Done;
                    job.message = message.clone();
                    if let Some(total) = job.total {
                        job.bytes = total;
                    }
                }
                self.state.log_console(format!("download finished: {message}"));
                self.show_toast(format!("Downloaded: {message}"));
                if refresh_engines {
                    self.start_engine_scan();
                }
                if refresh_unitsync && self.usync.loaded && !self.usync.path.is_empty() {
                    let path = self.usync.path.clone();
                    self.load_unitsync(path);
                }
            }
            DownloadMsg::Failed { id, error } => {
                if let Some(job) = self.downloads.jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Failed;
                    job.message = error.clone();
                }
                self.state.log_console(format!("download failed: {error}"));
                self.show_toast(format!("Download failed: {error}"));
            }
        }
    }

    fn poll_background(&mut self) {
        // Network events
        let events = self.client.drain();
        for ev in events {
            self.handle_net_event(ev);
        }
        // UnitSync events
        let uevents = self.unitsync.drain();
        for ev in uevents {
            self.handle_unitsync_event(ev);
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
                self.unitsync.list_sides(info.mod_name.clone());
            }
        } else if self.state.current_battle.is_none() {
            self.battle_sides.clear();
            self.battle_sides_game = None;
        }

        // Detached game process exit notifications.
        while let Ok(ev) = self.game_event_rx.try_recv() {
            self.handle_game_exit(ev);
        }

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
                ui.label(egui::RichText::new("●").color(dot_color));
                ui.label(status_text);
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
                        ui.label(
                            egui::RichText::new(msg)
                                .color(egui::Color32::from_rgb(245, 200, 110)),
                        );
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
                    (MainTab::Unitsync, "UnitSync"),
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
                ui.checkbox(&mut self.chat.show_irc_colors, "IRC colors");
                ui.checkbox(
                    &mut self.state.auto_accept_join_requests,
                    "Auto-accept battles",
                );
                ui.checkbox(&mut self.state.join_battle_as_player, "Join as player");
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
            MainTab::Downloads => self.downloads_view(ui),
            MainTab::Unitsync => self.unitsync_view(ui),
            MainTab::Console => self.console_view(ui),
        });
    }

    pub fn launch_game(&mut self) {
        let Some(cb) = self.state.current_battle.clone() else {
            self.show_toast("Not in a battle");
            return;
        };
        let Some(info) = self.state.battles.get(&cb.battle_id).cloned() else {
            self.show_toast("Battle info is not available");
            return;
        };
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
        self.poll_background();
        let ctx = ui.ctx().clone();
        self.top_bar(ui);
        self.side_bar(ui);
        self.central(ui);
        self.modals(&ctx);
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

