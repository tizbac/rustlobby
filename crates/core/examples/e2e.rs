// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Manual end-to-end smoke test against a running uberserver.
//!
//! Usage: UBERSERVER_ADDR=127.0.0.1:18200 UBERSERVER_USER=admin \
//!        UBERSERVER_PASS=adminpass cargo run -p lobby-core --example e2e

use std::sync::Arc;
use std::time::{Duration, Instant};

use lobby_core::{
    BattleStatus, ClientCommand, ConnectionState, LobbyClient, LobbyState, NetEvent, SpringProtocol,
};

fn main() {
    let addr = std::env::var("UBERSERVER_ADDR").unwrap_or_else(|_| "127.0.0.1:18200".into());
    let user = std::env::var("UBERSERVER_USER").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("UBERSERVER_PASS").unwrap_or_else(|_| "adminpass".into());
    let (host, port_s) = addr.split_once(':').unwrap();
    let port: u16 = port_s.parse().unwrap();

    let protocol: Arc<dyn lobby_protocol::LobbyProtocol> = Arc::new(SpringProtocol::new());
    let mut client = LobbyClient::new(protocol.clone());
    let mut state = LobbyState::new();
    state.username = user.clone();
    state.default_channels = vec!["main".into()];
    let login = state.login_command(protocol.as_ref(), &pass);
    client.connect(host.to_string(), port, vec![login]).expect("connect");

    let start = Instant::now();
    let mut phase = 0;
    let mut battle_id: Option<i32> = None;
    let mut sent_chat = false;
    let mut sent_private = false;
    let mut sent_tags = false;
    let mut sent_rect = false;
    let mut sent_bot = false;
    let mut sent_info = false;
    let mut sent_ready = false;
    let mut sent_leave = false;
    let mut used_stls_ok = false;

    while start.elapsed() < Duration::from_secs(20) {
        for ev in client.drain() {
            match ev {
                NetEvent::Outgoing(cmd) => {
                    state.log_outgoing(protocol.as_ref(), &cmd);
                }
                NetEvent::IncomingRaw(line) => eprintln!("<- {line}"),
                NetEvent::Message(msg) => {
                    if matches!(&msg, lobby_protocol::ServerMessage::Ok { cmd, .. } if cmd.contains("STLS"))
                    {
                        used_stls_ok = true;
                    }
                    let replies = state.apply(msg);
                    for cmd in replies {
                        let _ = client.send(cmd);
                    }
                }
                NetEvent::Disconnected(reason) => {
                    println!("DISCONNECTED: {reason}");
                }
                NetEvent::Error(e) => eprintln!("net error: {e}"),
                NetEvent::Connected => println!("connected"),
            }
        }

        if state.login_complete && phase == 0 {
            println!(
                "logged in as {}; channels joined: {:?}; motd lines: {}",
                state.username,
                state.channels.values().filter(|c| c.joined).map(|c| c.name.clone()).collect::<Vec<_>>(),
                state.motd.len()
            );
            phase = 1;
        }
        if phase == 1 && state.channels.get("main").is_some_and(|c| c.joined) {
            if !sent_chat {
                let cmds = state.commands_for_input(
                    protocol.as_ref(),
                    &lobby_core::ChatTarget::Channel("main".into()),
                    "hello from rustlobby e2e",
                );
                for c in cmds {
                    let _ = client.send(c);
                }
                sent_chat = true;
            }
            if !sent_private {
                let _ = client.send(ClientCommand::SayPrivate {
                    user: user.clone(),
                    message: "private test".into(),
                });
                sent_private = true;
            }
            if state
                .channels
                .get("main")
                .map(|c| c.messages.iter().any(|m| m.text.contains("hello from rustlobby")))
                .unwrap_or(false)
            {
                phase = 2;
            }
        }
        if phase == 2 && state.current_battle.is_none() && battle_id.is_none() {
            println!("hosting a battle (TLS required by uberserver)...");
            let _ = client.send(ClientCommand::OpenBattle {
                battle_type: 0,
                nat_type: 0,
                password: "*".into(),
                port: 8452,
                max_players: 8,
                mod_hash: 1234567,
                rank: 0,
                map_hash: 7654321,
                engine: "spring".into(),
                version: "2026.11.10".into(),
                map_name: "DeltaSiegeDry".into(),
                title: "RustLobby e2e battle".into(),
                mod_name: "TestGame".into(),
            });
            phase = 3;
        }
        if let Some(cb) = &state.current_battle {
            battle_id = Some(cb.battle_id);
            if phase == 3 {
                println!("joined battle #{} channel {:?}", cb.battle_id, cb.channel_name);
                phase = 4;
            }
        }
        if phase == 4 {
            if !sent_tags {
                let _ = client.send(ClientCommand::SetScriptTags {
                    tags: vec![
                        ("game/startpostype".into(), "2".into()),
                        ("game/modoptions/test".into(), "1".into()),
                    ],
                });
                sent_tags = true;
            }
            if !sent_rect {
                let _ = client.send(ClientCommand::AddStartRect {
                    ally: 0,
                    left: 10,
                    top: 10,
                    right: 90,
                    bottom: 90,
                });
                sent_rect = true;
            }
            if !sent_bot {
                let _ = client.send(ClientCommand::AddBot {
                    name: "NullAI_1".into(),
                    status: BattleStatus {
                        ready: true,
                        ally: 1,
                        handicap: 0,
                        mode: true,
                        sync: 1,
                        id: 1,
                        side: 0,
                    },
                    team_color: 0x0000ff00,
                    ai: "NullAI|0.1".into(),
                });
                sent_bot = true;
            }
            if !sent_info {
                let _ = client.send(ClientCommand::UpdateBattleInfo {
                    spectators: 0,
                    locked: true,
                    map_hash: 424242,
                    map_name: "DeltaSiegeDry".into(),
                });
                sent_info = true;
            }
            if !sent_ready {
                if let Some(me) = state.my_battle_member() {
                    let mut st = me.status;
                    st.ready = true;
                    let _ = client.send(ClientCommand::MyBattleStatus {
                        status: st,
                        team_color: me.team_color,
                    });
                    sent_ready = true;
                }
            }
            let battle = state.battles.get(&battle_id.unwrap()).cloned();
            if let Some(b) = battle {
                let tags_ok = state
                    .current_battle
                    .as_ref()
                    .map(|cb| cb.script_tags.len() >= 2 && cb.bots.contains_key("NullAI_1") && cb.start_rects.len() == 1)
                    .unwrap_or(false);
                if tags_ok && b.locked {
                    println!("battle features worked: tags={:?} bots={:?} rects={:?} locked={} map={}",
                        state.current_battle.as_ref().unwrap().script_tags,
                        state.current_battle.as_ref().unwrap().bots.keys().collect::<Vec<_>>(),
                        state.current_battle.as_ref().unwrap().start_rects,
                        b.locked, b.map);
                    phase = 5;
                }
            }
        }
        if phase == 5 {
            if !sent_leave {
                let _ = client.send(ClientCommand::LeaveBattle);
                sent_leave = true;
            } else if state.current_battle.is_none() {
                println!("left battle; private messages: {:?}", state.private_chats.get(&user).map(|l| l.len()));
                println!("STLS OK seen: {used_stls_ok}");
                phase = 6;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    let success = phase == 6
        && used_stls_ok
        && state.connection == ConnectionState::Connected
        && sent_tags
        && sent_rect
        && sent_bot
        && sent_info
        && sent_ready
        && sent_leave;
    println!("E2E phase={phase} success={success}");
    if !success {
        eprintln!("last_failed={:?}", state.last_failed);
        eprintln!("console tail: {:?}", state.console.iter().rev().take(20).collect::<Vec<_>>());
    }
    let _ = client;
    drop(state);
    if !success {
        std::process::exit(1);
    }
}
