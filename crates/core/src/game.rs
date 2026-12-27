// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Spring game start-script generation and detached game process spawning.
//!
//! Processes are started in their own session/process group with stdio
//! redirected to a log file, so closing or crashing the lobby never kills a
//! running game.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::state::{decode_spring_color, BattleMember, LobbyState};

fn sanitize_key(key: &str) -> String {
    let mut out: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push('_');
    }
    out
}

fn sanitize_value(value: &str) -> String {
    value.replace(['\r', '\n'], " ")
}

fn script_value(value: &str) -> String {
    sanitize_value(value)
}

struct Tdf {
    out: String,
    indent: usize,
}

impl Tdf {
    fn new() -> Self {
        Self {
            out: String::new(),
            indent: 0,
        }
    }

    fn line(&mut self, text: &str) {
        for _ in 0..self.indent {
            self.out.push('\t');
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn key(&mut self, key: &str, value: impl AsRef<str>) {
        let value = script_value(value.as_ref());
        self.line(&format!("{key}={value};"));
    }

    fn section(&mut self, name: &str, f: impl FnOnce(&mut Self)) {
        self.line(&format!("[{name}]"));
        self.line("{");
        self.indent += 1;
        f(self);
        self.indent -= 1;
        self.line("}");
    }

    fn finish(self) -> String {
        self.out
    }
}

/// One AI skirmish bot in a local (single player) game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBot {
    pub name: String,
    /// AI short name as reported by UnitSync (e.g. `NullAI`).
    pub ai_name: String,
    /// AI version (e.g. `0.1`); may be empty for AIs without a version.
    pub ai_version: String,
    pub team: u8,
    pub ally: u8,
    /// Faction/side index, resolved through the game's side list if present.
    pub side: u8,
    pub handicap: u8,
    /// Spring/BGR team color (same encoding as the lobby protocol).
    pub team_color: i32,
}

impl LocalBot {
    pub fn new(
        name: impl Into<String>,
        ai_name: impl Into<String>,
        ai_version: impl Into<String>,
        team: u8,
        ally: u8,
    ) -> Self {
        Self {
            name: name.into(),
            ai_name: ai_name.into(),
            ai_version: ai_version.into(),
            team,
            ally,
            side: 0,
            handicap: 0,
            team_color: 0x0000_ff00,
        }
    }
}

fn side_name(sides: &[String], side: u8) -> String {
    sides
        .get(side as usize)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| side.to_string())
}

fn rgb_color(team_color: i32) -> String {
    let (r, g, b) = decode_spring_color(team_color);
    format!(
        "{:.3} {:.3} {:.3}",
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0
    )
}

/// Build a Spring `script.txt` for a local (single player) game: no lobby
/// server, one human player plus optional AI skirmish bots. Used by the
/// "Single Player" tab to launch Spring directly.
///
/// `sides` are optional faction names from UnitSync (e.g. `Armada`, `Cortex`);
/// if unavailable the numeric side id is used, matching SkyLobby's fallback.
/// Team and ally IDs are remapped to contiguous 0-based indices because Spring
/// rejects team/ally references without a matching section.
pub fn build_local_script(
    map: &str,
    game: &str,
    player: &str,
    side: &str,
    sides: &[String],
    bots: &[LocalBot],
) -> Result<String, String> {
    if map.trim().is_empty() {
        return Err("a map is required".into());
    }
    if game.trim().is_empty() {
        return Err("a game is required".into());
    }
    let player = if player.trim().is_empty() {
        "Player"
    } else {
        player.trim()
    };
    let player_side = if side.trim().is_empty() {
        "0"
    } else {
        side.trim()
    };
    for bot in bots {
        if bot.name.trim().is_empty() {
            return Err("every bot needs a name".into());
        }
        if bot.ai_name.trim().is_empty() {
            return Err(format!("bot {} has no AI selected", bot.name.trim()));
        }
    }

    let mut used_teams: BTreeSet<u8> = BTreeSet::new();
    used_teams.insert(0);
    let mut used_allies: BTreeSet<u8> = BTreeSet::new();
    used_allies.insert(0);
    for bot in bots {
        used_teams.insert(bot.team);
        used_allies.insert(bot.ally);
    }
    let team_map: BTreeMap<u8, usize> = used_teams
        .iter()
        .enumerate()
        .map(|(new, old)| (*old, new))
        .collect();
    let ally_map: BTreeMap<u8, usize> = used_allies
        .iter()
        .enumerate()
        .map(|(new, old)| (*old, new))
        .collect();
    let mapped_team = |orig: u8| *team_map.get(&orig).unwrap_or(&0);
    let mapped_ally = |orig: u8| *ally_map.get(&orig).unwrap_or(&0);

    let mut tdf = Tdf::new();
    tdf.section("GAME", |g| {
        g.key("HostIP", "0.0.0.0");
        g.key("IsHost", "1");
        g.key("MyPlayerName", player);
        g.key("MapName", map);
        g.key("GameType", game);
        g.key("StartPosType", "1");
        g.key("NumPlayers", (1 + bots.len()).to_string());
        g.key("NumUsers", (1 + bots.len()).to_string());
        g.key("NumTeams", team_map.len().to_string());
        g.key("NumAllyTeams", ally_map.len().to_string());
        g.section("PLAYER0", |p| {
            p.key("Name", player);
            p.key("Spectator", "0");
            p.key("IsFromDemo", "0");
            p.key("Team", mapped_team(0).to_string());
        });
        for (i, bot) in bots.iter().enumerate() {
            g.section(&format!("AI{i}"), |a| {
                a.key("Name", bot.name.trim());
                a.key("ShortName", bot.ai_name.trim());
                if !bot.ai_version.trim().is_empty() {
                    a.key("Version", bot.ai_version.trim());
                }
                a.key("Team", mapped_team(bot.team).to_string());
                a.key("Host", "0");
                a.key("IsFromDemo", "0");
            });
        }
        for (&orig_team, &new_team) in &team_map {
            let (team_side, color, handicap) = if orig_team == 0 {
                (player_side.to_string(), "0.200 0.800 0.200".to_string(), "0".to_string())
            } else {
                let bot = bots
                    .iter()
                    .find(|b| b.team == orig_team)
                    .expect("team id came from a bot");
                (
                    side_name(sides, bot.side),
                    rgb_color(bot.team_color),
                    bot.handicap.to_string(),
                )
            };
            let ally_orig = if orig_team == 0 {
                0
            } else {
                bots.iter()
                    .find(|b| b.team == orig_team)
                    .map(|b| b.ally)
                    .unwrap_or(0)
            };
            g.section(&format!("TEAM{new_team}"), |t| {
                t.key("TeamLeader", "0");
                t.key("AllyTeam", mapped_ally(ally_orig).to_string());
                t.key("RGBColor", color);
                t.key("Side", team_side);
                t.key("Handicap", handicap);
            });
        }
        for new_ally in 0..ally_map.len() {
            g.section(&format!("ALLYTEAM{new_ally}"), |a| {
                a.key("NumAllies", "0");
            });
        }
    });
    Ok(tdf.finish())
}

pub fn build_start_script(state: &LobbyState, sides: &[String]) -> Result<String, String> {
    let cb = state
        .current_battle
        .as_ref()
        .ok_or_else(|| "not in a battle".to_string())?;
    let info = state
        .battles
        .get(&cb.battle_id)
        .ok_or_else(|| "battle info is not available".to_string())?;
    let my_name = state.username.clone();
    if my_name.is_empty() {
        return Err("not logged in".into());
    }

    let mut tdf = Tdf::new();
    tdf.section("GAME", |g| {
        if cb.am_host {
            g.key("HostIP", "0.0.0.0");
            g.key("HostPort", info.port.to_string());
            g.key("IsHost", "1");
            g.key("MyPlayerName", &my_name);
            if let Some(sp) = cb.script_password.as_ref().filter(|s| !s.is_empty()) {
                g.key("MyPasswd", sp);
            }
            g.key("MapName", &info.map);
            g.key("GameType", &info.mod_name);

            // Parse flat protocol script tags into Spring's nested sections.
            let mut game_opts: BTreeMap<String, String> = BTreeMap::new();
            let mut modoptions: BTreeMap<String, String> = BTreeMap::new();
            let mut mapoptions: BTreeMap<String, String> = BTreeMap::new();
            let mut restrict_tags: BTreeMap<String, String> = BTreeMap::new();
            let mut bot_options: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
            for (k, v) in &cb.script_tags {
                let lk = k.to_lowercase();
                if let Some(rest) = lk.strip_prefix("game/modoptions/") {
                    modoptions.insert(sanitize_key(rest), sanitize_value(v));
                } else if let Some(rest) = lk.strip_prefix("game/mapoptions/") {
                    mapoptions.insert(sanitize_key(rest), sanitize_value(v));
                } else if let Some(rest) = lk.strip_prefix("game/restrict/") {
                    restrict_tags.insert(sanitize_key(rest), sanitize_value(v));
                } else if let Some(rest) = lk.strip_prefix("game/bots/") {
                    if let Some((bot, opt)) = rest.split_once('/') {
                        bot_options
                            .entry(bot.to_string())
                            .or_default()
                            .insert(sanitize_key(opt), sanitize_value(v));
                    }
                } else if let Some(rest) = lk.strip_prefix("game/") {
                    game_opts.insert(rest.to_string(), sanitize_value(v));
                }
            }
            let startpostype: i32 = game_opts
                .get("startpostype")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            g.key("StartPosType", startpostype.to_string());

            if !mapoptions.is_empty() {
                g.section("MAPOPTIONS", |m| {
                    for (k, v) in &mapoptions {
                        m.key(k, v);
                    }
                });
            }
            if !modoptions.is_empty() {
                g.section("MODOPTIONS", |m| {
                    for (k, v) in &modoptions {
                        m.key(k, v);
                    }
                });
            }

            // Participants
            let humans: Vec<&BattleMember> = cb.members.values().collect();
            let bots: Vec<_> = cb.bots.values().collect();
            let mut used_teams: BTreeSet<u8> = BTreeSet::new();
            for m in &humans {
                if m.status.mode {
                    used_teams.insert(m.status.id);
                }
            }
            for b in &bots {
                if b.status.mode {
                    used_teams.insert(b.status.id);
                }
            }
            let team_map: BTreeMap<u8, usize> = used_teams
                .iter()
                .enumerate()
                .map(|(new, old)| (*old, new))
                .collect();
            let mapped_team = |orig: u8| *team_map.get(&orig).unwrap_or(&0);
            let mut used_allies: BTreeSet<u8> = BTreeSet::new();
            for m in &humans {
                if m.status.mode {
                    used_allies.insert(m.status.ally);
                }
            }
            for b in &bots {
                if b.status.mode {
                    used_allies.insert(b.status.ally);
                }
            }
            let ally_map: BTreeMap<u8, usize> = used_allies
                .iter()
                .enumerate()
                .map(|(new, old)| (*old, new))
                .collect();
            let mapped_ally = |orig: u8| *ally_map.get(&orig).unwrap_or(&0);

            // Restrictions
            let mut restrictions: Vec<(String, String)> = Vec::new();
            for unit in &cb.disabled_units {
                restrictions.push((unit.clone(), "0".into()));
            }
            for (unit, limit) in &restrict_tags {
                restrictions.push((unit.clone(), limit.clone()));
            }
            g.key("NumRestrictions", restrictions.len().to_string());
            if !restrictions.is_empty() {
                g.section("RESTRICT", |r| {
                    for (i, (unit, limit)) in restrictions.iter().enumerate() {
                        r.key(&format!("Unit{i}"), unit);
                        r.key(&format!("Limit{i}"), limit);
                    }
                });
            }

            let human_player_count = humans.iter().filter(|m| m.status.mode).count();
            g.key("NumPlayers", (human_player_count + bots.len()).to_string());
            g.key(
                "NumUsers",
                (humans.len() + bots.len()).to_string(),
            );
            g.key("NumTeams", team_map.len().to_string());
            g.key("NumAllyTeams", ally_map.len().to_string());

            let mut player_index: BTreeMap<String, usize> = BTreeMap::new();
            for (i, m) in humans.iter().enumerate() {
                player_index.insert(m.username.clone(), i);
            }

            for (i, m) in humans.iter().enumerate() {
                let spectator = !m.status.mode;
                let team = if spectator {
                    0
                } else {
                    mapped_team(m.status.id)
                };
                g.section(&format!("PLAYER{i}"), |p| {
                    p.key("Name", &m.username);
                    if let Some(u) = state.users.get(&m.username) {
                        if !u.country.is_empty() && u.country != "??" {
                            p.key("CountryCode", u.country.to_lowercase());
                        }
                        p.key("Rank", (u.status.rank as i32).to_string());
                    }
                    p.key("Spectator", if spectator { "1" } else { "0" });
                    p.key("IsFromDemo", "0");
                    p.key("Team", team.to_string());
                });
            }

            for (i, b) in bots.iter().enumerate() {
                let (ai_name, ai_version) = match b.ai.split_once('|') {
                    Some((n, v)) => (n.to_string(), v.to_string()),
                    None => (b.ai.clone(), String::new()),
                };
                let host = player_index
                    .get(&b.owner)
                    .copied()
                    .unwrap_or(0);
                let team = mapped_team(b.status.id);
                g.section(&format!("AI{i}"), |a| {
                    a.key("Name", &b.name);
                    a.key("ShortName", &ai_name);
                    if !ai_version.is_empty() {
                        a.key("Version", &ai_version);
                    }
                    a.key("Team", team.to_string());
                    a.key("Host", host.to_string());
                    a.key("IsFromDemo", "0");
                    if let Some(opts) = bot_options.get(&b.name.to_lowercase()) {
                        if !opts.is_empty() {
                            a.section("OPTIONS", |o| {
                                for (k, v) in opts {
                                    o.key(k, v);
                                }
                            });
                        }
                    }
                });
            }

            for (&orig_team, &new_team) in &team_map {
                let human_leader = humans
                    .iter()
                    .find(|m| m.status.mode && m.status.id == orig_team)
                    .and_then(|m| player_index.get(&m.username).copied());
                let bot_leader = bots
                    .iter()
                    .find(|b| b.status.mode && b.status.id == orig_team);
                if let Some(m) = humans
                    .iter()
                    .find(|m| m.status.mode && m.status.id == orig_team)
                {
                    let leader = human_leader.unwrap_or(0);
                    let (r, gch, bch) = decode_spring_color(m.team_color);
                    g.section(&format!("TEAM{new_team}"), |t| {
                        t.key("TeamLeader", leader.to_string());
                        t.key("AllyTeam", mapped_ally(m.status.ally).to_string());
                        t.key(
                            "RGBColor",
                            format!(
                                "{:.3} {:.3} {:.3}",
                                r as f32 / 255.0,
                                gch as f32 / 255.0,
                                bch as f32 / 255.0
                            ),
                        );
                        t.key(
                            "Side",
                            sides
                                .get(m.status.side as usize)
                                .cloned()
                                .unwrap_or_else(|| m.status.side.to_string()),
                        );
                        t.key("Handicap", m.status.handicap.to_string());
                    });
                } else if let Some(b) = bot_leader {
                    let leader = player_index.get(&b.owner).copied().unwrap_or(0);
                    let (r, gch, bch) = decode_spring_color(b.team_color);
                    g.section(&format!("TEAM{new_team}"), |t| {
                        t.key("TeamLeader", leader.to_string());
                        t.key("AllyTeam", mapped_ally(b.status.ally).to_string());
                        t.key(
                            "RGBColor",
                            format!(
                                "{:.3} {:.3} {:.3}",
                                r as f32 / 255.0,
                                gch as f32 / 255.0,
                                bch as f32 / 255.0
                            ),
                        );
                        t.key(
                            "Side",
                            sides
                                .get(b.status.side as usize)
                                .cloned()
                                .unwrap_or_else(|| b.status.side.to_string()),
                        );
                        t.key("Handicap", b.status.handicap.to_string());
                    });
                }
            }

            for (&orig_ally, &new_ally) in &ally_map {
                g.section(&format!("ALLYTEAM{new_ally}"), |a| {
                    a.key("NumAllies", "0");
                    if let Some(rect) = cb.start_rects.get(&orig_ally) {
                        if startpostype == 2 || startpostype == 3 {
                            a.key(
                                "StartRectLeft",
                                format!("{:.4}", rect.left as f32 / 200.0),
                            );
                            a.key(
                                "StartRectTop",
                                format!("{:.4}", rect.top as f32 / 200.0),
                            );
                            a.key(
                                "StartRectRight",
                                format!("{:.4}", rect.right as f32 / 200.0),
                            );
                            a.key(
                                "StartRectBottom",
                                format!("{:.4}", rect.bottom as f32 / 200.0),
                            );
                        }
                    }
                });
            }
        } else {
            // Client start script only tells Spring how to connect.
            let host_ip = cb
                .script_tags
                .get("game/hostip")
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| info.ip.clone());
            g.key("HostIP", host_ip);
            g.key("HostPort", info.port.to_string());
            g.key("SourcePort", "0");
            g.key("MyPlayerName", &my_name);
            if let Some(sp) = cb.script_password.as_ref().filter(|s| !s.is_empty()) {
                g.key("MyPasswd", sp);
            }
            g.key("IsHost", "0");
        }
    });
    Ok(tdf.finish())
}

/// Description of a detached process launch.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub log_file: PathBuf,
}

pub struct LaunchedGame {
    pub pid: u32,
    pub child: Child,
}

/// Spawn the game detached from the lobby process:
/// * Unix: `setsid()` creates a new session/process group with no controlling terminal, so terminal hangs/ups and lobby exit never signal the game; stdin is null and stdout/stderr go to a log file.
/// * Windows: `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` (no inherited console/job coupling).
pub fn spawn_detached(spec: &LaunchSpec) -> Result<LaunchedGame, String> {
    if let Some(parent) = spec.log_file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&spec.log_file)
        .map_err(|e| format!("open log {}: {e}", spec.log_file.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("clone log handle: {e}"))?;

    let mut cmd = Command::new(&spec.executable);
    cmd.args(&spec.args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // New session: detaches from the lobby's controlling terminal
                // and process group. Closing the lobby will not signal us.
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", spec.executable.display()))?;
    let pid = child.id();
    Ok(LaunchedGame { pid, child })
}

/// Convenience: write `script.txt` under `spring_root` and return its path.
pub fn write_script(spring_root: &Path, script: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(spring_root)
        .map_err(|e| format!("create {}: {e}", spring_root.display()))?;
    let path = spring_root.join("script.txt");
    fs::write(&path, script).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{BattleMember, CurrentBattle};
    use lobby_protocol::{BattleOpenedInfo, BattleStatus, BotInfo};

    fn battle_state() -> LobbyState {
        let mut s = LobbyState::new();
        s.username = "alice".into();
        s.logged_in = true;
        s.apply(lobby_protocol::ServerMessage::BattleOpened(BattleOpenedInfo {
            battle_id: 1,
            battle_type: 0,
            nat_type: 0,
            host: "alice".into(),
            ip: "127.0.0.1".into(),
            port: 8452,
            max_players: 8,
            passworded: false,
            rank: 0,
            map_hash: 100,
            engine: "spring".into(),
            version: "105.0".into(),
            map: "DeltaSiegeDry".into(),
            title: "Test".into(),
            mod_name: "BA V1".into(),
            channel_name: Some("__battle__1".into()),
        }));
        let mut cb = CurrentBattle::new(1, "hash".into(), Some("__battle__1".into()), true);
        cb.script_password = Some("secret".into());
        cb.script_tags.insert("game/startpostype".into(), "2".into());
        cb.script_tags
            .insert("game/modoptions/maxunits".into(), "500".into());
        cb.script_tags
            .insert("game/restrict/armcom".into(), "1".into());
        cb.start_rects.insert(
            0,
            lobby_protocol::StartRect {
                ally: 0,
                left: 20,
                top: 20,
                right: 180,
                bottom: 180,
            },
        );
        cb.members.insert(
            "alice".into(),
            BattleMember {
                username: "alice".into(),
                status: BattleStatus {
                    ready: true,
                    ally: 0,
                    handicap: 0,
                    mode: true,
                    sync: 1,
                    id: 0,
                    side: 0,
                },
                team_color: 0x0000_00cc, // red (BGR)
            },
        );
        cb.bots.insert(
            "bot1".into(),
            BotInfo {
                battle_id: 1,
                name: "bot1".into(),
                owner: "alice".into(),
                status: BattleStatus {
                    ready: true,
                    ally: 1,
                    handicap: 0,
                    mode: true,
                    sync: 1,
                    id: 1,
                    side: 1,
                },
                team_color: 0x00cc_0000, // blue
                ai: "NullAI|0.1".into(),
            },
        );
        s.current_battle = Some(cb);
        s.apply(lobby_protocol::ServerMessage::SetScriptTags {
            tags: vec![],
        });
        s
    }

    #[test]
    fn host_script_contains_players_teams_bots_options() {
        let s = battle_state();
        let script = build_start_script(&s, &["Armada".into(), "Cortex".into()]).unwrap();
        assert!(script.contains("[GAME]"));
        assert!(script.contains("IsHost=1;"));
        assert!(script.contains("MapName=DeltaSiegeDry;"));
        assert!(script.contains("GameType=BA V1;"));
        assert!(script.contains("MyPasswd=secret;"));
        assert!(script.contains("StartPosType=2;"));
        assert!(script.contains("[MODOPTIONS]"));
        assert!(script.contains("maxunits=500;"));
        assert!(script.contains("[RESTRICT]"));
        assert!(script.contains("Unit0=armcom;"));
        assert!(script.contains("Limit0=1;"));
        assert!(script.contains("[PLAYER0]"));
        assert!(script.contains("Name=alice;"));
        assert!(script.contains("[AI0]"));
        assert!(script.contains("ShortName=NullAI;"));
        assert!(script.contains("[TEAM0]"));
        assert!(script.contains("Side=Armada;"));
        assert!(script.contains("[TEAM1]"));
        assert!(script.contains("Side=Cortex;"));
        assert!(script.contains("RGBColor=0.800 0.000 0.000;"));
        assert!(script.contains("[ALLYTEAM0]"));
        assert!(script.contains("StartRectLeft=0.1000;"));
    }

    #[test]
    fn local_script_has_valid_zero_based_teams_and_bots() {
        let script = build_local_script(
            "DeltaSiegeDry",
            "BA V1",
            "Player",
            "Armada",
            &["Armada".into(), "Cortex".into()],
            &[
                LocalBot {
                    name: "Bot A".into(),
                    ai_name: "NullAI".into(),
                    ai_version: "0.1".into(),
                    team: 3,
                    ally: 5,
                    side: 1,
                    handicap: 0,
                    team_color: 0x0000_ff00,
                },
                LocalBot {
                    name: "Bot B".into(),
                    ai_name: "NullAI".into(),
                    ai_version: "0.1".into(),
                    team: 3,
                    ally: 5,
                    side: 1,
                    handicap: 0,
                    team_color: 0x0000_ff00,
                },
            ],
        )
        .unwrap();
        assert!(script.contains("NumPlayers=3;"));
        assert!(script.contains("NumUsers=3;"));
        assert!(script.contains("NumTeams=2;"));
        assert!(script.contains("NumAllyTeams=2;"));
        assert!(script.contains("[PLAYER0]"));
        assert!(script.contains("Team=0;"));
        assert!(script.contains("[AI0]"));
        assert!(script.contains("[AI1]"));
        assert!(script.contains("Name=Bot A;"));
        assert!(script.contains("ShortName=NullAI;"));
        assert!(script.contains("Version=0.1;"));
        assert!(script.contains("[TEAM0]"));
        assert!(script.contains("[TEAM1]"));
        assert!(script.contains("AllyTeam=1;"));
        assert!(script.contains("Side=Armada;"));
        assert!(script.contains("Side=Cortex;"));
        assert!(script.contains("[ALLYTEAM0]"));
        assert!(script.contains("[ALLYTEAM1]"));
        assert!(!script.contains("[TEAM3]"));
        assert!(!script.contains("[ALLYTEAM5]"));
        assert_eq!(script.matches("[ALLYTEAM1]").count(), 1);
        // Only one TEAM section is emitted for the two bots sharing team 3.
        assert_eq!(script.matches("[TEAM1]").count(), 1);
    }

    #[test]
    fn local_script_without_bots_uses_zero_based_ids() {
        let script =
            build_local_script("DeltaSiegeDry", "BA V1", "Player", "0", &[], &[]).unwrap();
        assert!(script.contains("NumPlayers=1;"));
        assert!(script.contains("NumAllyTeams=1;"));
        assert!(script.contains("[PLAYER0]"));
        assert!(script.contains("Team=0;"));
        assert!(script.contains("[TEAM0]"));
        assert!(script.contains("AllyTeam=0;"));
        assert!(script.contains("[ALLYTEAM0]"));
        assert!(!script.contains("[TEAM1]"));
        assert!(!script.contains("[ALLYTEAM1]"));
    }

    #[test]
    fn client_script_is_minimal() {
        let mut s = battle_state();
        s.current_battle.as_mut().unwrap().am_host = false;
        s.current_battle.as_mut().unwrap().script_password = Some("pw".into());
        let script = build_start_script(&s, &[]).unwrap();
        assert!(script.contains("HostIP=127.0.0.1;"));
        assert!(script.contains("HostPort=8452;"));
        assert!(script.contains("MyPlayerName=alice;"));
        assert!(script.contains("MyPasswd=pw;"));
        assert!(script.contains("IsHost=0;"));
        assert!(!script.contains("[PLAYER0]"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detached_child_is_in_its_own_session() {
        let spec = LaunchSpec {
            executable: PathBuf::from("/bin/sleep"),
            args: vec!["5".into()],
            working_dir: std::env::temp_dir(),
            log_file: std::env::temp_dir().join(format!(
                "rustlobby-detached-test-{}.log",
                std::process::id()
            )),
        };
        let mut game = spawn_detached(&spec).expect("spawn detached");
        let pid = game.pid as i32;
        let child_sid = unsafe { libc::getsid(pid) };
        let my_sid = unsafe { libc::getsid(0) };
        assert_eq!(child_sid, pid, "child should be a session leader");
        assert_ne!(child_sid, my_sid, "child session must differ from lobby");
        let _ = game.child.kill();
        let _ = game.child.wait();
        let _ = std::fs::remove_file(&spec.log_file);
    }
}
