// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Color32, RichText};
use lobby_core::ClientCommand;

use crate::app::{HostBattleForm, LobbyApp};

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

impl LobbyApp {
    pub fn open_host_form(&mut self) {
        let map = self.usync.maps.first().cloned();
        let game = self
            .usync
            .games
            .iter()
            .find(|g| {
                let n = g.name.to_lowercase();
                n.contains("beyond all reason") || n.contains("balanced annihilation")
            })
            .or_else(|| self.usync.games.first())
            .cloned();
        let engine_version = if !self.usync.version.is_empty() {
            self.usync.version.clone()
        } else {
            self.usync
                .engines
                .first()
                .map(|e| e.version.clone())
                .unwrap_or_default()
        };
        let map_lookup = map.as_ref().map(|m| m.name.clone());
        let game_lookup = game.as_ref().map(|g| g.name.clone());
        self.host_form = HostBattleForm {
            open: true,
            title: "RustLobby battle".into(),
            map_name: map.as_ref().map(|m| m.name.clone()).unwrap_or_default(),
            map_hash: map
                .as_ref()
                .map(|m| (m.checksum as i32).to_string())
                .unwrap_or_default(),
            map_filter: String::new(),
            mod_name: game.as_ref().map(|g| g.name.clone()).unwrap_or_default(),
            mod_hash: game
                .as_ref()
                .map(|g| (g.checksum as i32).to_string())
                .unwrap_or_default(),
            mod_filter: String::new(),
            engine_name: "spring".into(),
            engine_version,
            port: "8452".into(),
            max_players: "8".into(),
            password: String::new(),
            nat_type: "0".into(),
            rank: "0".into(),
        };
        self.pending_host_map = map_lookup.clone();
        self.pending_host_game = game_lookup.clone();
        if let Some(name) = map_lookup {
            self.unitsync.map_info(name);
        }
        if let Some(name) = game_lookup {
            self.unitsync.game_info(name);
        }
    }

    pub fn battles_view(&mut self, ui: &mut egui::Ui) {
        let mut battles: Vec<lobby_core::BattleState> =
            self.state.battles.values().cloned().collect();
        battles.sort_by_key(|b| b.id);
        let in_battle = self.state.current_battle.is_some();

        ui.horizontal(|ui| {
            ui.heading("Battles");
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.battle_list.filter)
                    .desired_width(180.0)
                    .hint_text("Filter battles"),
            );
            if ui.button("Clear").clicked() {
                self.battle_list.filter.clear();
            }
            ui.separator();
            ui.label("Password:");
            ui.add(
                egui::TextEdit::singleline(&mut self.battle_list.join_password)
                    .desired_width(110.0)
                    .password(true)
                    .hint_text("if needed"),
            );
            ui.separator();
            if ui
                .add_enabled(!in_battle, egui::Button::new("Host Battle"))
                .clicked()
            {
                self.open_host_form();
            }
            if in_battle {
                if let Some(cb) = &self.state.current_battle {
                    let id = cb.battle_id;
                    if ui.button(format!("Leave battle #{id}")).clicked() {
                        self.send_cmd(ClientCommand::LeaveBattle);
                    }
                }
            }
        });
        ui.separator();

        if !self.usync.loaded && self.usync.maps.is_empty() {
            ui.label(
                RichText::new(
                    "Tip: load UnitSync in the UnitSync tab to pick maps/games and checksums for hosting.",
                )
                .italics()
                .color(Color32::from_rgb(150, 165, 190)),
            );
        }

        let filter = self.battle_list.filter.to_lowercase();
        let my_name = self.state.username.clone();
        let mut join_action: Option<i32> = None;
        let mut select_action: Option<i32> = None;

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt("battles_scroll")
            .show(ui, |ui| {
                egui::Grid::new("battles_grid")
                    .num_columns(7)
                    .striped(true)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("ID").strong());
                        ui.label(RichText::new("Title / Host").strong());
                        ui.label(RichText::new("Game").strong());
                        ui.label(RichText::new("Map").strong());
                        ui.label(RichText::new("Players").strong());
                        ui.label(RichText::new("Engine").strong());
                        ui.label(RichText::new("").strong());
                        ui.end_row();

                        for b in &battles {
                            let hay = format!(
                                "{} {} {} {} {}",
                                b.id, b.title, b.host, b.map, b.mod_name
                            )
                            .to_lowercase();
                            if !filter.is_empty() && !hay.contains(&filter) {
                                continue;
                            }
                            ui.label(format!("#{}", b.id));
                            ui.vertical(|ui| {
                                ui.label(RichText::new(truncate(&b.title, 34)).strong());
                                ui.label(
                                    RichText::new(format!(
                                        "host: {} {}{}",
                                        b.host,
                                        if b.passworded { "🔒" } else { "" },
                                        if b.locked { " [locked]" } else { "" }
                                    ))
                                    .size(11.0)
                                    .color(Color32::from_rgb(150, 165, 190)),
                                );
                            });
                            ui.label(truncate(&b.mod_name, 28));
                            ui.label(truncate(&b.map, 28));
                            ui.label(format!(
                                "{}/{} (spec {})",
                                b.users.len(),
                                b.max_players,
                                b.spectators
                            ));
                            ui.label(format!("{} {}", b.engine, b.version));
                            let is_mine = self
                                .state
                                .current_battle
                                .as_ref()
                                .is_some_and(|cb| cb.battle_id == b.id);
                            ui.horizontal(|ui| {
                                if is_mine {
                                    ui.label(
                                        RichText::new("Joined").color(Color32::from_rgb(
                                            90, 190, 120,
                                        )),
                                    );
                                } else if ui
                                    .add_enabled(!in_battle, egui::Button::new("Join"))
                                    .clicked()
                                {
                                    select_action = Some(b.id);
                                    join_action = Some(b.id);
                                }
                                if ui.small_button("Info").clicked() {
                                    select_action = Some(b.id);
                                }
                            });
                            ui.end_row();
                        }
                    });
            });

        if let Some(id) = select_action {
            self.battle_list.selected_battle = Some(id);
        }
        if let Some(id) = join_action {
            self.try_join_battle(id);
        }
        let _ = my_name;

        if let Some(id) = self.battle_list.selected_battle {
            if let Some(b) = self.state.battles.get(&id).cloned() {
                ui.separator();
                egui::Frame::NONE
                    .fill(Color32::from_rgb(22, 27, 37))
                    .inner_margin(8.0)
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.heading(format!("#{} {}", b.id, b.title));
                            if b.passworded {
                                ui.label("password protected");
                            }
                            if b.locked {
                                ui.label("locked");
                            }
                        });
                        ui.label(format!(
                            "Host: {} — {} {} — Game: {} — Map: {} ({})",
                            b.host, b.engine, b.version, b.mod_name, b.map, b.map_hash
                        ));
                        ui.label(format!(
                            "IP: {}:{} — NAT type {} — Rank {} — Players {}/{} — Spectators {} — Mod hash {}",
                            b.ip, b.port, b.nat_type, b.rank, b.users.len(), b.max_players, b.spectators, b.map_hash
                        ));
                        if !b.users.is_empty() {
                            ui.label(format!(
                                "Users: {}",
                                b.users.iter().cloned().collect::<Vec<_>>().join(", ")
                            ));
                        }
                        ui.horizontal(|ui| {
                            if !in_battle && ui.button("Join this battle").clicked() {
                                self.try_join_battle(b.id);
                            }
                        });
                    });
            }
        }
    }

    pub fn try_join_battle(&mut self, id: i32) {
        let Some(b) = self.state.battles.get(&id).cloned() else {
            self.show_toast("Battle no longer exists");
            return;
        };
        if self.state.current_battle.is_some() {
            self.show_toast("Leave your current battle first");
            return;
        }
        let password = if b.passworded {
            let p = self.battle_list.join_password.clone();
            if p.is_empty() {
                self.show_toast("This battle requires a password");
                self.battle_list.selected_battle = Some(id);
                return;
            }
            Some(p)
        } else {
            None
        };
        let cmd = self.state.prepare_join_battle(id, password);
        self.send_cmd(cmd);
        self.pending_switch_to_battle = true;
        self.battle_list.selected_battle = Some(id);
    }

    pub fn host_battle_window(&mut self, ctx: &egui::Context) {
        let mut form = std::mem::replace(&mut self.host_form, HostBattleForm::default());
        let mut open = form.open;
        let mut cancel_clicked = false;
        let mut submit: Option<ClientCommand> = None;
        let mut validation_error: Option<String> = None;
        let mut load_path: Option<String> = None;
        let mut lookup_map: Option<String> = None;
        let mut lookup_game: Option<String> = None;
        let maps = &self.usync.maps;
        let games = &self.usync.games;
        let engines = &self.usync.engines;
        let active_unitsync_path = self.usync.path.clone();
        let unitsync_version = self.usync.version.clone();

        egui::Window::new("Host Battle")
            .collapsible(false)
            .resizable(true)
            .default_width(640.0)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("host_form_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Title");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.title)
                                .desired_width(440.0),
                        );
                        ui.end_row();

                        ui.label("Map");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.map_name)
                                .desired_width(280.0),
                        );
                        ui.label("");
                        ui.end_row();

                        ui.label("Map hash");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.map_hash)
                                .desired_width(140.0),
                        );
                        ui.label("(from unitsync, signed int)");
                        ui.end_row();

                        ui.label("Game / mod");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.mod_name)
                                .desired_width(280.0),
                        );
                        ui.label("");
                        ui.end_row();

                        ui.label("Mod hash");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.mod_hash)
                                .desired_width(140.0),
                        );
                        ui.label("(from unitsync, signed int, not 0)");
                        ui.end_row();

                        ui.label("Engine");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.engine_name)
                                .desired_width(100.0),
                        );
                        ui.end_row();

                        ui.label("Engine version");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.engine_version)
                                .desired_width(220.0),
                        );
                        ui.label(format!(
                            "Loaded UnitSync: {}",
                            if unitsync_version.is_empty() {
                                "(none)"
                            } else {
                                &unitsync_version
                            }
                        ));
                        ui.end_row();

                        ui.label("Port");
                        ui.add(egui::TextEdit::singleline(&mut form.port).desired_width(70.0));
                        ui.end_row();

                        ui.label("Max players");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.max_players)
                                .desired_width(70.0),
                        );
                        ui.end_row();

                        ui.label("Password");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.password)
                                .desired_width(180.0)
                                .hint_text("empty = no password"),
                        );
                        ui.end_row();

                        ui.label("NAT type");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.nat_type)
                                .desired_width(50.0),
                        );
                        ui.label("0 none, 1 hole punching, 2 fixed ports");
                        ui.end_row();

                        ui.label("Rank needed");
                        ui.add(egui::TextEdit::singleline(&mut form.rank).desired_width(50.0));
                        ui.end_row();
                    });

                ui.separator();
                ui.label(RichText::new("Pick map from UnitSync").strong());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut form.map_filter)
                            .desired_width(220.0)
                            .hint_text("filter maps"),
                    );
                    ui.label(format!("{} maps available", maps.len()));
                });
                let mf = form.map_filter.to_lowercase();
                let mut shown = 0usize;
                egui::ScrollArea::vertical()
                    .max_height(90.0)
                    .id_salt("host_map_picker")
                    .show(ui, |ui| {
                        for m in maps.iter() {
                            if !mf.is_empty() && !m.name.to_lowercase().contains(&mf) {
                                continue;
                            }
                            if shown >= 12 {
                                break;
                            }
                            shown += 1;
                            ui.horizontal(|ui| {
                                if ui.small_button("Use").clicked() {
                                    form.map_name = m.name.clone();
                                    if m.checksum != 0 {
                                        form.map_hash = (m.checksum as i32).to_string();
                                    } else {
                                        form.map_hash.clear();
                                        lookup_map = Some(m.name.clone());
                                    }
                                }
                                ui.label(format!(
                                    "{}  ({}, hash {})",
                                    m.name, m.archive, m.checksum as i32
                                ));
                            });
                        }
                    });

                ui.separator();
                ui.label(RichText::new("Pick game/mod from UnitSync").strong());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut form.mod_filter)
                            .desired_width(220.0)
                            .hint_text("filter games"),
                    );
                    ui.label(format!("{} games available", games.len()));
                });
                let gf = form.mod_filter.to_lowercase();
                let mut gshown = 0usize;
                egui::ScrollArea::vertical()
                    .max_height(90.0)
                    .id_salt("host_game_picker")
                    .show(ui, |ui| {
                        for g in games.iter() {
                            if !gf.is_empty()
                                && !g.name.to_lowercase().contains(&gf)
                                && !g.short_name.to_lowercase().contains(&gf)
                            {
                                continue;
                            }
                            if gshown >= 12 {
                                break;
                            }
                            gshown += 1;
                            ui.horizontal(|ui| {
                                if ui.small_button("Use").clicked() {
                                    form.mod_name = g.name.clone();
                                    if g.checksum != 0 {
                                        form.mod_hash = (g.checksum as i32).to_string();
                                    } else {
                                        form.mod_hash.clear();
                                        lookup_game = Some(g.name.clone());
                                    }
                                }
                                ui.label(format!(
                                    "{}{}  [{}] (hash {})",
                                    g.name,
                                    if g.version.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" v{}", g.version)
                                    },
                                    g.short_name,
                                    g.checksum as i32
                                ));
                            });
                        }
                    });

                ui.separator();
                ui.label(RichText::new("Installed engines").strong());
                if engines.is_empty() {
                    ui.label(
                        RichText::new(if self.usync.scanning_engines {
                            "Scanning engines..."
                        } else {
                            "No engines discovered under <spring-root>/engine"
                        })
                        .italics(),
                    );
                } else {
                    egui::ScrollArea::horizontal()
                        .id_salt("host_engine_list")
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for e in engines.iter().take(12) {
                                    ui.horizontal(|ui| {
                                        if ui.small_button("Use").clicked() {
                                            form.engine_version = e.version.clone();
                                            form.engine_name = "spring".into();
                                        }
                                        if let Some(p) = &e.unitsync_path {
                                            if ui
                                                .small_button("Use + Load UnitSync")
                                                .on_hover_text(p)
                                                .clicked()
                                            {
                                                form.engine_version = e.version.clone();
                                                form.engine_name = "spring".into();
                                                if p != &active_unitsync_path {
                                                    load_path = Some(p.clone());
                                                }
                                            }
                                        }
                                        ui.label(e.label());
                                    });
                                }
                            });
                        });
                }

                if let Some(err) = &validation_error {
                    ui.separator();
                    ui.colored_label(Color32::from_rgb(245, 100, 100), err);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Host Battle").strong()))
                        .clicked()
                    {
                        match build_open_battle_command(&form) {
                            Ok(cmd) => submit = Some(cmd),
                            Err(e) => validation_error = Some(e),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_clicked = true;
                    }
                });
            });

        if cancel_clicked {
            open = false;
        }
        if let Some(name) = lookup_map {
            if form.open && !cancel_clicked {
                self.pending_host_map = Some(name.clone());
                self.unitsync.map_info(name);
            }
        }
        if let Some(name) = lookup_game {
            if form.open && !cancel_clicked {
                self.pending_host_game = Some(name.clone());
                self.unitsync.game_info(name);
            }
        }
        if let Some(cmd) = submit {
            form.open = false;
            self.host_form = form;
            self.send_cmd(cmd);
            self.pending_switch_to_battle = true;
            if let Some(path) = load_path {
                self.load_unitsync(path);
            }
        } else {
            form.open = open;
            self.host_form = form;
            if let Some(path) = load_path {
                self.load_unitsync(path);
            }
        }
    }
}

fn build_open_battle_command(form: &HostBattleForm) -> Result<ClientCommand, String> {
    let title = form.title.trim();
    let map_name = form.map_name.trim();
    let mod_name = form.mod_name.trim();
    let engine = form.engine_name.trim();
    let version = form.engine_version.trim();
    if title.is_empty() {
        return Err("Title is required".into());
    }
    if map_name.is_empty() {
        return Err("Map name is required".into());
    }
    if mod_name.is_empty() {
        return Err("Game/mod name is required".into());
    }
    if engine.is_empty() {
        return Err("Engine name is required (usually 'spring')".into());
    }
    if version.is_empty() {
        return Err("Engine version is required".into());
    }
    let map_hash: i32 = form
        .map_hash
        .trim()
        .parse()
        .map_err(|_| "Map hash must be a signed 32-bit integer".to_string())?;
    let mod_hash: i32 = form
        .mod_hash
        .trim()
        .parse()
        .map_err(|_| "Mod hash must be a signed 32-bit integer".to_string())?;
    if mod_hash == 0 {
        return Err("Mod hash is 0; pick a game from UnitSync or enter its checksum".into());
    }
    if map_hash == 0 {
        return Err("Map hash is 0; pick a map from UnitSync or enter its checksum".into());
    }
    let port: u16 = form
        .port
        .trim()
        .parse()
        .map_err(|_| "Port must be 1..65535".to_string())?;
    if port == 0 {
        return Err("Port must be 1..65535".into());
    }
    let max_players: u32 = form
        .max_players
        .trim()
        .parse()
        .map_err(|_| "Max players must be a number".to_string())?;
    let nat_type: i32 = form.nat_type.trim().parse().unwrap_or(0);
    let rank: u8 = form.rank.trim().parse().unwrap_or(0);
    let password = if form.password.is_empty() {
        "*".into()
    } else {
        form.password.clone()
    };
    Ok(ClientCommand::OpenBattle {
        battle_type: 0,
        nat_type,
        password,
        port,
        max_players,
        mod_hash,
        rank,
        map_hash,
        engine: engine.to_string(),
        version: version.to_string(),
        map_name: map_name.to_string(),
        title: title.to_string(),
        mod_name: mod_name.to_string(),
    })
}
