// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local content browsers: installed maps (minimaps, start positions, metal,
//! wind) and installed games (unit definitions with icons, health, DPS and
//! builders), plus a single-player launcher that starts Spring directly.

use std::path::PathBuf;

use crossbeam_channel::unbounded;
use egui::{Color32, RichText};
use lobby_core::{
    build_local_script, spawn_detached, write_script, LaunchSpec, LocalBot, BATTLE_COLOR_PALETTE,
};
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
        if name.is_empty() {
            return;
        }
        let key = crate::app::map_key(name);
        // Prefer the on-disk metadata cache (settings dir).
        if let Some(info) = crate::app::map_cache_info(&key) {
            self.local.map_infos.insert(key, info);
            return;
        }
        if !self.usync.loaded {
            return;
        }
        if self.local.map_infos.contains_key(&key) {
            return;
        }
        self.unitsync.map_info(name);
    }

    /// Load a map preview from the on-disk cache when possible, otherwise ask
    /// UnitSync for it.
    fn ensure_map_preview(&mut self, ui: &egui::Ui, name: &str) {
        let key = crate::app::map_key(name);
        if self.map_previews.contains_key(&key) || self.map_preview_failed.contains(&key) {
            return;
        }
        if let Some(bytes) = crate::app::map_cache_png("minimap", &key) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [rgba.width() as usize, rgba.height() as usize],
                    rgba.as_raw(),
                );
                let texture = ui.ctx().load_texture(
                    format!("map_preview_{key}"),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                let aspect = self
                    .local
                    .map_infos
                    .get(&key)
                    .map(|i| {
                        if i.width > 0 && i.height > 0 {
                            i.width as f32 / i.height as f32
                        } else {
                            1.0
                        }
                    })
                    .unwrap_or(1.0);
                self.map_previews
                    .insert(key, crate::app::MapPreviewTex { texture, aspect });
                return;
            }
        }
        // Keep only a small preview queue in flight: fast scrolling past
        // many rows must not queue the worker behind hundreds of map
        // archives. Rows skipped here are requested on a later frame once
        // earlier previews arrive.
        const MAX_PREVIEW_IN_FLIGHT: usize = 8;
        if self.map_preview_pending.len() >= MAX_PREVIEW_IN_FLIGHT {
            return;
        }
        self.request_map_preview(name);
    }

    /// Load the metal layer from cache when possible.
    fn ensure_map_metal(&mut self, ui: &egui::Ui, name: &str) {
        let key = crate::app::map_key(name);
        if self.map_layers.contains_key(&(key.clone(), "metal".to_string())) {
            return;
        }
        if let Some(bytes) = crate::app::map_cache_png("metal", &key) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [rgba.width() as usize, rgba.height() as usize],
                    rgba.as_raw(),
                );
                let texture = ui.ctx().load_texture(
                    format!("map_layer_{key}_metal"),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                let aspect = if rgba.height() > 0 {
                    rgba.width() as f32 / rgba.height() as f32
                } else {
                    1.0
                };
                self.map_layers.insert(
                    (key.clone(), "metal".to_string()),
                    crate::app::MapPreviewTex { texture, aspect },
                );
                return;
            }
        }
        self.request_map_layer(name, "metal");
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
        // One request per selected game: an empty result is still a completed
        // load and must not re-request every frame (that saturates the worker).
        if self.local.units_game == game {
            return;
        }
        let cache_dir = std::path::Path::new(&self.downloads.root)
            .join("cache")
            .to_string_lossy()
            .into_owned();
        let archive = self
            .usync
            .games
            .iter()
            .find(|g| g.name == self.local.game)
            .map(|g| g.archive.clone())
            .unwrap_or_default();
        self.local.units_loading = true;
        self.local.units_error = None;
        self.local.unit_progress = Some((0, 0));
        self.local.units_game = game.clone();
        self.local.units.clear();
        self.local.unit_icons.clear();
        self.local.sides.clear();
        self.local.sides_game = game.clone();
        self.unitsync.list_sides(game);
        self.unitsync
            .unit_browser(self.local.game.clone(), archive, cache_dir);
    }

    /// Ask UnitSync for the skirmish AIs available for the selected game
    /// (engine AI/Skirmish directories plus Lua AIs inside the game archive).
    fn request_skirmish_ais(&mut self) {
        if !self.usync.loaded {
            return;
        }
        let game = self.local.game.trim().to_string();
        if game.is_empty() {
            return;
        }
        if self.local.skirmish_ais_game == game {
            return;
        }
        self.local.skirmish_ais_game = game.clone();
        self.local.skirmish_ais.clear();
        self.local.skirmish_ais_loading = true;
        self.local.skirmish_ais_error = None;
        self.unitsync.list_skirmish_ais(game.clone());
        if self.local.sides_game != game {
            self.local.sides_game = game.clone();
            self.local.sides.clear();
            self.unitsync.list_sides(game);
        }
    }

    fn unit_icon_texture(&self, name: &str) -> Option<egui::TextureHandle> {
        self.local.unit_icons.get(name).cloned()
    }

    fn local_bots_ui(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let ais = self.local.skirmish_ais.clone();
        let sides = self.local.sides.clone();
        let game = self.local.game.clone();
        let loading = self.local.skirmish_ais_loading;
        let error = self.local.skirmish_ais_error.clone();
        let bot_count = self.local.bots.len();
        let ai_count = ais.len();
        let mut add_bot = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Bots ({bot_count})")).strong());
            if loading {
                ui.spinner();
                ui.label("Loading AIs…");
            } else if !self.usync.loaded {
                ui.label(RichText::new("Load game data to list AIs.").weak());
            } else if game.is_empty() {
                ui.label(RichText::new("Select a game to list its AIs.").weak());
            } else if let Some(err) = &error {
                ui.colored_label(
                    Color32::from_rgb(240, 140, 140),
                    format!("Could not list AIs: {err}"),
                );
            } else if ai_count == 0 {
                ui.label(
                    RichText::new("No skirmish AIs found (engine AI/Skirmish or game Lua AI).")
                        .weak(),
                );
            } else {
                ui.label(RichText::new(format!("{ai_count} AI(s) available")).weak());
            }
            if ui
                .add_enabled(ai_count > 0, egui::Button::new("+ Add bot"))
                .on_disabled_hover_text(
                    "Select a game and wait for its skirmish AIs to load before adding a bot",
                )
                .clicked()
            {
                add_bot = true;
            }
            if !self.local.bots.is_empty() {
                if ui
                    .small_button("Clear bots")
                    .on_hover_text("Remove all bots (play without AIs)")
                    .clicked()
                {
                    self.local.bots.clear();
                }
            }
        });
        if add_bot {
            let bots = &self.local.bots;
            let chosen = ais
                .iter()
                .find(|a| a.load_supported)
                .or_else(|| ais.first());
            if let Some(ai) = chosen {
                let next_team = bots
                    .iter()
                    .map(|b| b.team)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1)
                    .min(15);
                let next_ally = bots
                    .iter()
                    .map(|b| b.ally)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1)
                    .min(15);
                let mut n = bots.len() + 1;
                let mut name = format!("AI {n}");
                while bots
                    .iter()
                    .any(|b| b.name.trim().eq_ignore_ascii_case(&name))
                {
                    n += 1;
                    name = format!("AI {n}");
                }
                let mut bot = LocalBot::new(
                    name,
                    ai.short_name.clone(),
                    ai.version.clone(),
                    next_team,
                    next_ally,
                );
                bot.team_color =
                    BATTLE_COLOR_PALETTE[(bots.len() + 1) % BATTLE_COLOR_PALETTE.len()];
                bot.side = if sides.len() > 1 {
                    (bots.len() + 1) as u8 % sides.len() as u8
                } else {
                    0
                };
                self.local.bots.push(bot);
            }
        }
        let mut remove: Option<usize> = None;
        for (idx, bot) in self.local.bots.iter_mut().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Name");
                ui.add(
                    egui::TextEdit::singleline(&mut bot.name)
                        .desired_width(105.0)
                        .hint_text("bot name"),
                );
                ui.label("AI");
                let current_ai = ais
                    .iter()
                    .find(|a| {
                        a.short_name.eq_ignore_ascii_case(bot.ai_name.trim())
                            && a.version == bot.ai_version
                    })
                    .map(|a| a.label())
                    .unwrap_or_else(|| {
                        if bot.ai_version.trim().is_empty() {
                            bot.ai_name.clone()
                        } else {
                            format!("{} ({})", bot.ai_name, bot.ai_version)
                        }
                    });
                egui::ComboBox::from_id_salt(format!("local_bot_ai_{idx}"))
                    .selected_text(current_ai)
                    .width(165.0)
                    .show_ui(ui, |ui| {
                        for ai in &ais {
                            let selected = ai.short_name.eq_ignore_ascii_case(bot.ai_name.trim())
                                && ai.version == bot.ai_version;
                            let mut resp = ui.selectable_label(selected, ai.label());
                            if !ai.description.trim().is_empty() {
                                resp = resp.on_hover_text(&ai.description);
                            }
                            if resp.clicked() {
                                bot.ai_name = ai.short_name.clone();
                                bot.ai_version = ai.version.clone();
                            }
                        }
                    });
                ui.label("Team");
                ui.add(egui::DragValue::new(&mut bot.team).range(0..=15));
                ui.label("Ally");
                ui.add(egui::DragValue::new(&mut bot.ally).range(0..=15));
                ui.label("Side");
                if sides.is_empty() {
                    ui.add(egui::DragValue::new(&mut bot.side).range(0..=15));
                } else {
                    let side_label = sides
                        .get(bot.side as usize)
                        .cloned()
                        .unwrap_or_else(|| bot.side.to_string());
                    egui::ComboBox::from_id_salt(format!("local_bot_side_{idx}"))
                        .selected_text(side_label)
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for (i, name) in sides.iter().enumerate() {
                                let sel = bot.side as usize == i;
                                if ui.selectable_label(sel, name).clicked() {
                                    bot.side = i.min(255) as u8;
                                }
                            }
                        });
                }
                if ui
                    .add(
                        egui::Button::new("")
                            .fill(crate::util::color_from_spring(bot.team_color))
                            .min_size(egui::vec2(24.0, 18.0)),
                    )
                    .on_hover_text("Team color (click to cycle)")
                    .clicked()
                {
                    let palette_idx = BATTLE_COLOR_PALETTE
                        .iter()
                        .position(|c| *c == bot.team_color)
                        .map(|i| (i + 1) % BATTLE_COLOR_PALETTE.len())
                        .unwrap_or(0);
                    bot.team_color = BATTLE_COLOR_PALETTE[palette_idx];
                }
                ui.add(
                    egui::DragValue::new(&mut bot.handicap)
                        .range(0..=100)
                        .prefix("handicap ")
                        .suffix("%"),
                );
                if ui.small_button("Remove").clicked() {
                    remove = Some(idx);
                }
            });
        }
        if let Some(i) = remove {
            if i < self.local.bots.len() {
                self.local.bots.remove(i);
            }
        }
        if bot_count == 0 {
            ui.label(
                RichText::new(
                    "No bots: the game will start as a one-player sandbox. Use \"+ Add bot\" to add skirmish AIs.",
                )
                .weak(),
            );
        }
    }

    pub fn local_view(&mut self, ui: &mut egui::Ui) {
        self.request_skirmish_ais();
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
                            if self.local.game != g.name {
                                self.local.game = g.name.clone();
                                self.local.unit_selected = None;
                                self.local.bots.clear();
                                self.local.skirmish_ais.clear();
                                self.local.skirmish_ais_game.clear();
                                self.local.skirmish_ais_loading = false;
                                self.local.skirmish_ais_error = None;
                                self.local.sides.clear();
                                self.local.sides_game.clear();
                            }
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
        self.local_bots_ui(ui);
        ui.add_space(4.0);

        // ----- Tabs -----
        ui.horizontal(|ui| {
            for (tab, label) in [
                (LocalTab::Maps, "Maps"),
                (LocalTab::Games, "Games"),
                (LocalTab::Replays, "Replays"),
                (LocalTab::TechTree, "Tech tree"),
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
            LocalTab::TechTree => self.local_tech_tree_tab(ui),
        }
    }

    fn local_maps_tab(&mut self, ui: &mut egui::Ui) {
        let maps: Vec<String> = {
            let filter = self.local.map_filter.to_lowercase();
            self.usync
                .maps
                .iter()
                .map(|m| m.name.clone())
                .filter(|m| filter.is_empty() || m.to_lowercase().contains(&filter))
                .collect()
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.local.map_filter)
                    .desired_width(220.0)
                    .hint_text("filter maps"),
            );
            ui.label(format!("{} maps", maps.len()));
        });
        ui.add_space(4.0);

        if let Some(sel) = self.local.map_selected.clone() {
            self.request_map_info(&sel);
        }

        if maps.is_empty() {
            ui.label(RichText::new("No maps match the filter.").weak());
        } else {
            // Virtualized card grid: only lay out rows in the viewport and
            // request previews for visible rows (plus a small prefetch).
            // This also avoids the old hard 400-map cap hiding maps.
            let avail_w = ui.available_width().max(CARD_W);
            let spacing = ui.spacing().item_spacing.x;
            let cols = (((avail_w + spacing) / (CARD_W + spacing)).floor() as usize).max(1);
            let total_rows = maps.len().div_ceil(cols);
            let row_h = CARD_IMG + 40.0 + ui.spacing().item_spacing.y;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("local_maps_scroll")
                .show_rows(ui, row_h, total_rows, |ui, row_range| {
                    let prefetch_end = (row_range.end + 1).min(total_rows);
                    for row in row_range.start..prefetch_end {
                        let start = row * cols;
                        let end = ((row + 1) * cols).min(maps.len());
                        for name in &maps[start..end] {
                            self.ensure_map_preview(ui, name);
                        }
                    }
                    for row in row_range {
                        let start = row * cols;
                        let end = ((row + 1) * cols).min(maps.len());
                        ui.horizontal(|ui| {
                            for name in &maps[start..end] {
                                self.local_map_card(ui, name);
                            }
                        });
                    }
                });
        }

        if let Some(sel) = self.local.map_selected.clone() {
            ui.add_space(6.0);
            ui.separator();
            self.local_map_detail(ui, &sel);
        }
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
            let placeholder = if self.map_preview_failed_for(name) {
                "no preview"
            } else {
                "loading…"
            };
            painter.text(
                img_rect.center(),
                egui::Align2::CENTER_CENTER,
                placeholder,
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
            self.ensure_map_metal(ui, name);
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
        if let Some(err) = self.local.units_error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(
                    Color32::from_rgb(240, 140, 140),
                    format!("Could not load units: {err}"),
                );
                if ui.button("Retry").clicked() {
                    self.local.units_game.clear();
                    self.local.units_error = None;
                }
            });
        }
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

        // Selected unit (owned clone) for the right-hand detail panel.
        let sel: Option<String> = self.local.unit_selected.clone();
        let sel_unit: Option<lobby_unitsync::UnitInfo> = sel
            .as_deref()
            .and_then(|s| self.local.units.iter().find(|u| u.name == s).cloned());
        if let Some(u) = &sel_unit {
            if self.local.model_unit.as_deref() != Some(u.name.as_str())
                && self.local.model.is_none()
            {
                crate::app::start_unit_model(self, &u.name);
            }
        }

        // Two columns: unit grid on the left, detail + 3D preview on the
        // right. Allocate explicitly (egui::Panel would draw on top).
        let avail_w = ui.available_width();
        let row_h = ui.available_height();
        if avail_w >= 900.0 {
            // Two columns: unit grid left, detail + 3D preview right.
            let gap = ui.spacing().item_spacing.x;
            let panel_w = 330.0f32.clamp(240.0, (avail_w - 340.0 - gap).max(240.0));
            let grid_w = (avail_w - panel_w - gap).max(160.0);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(grid_w, row_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        self.local_units_grid(ui, &units, true);
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(panel_w, row_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .id_salt("unit_detail_scroll")
                            .show(ui, |ui| {
                                self.local_unit_detail(ui, sel_unit.as_ref());
                            });
                    },
                );
            });
        } else {
            // Narrow window: full-width grid only.
            self.local_units_grid(ui, &units, false);
        }
    }

    /// Unit grid grouped by side/faction with section headers.
    fn local_units_grid(&mut self, ui: &mut egui::Ui, units: &[usize], show_category: bool) {
        // Group units by side/faction (from the game's sides), fallback group.
        let sides = self.local.sides.clone();
        let mut groups: Vec<(String, Vec<usize>)> =
            sides.iter().map(|n| (n.clone(), Vec::new())).collect();
        groups.push(("General".to_string(), Vec::new()));
        for &i in units {
            let u = &self.local.units[i];
            let side = unit_side(u, &sides);
            if let Some(g) = groups.iter_mut().find(|(n, _)| *n == side) {
                g.1.push(i);
            } else {
                groups.last_mut().unwrap().1.push(i);
            }
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("local_units_scroll")
            .show(ui, |ui| {
                let cols = if show_category { 6 } else { 5 };
                egui::Grid::new("local_units_grid")
                    .num_columns(cols)
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        let mut headers = vec!["", "Unit", "Health", "DPS", "Built by"];
                        if show_category {
                            headers.push("Category");
                        }
                        for h in headers {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for (side_name, idxs) in &groups {
                            if idxs.is_empty() {
                                continue;
                            }
                            ui.label(
                                RichText::new(format!("\u{2014} {side_name} ({} )", idxs.len()))
                                    .strong()
                                    .color(Color32::from_rgb(150, 170, 200)),
                            );
                            ui.end_row();
                            for &i in idxs.iter().take(500) {
                                let u = &self.local.units[i];
                                let selected = self
                                    .local
                                    .unit_selected
                                    .as_deref()
                                    == Some(u.name.as_str());
                                if let Some(icon) = self.unit_icon_texture(&u.name) {
                                    ui.add(
                                        egui::Image::new(&icon)
                                            .fit_to_exact_size(egui::vec2(24.0, 24.0)),
                                    );
                                } else {
                                    ui.allocate_exact_size(
                                        egui::vec2(24.0, 24.0),
                                        egui::Sense::hover(),
                                    );
                                }
                                let label_resp = ui.label(
                                    RichText::new(&u.human).color(if selected {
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
                                    ellipsize(&u.builders.join(", "), 26)
                                };
                                ui.label(RichText::new(builders).size(10.0))
                                    .on_hover_text(&u.builders.join("\n"));
                                if show_category {
                                    ui.label(
                                        RichText::new(ellipsize(&u.category, 22))
                                            .size(10.0)
                                            .weak(),
                                    )
                                    .on_hover_text(&u.category);
                                }
                                if label_resp.clicked() {
                                    let uname = u.name.clone();
                                    self.local.unit_selected = Some(uname.clone());
                                    crate::app::start_unit_model(self, &uname);
                                }
                                ui.end_row();
                            }
                        }
                    });
            });
    }

    /// Right-hand unit detail panel: stats, 3D model preview, weapons,
    /// builders and build options.
    fn local_unit_detail(
        &mut self,
        ui: &mut egui::Ui,
        u: Option<&lobby_unitsync::UnitInfo>,
    ) {
        let Some(u) = u else {
            ui.label(
                RichText::new("Select a unit to see its stats and a 3D preview.")
                    .weak(),
            );
            return;
        };
        ui.heading(RichText::new(&u.human).strong());
        ui.label(RichText::new(&u.name).weak());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if let Some(icon) = self.unit_icon_texture(&u.name) {
                ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(32.0, 32.0)));
            }
            ui.vertical(|ui| {
                ui.label(format!("Health: {}", u.health.round()));
                ui.label(if u.dps > 0.0 {
                    format!("DPS: {:.1}", u.dps)
                } else {
                    "DPS: -".to_string()
                });
                ui.label(format!(
                    "Cost: {}E / {}M",
                    u.build_energy.round(),
                    u.build_metal.round()
                ));
            });
        });
        ui.add_space(6.0);
        // 3D model preview (3DO/DAE): drag to rotate, wheel to zoom.
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(120.0), 260.0),
            egui::Sense::drag(),
        );
        if resp.dragged() {
            let d = resp.drag_delta();
            self.local.model_yaw += d.x * 0.01;
            self.local.model_pitch =
                (self.local.model_pitch + d.y * 0.01).clamp(-1.4, 1.4);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                self.local.model_zoom =
                    (self.local.model_zoom * (1.0 + scroll * 0.0015)).clamp(0.3, 4.0);
            }
        }
        let painter = ui.painter_at(rect);
        painter.rect(
            rect,
            5.0,
            Color32::from_rgb(12, 16, 24),
            egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
            egui::StrokeKind::Inside,
        );
        if let Some(mesh) = &self.local.model {
            crate::model_view::draw_mesh(
                &painter,
                rect,
                mesh,
                self.local.model_atlas.as_ref(),
                self.local.model_yaw,
                self.local.model_pitch,
                self.local.model_zoom,
            );
        } else if self.local.model_loading {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading 3D model…",
                egui::FontId::proportional(11.0),
                Color32::from_rgb(150, 165, 190),
            );
        } else if let Some(err) = &self.local.model_error {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                err,
                egui::FontId::proportional(10.0),
                Color32::from_rgb(240, 140, 140),
            );
        }
        ui.add_space(6.0);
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
    }

    fn scan_replays(&mut self) {
        if self.local.replays_scanning || self.local.replay_scan_rx.is_some() {
            return;
        }
        let root = PathBuf::from(&self.downloads.root);
        let wake = self.wake.clone();
        let (tx, rx) = unbounded::<Vec<ReplayInfo>>();
        std::thread::spawn(move || {
            let list = lobby_downloader::replays::list_replays(&root);
            let _ = tx.send(list);
            wake();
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

    pub fn launch_local(&mut self) {
        let map = self.local.map_selected.clone().unwrap_or_default();
        let game = self.local.game.clone();
        if map.is_empty() || game.is_empty() {
            self.show_toast("Pick a map and a game first");
            return;
        }
        let sides = self.local.sides.clone();
        let bots = self.local.bots.clone();
        let script = match build_local_script(&map, &game, "Player", "0", &sides, &bots) {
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


    /// Tech tree canvas: builder/morph graph with pan (drag), zoom (wheel)
    /// and hover tooltips.
    fn local_tech_tree_tab(&mut self, ui: &mut egui::Ui) {
        // The tech tree reuses the unit list loaded for the Games tab.
        self.request_units();
        if self.local.units.is_empty() {
            ui.label(
                RichText::new(
                    "Load a game in the Games tab first; the tech tree is built from \
                     its unit definitions (build options and morphs).",
                )
                .weak(),
            );
            return;
        }
        // ----- faction tabs -----
        let sides = self.local.sides.clone();
        // Faction buckets: the game's sides plus an "Other" bucket for units
        // that match none of them (third-party mods, misc units).
        let mut factions: Vec<String> = if sides.is_empty() {
            vec!["All".to_string()]
        } else {
            sides.clone()
        };
        let all: Vec<lobby_unitsync::UnitInfo> = self.local.units.clone();
        let mut other = 0usize;
        for u in &all {
            if !sides.is_empty() && unit_side(u, &sides) == "General" {
                other += 1;
            }
        }
        if other > 0 {
            factions.push("Other".to_string());
        }
        // Keep the selection valid; switching factions resets the view.
        let selected = if factions.contains(&self.local.tech_faction) {
            self.local.tech_faction.clone()
        } else {
            factions[0].clone()
        };
        let mut new_faction: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Faction:").strong());
            for f in &factions {
                let count = if f == "Other" {
                    other
                } else if f == "All" {
                    all.len()
                } else {
                    all.iter().filter(|u| unit_side(u, &sides) == f.as_str()).count()
                };
                let label = format!("{f} ({count})");
                if ui
                    .selectable_label(selected == *f, label)
                    .on_hover_text(format!("Show only the {f} tech tree"))
                    .clicked()
                    && selected != *f
                {
                    new_faction = Some(f.clone());
                }
            }
        });
        ui.add_space(2.0);
        if let Some(f) = new_faction {
            self.local.tech_faction = f;
            self.local.tech_hover = None;
            self.local.tech_fitted = false;
            // Early return; next frame redraws with the new selection.
            return;
        }
        if self.local.tech_faction.is_empty() {
            self.local.tech_faction = selected.clone();
        }

        // ----- graph layout (filtered to the selected faction) -----
        let units: Vec<lobby_unitsync::UnitInfo> = if selected == "All" {
            all.clone()
        } else {
            all.iter()
                .filter(|u| {
                    if selected == "Other" {
                        sides.is_empty() || unit_side(u, &sides) == "General"
                    } else {
                        unit_side(u, &sides) == selected.as_str()
                    }
                })
                .cloned()
                .collect()
        };
        let index: std::collections::HashMap<String, usize> = units
            .iter()
            .enumerate()
            .map(|(i, u)| (u.name.clone(), i))
            .collect();
        // edges: (from, to, morph?)
        let mut edges: Vec<(usize, usize, bool)> = Vec::new();
        for (i, u) in units.iter().enumerate() {
            for b in &u.build_options {
                if let Some(&j) = index.get(b) {
                    edges.push((i, j, false));
                }
            }
            for m in &u.morphs {
                if let Some(&j) = index.get(m) {
                    edges.push((i, j, true));
                }
            }
        }
        // depth: root (no builders/morph-in) = 0; relax until stable.
        let mut depth = vec![0usize; units.len()];
        for _ in 0..8 {
            let mut changed = false;
            for (a, b, _) in &edges {
                if depth[*b] < depth[*a] + 1 {
                    depth[*b] = depth[*a] + 1;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let max_depth = depth.iter().copied().max().unwrap_or(0);
        let mut cols: Vec<Vec<usize>> = vec![Vec::new(); max_depth + 1];
        for (i, d) in depth.iter().enumerate() {
            cols[*d].push(i);
        }
        for col in cols.iter_mut() {
            col.sort_by_key(|&i| units[i].name.clone());
        }
        const COL_W: f32 = 190.0;
        const ROW_H: f32 = 68.0;
        let vertical = self.local.tech_vertical;
        let mut pos: Vec<(f32, f32)> = vec![(0.0, 0.0); units.len()];
        if vertical {
            // Top-down: each rank (build depth) is a row, units spread
            // horizontally within the row.
            for (d, col) in cols.iter().enumerate() {
                let y = d as f32 * ROW_H;
                let x0 = -(col.len() as f32 * COL_W) / 2.0;
                for (k, &i) in col.iter().enumerate() {
                    pos[i] = (x0 + k as f32 * COL_W, y);
                }
            }
        } else {
            for (d, col) in cols.iter().enumerate() {
                let x = d as f32 * COL_W;
                let y0 = -(col.len() as f32 * ROW_H) / 2.0;
                for (k, &i) in col.iter().enumerate() {
                    pos[i] = (x, y0 + k as f32 * ROW_H);
                }
            }
        }

        let mut want_reset = false;
        let mut want_fit = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Tech tree ({} units, {} links)",
                    units.len(),
                    edges.len()
                ))
                .strong(),
            );
            ui.label(RichText::new("drag: pan • wheel: zoom • hover: details").weak());
            if ui.button("Reset view").clicked() {
                want_reset = true;
            }
            if ui.button("Fit all").clicked() {
                want_fit = true;
            }
            ui.separator();
            if ui
                .button(if vertical {
                    "Layout: top-down"
                } else {
                    "Layout: left-to-right"
                })
                .on_hover_text("Toggle between rank columns (left-to-right) and rank rows (top-down)")
                .clicked()
            {
                self.local.tech_vertical = !vertical;
                self.local.tech_fitted = false;
                self.local.tech_hover = None;
            }
        });
        ui.add_space(4.0);

        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), (ui.available_height() - 8.0).max(200.0)),
            egui::Sense::drag(),
        );
        let rows = cols.iter().map(|c| c.len()).max().unwrap_or(1) as f32;
        let gw = if vertical {
            rows * COL_W
        } else {
            max_depth as f32 * COL_W
        };
        let gh = if vertical {
            max_depth as f32 * ROW_H
        } else {
            rows * ROW_H
        };
        let fit_zoom = |r: egui::Rect| {
            (r.width() / (gw + 240.0))
                .min(r.height() / (gh + 120.0))
                .clamp(0.25, 1.0)
        };
        // Default view: readable zoom on the first populated rank so full
        // unit names are visible (faction graphs can have empty middle
        // ranks); "Fit all" zooms out to the whole graph.
        const DEFAULT_ZOOM: f32 = 0.85;
        let first_rank = cols
            .iter()
            .position(|c| !c.is_empty())
            .unwrap_or(0) as f32;
        let default_pan = if vertical {
            (0.0, first_rank * ROW_H + 260.0)
        } else {
            (first_rank * COL_W + 260.0, 0.0)
        };
        let fit_pan = if vertical {
            (0.0, gh / 2.0)
        } else {
            (gw / 2.0, 0.0)
        };
        if !self.local.tech_fitted {
            self.local.tech_fitted = true;
            self.local.tech_zoom = DEFAULT_ZOOM;
            self.local.tech_pan = default_pan;
        }
        if want_reset {
            self.local.tech_zoom = DEFAULT_ZOOM;
            self.local.tech_pan = default_pan;
        }
        if want_fit {
            self.local.tech_zoom = fit_zoom(rect);
            self.local.tech_pan = fit_pan;
        }
        // pan/zoom input
        if resp.dragged() {
            let d = resp.drag_delta();
            self.local.tech_pan.0 -= d.x / self.local.tech_zoom;
            self.local.tech_pan.1 -= d.y / self.local.tech_zoom;
        }
        let mut zoom_changed = false;
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                let old = self.local.tech_zoom;
                let new = (old * (1.0 + scroll * 0.0015)).clamp(0.25, 3.0);
                if (new - old).abs() > 1e-4 {
                    // keep the graph point under the cursor fixed
                    if let Some(cursor) = ui.input(|i| i.pointer.latest_pos()) {
                        let center = rect.center();
                        let gx = (cursor.x - center.x) / old + self.local.tech_pan.0;
                        let gy = (cursor.y - center.y) / old + self.local.tech_pan.1;
                        self.local.tech_pan.0 = gx - (cursor.x - center.x) / new;
                        self.local.tech_pan.1 = gy - (cursor.y - center.y) / new;
                    }
                    self.local.tech_zoom = new;
                    zoom_changed = true;
                }
            }
        }
        let _ = zoom_changed;
        let painter = ui.painter_at(rect);
        painter.rect(
            rect,
            5.0,
            Color32::from_rgb(12, 16, 24),
            egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
            egui::StrokeKind::Inside,
        );
        let to_screen = |p: (f32, f32)| -> egui::Pos2 {
            egui::pos2(
                rect.center().x + (p.0 - self.local.tech_pan.0) * self.local.tech_zoom,
                rect.center().y + (p.1 - self.local.tech_pan.1) * self.local.tech_zoom,
            )
        };
        // edges
        for (a, b, morph) in &edges {
            let pa = to_screen(pos[*a]);
            let pb = to_screen(pos[*b]);
            if !rect.expand(80.0).contains(pa) && !rect.expand(80.0).contains(pb) {
                continue;
            }
            let color = if *morph {
                Color32::from_rgb(150, 110, 60)
            } else {
                Color32::from_rgb(60, 72, 92)
            };
            painter.line_segment([pa, pb], egui::Stroke::new(1.0, color));
        }
        // nodes + hover detection
        let mut hover: Option<usize> = None;
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let node_w = 26.0 * self.local.tech_zoom.max(0.6);
        for (i, u) in units.iter().enumerate() {
            let sp = to_screen(pos[i]);
            if !rect.expand(60.0).contains(sp) {
                continue;
            }
            let box_rect = egui::Rect::from_center_size(sp, egui::vec2(node_w + 40.0, node_w + 14.0));
            if let Some(icon) = self.local.unit_icons.get(&u.name) {
                painter.image(
                    icon.id(),
                    egui::Rect::from_center_size(
                        sp + egui::vec2(0.0, -4.0 * self.local.tech_zoom),
                        egui::vec2(node_w, node_w),
                    ),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.rect_filled(box_rect, 3.0, Color32::from_rgb(30, 36, 48));
            }
            // Full unit names (human label, falling back to the internal
            // name). The font scales with zoom and is capped by label length so
            // labels stay inside their column (COL_W apart) and never overlap.
            if self.local.tech_zoom >= 0.5 {
                let label = if !u.human.is_empty() {
                    u.human.as_str()
                } else {
                    u.name.as_str()
                };
                let chars = label.chars().count().max(1) as f32;
                let base = 9.0f32.min(172.0 / (chars * 0.55));
                let font_px = base * self.local.tech_zoom;
                if font_px >= 6.0 {
                    painter.text(
                        sp + egui::vec2(0.0, node_w * 0.5 + 2.0),
                        egui::Align2::CENTER_TOP,
                        label,
                        egui::FontId::proportional(font_px),
                        Color32::from_rgb(205, 212, 224),
                    );
                }
            }
            if let Some(ptr) = pointer {
                if box_rect.contains(ptr) {
                    hover = Some(i);
                }
            }
        }
        self.local.tech_hover = hover.map(|i| units[i].name.clone());
        // tooltip
        if let Some(i) = hover {
            if let Some(ptr) = pointer {
                let u = &units[i];
                let built_by: Vec<String> = u
                    .build_options
                    .iter()
                    .filter(|b| index.contains_key(b.as_str()))
                    .cloned()
                    .collect();
                let mut lines = vec![
                    format!("{} ({})", u.human, u.name),
                    format!("health {} • dps {}", u.health.round(), u.dps),
                    format!("cost {}E / {}M", u.build_energy.round(), u.build_metal.round()),
                ];
                if !u.builders.is_empty() {
                    lines.push(format!("built by: {}", u.builders.join(", ")));
                }
                if !built_by.is_empty() {
                    lines.push(format!("builds: {}", built_by.join(", ")));
                }
                if !u.morphs.is_empty() {
                    lines.push(format!("morphs into: {}", u.morphs.join(", ")));
                }
                let mut tpos = ptr + egui::vec2(14.0, 14.0);
                tpos.x = tpos.x.min(rect.min.x + rect.width() - 250.0);
                tpos.y = tpos.y.min(rect.min.y + rect.height() - 8.0);
                #[allow(deprecated)]
                let tooltip_id = egui::Id::new("tech_tooltip");
                egui::Area::new(tooltip_id)
                    .order(egui::Order::Tooltip)
                    .movable(false)
                    .current_pos(tpos)
                    .show(ui.ctx(), |ui| {
                        ui.set_width(230.0);
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(24, 29, 39))
                            .stroke(egui::Stroke::new(1.0, Color32::from_rgb(70, 82, 104)))
                            .corner_radius(5.0)
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                for l in &lines {
                                    ui.label(RichText::new(l).size(11.0));
                                }
                            });
                    });
            }
        }
    }
}

/// Guess the side/faction a unit belongs to from the game's side names.
fn unit_side(u: &lobby_unitsync::UnitInfo, sides: &[String]) -> String {
    let name_l = u.name.to_lowercase();
    for side in sides {
        let sl = side.to_lowercase();
        let token = sl.split_whitespace().next().unwrap_or(&sl).to_string();
        let prefix: String = token.chars().take(3).collect();
        if prefix.len() < 2 {
            continue;
        }
        if name_l.starts_with(&prefix) || u.category.to_lowercase().contains(&token) {
            return side.clone();
        }
    }
    "General".to_string()
}

/// Truncate `text` to `max` chars with an ellipsis (keeps grid columns narrow).
fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}\u{2026}")
}
