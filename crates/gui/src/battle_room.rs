// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Color32, RichText};
use lobby_core::{
    BattleMember, BattleStatus, ChatTarget, ClientCommand, BATTLE_COLOR_PALETTE,
};

use crate::app::{LobbyApp, MapPreviewTab};
use crate::util::{color_from_spring, draw_chat_line};

fn next_color(current: i32) -> i32 {
    let idx = BATTLE_COLOR_PALETTE
        .iter()
        .position(|c| *c == current)
        .map(|i| (i + 1) % BATTLE_COLOR_PALETTE.len())
        .unwrap_or(0);
    BATTLE_COLOR_PALETTE[idx]
}

fn normalize_mod_name(s: &str) -> String {
    let lower = s.to_lowercase();
    let lower = lower.strip_suffix(".sd7").or_else(|| lower.strip_suffix(".sdz")).unwrap_or(&lower);
    lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Whether this client may launch the current battle game.
/// Hosts launch directly; non-hosts wait until the host has entered the game
/// (which also drives the server-side start countdown/ingame status).
pub(crate) fn can_launch_battle(
    am_host: bool,
    host_ingame: bool,
    engine_ready: bool,
    game_running: bool,
) -> bool {
    !game_running && engine_ready && (am_host || host_ingame)
}

impl LobbyApp {
    pub fn battle_room_view(&mut self, ui: &mut egui::Ui) {
        let Some(cb) = self.state.current_battle.clone() else {
            ui.vertical_centered(|ui| {
                ui.add_space(50.0);
                ui.heading("Not in a battle");
                ui.label("Join or host a battle from the Battles tab.");
                if ui.button("Open Battles").clicked() {
                    self.main_tab = crate::app::MainTab::Battles;
                }
            });
            return;
        };
        let info = self
            .state
            .battles
            .get(&cb.battle_id)
            .cloned()
            .unwrap_or_default();
        let my_name = self.state.username.clone();
        let mut cmds: Vec<ClientCommand> = Vec::new();
        let mut my_update: Option<(BattleStatus, i32)> = None;
        let mut launch_requested = false;

        // ----- Header -----
        ui.horizontal(|ui| {
            ui.heading(format!("#{} {}", cb.battle_id, info.title));
            if info.locked {
                ui.label(RichText::new("LOCKED").strong().color(Color32::from_rgb(240, 170, 70)));
            }
            if cb.am_host {
                ui.label(RichText::new("(you are host)").strong().color(Color32::from_rgb(120, 210, 140)));
            }
            if let Some(pid) = self.game_pid {
                ui.label(
                    RichText::new(format!("Game running (pid {pid})"))
                        .color(Color32::from_rgb(120, 210, 140)),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Leave Battle").clicked() {
                    cmds.push(ClientCommand::LeaveBattle);
                }
                let engine_ready = self
                    .usync
                    .engines
                    .iter()
                    .any(|e| {
                        e.version == info.version
                            && (e.executable_path.is_some() || e.headless_path.is_some())
                    });
                let host_ingame = self
                    .state
                    .users
                    .get(&info.host)
                    .is_some_and(|u| u.status.ingame);
                let can_launch = can_launch_battle(
                    cb.am_host,
                    host_ingame,
                    engine_ready,
                    self.game_pid.is_some(),
                );
                let launch_label = if self.game_pid.is_some() {
                    "Game running..."
                } else {
                    "Launch Game"
                };
                let launch_hint = if self.game_pid.is_some() {
                    "A game process is already running from this lobby."
                } else if !cb.am_host && !host_ingame {
                    "Waiting for the battle host to start the game. Non-host players can only launch once the host is in-game."
                } else {
                    "Starts the Spring engine detached from the lobby: closing the lobby will not kill the game.\nScript is written to <spring-root>/script.txt."
                };
                if ui
                    .add_enabled(can_launch, egui::Button::new(launch_label))
                    .on_hover_text(launch_hint)
                    .clicked()
                {
                    launch_requested = true;
                }
            });
        });
        if launch_requested {
            self.launch_game();
        }
        ui.label(format!(
            "Host: {}  •  Engine: {} {}  •  Game: {}  •  Map: {} (hash {})  •  Players {}/{}  •  Spectators {}",
            info.host,
            info.engine,
            info.version,
            info.mod_name,
            info.map,
            info.map_hash,
            info.users.len(),
            info.max_players,
            info.spectators
        ));
        if let Some(sp) = cb.script_password.as_ref().filter(|s| !s.is_empty()) {
            ui.label(
                RichText::new(format!("Script password: {sp}"))
                    .monospace()
                    .size(11.0)
                    .color(Color32::from_rgb(150, 165, 190)),
            );
        }

        // Resource availability against UnitSync/installed engines.
        let map_installed = self.usync.maps.iter().any(|m| {
            m.name.eq_ignore_ascii_case(&info.map)
                || normalize_mod_name(&m.name) == normalize_mod_name(&info.map)
                || normalize_mod_name(&m.archive) == normalize_mod_name(&info.map)
        });
        let game_installed = self.usync.games.iter().any(|g| {
            g.name.eq_ignore_ascii_case(&info.mod_name)
                || g.short_name.eq_ignore_ascii_case(&info.mod_name)
                || normalize_mod_name(&g.name) == normalize_mod_name(&info.mod_name)
                || normalize_mod_name(&g.archive) == normalize_mod_name(&info.mod_name)
        });
        let engine_installed = self.usync.version == info.version
            || self.usync.engines.iter().any(|e| e.version == info.version);
        let mut direct_map_dl = false;
        let mut direct_game_dl = false;
        let mut direct_engine_dl = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Resources:").strong());
            if !self.usync.loaded {
                if self.usync.loading {
                    ui.label("Game data loading...");
                } else {
                    ui.label("Game data not loaded");
                }
            } else {
                ui.label(
                    RichText::new(if map_installed { "map OK" } else { "map missing" })
                        .color(if map_installed {
                            Color32::from_rgb(100, 200, 120)
                        } else {
                            Color32::from_rgb(240, 110, 110)
                        }),
                );
                if !map_installed && ui.small_button("Download map").clicked() {
                    direct_map_dl = true;
                }
                ui.label(
                    RichText::new(if game_installed { "game OK" } else { "game missing" })
                        .color(if game_installed {
                            Color32::from_rgb(100, 200, 120)
                        } else {
                            Color32::from_rgb(240, 110, 110)
                        }),
                );
                if !game_installed && ui.small_button("Download game").clicked() {
                    direct_game_dl = true;
                }
                ui.label(
                    RichText::new(if engine_installed {
                        "engine OK"
                    } else {
                        "engine missing"
                    })
                    .color(if engine_installed {
                        Color32::from_rgb(100, 200, 120)
                    } else {
                        Color32::from_rgb(240, 110, 110)
                    }),
                );
                if !engine_installed && ui.small_button("Download engine").clicked() {
                    direct_engine_dl = true;
                }
            }
        });
        if direct_map_dl {
            self.start_map_download(info.map.clone(), false);
        }
        if direct_game_dl {
            self.start_game_download(info.mod_name.clone(), false);
        }
        if direct_engine_dl {
            self.start_engine_download(info.version.clone(), false);
        }
        ui.separator();

        let central_w = ui.available_width();
        let right_w = if central_w >= 1080.0 {
            490.0
        } else if central_w >= 760.0 {
            (central_w * 0.44).clamp(340.0, 490.0)
        } else {
            (central_w * 0.46).clamp(280.0, 350.0)
        };
        let right_max_w = (central_w * 0.52).clamp(280.0, 560.0);
        // Right column: map preview, start boxes, host controls and game settings.
        egui::Panel::right("battle_room_right_panel")
            .resizable(true)
            .default_size(right_w)
            .min_size(280.0)
            .max_size(right_max_w)
            .show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("battle_room_right_scroll")
            .show(ui, |ui| {
        // ----- Map preview with 4 tabs: Map, Height, Metal, 3D -----
        self.request_map_preview(&info.map);
        match self.battle_room.preview_tab {
            MapPreviewTab::Height => self.request_map_layer(&info.map, "height"),
            MapPreviewTab::Metal => self.request_map_layer(&info.map, "metal"),
            MapPreviewTab::Preview3D => self.request_map_layer(&info.map, "height"),
            MapPreviewTab::Map => {}
        }
        let minimap_tex = self.map_preview(&info.map).cloned();
        let height_tex = self.map_layer_texture(&info.map, "height").cloned();
        let metal_tex = self.map_layer_texture(&info.map, "metal").cloned();
        let height_raw = self.map_height_raw(&info.map).cloned();
        let battle_map_missing = self.usync.loaded
            && !self.map_is_installed(&info.map)
            && minimap_tex.is_none();
        let mut battle_map_dl = false;
        let mut new_preview_tab: Option<MapPreviewTab> = None;
        let mut startrect_cmd: Option<ClientCommand> = None;
        let mut remove_rect_ally: Option<u8> = None;
        macro_rules! preview_pane {
            ($ui:expr) => {{
                let ui = &mut *$ui;
            ui.horizontal(|ui| {
                for tab in [
                    MapPreviewTab::Map,
                    MapPreviewTab::Height,
                    MapPreviewTab::Metal,
                    MapPreviewTab::Preview3D,
                ] {
                    if ui
                        .add(egui::Button::selectable(
                            self.battle_room.preview_tab == tab,
                            tab.label(),
                        ))
                        .clicked()
                    {
                        new_preview_tab = Some(tab);
                    }
                }
            });
            ui.add_space(4.0);
            match self.battle_room.preview_tab {
                MapPreviewTab::Map => {
                    let resp = if battle_map_missing {
                        if crate::util::draw_missing_map_prompt(
                            ui, &info.map, 235.0,
                        ) {
                            battle_map_dl = true;
                        }
                        None
                    } else {
                        Some(crate::util::draw_map_preview(
                            ui,
                            minimap_tex.as_ref(),
                            &info.map,
                            235.0,
                            Some(&cb.start_rects),
                        ))
                    };
                    if let Some(resp) = resp {
                    if cb.am_host {
                        let rect = resp.rect;
                        let norm = |p: egui::Pos2| {
                            (
                                ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                                ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
                            )
                        };
                        if resp.drag_started() {
                            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                                let (nx, ny) = norm(p);
                                self.battle_room.startrect_drag = Some((nx, ny));
                            }
                        }
                        if let Some((sx, sy)) = self.battle_room.startrect_drag {
                            let cur = resp
                                .interact_pointer_pos()
                                .or_else(|| ui.input(|i| i.pointer.latest_pos()))
                                .map(norm);
                            if resp.dragged() {
                                if let Some((ex, ey)) = cur {
                                    let x0 = sx.min(ex);
                                    let y0 = sy.min(ey);
                                    let x1 = sx.max(ex);
                                    let y1 = sy.max(ey);
                                    let tr = egui::Rect::from_min_max(
                                        egui::pos2(
                                            rect.left() + x0 * rect.width(),
                                            rect.top() + y0 * rect.height(),
                                        ),
                                        egui::pos2(
                                            rect.left() + x1 * rect.width(),
                                            rect.top() + y1 * rect.height(),
                                        ),
                                    );
                                    let color = crate::util::startbox_color(
                                        self.battle_room.rect_ally,
                                    );
                                    let painter = ui.painter_at(rect);
                                    painter.rect_filled(
                                        tr,
                                        1.0,
                                        Color32::from_rgba_unmultiplied(
                                            color.r(),
                                            color.g(),
                                            color.b(),
                                            45,
                                        ),
                                    );
                                    painter.rect_stroke(
                                        tr,
                                        1.0,
                                        egui::Stroke::new(2.0, color),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                            }
                            if resp.drag_stopped() {
                                if let Some((ex, ey)) = cur {
                                    let x0 = sx.min(ex);
                                    let y0 = sy.min(ey);
                                    let x1 = sx.max(ex);
                                    let y1 = sy.max(ey);
                                    if (x1 - x0) > 0.015 && (y1 - y0) > 0.015 {
                                        startrect_cmd = Some(ClientCommand::AddStartRect {
                                            ally: self.battle_room.rect_ally,
                                            left: (x0 * 200.0).round() as u32,
                                            top: (y0 * 200.0).round() as u32,
                                            right: (x1 * 200.0).round() as u32,
                                            bottom: (y1 * 200.0).round() as u32,
                                        });
                                    }
                                }
                                self.battle_room.startrect_drag = None;
                            }
                        }
                    }
                    }
                }
                MapPreviewTab::Height => {
                    if battle_map_missing {
                        if crate::util::draw_missing_map_prompt(ui, &info.map, 185.0) {
                            battle_map_dl = true;
                        }
                    } else {
                        crate::util::draw_map_preview(
                            ui,
                            height_tex.as_ref(),
                            &info.map,
                            185.0,
                            None,
                        );
                    }
                    ui.label(
                        RichText::new("Heightmap")
                            .size(10.0)
                            .weak(),
                    );
                }
                MapPreviewTab::Metal => {
                    if battle_map_missing {
                        if crate::util::draw_missing_map_prompt(ui, &info.map, 185.0) {
                            battle_map_dl = true;
                        }
                    } else {
                        crate::util::draw_map_preview(
                            ui,
                            metal_tex.as_ref(),
                            &info.map,
                            185.0,
                            None,
                        );
                    }
                    ui.label(
                        RichText::new("Metalmap")
                            .size(10.0)
                            .weak(),
                    );
                }
                MapPreviewTab::Preview3D => {
                    if battle_map_missing {
                        if crate::util::draw_missing_map_prompt(ui, &info.map, 185.0) {
                            battle_map_dl = true;
                        }
                    } else {
                        crate::util::draw_terrain_3d(
                            ui,
                            minimap_tex.as_ref(),
                            height_raw.as_ref(),
                            &info.map,
                            185.0,
                            &mut self.battle_room.terrain_yaw,
                            &mut self.battle_room.terrain_pitch,
                            &mut self.battle_room.terrain_zoom,
                        );
                    }
                    ui.label(
                        RichText::new(
                            "3D preview: heightmap geometry + minimap texture; drag to rotate, wheel to zoom",
                        )
                        .size(10.0)
                        .weak(),
                    );
                }
            }
            }};
        }
        macro_rules! info_pane {
            ($ui:expr) => {{
                let ui = &mut *$ui;
            ui.label(RichText::new(format!("Map: {}", info.map)).strong());
            if !self.usync.loaded {
                ui.label(
                    RichText::new("Load maps and games to fetch map previews.")
                        .italics()
                        .color(Color32::from_rgb(150, 165, 190)),
                );
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Start boxes").strong());
            if cb.start_rects.is_empty() {
                ui.label(
                    RichText::new("No start rectangles set.")
                        .italics()
                        .color(Color32::from_rgb(140, 150, 170)),
                );
            } else {
                for (ally, r) in &cb.start_rects {
                    ui.horizontal(|ui| {
                        let (swatch, _) = ui.allocate_exact_size(
                            egui::vec2(12.0, 12.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(
                            swatch,
                            2.0,
                            crate::util::startbox_color(*ally),
                        );
                        ui.label(format!(
                            "Ally {ally}: left {} top {} right {} bottom {}",
                            r.left, r.top, r.right, r.bottom
                        ));
                        if cb.am_host && ui.small_button("Remove").clicked() {
                            remove_rect_ally = Some(*ally);
                        }
                    });
                }
            }
            if cb.am_host {
                ui.label(
                    RichText::new(format!(
                        "Drag on the Map tab to draw a start box for ally {}.",
                        self.battle_room.rect_ally
                    ))
                    .size(11.0)
                    .color(Color32::from_rgb(160, 175, 200)),
                );
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Ally");
                    ui.add(egui::DragValue::new(&mut self.battle_room.rect_ally).range(0..=15));
                    for (label, val) in [
                        ("L", &mut self.battle_room.rect_left),
                        ("T", &mut self.battle_room.rect_top),
                        ("R", &mut self.battle_room.rect_right),
                        ("B", &mut self.battle_room.rect_bottom),
                    ] {
                        ui.label(label);
                        ui.add(egui::DragValue::new(val).range(0..=200));
                    }
                    if ui.button("Add/Update box").clicked() {
                        startrect_cmd = Some(ClientCommand::AddStartRect {
                            ally: self.battle_room.rect_ally,
                            left: self.battle_room.rect_left,
                            top: self.battle_room.rect_top,
                            right: self.battle_room.rect_right,
                            bottom: self.battle_room.rect_bottom,
                        });
                    }
                });
                ui.label(
                    RichText::new("Start box coordinates are 0..200 (map fraction * 2).")
                        .size(10.0)
                        .weak(),
                );
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Tabs: Map, Height, Metal, 3D.")
                .size(10.0)
                .weak(),
            );            }};
        }
        // Keep preview and map/start-box info side by side only when there is
        // enough horizontal room; otherwise stack them so they never overlap.
        if ui.available_width() >= 470.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(250.0, 290.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        preview_pane!(ui);
                    },
                );
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    info_pane!(ui);
                });
            });
        } else {
            ui.vertical(|ui| {
                preview_pane!(ui);
                ui.add_space(6.0);
                info_pane!(ui);
            });
        }
        if let Some(tab) = new_preview_tab {
            self.battle_room.preview_tab = tab;
        }
        if let Some(ally) = remove_rect_ally {
            cmds.push(ClientCommand::RemoveStartRect { ally });
        }
        if battle_map_dl {
            self.start_map_download(info.map.clone(), false);
        }
        if let Some(cmd) = startrect_cmd {
            cmds.push(cmd);
        }
        ui.separator();

        // Host battle controls: lock and map.
        let mut set_map: Option<lobby_unitsync::MapEntry> = None;
        let mut lookup_map: Option<String> = None;
        if cb.am_host {
            ui.horizontal_wrapped(|ui| {
                let lock_label = if info.locked { "Unlock battle" } else { "Lock battle" };
                if ui.button(lock_label).clicked() {
                    cmds.push(ClientCommand::UpdateBattleInfo {
                        spectators: info.spectators,
                        locked: !info.locked,
                        map_hash: info.map_hash,
                        map_name: info.map.clone(),
                    });
                }
                ui.label("Change map:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.battle_room.map_query)
                        .desired_width(180.0)
                        .hint_text("filter maps"),
                );
                if ui.small_button("Clear").clicked() {
                    self.battle_room.map_query.clear();
                }
            });
            let q = self.battle_room.map_query.to_lowercase();
            if !q.is_empty() {
                let mut shown = 0;
                egui::ScrollArea::horizontal()
                    .id_salt("battle_map_choices")
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for m in &self.usync.maps {
                                if !m.name.to_lowercase().contains(&q) {
                                    continue;
                                }
                                if shown >= 8 {
                                    break;
                                }
                                shown += 1;
                                let hash_text = if m.checksum != 0 {
                                    format!("{} (hash {})", m.name, m.checksum as i32)
                                } else {
                                    format!("{} (set map...)", m.name)
                                };
                                if ui.small_button(hash_text).clicked() {
                                    set_map = Some(m.clone());
                                }
                            }
                        });
                    });
            }
        }
        if let Some(m) = set_map {
            if m.checksum != 0 {
                cmds.push(ClientCommand::UpdateBattleInfo {
                    spectators: info.spectators,
                    locked: info.locked,
                    map_hash: m.checksum as i32,
                    map_name: m.name.clone(),
                });
            } else {
                lookup_map = Some(m.name.clone());
            }
            self.battle_room.map_query.clear();
        }
        if let Some(name) = lookup_map {
            self.pending_battle_map = Some(name.clone());
            self.unitsync.map_info(name);
        }

        ui.separator();

        // Game settings / script tags fills the remaining right-pane height.
        ui.label(
            RichText::new(format!("Script tags / settings ({})", cb.script_tags.len()))
                .strong(),
        );
        let input_row_h = if cb.am_host { 38.0 } else { 0.0 };
        let list_h = (ui.available_height() - input_row_h - 8.0).max(80.0);
        egui::Frame::NONE
            .fill(Color32::from_rgb(20, 25, 34))
            .corner_radius(5.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_min_height(list_h);
                let scroll_h = (list_h - 16.0).max(50.0);
                egui::ScrollArea::vertical()
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
                    .id_salt("script_tags_scroll")
                    .show(ui, |ui| {
                        if cb.script_tags.is_empty() {
                            ui.label(RichText::new("No script tags set.").italics());
                        } else {
                            for (k, v) in &cb.script_tags {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(k).monospace());
                                    ui.label("=");
                                    ui.label(v);
                                    if cb.am_host && ui.small_button("Remove").clicked() {
                                        cmds.push(ClientCommand::RemoveScriptTags {
                                            tags: vec![k.clone()],
                                        });
                                    }
                                });
                            }
                        }
                    });
            });
        if cb.am_host {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Key");
                ui.add(
                    egui::TextEdit::singleline(&mut self.battle_room.script_key)
                        .desired_width(150.0)
                        .hint_text("game/modoptions/foo"),
                );
                ui.label("Value");
                ui.add(
                    egui::TextEdit::singleline(&mut self.battle_room.script_value)
                        .desired_width(90.0),
                );
                if ui.button("Set").clicked() {
                    let k = self.battle_room.script_key.trim().to_string();
                    let v = self.battle_room.script_value.trim().to_string();
                    if !k.is_empty() {
                        cmds.push(ClientCommand::SetScriptTags {
                            tags: vec![(k, v)],
                        });
                        self.battle_room.script_key.clear();
                        self.battle_room.script_value.clear();
                    }
                }
            });
        }
            });
            });

        // Always-visible battle chat at the bottom of the battle room.
        let my_for_chat = my_name.clone();
        let use_irc = self.chat.show_irc_colors;
        let chat_messages: Vec<_> = cb.chat.iter().cloned().collect();
        let members_colors: std::collections::HashMap<String, i32> = cb
            .members
            .iter()
            .map(|(name, m)| (name.clone(), m.team_color))
            .collect();
        let chat_panel_h = (ui.available_height() * 0.60).clamp(160.0, 720.0);
        egui::Panel::bottom("battle_room_chat_panel")
            .exact_size(chat_panel_h)
            .show(ui, |ui| {
                ui.label(RichText::new("Battle chat").strong());
                let input_h = 88.0;
                let scroll_h = (ui.available_height() - input_h - 4.0).max(36.0);
                scroll_chat(
                    ui,
                    "battle_room_chat_scroll",
                    &chat_messages,
                    &my_for_chat,
                    use_irc,
                    &members_colors,
                    scroll_h,
                );
                crate::util::emoticon_picker_row(ui, &mut self.battle_room.chat_input);
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.battle_room.chat_input)
                            .font(egui::TextStyle::Monospace)
                            .desired_width((ui.available_width() - 70.0).max(120.0))
                            .hint_text("Battle chat (/me action...)"),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if self.battle_room.focus_chat_input {
                        resp.request_focus();
                        self.battle_room.focus_chat_input = false;
                    }
                    if enter || ui.button("Send").clicked() {
                        resp.request_focus();
                        self.battle_room.focus_chat_input = true;
                        let text = std::mem::take(&mut self.battle_room.chat_input);
                        let trimmed = text.trim().to_string();
                        if !trimmed.is_empty() {
                            let outgoing = crate::util::ascii_emoticons_to_utf(&trimmed);
                            let chat_cmds = self.state.commands_for_input(
                                self.protocol.as_ref(),
                                &ChatTarget::Battle,
                                &outgoing,
                            );
                            cmds.extend(chat_cmds);
                        }
                    }
                });
            });

        // Left column: player list above battle chat; player list frame fills the gap.
        // Clip to the remaining left/top region so overflowing table content can
        // never paint over the map panel or the battle chat.
        let left_clip = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        ui.set_clip_rect(left_clip);
        let mut persist_playing: Option<bool> = None;
        // ----- Players & teams -----
        let mut members: Vec<BattleMember> = cb.members.values().cloned().collect();
        members.sort_by(|a, b| {
            a.status
                .mode
                .cmp(&b.status.mode)
                .reverse()
                .then_with(|| a.status.ally.cmp(&b.status.ally))
                .then_with(|| a.status.id.cmp(&b.status.id))
                .then_with(|| a.username.to_lowercase().cmp(&b.username.to_lowercase()))
        });
        let my_member = cb.members.get(&my_name).cloned();
        let mut my_status = my_member.as_ref().map(|m| m.status).unwrap_or_default();
        let my_color_initial = my_member.as_ref().map(|m| m.team_color).unwrap_or(0);
        let mut my_color = my_color_initial;
        let orig_my_status = my_status;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Players & Bots ({})",
                    members.len() + cb.bots.len()
                ))
                .strong()
                .size(15.0),
            );
            if members.is_empty() {
                ui.label(
                    RichText::new("waiting for CLIENTBATTLESTATUS...")
                        .italics()
                        .color(Color32::from_rgb(150, 165, 190)),
                );
            }
        });
        let battle_sides = self.battle_sides.clone();
        let left_w = ui.available_width();
        // The controls wrap to two rows on narrow windows, so reserve more
        // height there and never force the table taller than the space left.
        let bar_reserve = if left_w < 520.0 { 112.0 } else { 78.0 };
        let avail_h = ui.available_height();
        let frame_outer_h = (avail_h - bar_reserve).max(72.0);
        let table_h = (frame_outer_h - 16.0).max(56.0);
        egui::Frame::NONE
            .fill(Color32::from_rgb(20, 25, 34))
            .corner_radius(5.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
            ui.set_min_height(table_h);
            let mut members_scroll = egui::ScrollArea::both()
                .max_height(table_h)
                .auto_shrink([false, false])
                .id_salt("battle_members_scroll");
            if left_w < 560.0 {
                // Make horizontal overflow discoverable on narrow windows.
                members_scroll = members_scroll.scroll_bar_visibility(
                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                );
            }
            members_scroll
                .show(ui, |ui| {
                    egui::Grid::new("battle_members_grid")
                        .num_columns(10)
                        .striped(true)
                        .spacing([5.0, 4.0])
                        .show(ui, |ui| {
                            for h in ["Player", "Country", "Side", "Team", "Ally", "Color", "Ready", "Playing", "Handicap", "Actions"] {
                                ui.label(RichText::new(h).strong());
                            }
                            ui.end_row();

                            let paint_color_swatch = |ui: &mut egui::Ui, color: i32| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 15.0),
                                    egui::Sense::hover(),
                                );
                                let fill = if color != 0 {
                                    color_from_spring(color)
                                } else {
                                    Color32::from_rgb(60, 68, 84)
                                };
                                ui.painter().rect_filled(rect, 2.0, fill);
                                ui.painter().rect_stroke(
                                    rect,
                                    2.0,
                                    egui::Stroke::new(1.0, Color32::from_rgb(20, 24, 32)),
                                    egui::StrokeKind::Inside,
                                );
                            };

                            for m in &members {
                                let is_me = m.username == my_name;
                                let status = m.status;
                                let color = m.team_color;
                                let name_color = if color != 0 {
                                    color_from_spring(color)
                                } else {
                                    Color32::from_rgb(220, 225, 235)
                                };
                                let user = self.state.users.get(&m.username);
                                let rank = user.map(|u| u.status.rank).unwrap_or(8);
                                let is_bot = user.is_some_and(|u| u.status.bot);
                                let in_game = user.is_some_and(|u| u.status.ingame);
                                let country = user.map(|u| u.country.clone()).unwrap_or_default();
                                let rank_tex = if is_bot {
                                    None
                                } else {
                                    Some(self.rank_texture(ui.ctx(), rank))
                                };
                                let player_resp = ui
                                    .horizontal(|ui| {
                                        if let Some(tex) = &rank_tex {
                                            ui.add(
                                                egui::Image::new(tex)
                                                    .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                            )
                                            .on_hover_text(if rank <= 7 {
                                                format!(
                                                    "Rank: {}",
                                                    crate::app::rank_name(rank)
                                                )
                                            } else {
                                                "Rank: Unknown".to_string()
                                            });
                                        }
                                        ui.label(
                                            RichText::new(&m.username)
                                                .color(name_color)
                                                .strong(),
                                        );
                                        if in_game {
                                            ui.label(
                                                RichText::new("in game")
                                                    .size(10.0)
                                                    .color(Color32::from_rgb(120, 210, 140)),
                                            )
                                            .on_hover_text("Currently playing in a game");
                                        }
                                    })
                                    .response;
                                if cb.am_host && !is_me {
                                    let uname = m.username.clone();
                                    let status_for_menu = status;
                                    player_resp.context_menu(|ui| {
                                        ui.label(RichText::new("Host actions").strong());
                                        ui.menu_button("Team", |ui| {
                                            for team in 0..=15u8 {
                                                if ui.button(team.to_string()).clicked() {
                                                    cmds.push(ClientCommand::ForceTeamNo {
                                                        username: uname.clone(),
                                                        team,
                                                    });
                                                }
                                            }
                                        });
                                        ui.menu_button("Ally", |ui| {
                                            for ally in 0..=15u8 {
                                                if ui.button(ally.to_string()).clicked() {
                                                    cmds.push(ClientCommand::ForceAllyNo {
                                                        username: uname.clone(),
                                                        ally,
                                                    });
                                                }
                                            }
                                        });
                                        ui.menu_button("Color", |ui| {
                                            for c in BATTLE_COLOR_PALETTE {
                                                let label = RichText::new("Color").color(
                                                    color_from_spring(c),
                                                );
                                                if ui
                                                    .add(egui::Button::new(label).fill(
                                                        color_from_spring(c),
                                                    ))
                                                    .clicked()
                                                {
                                                    cmds.push(ClientCommand::ForceTeamColor {
                                                        username: uname.clone(),
                                                        color: c,
                                                    });
                                                }
                                            }
                                        });
                                        ui.menu_button("Handicap", |ui| {
                                            for v in [0u8, 25, 50, 75, 100] {
                                                if ui.button(format!("{v}%")).clicked() {
                                                    cmds.push(ClientCommand::Handicap {
                                                        username: uname.clone(),
                                                        value: v,
                                                    });
                                                }
                                            }
                                        });
                                        if status_for_menu.mode
                                            && ui.button("Force spectator").clicked()
                                        {
                                            cmds.push(ClientCommand::ForceSpectatorMode {
                                                username: uname.clone(),
                                            });
                                        }
                                        if ui.button("Kick from battle").clicked() {
                                            cmds.push(ClientCommand::KickFromBattle {
                                                username: uname.clone(),
                                            });
                                        }
                                        if ui.button("Ring").clicked() {
                                            cmds.push(ClientCommand::Ring {
                                                username: uname.clone(),
                                            });
                                        }
                                    });
                                }

                                let flag = self.flag_texture(ui.ctx(), &country);
                                ui.add(
                                    egui::Image::new(&flag)
                                        .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                )
                                .on_hover_text(Self::country_tooltip(&country));

                                let side_idx = status.side as usize;
                                let side_name = battle_sides
                                    .get(side_idx)
                                    .cloned()
                                    .unwrap_or_default();
                                let side_tex = self
                                    .battle_side_pictures
                                    .get(&side_name.to_lowercase())
                                    .cloned();
                                if let Some(tex) = &side_tex {
                                    ui.add(
                                        egui::Image::new(tex)
                                            .fit_to_exact_size(egui::vec2(18.0, 18.0)),
                                    )
                                    .on_hover_text(format!("Side: {side_name}"));
                                } else if side_name.is_empty() {
                                    ui.label("-");
                                } else {
                                    ui.label(side_name);
                                }

                                ui.label(status.id.to_string());
                                ui.label(status.ally.to_string());
                                paint_color_swatch(ui, color);
                                ui.label(if status.ready { "ready" } else { "no" });
                                ui.label(if status.mode { "playing" } else { "spec" });
                                ui.label(format!("{}%", status.handicap));
                                ui.label(if m.username == info.host { "host" } else { "" });
                                ui.end_row();
                            }

                            // Bots
                            for bot in cb.bots.values() {
                                let mut status = bot.status;
                                let owned = bot.owner == my_name;
                                ui.label(RichText::new(format!("[BOT] {}", bot.name)).italics());
                                ui.label("");
                                let bot_side_idx = status.side as usize;
                                let bot_side_name = battle_sides
                                    .get(bot_side_idx)
                                    .cloned()
                                    .unwrap_or_default();
                                let bot_side_tex = self
                                    .battle_side_pictures
                                    .get(&bot_side_name.to_lowercase())
                                    .cloned();
                                if let Some(tex) = &bot_side_tex {
                                    ui.add(
                                        egui::Image::new(tex)
                                            .fit_to_exact_size(egui::vec2(18.0, 18.0)),
                                    )
                                    .on_hover_text(format!("Side: {bot_side_name}"));
                                } else if !bot_side_name.is_empty() {
                                    ui.label(bot_side_name);
                                } else {
                                    ui.label("-");
                                }
                                if owned {
                                    let mut team = status.id;
                                    let r = ui.add(egui::DragValue::new(&mut team).range(0..=15));
                                    if r.changed() {
                                        status.id = team;
                                        cmds.push(ClientCommand::UpdateBot {
                                            name: bot.name.clone(),
                                            status,
                                            team_color: bot.team_color,
                                        });
                                    }
                                    let mut ally = status.ally;
                                    let r = ui.add(egui::DragValue::new(&mut ally).range(0..=15));
                                    if r.changed() {
                                        status.ally = ally;
                                        cmds.push(ClientCommand::UpdateBot {
                                            name: bot.name.clone(),
                                            status,
                                            team_color: bot.team_color,
                                        });
                                    }
                                    if ui
                                        .add(egui::Button::new("Color").fill(if bot.team_color != 0 {
                                            color_from_spring(bot.team_color)
                                        } else {
                                            Color32::from_rgb(70, 80, 100)
                                        }))
                                        .clicked()
                                    {
                                        cmds.push(ClientCommand::UpdateBot {
                                            name: bot.name.clone(),
                                            status,
                                            team_color: next_color(bot.team_color),
                                        });
                                    }
                                    ui.label(if status.ready { "ready" } else { "no" });
                                    ui.label(if status.mode { "AI" } else { "spec" });
                                    ui.label(format!("{}%", status.handicap));
                                    if ui.small_button("Remove").clicked() {
                                        cmds.push(ClientCommand::RemoveBot {
                                            name: bot.name.clone(),
                                        });
                                    }
                                } else {
                                    ui.label(status.id.to_string());
                                    ui.label(status.ally.to_string());
                                    paint_color_swatch(ui, bot.team_color);
                                    ui.label(if status.ready { "ready" } else { "no" });
                                    ui.label(if status.mode { "AI" } else { "spec" });
                                    ui.label(format!("{}%", status.handicap));
                                    ui.label(format!("owner: {}", bot.owner));
                                }
                                ui.end_row();
                            }
                        });
                });
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // Spec / Unspec button: switch between playing and spectating.
            let playing = my_status.mode;
            let spec_label = if playing { "Spec" } else { "Unspec" };
            let spec_fill = if playing {
                Color32::from_rgb(75, 86, 108)
            } else {
                Color32::from_rgb(52, 120, 170)
            };
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(spec_label)
                            .strong()
                            .color(Color32::from_rgb(240, 244, 250)),
                    )
                    .fill(spec_fill),
                )
                .on_hover_text(if playing {
                    "Spectate instead of playing"
                } else {
                    "Join the players (stop spectating)"
                })
                .clicked()
            {
                my_status.mode = !my_status.mode;
                persist_playing = Some(my_status.mode);
            }

            // Ready / Unready button: green to ready up, red to unready.
            let ready = my_status.ready;
            let ready_label = if ready { "Unready" } else { "Ready" };
            let ready_fill = if ready {
                Color32::from_rgb(185, 66, 66)
            } else {
                Color32::from_rgb(48, 145, 85)
            };
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(ready_label)
                            .strong()
                            .color(Color32::from_rgb(245, 248, 252)),
                    )
                    .fill(ready_fill),
                )
                .clicked()
            {
                my_status.ready = !my_status.ready;
            }

            ui.separator();
            ui.label("Team:");
            egui::ComboBox::from_id_salt("battle_my_team_combo")
                .selected_text(my_status.id.to_string())
                .width(42.0)
                .show_ui(ui, |ui| {
                    for team in 0..=15u8 {
                        ui.selectable_value(&mut my_status.id, team, team.to_string());
                    }
                });
            ui.label("Ally:");
            egui::ComboBox::from_id_salt("battle_my_ally_combo")
                .selected_text(my_status.ally.to_string())
                .width(42.0)
                .show_ui(ui, |ui| {
                    for ally in 0..=15u8 {
                        ui.selectable_value(&mut my_status.ally, ally, ally.to_string());
                    }
                });

            if !battle_sides.is_empty() {
                ui.separator();
                ui.label("Side:");
                let current_idx = my_status.side as usize;
                let current_name = battle_sides
                    .get(current_idx)
                    .cloned()
                    .unwrap_or_else(|| "Side".to_string());
                if let Some(tex) = self
                    .battle_side_pictures
                    .get(&current_name.to_lowercase())
                    .cloned()
                {
                    ui.add(
                        egui::Image::new(&tex).fit_to_exact_size(egui::vec2(18.0, 18.0)),
                    );
                }
                egui::ComboBox::from_id_salt("battle_my_side_combo")
                    .selected_text(current_name)
                    .width(78.0)
                    .show_ui(ui, |ui| {
                        for (idx, side) in battle_sides.iter().enumerate() {
                            if ui
                                .selectable_label(my_status.side as usize == idx, side)
                                .clicked()
                            {
                                my_status.side = idx as u8;
                            }
                        }
                    });
            }

            ui.separator();
            if ui
                .add(
                    egui::Button::new("")
                        .fill(if my_color != 0 {
                            color_from_spring(my_color)
                        } else {
                            Color32::from_rgb(70, 80, 100)
                        })
                        .min_size(egui::vec2(26.0, 18.0)),
                )
                .on_hover_text("Team color (click to cycle)")
                .clicked()
            {
                my_color = next_color(my_color);
            }
            ui.add(
                egui::DragValue::new(&mut my_status.handicap)
                    .range(0..=100)
                    .prefix("handicap ")
                    .suffix("%"),
            );

            if ui
                .button("Add Bot")
                .on_hover_text("Add an AI bot to this battle")
                .clicked()
            {
                self.battle_room.add_bot_open = true;
            }
        });

        if my_status != orig_my_status || my_color != my_color_initial {
            cmds.push(ClientCommand::MyBattleStatus { status: my_status, team_color: my_color });
            my_update = Some((my_status, my_color));
        }

        if let Some(playing) = persist_playing {
            if self.state.join_battle_as_player != playing {
                self.state.join_battle_as_player = playing;
                let _ = self.save_settings();
            }
        }
        // Add Bot dialog.
        let mut add_bot_open = self.battle_room.add_bot_open;
        if add_bot_open {
            let ctx = ui.ctx().clone();
            let mut handled = false;
            egui::Window::new("Add Bot")
                .open(&mut add_bot_open)
                .collapsible(false)
                .resizable(false)
                .default_width(320.0)
                .show(&ctx, |ui| {
                    egui::Grid::new("add_bot_dialog_grid")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Name");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.battle_room.bot_name)
                                    .desired_width(180.0),
                            );
                            ui.end_row();

                            ui.label("AI");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.battle_room.bot_ai)
                                    .desired_width(180.0)
                                    .hint_text("NullAI|0.1"),
                            );
                            ui.end_row();

                            ui.label("Team");
                            ui.add(
                                egui::DragValue::new(&mut self.battle_room.bot_team)
                                    .range(0..=15),
                            );
                            ui.end_row();

                            ui.label("Ally");
                            ui.add(
                                egui::DragValue::new(&mut self.battle_room.bot_ally)
                                    .range(0..=15),
                            );
                            ui.end_row();

                            ui.label("Color");
                            if ui
                                .add(egui::Button::new("Click to cycle").fill(
                                    color_from_spring(
                                        BATTLE_COLOR_PALETTE[self.battle_room.bot_color_idx
                                            % BATTLE_COLOR_PALETTE.len()],
                                    ),
                                ))
                                .clicked()
                            {
                                self.battle_room.bot_color_idx = (self.battle_room.bot_color_idx
                                    + 1)
                                    % BATTLE_COLOR_PALETTE.len();
                            }
                            ui.end_row();
                        });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Add Bot").strong())).clicked() {
                            let name = self.battle_room.bot_name.trim().to_string();
                            let ai = self.battle_room.bot_ai.trim().to_string();
                            if !name.is_empty() && !ai.is_empty() {
                                let status = BattleStatus {
                                    ready: true,
                                    ally: self.battle_room.bot_ally,
                                    handicap: 0,
                                    mode: true,
                                    sync: 1,
                                    id: self.battle_room.bot_team,
                                    side: 0,
                                };
                                cmds.push(ClientCommand::AddBot {
                                    name,
                                    status,
                                    team_color: BATTLE_COLOR_PALETTE[self.battle_room.bot_color_idx
                                        % BATTLE_COLOR_PALETTE.len()],
                                    ai,
                                });
                                handled = true;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            handled = true;
                        }
                    });
                });
            self.battle_room.add_bot_open = add_bot_open && !handled;
        }
        if let Some((status, color)) = my_update {
            if let Some(cb_state) = self.state.current_battle.as_mut() {
                if let Some(m) = cb_state.members.get_mut(&my_name) {
                    m.status = status;
                    m.team_color = color;
                }
            }
        }
        self.send_cmds(cmds);
    }
}

pub fn scroll_chat(
    ui: &mut egui::Ui,
    id: &str,
    messages: &[lobby_core::ChatLine],
    my_username: &str,
    use_irc: bool,
    member_colors: &std::collections::HashMap<String, i32>,
    max_height: f32,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .max_height(max_height)
        .id_salt(id)
        .show(ui, |ui| {
            if messages.is_empty() {
                ui.label(
                    RichText::new("< no messages >")
                        .italics()
                        .color(Color32::from_rgb(130, 140, 160)),
                );
            }
            for line in messages {
                let team_color = line
                    .username
                    .as_ref()
                    .and_then(|u| member_colors.get(u).copied());
                draw_chat_line(ui, line, my_username, use_irc, team_color);
            }
        });
}

#[cfg(test)]
mod launch_gate_tests {
    use super::can_launch_battle;

    #[test]
    fn host_can_launch_without_waiting_for_ingame() {
        assert!(can_launch_battle(true, false, true, false));
        assert!(!can_launch_battle(true, false, false, false));
        assert!(!can_launch_battle(true, false, true, true));
    }

    #[test]
    fn non_host_waits_for_host_ingame() {
        assert!(!can_launch_battle(false, false, true, false));
        assert!(can_launch_battle(false, true, true, false));
        assert!(!can_launch_battle(false, true, false, false));
        assert!(!can_launch_battle(false, true, true, true));
    }
}
