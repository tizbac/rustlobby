// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Browser/WASM downloads UI: requests are executed by the native host
//! through the extension bridge; progress/results arrive as bridge events.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use egui::{Color32, RichText};
use lobby_downloader::SpringFilesResult;

use crate::app::{
    DownloadJob, JobState, LobbyApp, SearchCategory, SearchItem,
};
use crate::util::format_bytes;

fn resource_norm(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    let lower = lower
        .strip_suffix(".sd7")
        .or_else(|| lower.strip_suffix(".sdz"))
        .unwrap_or(&lower);
    lower.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

impl LobbyApp {
    pub fn start_search_current(&mut self) {
        let query = self.downloads.search.query.trim().to_string();
        if query.is_empty() {
            self.show_toast("Enter a search term first");
            return;
        }
        let category = self.downloads.search.category;
        let cat = match category {
            SearchCategory::SpringFilesMap => "map",
            SearchCategory::SpringFilesGame => "game",
            SearchCategory::SpringFilesEngine => "engine",
            SearchCategory::Rapid => "rapid",
        };
        self.downloads.search.token = self.downloads.search.token.wrapping_add(1);
        let token = self.downloads.search.token;
        self.downloads.search.searching = true;
        self.downloads.search.error = None;
        self.downloads.search.results.clear();
        lobby_web_bridge::send(serde_json::json!({
            "kind": "search",
            "token": token,
            "category": cat,
            "query": query,
            "root": self.downloads.root,
        }));
    }

    pub fn map_is_installed(&self, map_name: &str) -> bool {
        self.resolve_map_name(map_name).is_some()
    }

    pub fn game_is_installed(&self, mod_name: &str) -> bool {
        let target = resource_norm(mod_name);
        if target.is_empty() {
            return true;
        }
        self.usync.games.iter().any(|g| {
            [&g.name, &g.short_name, &g.archive]
                .iter()
                .any(|n| resource_norm(n) == target)
        })
    }

    fn push_bridge_job(&mut self, label: String, key: String) -> u64 {
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        self.downloads.jobs.push(DownloadJob {
            id,
            label,
            bytes: 0,
            total: None,
            state: JobState::Running,
            message: String::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            resource_key: Some(key),
        });
        id
    }

    pub fn start_map_download(&mut self, map_name: String, auto: bool) {
        let key = format!("map:{}", crate::app::map_key(&map_name));
        if self.resource_downloads_running.contains(&key) {
            self.show_toast(format!("Map '{map_name}' is already downloading"));
            return;
        }
        self.resource_downloads_running.insert(key.clone());
        self.auto_download_started.insert(key.clone());
        let id = self.push_bridge_job(
            format!("{}: {}", if auto { "Auto map download" } else { "Map download" }, map_name),
            key,
        );
        lobby_web_bridge::send(serde_json::json!({
            "kind": "download_map", "id": id, "map": map_name, "root": self.downloads.root,
        }));
    }

    pub fn start_game_download(&mut self, mod_name: String, auto: bool) {
        let key = format!("game:{}", crate::app::map_key(&mod_name));
        if self.resource_downloads_running.contains(&key) {
            self.show_toast(format!("Game '{mod_name}' is already downloading"));
            return;
        }
        self.resource_downloads_running.insert(key.clone());
        self.auto_download_started.insert(key.clone());
        let id = self.push_bridge_job(
            format!("{}: {}", if auto { "Auto game download" } else { "Game download" }, mod_name),
            key,
        );
        lobby_web_bridge::send(serde_json::json!({
            "kind": "download_game", "id": id, "game": mod_name, "root": self.downloads.root,
        }));
    }

    pub fn start_engine_download(&mut self, version: String, auto: bool) {
        let latest = version.trim().is_empty();
        let version_label = if latest {
            "latest".to_string()
        } else {
            version.clone()
        };
        let key = format!("engine:{}", crate::app::map_key(&version));
        if self.resource_downloads_running.contains(&key) {
            self.show_toast(format!("Engine '{version_label}' is already downloading"));
            return;
        }
        self.resource_downloads_running.insert(key.clone());
        self.auto_download_started.insert(key.clone());
        let id = self.push_bridge_job(
            format!(
                "{}: {}",
                if auto {
                    "Auto engine download"
                } else {
                    "Engine download"
                },
                version_label
            ),
            key,
        );
        lobby_web_bridge::send(serde_json::json!({
            "kind": "download_engine", "id": id, "version": version, "root": self.downloads.root,
        }));
    }

    pub fn maybe_auto_download_battle_resources(&mut self) {
        if !self.state.logged_in {
            return;
        }
        let Some(info) = self.state.current_battle_info().cloned() else {
            return;
        };
        // Fresh installs can lack UnitSync entirely; still fetch the battle's
        // map/game/engine. If an engine exists, wait for UnitSync to load so
        // installed resources are not redownloaded from empty lists.
        if !self.usync.loaded
            && (self.usync.scanning_engines || !self.usync.engines.is_empty())
        {
            return;
        }
        let map_installed = self.usync.loaded && self.map_is_installed(&info.map);
        if !map_installed {
            let key = format!("map:{}", crate::app::map_key(&info.map));
            if !self.auto_download_started.contains(&key)
                && !self.resource_downloads_running.contains(&key)
            {
                self.start_map_download(info.map.clone(), true);
            }
        }
        let game_installed = self.usync.loaded && self.game_is_installed(&info.mod_name);
        if !game_installed {
            let key = format!("game:{}", crate::app::map_key(&info.mod_name));
            if !self.auto_download_started.contains(&key)
                && !self.resource_downloads_running.contains(&key)
            {
                self.start_game_download(info.mod_name.clone(), true);
            }
        }
        let engine_installed = self.usync.version == info.version
            || self.usync.engines.iter().any(|e| e.version == info.version);
        if !engine_installed && !info.version.trim().is_empty() {
            let key = format!("engine:{}", crate::app::map_key(&info.version));
            if !self.auto_download_started.contains(&key)
                && !self.resource_downloads_running.contains(&key)
            {
                self.start_engine_download(info.version.clone(), true);
            }
        }
    }

    pub fn downloads_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Downloads");
        ui.horizontal_wrapped(|ui| {
            ui.label("Game files directory");
            ui.add(
                egui::TextEdit::singleline(&mut self.downloads.root)
                    .desired_width(360.0)
                    .hint_text(crate::util::default_spring_root().to_string_lossy().as_ref()),
            );
            if ui
                .button("Use default")
                .on_hover_text("Create/switch to the default user content directory")
                .clicked()
            {
                let root = crate::util::default_spring_root().to_string_lossy().into_owned();
                self.choose_content_dir(&root);
            }
            if ui
                .button("Change...")
                .on_hover_text("Choose where maps, games and engines are stored")
                .clicked()
            {
                self.open_content_dir_prompt();
            }
        });
        ui.separator();

        self.show_install_latest_engine_ui(ui);

        ui.horizontal_wrapped(|ui| {
            let mut category = self.downloads.search.category;
            egui::ComboBox::from_id_salt("wasm_download_search_category")
                .selected_text(category.label())
                .show_ui(ui, |ui| {
                    for cat in [
                        SearchCategory::SpringFilesMap,
                        SearchCategory::SpringFilesGame,
                        SearchCategory::SpringFilesEngine,
                        SearchCategory::Rapid,
                    ] {
                        ui.selectable_value(&mut category, cat, cat.label());
                    }
                });
            self.downloads.search.category = category;
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.downloads.search.query)
                    .desired_width(260.0)
                    .hint_text("resource name / engine version / rapid package"),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(
                    !self.downloads.search.searching,
                    egui::Button::new(if self.downloads.search.searching {
                        "Searching..."
                    } else {
                        "Search"
                    }),
                )
                .clicked()
                || enter)
                && !self.downloads.search.searching
            {
                self.start_search_current();
            }
            if self.downloads.search.searching {
                ui.spinner();
            }
        });
        if let Some(err) = &self.downloads.search.error {
            ui.colored_label(Color32::from_rgb(245, 100, 100), format!("Search error: {err}"));
        }
        if !self.downloads.search.results.is_empty() {
            let results = self.downloads.search.results.clone();
            let mut map_dl: Option<SpringFilesResult> = None;
            let mut rapid_dl = None;
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("wasm_search_results")
                .show(ui, |ui| {
                    for item in &results {
                        ui.horizontal(|ui| match item {
                            SearchItem::Http(r) => {
                                ui.label(format!("{} [{}] ({})", r.name, r.filename, format_bytes(r.size)));
                                if ui.small_button("Download").clicked() {
                                    map_dl = Some(r.clone());
                                }
                            }
                            SearchItem::Rapid(p) => {
                                ui.label(format!("Rapid [{}] {} ({})", p.repo, p.name, p.hash));
                                if ui.small_button("Download").clicked() {
                                    rapid_dl = Some(p.clone());
                                }
                            }
                        });
                    }
                });
            if let Some(r) = map_dl {
                let is_engine = r.category.to_ascii_lowercase().starts_with("engine");
                let id = self.push_bridge_job(
                    format!("Download: {}", r.name),
                    format!("http:{}", r.filename),
                );
                let kind = if is_engine { "download_http_engine" } else { "download_http" };
                lobby_web_bridge::send(serde_json::json!({
                    "kind": kind, "id": id, "result": r, "root": self.downloads.root,
                }));
            }
            if let Some(p) = rapid_dl {
                let id = self.push_bridge_job(
                    format!("Rapid: {}", p.name),
                    format!("game:{}", crate::app::map_key(&p.name)),
                );
                lobby_web_bridge::send(serde_json::json!({
                    "kind": "download_rapid", "id": id, "package": p, "root": self.downloads.root,
                }));
            }
        }
        ui.separator();
        ui.label(RichText::new(format!("Downloads ({})", self.downloads.jobs.len())).strong());
        if self.downloads.jobs.is_empty() {
            ui.label(RichText::new("No downloads yet.").italics());
        }
        for job in self.downloads.jobs.iter().rev() {
            ui.horizontal(|ui| {
                let (label, color) = match job.state {
                    JobState::Running => ("Downloading", Color32::from_rgb(235, 190, 105)),
                    JobState::Done => ("Completed", Color32::from_rgb(100, 200, 120)),
                    JobState::Failed => ("Failed", Color32::from_rgb(240, 100, 100)),
                };
                ui.label(RichText::new(label).color(color).strong());
                ui.label(RichText::new(&job.label).strong());
                if job.state == JobState::Running {
                    let frac = job
                        .total
                        .filter(|t| *t > 0)
                        .map(|t| (job.bytes as f32 / t as f32).clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(200.0).text(format!(
                        "{} / {}",
                        format_bytes(job.bytes),
                        job.total.map(format_bytes).unwrap_or_else(|| "?".into())
                    )));
                } else {
                    ui.label(RichText::new(&job.message).size(11.0));
                }
            });
        }
    }
}
