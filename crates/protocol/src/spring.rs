// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use base64::Engine as _;
use md5::{Digest, Md5};

use crate::{
    AddUserInfo, BattleOpenedInfo, BattleStatus, BotInfo, ClientCommand, ClientStatus,
    LobbyProtocol, ProtocolError, ServerMessage, StartRect,
};

/// Spring / uberserver lobby protocol ("TASServer protocol").
#[derive(Debug, Default, Clone, Copy)]
pub struct SpringProtocol;

impl SpringProtocol {
    pub fn new() -> Self {
        Self
    }
}

/// Encode a password the way uberserver's legacy auth expects:
/// base64(md5(utf8(password))).
pub fn hash_spring_password(password: &str) -> String {
    let digest = Md5::digest(password.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

fn take_token<'a>(s: &'a str) -> Option<(&'a str, &'a str)> {
    let s = s.trim_start_matches(' ');
    if s.is_empty() {
        return None;
    }
    match s.find(' ') {
        Some(i) => Some((&s[..i], &s[i + 1..])),
        None => Some((s, "")),
    }
}

fn parse_i32(cmd: &str, s: &str) -> Result<i32, ProtocolError> {
    s.parse::<i32>().map_err(|_| ProtocolError::InvalidNumber {
        command: cmd.into(),
        value: s.into(),
    })
}

fn parse_u32(cmd: &str, s: &str) -> Result<u32, ProtocolError> {
    s.parse::<u32>().map_err(|_| ProtocolError::InvalidNumber {
        command: cmd.into(),
        value: s.into(),
    })
}

fn parse_tags(s: &str) -> Vec<(String, String)> {
    s.split('\t')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (p.to_string(), String::new()),
        })
        .collect()
}

fn tag_get<'a>(tags: &'a [(String, String)], key: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn malformed(command: &str, reason: impl Into<String>) -> ProtocolError {
    ProtocolError::Malformed {
        command: command.into(),
        reason: reason.into(),
    }
}

fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

impl LobbyProtocol for SpringProtocol {
    fn name(&self) -> &str {
        "spring-tasserver"
    }

    fn hash_password(&self, password: &str) -> String {
        hash_spring_password(password)
    }

    fn default_compat_flags(&self) -> Vec<String> {
        // uberserver's flag_map: 'u' = say2/battle unification, 'sp' = scriptPassword.
        // 'b' (battleAuth) is optional and left out so joins do not require host approval.
        vec!["u".into(), "sp".into()]
    }

    fn encode(&self, command: &ClientCommand) -> Result<String, ProtocolError> {
        let line = match command {
            ClientCommand::Login {
                username,
                password_hash,
                local_ip,
                agent,
                client_id,
                compat_flags,
            } => {
                let local_ip = if local_ip.trim().is_empty() {
                    "*"
                } else {
                    local_ip.trim()
                };
                format!(
                    "LOGIN {} {} 0 {} {}\t{}\t{}",
                    one_line(username),
                    one_line(password_hash),
                    local_ip,
                    one_line(agent),
                    client_id,
                    compat_flags.join(" ")
                )
            }
            ClientCommand::Register {
                username,
                password_hash,
                email,
            } => {
                if email.trim().is_empty() {
                    format!("REGISTER {} {}", one_line(username), one_line(password_hash))
                } else {
                    format!(
                        "REGISTER {} {} {}",
                        one_line(username),
                        one_line(password_hash),
                        one_line(email)
                    )
                }
            }
            ClientCommand::ConfirmAgreement { code } => {
                if code.trim().is_empty() {
                    "CONFIRMAGREEMENT".to_string()
                } else {
                    format!("CONFIRMAGREEMENT {}", one_line(code))
                }
            }
            ClientCommand::Ping { reply } => match reply {
                Some(r) => format!("PING {}", one_line(r)),
                None => "PING".to_string(),
            },
            ClientCommand::Exit { reason } => match reason {
                Some(r) => format!("EXIT {}", one_line(r)),
                None => "EXIT".to_string(),
            },
            ClientCommand::Channels => "CHANNELS".into(),
            ClientCommand::ListCompFlags => "LISTCOMPFLAGS".into(),
            ClientCommand::Join { channel, key } => match key {
                Some(k) if !k.is_empty() => format!("JOIN {} {}", one_line(channel), one_line(k)),
                _ => format!("JOIN {}", one_line(channel)),
            },
            ClientCommand::Leave { channel, reason } => match reason {
                Some(r) if !r.is_empty() => {
                    format!("LEAVE {} {}", one_line(channel), one_line(r))
                }
                _ => format!("LEAVE {}", one_line(channel)),
            },
            ClientCommand::Say { channel, message } => {
                format!("SAY {} {}", one_line(channel), one_line(message))
            }
            ClientCommand::SayEx { channel, message } => {
                format!("SAYEX {} {}", one_line(channel), one_line(message))
            }
            ClientCommand::SayPrivate { user, message } => {
                format!("SAYPRIVATE {} {}", one_line(user), one_line(message))
            }
            ClientCommand::SayPrivateEx { user, message } => {
                format!("SAYPRIVATEEX {} {}", one_line(user), one_line(message))
            }
            ClientCommand::SayBattle { message } => format!("SAYBATTLE {}", one_line(message)),
            ClientCommand::SayBattleEx { message } => {
                format!("SAYBATTLEEX {}", one_line(message))
            }
            ClientCommand::OpenBattle {
                battle_type,
                nat_type,
                password,
                port,
                max_players,
                mod_hash,
                rank,
                map_hash,
                engine,
                version,
                map_name,
                title,
                mod_name,
            } => {
                let password = if password.is_empty() { "*" } else { password };
                format!(
                    "OPENBATTLE {} {} {} {} {} {} {} {} {}\t{}\t{}\t{}\t{}",
                    battle_type,
                    nat_type,
                    one_line(password),
                    port,
                    max_players,
                    mod_hash,
                    rank,
                    map_hash,
                    one_line(engine),
                    one_line(version),
                    one_line(map_name),
                    one_line(title),
                    one_line(mod_name)
                )
            }
            ClientCommand::JoinBattle {
                battle_id,
                password,
                script_password,
            } => {
                let mut s = format!("JOINBATTLE {}", battle_id);
                if let Some(p) = password {
                    s.push(' ');
                    s.push_str(&one_line(p));
                    if let Some(sp) = script_password {
                        s.push(' ');
                        s.push_str(&one_line(sp));
                    }
                } else if let Some(sp) = script_password {
                    s.push_str(" * ");
                    s.push_str(&one_line(sp));
                }
                s
            }
            ClientCommand::LeaveBattle => "LEAVEBATTLE".into(),
            ClientCommand::MyBattleStatus {
                status,
                team_color,
            } => format!("MYBATTLESTATUS {} {}", status.encode(), team_color),
            ClientCommand::UpdateBattleInfo {
                spectators,
                locked,
                map_hash,
                map_name,
            } => format!(
                "UPDATEBATTLEINFO {} {} {} {}",
                spectators,
                if *locked { 1 } else { 0 },
                map_hash,
                one_line(map_name)
            ),
            ClientCommand::SetScriptTags { tags } => {
                let body = tags
                    .iter()
                    .filter(|(k, _)| !k.is_empty())
                    .map(|(k, v)| format!("{}={}", k.to_lowercase(), one_line(v)))
                    .collect::<Vec<_>>()
                    .join("\t");
                format!("SETSCRIPTTAGS {}", body)
            }
            ClientCommand::RemoveScriptTags { tags } => {
                format!("REMOVESCRIPTTAGS {}", tags.join(" "))
            }
            ClientCommand::AddStartRect {
                ally,
                left,
                top,
                right,
                bottom,
            } => format!("ADDSTARTRECT {} {} {} {} {}", ally, left, top, right, bottom),
            ClientCommand::RemoveStartRect { ally } => format!("REMOVESTARTRECT {}", ally),
            ClientCommand::AddBot {
                name,
                status,
                team_color,
                ai,
            } => format!(
                "ADDBOT {} {} {} {}",
                one_line(name),
                status.encode(),
                team_color,
                one_line(ai)
            ),
            ClientCommand::UpdateBot {
                name,
                status,
                team_color,
            } => format!("UPDATEBOT {} {} {}", one_line(name), status.encode(), team_color),
            ClientCommand::RemoveBot { name } => format!("REMOVEBOT {}", one_line(name)),
            ClientCommand::ForceTeamNo { username, team } => {
                format!("FORCETEAMNO {} {}", one_line(username), team)
            }
            ClientCommand::ForceAllyNo { username, ally } => {
                format!("FORCEALLYNO {} {}", one_line(username), ally)
            }
            ClientCommand::ForceTeamColor { username, color } => {
                format!("FORCETEAMCOLOR {} {}", one_line(username), color)
            }
            ClientCommand::ForceSpectatorMode { username } => {
                format!("FORCESPECTATORMODE {}", one_line(username))
            }
            ClientCommand::Handicap { username, value } => {
                format!("HANDICAP {} {}", one_line(username), value)
            }
            ClientCommand::KickFromBattle { username } => {
                format!("KICKFROMBATTLE {}", one_line(username))
            }
            ClientCommand::Ring { username } => format!("RING {}", one_line(username)),
            ClientCommand::JoinBattleAccept { username } => {
                format!("JOINBATTLEACCEPT {}", one_line(username))
            }
            ClientCommand::JoinBattleDeny { username, reason } => match reason {
                Some(r) if !r.is_empty() => {
                    format!("JOINBATTLEDENY {} {}", one_line(username), one_line(r))
                }
                _ => format!("JOINBATTLEDENY {}", one_line(username)),
            },
            ClientCommand::DisableUnits { units } => format!("DISABLEUNITS {}", units.join(" ")),
            ClientCommand::EnableUnits { units } => format!("ENABLEUNITS {}", units.join(" ")),
            ClientCommand::EnableAllUnits => "ENABLEALLUNITS".into(),
            ClientCommand::ChannelTopic { channel, topic } => {
                format!("CHANNELTOPIC {} {}", one_line(channel), one_line(topic))
            }
            ClientCommand::MyStatus { status } => format!("MYSTATUS {}", status.encode()),
            ClientCommand::GetUserInfo { username } => match username {
                Some(u) if !u.is_empty() => format!("GETUSERINFO {}", one_line(u)),
                _ => "GETUSERINFO".into(),
            },
            ClientCommand::Ignore { username, reason } => match reason {
                Some(r) if !r.is_empty() => {
                    format!("IGNORE userName={}\treason={}", one_line(username), one_line(r))
                }
                _ => format!("IGNORE userName={}", one_line(username)),
            },
            ClientCommand::Unignore { username } => format!("UNIGNORE userName={}", one_line(username)),
            ClientCommand::IgnoreList => "IGNORELIST".into(),
            ClientCommand::FriendList => "FRIENDLIST".into(),
            ClientCommand::FriendRequestList => "FRIENDREQUESTLIST".into(),
            ClientCommand::FriendRequest { username, msg } => match msg {
                Some(m) if !m.is_empty() => {
                    format!("FRIENDREQUEST userName={}\tmsg={}", one_line(username), one_line(m))
                }
                _ => format!("FRIENDREQUEST userName={}", one_line(username)),
            },
            ClientCommand::AcceptFriendRequest { username } => {
                format!("ACCEPTFRIENDREQUEST userName={}", one_line(username))
            }
            ClientCommand::DeclineFriendRequest { username } => {
                format!("DECLINEFRIENDREQUEST userName={}", one_line(username))
            }
            ClientCommand::Unfriend { username } => {
                format!("UNFRIEND userName={}", one_line(username))
            }
            ClientCommand::ChangePassword {
                current_hash,
                new_hash,
            } => format!("CHANGEPASSWORD {} {}", one_line(current_hash), one_line(new_hash)),
            ClientCommand::RenameAccount { new_name } => {
                format!("RENAMEACCOUNT {}", one_line(new_name))
            }
            ClientCommand::GetChannelMessages {
                channel,
                last_message_id,
            } => format!(
                "GETCHANNELMESSAGES {} {}",
                one_line(channel),
                one_line(last_message_id)
            ),
            ClientCommand::PortTest { port } => format!("PORTTEST {}", port),
            ClientCommand::Raw(line) => one_line(line),
        };
        Ok(line)
    }

    fn decode(&self, line: &str) -> Result<ServerMessage, ProtocolError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Err(ProtocolError::Empty);
        }
        let (cmd_raw, rest) = match line.find(' ') {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, ""),
        };
        let command = cmd_raw.to_ascii_uppercase();
        let cmd = command.as_str();

        let msg = match cmd {
            "ACCEPTED" => ServerMessage::Accepted {
                username: rest.trim().to_string(),
            },
            "DENIED" => ServerMessage::Denied {
                reason: rest.to_string(),
            },
            "REDIRECT" => ServerMessage::Redirect(rest.trim().to_string()),
            "QUEUED" => ServerMessage::Queued {
                raw: rest.to_string(),
            },
            "AGREEMENT" => ServerMessage::Agreement {
                line: rest.to_string(),
            },
            "AGREEMENTEND" => ServerMessage::AgreementEnd,
            "MOTD" => ServerMessage::Motd {
                line: rest.to_string(),
            },
            "LOGININFOEND" => ServerMessage::LoginInfoEnd,
            "ADDUSER" => {
                let Some((username, r1)) = take_token(rest) else {
                    return Err(malformed(cmd, "missing username"));
                };
                let Some((country, r2)) = take_token(r1) else {
                    return Err(malformed(cmd, "missing country"));
                };
                let (user_id, agent) = if r2.is_empty() {
                    (None, String::new())
                } else {
                    let (tok, after) = take_token(r2).unwrap();
                    if tok == "None" {
                        (None, after.trim().to_string())
                    } else if let Ok(id) = tok.parse::<u64>() {
                        (Some(id), after.trim().to_string())
                    } else {
                        // legacy format: ADDUSER nick country cpu userid agent
                        let (id_tok, agent_rest) = take_token(after).unwrap_or(("", ""));
                        let id = if id_tok == "None" {
                            None
                        } else {
                            id_tok.parse::<u64>().ok()
                        };
                        (id, agent_rest.trim().to_string())
                    }
                };
                ServerMessage::AddUser(AddUserInfo {
                    username: username.to_string(),
                    country: country.to_string(),
                    user_id,
                    agent,
                })
            }
            "REMOVEUSER" => ServerMessage::RemoveUser {
                username: words(rest).first().copied().unwrap_or("").to_string(),
            },
            "CLIENTSTATUS" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected username and status"));
                }
                ServerMessage::ClientStatus {
                    username: w[0].to_string(),
                    status: ClientStatus::parse_str(w[1])?,
                }
            }
            "CHANNEL" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected channel and count"));
                }
                // topic may contain spaces, recover from raw rest after the second token
                let mut it = rest.splitn(3, ' ');
                let name = it.next().unwrap_or("").to_string();
                let count_s = it.next().unwrap_or("0");
                let topic = it.next().map(|s| s.to_string());
                ServerMessage::Channel {
                    name,
                    user_count: parse_u32(cmd, count_s).unwrap_or(0),
                    topic,
                }
            }
            "ENDOFCHANNELS" => ServerMessage::ChannelsEnd,
            "CHANNELTOPIC" => {
                // New servers: CHANNELTOPIC <channel> <topic_user> <topic>
                // Old servers: CHANNELTOPIC <channel> <topic>
                let parts: Vec<&str> = rest.splitn(3, ' ').collect();
                let channel = parts.first().copied().unwrap_or("").to_string();
                if parts.len() >= 3 {
                    ServerMessage::ChannelTopic {
                        channel,
                        user: parts[1].to_string(),
                        topic: parts[2].to_string(),
                    }
                } else {
                    ServerMessage::ChannelTopic {
                        channel,
                        user: String::new(),
                        topic: parts.get(1).copied().unwrap_or("").to_string(),
                    }
                }
            }
            "JOIN" => ServerMessage::Join {
                channel: words(rest).first().copied().unwrap_or("").to_string(),
            },
            "JOINED" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected channel and username"));
                }
                ServerMessage::Joined {
                    channel: w[0].to_string(),
                    username: w[1].to_string(),
                }
            }
            "JOINFAILED" => {
                let w = words(rest);
                if w.len() >= 2 {
                    ServerMessage::JoinFailed {
                        target: Some(w[0].to_string()),
                        reason: rest.trim_start().splitn(2, ' ').nth(1).unwrap_or("").to_string(),
                    }
                } else {
                    ServerMessage::JoinFailed {
                        target: None,
                        reason: rest.to_string(),
                    }
                }
            }
            "LEFT" => {
                let mut it = rest.splitn(3, ' ');
                let channel = it.next().unwrap_or("").to_string();
                let username = it.next().unwrap_or("").to_string();
                let reason = it.next().map(|s| s.to_string());
                ServerMessage::Left {
                    channel,
                    username,
                    reason,
                }
            }
            "CLIENTS" => {
                let w = words(rest);
                if w.is_empty() {
                    return Err(malformed(cmd, "missing channel"));
                }
                ServerMessage::Clients {
                    channel: w[0].to_string(),
                    users: w[1..].iter().map(|s| s.to_string()).collect(),
                }
            }
            "CLIENTSFROM" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "missing channel/bridge"));
                }
                ServerMessage::ClientsFrom {
                    channel: w[0].to_string(),
                    bridge: w[1].to_string(),
                    users: w[2..].iter().map(|s| s.to_string()).collect(),
                }
            }
            "SAID" => {
                let w = words(rest);
                let channel = w.first().copied().unwrap_or("");
                let username = w.get(1).copied().unwrap_or("");
                let message = split_after_n_tokens(rest, 2);
                ServerMessage::Said {
                    channel: channel.to_string(),
                    username: username.to_string(),
                    message,
                }
            }
            "SAIDEX" => {
                let w = words(rest);
                ServerMessage::SaidEx {
                    channel: w.first().copied().unwrap_or("").to_string(),
                    username: w.get(1).copied().unwrap_or("").to_string(),
                    message: split_after_n_tokens(rest, 2),
                }
            }
            "SAIDFROM" => {
                let w = words(rest);
                ServerMessage::SaidFrom {
                    channel: w.first().copied().unwrap_or("").to_string(),
                    username: w.get(1).copied().unwrap_or("").to_string(),
                    message: split_after_n_tokens(rest, 2),
                }
            }
            "SAIDPRIVATE" => {
                let (user, message) = split2(rest);
                ServerMessage::SaidPrivate {
                    username: user,
                    message,
                }
            }
            "SAIDPRIVATEEX" => {
                let (user, message) = split2(rest);
                ServerMessage::SaidPrivateEx {
                    username: user,
                    message,
                }
            }
            "SAYPRIVATE" => {
                let (user, message) = split2(rest);
                ServerMessage::SayPrivate {
                    username: user,
                    message,
                }
            }
            "SAYPRIVATEEX" => {
                let (user, message) = split2(rest);
                ServerMessage::SayPrivateEx {
                    username: user,
                    message,
                }
            }
            "SAIDBATTLE" => {
                let (user, message) = split2(rest);
                ServerMessage::SaidBattle {
                    username: user,
                    message,
                }
            }
            "SAIDBATTLEEX" => {
                let (user, message) = split2(rest);
                ServerMessage::SaidBattleEx {
                    username: user,
                    message,
                }
            }
            "BATTLEOPENED" => {
                let (head, tail) = match rest.find('\t') {
                    Some(i) => (&rest[..i], Some(&rest[i + 1..])),
                    None => (rest, None),
                };
                let w = words(head);
                if w.len() < 11 || tail.is_none() {
                    return Err(malformed(cmd, "unexpected BATTLEOPENED format"));
                }
                let tabs: Vec<&str> = tail.unwrap().split('\t').collect();
                if tabs.len() < 4 {
                    return Err(malformed(cmd, "expected 4 tab-separated fields"));
                }
                ServerMessage::BattleOpened(BattleOpenedInfo {
                    battle_id: parse_i32(cmd, w[0])?,
                    battle_type: parse_i32(cmd, w[1])?,
                    nat_type: parse_i32(cmd, w[2])?,
                    host: w[3].to_string(),
                    ip: w[4].to_string(),
                    port: w[5].parse::<u16>().unwrap_or(0),
                    max_players: w[6].parse::<u32>().unwrap_or(0),
                    passworded: w[7] != "0",
                    rank: w[8].parse::<u8>().unwrap_or(0),
                    map_hash: parse_i32(cmd, w[9]).unwrap_or(0),
                    engine: w[10].to_string(),
                    version: tabs[0].to_string(),
                    map: tabs[1].to_string(),
                    title: tabs[2].to_string(),
                    mod_name: tabs[3].to_string(),
                    channel_name: tabs.get(4).and_then(|s| {
                        if s.is_empty() {
                            None
                        } else {
                            Some(s.to_string())
                        }
                    }),
                })
            }
            "UPDATEBATTLEINFO" => {
                let w = words(rest);
                if w.len() < 5 {
                    return Err(malformed(cmd, "expected 5 arguments"));
                }
                ServerMessage::UpdateBattleInfo {
                    battle_id: parse_i32(cmd, w[0])?,
                    spectators: parse_u32(cmd, w[1])?,
                    locked: w[2] != "0",
                    map_hash: parse_i32(cmd, w[3])?,
                    map_name: split_after_n_tokens(rest, 4),
                }
            }
            "BATTLECLOSED" => {
                let w = words(rest);
                if w.is_empty() {
                    return Err(malformed(cmd, "missing battle id"));
                }
                ServerMessage::BattleClosed {
                    battle_id: parse_i32(cmd, w[0])?,
                }
            }
            "JOINBATTLE" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected battle id and hash"));
                }
                ServerMessage::JoinBattle {
                    battle_id: parse_i32(cmd, w[0])?,
                    hash_code: w[1].to_string(),
                    channel_name: w.get(2).map(|s| s.to_string()),
                }
            }
            "JOINEDBATTLE" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected battle id and username"));
                }
                ServerMessage::JoinedBattle {
                    battle_id: parse_i32(cmd, w[0])?,
                    username: w[1].to_string(),
                    script_password: w.get(2).map(|s| s.to_string()),
                }
            }
            "LEFTBATTLE" => {
                let w = words(rest);
                if w.len() < 2 {
                    return Err(malformed(cmd, "expected battle id and username"));
                }
                ServerMessage::LeftBattle {
                    battle_id: parse_i32(cmd, w[0])?,
                    username: w[1].to_string(),
                }
            }
            "JOINBATTLEREQUEST" => {
                let w = words(rest);
                if w.is_empty() {
                    return Err(malformed(cmd, "missing username"));
                }
                ServerMessage::JoinBattleRequest {
                    username: w[0].to_string(),
                    ip: w.get(1).copied().unwrap_or("").to_string(),
                }
            }
            "REQUESTBATTLESTATUS" => ServerMessage::RequestBattleStatus,
            "CLIENTBATTLESTATUS" => {
                let w = words(rest);
                if w.len() < 3 {
                    return Err(malformed(cmd, "expected username, status and color"));
                }
                ServerMessage::ClientBattleStatus {
                    username: w[0].to_string(),
                    status: BattleStatus::parse_str(w[1])?,
                    team_color: parse_i32(cmd, w[2])?,
                }
            }
            "OPENBATTLE" => {
                let w = words(rest);
                if w.is_empty() {
                    return Err(malformed(cmd, "missing battle id"));
                }
                ServerMessage::OpenBattle {
                    battle_id: parse_i32(cmd, w[0])?,
                }
            }
            "OPENBATTLEFAILED" => ServerMessage::OpenBattleFailed {
                reason: rest.to_string(),
            },
            "JOINBATTLEFAILED" => ServerMessage::JoinBattleFailed {
                reason: rest.to_string(),
            },
            "ADDBOT" => {
                let w = words(rest);
                if w.len() < 5 {
                    return Err(malformed(cmd, "expected battle id, name, owner, status, color"));
                }
                let ai = split_after_n_tokens(rest, 5);
                ServerMessage::AddBot(BotInfo {
                    battle_id: parse_i32(cmd, w[0])?,
                    name: w[1].to_string(),
                    owner: w[2].to_string(),
                    status: BattleStatus::parse_str(w[3])?,
                    team_color: parse_i32(cmd, w[4])?,
                    ai,
                })
            }
            "UPDATEBOT" => {
                let w = words(rest);
                if w.len() < 4 {
                    return Err(malformed(cmd, "expected battle id, name, status, color"));
                }
                ServerMessage::UpdateBot {
                    battle_id: parse_i32(cmd, w[0])?,
                    name: w[1].to_string(),
                    status: BattleStatus::parse_str(w[2])?,
                    team_color: parse_i32(cmd, w[3])?,
                }
            }
            "REMOVEBOT" => {
                let w = words(rest);
                match w.len() {
                    0 => return Err(malformed(cmd, "missing bot name")),
                    1 => ServerMessage::RemoveBot {
                        battle_id: 0,
                        name: w[0].to_string(),
                    },
                    _ => ServerMessage::RemoveBot {
                        battle_id: parse_i32(cmd, w[0])?,
                        name: w[1].to_string(),
                    },
                }
            }
            "SETSCRIPTTAGS" => {
                let tags = parse_tags(rest.trim_end_matches('\t'))
                    .into_iter()
                    .filter(|(k, _)| !k.is_empty())
                    .collect();
                ServerMessage::SetScriptTags { tags }
            }
            "REMOVESCRIPTTAGS" => ServerMessage::RemoveScriptTags {
                tags: words(rest).iter().map(|s| s.to_string()).collect(),
            },
            "ADDSTARTRECT" => {
                let w = words(rest);
                if w.len() < 5 {
                    return Err(malformed(cmd, "expected 5 arguments"));
                }
                ServerMessage::AddStartRect(StartRect {
                    ally: w[0].parse().unwrap_or(0),
                    left: parse_u32(cmd, w[1])?,
                    top: parse_u32(cmd, w[2])?,
                    right: parse_u32(cmd, w[3])?,
                    bottom: parse_u32(cmd, w[4])?,
                })
            }
            "REMOVESTARTRECT" => ServerMessage::RemoveStartRect {
                ally: words(rest)
                    .first()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
            },
            "DISABLEUNITS" => ServerMessage::DisableUnits {
                units: words(rest).iter().map(|s| s.to_string()).collect(),
            },
            "ENABLEUNITS" => ServerMessage::EnableUnits {
                units: words(rest).iter().map(|s| s.to_string()).collect(),
            },
            "ENABLEALLUNITS" => ServerMessage::EnableAllUnits,
            "FORCEQUITBATTLE" => ServerMessage::ForceQuitBattle {
                reason: if rest.trim().is_empty() {
                    None
                } else {
                    Some(rest.to_string())
                },
            },
            "RING" => ServerMessage::Ring {
                username: words(rest).first().copied().unwrap_or("").to_string(),
            },
            "SERVERMSG" => ServerMessage::ServerMsg {
                message: rest.to_string(),
            },
            "SERVERMSGBOX" => ServerMessage::ServerMsgBox {
                message: rest.to_string(),
            },
            "BROADCAST" => ServerMessage::Broadcast {
                message: rest.to_string(),
            },
            "CHANNELMESSAGE" => {
                let (channel, message) = split2(rest);
                ServerMessage::ChannelMessage { channel, message }
            }
            "FAILED" => {
                let tags = parse_tags(rest);
                let cmd_tag = tag_get(&tags, "cmd").map(|s| s.to_string());
                let msg = tag_get(&tags, "msg")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| rest.to_string());
                ServerMessage::Failed {
                    msg,
                    cmd: cmd_tag,
                    raw: rest.to_string(),
                }
            }
            "OK" => {
                let tags = parse_tags(rest);
                let cmd = tag_get(&tags, "cmd")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| rest.to_string());
                ServerMessage::Ok {
                    cmd,
                    raw: rest.to_string(),
                }
            }
            "PONG" => ServerMessage::Pong {
                reply: if rest.trim().is_empty() {
                    None
                } else {
                    Some(rest.trim().to_string())
                },
            },
            "COMPFLAGS" => ServerMessage::CompFlags {
                flags: words(rest).iter().map(|s| s.to_string()).collect(),
            },
            "REGISTRATIONACCEPTED" => ServerMessage::RegistrationAccepted,
            "REGISTRATIONDENIED" => ServerMessage::RegistrationDenied {
                reason: rest.to_string(),
            },
            "REGISTRATIONURL" => ServerMessage::RegistrationUrl {
                url: rest.trim().to_string(),
            },
            "FRIEND" => {
                let tags = parse_tags(rest);
                let username = tag_get(&tags, "userName")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| rest.trim().to_string());
                ServerMessage::Friend { username }
            }
            "FRIENDLIST" => {
                let tags = parse_tags(rest);
                let username = tag_get(&tags, "userName")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| rest.trim().to_string());
                ServerMessage::FriendListEntry { username }
            }
            "FRIENDLISTEND" => ServerMessage::FriendListEnd,
            "FRIENDREQUEST" => {
                let tags = parse_tags(rest);
                ServerMessage::FriendRequest {
                    username: tag_get(&tags, "userName").unwrap_or("").to_string(),
                    msg: tag_get(&tags, "msg").map(|s| s.to_string()),
                }
            }
            "FRIENDREQUESTLIST" => {
                let tags = parse_tags(rest);
                ServerMessage::FriendRequestListEntry {
                    username: tag_get(&tags, "userName").unwrap_or("").to_string(),
                    msg: tag_get(&tags, "msg").map(|s| s.to_string()),
                }
            }
            "FRIENDREQUESTLISTEND" => ServerMessage::FriendRequestListEnd,
            "UNFRIEND" => {
                let tags = parse_tags(rest);
                let username = tag_get(&tags, "userName")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| rest.trim().to_string());
                ServerMessage::Unfriend { username }
            }
            "IGNORE" => {
                let tags = parse_tags(rest);
                ServerMessage::Ignore {
                    username: tag_get(&tags, "userName").unwrap_or("").to_string(),
                    reason: tag_get(&tags, "reason").map(|s| s.to_string()),
                }
            }
            "UNIGNORE" => {
                let tags = parse_tags(rest);
                ServerMessage::Unignore {
                    username: tag_get(&tags, "userName").unwrap_or("").to_string(),
                }
            }
            "IGNORELIST" => {
                let tags = parse_tags(rest);
                ServerMessage::IgnoreListEntry {
                    username: tag_get(&tags, "userName").unwrap_or("").to_string(),
                    reason: tag_get(&tags, "reason").map(|s| s.to_string()),
                }
            }
            "IGNORELISTEND" => ServerMessage::IgnoreListEnd,
            "JSON" => ServerMessage::Json {
                raw: rest.to_string(),
            },
            _ if looks_like_greeting(line) => {
                ServerMessage::Greeting(words(line).iter().map(|s| s.to_string()).collect())
            }
            _ => ServerMessage::Unknown {
                command: command.clone(),
                raw: line.to_string(),
            },
        };
        Ok(msg)
    }
}

fn split2(rest: &str) -> (String, String) {
    let mut it = rest.splitn(2, ' ');
    let a = it.next().unwrap_or("").to_string();
    let b = it.next().unwrap_or("").to_string();
    (a, b)
}

fn split_after_n_tokens(rest: &str, n: usize) -> String {
    let mut idx = 0usize;
    let bytes = rest.as_bytes();
    let mut seen = 0usize;
    while idx < bytes.len() && seen < n {
        while idx < bytes.len() && bytes[idx] == b' ' {
            idx += 1;
        }
        while idx < bytes.len() && bytes[idx] != b' ' {
            idx += 1;
        }
        seen += 1;
    }
    while idx < bytes.len() && bytes[idx] == b' ' {
        idx += 1;
    }
    rest[idx..].to_string()
}

fn looks_like_greeting(line: &str) -> bool {
    let w: Vec<&str> = line.split_whitespace().collect();
    // Typical greeting: "<server-name> <version> * <natport> 0"
    w.len() >= 5 && w.iter().any(|t| *t == "*") && w.last().is_some_and(|t| *t == "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_is_base64_md5() {
        // base64(md5("password"))
        assert_eq!(hash_spring_password("password"), "X03MO1qnZdYdgyfeuILPmQ==");
    }

    #[test]
    fn battle_status_roundtrip() {
        let bs = BattleStatus {
            ready: true,
            ally: 3,
            handicap: 100,
            mode: true,
            sync: 1,
            id: 7,
            side: 2,
        };
        let enc = bs.encode();
        assert_eq!(BattleStatus::decode(enc), bs);
        assert!(enc >= 0);
        // Spectator default from uberserver should have mode false
        assert!(!BattleStatus::decode(0).mode);
    }

    #[test]
    fn client_status_bits() {
        let st = ClientStatus {
            bot: true,
            access: true,
            rank: 5,
            away: true,
            ingame: true,
        };
        let raw = st.encode();
        assert_eq!(ClientStatus::decode(raw), st);
        assert_eq!(ClientStatus::decode(0), ClientStatus::default());
    }

    #[test]
    fn encodes_login_sentence() {
        let p = SpringProtocol;
        let line = p
            .encode(&ClientCommand::Login {
                username: "alice".into(),
                password_hash: "hash".into(),
                local_ip: "127.0.0.1".into(),
                agent: "rustlobby-0.1".into(),
                client_id: 0,
                compat_flags: vec!["u".into(), "sp".into()],
            })
            .unwrap();
        assert_eq!(
            line,
            "LOGIN alice hash 0 127.0.0.1 rustlobby-0.1\t0\tu sp"
        );
    }

    #[test]
    fn parses_battleopened_new_format() {
        let p = SpringProtocol;
        let line = "BATTLEOPENED 12 0 0 bob 127.0.0.1 8452 8 1 2 -123 spring 105.0\t105.0\tDeltaSiegeDry\tMy Battle\tBA 7.5\t__battle__3";
        match p.decode(line).unwrap() {
            ServerMessage::BattleOpened(b) => {
                assert_eq!(b.battle_id, 12);
                assert_eq!(b.host, "bob");
                assert!(b.passworded);
                assert_eq!(b.version, "105.0");
                assert_eq!(b.map, "DeltaSiegeDry");
                assert_eq!(b.title, "My Battle");
                assert_eq!(b.mod_name, "BA 7.5");
                assert_eq!(b.channel_name.as_deref(), Some("__battle__3"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_said_with_spaces() {
        let p = SpringProtocol;
        let msg = p
            .decode("SAID #main alice hello world  and more")
            .unwrap();
        assert_eq!(
            msg,
            ServerMessage::Said {
                channel: "#main".into(),
                username: "alice".into(),
                message: "hello world  and more".into()
            }
        );
    }

    #[test]
    fn parses_failed_tags() {
        let p = SpringProtocol;
        match p
            .decode("FAILED msg=not in battle\tcmd=LEAVEBATTLE")
            .unwrap()
        {
            ServerMessage::Failed { msg, cmd, .. } => {
                assert_eq!(msg, "not in battle");
                assert_eq!(cmd.as_deref(), Some("LEAVEBATTLE"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_joinedbattle_script_password() {
        let p = SpringProtocol;
        assert_eq!(
            p.decode("JOINEDBATTLE 4 alice deadbeef").unwrap(),
            ServerMessage::JoinedBattle {
                battle_id: 4,
                username: "alice".into(),
                script_password: Some("deadbeef".into())
            }
        );
    }

    #[test]
    fn greeting_detected() {
        let p = SpringProtocol;
        match p.decode("TASServer 0.38 * 8200 0").unwrap() {
            ServerMessage::Greeting(w) => assert_eq!(w[0], "TASServer"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
