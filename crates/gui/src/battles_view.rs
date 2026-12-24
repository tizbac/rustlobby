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
                    "Tip: load maps and games in Maps & Games to pick them for hosting.",
                )
                .italics()
                .color(Color32::from_rgb(150, 165, 190)),
            );
        }

        let filter = self.battle_list.filter.to_lowercase();
        let mut join_action: Option<i32> = None;
        let mut select_action: Option<i32> = None;
        let mut download_map_action: Option<String> = None;
        let mut download_game_action: Option<String> = None;

        // Request map previews for visible battles and the selected detail.
        for b in &battles {
            self.request_map_preview(&b.map);
        }
        if let Some(id) = self.battle_list.selected_battle {
            if let Some(map) = self.state.battles.get(&id).map(|b| b.map.clone()) {
                self.request_map_preview(&map);
            }
        }
        if battles.is_empty() {
            ui.label(
                RichText::new("No battles open right now.")
                    .italics()
                    .color(Color32::from_rgb(140, 150, 170)),
            );
        } else {
            const ROW_H: f32 = 46.0;
            const C_PREVIEW: f32 = 52.0;
            const C_ID: f32 = 38.0;
            const C_TITLE: f32 = 230.0;
            const C_GAME: f32 = 160.0;
            const C_MAP: f32 = 145.0;
            const C_PLAYERS: f32 = 80.0;
            const C_ENGINE: f32 = 110.0;
            const C_ACTION: f32 = 96.0;

            fn table_cell(
                ui: &mut egui::Ui,
                width: f32,
                height: f32,
                layout: egui::Layout,
                add: impl FnOnce(&mut egui::Ui),
            ) {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                let mut child = ui.new_child(
                    egui::UiBuilder::new().max_rect(rect).layout(layout),
                );
                add(&mut child);
            }

            let header_layout = egui::Layout::left_to_right(egui::Align::Center);
            let cell_layout = egui::Layout::left_to_right(egui::Align::Center);
            let top_layout = egui::Layout::top_down(egui::Align::Min);

            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .id_salt("battles_scroll")
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(4, 2))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.horizontal(|ui| {
                                for (width, label) in [
                                    (C_PREVIEW, "Map"),
                                    (C_ID, "ID"),
                                    (C_TITLE, "Title / Host"),
                                    (C_GAME, "Game"),
                                    (C_MAP, "Map"),
                                    (C_PLAYERS, "Players"),
                                    (C_ENGINE, "Engine"),
                                    (C_ACTION, "Action"),
                                ] {
                                    table_cell(ui, width, 24.0, header_layout, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(label).strong().size(12.0),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            });
                        });
                    ui.separator();
                    let mut row_index = 0usize;
                    for b in &battles {
                        let hay = format!(
                            "{} {} {} {} {}",
                            b.id, b.title, b.host, b.map, b.mod_name
                        )
                        .to_lowercase();
                        if !filter.is_empty() && !hay.contains(&filter) {
                            continue;
                        }
                        let preview_tex = self.map_preview(&b.map).cloned();
                        let preview_failed = self.map_preview_failed_for(&b.map);
                        let map_missing = self.usync.loaded && !self.map_is_installed(&b.map);
                        let game_missing = self.usync.loaded && !self.game_is_installed(&b.mod_name);
                        let map_download_frac = self.map_download_progress(&b.map);
                        let game_downloading = self
                            .resource_downloads_running
                            .contains(&format!("game:{}", crate::app::map_key(&b.mod_name)));
                        let selected = self.battle_list.selected_battle == Some(b.id);
                        let is_mine = self
                            .state
                            .current_battle
                            .as_ref()
                            .is_some_and(|cb| cb.battle_id == b.id);
                        let bg = if selected {
                            Color32::from_rgb(39, 55, 78)
                        } else if row_index % 2 == 0 {
                            Color32::from_rgb(22, 27, 37)
                        } else {
                            Color32::from_rgb(26, 32, 44)
                        };
                        row_index += 1;
                        // Click/double-click interaction behind the row widgets:
                        // buttons added later take priority, so double-clicking
                        // anywhere else in the row joins the battle.
                        let row_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(ui.available_width(), ROW_H + 4.0),
                        );
                        let row_resp = ui.interact(
                            row_rect,
                            ui.scope_id().with(("battle_row_click", b.id)),
                            egui::Sense::click(),
                        );
                        if !in_battle && !is_mine {
                            row_resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                        egui::Frame::NONE
                            .fill(bg)
                            .corner_radius(3.0)
                            .inner_margin(egui::Margin::symmetric(4, 2))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.horizontal(|ui| {
                                    // Map preview thumbnail
                                    table_cell(ui, C_PREVIEW, ROW_H, cell_layout, |ui| {
                                        if map_missing && preview_tex.is_none() {
                                            if let Some(frac) = map_download_frac {
                                                crate::util::draw_map_download_progress(
                                                    ui, &b.map, frac, 40.0,
                                                );
                                            } else if crate::util::draw_missing_map_prompt(
                                                ui, &b.map, 40.0,
                                            ) {
                                                download_map_action = Some(b.map.clone());
                                            }
                                        } else {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                egui::vec2(40.0, 40.0),
                                                egui::Sense::click(),
                                            );
                                            let painter = ui.painter_at(rect);
                                            painter.rect_filled(
                                                rect,
                                                3.0,
                                                Color32::from_rgb(12, 16, 24),
                                            );
                                            if let Some(tex) = &preview_tex {
                                                let image_rect = crate::util::fit_aspect_rect(
                                                    rect, tex.aspect,
                                                );
                                                painter.image(
                                                    tex.texture.id(),
                                                    image_rect,
                                                    egui::Rect::from_min_max(
                                                        egui::pos2(0.0, 0.0),
                                                        egui::pos2(1.0, 1.0),
                                                    ),
                                                    Color32::WHITE,
                                                );
                                            } else {
                                                let text = if preview_failed {
                                                    "no map"
                                                } else if self.usync.loaded {
                                                    "loading"
                                                } else {
                                                    "no sync"
                                                };
                                                painter.text(
                                                    rect.center(),
                                                    egui::Align2::CENTER_CENTER,
                                                    text,
                                                    egui::FontId::proportional(8.0),
                                                    Color32::from_rgb(110, 125, 150),
                                                );
                                            }
                                            if resp.clicked() {
                                                select_action = Some(b.id);
                                            }
                                        }
                                    });

                                    table_cell(ui, C_ID, ROW_H, cell_layout, |ui| {
                                        ui.label(
                                            RichText::new(format!("#{}", b.id)).strong(),
                                        );
                                    });

                                    table_cell(ui, C_TITLE, ROW_H, top_layout, |ui| {
                                        ui.add_space(3.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(truncate(&b.title, 32))
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                        let mut badges = format!("host: {}", b.host);
                                        if b.passworded {
                                            badges.push_str(" | password");
                                        }
                                        if b.locked {
                                            badges.push_str(" | locked");
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(truncate(&badges, 40))
                                                    .size(10.5)
                                                    .color(Color32::from_rgb(145, 158, 182)),
                                            )
                                            .truncate(),
                                        );
                                    });

                                    table_cell(ui, C_GAME, ROW_H, top_layout, |ui| {
                                        ui.add_space(3.0);
                                        ui.add(
                                            egui::Label::new(truncate(&b.mod_name, 24))
                                                .truncate(),
                                        );
                                        if game_missing {
                                            let label = if game_downloading {
                                                "Downloading..."
                                            } else {
                                                "Download game"
                                            };
                                            let resp = ui.add_enabled(
                                                !game_downloading,
                                                egui::Button::new(
                                                    RichText::new(label)
                                                        .size(10.0)
                                                        .color(if game_downloading {
                                                            Color32::from_rgb(160, 175, 200)
                                                        } else {
                                                            Color32::from_rgb(255, 210, 115)
                                                        }),
                                                )
                                                .small(),
                                            );
                                            if resp
                                                .on_hover_text(format!(
                                                    "Game '{}' is not installed. Click to download it.",
                                                    b.mod_name
                                                ))
                                                .clicked()
                                            {
                                                download_game_action =
                                                    Some(b.mod_name.clone());
                                            }
                                        }
                                    });
                                    table_cell(ui, C_MAP, ROW_H, cell_layout, |ui| {
                                        ui.add(
                                            egui::Label::new(truncate(&b.map, 22)).truncate(),
                                        );
                                    });
                                    table_cell(ui, C_PLAYERS, ROW_H, top_layout, |ui| {
                                        ui.add_space(4.0);
                                        ui.label(format!(
                                            "{}/{}",
                                            b.users.len(),
                                            b.max_players
                                        ));
                                        ui.label(
                                            RichText::new(format!(
                                                "spec {}",
                                                b.spectators
                                            ))
                                            .size(10.0)
                                            .color(Color32::from_rgb(145, 158, 182)),
                                        );
                                    });
                                    table_cell(ui, C_ENGINE, ROW_H, cell_layout, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(truncate(
                                                    &format!("{} {}", b.engine, b.version),
                                                    18,
                                                ))
                                                .size(11.0),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    table_cell(ui, C_ACTION, ROW_H, cell_layout, |ui| {
                                        if is_mine {
                                            ui.label(
                                                RichText::new("Joined").color(
                                                    Color32::from_rgb(90, 190, 120),
                                                ),
                                            );
                                        } else if ui
                                            .add_enabled(
                                                !in_battle,
                                                egui::Button::new("Join"),
                                            )
                                            .clicked()
                                        {
                                            select_action = Some(b.id);
                                            join_action = Some(b.id);
                                        }
                                        if ui.small_button("Info").clicked() {
                                            select_action = Some(b.id);
                                        }
                                    });
                                });
                            });
                        if row_resp.double_clicked() && !in_battle && !is_mine {
                            select_action = Some(b.id);
                            join_action = Some(b.id);
                        }
                        ui.add_space(3.0);
                    }
                });
        }

        if let Some(id) = select_action {
            self.battle_list.selected_battle = Some(id);
        }
        if let Some(map) = download_map_action {
            self.start_map_download(map, false);
        }
        if let Some(game) = download_game_action {
            self.start_game_download(game, false);
        }
        if let Some(id) = join_action {
            self.try_join_battle(id);
        }

        if let Some(id) = self.battle_list.selected_battle {
            if let Some(b) = self.state.battles.get(&id).cloned() {
                self.request_map_preview(&b.map);
                let preview_tex = self.map_preview(&b.map).cloned();
                let map_missing = self.usync.loaded && !self.map_is_installed(&b.map);
                let game_missing = self.usync.loaded && !self.game_is_installed(&b.mod_name);
                let map_download_frac = self.map_download_progress(&b.map);
                let game_downloading = self
                    .resource_downloads_running
                    .contains(&format!("game:{}", crate::app::map_key(&b.mod_name)));
                ui.separator();
                egui::Frame::NONE
                    .fill(Color32::from_rgb(22, 27, 37))
                    .inner_margin(10.0)
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        let mut download_clicked = false;
                        let mut download_game_clicked = false;
                        ui.horizontal_top(|ui| {
                            if map_missing {
                                if let Some(frac) = map_download_frac {
                                    crate::util::draw_map_download_progress(
                                        ui, &b.map, frac, 180.0,
                                    );
                                } else {
                                    download_clicked = crate::util::draw_missing_map_prompt(
                                        ui, &b.map, 180.0,
                                    );
                                }
                            } else {
                                crate::util::draw_map_preview(
                                    ui,
                                    preview_tex.as_ref(),
                                    &b.map,
                                    180.0,
                                    None,
                                );
                            }
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.heading(format!("#{} {}", b.id, b.title));
                                    if b.passworded {
                                        ui.label(
                                            RichText::new("password protected")
                                                .color(Color32::from_rgb(230, 175, 80)),
                                        );
                                    }
                                    if b.locked {
                                        ui.label(
                                            RichText::new("locked")
                                                .color(Color32::from_rgb(240, 130, 80)),
                                        );
                                    }
                                });
                                let kv = |ui: &mut egui::Ui, k: &str, v: String| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{k}:"))
                                                .strong()
                                                .color(Color32::from_rgb(150, 165, 190)),
                                        );
                                        ui.label(v);
                                    });
                                };
                                kv(ui, "Host", format!("{} ({}:{})", b.host, b.ip, b.port));
                                kv(
                                    ui,
                                    "Engine",
                                    format!("{} {}", b.engine, b.version),
                                );
                                kv(ui, "Game", b.mod_name.clone());
                                kv(
                                    ui,
                                    "Map",
                                    format!("{}  (hash {})", b.map, b.map_hash),
                                );
                                kv(
                                    ui,
                                    "Players",
                                    format!(
                                        "{}/{}  (spectators {})",
                                        b.users.len(),
                                        b.max_players,
                                        b.spectators
                                    ),
                                );
                                kv(
                                    ui,
                                    "Details",
                                    format!(
                                        "NAT type {}  •  rank {}  •  mod hash {}",
                                        b.nat_type, b.rank, b.map_hash
                                    ),
                                );
                                if !b.users.is_empty() {
                                    kv(
                                        ui,
                                        "Users",
                                        b.users.iter().cloned().collect::<Vec<_>>().join(", "),
                                    );
                                }
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if ui.button("Join this battle").clicked() && !in_battle {
                                        self.try_join_battle(b.id);
                                    }
                                    if game_missing {
                                        let label = if game_downloading {
                                            "Downloading game..."
                                        } else {
                                            "Download game"
                                        };
                                        if ui
                                            .add_enabled(
                                                !game_downloading,
                                                egui::Button::new(label),
                                            )
                                            .on_hover_text(format!(
                                                "Game '{}' is not installed. Click to download it.",
                                                b.mod_name
                                            ))
                                            .clicked()
                                        {
                                            download_game_clicked = true;
                                        }
                                    }
                                });
                            });
                        });
                        if download_clicked {
                            self.start_map_download(b.map.clone(), false);
                        }
                        if download_game_clicked {
                            self.start_game_download(b.mod_name.clone(), false);
                        }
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
        let mut download_host_map: Option<String> = None;
        let mut download_latest_engine = false;
        if form.open && !form.map_name.trim().is_empty() {
            self.request_map_preview(&form.map_name);
        }
        let host_preview_tex = self.map_preview(&form.map_name).cloned();
        let host_map_missing = !form.map_name.trim().is_empty()
            && self.usync.loaded
            && !self.map_is_installed(&form.map_name);
        let maps = &self.usync.maps;
        let games = &self.usync.games;
        let engines = &self.usync.engines;
        let active_unitsync_path = self.usync.path.clone();
        let unitsync_version = self.usync.version.clone();
        let engine_download_running = self.resource_downloads_running.contains("engine:");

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
                        ui.label("(signed integer)");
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
                        ui.label("(signed integer, not 0)");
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
                            "Game data: {}",
                            if unitsync_version.is_empty() {
                                "(not loaded)"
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
                ui.horizontal_top(|ui| {
                    if host_map_missing && host_preview_tex.is_none() {
                        if crate::util::draw_missing_map_prompt(ui, &form.map_name, 150.0) {
                            download_host_map = Some(form.map_name.trim().to_string());
                        }
                    } else {
                        crate::util::draw_map_preview(
                            ui,
                            host_preview_tex.as_ref(),
                            &form.map_name,
                            150.0,
                            None,
                        );
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Map preview").strong());
                        ui.label(if form.map_name.trim().is_empty() {
                            "(no map selected)".to_string()
                        } else {
                            form.map_name.clone()
                        });
                    });
                });
                ui.separator();
                ui.label(RichText::new("Pick map").strong());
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
                ui.label(RichText::new("Pick game / mod").strong());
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
                            "No engines discovered under <game-files-directory>/engine"
                        })
                        .italics(),
                    );
                    if !self.usync.scanning_engines {
                        if engine_download_running {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Downloading latest engine...");
                            });
                        } else if ui.button("Download latest engine").clicked() {
                            download_latest_engine = true;
                        }
                    }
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
                                                .small_button("Use + Load")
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
        if download_latest_engine {
            self.start_engine_download(String::new(), true);
        }
        if let Some(name) = download_host_map {
            self.start_map_download(name, false);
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

pub(crate) fn build_open_battle_command(form: &HostBattleForm) -> Result<ClientCommand, String> {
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
        return Err("Mod hash is 0; pick a game from the list or enter its checksum".into());
    }
    if map_hash == 0 {
        return Err("Map hash is 0; pick a map from the list or enter its checksum".into());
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
