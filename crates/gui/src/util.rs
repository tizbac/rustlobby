// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use egui::{Color32, RichText};
use lobby_core::{parse_irc, strip_irc, ChatKind, ChatLine, IRC_PALETTE};

pub fn default_spring_root() -> PathBuf {
    if cfg!(windows) {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile)
                .join("Documents")
                .join("My Games")
                .join("Spring");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let snap = PathBuf::from(&home)
            .join("snap")
            .join("springlobby-nsg")
            .join("common")
            .join(".spring");
        if snap.is_dir() {
            return snap;
        }
        return PathBuf::from(home).join(".spring");
    }
    PathBuf::from(".spring")
}

pub fn setup_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(18, 22, 30);
    visuals.window_fill = Color32::from_rgb(24, 29, 39);
    visuals.extreme_bg_color = Color32::from_rgb(12, 15, 22);
    visuals.faint_bg_color = Color32::from_rgb(28, 34, 46);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 43, 58);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(52, 64, 86);
    visuals.widgets.active.bg_fill = Color32::from_rgb(66, 102, 150);
    visuals.selection.bg_fill = Color32::from_rgb(54, 103, 164);
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 5.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
    });
}

pub fn palette_color(idx: u8) -> Color32 {
    let rgb = IRC_PALETTE
        .get(idx as usize)
        .copied()
        .unwrap_or([220, 220, 220]);
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

pub fn color_from_spring(color: i32) -> Color32 {
    let (r, g, b) = lobby_core::decode_spring_color(color);
    Color32::from_rgb(r, g, b)
}

/// Deterministic, readable per-user name color for IRC-style chat.
pub fn user_name_color(name: &str, is_me: bool, team_color: Option<i32>) -> Color32 {
    if is_me {
        return Color32::from_rgb(110, 190, 255);
    }
    if let Some(c) = team_color.filter(|c| *c != 0) {
        let (r, g, b) = lobby_core::decode_spring_color(c);
        // Brighten very dark colors a little for readability on dark background.
        let brighten = |v: u8| (v as u16 + 90).min(255) as u8;
        return Color32::from_rgb(brighten(r), brighten(g), brighten(b));
    }
    const COLORS: [[u8; 3]; 12] = [
        [240, 160, 43],
        [88, 101, 242],
        [35, 165, 90],
        [237, 66, 69],
        [235, 69, 158],
        [19, 194, 200],
        [155, 89, 182],
        [250, 166, 26],
        [0, 168, 252],
        [180, 220, 90],
        [255, 130, 110],
        [130, 170, 255],
    ];
    let mut hash: u64 = 1469598103934665603;
    for b in name.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    let c = COLORS[(hash as usize) % COLORS.len()];
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn format_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn render_irc_text(ui: &mut egui::Ui, text: &str, base_color: Color32, use_irc_colors: bool) {
    if !use_irc_colors {
        ui.label(RichText::new(strip_irc(text)).color(base_color));
        return;
    }
    let spans = parse_irc(text);
    if spans.is_empty() {
        return;
    }
    ui.spacing_mut().item_spacing.x = 0.0;
    for span in spans {
        let mut fg = span.fg.map(palette_color).unwrap_or(base_color);
        let mut bg = span.bg.map(palette_color);
        if span.reverse {
            let old_fg = fg;
            fg = bg.unwrap_or(Color32::from_rgb(12, 16, 24));
            bg = Some(old_fg);
        }
        let mut rich = RichText::new(span.text).color(fg);
        if span.bold {
            rich = rich.strong();
        }
        if span.italic {
            rich = rich.italics();
        }
        if span.underline {
            rich = rich.underline();
        }
        if span.strikethrough {
            rich = rich.strikethrough();
        }
        if let Some(bg) = bg {
            rich = rich.background_color(bg);
        }
        ui.label(rich);
    }
}

/// Render one chat line with timestamp, colored username and IRC formatting.
pub fn draw_chat_line(
    ui: &mut egui::Ui,
    line: &ChatLine,
    my_username: &str,
    use_irc_colors: bool,
    team_color: Option<i32>,
) {
    let ts = line.timestamp.format("%H:%M:%S").to_string();
    let muted = Color32::from_rgb(130, 140, 160);
    let base_text = Color32::from_rgb(225, 228, 234);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(
            RichText::new(format!("[{ts}]"))
                .monospace()
                .size(11.0)
                .color(Color32::from_rgb(98, 108, 128)),
        );
        match line.kind {
            ChatKind::Join => {
                let who = line.username.as_deref().unwrap_or("");
                ui.label(
                    RichText::new(format!("* {who} has joined"))
                        .italics()
                        .color(Color32::from_rgb(100, 175, 120)),
                );
            }
            ChatKind::Leave => {
                let who = line.username.as_deref().unwrap_or("");
                let suffix = if line.text.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", line.text)
                };
                ui.label(
                    RichText::new(format!("* {who} has left{suffix}"))
                        .italics()
                        .color(Color32::from_rgb(180, 120, 115)),
                );
            }
            ChatKind::Info => {
                ui.label(RichText::new(&line.text).italics().color(muted));
            }
            ChatKind::Error => {
                ui.label(
                    RichText::new(&line.text)
                        .strong()
                        .color(Color32::from_rgb(245, 100, 100)),
                );
            }
            ChatKind::Server => {
                ui.label(
                    RichText::new(&line.text)
                        .monospace()
                        .color(Color32::from_rgb(240, 180, 80)),
                );
            }
            ChatKind::Normal | ChatKind::Battle | ChatKind::Private | ChatKind::Action => {
                let who = line.username.as_deref().unwrap_or("");
                let is_me = !my_username.is_empty() && who.eq_ignore_ascii_case(my_username);
                let name_color = user_name_color(who, is_me, team_color);
                if line.kind == ChatKind::Action {
                    ui.label(RichText::new(format!("* {who}")).strong().color(name_color));
                    ui.label(RichText::new("").color(base_text));
                } else {
                    ui.label(RichText::new(format!("{who}:")).strong().color(name_color));
                }
                let text_color = if is_me {
                    Color32::from_rgb(205, 220, 245)
                } else {
                    base_text
                };
                render_irc_text(ui, &line.text, text_color, use_irc_colors);
            }
        }
    });
}

pub fn is_archive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".7z") || lower.ends_with(".zip")
}
