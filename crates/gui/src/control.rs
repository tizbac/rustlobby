// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in local control socket used to drive the GUI for automated tests.
//!
//! Disabled by default. Set `RUSTLOBBY_CONTROL_PORT=<port>` to listen on
//! `127.0.0.1:<port>`. Commands and replies are newline-delimited JSON.
//! Example:
//!   echo '{"cmd":"state"}' | nc 127.0.0.1 18250

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui;

pub struct ControlRequest {
    pub cmd: serde_json::Value,
    pub reply: Sender<serde_json::Value>,
}

pub struct ControlServer {
    pub rx: Receiver<ControlRequest>,
    ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl ControlServer {
    pub fn maybe_start() -> Option<Self> {
        let raw = std::env::var("RUSTLOBBY_CONTROL_PORT").ok()?;
        let port: u16 = raw.trim().parse().ok()?;
        if port == 0 {
            return None;
        }
        let listener = match TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("rustlobby control socket: bind 127.0.0.1:{port} failed: {e}");
                return None;
            }
        };
        let (tx, rx) = unbounded::<ControlRequest>();
        let ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
        let ctx_thread = ctx.clone();
        std::thread::Builder::new()
            .name("rustlobby-control".into())
            .spawn(move || {
                eprintln!("rustlobby control socket listening on 127.0.0.1:{port}");
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let tx = tx.clone();
                    let ctx = ctx_thread.clone();
                    std::thread::spawn(move || {
                        let Ok(read_stream) = stream.try_clone() else { return };
                        let reader = BufReader::new(read_stream);
                        for line in reader.lines() {
                            let Ok(line) = line else { break };
                            let line = line.trim();
                            if line.is_empty() {
                                continue;
                            }
                            let cmd: serde_json::Value = match serde_json::from_str(line) {
                                Ok(v) => v,
                                Err(e) => {
                                    let err = serde_json::json!({
                                        "ok": false,
                                        "error": format!("invalid JSON: {e}")
                                    });
                                    let _ = writeln!(stream, "{err}");
                                    let _ = stream.flush();
                                    continue;
                                }
                            };
                            let (reply_tx, reply_rx) = unbounded();
                            if tx.send(ControlRequest { cmd, reply: reply_tx }).is_err() {
                                break;
                            }
                            // Wake the egui event loop so the command is handled promptly.
                            if let Ok(guard) = ctx.lock() {
                                if let Some(ctx) = guard.as_ref() {
                                    ctx.request_repaint();
                                }
                            }
                            let response = match reply_rx.recv_timeout(Duration::from_secs(15)) {
                                Ok(v) => v,
                                Err(_) => serde_json::json!({
                                    "ok": false,
                                    "error": "timeout waiting for GUI"
                                }),
                            };
                            let _ = writeln!(stream, "{response}");
                            let _ = stream.flush();
                        }
                    });
                }
            })
            .ok()?;
        Some(Self { rx, ctx })
    }

    pub fn set_ctx(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.ctx.lock() {
            if guard.is_none() {
                *guard = Some(ctx);
            }
        }
    }
}

use crate::app::{ChatTab, LobbyApp, MainTab};
use lobby_core::{ChatTarget, ClientCommand};

impl LobbyApp {
    pub fn process_control_commands(&mut self, ctx: &egui::Context) {
        let Some(server) = self.control.as_ref() else {
            return;
        };
        server.set_ctx(ctx.clone());
        loop {
            let req = match self.control.as_ref().and_then(|s| s.rx.try_recv().ok()) {
                Some(r) => r,
                None => break,
            };
            let response = self.handle_control_request(&req.cmd, ctx);
            let _ = req.reply.send(response);
        }
    }

    fn handle_control_request(
        &mut self,
        cmd: &serde_json::Value,
        ctx: &egui::Context,
    ) -> serde_json::Value {
        let name = cmd.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        let s = |key: &str| cmd.get(key).and_then(|v| v.as_str()).map(str::to_string);
        let result: Result<serde_json::Value, String> = (|| match name {
            "ping" => Ok(serde_json::json!({"ok": true, "pong": true})),
            "state" => Ok(serde_json::json!({"ok": true, "state": self.control_state_json()})),
            "tab" => {
                let tab = s("tab").unwrap_or_default().to_ascii_lowercase();
                let parsed = match tab.as_str() {
                    "chat" => Some(MainTab::Chat),
                    "battles" => Some(MainTab::Battles),
                    "battle_room" | "battleroom" | "battle-room" | "battle" => {
                        Some(MainTab::BattleRoom)
                    }
                    "downloads" => Some(MainTab::Downloads),
                    "unitsync" | "unit_sync" => Some(MainTab::Unitsync),
                    "local" | "single" | "singleplayer" => Some(MainTab::Local),
                    "console" => Some(MainTab::Console),
                    _ => None,
                };
                match parsed {
                    Some(t) => {
                        self.main_tab = t;
                        Ok(serde_json::json!({"ok": true, "tab": format!("{t:?}")}))
                    }
                    None => Err(format!("unknown tab '{tab}'")),
                }
            }
            "login" => {
                if let Some(v) = s("host") {
                    self.login_host = v;
                }
                if let Some(v) = s("port") {
                    self.login_port = v;
                }
                if let Some(v) = s("username") {
                    self.login_user = v;
                }
                if let Some(v) = s("password") {
                    self.login_pass = v;
                }
                if let Some(v) = s("email") {
                    self.register_email = v;
                }
                if let Some(v) = cmd.get("register").and_then(|v| v.as_bool()) {
                    self.register_mode = v;
                }
                if let Some(v) = cmd.get("save_credentials").and_then(|v| v.as_bool()) {
                    self.save_credentials = v;
                }
                self.submit_login();
                Ok(serde_json::json!({
                    "ok": true,
                    "login_error": self.state.login_error,
                    "connection": format!("{:?}", self.state.connection),
                }))
            }
            "logout" | "disconnect" => {
                self.client.disconnect(Some("Leaving".into()));
                Ok(serde_json::json!({"ok": true}))
            }
            "open_host_form" => {
                self.open_host_form();
                Ok(serde_json::json!({"ok": true}))
            }
            "close_host_form" => {
                self.host_form.open = false;
                Ok(serde_json::json!({"ok": true}))
            }
            "host_battle" => {
                if !self.host_form.open {
                    self.open_host_form();
                }
                let mut form = std::mem::take(&mut self.host_form);
                let old_title = form.title.clone();
                if let Some(v) = s("title") {
                    form.title = v;
                } else if old_title.is_empty() {
                    form.title = "RustLobby battle".into();
                }
                if let Some(v) = s("map") {
                    form.map_name = v;
                    if let Some(m) = self
                        .usync
                        .maps
                        .iter()
                        .find(|m| m.name == form.map_name || crate::app::map_key(&m.name) == crate::app::map_key(&form.map_name))
                    {
                        if m.checksum != 0 {
                            form.map_hash = (m.checksum as i32).to_string();
                        }
                    }
                }
                if let Some(v) = s("mod") {
                    form.mod_name = v;
                    if let Some(g) = self.usync.games.iter().find(|g| {
                        g.name == form.mod_name
                            || crate::app::map_key(&g.name) == crate::app::map_key(&form.mod_name)
                            || crate::app::map_key(&g.short_name) == crate::app::map_key(&form.mod_name)
                    }) {
                        if g.checksum != 0 {
                            form.mod_hash = (g.checksum as i32).to_string();
                        }
                    }
                }
                if let Some(v) = s("map_hash") {
                    form.map_hash = v;
                }
                if let Some(v) = s("mod_hash") {
                    form.mod_hash = v;
                }
                if let Some(v) = s("engine") {
                    form.engine_name = v;
                }
                if let Some(v) = s("engine_version") {
                    form.engine_version = v;
                }
                if let Some(v) = s("port") {
                    form.port = v;
                }
                if let Some(v) = s("max_players") {
                    form.max_players = v;
                }
                if let Some(v) = s("password") {
                    form.password = v;
                }
                match crate::battles_view::build_open_battle_command(&form) {
                    Ok(cmd) => {
                        form.open = false;
                        self.host_form = form;
                        self.pending_switch_to_battle = true;
                        self.send_cmd(cmd);
                        Ok(serde_json::json!({"ok": true}))
                    }
                    Err(e) => {
                        self.host_form = form;
                        Err(e)
                    }
                }
            }
            "join_battle" => {
                let id = cmd
                    .get("id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| "missing integer id".to_string())? as i32;
                if !self.state.battles.contains_key(&id) {
                    Err(format!("battle {id} not found"))
                } else {
                    self.try_join_battle(id);
                    Ok(serde_json::json!({"ok": true}))
                }
            }
            "leave_battle" => {
                self.send_cmd(ClientCommand::LeaveBattle);
                Ok(serde_json::json!({"ok": true}))
            }
            "select_battle" => {
                let id = cmd.get("id").and_then(|v| v.as_i64()).map(|v| v as i32);
                self.battle_list.selected_battle = id;
                Ok(serde_json::json!({"ok": true}))
            }
            "chat_tab" => {
                let kind = s("kind").unwrap_or_else(|| "server".into()).to_ascii_lowercase();
                let name = s("name").or_else(|| s("channel")).or_else(|| s("user"));
                let tab = match kind.as_str() {
                    "server" => ChatTab::Server,
                    "channel" => ChatTab::Channel(lobby_core::canonical_channel(
                        &name.unwrap_or_default(),
                    )),
                    "private" => ChatTab::Private(name.unwrap_or_default()),
                    other => return Err(format!("unknown chat tab kind '{other}'")),
                };
                if !self.chat.tabs.contains(&tab) {
                    self.chat.tabs.push(tab.clone());
                }
                self.chat.active = Some(tab);
                self.main_tab = MainTab::Chat;
                Ok(serde_json::json!({"ok": true}))
            }
            "chat" => {
                let target = s("target").unwrap_or_else(|| "battle".into());
                let text = s("text").unwrap_or_default();
                let chat_target = match target.as_str() {
                    "battle" => ChatTarget::Battle,
                    "channel" => ChatTarget::Channel(s("name").or_else(|| s("channel")).unwrap_or_default()),
                    "private" => ChatTarget::Private(s("user").or_else(|| s("name")).unwrap_or_default()),
                    other => return Err(format!("unknown chat target '{other}'")),
                };
                let outgoing = crate::util::ascii_emoticons_to_utf(&text);
                let cmds = self
                    .state
                    .commands_for_input(self.protocol.as_ref(), &chat_target, &outgoing);
                self.send_cmds(cmds);
                Ok(serde_json::json!({"ok": true}))
            }
            "download_map" => {
                let map = s("map").ok_or_else(|| "missing map".to_string())?;
                self.start_map_download(map, false);
                Ok(serde_json::json!({"ok": true}))
            }
            "download_game" => {
                let game = s("game").or_else(|| s("mod")).ok_or_else(|| "missing game".to_string())?;
                self.start_game_download(game, false);
                Ok(serde_json::json!({"ok": true}))
            }
            "choose_content_dir" => {
                let path = s("path").ok_or_else(|| "missing path".to_string())?;
                self.choose_content_dir(&path);
                Ok(serde_json::json!({
                    "ok": self.content_dir_error.is_none(),
                    "error": self.content_dir_error,
                    "spring_root": self.downloads.root,
                    "content_dir_prompt_open": self.content_dir_prompt_open,
                }))
            }
            "download_latest_engine" => {
                self.start_engine_download(String::new(), true);
                Ok(serde_json::json!({"ok": true}))
            }
            "set_local" => {
                if let Some(t) = s("tab") {
                    self.local.tab = match t.as_str() {
                        "games" | "units" => crate::app::LocalTab::Games,
                    "tech" | "tech_tree" => crate::app::LocalTab::TechTree,
                        "replays" => crate::app::LocalTab::Replays,
                        _ => crate::app::LocalTab::Maps,
                    };
                }
                if let Some(g) = s("game") {
                    if self.local.game != g {
                        self.local.game = g;
                        self.local.unit_selected = None;
                        self.local.bots.clear();
                        self.local.skirmish_ais.clear();
                        self.local.skirmish_ais_game.clear();
                        self.local.skirmish_ais_loading = false;
                        self.local.skirmish_ais_error = None;
                        self.local.sides.clear();
                        self.local.sides_game.clear();
                    }
                }
                if let Some(m) = s("map") {
                    self.local.map_selected = Some(m);
                }
                if let Some(e) = s("engine") {
                    self.local.engine = e;
                }
                if let Some(tv) = s("tech_vertical") {
                    self.local.tech_vertical = matches!(tv.as_str(), "1" | "true" | "yes");
                    self.local.tech_hover = None;
                    self.local.tech_fitted = false;
                }
                if let Some(tf) = s("tech_faction") {
                    self.local.tech_faction = tf;
                    self.local.tech_hover = None;
                    self.local.tech_fitted = false;
                }
                if let Some(u) = s("unit") {
                    self.local.unit_selected = Some(u.clone());
                    crate::app::start_unit_model(self, &u);
                }
                Ok(serde_json::json!({"ok": true}))
            }
            "preload_previews" => {
                let maps: Vec<String> = self.usync.maps.iter().map(|m| m.name.clone()).collect();
                let count = maps.len();
                let ctx = ctx.clone();
                for m in maps {
                    if !crate::app::load_map_preview_cached(self, &ctx, &m) {
                        self.request_map_preview(&m);
                    }
                }
                Ok(serde_json::json!({"ok": true, "maps": count}))
            }
            "unit_model_state" => Ok(serde_json::json!({
                "ok": true,
                "unit": self.local.model_unit,
                "loaded": self.local.model.is_some(),
                "loading": self.local.model_loading,
                "error": self.local.model_error,
            })),
            "download_engine" => {
                let version = s("version").unwrap_or_default();
                self.start_engine_download(version, false);
                Ok(serde_json::json!({"ok": true}))
            }
            "set_ui" => {
                if let Some(v) = cmd.get("show_irc_colors").and_then(|v| v.as_bool()) {
                    self.chat.show_irc_colors = v;
                }
                if let Some(v) = cmd.get("auto_accept_join_requests").and_then(|v| v.as_bool()) {
                    self.state.auto_accept_join_requests = v;
                }
                if let Some(v) = cmd.get("join_battle_as_player").and_then(|v| v.as_bool()) {
                    self.state.join_battle_as_player = v;
                }
                if let Some(v) = cmd.get("autostart_game").and_then(|v| v.as_bool()) {
                    self.autostart_game = v;
                }
                Ok(serde_json::json!({"ok": true}))
            }
            "quit" => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                Ok(serde_json::json!({"ok": true}))
            }
            other => Err(format!("unknown command '{other}'")),
        })();
        match result {
            Ok(mut v) => {
                if v.get("ok").is_none() {
                    v["ok"] = serde_json::Value::Bool(true);
                }
                v
            }
            Err(e) => serde_json::json!({"ok": false, "error": e}),
        }
    }

    fn control_state_json(&self) -> serde_json::Value {
        let tab = format!("{:?}", self.main_tab);
        let connection = format!("{:?}", self.state.connection);
        let chat_target = self.chat.active.as_ref().map(|t| match t {
            ChatTab::Server => "server".to_string(),
            ChatTab::Channel(c) => format!("channel:{c}"),
            ChatTab::Private(u) => format!("private:{u}"),
        });
        let current_battle = self.state.current_battle.as_ref().map(|cb| {
            let info = self.state.battles.get(&cb.battle_id).cloned().unwrap_or_default();
            let members: Vec<_> = cb
                .members
                .values()
                .map(|m| {
                    let user = self.state.users.get(&m.username);
                    serde_json::json!({
                        "username": m.username,
                        "team": m.status.id,
                        "ally": m.status.ally,
                        "side": m.status.side,
                        "ready": m.status.ready,
                        "playing": m.status.mode,
                        "ingame": user.is_some_and(|u| u.status.ingame),
                        "rank": user.map(|u| u.status.rank),
                        "country": user.map(|u| u.country.clone()).unwrap_or_default(),
                        "handicap": m.status.handicap,
                        "team_color": m.team_color,
                        "is_host": m.username == info.host,
                    })
                })
                .collect();
            let bots: Vec<_> = cb
                .bots
                .values()
                .map(|b| {
                    serde_json::json!({
                        "name": b.name,
                        "owner": b.owner,
                        "team": b.status.id,
                        "ally": b.status.ally,
                        "team_color": b.team_color,
                        "ai": b.ai,
                    })
                })
                .collect();
            let start_rects: Vec<_> = cb
                .start_rects
                .iter()
                .map(|(ally, r)| {
                    serde_json::json!({
                        "ally": ally,
                        "left": r.left,
                        "top": r.top,
                        "right": r.right,
                        "bottom": r.bottom,
                    })
                })
                .collect();
            let script_tags: serde_json::Map<String, serde_json::Value> = cb
                .script_tags
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();
            let chat: Vec<_> = cb
                .chat
                .iter()
                .rev()
                .take(40)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|l| {
                    serde_json::json!({
                        "timestamp": l.timestamp.format("%H:%M:%S").to_string(),
                        "kind": format!("{:?}", l.kind),
                        "username": l.username,
                        "text": l.text,
                    })
                })
                .collect();
            serde_json::json!({
                "battle_id": cb.battle_id,
                "title": info.title,
                "host": info.host,
                "map": info.map,
                "mod_name": info.mod_name,
                "engine": info.engine,
                "version": info.version,
                "max_players": info.max_players,
                "locked": info.locked,
                "spectators": info.spectators,
                "am_host": cb.am_host,
                "script_password": cb.script_password,
                "members": members,
                "bots": bots,
                "start_rects": start_rects,
                "script_tags": script_tags,
                "chat": chat,
            })
        });
        let battles: Vec<_> = self
            .state
            .battles
            .values()
            .map(|b| {
                serde_json::json!({
                    "id": b.id,
                    "title": b.title,
                    "host": b.host,
                    "map": b.map,
                    "mod_name": b.mod_name,
                    "engine": b.engine,
                    "version": b.version,
                    "players": b.users.len(),
                    "max_players": b.max_players,
                    "spectators": b.spectators,
                    "passworded": b.passworded,
                    "locked": b.locked,
                })
            })
            .collect();
        let downloads: Vec<_> = self
            .downloads
            .jobs
            .iter()
            .map(|j| {
                serde_json::json!({
                    "id": j.id,
                    "label": j.label,
                    "state": format!("{:?}", j.state),
                    "bytes": j.bytes,
                    "total": j.total,
                    "message": j.message,
                    "resource_key": j.resource_key,
                })
            })
            .collect();
        let active_chat: Vec<_> = self
            .chat
            .active
            .as_ref()
            .map(|t| match t {
                ChatTab::Server => self.state.server_messages.iter().rev().take(30).cloned().collect::<Vec<_>>().into_iter().rev().map(|l| serde_json::json!({"timestamp": l.timestamp.format("%H:%M:%S").to_string(), "kind": format!("{:?}", l.kind), "username": l.username, "text": l.text})).collect(),
                ChatTab::Channel(c) => self.state.channels.get(c).map(|ch| ch.messages.iter().rev().take(30).cloned().collect::<Vec<_>>().into_iter().rev().map(|l| serde_json::json!({"timestamp": l.timestamp.format("%H:%M:%S").to_string(), "kind": format!("{:?}", l.kind), "username": l.username, "text": l.text})).collect()).unwrap_or_default(),
                ChatTab::Private(u) => self.state.private_chats.get(u).map(|ch| ch.iter().rev().take(30).cloned().collect::<Vec<_>>().into_iter().rev().map(|l| serde_json::json!({"timestamp": l.timestamp.format("%H:%M:%S").to_string(), "kind": format!("{:?}", l.kind), "username": l.username, "text": l.text})).collect()).unwrap_or_default(),
            })
            .unwrap_or_default();
        let info = self.state.current_battle_info().cloned();
        let map_installed = info
            .as_ref()
            .map(|i| self.map_is_installed(&i.map))
            .unwrap_or(false);
        let game_installed = info
            .as_ref()
            .map(|i| self.game_is_installed(&i.mod_name))
            .unwrap_or(false);
        let previews_loaded: Vec<_> = self.map_previews.keys().cloned().collect();
        let channels: Vec<_> = self
            .state
            .channels
            .values()
            .map(|ch| {
                serde_json::json!({
                    "name": ch.name,
                    "display_name": lobby_core::display_channel(&ch.name),
                    "joined": ch.joined,
                    "topic": ch.topic,
                    "topic_user": ch.topic_user,
                    "users": ch.users.len(),
                    "messages": ch.messages.len(),
                })
            })
            .collect();
        let chat_tabs: Vec<_> = self
            .chat
            .tabs
            .iter()
            .map(|t| match t {
                ChatTab::Server => "server".to_string(),
                ChatTab::Channel(c) => format!("channel:{c}"),
                ChatTab::Private(u) => format!("private:{u}"),
            })
            .collect();
        let local_bots: Vec<_> = self
            .local
            .bots
            .iter()
            .map(|b| {
                serde_json::json!({
                    "name": b.name,
                    "ai_name": b.ai_name,
                    "ai_version": b.ai_version,
                    "team": b.team,
                    "ally": b.ally,
                    "side": b.side,
                    "handicap": b.handicap,
                    "team_color": b.team_color,
                })
            })
            .collect();
        let skirmish_ais: Vec<_> = self
            .local
            .skirmish_ais
            .iter()
            .map(|a| {
                serde_json::json!({
                    "name": a.name,
                    "short_name": a.short_name,
                    "version": a.version,
                    "key": a.key(),
                    "label": a.label(),
                })
            })
            .collect();
        let usync_json = serde_json::json!({
            "loaded": self.usync.loaded,
            "loading": self.usync.loading,
            "path": self.usync.path,
            "status": self.usync.status,
            "version": self.usync.version,
            "maps": self.usync.maps.len(),
            "games": self.usync.games.len(),
            "engines": self.usync.engines.len(),
            "map_previews_loaded": previews_loaded.len(),
            "map_previews_failed": self.map_preview_failed.iter().cloned().collect::<Vec<_>>(),
            "map_layers_loaded": self.map_layers.len(),
            "auto_download_started": self.auto_download_started.iter().cloned().collect::<Vec<_>>(),
            "resource_downloads_running": self.resource_downloads_running.iter().cloned().collect::<Vec<_>>(),
        });
        let console_tail: Vec<_> = self
            .state
            .console
            .iter()
            .rev()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        serde_json::json!({
            "tab": tab,
            "connection": connection,
            "logged_in": self.state.logged_in,
            "username": self.state.username,
            "server_addr": self.state.server_addr,
            "login_error": self.state.login_error,
            "main_tab": tab,
            "chat_active": chat_target,
            "chat_input": self.chat.input,
            "battle_room_chat_input": self.battle_room.chat_input,
            "current_battle": current_battle,
            "battles": battles,
            "selected_battle": self.battle_list.selected_battle,
            "host_form_open": self.host_form.open,
            "content_dir_prompt_open": self.content_dir_prompt_open,
            "spring_root": self.downloads.root,
            "map_installed": map_installed,
            "autostart_game": self.autostart_game,
            "auto_launch_done": self.auto_launch_done,
            "battle_sides": self.battle_sides,
            "battle_side_pictures": self.battle_side_pictures.keys().cloned().collect::<Vec<_>>(),
            "game_installed": game_installed,
            "local_games": self
                .usync
                .games
                .iter()
                .take(200)
                .map(|g| g.name.clone())
                .collect::<Vec<_>>(),
            "local_units": self
                .local
                .units
                .iter()
                .take(60)
                .map(|u| u.name.clone())
                .collect::<Vec<_>>(),
            "local_selected_unit": self.local.unit_selected.clone(),
            "local_bots": local_bots,
            "skirmish_ais": skirmish_ais,
            "skirmish_ais_loading": self.local.skirmish_ais_loading,
            "skirmish_ais_error": self.local.skirmish_ais_error,
            "low_disk_warning": self.low_disk_warning,
            "scan_warnings": self.usync.scan_warnings,
            "usync": usync_json,
            "downloads": downloads,
            "active_chat": active_chat,
            "channels": channels,
            "chat_tabs": chat_tabs,
            "toast": self.toast.as_ref().map(|(m, _)| m.clone()),
            "console_tail": console_tail,
        })
    }
}
