// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Color32, RichText};
use lobby_core::{display_channel, ChatLine, ChatTarget, ClientCommand, ConnectionState, LobbyState};

use crate::app::{ChatTab, LobbyApp, MainTab};
use crate::settings::{find_server_preset, DEFAULT_SERVERS};
use crate::util::{draw_chat_line, user_name_color};

impl LobbyApp {
    pub fn login_view(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.heading("RustLobby");
            ui.label(
                RichText::new("Spring RTS lobby")
                    .color(Color32::from_rgb(150, 165, 190)),
            );
            ui.add_space(16.0);
            let mut do_submit = false;
            let mut save_toggled = false;
            egui::Frame::NONE
                .fill(Color32::from_rgb(24, 29, 39))
                .stroke(egui::Stroke::new(1.0, Color32::from_rgb(48, 58, 78)))
                .corner_radius(8.0)
                .inner_margin(16.0)
                .show(ui, |ui| {
                    ui.set_width(390.0);
                    let current_preset = find_server_preset(&self.login_host, &self.login_port);
                    let selected_text = match current_preset {
                        Some(p) => format!("{} ({}:{})", p.alias, p.host, p.port),
                        None => {
                            if self.login_host.trim().is_empty() {
                                "Choose a server".to_string()
                            } else {
                                format!(
                                    "Custom ({}:{})",
                                    self.login_host.trim(),
                                    self.login_port.trim()
                                )
                            }
                        }
                    };
                    egui::ComboBox::from_id_salt("login_server_preset")
                        .selected_text(selected_text)
                        .width(358.0)
                        .show_ui(ui, |ui| {
                            for preset in DEFAULT_SERVERS {
                                if ui
                                    .selectable_label(
                                        current_preset.is_some_and(|p| p.alias == preset.alias),
                                        format!(
                                            "{} ({}:{})",
                                            preset.alias, preset.host, preset.port
                                        ),
                                    )
                                    .clicked()
                                {
                                    self.login_host = preset.host.into();
                                    self.login_port = preset.port.into();
                                }
                            }
                        });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Server");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.login_host)
                                .desired_width(230.0)
                                .hint_text("lobby.springrts.com"),
                        );
                        ui.label(":");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.login_port)
                                .desired_width(55.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Username");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.login_user)
                                .desired_width(280.0)
                                .hint_text("account name"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Password");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.login_pass)
                                .desired_width(280.0)
                                .password(true),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            do_submit = true;
                        }
                    });
                    if ui
                        .checkbox(
                            &mut self.save_credentials,
                            "Save credentials (system keyring)",
                        )
                        .changed()
                    {
                        save_toggled = true;
                    }
                    if let Some(msg) = &self.credential_message {
                        ui.label(
                            RichText::new(msg)
                                .size(11.0)
                                .color(Color32::from_rgb(150, 170, 195)),
                        );
                    }
                    ui.checkbox(&mut self.register_mode, "Register a new account");
                    if self.register_mode {
                        ui.horizontal(|ui| {
                            ui.label("Email");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.register_email)
                                    .desired_width(290.0)
                                    .hint_text("optional / required by some servers"),
                            );
                        });
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let label = if self.register_mode {
                            "Register"
                        } else {
                            "Login"
                        };
                        if ui
                            .add(egui::Button::new(RichText::new(label).strong()))
                            .clicked()
                        {
                            do_submit = true;
                        }
                        if self.state.connection != ConnectionState::Disconnected {
                            if ui.button("Disconnect").clicked() {
                                self.client.disconnect(Some("Cancelled".into()));
                            }
                        }
                    });
                    if let Some(err) = self.state.login_error.clone() {
                        ui.add_space(4.0);
                        ui.colored_label(
                            Color32::from_rgb(245, 100, 100),
                            format!("Error: {err}"),
                        );
                    }
                    if let Some(status) = self.state.register_status.clone() {
                        ui.add_space(4.0);
                        ui.label(status);
                    }
                    if self.state.connection == ConnectionState::Connecting {
                        ui.label(
                            RichText::new("Connecting...")
                                .italics()
                                .color(Color32::from_rgb(220, 170, 60)),
                        );
                    } else if self.state.connection == ConnectionState::Connected
                        && !self.state.logged_in
                    {
                        ui.label(
                            RichText::new("Connected, waiting for login response...")
                                .italics()
                                .color(Color32::from_rgb(220, 170, 60)),
                        );
                    }
                });
            ui.add_space(12.0);
            ui.label(
                RichText::new("Tip: maps, games and engines can be set up before logging in.")
                    .size(11.0)
                    .color(Color32::from_rgb(120, 132, 155)),
            );
            if save_toggled {
                self.on_save_credentials_toggled();
            }
            if do_submit {
                self.submit_login();
            }
        });
    }

    pub(crate) fn submit_login(&mut self) {
        let host = self.login_host.trim().to_string();
        let port: u16 = match self.login_port.trim().parse() {
            Ok(p) => p,
            Err(_) => {
                self.state.login_error = Some("Invalid server port".into());
                return;
            }
        };
        let username = self.login_user.trim().to_string();
        if host.is_empty() {
            self.state.login_error = Some("Server host is empty".into());
            return;
        }
        if username.is_empty() {
            self.state.login_error = Some("Username is empty".into());
            return;
        }
        if self.login_pass.is_empty() {
            self.state.login_error = Some("Password is empty".into());
            return;
        }
        let password = self.login_pass.clone();
        let email = self.register_email.clone();
        let old = std::mem::take(&mut self.state);
        let mut new_state = LobbyState::new();
        new_state.username = username.clone();
        new_state.server_addr = format!("{host}:{port}");
        new_state.connection = ConnectionState::Connecting;
        new_state.auto_accept_join_requests = old.auto_accept_join_requests;
        new_state.join_battle_as_player = old.join_battle_as_player;
        new_state.preferred_color = old.preferred_color;
        new_state.default_channels = old.default_channels;
        new_state.console = old.console;
        if self.register_mode {
            new_state.username = username.clone();
        }
        self.state = new_state;
        self.chat.tabs = vec![ChatTab::Server];
        self.chat.active = Some(ChatTab::Server);
        self.chat.unread.clear();
        self.chat.input.clear();
        self.chat.last_pm_event = 0;
        self.pending_switch_to_battle = false;

        let cmd = if self.register_mode {
            self.state
                .register_command(self.protocol.as_ref(), &username, &password, &email)
        } else {
            self.state.login_command(self.protocol.as_ref(), &password)
        };
        self.client.disconnect(Some("Reconnecting".into()));
        match self.client.connect(host, port, vec![cmd]) {
            Ok(()) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.last_ping_at = std::time::Instant::now();
                }
                #[cfg(target_arch = "wasm32")]
                {
                    self.last_ping_at = web_time::Instant::now();
                }
            }
            Err(e) => {
                self.state.connection = ConnectionState::Disconnected;
                self.state.login_error = Some(e.clone());
                self.show_toast(e);
            }
        }
        if let Err(e) = self.save_settings() {
            self.credential_message = Some(format!("Could not save settings/keyring: {e}"));
            self.show_toast(format!("Settings/keyring: {e}"));
        } else if self.save_credentials {
            self.credential_message = Some("Credentials saved in system keyring".into());
        }
    }

    pub fn chat_view(&mut self, ui: &mut egui::Ui) {
        // Tab strip
        ui.horizontal_wrapped(|ui| {
            let tabs = self.chat.tabs.clone();
            let mut to_close: Option<ChatTab> = None;
            for tab in tabs {
                let label = match &tab {
                    ChatTab::Server => "Server".to_string(),
                    ChatTab::Channel(c) => display_channel(c),
                    ChatTab::Private(u) => format!("@{u}"),
                };
                let unread = self.chat.unread.get(&tab).copied().unwrap_or(0);
                let text = if unread > 0 {
                    format!("{label} ({unread})")
                } else {
                    label
                };
                let selected = self.chat.active.as_ref() == Some(&tab);
                if ui
                    .add(egui::Button::selectable(selected, text))
                    .clicked()
                {
                    self.chat.active = Some(tab.clone());
                    self.chat.unread.remove(&tab);
                }
                if matches!(tab, ChatTab::Private(_)) {
                    if ui.small_button("x").clicked() {
                        to_close = Some(tab.clone());
                    }
                }
            }
            if let Some(tab) = to_close {
                self.chat.tabs.retain(|t| t != &tab);
                if self.chat.active.as_ref() == Some(&tab) {
                    self.chat.active = self.chat.tabs.last().cloned();
                }
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.chat.join_channel)
                    .desired_width(110.0)
                    .hint_text("#channel"),
            );
            if ui.button("Join").clicked() {
                let ch = self.chat.join_channel.trim().to_string();
                if !ch.is_empty() {
                    let channel = if ch.starts_with('#') {
                        ch
                    } else {
                        format!("#{ch}")
                    };
                    self.chat.join_channel.clear();
                    self.send_cmd(ClientCommand::Join {
                        channel,
                        key: None,
                    });
                }
            }
        });
        ui.separator();

        let active = self
            .chat
            .active
            .clone()
            .unwrap_or(ChatTab::Server);
        match active {
            ChatTab::Server => self.chat_server_tab(ui),
            ChatTab::Channel(channel) => self.chat_conversation(ui, ChatTarget::Channel(channel)),
            ChatTab::Private(user) => self.chat_conversation(ui, ChatTarget::Private(user)),
        }
    }

    fn chat_server_tab(&mut self, ui: &mut egui::Ui) {
        let messages: Vec<ChatLine> = self.state.server_messages.iter().cloned().collect();
        let my = self.state.username.clone();
        let use_irc = self.chat.show_irc_colors;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Server messages & MOTD").strong());
            if ui.button("Clear").clicked() {
                self.state.server_messages.clear();
            }
        });
        ui.separator();
        let avail_h = ui.available_height();
        let log_h = (avail_h - 120.0).max(80.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .max_height(log_h)
            .id_salt("server_scroll")
            .show(ui, |ui| {
                if messages.is_empty() {
                    ui.label(
                        RichText::new("No server messages yet.")
                            .italics()
                            .color(Color32::from_rgb(130, 140, 160)),
                    );
                }
                for line in &messages {
                    draw_chat_line(ui, line, &my, use_irc, None);
                }
            });
        ui.separator();
        let listed: Vec<(String, bool, Option<u32>, String)> = self
            .state
            .channels
            .values()
            .filter(|c| c.listed || !c.joined)
            .map(|c| (c.name.clone(), c.joined, c.user_count, c.topic.clone()))
            .collect();
        ui.label(RichText::new(format!("Channel directory ({})", listed.len())).strong());
        let mut join: Option<String> = None;
        egui::ScrollArea::vertical()
            .max_height(90.0)
            .id_salt("channel_directory_scroll")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (name, joined, count, topic) in listed {
                        if joined {
                            continue;
                        }
                        let label = match count {
                            Some(n) => format!("{} ({n})", lobby_core::display_channel(&name)),
                            None => lobby_core::display_channel(&name),
                        };
                        if ui.small_button(label).on_hover_text(topic).clicked() {
                            join = Some(name);
                        }
                    }
                });
            });
        if let Some(channel) = join {
            self.send_cmd(ClientCommand::Join { channel, key: None });
        }
    }

    fn chat_conversation(&mut self, ui: &mut egui::Ui, target: ChatTarget) {
        let is_channel = matches!(target, ChatTarget::Channel(_));
        let channel_name = match &target {
            ChatTarget::Channel(c) => Some(c.clone()),
            _ => None,
        };
        let my_username = self.state.username.clone();
        let use_irc = self.chat.show_irc_colors;
        let messages: Vec<ChatLine> = match &target {
            ChatTarget::Channel(c) => self
                .state
                .channels
                .get(c)
                .map(|ch| ch.messages.iter().cloned().collect())
                .unwrap_or_default(),
            ChatTarget::Private(u) => self
                .state
                .private_chats
                .get(u)
                .map(|log| log.iter().cloned().collect())
                .unwrap_or_default(),
            ChatTarget::Battle => Vec::new(),
        };

        if let Some(c) = &channel_name {
            let (topic, topic_user) = self
                .state
                .channels
                .get(c)
                .map(|ch| (ch.topic.clone(), ch.topic_user.clone()))
                .unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Topic:").monospace().strong());
                if !topic_user.is_empty() {
                    ui.label(
                        RichText::new(format!("set by {topic_user}"))
                            .monospace()
                            .italics()
                            .color(Color32::from_rgb(130, 140, 160)),
                    );
                }
            });
            if topic.is_empty() {
                ui.label(
                    RichText::new("(no topic)")
                        .italics()
                        .color(Color32::from_rgb(130, 140, 160)),
                );
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(&topic)
                            .monospace()
                            .color(Color32::from_rgb(200, 210, 225)),
                    )
                    .wrap(),
                );
            }
            ui.separator();
        } else if let ChatTarget::Private(user) = &target {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Private chat with {user}")).strong());
            });
            ui.separator();
        }

        let avail_h = ui.available_height();
        let avail_w = ui.available_width();
        let show_users = is_channel;
        let main_w = if show_users {
            (avail_w - 225.0).max(220.0)
        } else {
            avail_w
        };
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(main_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let scroll_id = match &target {
                        ChatTarget::Channel(c) => format!("chat_scroll_{c}"),
                        ChatTarget::Private(u) => format!("pm_scroll_{u}"),
                        ChatTarget::Battle => "battle_scroll".into(),
                    };
                    let input_h = 92.0;
                    let scroll_h = (ui.available_height() - input_h).max(80.0);
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .max_height(scroll_h)
                        .id_salt(scroll_id)
                        .show(ui, |ui| {
                            if messages.is_empty() {
                                ui.label(
                                    RichText::new("< no messages >")
                                        .italics()
                                        .color(Color32::from_rgb(120, 132, 152)),
                                );
                            }
                            for line in &messages {
                                let team_color = match &target {
                                    ChatTarget::Channel(c) => {
                                        let uname = line.username.as_deref().unwrap_or("");
                                        self.state.current_battle.as_ref().and_then(|cb| {
                                            if cb.channel_name.as_deref() == Some(c.as_str()) {
                                                cb.members.get(uname).map(|m| m.team_color)
                                            } else {
                                                None
                                            }
                                        })
                                    }
                                    _ => None,
                                };
                                draw_chat_line(ui, line, &my_username, use_irc, team_color);
                            }
                        });
                    self.chat_input_row(ui, &target);
                },
            );
            if show_users {
                ui.separator();
                ui.allocate_ui_with_layout(
                    egui::vec2(215.0, avail_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(c) = &channel_name {
                            self.chat_user_list(ui, c);
                        }
                    },
                );
            }
        });
    }

    fn chat_input_row(&mut self, ui: &mut egui::Ui, target: &ChatTarget) {
        ui.add_space(2.0);
        crate::util::emoticon_picker_row(ui, &mut self.chat.input);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("IRC:")
                    .size(10.0)
                    .color(Color32::from_rgb(130, 140, 160)),
            );
            if ui.small_button("B").on_hover_text("Bold \\x02").clicked() {
                self.chat.input.push('\u{02}');
            }
            if ui.small_button("I").on_hover_text("Italic \\x1d").clicked() {
                self.chat.input.push('\u{1d}');
            }
            if ui.small_button("U").on_hover_text("Underline \\x1f").clicked() {
                self.chat.input.push('\u{1f}');
            }
            if ui.small_button("Reset").on_hover_text("Reset \\x0f").clicked() {
                self.chat.input.push('\u{0f}');
            }
            if ui.small_button("Red").clicked() {
                self.chat.input.push_str("\u{03}04");
            }
            if ui.small_button("Green").clicked() {
                self.chat.input.push_str("\u{03}03");
            }
            if ui.small_button("Blue").clicked() {
                self.chat.input.push_str("\u{03}02");
            }
            if ui.small_button("Yellow").clicked() {
                self.chat.input.push_str("\u{03}08");
            }
        });
        ui.horizontal(|ui| {
            let send_w = 64.0;
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.chat.input)
                    .font(egui::TextStyle::Monospace)
                    .desired_width((ui.available_width() - send_w - 8.0).max(80.0))
                    .hint_text("Message... (/help for commands)"),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let send = enter || ui.button("Send").clicked();
            if self.chat.focus_input {
                resp.request_focus();
                self.chat.focus_input = false;
            }
            if send {
                resp.request_focus();
                self.chat.focus_input = true;
                let text = std::mem::take(&mut self.chat.input);
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() {
                    self.chat.input_history.push(trimmed.clone());
                    if self.chat.input_history.len() > 100 {
                        self.chat.input_history.remove(0);
                    }
                    let outgoing = crate::util::ascii_emoticons_to_utf(&trimmed);
                    let cmds = self.state.commands_for_input(
                        self.protocol.as_ref(),
                        target,
                        &outgoing,
                    );
                    self.send_cmds(cmds);
                }
            }
        });
    }

    fn chat_user_list(&mut self, ui: &mut egui::Ui, channel: &str) {
        let (users, topic, topic_user) = self
            .state
            .channels
            .get(channel)
            .map(|ch| {
                (
                    ch.users.iter().cloned().collect::<Vec<_>>(),
                    ch.topic.clone(),
                    ch.topic_user.clone(),
                )
            })
            .unwrap_or_default();
        let _ = (topic, topic_user);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Users ({})", users.len())).strong());
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.chat.user_filter)
                .desired_width(ui.available_width())
                .hint_text("Filter users"),
        );
        ui.separator();
        let filter = self.chat.user_filter.to_lowercase();
        let mut visible: Vec<String> = users
            .into_iter()
            .filter(|u| filter.is_empty() || u.to_lowercase().contains(&filter))
            .collect();
        visible.sort_by_key(|u| u.to_lowercase());
        let visible: Vec<(String, String, bool, bool)> = visible
            .into_iter()
            .map(|u| {
                let state_user = self.state.users.get(&u);
                let country = state_user
                    .map(|s| s.country.clone())
                    .unwrap_or_default();
                let in_game = state_user.is_some_and(|s| s.status.ingame);
                let is_bot = state_user.is_some_and(|s| s.status.bot);
                (u, country, in_game, is_bot)
            })
            .collect();
        let my = self.state.username.clone();
        let friends = self.state.friends.clone();
        let ignores = self.state.ignores.clone();
        let mut pending_cmds: Vec<ClientCommand> = Vec::new();
        let mut open_pm: Option<String> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(format!("chan_users_{channel}"))
            .show(ui, |ui| {
                egui::Grid::new(format!("chan_users_grid_{channel}"))
                    .num_columns(2)
                    .striped(true)
                    .spacing([6.0, 3.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Country").strong().size(10.5));
                        ui.label(RichText::new("User").strong().size(10.5));
                        ui.end_row();
                        for (user, country, in_game, is_bot) in visible {
                            let flag = self.flag_texture(ui.ctx(), &country);
                            ui.add(
                                egui::Image::new(&flag)
                                    .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                            )
                            .on_hover_text(Self::country_tooltip(&country));
                            let mut prefix = String::new();
                            if friends.contains(&user) {
                                prefix.push('*');
                            }
                            if ignores.contains_key(&user) {
                                prefix.push('!');
                            }
                            if !prefix.is_empty() {
                                prefix.push(' ');
                            }
                            let is_me = user == my;
                            let color = user_name_color(&user, is_me, None);
                            let label = format!("{prefix}{user}");
                            let u = user.clone();
                            ui.horizontal(|ui| {
                                let resp = ui.add(
                                    egui::Button::new(RichText::new(label).color(color))
                                        .frame(false),
                                );
                                if resp.clicked() {
                                    open_pm = Some(user.clone());
                                }
                                if is_bot {
                                    ui.label(
                                        RichText::new("bot")
                                            .size(10.0)
                                            .color(Color32::from_rgb(190, 150, 255)),
                                    );
                                }
                                if in_game {
                                    ui.label(
                                        RichText::new("in game")
                                            .size(10.0)
                                            .color(Color32::from_rgb(120, 210, 140)),
                                    );
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("Private chat").clicked() {
                                        open_pm = Some(u.clone());
                                    }
                                    if ui.button("User info").clicked() {
                                        pending_cmds.push(ClientCommand::GetUserInfo {
                                            username: Some(u.clone()),
                                        });
                                    }
                                    if !u.is_empty() && u != my {
                                        if ignores.contains_key(&u) {
                                            if ui.button("Unignore").clicked() {
                                                pending_cmds.push(ClientCommand::Unignore {
                                                    username: u.clone(),
                                                });
                                            }
                                        } else if ui.button("Ignore").clicked() {
                                            pending_cmds.push(ClientCommand::Ignore {
                                                username: u.clone(),
                                                reason: None,
                                            });
                                        }
                                        if friends.contains(&u) {
                                            if ui.button("Unfriend").clicked() {
                                                pending_cmds.push(ClientCommand::Unfriend {
                                                    username: u.clone(),
                                                });
                                            }
                                        } else if ui.button("Add friend").clicked() {
                                            pending_cmds.push(ClientCommand::FriendRequest {
                                                username: u.clone(),
                                                msg: None,
                                            });
                                        }
                                    }
                                });
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some(user) = open_pm {
            self.open_private_tab(&user);
        }
        self.send_cmds(pending_cmds);
    }

    pub fn open_private_tab(&mut self, user: &str) {
        let tab = ChatTab::Private(user.to_string());
        if !self.chat.tabs.contains(&tab) {
            self.chat.tabs.push(tab.clone());
        }
        self.chat.active = Some(tab.clone());
        self.chat.unread.remove(&tab);
        if self.main_tab != MainTab::Chat {
            self.main_tab = MainTab::Chat;
        }
    }
}
