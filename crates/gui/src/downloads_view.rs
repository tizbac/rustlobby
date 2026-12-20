// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossbeam_channel::unbounded;
use egui::{Color32, RichText};
use lobby_downloader::{
    download_http_file, download_rapid_package, download_springfiles_result, extract_archive,
    search_rapid, search_springfiles, springfiles_dest, DownloadProgress, RapidPackage,
    SpringFilesResult,
};

use crate::app::{
    DownloadJob, DownloadMsg, JobState, LobbyApp, SearchCategory, SearchItem, SearchMsg,
};
use crate::util::{format_bytes, is_archive_filename};

impl LobbyApp {
    pub fn start_search_current(&mut self) {
        let query = self.downloads.search.query.trim().to_string();
        if query.is_empty() {
            self.show_toast("Enter a search term first");
            return;
        }
        let category = self.downloads.search.category;
        let root = PathBuf::from(&self.downloads.root);
        self.downloads.search.token = self.downloads.search.token.wrapping_add(1);
        let token = self.downloads.search.token;
        let (tx, rx) = unbounded::<SearchMsg>();
        self.downloads.search.rx = Some(rx);
        self.downloads.search.searching = true;
        self.downloads.search.error = None;
        self.downloads.search.results.clear();
        self.state.log_console(format!(
            "searching {:?} for '{}'",
            category, query
        ));
        std::thread::spawn(move || {
            let result = match category {
                SearchCategory::SpringFilesMap => search_springfiles(&query, Some("map"))
                    .map(|v| v.into_iter().map(SearchItem::Http).collect()),
                SearchCategory::SpringFilesGame => search_springfiles(&query, Some("game"))
                    .map(|v| v.into_iter().map(SearchItem::Http).collect()),
                SearchCategory::SpringFilesEngine => {
                    let cat = if cfg!(windows) {
                        "engine_windows64"
                    } else {
                        "engine_linux64"
                    };
                    let mut res = search_springfiles(&query, Some(cat));
                    if res.as_ref().map(|v| v.is_empty()).unwrap_or(true) {
                        res = search_springfiles(&query, Some("engine"));
                    }
                    res.map(|v| v.into_iter().map(SearchItem::Http).collect())
                }
                SearchCategory::Rapid => {
                    search_rapid(&root, &query, false)
                        .map(|v| v.into_iter().map(SearchItem::Rapid).collect())
                }
            };
            let _ = tx.send(SearchMsg::Done { token, result });
        });
    }

    fn start_http_download(&mut self, result: SpringFilesResult) {
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        let label = format!("{} ({})", result.name.if_empty(&result.filename), result.category);
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.jobs.push(DownloadJob {
            id,
            label,
            bytes: 0,
            total: if result.size > 0 { Some(result.size) } else { None },
            state: JobState::Running,
            message: String::new(),
            cancel: cancel.clone(),
            resource_key: None,
        });
        let root = PathBuf::from(&self.downloads.root);
        let tx = self.downloads.event_tx.clone();
        self.state
            .log_console(format!("download http started: {}", result.filename));
        std::thread::spawn(move || {
            let res = (|| -> Result<(String, bool, bool), String> {
                let dest = springfiles_dest(&result, &root)?;
                let is_engine = result.category.to_ascii_lowercase().starts_with("engine");
                let archive_path = if is_engine {
                    let mirrors: Vec<String> = result
                        .mirrors
                        .iter()
                        .filter(|m| !m.contains("spring1.admin-box.com"))
                        .cloned()
                        .collect();
                    let md5 = if result.md5.is_empty() {
                        None
                    } else {
                        Some(result.md5.as_str())
                    };
                    download_http_file(
                        &mirrors,
                        &dest,
                        md5,
                        &mut |p| {
                            let _ = tx.send(DownloadMsg::Progress {
                                id,
                                bytes: p.bytes,
                                total: p.total,
                            });
                        },
                        Some(&cancel),
                    )?;
                    dest
                } else {
                    download_springfiles_result(
                        &result,
                        &root,
                        &mut |p| {
                            let _ = tx.send(DownloadMsg::Progress {
                                id,
                                bytes: p.bytes,
                                total: p.total,
                            });
                        },
                        Some(&cancel),
                    )?
                };
                if is_engine {
                    let filename = archive_path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| result.filename.clone());
                    let extract_dest = root.join("engine").join(&filename);
                    if is_archive_filename(&filename) {
                        extract_archive(&archive_path, &extract_dest)?;
                        Ok((
                            format!("{} extracted to {}", result.filename, extract_dest.display()),
                            false,
                            true,
                        ))
                    } else {
                        Ok((format!("{} -> {}", result.filename, archive_path.display()), false, true))
                    }
                } else {
                    let refresh_unitsync = true;
                    let refresh_engines = false;
                    Ok((
                        format!("{} -> {}", result.filename, archive_path.display()),
                        refresh_unitsync,
                        refresh_engines,
                    ))
                }
            })();
            match res {
                Ok((message, refresh_unitsync, refresh_engines)) => {
                    let _ = tx.send(DownloadMsg::Finished {
                        id,
                        message,
                        refresh_unitsync,
                        refresh_engines,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DownloadMsg::Failed { id, error: e });
                }
            }
        });
    }

    fn start_rapid_download(&mut self, package: RapidPackage) {
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        let label = format!("Rapid: {}", package.name);
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.jobs.push(DownloadJob {
            id,
            label,
            bytes: 0,
            total: None,
            state: JobState::Running,
            message: String::new(),
            cancel: cancel.clone(),
            resource_key: None,
        });
        let root = PathBuf::from(&self.downloads.root);
        let tx = self.downloads.event_tx.clone();
        self.state.log_console(format!(
            "rapid download started: {} ({})",
            package.name, package.hash
        ));
        std::thread::spawn(move || {
            let mut progress = |p: DownloadProgress| {
                let _ = tx.send(DownloadMsg::Progress {
                    id,
                    bytes: p.bytes,
                    total: p.total,
                });
            };
            let res = download_rapid_package(&root, &package, &mut progress, Some(&cancel));
            match res {
                Ok(()) => {
                    let sdp = root.join("packages").join(format!("{}.sdp", package.hash));
                    let _ = tx.send(DownloadMsg::Finished {
                        id,
                        message: format!("{} ({} -> {})", package.name, package.hash, sdp.display()),
                        refresh_unitsync: true,
                        refresh_engines: false,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DownloadMsg::Failed { id, error: e });
                }
            }
        });
    }

    fn start_direct_download(&mut self) {
        let url = self.downloads.direct_url.trim().to_string();
        if url.is_empty() {
            self.show_toast("Enter a URL first");
            return;
        }
        let filename = if self.downloads.direct_filename.trim().is_empty() {
            url.split('?')
                .next()
                .unwrap_or(&url)
                .rsplit('/')
                .next()
                .unwrap_or("download.bin")
                .to_string()
        } else {
            self.downloads.direct_filename.trim().to_string()
        };
        let category = self.downloads.direct_category;
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.jobs.push(DownloadJob {
            id,
            label: format!("URL: {filename}"),
            bytes: 0,
            total: None,
            state: JobState::Running,
            message: String::new(),
            cancel: cancel.clone(),
            resource_key: None,
        });
        let root = PathBuf::from(&self.downloads.root);
        let tx = self.downloads.event_tx.clone();
        std::thread::spawn(move || {
            let res = (|| -> Result<(String, bool, bool), String> {
                let dest = match category {
                    SearchCategory::SpringFilesMap => root.join("maps").join(&filename),
                    SearchCategory::SpringFilesGame => root.join("games").join(&filename),
                    SearchCategory::SpringFilesEngine => {
                        root.join("download").join("engine").join(&filename)
                    }
                    SearchCategory::Rapid => root.join("download").join(&filename),
                };
                download_http_file(
                    &[url],
                    &dest,
                    None,
                    &mut |p| {
                        let _ = tx.send(DownloadMsg::Progress {
                            id,
                            bytes: p.bytes,
                            total: p.total,
                        });
                    },
                    Some(&cancel),
                )?;
                if category == SearchCategory::SpringFilesEngine && is_archive_filename(&filename) {
                    let extract_dest = root.join("engine").join(&filename);
                    extract_archive(&dest, &extract_dest)?;
                    Ok((
                        format!("{filename} extracted to {}", extract_dest.display()),
                        false,
                        true,
                    ))
                } else {
                    Ok((
                        format!("{filename} -> {}", dest.display()),
                        category != SearchCategory::SpringFilesEngine,
                        category == SearchCategory::SpringFilesEngine,
                    ))
                }
            })();
            match res {
                Ok((message, refresh_unitsync, refresh_engines)) => {
                    let _ = tx.send(DownloadMsg::Finished {
                        id,
                        message,
                        refresh_unitsync,
                        refresh_engines,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DownloadMsg::Failed { id, error: e });
                }
            }
        });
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

    pub fn maybe_auto_download_battle_resources(&mut self) {
        if !self.state.logged_in || !self.usync.loaded {
            return;
        }
        let Some(info) = self.state.current_battle_info().cloned() else {
            return;
        };
        if !self.map_is_installed(&info.map) {
            let key = format!("map:{}", crate::app::map_key(&info.map));
            if !self.auto_download_started.contains(&key)
                && !self.resource_downloads_running.contains(&key)
            {
                self.start_map_download(info.map.clone(), true);
            }
        }
        if !self.game_is_installed(&info.mod_name) {
            let key = format!("game:{}", crate::app::map_key(&info.mod_name));
            if !self.auto_download_started.contains(&key)
                && !self.resource_downloads_running.contains(&key)
            {
                self.start_game_download(info.mod_name.clone(), true);
            }
        }
    }

    pub fn start_map_download(&mut self, map_name: String, auto: bool) {
        let key = format!("map:{}", crate::app::map_key(&map_name));
        if self.resource_downloads_running.contains(&key) {
            self.show_toast(format!("Map '{map_name}' is already downloading"));
            return;
        }
        self.resource_downloads_running.insert(key.clone());
        self.auto_download_started.insert(key.clone());
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.jobs.push(DownloadJob {
            id,
            label: format!(
                "{}: {}",
                if auto {
                    "Auto map download"
                } else {
                    "Map download"
                },
                map_name
            ),
            bytes: 0,
            total: None,
            state: JobState::Running,
            message: String::new(),
            cancel: cancel.clone(),
            resource_key: Some(key),
        });
        let root = PathBuf::from(&self.downloads.root);
        let tx = self.downloads.event_tx.clone();
        self.state.log_console(format!(
            "{}map download started: {}",
            if auto { "auto " } else { "" },
            map_name
        ));
        if auto {
            self.show_toast(format!("Auto-downloading map: {map_name}"));
        }
        std::thread::spawn(move || {
            let res = (|| -> Result<(String, bool, bool), String> {
                let results = search_springfiles(&map_name, Some("map"))?;
                let chosen = pick_best_map_result(&map_name, &results).ok_or_else(|| {
                    format!("No SpringFiles map found for '{map_name}'")
                })?;
                let _ = tx.send(DownloadMsg::Progress {
                    id,
                    bytes: 0,
                    total: if chosen.size > 0 {
                        Some(chosen.size)
                    } else {
                        None
                    },
                });
                let path = download_springfiles_result(
                    &chosen,
                    &root,
                    &mut |p| {
                        let _ = tx.send(DownloadMsg::Progress {
                            id,
                            bytes: p.bytes,
                            total: p.total,
                        });
                    },
                    Some(&cancel),
                )?;
                Ok((
                    format!("{} -> {}", chosen.filename, path.display()),
                    true,
                    false,
                ))
            })();
            match res {
                Ok((message, refresh_unitsync, refresh_engines)) => {
                    let _ = tx.send(DownloadMsg::Finished {
                        id,
                        message,
                        refresh_unitsync,
                        refresh_engines,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DownloadMsg::Failed { id, error: e });
                }
            }
        });
    }

    pub fn start_game_download(&mut self, mod_name: String, auto: bool) {
        let key = format!("game:{}", crate::app::map_key(&mod_name));
        if self.resource_downloads_running.contains(&key) {
            self.show_toast(format!("Game '{mod_name}' is already downloading"));
            return;
        }
        self.resource_downloads_running.insert(key.clone());
        self.auto_download_started.insert(key.clone());
        let id = self.downloads.next_job_id;
        self.downloads.next_job_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.jobs.push(DownloadJob {
            id,
            label: format!(
                "{}: {}",
                if auto {
                    "Auto game download"
                } else {
                    "Game download"
                },
                mod_name
            ),
            bytes: 0,
            total: None,
            state: JobState::Running,
            message: String::new(),
            cancel: cancel.clone(),
            resource_key: Some(key),
        });
        let root = PathBuf::from(&self.downloads.root);
        let tx = self.downloads.event_tx.clone();
        self.state.log_console(format!(
            "{}game download started: {}",
            if auto { "auto " } else { "" },
            mod_name
        ));
        if auto {
            self.show_toast(format!("Auto-downloading game: {mod_name}"));
        }
        std::thread::spawn(move || {
            let res = (|| -> Result<(String, bool, bool), String> {
                let rapid_err;
                match search_rapid(&root, &mod_name, false) {
                    Ok(packages) => {
                        if let Some(pkg) = pick_best_rapid_package(&mod_name, &packages) {
                            match download_rapid_package(
                                &root,
                                &pkg,
                                &mut |p| {
                                    let _ = tx.send(DownloadMsg::Progress {
                                        id,
                                        bytes: p.bytes,
                                        total: p.total,
                                    });
                                },
                                Some(&cancel),
                            ) {
                                Ok(()) => {
                                    let sdp = root
                                        .join("packages")
                                        .join(format!("{}.sdp", pkg.hash));
                                    return Ok((
                                        format!(
                                            "{} (rapid {} -> {})",
                                            pkg.name,
                                            pkg.hash,
                                            sdp.display()
                                        ),
                                        true,
                                        false,
                                    ));
                                }
                                Err(e) => {
                                    rapid_err = format!("rapid download failed: {e}");
                                }
                            }
                        } else {
                            rapid_err = "no matching rapid package".into();
                        }
                    }
                    Err(e) => rapid_err = format!("rapid search failed: {e}"),
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err("download cancelled".into());
                }
                // Fallback: SpringFiles game category.
                let results = search_springfiles(&mod_name, Some("game"))?;
                let chosen = pick_best_game_result(&mod_name, &results).ok_or_else(|| {
                    format!(
                        "No game found (rapid: {rapid_err}; SpringFiles returned no match)"
                    )
                })?;
                let _ = tx.send(DownloadMsg::Progress {
                    id,
                    bytes: 0,
                    total: if chosen.size > 0 {
                        Some(chosen.size)
                    } else {
                        None
                    },
                });
                let path = download_springfiles_result(
                    &chosen,
                    &root,
                    &mut |p| {
                        let _ = tx.send(DownloadMsg::Progress {
                            id,
                            bytes: p.bytes,
                            total: p.total,
                        });
                    },
                    Some(&cancel),
                )?;
                Ok((
                    format!(
                        "{} -> {} (SpringFiles fallback; rapid: {})",
                        chosen.filename,
                        path.display(),
                        rapid_err
                    ),
                    true,
                    false,
                ))
            })();
            match res {
                Ok((message, refresh_unitsync, refresh_engines)) => {
                    let _ = tx.send(DownloadMsg::Finished {
                        id,
                        message,
                        refresh_unitsync,
                        refresh_engines,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DownloadMsg::Failed { id, error: e });
                }
            }
        });
    }

    pub fn downloads_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Downloads");
        ui.label(
            RichText::new(
                "Direct in-lobby downloader (no pr-downloader process): SpringFiles HTTP mirrors with MD5, Rapid SDP/pool streamer.cgi, engine archives.",
            )
            .size(11.0)
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.label("Spring root");
            ui.add(
                egui::TextEdit::singleline(&mut self.downloads.root)
                    .desired_width(360.0)
                    .hint_text("~/.spring"),
            );
            if ui.button("Use default").clicked() {
                self.downloads.root = crate::util::default_spring_root()
                    .to_string_lossy()
                    .into_owned();
            }
        });
        ui.separator();

        // Search controls.
        ui.horizontal_wrapped(|ui| {
            let mut category = self.downloads.search.category;
            egui::ComboBox::from_id_salt("download_search_category")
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
                    .desired_width(250.0)
                    .hint_text(match category {
                        SearchCategory::Rapid => "package name or repo:query (e.g. bar:beyond)",
                        SearchCategory::SpringFilesEngine => "engine version (e.g. 2026.11.10)",
                        _ => "resource name (e.g. DeltaSiegeDry)",
                    }),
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
            ui.label(format!(
                "{} result(s)",
                self.downloads.search.results.len()
            ));
            let results = self.downloads.search.results.clone();
            let mut start_http: Option<SpringFilesResult> = None;
            let mut start_rapid: Option<RapidPackage> = None;
            egui::ScrollArea::both()
                .max_height(240.0)
                .auto_shrink([false, false])
                .id_salt("download_results_scroll")
                .show(ui, |ui| {
                    egui::Grid::new("download_results_grid")
                        .num_columns(5)
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for h in ["Source", "Name", "File / tag", "Size / hash", ""] {
                                ui.label(RichText::new(h).strong());
                            }
                            ui.end_row();
                            for (idx, item) in results.iter().enumerate() {
                                if idx >= 300 {
                                    break;
                                }
                                match item {
                                    SearchItem::Http(r) => {
                                        ui.label(format!("SpringFiles ({})", r.category));
                                        ui.vertical(|ui| {
                                            ui.label(&r.name);
                                            ui.label(
                                                RichText::new(&r.springname)
                                                    .size(10.0)
                                                    .weak(),
                                            );
                                        });
                                        ui.label(&r.filename);
                                        ui.label(format!(
                                            "{} / {}",
                                            format_bytes(r.size),
                                            if r.md5.is_empty() { "-" } else { &r.md5 }
                                        ));
                                        if ui.button("Download").clicked() {
                                            start_http = Some(r.clone());
                                        }
                                    }
                                    SearchItem::Rapid(p) => {
                                        ui.label(format!("Rapid [{}]", p.repo));
                                        ui.label(&p.name);
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new(&p.short_name).size(11.0));
                                            if !p.depends.is_empty() {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "depends: {}",
                                                        p.depends
                                                    ))
                                                    .size(10.0)
                                                    .color(Color32::from_rgb(220, 180, 100)),
                                                );
                                            }
                                        });
                                        ui.label(RichText::new(&p.hash).monospace().size(10.0));
                                        if ui.button("Download").clicked() {
                                            start_rapid = Some(p.clone());
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            if let Some(r) = start_http {
                self.start_http_download(r);
            }
            if let Some(p) = start_rapid {
                self.start_rapid_download(p);
            }
        }
        ui.separator();

        // Direct URL download.
        ui.collapsing("Direct URL", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("URL");
                ui.add(
                    egui::TextEdit::singleline(&mut self.downloads.direct_url)
                        .desired_width(360.0)
                        .hint_text("https://..."),
                );
                ui.label("Filename");
                ui.add(
                    egui::TextEdit::singleline(&mut self.downloads.direct_filename)
                        .desired_width(180.0)
                        .hint_text("optional"),
                );
                let cat = self.downloads.direct_category;
                egui::ComboBox::from_id_salt("direct_url_category")
                    .selected_text(match cat {
                        SearchCategory::SpringFilesMap => "Map -> maps/",
                        SearchCategory::SpringFilesGame => "Game -> games/",
                        SearchCategory::SpringFilesEngine => "Engine -> engine/",
                        SearchCategory::Rapid => "Other -> download/",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.downloads.direct_category,
                            SearchCategory::SpringFilesMap,
                            "Map -> maps/",
                        );
                        ui.selectable_value(
                            &mut self.downloads.direct_category,
                            SearchCategory::SpringFilesGame,
                            "Game -> games/",
                        );
                        ui.selectable_value(
                            &mut self.downloads.direct_category,
                            SearchCategory::SpringFilesEngine,
                            "Engine -> engine/",
                        );
                        ui.selectable_value(
                            &mut self.downloads.direct_category,
                            SearchCategory::Rapid,
                            "Other -> download/",
                        );
                    });
                if ui.button("Download URL").clicked() {
                    self.start_direct_download();
                }
            });
        });

        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Active downloads ({})", self.downloads.jobs.len())).strong());
            if ui.button("Clear finished").clicked() {
                self.downloads.jobs.retain(|j| j.state == JobState::Running);
            }
        });
        if self.downloads.jobs.is_empty() {
            ui.label(
                RichText::new("No downloads yet. Search above or paste a direct URL.")
                    .italics()
                    .color(Color32::from_rgb(130, 140, 160)),
            );
        }
        let mut cancel_ids: Vec<u64> = Vec::new();
        for job in self.downloads.jobs.iter_mut().rev() {
            ui.horizontal_wrapped(|ui| {
                match job.state {
                    JobState::Running => ui.label(
                        RichText::new("[..]")
                            .monospace()
                            .color(Color32::from_rgb(220, 180, 80)),
                    ),
                    JobState::Done => ui.label(
                        RichText::new("[OK]")
                            .monospace()
                            .color(Color32::from_rgb(100, 200, 120)),
                    ),
                    JobState::Failed => ui.label(
                        RichText::new("[ERR]")
                            .monospace()
                            .color(Color32::from_rgb(240, 100, 100)),
                    ),
                };
                ui.label(RichText::new(&job.label).strong());
                if job.state == JobState::Running {
                    let frac = job
                        .total
                        .filter(|t| *t > 0)
                        .map(|t| (job.bytes as f32 / t as f32).clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(220.0)
                            .text(format!(
                                "{} / {}",
                                format_bytes(job.bytes),
                                job.total
                                    .map(format_bytes)
                                    .unwrap_or_else(|| "?".into())
                            )),
                    );
                    if ui.small_button("Cancel").clicked() {
                        job.cancel.store(true, Ordering::Relaxed);
                        cancel_ids.push(job.id);
                    }
                } else {
                    ui.label(
                        RichText::new(&job.message).color(if job.state == JobState::Done {
                            Color32::from_rgb(160, 200, 175)
                        } else {
                            Color32::from_rgb(240, 130, 130)
                        }),
                    );
                }
            });
        }
        let _ = cancel_ids;
    }
}

trait IfEmpty {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str;
}
impl IfEmpty for String {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.trim().is_empty() {
            fallback
        } else {
            self.as_str()
        }
    }
}

fn resource_norm(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    let lower = lower
        .strip_suffix(".sd7")
        .or_else(|| lower.strip_suffix(".sdz"))
        .unwrap_or(&lower);
    lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn pick_best_map_result<'a>(
    map_name: &str,
    results: &'a [SpringFilesResult],
) -> Option<&'a SpringFilesResult> {
    let target = resource_norm(map_name);
    if target.is_empty() {
        return results.first();
    }
    results
        .iter()
        .find(|r| {
            resource_norm(&r.springname) == target
                || resource_norm(&r.filename) == target
                || resource_norm(&r.name) == target
        })
        .or_else(|| results.first())
}

fn pick_best_game_result<'a>(
    mod_name: &str,
    results: &'a [SpringFilesResult],
) -> Option<&'a SpringFilesResult> {
    let target = resource_norm(mod_name);
    if target.is_empty() {
        return results.first();
    }
    results
        .iter()
        .find(|r| {
            resource_norm(&r.springname) == target
                || resource_norm(&r.filename) == target
                || resource_norm(&r.name) == target
        })
        .or_else(|| results.first())
}

fn pick_best_rapid_package(mod_name: &str, packages: &[RapidPackage]) -> Option<RapidPackage> {
    let target = resource_norm(mod_name);
    if target.is_empty() {
        return None;
    }
    packages
        .iter()
        .find(|p| resource_norm(&p.name) == target)
        .or_else(|| {
            packages
                .iter()
                .find(|p| resource_norm(&p.short_name) == target)
        })
        .or_else(|| {
            packages.iter().find(|p| {
                let n = resource_norm(&p.name);
                !n.is_empty() && (n.starts_with(&target) || target.starts_with(&n))
            })
        })
        .cloned()
}
