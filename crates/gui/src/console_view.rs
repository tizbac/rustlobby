// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use egui::RichText;

use crate::app::LobbyApp;

impl LobbyApp {
    pub fn console_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Protocol Console");
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.console_filter)
                    .desired_width(220.0)
                    .hint_text("filter log"),
            );
            if ui.button("Clear").clicked() {
                self.state.console.clear();
            }
            ui.label(format!("{} lines", self.state.console.len()));
        });
        ui.separator();
        let filter = self.console_filter.to_lowercase();
        let lines: Vec<String> = self
            .state
            .console
            .iter()
            .filter(|l| filter.is_empty() || l.to_lowercase().contains(&filter))
            .cloned()
            .collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .id_salt("protocol_console_scroll")
            .show(ui, |ui| {
                for line in &lines {
                    let color = if line.contains("error") || line.contains("failed") || line.contains("denied")
                    {
                        egui::Color32::from_rgb(240, 120, 120)
                    } else if line.starts_with("->") {
                        egui::Color32::from_rgb(140, 190, 240)
                    } else if line.starts_with("<-") {
                        egui::Color32::from_rgb(180, 200, 180)
                    } else {
                        egui::Color32::from_rgb(170, 180, 195)
                    };
                    ui.label(RichText::new(line).monospace().size(11.0).color(color));
                }
            });
    }
}
