// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local content browsers: installed maps (minimaps, start positions, metal,
//! wind) and installed games (unit definitions with icons, health, DPS and
//! builders), plus a single-player launcher that starts Spring directly.

use std::path::PathBuf;

use crossbeam_channel::unbounded;
use egui::{Color32, RichText};
use lobby_core::{build_local_script, spawn_detached, write_script, LaunchSpec};
use lobby_downloader::replays::ReplayInfo;

use crate::app::{LocalTab, LobbyApp};

const CARD_W: f32 = 210.0;
const CARD_IMG: f32 = 190.0;

fn normalize_start(
    info: &lobby_unitsync::MapInfo,
    p: (f32, f32),
) -> (f32, f32) {
    // Start positions are either 0..200 (map fractions) or world units.
    let max = p.0.max(p.1);
    if max <= 200.0 {
        (p.0 / 200.0, p.1 / 200.0)
    } else {
        let w = info.width.max(1) as f32;
        let h = info.height.max(1) as f32;
        (p.0 / w, p.1 / h)
    }
}

impl LobbyApp {
    /// Ask the unitsync worker for the selected map's detailed info.
    fn request_map_info(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || !self.usync.loaded {
            return;
        }
        if self.local.map_infos.contains_key(&crate::app::map_key(name)) {
            return;
        }
        self.unitsync.map_info(name);
    }

    /// Start loading unit-browser data for the selected game (cached on disk
    /// per game checksum; progress events drive the progress bar).
    fn request_units(&mut self) {
        if !self.usync.loaded {
            return;
        }
        let game = self.local.game.trim().to_string();
        if game.is_empty() {
            return;
        }
        if self.local.units_game == game && (!self.local.units.is_empty() || self.local.units_loading)
        {
            return;
        }
        let cache_dir = std::path::Path::new(&self.downloads.root)
            .join("cache")
            .to_string_lossy()
            .into_owned();
        self.local.units_loading = true;
        self.local.unit_progress = Some((0, 0));
        self.local.units_game = game;
        self.unitsync.unit_browser(self.local.game.clone(), cache_dir);
    }

    fn unit_icon_texture(&self, name: &str) -> Option<egui::TextureHandle> {
        self.local.unit_icons.get(name).cloned()
    }

    pub fn local_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Single Player & Local Content");
        ui.label(
            RichText::new(
                "Browse installed maps and games, then launch Spring directly without a lobby.",
            )
            .weak(),
        );
        ui.add_space(4.0);

        // ----- Launch row -----
        ui.horizontal_wrapped(|ui| {
            ui.label("Game:");
            let games = &self.usync.games;
            let current = self.local.game.clone();
            egui::ComboBox::from_id_salt("local_game_combo")
                .selected_text(if current.is_empty() {
                    "(select)".to_string()
                } else {
                    current.clone()
                })
                .width(280.0)
                .show_ui(ui, |ui| {
                    for g in games.iter().take(200) {
                        let label = format!("{} {}", g.name, g.version);
                        if ui
                            .selectable_label(self.local.game == g.name, label)
                            .clicked()
                        {
                            self.local.game = g.name.clone();
                            self.local.unit_selected = None;
                        }
                    }
                });
            ui.label("Engine:");
            let engines = &self.usync.engines;
            egui::ComboBox::from_id_salt("local_engine_combo")
                .selected_text(if self.local.engine.is_empty() {
                    engines.first().map(|e| e.version.clone()).unwrap_or_else(|| "(none)".into())
                } else {
                    self.local.engine.clone()
                })
                .width(160.0)
                .show_ui(ui, |ui| {
                    for e in engines.iter() {
                        if ui
                            .selectable_label(self.local.engine == e.version, e.label())
                            .clicked()
                        {
                            self.local.engine = e.version.clone();
                        }
                    }
                });
            if ui
                .add_enabled(
                    !self.local.map_selected.is_none() && !self.local.game.is_empty(),
                    egui::Button::new(RichText::new("Launch local game").strong()),
                )
                .on_hover_text("Start Spring with the selected map and game (no lobby)")
                .clicked()
            {
                self.launch_local();
            }
            if let Some(pid) = self.game_pid {
                ui.label(RichText::new(format!("game running (pid {pid})")).color(Color32::from_rgb(120, 210, 140)));
            }
        });
        if !self.usync.loaded {
            ui.colored_label(
                Color32::from_rgb(240, 170, 70),
                "Game data not loaded: load an engine in Maps & Games to browse maps/units.",
            );
        }
        ui.add_space(4.0);

        // ----- Tabs -----
        ui.horizontal(|ui| {
            for (tab, label) in [
                (LocalTab::Maps, "Maps"),
                (LocalTab::Games, "Games"),
                (LocalTab::Replays, "Replays"),
            ] {
                if ui
                    .add(egui::Button::selectable(self.local.tab == tab, label))
                    .clicked()
                {
                    self.local.tab = tab;
                }
            }
        });
        ui.separator();

        match self.local.tab {
            LocalTab::Maps => self.local_maps_tab(ui),
            LocalTab::Games => self.local_games_tab(ui),
            LocalTab::Replays => self.local_replays_tab(ui),
        }
    }

    fn local_maps_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.local.map_filter)
                    .desired_width(220.0)
                    .hint_text("filter maps"),
            );
            let maps: Vec<String> = self
                .usync
                .maps
                .iter()
                .map(|m| m.name.clone())
                .filter(|m| {
                    self.local.map_filter.is_empty()
                        || m.to_lowercase().contains(&self.local.map_filter.to_lowercase())
                })
                .collect();
            ui.label(format!("{} maps", maps.len()));
        });
        ui.add_space(4.0);

        // Request previews + info for visible maps.
        for m in self.local_maps_visible(60) {
            self.request_map_preview(&m);
        }
        if let Some(sel) = self.local.map_selected.clone() {
            self.request_map_info(&sel);
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("local_maps_scroll")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for m in self.local_maps_visible(400) {
                        self.local_map_card(ui, &m);
                    }
                });
            });

        if let Some(sel) = self.local.map_selected.clone() {
            ui.add_space(6.0);
            ui.separator();
            self.local_map_detail(ui, &sel);
        }
    }

    fn local_maps_visible(&self, cap: usize) -> Vec<String> {
        let filter = self.local.map_filter.to_lowercase();
        self.usync
            .maps
            .iter()
            .map(|m| m.name.clone())
            .filter(|m| filter.is_empty() || m.to_lowercase().contains(&filter))
            .take(cap)
            .collect()
    }

    fn local_map_card(&mut self, ui: &mut egui::Ui, name: &str) {
        let selected = self.local.map_selected.as_deref() == Some(name);
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(CARD_W, CARD_IMG + 40.0),
            egui::Sense::click(),
        );
        let painter = ui.painter_at(rect);
        let bg = if selected {
            Color32::from_rgb(39, 55, 78)
        } else {
            Color32::from_rgb(22, 27, 37)
        };
        painter.rect(
            rect,
            5.0,
            bg,
            egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
            egui::StrokeKind::Inside,
        );
        let img_rect = egui::Rect::from_min_size(rect.min + egui::vec2(10.0, 10.0), egui::vec2(CARD_IMG - 20.0, CARD_IMG - 20.0));
        if let Some(tex) = self.map_preview(name).cloned() {
            let inner = crate::util::fit_aspect_rect(img_rect, tex.aspect);
            painter.image(
                tex.texture.id(),
                inner,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            // Start positions overlay.
            let key = crate::app::map_key(name);
            if let Some(info) = self.local.map_infos.get(&key) {
                for p in &info.start_positions {
                    let (nx, ny) = normalize_start(info, *p);
                    let pos = egui::pos2(
                        inner.left() + nx * inner.width(),
                        inner.top() + ny * inner.height(),
                    );
                    painter.circle_filled(pos, 3.0, Color32::from_rgba_unmultiplied(255, 220, 60, 220));
                }
            }
        } else {
            painter.text(
                img_rect.center(),
                egui::Align2::CENTER_CENTER,
                "loading…",
                egui::FontId::proportional(11.0),
                Color32::from_rgb(140, 150, 170),
            );
        }
        let key = crate::app::map_key(name);
        let info = self.local.map_infos.get(&key);
        let size = info
            .map(|i| format!("{}×{}", i.width, i.height))
            .unwrap_or_default();
        painter.text(
            egui::pos2(rect.left() + 8.0, rect.top() + CARD_IMG + 2.0),
            egui::Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(11.0),
            Color32::from_rgb(220, 226, 236),
        );
        painter.text(
            egui::pos2(rect.left() + 8.0, rect.top() + CARD_IMG + 18.0),
            egui::Align2::LEFT_TOP,
            size,
            egui::FontId::proportional(10.0),
            Color32::from_rgb(150, 165, 190),
        );
        if resp.clicked() {
            self.local.map_selected = Some(name.to_string());
            self.request_map_info(name);
        }
    }

    fn local_map_detail(&mut self, ui: &mut egui::Ui, name: &str) {
        ui.horizontal_top(|ui| {
            let tex = self.map_preview(name).cloned();
            let (preview_rect, _) = ui.allocate_exact_size(egui::vec2(260.0, 260.0), egui::Sense::hover());
            let painter = ui.painter_at(preview_rect);
            painter.rect(
                preview_rect,
                5.0,
                Color32::from_rgb(12, 16, 24),
                egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
                egui::StrokeKind::Inside,
            );
            if let Some(tex) = &tex {
                let inner = crate::util::fit_aspect_rect(preview_rect, tex.aspect);
                painter.image(
                    tex.texture.id(),
                    inner,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                let key = crate::app::map_key(name);
                if let Some(info) = self.local.map_infos.get(&key) {
                    for p in &info.start_positions {
                        let (nx, ny) = normalize_start(info, *p);
                        let pos = egui::pos2(
                            inner.left() + nx * inner.width(),
                            inner.top() + ny * inner.height(),
                        );
                        painter.circle_filled(pos, 4.0, Color32::from_rgba_unmultiplied(255, 220, 60, 220));
                    }
                }
            }
            ui.add_space(10.0);
            // Metal layer.
            self.request_map_layer(name, "metal");
            let metal = self.map_layer_texture(name, "metal").cloned();
            let (metal_rect, _) = ui.allocate_exact_size(egui::vec2(140.0, 140.0), egui::Sense::hover());
            let mp = ui.painter_at(metal_rect);
            mp.rect(
                metal_rect,
                4.0,
                Color32::from_rgb(12, 16, 24),
                egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
                egui::StrokeKind::Inside,
            );
            if let Some(m) = &metal {
                mp.image(
                    m.texture.id(),
                    metal_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(name).strong());
                let key = crate::app::map_key(name);
                if let Some(info) = self.local.map_infos.get(&key) {
                    ui.label(format!("Size: {}×{}", info.width, info.height));
                    ui.label(format!("Max metal: {}", info.max_metal));
                    ui.label(format!(
                        "Wind: {}..{}",
                        info.min_wind, info.max_wind
                    ));
                    ui.label(format!("Gravity: {}", info.gravity));
                    ui.label(format!("Tidal: {}", info.tidal_strength));
                    if !info.author.is_empty() {
                        ui.label(format!("Author: {}", info.author));
                    }
                    if !info.description.is_empty() {
                        ui.label(RichText::new(&info.description).weak());
                    }
                } else {
                    ui.label(RichText::new("loading map info…").weak());
                }
            });
        });
    }

    fn local_games_tab(&mut self, ui: &mut egui::Ui) {
        self.request_units();
        if self.local.units_loading {
            let (done, total) = self.local.unit_progress.unwrap_or((0, 0));
            let frac = if total > 0 {
                done as f32 / total as f32
            } else {
                0.0
            };
            ui.horizontal(|ui| {
                ui.spinner();
                let label = if total > 0 {
                    format!("Loading units {}… {}", done, total)
                } else {
                    "Loading units…".to_string()
                };
                ui.label(label);
                ui.add(egui::ProgressBar::new(frac).desired_width(220.0));
            });
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.local.unit_filter)
                    .desired_width(220.0)
                    .hint_text("filter units"),
            );
            ui.label(format!("{} units", self.local.units.len()));
        });
        ui.add_space(4.0);

        let filter = self.local.unit_filter.to_lowercase();
        let units: Vec<usize> = self
            .local
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| filter.is_empty() || u.human.to_lowercase().contains(&filter) || u.name.contains(&filter))
            .map(|(i, _)| i)
            .collect();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("local_units_scroll")
            .show(ui, |ui| {
                egui::Grid::new("local_units_grid")
                    .num_columns(6)
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for h in ["", "Unit", "Health", "DPS", "Built by", "Category"] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for i in units.iter().take(500) {
                            let u = &self.local.units[*i];
                            let selected = self.local.unit_selected.as_deref() == Some(u.name.as_str());
                            if let Some(icon) = self.unit_icon_texture(&u.name) {
                                ui.add(
                                    egui::Image::new(&icon)
                                        .fit_to_exact_size(egui::vec2(24.0, 24.0)),
                                );
                            } else {
                                ui.add_space(24.0);
                            }
                            let label_resp = ui.label(
                                RichText::new(&u.human)
                                    .color(if selected {
                                        Color32::from_rgb(120, 210, 140)
                                    } else {
                                        Color32::from_rgb(220, 226, 236)
                                    }),
                            );
                            ui.label(u.health.round().to_string());
                            ui.label(if u.dps > 0.0 {
                                format!("{:.1}", u.dps)
                            } else {
                                "-".into()
                            });
                            let builders = if u.builders.is_empty() {
                                "-".to_string()
                            } else {
                                u.builders.join(", ")
                            };
                            ui.label(
                                RichText::new(builders).size(10.0),
                            )
                            .on_hover_text(&u.builders.join("\n"));
                            ui.label(RichText::new(&u.category).size(10.0).weak());
                            if label_resp.clicked() {
                                self.local.unit_selected = Some(u.name.clone());
                            }
                            ui.end_row();
                        }
                    });
            });

        if let Some(sel) = self.local.unit_selected.clone() {
            ui.add_space(6.0);
            ui.separator();
            if let Some(u) = self.local.units.iter().find(|u| u.name == sel) {
                ui.horizontal_top(|ui| {
                    if let Some(icon) = self.unit_icon_texture(&u.name) {
                        ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(64.0, 64.0)));
                    }
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&u.human).strong().size(15.0));
                        ui.label(format!("Internal name: {}", u.name));
                        ui.label(format!("Health: {}", u.health.round()));
                        ui.label(if u.dps > 0.0 {
                            format!("DPS: {:.1}", u.dps)
                        } else {
                            "DPS: -".to_string()
                        });
                        ui.label(format!(
                            "Cost: {} energy / {} metal ({} ticks)",
                            u.build_energy.round(),
                            u.build_metal.round(),
                            u.build_time.round()
                        ));
                        ui.label(format!("Footprint: {}×{}", u.footprintx, u.footprintz));
                        if u.builder {
                            ui.label("Can build other units.");
                        }
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Weapons").strong());
                        if u.weapons.is_empty() {
                            ui.label(RichText::new("none").weak());
                        }
                        for w in &u.weapons {
                            ui.label(format!(
                                "{}: {} dmg / {} s",
                                w.name, w.damage, w.reloadtime
                            ));
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new("Built by").strong());
                        ui.label(RichText::new(if u.builders.is_empty() {
                            "none".to_string()
                        } else {
                            u.builders.join(", ")
                        }));
                        ui.add_space(4.0);
                        ui.label(RichText::new("Builds").strong());
                        ui.label(RichText::new(if u.build_options.is_empty() {
                            "none".to_string()
                        } else {
                            u.build_options.join(", ")
                        }));
                    });
                });
            }
        }
    }

    /// Launch Spring directly with the selected map/game (single player).
    pub fn launch_local(&mut self) {
        let map = self.local.map_selected.clone().unwrap_or_default();
        let game = self.local.game.clone();
        if map.is_empty() || game.is_empty() {
            self.show_toast("Pick a map and a game first");
            return;
        }
        let script = match build_local_script(&map, &game, "Player", "0") {
            Ok(s) => s,
            Err(e) => {
                self.show_toast(e);
                return;
            }
        };
        let root = PathBuf::from(&self.downloads.root);
        let script_path = match write_script(&root, &script) {
            Ok(p) => p,
            Err(e) => {
                self.show_toast(format!("Could not write start script: {e}"));
                return;
            }
        };
        let engines = self.usync.engines.clone();
        let engine = engines
            .iter()
            .find(|e| e.version == self.local.engine)
            .or_else(|| engines.first());
        let exe = engine
            .and_then(|e| e.executable_path.clone().or_else(|| e.headless_path.clone()));
        let Some(exe) = exe else {
            self.show_toast("No engine installed; download one first");
            return;
        };
        let spec = LaunchSpec {
            executable: PathBuf::from(exe),
            args: vec![script_path.to_string_lossy().into_owned()],
            working_dir: root.clone(),
            log_file: root.join("rustlobby-spring.log"),
        };
        match spawn_detached(&spec) {
            Ok(game) => {
                let pid = game.child.id();
                self.game_pid = Some(pid);
                self.state
                    .log_console(format!("launched local game pid {pid} ({} {})", spec.executable.display(), map));
                self.show_toast(format!("Local game started (pid {pid})"));
            }
            Err(e) => self.show_toast(format!("Failed to launch: {e}")),
        }
    }


    fn scan_replays(&mut self) {
        if self.local.replays_scanning || self.local.replay_scan_rx.is_some() {
            return;
        }
        let root = PathBuf::from(&self.downloads.root);
        let (tx, rx) = unbounded::<Vec<ReplayInfo>>();
        std::thread::spawn(move || {
            let list = lobby_downloader::replays::list_replays(&root);
            let _ = tx.send(list);
        });
        self.local.replay_scan_rx = Some(rx);
        self.local.replays_scanning = true;
    }

    /// Launch Spring to watch a replay, downloading the engine that recorded
    /// it when it is not installed yet.
    pub fn launch_replay(&mut self, info: &ReplayInfo) {
        let v = info.engine_version.trim();
        if v.is_empty() {
            self.show_toast("Replay does not record an engine version");
            return;
        }
        let engines = self.usync.engines.clone();
        let engine = engines.iter().find(|e| {
            e.version == v || e.version.starts_with(&format!("{v}."))
        });
        let Some(engine) = engine else {
            self.start_engine_download(v.to_string(), false);
            self.show_toast(format!(
                "Engine {v} is not installed; downloading it now — watch the replay again once it finishes"
            ));
            return;
        };
        let exe = engine
            .executable_path
            .clone()
            .or_else(|| engine.headless_path.clone());
        let Some(exe) = exe else {
            self.show_toast("Engine has no spring executable");
            return;
        };
        let root = PathBuf::from(&self.downloads.root);
        let spec = LaunchSpec {
            executable: PathBuf::from(exe),
            args: vec![info.path.clone()],
            working_dir: root.clone(),
            log_file: root.join("rustlobby-replay.log"),
        };
        match spawn_detached(&spec) {
            Ok(game) => {
                let pid = game.child.id();
                self.game_pid = Some(pid);
                self.state
                    .log_console(format!("watching replay pid {pid}: {}", info.name));
                self.show_toast(format!("Watching replay (pid {pid})"));
            }
            Err(e) => self.show_toast(format!("Failed to launch replay: {e}")),
        }
    }

    fn local_replays_tab(&mut self, ui: &mut egui::Ui) {
        self.scan_replays();
        if let Some(rx) = self.local.replay_scan_rx.as_ref() {
            if let Ok(list) = rx.try_recv() {
                self.local.replays = list;
                self.local.replays_scanning = false;
                self.local.replay_scan_rx = None;
            }
        }
        if self.local.replays_scanning {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Scanning replays…");
            });
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Replays ({})", self.local.replays.len())).strong());
            if ui.button("Rescan").clicked() {
                self.local.replay_scan_rx = None;
                self.local.replays_scanning = false;
                self.scan_replays();
            }
        });
        ui.label(
            RichText::new("Replays are read from <game files directory>/demos.").weak(),
        );
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("local_replays_scroll")
            .show(ui, |ui| {
                egui::Grid::new("local_replays_grid")
                    .num_columns(6)
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for h in ["", "Replay", "Date", "Engine", "Map", "Game"] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        let replays = self.local.replays.clone();
                        for r in &replays {
                            if ui.button("Watch").clicked() {
                                let info = r.clone();
                                self.launch_replay(&info);
                            }
                            ui.label(RichText::new(&r.name).strong());
                            let date = chrono::DateTime::from_timestamp(r.unix_time as i64, 0)
                                .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                                .unwrap_or_default();
                            ui.label(date);
                            let installed = self
                                .usync
                                .engines
                                .iter()
                                .any(|e| e.version == r.engine_version);
                            ui.label(
                                RichText::new(&r.engine_version).color(if installed {
                                    Color32::from_rgb(120, 210, 140)
                                } else {
                                    Color32::from_rgb(240, 170, 70)
                                }),
                            );
                            ui.label(&r.map);
                            ui.label(&r.game);
                            ui.end_row();
                        }
                    });
            });
    }

}