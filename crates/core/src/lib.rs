// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod game;
pub mod irc;
pub mod net;
pub mod state;

pub use game::{
    build_local_script, build_start_script, spawn_detached, write_script, LaunchSpec, LaunchedGame,
    LocalBot,
};
pub use irc::{parse_irc, strip_irc, IrcSpan, IRC_PALETTE};
pub use lobby_protocol::{
    BattleStatus, ClientCommand, ClientStatus, LobbyProtocol, ServerMessage, SpringProtocol,
};
pub use net::{LobbyClient, NetEvent};
pub use state::{
    canonical_channel, decode_spring_color, decode_topic, display_channel, spring_color,
    BattleMember,
    BattleState, ChannelState, ChatKind, ChatLine, ChatTarget, ConnectionState, CurrentBattle,
    LobbyState, UserState, BATTLE_COLOR_PALETTE,
};
