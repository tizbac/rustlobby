// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use chrono::{DateTime, Local};
use lobby_protocol::{
    AddUserInfo, BattleOpenedInfo, BattleStatus, BotInfo, ClientCommand, ClientStatus,
    LobbyProtocol, ServerMessage, StartRect,
};

pub const MAX_CHAT_LINES: usize = 2000;
pub const MAX_CONSOLE_LINES: usize = 4000;

/// 16-color battle palette in Spring's 0x00BBGGRR integer format.
pub const BATTLE_COLOR_PALETTE: [i32; 16] = [
    0x0000_00cc, // red-ish (BGR: R=cc)
    0x00cc_0000, // blue
    0x0000_ff00, // green
    0x0000_ffff, // yellow
    0x00ff_ea00, // cyan
    0x00ff_00f7, // magenta
    0x0000_73ff, // orange
    0x00ff_0080, // purple
    0x0077_b300, // teal
    0x0000_bf00, // amber
    0x00ff_9500, // sky blue
    0x0087_16d9, // pink
    0x0000_cc88, // lime
    0x0066_66ff, // salmon
    0x00ff_6666, // periwinkle
    0x0000_a600, // green
];

/// Spring distinguishes channel names without a leading `#` on the wire
/// (the server strips it from JOIN), while lobbies display them as `#name`.
/// Internally we keep the canonical wire form without `#`.
pub fn canonical_channel(name: &str) -> String {
    name.trim().trim_start_matches('#').to_string()
}

/// Spring lobbies commonly escape newlines in channel topics as a literal
/// `\n`. Decode those for display/state so the UI never shows "\n".
pub fn decode_topic(raw: &str) -> String {
    raw.replace("\\r\\n", "\n")
        .replace("\\n", "\n")
        .replace("\\r", "")
        .trim_end()
        .to_string()
}

pub fn display_channel(name: &str) -> String {
    if name.starts_with("__battle__") || name.starts_with('@') || name.starts_with('#') {
        name.to_string()
    } else {
        format!("#{name}")
    }
}

pub fn spring_color(r: u8, g: u8, b: u8) -> i32 {
    ((b as i32) << 16) | ((g as i32) << 8) | (r as i32)
}

pub fn decode_spring_color(color: i32) -> (u8, u8, u8) {
    let c = color as u32;
    ((c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatKind {
    Normal,
    Action,
    Join,
    Leave,
    Info,
    Error,
    Server,
    Battle,
    Private,
}

#[derive(Debug, Clone)]
pub struct ChatLine {
    pub timestamp: DateTime<Local>,
    pub kind: ChatKind,
    pub username: Option<String>,
    pub text: String,
}

impl ChatLine {
    pub fn new(kind: ChatKind, username: Option<String>, text: impl Into<String>) -> Self {
        Self {
            timestamp: Local::now(),
            kind,
            username,
            text: text.into(),
        }
    }

    pub fn plain(&self) -> String {
        match (&self.username, self.kind) {
            (Some(u), ChatKind::Normal | ChatKind::Battle) => format!("{u}: {}", self.text),
            (Some(u), ChatKind::Private) => format!("{u}: {}", self.text),
            (Some(u), ChatKind::Action) => format!("* {u} {}", self.text),
            (Some(u), ChatKind::Join) => format!("* {u} has joined"),
            (Some(u), ChatKind::Leave) => format!("* {u} has left"),
            _ => self.text.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UserState {
    pub username: String,
    pub country: String,
    pub user_id: Option<u64>,
    pub agent: String,
    pub status: ClientStatus,
}

#[derive(Debug, Clone, Default)]
pub struct ChannelState {
    pub name: String,
    pub topic: String,
    pub topic_user: String,
    pub users: BTreeSet<String>,
    pub messages: VecDeque<ChatLine>,
    /// True when this channel was seen in the CHANNELS directory listing.
    pub listed: bool,
    /// True when we are currently joined to this channel.
    pub joined: bool,
    pub user_count: Option<u32>,
}

impl ChannelState {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            name,
            ..Default::default()
        }
    }

    pub fn push_line(&mut self, line: ChatLine) {
        self.messages.push_back(line);
        while self.messages.len() > MAX_CHAT_LINES {
            self.messages.pop_front();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct BattleState {
    pub id: i32,
    pub battle_type: i32,
    pub nat_type: i32,
    pub host: String,
    pub ip: String,
    pub port: u16,
    pub max_players: u32,
    pub passworded: bool,
    pub rank: u8,
    pub map_hash: i32,
    pub engine: String,
    pub version: String,
    pub map: String,
    pub title: String,
    pub mod_name: String,
    pub channel_name: Option<String>,
    pub spectators: u32,
    pub locked: bool,
    pub users: BTreeSet<String>,
    pub bots: BTreeSet<String>,
}

impl BattleState {
    pub fn from_opened(info: BattleOpenedInfo) -> Self {
        let mut users = BTreeSet::new();
        users.insert(info.host.clone());
        Self {
            id: info.battle_id,
            battle_type: info.battle_type,
            nat_type: info.nat_type,
            host: info.host,
            ip: info.ip,
            port: info.port,
            max_players: info.max_players,
            passworded: info.passworded,
            rank: info.rank,
            map_hash: info.map_hash,
            engine: info.engine,
            version: info.version,
            map: info.map,
            title: info.title,
            mod_name: info.mod_name,
            channel_name: info.channel_name,
            spectators: 0,
            locked: false,
            users,
            bots: BTreeSet::new(),
        }
    }

    pub fn player_count(&self) -> usize {
        self.users.len().saturating_sub(self.spectators as usize)
    }
}

#[derive(Debug, Clone)]
pub struct BattleMember {
    pub username: String,
    pub status: BattleStatus,
    pub team_color: i32,
}

#[derive(Debug, Clone)]
pub struct CurrentBattle {
    pub battle_id: i32,
    pub hash_code: String,
    pub channel_name: Option<String>,
    pub script_password: Option<String>,
    pub script_tags: BTreeMap<String, String>,
    pub start_rects: BTreeMap<u8, StartRect>,
    pub members: BTreeMap<String, BattleMember>,
    pub bots: BTreeMap<String, BotInfo>,
    pub chat: VecDeque<ChatLine>,
    pub disabled_units: BTreeSet<String>,
    pub am_host: bool,
}

impl CurrentBattle {
    pub fn new(battle_id: i32, hash_code: String, channel_name: Option<String>, am_host: bool) -> Self {
        Self {
            battle_id,
            hash_code,
            channel_name,
            script_password: None,
            script_tags: BTreeMap::new(),
            start_rects: BTreeMap::new(),
            members: BTreeMap::new(),
            bots: BTreeMap::new(),
            chat: VecDeque::new(),
            disabled_units: BTreeSet::new(),
            am_host,
        }
    }

    pub fn push_line(&mut self, line: ChatLine) {
        self.chat.push_back(line);
        while self.chat.len() > MAX_CHAT_LINES {
            self.chat.pop_front();
        }
    }

    pub fn players(&self) -> Vec<&BattleMember> {
        self.members
            .values()
            .filter(|m| m.status.mode)
            .collect()
    }

    pub fn spectators(&self) -> Vec<&BattleMember> {
        self.members
            .values()
            .filter(|m| !m.status.mode)
            .collect()
    }

    pub fn used_teams(&self) -> HashSet<u8> {
        let mut used = HashSet::new();
        for m in self.members.values() {
            if m.status.mode {
                used.insert(m.status.id);
            }
        }
        for b in self.bots.values() {
            if b.status.mode {
                used.insert(b.status.id);
            }
        }
        used
    }

    pub fn used_allies(&self) -> HashSet<u8> {
        let mut used = HashSet::new();
        for m in self.members.values() {
            if m.status.mode {
                used.insert(m.status.ally);
            }
        }
        for b in self.bots.values() {
            if b.status.mode {
                used.insert(b.status.ally);
            }
        }
        used
    }

    pub fn used_colors(&self) -> HashSet<i32> {
        let mut used = HashSet::new();
        for m in self.members.values() {
            if m.username != "" && m.team_color != 0 {
                used.insert(m.team_color);
            }
        }
        used
    }

    pub fn available_team(&self) -> u8 {
        let used = self.used_teams();
        (0..16).find(|i| !used.contains(i)).unwrap_or(0)
    }

    pub fn available_ally(&self) -> u8 {
        let used = self.used_allies();
        (0..16).find(|i| !used.contains(i)).unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTarget {
    Channel(String),
    Private(String),
    Battle,
}

#[derive(Debug, Clone, Default)]
pub struct LobbyState {
    pub connection: ConnectionState,
    pub server_addr: String,
    pub server_name: String,
    pub server_version: String,
    pub username: String,
    pub my_user_id: Option<u64>,
    pub logged_in: bool,
    pub login_complete: bool,
    pub login_error: Option<String>,
    pub agreement: Vec<String>,
    pub agreement_open: bool,
    pub motd: Vec<String>,
    pub register_status: Option<String>,
    pub comp_flags: Vec<String>,

    pub users: BTreeMap<String, UserState>,
    pub channels: BTreeMap<String, ChannelState>,
    pub private_chats: BTreeMap<String, VecDeque<ChatLine>>,
    pub battles: BTreeMap<i32, BattleState>,
    pub current_battle: Option<CurrentBattle>,
    pub pending_script_password: Option<String>,

    pub friends: BTreeSet<String>,
    pub friend_requests: BTreeMap<String, Option<String>>,
    pub ignores: BTreeMap<String, Option<String>>,

    pub server_messages: VecDeque<ChatLine>,
    pub console: VecDeque<String>,
    pub last_failed: Option<String>,

    pub auto_accept_join_requests: bool,
    pub join_battle_as_player: bool,
    pub preferred_color: i32,
    pub default_channels: Vec<String>,

    pub rtt_ms: Option<u64>,
    pub last_ping_sent: Option<Instant>,
    pub last_ping_payload: Option<String>,
    pub pong_count: u64,
    pub ping_counter: u64,

    /// Updates since the UI last looked (used to scroll/select new chats).
    pub joined_channel_event: Option<(String, u64)>,
    pub private_message_event: Option<(String, u64)>,
    pub ring_event: Option<(String, u64)>,
    pub ring_counter: u64,
}

impl LobbyState {
    pub fn new() -> Self {
        Self {
            auto_accept_join_requests: true,
            join_battle_as_player: true,
            preferred_color: 0,
            default_channels: vec!["#main".into()],
            ..Default::default()
        }
    }

    pub fn log_console(&mut self, line: impl Into<String>) {
        let ts = Local::now().format("%H:%M:%S");
        self.console.push_back(format!("[{ts}] {}", line.into()));
        while self.console.len() > MAX_CONSOLE_LINES {
            self.console.pop_front();
        }
    }

    pub fn log_outgoing(&mut self, protocol: &dyn LobbyProtocol, cmd: &ClientCommand) {
        match protocol.encode(cmd) {
            Ok(line) => {
                // Never print passwords/hashes in the console.
                let safe = match cmd {
                    ClientCommand::Login { .. } => "<LOGIN with password hash>".to_string(),
                    ClientCommand::Register { .. } => "<REGISTER with password hash>".to_string(),
                    ClientCommand::ChangePassword { .. } => "<CHANGEPASSWORD with hashes>".to_string(),
                    _ => line,
                };
                self.log_console(format!("-> {safe}"));
            }
            Err(e) => self.log_console(format!("-> encode error: {e}")),
        }
    }

    pub fn log_incoming_raw(&mut self, line: &str) {
        self.log_console(format!("<- {line}"));
    }

    pub fn login_command(&mut self, protocol: &dyn LobbyProtocol, password: &str) -> ClientCommand {
        let hash = protocol.hash_password(password);
        ClientCommand::Login {
            username: self.username.clone(),
            password_hash: hash,
            local_ip: String::new(),
            agent: format!("rustlobby-{}", env!("CARGO_PKG_VERSION")),
            client_id: 0,
            compat_flags: protocol.default_compat_flags(),
        }
    }

    pub fn register_command(
        &mut self,
        protocol: &dyn LobbyProtocol,
        username: &str,
        password: &str,
        email: &str,
    ) -> ClientCommand {
        ClientCommand::Register {
            username: username.trim().to_string(),
            password_hash: protocol.hash_password(password),
            email: email.trim().to_string(),
        }
    }

    fn push_server_line(&mut self, kind: ChatKind, text: impl Into<String>) {
        self.server_messages
            .push_back(ChatLine::new(kind, None, text));
        while self.server_messages.len() > MAX_CHAT_LINES {
            self.server_messages.pop_front();
        }
    }

    fn push_channel_line(&mut self, channel: &str, line: ChatLine) {
        let entry = self
            .channels
            .entry(channel.to_string())
            .or_insert_with(|| ChannelState::new(channel));
        entry.push_line(line);
    }

    fn push_private_line(&mut self, username: &str, line: ChatLine) {
        let log = self
            .private_chats
            .entry(username.to_string())
            .or_default();
        log.push_back(line);
        while log.len() > MAX_CHAT_LINES {
            log.pop_front();
        }
    }

    fn is_battle_channel(&self, channel: &str) -> bool {
        self.current_battle
            .as_ref()
            .and_then(|b| b.channel_name.as_deref())
            .is_some_and(|c| c == channel)
    }

    fn push_battle_line(&mut self, line: ChatLine) {
        if let Some(b) = self.current_battle.as_mut() {
            b.push_line(line);
        }
    }

    pub fn current_battle_info(&self) -> Option<&BattleState> {
        let id = self.current_battle.as_ref()?.battle_id;
        self.battles.get(&id)
    }

    pub fn me(&self) -> Option<&UserState> {
        self.users.get(&self.username)
    }

    pub fn my_battle_member(&self) -> Option<&BattleMember> {
        self.current_battle
            .as_ref()?
            .members
            .get(&self.username)
    }

    pub fn active_channel_names(&self) -> Vec<String> {
        self.channels
            .values()
            .filter(|c| c.joined)
            .map(|c| c.name.clone())
            .collect()
    }

    /// Apply one decoded server message, updating state and returning any
    /// automatic protocol replies (initial login commands, battle status, ...).
    pub fn apply(&mut self, msg: ServerMessage) -> Vec<ClientCommand> {
        let mut out = Vec::new();
        match msg {
            ServerMessage::Greeting(parts) => {
                if parts.len() >= 2 {
                    self.server_name = parts[0].clone();
                    self.server_version = parts[1].clone();
                }
                self.connection = ConnectionState::Connected;
                self.log_console(format!("server greeting: {}", parts.join(" ")));
            }
            ServerMessage::Redirect(url) => {
                self.login_error = Some(format!("Redirected to {url}"));
            }
            ServerMessage::Accepted { username } => {
                self.username = username;
                self.logged_in = true;
                self.login_error = None;
                self.log_console(format!("logged in as {}", self.username));
            }
            ServerMessage::Denied { reason } => {
                self.logged_in = false;
                self.login_error = Some(reason.clone());
                self.log_console(format!("login denied: {reason}"));
            }
            ServerMessage::Queued { raw } => {
                self.log_console(format!("login queued: {raw}"));
            }
            ServerMessage::Agreement { line } => {
                self.agreement_open = true;
                self.agreement.push(line);
            }
            ServerMessage::AgreementEnd => {
                self.agreement_open = true;
            }
            ServerMessage::Motd { line } => {
                self.motd.push(line.clone());
                self.push_server_line(ChatKind::Server, line);
            }
            ServerMessage::LoginInfoEnd => {
                self.login_complete = true;
                self.push_server_line(ChatKind::Info, "Login info complete.");
                out.push(ClientCommand::Ping { reply: None });
                out.push(ClientCommand::Channels);
                out.push(ClientCommand::FriendList);
                out.push(ClientCommand::FriendRequestList);
                out.push(ClientCommand::IgnoreList);
                let already: HashSet<String> = self
                    .channels
                    .values()
                    .filter(|c| c.joined)
                    .map(|c| c.name.clone())
                    .collect();
                for ch in self.default_channels.clone() {
                    let ch = canonical_channel(&ch);
                    if !ch.is_empty() && !already.contains(&ch) {
                        out.push(ClientCommand::Join {
                            channel: ch,
                            key: None,
                        });
                    }
                }
            }
            ServerMessage::AddUser(info) => self.apply_add_user(info),
            ServerMessage::RemoveUser { username } => {
                self.users.remove(&username);
                for ch in self.channels.values_mut() {
                    ch.users.remove(&username);
                }
                if let Some(b) = self.current_battle.as_mut() {
                    b.members.remove(&username);
                }
            }
            ServerMessage::ClientStatus { username, status } => {
                let user = self
                    .users
                    .entry(username.clone())
                    .or_insert_with(|| UserState {
                        username: username.clone(),
                        ..Default::default()
                    });
                user.status = status;
            }
            ServerMessage::Channel {
                name,
                user_count,
                topic,
            } => {
                let name = canonical_channel(&name);
                let ch = self
                    .channels
                    .entry(name.clone())
                    .or_insert_with(|| ChannelState::new(name.clone()));
                ch.listed = true;
                ch.user_count = Some(user_count);
                if let Some(t) = topic {
                    if !t.is_empty() {
                        ch.topic = decode_topic(&t);
                    }
                }
            }
            ServerMessage::ChannelsEnd => {}
            ServerMessage::ChannelTopic {
                channel,
                user,
                topic,
            } => {
                let channel = canonical_channel(&channel);
                let (topic_user, topic) = if topic.is_empty() && !user.is_empty() {
                    // Legacy 2-field CHANNELTOPIC <channel> <topic>
                    (String::new(), user)
                } else {
                    (user, topic)
                };
                let ch = self
                    .channels
                    .entry(channel.clone())
                    .or_insert_with(|| ChannelState::new(channel.clone()));
                ch.topic = decode_topic(&topic);
                ch.topic_user = topic_user;
            }
            ServerMessage::Join { channel } => {
                let channel = canonical_channel(&channel);
                let ch = self
                    .channels
                    .entry(channel.clone())
                    .or_insert_with(|| ChannelState::new(channel.clone()));
                ch.joined = true;
                ch.listed = false;
                self.joined_channel_event = Some((channel.clone(), self.pong_count + 1));
                // Ensure our own user is listed
                if !self.username.is_empty() {
                    ch.users.insert(self.username.clone());
                }
            }
            ServerMessage::Joined { channel, username } => {
                let channel = canonical_channel(&channel);
                {
                    let ch = self
                        .channels
                        .entry(channel.clone())
                        .or_insert_with(|| ChannelState::new(channel.clone()));
                    ch.users.insert(username.clone());
                    if username != self.username {
                        ch.push_line(ChatLine::new(ChatKind::Join, Some(username.clone()), ""));
                    }
                }
                self.users.entry(username.clone()).or_insert_with(|| UserState {
                    username,
                    ..Default::default()
                });
            }
            ServerMessage::JoinFailed { target, reason } => {
                self.last_failed = Some(format!("JOINFAILED: {reason}"));
                self.push_server_line(ChatKind::Error, format!("JOINFAILED: {reason}"));
                if let Some(t) = target {
                    let t = canonical_channel(&t);
                    if let Some(ch) = self.channels.get_mut(&t) {
                        ch.listed = false;
                    }
                }
            }
            ServerMessage::Left {
                channel,
                username,
                reason,
            } => {
                let channel = canonical_channel(&channel);
                let is_me = username == self.username;
                let mut remove_channel = false;
                if let Some(ch) = self.channels.get_mut(&channel) {
                    ch.users.remove(&username);
                    if username != self.username || reason.is_none() {
                        let mut line =
                            ChatLine::new(ChatKind::Leave, Some(username.clone()), "");
                        if let Some(r) = reason.as_ref().filter(|r| !r.is_empty()) {
                            line.text = format!("left: {r}");
                        }
                        if username != self.username {
                            ch.push_line(line);
                        }
                    }
                    if is_me {
                        ch.joined = false;
                        ch.listed = false;
                        if channel.starts_with("__battle__") {
                            remove_channel = true;
                        }
                    }
                }
                if remove_channel {
                    self.channels.remove(&channel);
                }
            }
            ServerMessage::Clients { channel, users } => {
                let channel = canonical_channel(&channel);
                let ch = self
                    .channels
                    .entry(channel.clone())
                    .or_insert_with(|| ChannelState::new(channel.clone()));
                ch.users = users.into_iter().collect();
                for u in ch.users.clone() {
                    self.users.entry(u.clone()).or_insert_with(|| UserState {
                        username: u,
                        ..Default::default()
                    });
                }
            }
            ServerMessage::ClientsFrom {
                channel,
                bridge: _,
                users,
            } => {
                let channel = canonical_channel(&channel);
                for u in users {
                    let ch = self
                        .channels
                        .entry(channel.clone())
                        .or_insert_with(|| ChannelState::new(channel.clone()));
                    ch.users.insert(u);
                }
            }
            ServerMessage::Said {
                channel,
                username,
                message,
            } => {
                let channel = canonical_channel(&channel);
                self.on_channel_said(&channel, &username, &message, false)
            }
            ServerMessage::SaidEx {
                channel,
                username,
                message,
            } => {
                let channel = canonical_channel(&channel);
                self.on_channel_said(&channel, &username, &message, true)
            }
            ServerMessage::SaidFrom {
                channel,
                username,
                message,
            } => {
                let channel = canonical_channel(&channel);
                self.on_channel_said(&channel, &username, &message, false)
            }
            ServerMessage::SaidPrivate { username, message } => {
                self.push_private_line(
                    &username,
                    ChatLine::new(ChatKind::Private, Some(username.clone()), message),
                );
                self.private_message_event = Some((username.clone(), self.ping_counter + 1));
                self.ping_counter = self.ping_counter.wrapping_add(1);
            }
            ServerMessage::SaidPrivateEx { username, message } => {
                self.push_private_line(
                    &username,
                    ChatLine::new(ChatKind::Action, Some(username.clone()), message),
                );
            }
            ServerMessage::SayPrivate { username, message } => {
                self.push_private_line(
                    &username,
                    ChatLine::new(ChatKind::Private, Some(self.username.clone()), message),
                );
            }
            ServerMessage::SayPrivateEx { username, message } => {
                self.push_private_line(
                    &username,
                    ChatLine::new(ChatKind::Action, Some(self.username.clone()), message),
                );
            }
            ServerMessage::SaidBattle { username, message } => {
                self.push_battle_line(ChatLine::new(
                    ChatKind::Battle,
                    Some(username),
                    message,
                ));
            }
            ServerMessage::SaidBattleEx { username, message } => {
                self.push_battle_line(ChatLine::new(ChatKind::Action, Some(username), message));
            }
            ServerMessage::BattleOpened(info) => {
                let battle = BattleState::from_opened(info);
                self.battles.insert(battle.id, battle);
            }
            ServerMessage::UpdateBattleInfo {
                battle_id,
                spectators,
                locked,
                map_hash,
                map_name,
            } => {
                if let Some(b) = self.battles.get_mut(&battle_id) {
                    b.spectators = spectators;
                    b.locked = locked;
                    b.map_hash = map_hash;
                    b.map = map_name;
                }
            }
            ServerMessage::BattleClosed { battle_id } => {
                self.battles.remove(&battle_id);
                if self
                    .current_battle
                    .as_ref()
                    .is_some_and(|b| b.battle_id == battle_id)
                {
                    self.current_battle = None;
                }
            }
            ServerMessage::JoinBattle {
                battle_id,
                hash_code,
                channel_name,
            } => {
                let am_host = self
                    .battles
                    .get(&battle_id)
                    .is_some_and(|b| b.host == self.username);
                let mut cb = CurrentBattle::new(battle_id, hash_code, channel_name.clone(), am_host);
                cb.script_password = self.pending_script_password.take();
                self.current_battle = Some(cb);
            }
            ServerMessage::JoinedBattle {
                battle_id,
                username,
                script_password,
            } => {
                if let Some(b) = self.battles.get_mut(&battle_id) {
                    b.users.insert(username.clone());
                }
                let is_current = self
                    .current_battle
                    .as_ref()
                    .is_some_and(|b| b.battle_id == battle_id);
                if is_current {
                    let is_me = username == self.username;
                    if let Some(cb) = self.current_battle.as_mut() {
                        if is_me {
                            if let Some(sp) = script_password {
                                cb.script_password = Some(sp);
                            }
                        }
                        cb.members
                            .entry(username.clone())
                            .or_insert_with(|| BattleMember {
                                username: username.clone(),
                                status: BattleStatus::default(),
                                team_color: 0,
                            });
                        if is_me {
                            let name = username.clone();
                            let line = ChatLine::new(ChatKind::Join, Some(name), "");
                            cb.push_line(line);
                        }
                    }
                } else if username == self.username {
                    // Should not normally happen, but keep a battle handle if a
                    // server skips JOINBATTLE.
                    self.current_battle = Some(CurrentBattle::new(
                        battle_id,
                        String::new(),
                        None,
                        false,
                    ));
                    if let Some(cb) = self.current_battle.as_mut() {
                        cb.script_password = script_password;
                    }
                }
            }
            ServerMessage::LeftBattle { battle_id, username } => {
                if let Some(b) = self.battles.get_mut(&battle_id) {
                    b.users.remove(&username);
                }
                let is_me = username == self.username;
                let is_current = self
                    .current_battle
                    .as_ref()
                    .is_some_and(|b| b.battle_id == battle_id);
                if is_current {
                    if let Some(cb) = self.current_battle.as_mut() {
                        cb.members.remove(&username);
                        if !is_me {
                            let line = ChatLine::new(ChatKind::Leave, Some(username.clone()), "");
                            cb.push_line(line);
                        }
                    }
                    if is_me {
                        self.current_battle = None;
                        self.pending_script_password = None;
                    }
                }
            }
            ServerMessage::JoinBattleRequest { username, ip: _ } => {
                self.push_server_line(
                    ChatKind::Info,
                    format!("Join request from {username}"),
                );
                if self.auto_accept_join_requests {
                    out.push(ClientCommand::JoinBattleAccept { username });
                }
            }
            ServerMessage::RequestBattleStatus => {
                if let Some(cmd) = self.build_default_battle_status_command() {
                    out.push(cmd);
                }
            }
            ServerMessage::ClientBattleStatus {
                username,
                status,
                team_color,
            } => {
                let current_id = self.current_battle.as_ref().map(|b| b.battle_id);
                if current_id.is_some() {
                    if let Some(cb) = self.current_battle.as_mut() {
                        cb.members.insert(
                            username.clone(),
                            BattleMember {
                                username: username.clone(),
                                status,
                                team_color,
                            },
                        );
                    }
                    if let Some(id) = current_id {
                        if let Some(m) = self.current_battle.as_mut().and_then(|cb| {
                            if cb.battle_id == id {
                                cb.members.get_mut(&username)
                            } else {
                                None
                            }
                        }) {
                            let _ = m;
                        }
                        if let Some(b) = self.battles.get_mut(&id) {
                            b.spectators = b
                                .users
                                .iter()
                                .filter(|u| {
                                    self.current_battle
                                        .as_ref()
                                        .and_then(|cb| cb.members.get(*u))
                                        .map(|m| !m.status.mode)
                                        .unwrap_or(false)
                                })
                                .count() as u32;
                        }
                    }
                }
            }
            ServerMessage::OpenBattle { battle_id } => {
                self.log_console(format!("battle hosted: {battle_id}"));
            }
            ServerMessage::OpenBattleFailed { reason } => {
                self.last_failed = Some(format!("OPENBATTLEFAILED: {reason}"));
                self.push_server_line(ChatKind::Error, format!("Could not host battle: {reason}"));
            }
            ServerMessage::JoinBattleFailed { reason } => {
                self.last_failed = Some(format!("JOINBATTLEFAILED: {reason}"));
                self.push_server_line(ChatKind::Error, format!("Could not join battle: {reason}"));
                if reason.contains("already in a battle") {
                    out.push(ClientCommand::LeaveBattle);
                }
            }
            ServerMessage::AddBot(bot) => {
                if let Some(b) = self.battles.get_mut(&bot.battle_id) {
                    b.bots.insert(bot.name.clone());
                }
                let is_current = self
                    .current_battle
                    .as_ref()
                    .is_some_and(|b| b.battle_id == bot.battle_id);
                if is_current {
                    if let Some(cb) = self.current_battle.as_mut() {
                        cb.bots.insert(bot.name.clone(), bot);
                    }
                }
            }
            ServerMessage::UpdateBot {
                battle_id,
                name,
                status,
                team_color,
            } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    if battle_id == 0 || cb.battle_id == battle_id {
                        if let Some(bot) = cb.bots.get_mut(&name) {
                            bot.status = status;
                            bot.team_color = team_color;
                        }
                    }
                }
            }
            ServerMessage::RemoveBot { battle_id, name } => {
                if let Some(b) = self.battles.get_mut(&battle_id) {
                    b.bots.remove(&name);
                }
                if let Some(cb) = self.current_battle.as_mut() {
                    if battle_id == 0 || cb.battle_id == battle_id {
                        cb.bots.remove(&name);
                    }
                }
            }
            ServerMessage::SetScriptTags { tags } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    for (k, v) in tags {
                        cb.script_tags.insert(k.to_lowercase(), v);
                    }
                }
            }
            ServerMessage::RemoveScriptTags { tags } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    for t in tags {
                        cb.script_tags.remove(&t.to_lowercase());
                        let prefix = format!("{}/", t.to_lowercase());
                        cb.script_tags.retain(|k, _| !k.starts_with(&prefix));
                    }
                }
            }
            ServerMessage::AddStartRect(rect) => {
                if let Some(cb) = self.current_battle.as_mut() {
                    cb.start_rects.insert(rect.ally, rect);
                }
            }
            ServerMessage::RemoveStartRect { ally } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    cb.start_rects.remove(&ally);
                }
            }
            ServerMessage::DisableUnits { units } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    cb.disabled_units.extend(units);
                }
            }
            ServerMessage::EnableUnits { units } => {
                if let Some(cb) = self.current_battle.as_mut() {
                    for u in units {
                        cb.disabled_units.remove(&u);
                    }
                }
            }
            ServerMessage::EnableAllUnits => {
                if let Some(cb) = self.current_battle.as_mut() {
                    cb.disabled_units.clear();
                }
            }
            ServerMessage::ForceQuitBattle { reason } => {
                let msg = reason
                    .map(|r| format!("You were removed from the battle by {r}"))
                    .unwrap_or_else(|| "You were removed from the battle".into());
                self.push_server_line(ChatKind::Info, msg);
            }
            ServerMessage::Ring { username } => {
                self.ring_counter = self.ring_counter.wrapping_add(1);
                self.ring_event = Some((username.clone(), self.ring_counter));
                self.push_server_line(ChatKind::Info, format!("{username} rang you!"));
            }
            ServerMessage::ServerMsg { message } => {
                self.push_server_line(ChatKind::Info, message.clone());
                if message.starts_with("JOIN failed")
                    || message.contains("failed")
                    || message.contains("Failed")
                {
                    self.last_failed = Some(message);
                }
            }
            ServerMessage::ServerMsgBox { message } => {
                self.push_server_line(ChatKind::Server, message.clone());
                self.last_failed = Some(message);
            }
            ServerMessage::Broadcast { message } => {
                self.push_server_line(ChatKind::Server, format!("Broadcast: {message}"));
            }
            ServerMessage::ChannelMessage { channel, message } => {
                let channel = canonical_channel(&channel);
                self.push_channel_line(&channel, ChatLine::new(ChatKind::Info, None, message));
            }
            ServerMessage::Failed { msg, cmd, raw: _ } => {
                let text = match cmd {
                    Some(c) => format!("{c} failed: {msg}"),
                    None => format!("FAILED: {msg}"),
                };
                self.last_failed = Some(text.clone());
                self.push_server_line(ChatKind::Error, text);
                if msg == "not in battle" {
                    self.current_battle = None;
                }
            }
            ServerMessage::Ok { cmd, raw: _ } => {
                if !cmd.is_empty() {
                    self.log_console(format!("OK: {cmd}"));
                }
            }
            ServerMessage::Pong { reply: _ } => {
                if let Some(sent) = self.last_ping_sent.take() {
                    self.rtt_ms = Some(sent.elapsed().as_millis() as u64);
                }
                self.pong_count = self.pong_count.wrapping_add(1);
            }
            ServerMessage::CompFlags { flags } => {
                self.comp_flags = flags.clone();
                self.log_console(format!("server compat flags: {}", flags.join(" ")));
            }
            ServerMessage::RegistrationAccepted => {
                self.register_status = Some("Registration accepted".into());
                self.log_console("registration accepted");
            }
            ServerMessage::RegistrationDenied { reason } => {
                self.register_status = Some(format!("Registration denied: {reason}"));
                self.log_console(format!("registration denied: {reason}"));
            }
            ServerMessage::RegistrationUrl { url } => {
                self.register_status = Some(format!("Register at: {url}"));
            }
            ServerMessage::Friend { username } => {
                self.friends.insert(username);
            }
            ServerMessage::FriendListEntry { username } => {
                self.friends.insert(username);
            }
            ServerMessage::FriendListEnd => {}
            ServerMessage::FriendRequest { username, msg } => {
                self.friend_requests.insert(username, msg);
            }
            ServerMessage::FriendRequestListEntry { username, msg } => {
                self.friend_requests.insert(username, msg);
            }
            ServerMessage::FriendRequestListEnd => {}
            ServerMessage::Unfriend { username } => {
                self.friends.remove(&username);
            }
            ServerMessage::Ignore { username, reason } => {
                self.ignores.insert(username, reason);
            }
            ServerMessage::Unignore { username } => {
                self.ignores.remove(&username);
            }
            ServerMessage::IgnoreListEntry { username, reason } => {
                self.ignores.insert(username, reason);
            }
            ServerMessage::IgnoreListEnd => {}
            ServerMessage::Json { raw } => {
                self.log_console(format!("JSON: {raw}"));
            }
            ServerMessage::Unknown { command, raw } => {
                self.log_console(format!("unhandled {command}: {raw}"));
            }
        }
        out
    }

    fn apply_add_user(&mut self, info: AddUserInfo) {
        let uname = info.username.clone();
        self.users.insert(
            uname.clone(),
            UserState {
                username: uname.clone(),
                country: info.country,
                user_id: info.user_id,
                agent: info.agent,
                status: ClientStatus::default(),
            },
        );
        if uname == self.username {
            self.my_user_id = self.users.get(&uname).and_then(|u| u.user_id);
        }
    }

    fn on_channel_said(&mut self, channel: &str, username: &str, message: &str, action: bool) {
        if self.is_battle_channel(channel) {
            self.push_battle_line(ChatLine::new(
                if action { ChatKind::Action } else { ChatKind::Battle },
                Some(username.to_string()),
                message,
            ));
            return;
        }
        let line = ChatLine::new(
            if action { ChatKind::Action } else { ChatKind::Normal },
            Some(username.to_string()),
            message,
        );
        self.push_channel_line(channel, line);
    }

    fn build_default_battle_status_command(&mut self) -> Option<ClientCommand> {
        let cb = self.current_battle.as_mut()?;
        let battle_id = cb.battle_id;
        let me = self.username.clone();
        let existing = cb.members.get(&me).map(|m| m.status);
        let active_players = cb.members.values().filter(|m| m.status.mode).count()
            + cb.bots.values().filter(|b| b.status.mode).count();
        let max_players = self
            .battles
            .get(&battle_id)
            .map(|b| b.max_players as usize)
            .unwrap_or(0);
        let can_play = self.join_battle_as_player
            && (max_players == 0 || active_players < max_players);
        let team = cb.available_team();
        let ally = cb.available_ally();
        let used_colors = cb.used_colors();
        let color = if self.preferred_color != 0 {
            self.preferred_color
        } else {
            BATTLE_COLOR_PALETTE
                .iter()
                .copied()
                .find(|c| !used_colors.contains(c))
                .unwrap_or(BATTLE_COLOR_PALETTE[active_players % BATTLE_COLOR_PALETTE.len()])
        };
        let mut status = existing.unwrap_or_default();
        status.mode = can_play;
        status.id = team;
        status.ally = ally;
        status.ready = false;
        status.sync = 1;
        status.side = 0;
        status.handicap = 0;
        cb.members.insert(
            me.clone(),
            BattleMember {
                username: me,
                status,
                team_color: color,
            },
        );
        Some(ClientCommand::MyBattleStatus {
            status,
            team_color: color,
        })
    }

    /// Send a chat input line to `target`. Handles `/commands` and returns the
    /// protocol commands to send.
    pub fn commands_for_input(
        &mut self,
        protocol: &dyn LobbyProtocol,
        target: &ChatTarget,
        input: &str,
    ) -> Vec<ClientCommand> {
        let input = input.trim();
        if input.is_empty() {
            return Vec::new();
        }
        if !input.starts_with('/') {
            return vec![self.say_command(target, input, false)];
        }
        let mut parts = input.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("").trim();
        match cmd.to_ascii_lowercase().as_str() {
            "/me" | "/action" => {
                if rest.is_empty() {
                    Vec::new()
                } else {
                    vec![self.say_command(target, rest, true)]
                }
            }
            "/join" | "/j" => {
                let mut it = rest.split_whitespace();
                if let Some(ch) = it.next() {
                    let name = canonical_channel(ch);
                    vec![ClientCommand::Join {
                        channel: name,
                        key: it.next().map(|s| s.to_string()),
                    }]
                } else {
                    Vec::new()
                }
            }
            "/leave" | "/part" => {
                let channel = rest
                    .split_whitespace()
                    .next()
                    .map(|s| s.to_string())
                    .or_else(|| match target {
                        ChatTarget::Channel(c) => Some(c.clone()),
                        _ => None,
                    });
                match channel {
                    Some(c) => vec![ClientCommand::Leave {
                        channel: canonical_channel(&c),
                        reason: None,
                    }],
                    None => Vec::new(),
                }
            }
            "/msg" | "/query" => {
                let mut it = rest.splitn(2, ' ');
                let user = it.next().unwrap_or("").to_string();
                let text = it.next().unwrap_or("").trim().to_string();
                if user.is_empty() || text.is_empty() {
                    Vec::new()
                } else {
                    vec![ClientCommand::SayPrivate {
                        user,
                        message: text,
                    }]
                }
            }
            "/topic" => match target {
                ChatTarget::Channel(c) => vec![ClientCommand::ChannelTopic {
                    channel: canonical_channel(c),
                    topic: rest.to_string(),
                }],
                _ => Vec::new(),
            },
            "/ping" => vec![ClientCommand::Ping {
                reply: if rest.is_empty() {
                    None
                } else {
                    Some(rest.to_string())
                },
            }],
            "/quit" | "/exit" => vec![ClientCommand::Exit {
                reason: if rest.is_empty() {
                    None
                } else {
                    Some(rest.to_string())
                },
            }],
            "/away" => {
                let mut st = self.my_status_bits();
                st.away = true;
                vec![ClientCommand::MyStatus { status: st }]
            }
            "/back" => {
                let mut st = self.my_status_bits();
                st.away = false;
                vec![ClientCommand::MyStatus { status: st }]
            }
            "/ignore" => {
                if rest.is_empty() {
                    Vec::new()
                } else {
                    let mut it = rest.splitn(2, ' ');
                    let user = it.next().unwrap_or("").to_string();
                    vec![ClientCommand::Ignore {
                        username: user,
                        reason: it.next().map(|s| s.to_string()),
                    }]
                }
            }
            "/unignore" => vec![ClientCommand::Unignore {
                username: rest.to_string(),
            }],
            "/ignorelist" => vec![ClientCommand::IgnoreList],
            "/friend" => vec![ClientCommand::FriendRequest {
                username: rest.to_string(),
                msg: None,
            }],
            "/unfriend" => vec![ClientCommand::Unfriend {
                username: rest.to_string(),
            }],
            "/acceptfriend" => vec![ClientCommand::AcceptFriendRequest {
                username: rest.to_string(),
            }],
            "/declinefriend" => vec![ClientCommand::DeclineFriendRequest {
                username: rest.to_string(),
            }],
            "/ring" => vec![ClientCommand::Ring {
                username: rest.to_string(),
            }],
            "/whois" | "/getuserinfo" => vec![ClientCommand::GetUserInfo {
                username: if rest.is_empty() {
                    None
                } else {
                    Some(rest.to_string())
                },
            }],
            "/changepassword" => {
                let mut it = rest.split_whitespace();
                match (it.next(), it.next()) {
                    (Some(old), Some(new)) => vec![ClientCommand::ChangePassword {
                        current_hash: protocol.hash_password(old),
                        new_hash: protocol.hash_password(new),
                    }],
                    _ => {
                        self.local_info(target, "Usage: /changepassword <old> <new>");
                        Vec::new()
                    }
                }
            }
            "/raw" => {
                if rest.is_empty() {
                    Vec::new()
                } else {
                    vec![ClientCommand::Raw(rest.to_string())]
                }
            }
            "/help" => {
                let help = "/me /join #chan /leave /msg user text /topic text /away /back /ignore /unignore /friend /unfriend /ring /whois /changepassword old new /ping /quit";
                self.local_info(target, help);
                Vec::new()
            }
            other => {
                self.local_info(target, &format!("Unknown command /{other}"));
                Vec::new()
            }
        }
    }

    fn local_info(&mut self, target: &ChatTarget, text: &str) {
        let line = ChatLine::new(ChatKind::Info, None, text);
        match target {
            ChatTarget::Channel(c) => self.push_channel_line(c, line),
            ChatTarget::Private(u) => self.push_private_line(u, line),
            ChatTarget::Battle => self.push_battle_line(line),
        }
    }

    pub fn say_command(&self, target: &ChatTarget, message: &str, action: bool) -> ClientCommand {
        match target {
            ChatTarget::Channel(channel) => {
                let channel = canonical_channel(channel);
                if action {
                    ClientCommand::SayEx {
                        channel,
                        message: message.to_string(),
                    }
                } else {
                    ClientCommand::Say {
                        channel,
                        message: message.to_string(),
                    }
                }
            }
            ChatTarget::Private(user) => {
                if action {
                    ClientCommand::SayPrivateEx {
                        user: user.clone(),
                        message: message.to_string(),
                    }
                } else {
                    ClientCommand::SayPrivate {
                        user: user.clone(),
                        message: message.to_string(),
                    }
                }
            }
            ChatTarget::Battle => {
                if action {
                    ClientCommand::SayBattleEx {
                        message: message.to_string(),
                    }
                } else {
                    ClientCommand::SayBattle {
                        message: message.to_string(),
                    }
                }
            }
        }
    }

    pub fn my_status_bits(&self) -> ClientStatus {
        self.me().map(|u| u.status).unwrap_or_default()
    }

    pub fn prepare_join_battle(&mut self, battle_id: i32, password: Option<String>) -> ClientCommand {
        let script = random_hex_string(8);
        self.pending_script_password = Some(script.clone());
        ClientCommand::JoinBattle {
            battle_id,
            password: password.filter(|p| !p.is_empty()),
            script_password: Some(script),
        }
    }

    pub fn apply_outgoing_locally(&mut self, cmd: &ClientCommand) {
        // Optimistically echo our own messages where uberserver sends a
        // separate confirmation; avoids missing lines on servers that only
        // echo SAYPRIVATE to the sender.
        match cmd {
            ClientCommand::SayPrivate { user, message } => {
                // Only append if no corresponding SAYPRIVATE is expected; the
                // server sends SAYPRIVATE back to us, so just log here.
                let _ = (user, message);
            }
            ClientCommand::Exit { .. } => {
                self.logged_in = false;
                self.login_complete = false;
            }
            _ => {}
        }
    }
}

fn random_hex_string(len_bytes: usize) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    #[cfg(not(target_arch = "wasm32"))]
    let time_nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    #[cfg(target_arch = "wasm32")]
    let time_nanos = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    #[cfg(not(target_arch = "wasm32"))]
    let process_id = std::process::id() as u64;
    #[cfg(target_arch = "wasm32")]
    let process_id = 0u64;
    let mut x = time_nanos
        ^ COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed)
        ^ process_id.rotate_left(17);
    let mut out = String::new();
    for _ in 0..len_bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!("{:02x}", (x & 0xff) as u8));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobby_protocol::SpringProtocol;

    fn state_logged_in() -> LobbyState {
        let mut s = LobbyState::new();
        s.username = "alice".into();
        s.logged_in = true;
        s
    }

    #[test]
    fn login_info_end_sends_initial_commands() {
        let mut s = state_logged_in();
        let cmds = s.apply(ServerMessage::LoginInfoEnd);
        assert!(s.login_complete);
        assert!(cmds.iter().any(|c| matches!(c, ClientCommand::Channels)));
        assert!(cmds.iter().any(|c| matches!(c, ClientCommand::Ping { .. })));
        assert!(cmds
            .iter()
            .any(|c| matches!(c, ClientCommand::Join { channel, .. } if channel == "main")));
    }

    #[test]
    fn channel_chat_and_join_leave() {
        let mut s = state_logged_in();
        s.apply(ServerMessage::Join {
            channel: "main".into(),
        });
        s.apply(ServerMessage::Joined {
            channel: "main".into(),
            username: "bob".into(),
        });
        s.apply(ServerMessage::Said {
            channel: "main".into(),
            username: "bob".into(),
            message: "hi alice".into(),
        });
        let ch = s.channels.get("main").unwrap();
        assert!(ch.joined);
        assert!(ch.users.contains("bob"));
        assert!(ch.users.contains("alice"));
        assert!(ch.messages.iter().any(|m| m.text == "hi alice"));
        s.apply(ServerMessage::Left {
            channel: "main".into(),
            username: "bob".into(),
            reason: None,
        });
        let ch = s.channels.get("main").unwrap();
        assert!(!ch.users.contains("bob"));
    }

    #[test]
    fn private_messages_both_directions() {
        let mut s = state_logged_in();
        s.apply(ServerMessage::SayPrivate {
            username: "bob".into(),
            message: "hey".into(),
        });
        s.apply(ServerMessage::SaidPrivate {
            username: "bob".into(),
            message: "yo".into(),
        });
        let log = s.private_chats.get("bob").unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].username.as_deref(), Some("alice"));
        assert_eq!(log[1].username.as_deref(), Some("bob"));
    }

    #[test]
    fn battle_join_status_flow() {
        let mut s = state_logged_in();
        s.apply(ServerMessage::BattleOpened(BattleOpenedInfo {
            battle_id: 1,
            battle_type: 0,
            nat_type: 0,
            host: "bob".into(),
            ip: "127.0.0.1".into(),
            port: 8452,
            max_players: 8,
            passworded: false,
            rank: 0,
            map_hash: 0,
            engine: "spring".into(),
            version: "105.0".into(),
            map: "DeltaSiegeDry".into(),
            title: "Test".into(),
            mod_name: "BA".into(),
            channel_name: Some("__battle__1".into()),
        }));
        s.apply(ServerMessage::JoinBattle {
            battle_id: 1,
            hash_code: "abc".into(),
            channel_name: Some("__battle__1".into()),
        });
        s.apply(ServerMessage::JoinedBattle {
            battle_id: 1,
            username: "alice".into(),
            script_password: Some("deadbeef".into()),
        });
        let cmds = s.apply(ServerMessage::RequestBattleStatus);
        let cmd = cmds
            .iter()
            .find_map(|c| match c {
                ClientCommand::MyBattleStatus {
                    status,
                    team_color,
                } => Some((*status, *team_color)),
                _ => None,
            })
            .expect("status command");
        assert!(cmd.0.mode);
        assert_eq!(cmd.0.id, 0); // no CLIENTBATTLESTATUS received yet, so first free team is 0
        assert!(cmd.1 != 0);
        let cbs = s.current_battle.as_ref().unwrap();
        assert_eq!(cbs.script_password.as_deref(), Some("deadbeef"));
    }

    #[test]
    fn chat_command_me_and_join() {
        let s = state_logged_in();
        let p = SpringProtocol;
        let mut s = s;
        let cmds = s.commands_for_input(&p, &ChatTarget::Channel("main".into()), "/me waves");
        assert!(matches!(
            &cmds[0],
            ClientCommand::SayEx { channel, message } if channel == "main" && message == "waves"
        ));
        let cmds = s.commands_for_input(&p, &ChatTarget::Channel("main".into()), "/join #test");
        assert!(matches!(&cmds[0], ClientCommand::Join { channel, .. } if channel == "test"));
        let cmds = s.commands_for_input(&p, &ChatTarget::Private("bob".into()), "hello");
        assert!(matches!(&cmds[0], ClientCommand::SayPrivate { user, message } if user == "bob" && message == "hello"));
    }

    #[test]
    fn battle_status_team_selection_skips_used() {
        let mut s = state_logged_in();
        let mut cb = CurrentBattle::new(1, "h".into(), None, false);
        cb.members.insert(
            "bob".into(),
            BattleMember {
                username: "bob".into(),
                status: BattleStatus {
                    mode: true,
                    id: 0,
                    ally: 0,
                    ..Default::default()
                },
                team_color: 1,
            },
        );
        s.current_battle = Some(cb);
        assert_eq!(s.current_battle.as_ref().unwrap().available_team(), 1);
        assert_eq!(s.current_battle.as_ref().unwrap().available_ally(), 1);
    }

    #[test]
    fn topic_newlines_are_decoded() {
        assert_eq!(decode_topic("hello\\nworld"), "hello\nworld");
        let mut s = state_logged_in();
        s.apply(ServerMessage::Join { channel: "test".into() });
        s.apply(ServerMessage::ChannelTopic {
            channel: "test".into(),
            user: "bob".into(),
            topic: "line1\\nline2".into(),
        });
        assert_eq!(s.channels.get("test").unwrap().topic, "line1\nline2");
    }
}
