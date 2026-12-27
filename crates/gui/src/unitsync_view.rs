// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Color32, RichText};

use crate::app::LobbyApp;

impl LobbyApp {
    pub fn unitsync_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Maps, games & engines");
        ui.separator();

        ui.horizontal_wrapped(|ui| {
            ui.label("Engine library:");
            ui.add(
                egui::TextEdit::singleline(&mut self.usync.path)
                    .desired_width(420.0)
                    .hint_text("/path/to/libunitsync.so"),
            );
            if ui
                .add_enabled(!self.usync.loading, egui::Button::new("Load / Reload"))
                .clicked()
            {
                self.usync.auto_load_unitsync = false;
                let path = self.usync.path.trim().to_string();
                self.load_unitsync(path);
            }
            if ui.button("Unload").clicked() {
                self.usync.loaded = false;
                self.usync.status = "Unloading...".into();
                self.unitsync.unload();
            }
        });
        ui.horizontal_wrapped(|ui| {
            let color = if self.usync.loading {
                Color32::from_rgb(230, 180, 70)
            } else if self.usync.loaded {
                Color32::from_rgb(100, 200, 120)
            } else if self.usync.status.contains("crashed") || self.usync.status.contains("failed")
            {
                Color32::from_rgb(240, 110, 110)
            } else {
                Color32::from_rgb(150, 165, 190)
            };
            ui.label(RichText::new(&self.usync.status).color(color));
            if self.usync.loading {
                ui.spinner();
            }
        });
        ui.label(format!("Game files directory: {}", self.downloads.root));
        ui.label(format!("Game data version: {}", if self.usync.version.is_empty() { "(not loaded)" } else { &self.usync.version }));
        ui.label(format!("Writable data dir: {}", if self.usync.data_dir.is_empty() { "(unknown)" } else { &self.usync.data_dir }));
        if !self.usync.scan_warnings.is_empty() {
            ui.separator();
            ui.colored_label(
                Color32::from_rgb(240, 140, 110),
                RichText::new(format!(
                    "Archive scan problems ({}) — some archives may be corrupt, unreadable or duplicated:",
                    self.usync.scan_warnings.len()
                ))
                .strong(),
            );
            egui::ScrollArea::vertical()
                .id_salt("usync_scan_warnings")
                .max_height(110.0)
                .show(ui, |ui| {
                    for w in &self.usync.scan_warnings {
                        ui.label(RichText::new(w).size(11.0).monospace());
                    }
                });
        }
        ui.separator();

        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Installed engines ({})", self.usync.engines.len())).strong());
            if ui
                .add_enabled(!self.usync.scanning_engines, egui::Button::new("Rescan engines"))
                .clicked()
            {
                self.start_engine_scan();
            }
            if self.usync.scanning_engines {
                ui.spinner();
                ui.label("Scanning...");
            }
        });
        if self.usync.engines.is_empty() {
            ui.label(
                RichText::new(
                    "No installed engines discovered under <game-files-directory>/engine yet.",
                )
                .italics()
                .color(Color32::from_rgb(140, 150, 170)),
            );
            ui.add_space(4.0);
            self.show_install_latest_engine_ui(ui);
        } else {
            let mut load_path: Option<String> = None;
            egui::ScrollArea::vertical()
                .max_height(120.0)
                .id_salt("engines_scroll")
                .show(ui, |ui| {
                    for engine in &self.usync.engines {
                        ui.horizontal_wrapped(|ui| {
                            let active = engine
                                .unitsync_path
                                .as_deref()
                                .is_some_and(|p| p == self.usync.path);
                            ui.label(
                                RichText::new(engine.label())
                                    .strong()
                                    .color(if active {
                                        Color32::from_rgb(120, 210, 140)
                                    } else {
                                        Color32::from_rgb(220, 226, 236)
                                    }),
                            );
                            if active && self.usync.loaded {
                                ui.label("(loaded)");
                            }
                            if let Some(path) = &engine.unitsync_path {
                                if ui.small_button("Load UnitSync").on_hover_text(path).clicked() {
                                    load_path = Some(path.clone());
                                }
                            } else {
                                ui.label(
                                    RichText::new("no libunitsync.so")
                                        .color(Color32::from_rgb(220, 160, 100)),
                                );
                            }
                            ui.label(
                                RichText::new(&engine.directory)
                                    .size(10.0)
                                    .weak(),
                            );
                        });
                    }
                });
            if let Some(path) = load_path {
                if let Some(engine) = self
                    .usync
                    .engines
                    .iter()
                    .find(|e| e.unitsync_path.as_deref() == Some(path.as_str()))
                {
                    self.usync.active_engine_dir = Some(engine.directory.clone());
                }
                self.usync.auto_load_unitsync = false;
                self.load_unitsync(path);
            }
        }
        ui.separator();

        // Maps & games side by side.
        let avail_h = ui.available_height();
        let half_w = (ui.available_width() * 0.5 - 8.0).max(200.0);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(half_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Maps ({})", self.usync.maps.len())).strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut self.usync.map_filter)
                                .desired_width(140.0)
                                .hint_text("filter maps"),
                        );
                    });
                    let filter = self.usync.map_filter.to_lowercase();
                    let maps = &self.usync.maps;
                    let mut pick: Option<String> = None;
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .id_salt("usync_maps_scroll")
                        .show(ui, |ui| {
                            if maps.is_empty() {
                                ui.label(
                                    RichText::new("(no maps loaded)")
                                        .italics()
                                        .color(Color32::from_rgb(130, 140, 160)),
                                );
                            }
                            for m in maps.iter() {
                                if !filter.is_empty() && !m.name.to_lowercase().contains(&filter) {
                                    continue;
                                }
                                let selected = self
                                    .usync
                                    .selected_map
                                    .as_ref()
                                    .is_some_and(|s| s.name == m.name);
                                let label = format!("{}  [{}]", m.name, m.checksum as i32);
                                if ui.selectable_label(selected, RichText::new(label).size(12.0)).clicked() {
                                    pick = Some(m.name.clone());
                                }
                            }
                        });
                    if let Some(name) = pick {
                        self.unitsync.map_info(name);
                    }
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                egui::vec2(half_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Games ({})", self.usync.games.len())).strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut self.usync.game_filter)
                                .desired_width(140.0)
                                .hint_text("filter games"),
                        );
                    });
                    let filter = self.usync.game_filter.to_lowercase();
                    let games = &self.usync.games;
                    let mut pick: Option<String> = None;
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .id_salt("usync_games_scroll")
                        .show(ui, |ui| {
                            if games.is_empty() {
                                ui.label(
                                    RichText::new("(no games loaded)")
                                        .italics()
                                        .color(Color32::from_rgb(130, 140, 160)),
                                );
                            }
                            for g in games.iter() {
                                if !filter.is_empty()
                                    && !g.name.to_lowercase().contains(&filter)
                                    && !g.short_name.to_lowercase().contains(&filter)
                                {
                                    continue;
                                }
                                let selected = self
                                    .usync
                                    .selected_game
                                    .as_ref()
                                    .is_some_and(|s| s.name == g.name);
                                let label = format!(
                                    "{}{} [{}] ({})",
                                    g.name,
                                    if g.version.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" v{}", g.version)
                                    },
                                    g.short_name,
                                    g.checksum as i32
                                );
                                if ui.selectable_label(selected, RichText::new(label).size(12.0)).clicked() {
                                    pick = Some(g.name.clone());
                                }
                            }
                        });
                    if let Some(name) = pick {
                        self.unitsync.game_info(name);
                    }
                },
            );
        });

        // Details
        if self.usync.selected_map.is_some() || self.usync.selected_game.is_some() {
            ui.separator();
            ui.horizontal_top(|ui| {
                if let Some(m) = self.usync.selected_map.clone() {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("Map: {}", m.name)).strong());
                        ui.label(format!(
                            "Archive: {} | Checksum: {} | {}x{} | Start positions: {}",
                            m.archive, m.checksum as i32, m.width, m.height, m.start_position_count
                        ));
                        ui.label(format!(
                            "Author: {} | Max metal: {:.2} | Tidal: {} | Wind: {}-{} | Gravity: {}",
                            m.author, m.max_metal, m.tidal_strength, m.min_wind, m.max_wind, m.gravity
                        ));
                        if !m.description.is_empty() {
                            ui.label(RichText::new(&m.description).italics().size(11.0));
                        }
                    });
                }
                if let Some(g) = self.usync.selected_game.clone() {
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("Game: {}", g.name)).strong());
                        ui.label(format!(
                            "Short name: {} | Version: {} | Archive: {} | Checksum: {}",
                            g.short_name, g.version, g.archive, g.checksum as i32
                        ));
                        if !g.info.is_empty() {
                            egui::ScrollArea::vertical()
                                .max_height(70.0)
                                .id_salt("game_info_scroll")
                                .show(ui, |ui| {
                                    for (k, v) in &g.info {
                                        if k == "description" {
                                            continue;
                                        }
                                        ui.label(RichText::new(format!("{k} = {v}")).size(10.0).monospace());
                                    }
                                });
                        }
                    });
                }
            });
        }
    }
}
