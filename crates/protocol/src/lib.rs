// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Self-contained lobby protocol crate.
//!
//! Nothing in this crate depends on the UI, networking or unitsync crates.
//! The wire format is hidden behind the [`LobbyProtocol`] trait so a future
//! protocol (or a different revision of the Spring protocol) can be swapped in
//! without touching the lobby core or the egui front-end.

pub mod spring;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use spring::SpringProtocol;

/// Errors produced while encoding or decoding a protocol line.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("empty protocol line")]
    Empty,
    #[error("unknown/unsupported command: {0}")]
    UnknownCommand(String),
    #[error("malformed command {command}: {reason}")]
    Malformed { command: String, reason: String },
    #[error("invalid number in command {command}: {value}")]
    InvalidNumber { command: String, value: String },
}

/// A battle status bitfield as defined by the Spring lobby protocol.
///
/// Layout (MSB to LSB, 32 bits, prefix/padding bits are always zero):
/// `prefix(5) side(3) sync(2) pad(4) handicap(7) mode(1) ally(4) team(4) ready(1) suffix(1)`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleStatus {
    /// Player is ready.
    pub ready: bool,
    /// Ally team (0-15).
    pub ally: u8,
    /// Handicap (0-100, 7 bits).
    pub handicap: u8,
    /// `true` = playing, `false` = spectator.
    pub mode: bool,
    /// Sync status (0 unknown, 1 synced, 2 unsynced).
    pub sync: u8,
    /// Team id (0-15).
    pub id: u8,
    /// Faction / side id (0-7, depending on game).
    pub side: u8,
}

impl Default for BattleStatus {
    fn default() -> Self {
        Self {
            ready: false,
            ally: 0,
            handicap: 0,
            mode: false,
            sync: 2,
            id: 0,
            side: 0,
        }
    }
}

impl BattleStatus {
    pub fn decode(raw: i32) -> Self {
        let v = raw as u32;
        Self {
            side: ((v >> 24) & 0x7) as u8,
            sync: ((v >> 22) & 0x3) as u8,
            handicap: ((v >> 11) & 0x7f) as u8,
            mode: ((v >> 10) & 0x1) != 0,
            ally: ((v >> 6) & 0xf) as u8,
            id: ((v >> 2) & 0xf) as u8,
            ready: ((v >> 1) & 0x1) != 0,
        }
    }

    pub fn encode(&self) -> i32 {
        let v = (((self.side & 0x7) as u32) << 24)
            | (((self.sync & 0x3) as u32) << 22)
            | (((self.handicap & 0x7f) as u32) << 11)
            | (((self.mode as u32) & 1) << 10)
            | (((self.ally & 0xf) as u32) << 6)
            | (((self.id & 0xf) as u32) << 2)
            | (((self.ready as u32) & 1) << 1);
        v as i32
    }

    pub fn parse_str(s: &str) -> Result<Self, ProtocolError> {
        let n: i32 = s.parse().map_err(|_| ProtocolError::InvalidNumber {
            command: "BATTLE_STATUS".into(),
            value: s.into(),
        })?;
        Ok(Self::decode(n))
    }
}

/// Client status bitfield: `bot(1) access(1) rank(3) away(1) ingame(1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClientStatus {
    pub bot: bool,
    pub access: bool,
    pub rank: u8,
    pub away: bool,
    pub ingame: bool,
}

impl ClientStatus {
    pub fn decode(raw: u32) -> Self {
        Self {
            bot: (raw & 0x40) != 0,
            access: (raw & 0x20) != 0,
            rank: ((raw >> 2) & 0x7) as u8,
            away: (raw & 0x02) != 0,
            ingame: (raw & 0x01) != 0,
        }
    }

    pub fn encode(&self) -> u32 {
        ((self.bot as u32) << 6)
            | ((self.access as u32) << 5)
            | (((self.rank & 0x7) as u32) << 2)
            | ((self.away as u32) << 1)
            | (self.ingame as u32)
    }

    pub fn parse_str(s: &str) -> Result<Self, ProtocolError> {
        let n: i64 = s.parse().map_err(|_| ProtocolError::InvalidNumber {
            command: "CLIENT_STATUS".into(),
            value: s.into(),
        })?;
        Ok(Self::decode(n as u32))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleOpenedInfo {
    pub battle_id: i32,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddUserInfo {
    pub username: String,
    pub country: String,
    pub user_id: Option<u64>,
    pub agent: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInfo {
    pub battle_id: i32,
    pub name: String,
    pub owner: String,
    pub status: BattleStatus,
    pub team_color: i32,
    pub ai: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRect {
    pub ally: u8,
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// Commands sent from a lobby client to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientCommand {
    Login {
        username: String,
        /// Protocol-hashed password (for Spring: base64(md5(password))).
        password_hash: String,
        local_ip: String,
        agent: String,
        client_id: u32,
        compat_flags: Vec<String>,
    },
    Register {
        username: String,
        password_hash: String,
        email: String,
    },
    ConfirmAgreement {
        code: String,
    },
    Ping {
        reply: Option<String>,
    },
    Exit {
        reason: Option<String>,
    },
    Channels,
    ListCompFlags,
    Join {
        channel: String,
        key: Option<String>,
    },
    Leave {
        channel: String,
        reason: Option<String>,
    },
    Say {
        channel: String,
        message: String,
    },
    SayEx {
        channel: String,
        message: String,
    },
    SayPrivate {
        user: String,
        message: String,
    },
    SayPrivateEx {
        user: String,
        message: String,
    },
    SayBattle {
        message: String,
    },
    SayBattleEx {
        message: String,
    },
    OpenBattle {
        battle_type: i32,
        nat_type: i32,
        password: String,
        port: u16,
        max_players: u32,
        mod_hash: i32,
        rank: u8,
        map_hash: i32,
        engine: String,
        version: String,
        map_name: String,
        title: String,
        mod_name: String,
    },
    JoinBattle {
        battle_id: i32,
        password: Option<String>,
        script_password: Option<String>,
    },
    LeaveBattle,
    MyBattleStatus {
        status: BattleStatus,
        team_color: i32,
    },
    UpdateBattleInfo {
        spectators: u32,
        locked: bool,
        map_hash: i32,
        map_name: String,
    },
    SetScriptTags {
        tags: Vec<(String, String)>,
    },
    RemoveScriptTags {
        tags: Vec<String>,
    },
    AddStartRect {
        ally: u8,
        left: u32,
        top: u32,
        right: u32,
        bottom: u32,
    },
    RemoveStartRect {
        ally: u8,
    },
    AddBot {
        name: String,
        status: BattleStatus,
        team_color: i32,
        ai: String,
    },
    UpdateBot {
        name: String,
        status: BattleStatus,
        team_color: i32,
    },
    RemoveBot {
        name: String,
    },
    ForceTeamNo {
        username: String,
        team: u8,
    },
    ForceAllyNo {
        username: String,
        ally: u8,
    },
    ForceTeamColor {
        username: String,
        color: i32,
    },
    ForceSpectatorMode {
        username: String,
    },
    Handicap {
        username: String,
        value: u8,
    },
    KickFromBattle {
        username: String,
    },
    Ring {
        username: String,
    },
    JoinBattleAccept {
        username: String,
    },
    JoinBattleDeny {
        username: String,
        reason: Option<String>,
    },
    DisableUnits {
        units: Vec<String>,
    },
    EnableUnits {
        units: Vec<String>,
    },
    EnableAllUnits,
    ChannelTopic {
        channel: String,
        topic: String,
    },
    MyStatus {
        status: ClientStatus,
    },
    GetUserInfo {
        username: Option<String>,
    },
    Ignore {
        username: String,
        reason: Option<String>,
    },
    Unignore {
        username: String,
    },
    IgnoreList,
    FriendList,
    FriendRequestList,
    FriendRequest {
        username: String,
        msg: Option<String>,
    },
    AcceptFriendRequest {
        username: String,
    },
    DeclineFriendRequest {
        username: String,
    },
    Unfriend {
        username: String,
    },
    ChangePassword {
        current_hash: String,
        new_hash: String,
    },
    RenameAccount {
        new_name: String,
    },
    GetChannelMessages {
        channel: String,
        last_message_id: String,
    },
    PortTest {
        port: u16,
    },
    /// Raw command line, used for protocol-specific or experimental commands.
    Raw(String),
}

/// Messages received from the server, already parsed into a protocol-neutral
/// form. Commands we do not know are preserved in [`ServerMessage::Unknown`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMessage {
    Greeting(Vec<String>),
    Redirect(String),
    Accepted { username: String },
    Denied { reason: String },
    Queued { raw: String },
    Agreement { line: String },
    AgreementEnd,
    Motd { line: String },
    LoginInfoEnd,
    AddUser(AddUserInfo),
    RemoveUser { username: String },
    ClientStatus { username: String, status: ClientStatus },
    Channel { name: String, user_count: u32, topic: Option<String> },
    ChannelsEnd,
    ChannelTopic { channel: String, user: String, topic: String },
    Join { channel: String },
    Joined { channel: String, username: String },
    JoinFailed { target: Option<String>, reason: String },
    Left { channel: String, username: String, reason: Option<String> },
    Clients { channel: String, users: Vec<String> },
    ClientsFrom { channel: String, bridge: String, users: Vec<String> },
    Said { channel: String, username: String, message: String },
    SaidEx { channel: String, username: String, message: String },
    SaidFrom { channel: String, username: String, message: String },
    SaidPrivate { username: String, message: String },
    SaidPrivateEx { username: String, message: String },
    /// Confirmation sent back to the author of a private message.
    SayPrivate { username: String, message: String },
    SayPrivateEx { username: String, message: String },
    SaidBattle { username: String, message: String },
    SaidBattleEx { username: String, message: String },
    BattleOpened(BattleOpenedInfo),
    UpdateBattleInfo {
        battle_id: i32,
        spectators: u32,
        locked: bool,
        map_hash: i32,
        map_name: String,
    },
    BattleClosed { battle_id: i32 },
    JoinBattle {
        battle_id: i32,
        hash_code: String,
        channel_name: Option<String>,
    },
    JoinedBattle {
        battle_id: i32,
        username: String,
        script_password: Option<String>,
    },
    LeftBattle {
        battle_id: i32,
        username: String,
    },
    JoinBattleRequest { username: String, ip: String },
    RequestBattleStatus,
    ClientBattleStatus {
        username: String,
        status: BattleStatus,
        team_color: i32,
    },
    OpenBattle { battle_id: i32 },
    OpenBattleFailed { reason: String },
    JoinBattleFailed { reason: String },
    AddBot(BotInfo),
    UpdateBot {
        battle_id: i32,
        name: String,
        status: BattleStatus,
        team_color: i32,
    },
    RemoveBot { battle_id: i32, name: String },
    SetScriptTags { tags: Vec<(String, String)> },
    RemoveScriptTags { tags: Vec<String> },
    AddStartRect(StartRect),
    RemoveStartRect { ally: u8 },
    DisableUnits { units: Vec<String> },
    EnableUnits { units: Vec<String> },
    EnableAllUnits,
    ForceQuitBattle { reason: Option<String> },
    Ring { username: String },
    ServerMsg { message: String },
    ServerMsgBox { message: String },
    Broadcast { message: String },
    ChannelMessage { channel: String, message: String },
    Failed { msg: String, cmd: Option<String>, raw: String },
    Ok { cmd: String, raw: String },
    Pong { reply: Option<String> },
    CompFlags { flags: Vec<String> },
    RegistrationAccepted,
    RegistrationDenied { reason: String },
    RegistrationUrl { url: String },
    Friend { username: String },
    FriendListEntry { username: String },
    FriendListEnd,
    FriendRequest { username: String, msg: Option<String> },
    FriendRequestListEntry { username: String, msg: Option<String> },
    FriendRequestListEnd,
    Unfriend { username: String },
    Ignore { username: String, reason: Option<String> },
    Unignore { username: String },
    IgnoreListEntry { username: String, reason: Option<String> },
    IgnoreListEnd,
    Json { raw: String },
    Unknown { command: String, raw: String },
}

impl ServerMessage {
    /// The raw command name, helpful for logging.
    pub fn command_name(&self) -> &str {
        match self {
            ServerMessage::Greeting(_) => "TASSERVER",
            ServerMessage::Redirect(_) => "REDIRECT",
            ServerMessage::Accepted { .. } => "ACCEPTED",
            ServerMessage::Denied { .. } => "DENIED",
            ServerMessage::Queued { .. } => "QUEUED",
            ServerMessage::Agreement { .. } => "AGREEMENT",
            ServerMessage::AgreementEnd => "AGREEMENTEND",
            ServerMessage::Motd { .. } => "MOTD",
            ServerMessage::LoginInfoEnd => "LOGININFOEND",
            ServerMessage::AddUser(_) => "ADDUSER",
            ServerMessage::RemoveUser { .. } => "REMOVEUSER",
            ServerMessage::ClientStatus { .. } => "CLIENTSTATUS",
            ServerMessage::Channel { .. } => "CHANNEL",
            ServerMessage::ChannelsEnd => "ENDOFCHANNELS",
            ServerMessage::ChannelTopic { .. } => "CHANNELTOPIC",
            ServerMessage::Join { .. } => "JOIN",
            ServerMessage::Joined { .. } => "JOINED",
            ServerMessage::JoinFailed { .. } => "JOINFAILED",
            ServerMessage::Left { .. } => "LEFT",
            ServerMessage::Clients { .. } => "CLIENTS",
            ServerMessage::ClientsFrom { .. } => "CLIENTSFROM",
            ServerMessage::Said { .. } => "SAID",
            ServerMessage::SaidEx { .. } => "SAIDEX",
            ServerMessage::SaidFrom { .. } => "SAIDFROM",
            ServerMessage::SaidPrivate { .. } => "SAIDPRIVATE",
            ServerMessage::SaidPrivateEx { .. } => "SAIDPRIVATEEX",
            ServerMessage::SayPrivate { .. } => "SAYPRIVATE",
            ServerMessage::SayPrivateEx { .. } => "SAYPRIVATEEX",
            ServerMessage::SaidBattle { .. } => "SAIDBATTLE",
            ServerMessage::SaidBattleEx { .. } => "SAIDBATTLEEX",
            ServerMessage::BattleOpened(_) => "BATTLEOPENED",
            ServerMessage::UpdateBattleInfo { .. } => "UPDATEBATTLEINFO",
            ServerMessage::BattleClosed { .. } => "BATTLECLOSED",
            ServerMessage::JoinBattle { .. } => "JOINBATTLE",
            ServerMessage::JoinedBattle { .. } => "JOINEDBATTLE",
            ServerMessage::LeftBattle { .. } => "LEFTBATTLE",
            ServerMessage::JoinBattleRequest { .. } => "JOINBATTLEREQUEST",
            ServerMessage::RequestBattleStatus => "REQUESTBATTLESTATUS",
            ServerMessage::ClientBattleStatus { .. } => "CLIENTBATTLESTATUS",
            ServerMessage::OpenBattle { .. } => "OPENBATTLE",
            ServerMessage::OpenBattleFailed { .. } => "OPENBATTLEFAILED",
            ServerMessage::JoinBattleFailed { .. } => "JOINBATTLEFAILED",
            ServerMessage::AddBot(_) => "ADDBOT",
            ServerMessage::UpdateBot { .. } => "UPDATEBOT",
            ServerMessage::RemoveBot { .. } => "REMOVEBOT",
            ServerMessage::SetScriptTags { .. } => "SETSCRIPTTAGS",
            ServerMessage::RemoveScriptTags { .. } => "REMOVESCRIPTTAGS",
            ServerMessage::AddStartRect(_) => "ADDSTARTRECT",
            ServerMessage::RemoveStartRect { .. } => "REMOVESTARTRECT",
            ServerMessage::DisableUnits { .. } => "DISABLEUNITS",
            ServerMessage::EnableUnits { .. } => "ENABLEUNITS",
            ServerMessage::EnableAllUnits => "ENABLEALLUNITS",
            ServerMessage::ForceQuitBattle { .. } => "FORCEQUITBATTLE",
            ServerMessage::Ring { .. } => "RING",
            ServerMessage::ServerMsg { .. } => "SERVERMSG",
            ServerMessage::ServerMsgBox { .. } => "SERVERMSGBOX",
            ServerMessage::Broadcast { .. } => "BROADCAST",
            ServerMessage::ChannelMessage { .. } => "CHANNELMESSAGE",
            ServerMessage::Failed { .. } => "FAILED",
            ServerMessage::Ok { .. } => "OK",
            ServerMessage::Pong { .. } => "PONG",
            ServerMessage::CompFlags { .. } => "COMPFLAGS",
            ServerMessage::RegistrationAccepted => "REGISTRATIONACCEPTED",
            ServerMessage::RegistrationDenied { .. } => "REGISTRATIONDENIED",
            ServerMessage::RegistrationUrl { .. } => "REGISTRATIONURL",
            ServerMessage::Friend { .. } => "FRIEND",
            ServerMessage::FriendListEntry { .. } => "FRIENDLIST",
            ServerMessage::FriendListEnd => "FRIENDLISTEND",
            ServerMessage::FriendRequest { .. } => "FRIENDREQUEST",
            ServerMessage::FriendRequestListEntry { .. } => "FRIENDREQUESTLIST",
            ServerMessage::FriendRequestListEnd => "FRIENDREQUESTLISTEND",
            ServerMessage::Unfriend { .. } => "UNFRIEND",
            ServerMessage::Ignore { .. } => "IGNORE",
            ServerMessage::Unignore { .. } => "UNIGNORE",
            ServerMessage::IgnoreListEntry { .. } => "IGNORELIST",
            ServerMessage::IgnoreListEnd => "IGNORELISTEND",
            ServerMessage::Json { .. } => "JSON",
            ServerMessage::Unknown { command, .. } => command,
        }
    }
}

/// The swappable protocol boundary.
///
/// A protocol implementation translates between wire lines and the typed
/// [`ClientCommand`] / [`ServerMessage`] model. The core and UI only talk to
/// this trait, so another protocol can be added without changing them.
pub trait LobbyProtocol: Send + Sync {
    fn name(&self) -> &str;
    /// Hash a cleartext password in the form the server expects.
    fn hash_password(&self, password: &str) -> String;
    /// Encode one client command into a single wire line (without newline).
    fn encode(&self, command: &ClientCommand) -> Result<String, ProtocolError>;
    /// Decode one wire line (without newline).
    fn decode(&self, line: &str) -> Result<ServerMessage, ProtocolError>;
    /// Default compatibility flags for this protocol revision.
    fn default_compat_flags(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Convenience: encode a full command including trailing newline.
pub fn encode_line(protocol: &dyn LobbyProtocol, command: &ClientCommand) -> Result<String, ProtocolError> {
    let mut line = protocol.encode(command)?;
    // Never allow line injection into the wire protocol.
    line = line.replace(['\r', '\n'], " ");
    line.push('\n');
    Ok(line)
}
