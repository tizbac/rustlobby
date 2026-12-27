// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{SendError, Sender};
use egui::{Color32, RichText};
use lobby_core::{parse_irc, strip_irc, ChatKind, ChatLine, IRC_PALETTE};
use lobby_protocol::StartRect;

/// Callback used to wake the UI event loop from background threads.
pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// Sender wrapper that wakes the UI event loop after successfully queueing a
/// message, so idle windows do not need a periodic repaint poll.
pub struct WakeSender<T> {
    tx: Sender<T>,
    wake: WakeFn,
}

impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            wake: self.wake.clone(),
        }
    }
}

impl<T> WakeSender<T> {
    pub fn new(tx: Sender<T>, wake: WakeFn) -> Self {
        Self { tx, wake }
    }

    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        let result = self.tx.send(value);
        if result.is_ok() {
            (self.wake)();
        }
        result
    }
}

/// User-specific default content directory for game files.
///
/// This intentionally uses a directory in the current user's home, not a
/// system-wide installation path:
/// * Linux/macOS: `$HOME/.spring`
/// * Windows: `%USERPROFILE%\Documents\My Games\Spring`
pub fn default_spring_root() -> PathBuf {
    if cfg!(windows) {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return PathBuf::from(profile)
                    .join("Documents")
                    .join("My Games")
                    .join("Spring");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join("Documents")
                    .join("My Games")
                    .join("Spring");
            }
        }
        return PathBuf::from(".spring");
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".spring");
        }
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
    // RustLobby uses a fixed dark theme regardless of the OS/browser theme.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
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

/// Free bytes available to the current user on the filesystem containing
/// `path` (Unix `statvfs`). Returns `None` when unavailable/unsupported.
pub fn free_space_bytes(path: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        let frsize = if st.f_frsize > 0 {
            st.f_frsize as u64
        } else {
            st.f_bsize as u64
        };
        Some(st.f_bavail as u64 * frsize)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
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

pub const EMOTICON_BUTTONS: &[(&str, [u8; 3])] = &[
    ("😀", [255, 210, 80]),
    ("😊", [255, 210, 80]),
    ("😉", [255, 160, 210]),
    ("😢", [100, 170, 255]),
    ("😛", [255, 150, 70]),
    ("😮", [255, 210, 80]),
    ("😎", [80, 190, 255]),
    ("😠", [255, 90, 90]),
    ("😇", [255, 225, 120]),
    ("😕", [255, 210, 80]),
    ("😆", [255, 210, 80]),
    ("👍", [110, 210, 130]),
    ("👎", [240, 120, 120]),
    ("♥", [255, 80, 110]),
    ("⚡", [255, 225, 90]),
    ("🔥", [255, 130, 50]),
    ("🎉", [255, 170, 220]),
    ("💀", [200, 205, 215]),
    ("✅", [110, 210, 130]),
    ("❌", [240, 100, 100]),
];

/// ASCII emoticons mapped to colored Unicode emoticons (longest first).
const ASCII_EMOTES: &[(&str, &str, [u8; 3])] = &[
    (":'(", "😢", [100, 170, 255]),
    (";'(", "😢", [100, 170, 255]),
    (":-)", "😊", [255, 210, 80]),
    (":-D", "😀", [255, 210, 80]),
    (":-(", "☹", [130, 180, 255]),
    (":-P", "😛", [255, 150, 70]),
    (":-p", "😛", [255, 150, 70]),
    (":-O", "😮", [255, 210, 80]),
    (":-o", "😮", [255, 210, 80]),
    (">:(", "😠", [255, 90, 90]),
    ("O:)", "😇", [255, 225, 120]),
    (":)", "😊", [255, 210, 80]),
    ("=)", "😊", [255, 210, 80]),
    (";)", "😉", [255, 160, 210]),
    (";-)", "😉", [255, 160, 210]),
    (":D", "😀", [255, 210, 80]),
    ("xD", "😆", [255, 210, 80]),
    ("XD", "😆", [255, 210, 80]),
    (":(", "☹", [130, 180, 255]),
    (":P", "😛", [255, 150, 70]),
    (":p", "😛", [255, 150, 70]),
    (":O", "😮", [255, 210, 80]),
    (":o", "😮", [255, 210, 80]),
    (":|", "😐", [200, 208, 220]),
    ("B)", "😎", [80, 190, 255]),
    ("8)", "😎", [80, 190, 255]),
    (":S", "😕", [255, 210, 80]),
    (":s", "😕", [255, 210, 80]),
    ("<3", "♥", [255, 80, 110]),
];

fn emoji_color(ch: char) -> Option<Color32> {
    let rgb = match ch {
        '😀' | '😊' | '😮' | '😕' | '😆' => [255, 210, 80],
        '😉' => [255, 160, 210],
        '😢' => [100, 170, 255],
        '😛' => [255, 150, 70],
        '😎' => [80, 190, 255],
        '😠' | '😡' => [255, 90, 90],
        '😇' => [255, 225, 120],
        '😐' => [200, 208, 220],
        '😅' | '😂' => [255, 220, 90],
        '😴' => [160, 180, 230],
        '☺' => [255, 210, 80],
        '☹' | '🙁' => [130, 180, 255],
        '♥' | '❤' => [255, 80, 100],
        '⚡' => [255, 225, 90],
        '👍' | '✅' => [110, 210, 130],
        '👎' | '❌' => [240, 110, 110],
        '🔥' => [255, 130, 50],
        '🎉' => [255, 170, 220],
        '💀' => [200, 205, 215],
        '★' => [255, 205, 100],
        '☀' => [255, 220, 90],
        '☁' | '❄' => [170, 200, 230],
        '☂' => [130, 170, 240],
        '☕' => [205, 160, 110],
        '☠' => [200, 205, 215],
        '✨' => [255, 235, 150],
        '🎮' => [120, 190, 255],
        '🤖' => [140, 200, 220],
        _ => return None,
    };
    Some(Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
}

fn ascii_emote_at(text: &str, i: usize) -> Option<(usize, &'static str, Color32)> {
    let before_ok = i == 0
        || text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_whitespace());
    if !before_ok {
        return None;
    }
    let rest = &text[i..];
    for (pattern, glyph, rgb) in ASCII_EMOTES {
        if rest.starts_with(pattern) {
            let after = &rest[pattern.len()..];
            let after_ok = after.is_empty()
                || after.chars().next().is_some_and(|c| c.is_whitespace());
            if after_ok {
                return Some((
                    pattern.len(),
                    glyph,
                    Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                ));
            }
        }
    }
    None
}

fn match_emote_at(text: &str, i: usize) -> Option<(usize, &str, Color32)> {
    if let Some(found) = ascii_emote_at(text, i) {
        return Some(found);
    }
    let rest = &text[i..];
    let ch = rest.chars().next()?;
    if let Some(color) = emoji_color(ch) {
        let mut len = ch.len_utf8();
        if rest[len..].starts_with('\u{fe0f}') {
            len += '\u{fe0f}'.len_utf8();
        }
        return Some((len, &rest[..len], color));
    }
    None
}

/// Replace classic ASCII emoticons (`:)`, `:(`, `:D`, ...), surrounded by
/// spaces/string boundaries, with their UTF-8 emoji forms for outgoing chat.
pub fn ascii_emoticons_to_utf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some((len, glyph, _)) = ascii_emote_at(text, i) {
            out.push_str(glyph);
            i += len;
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn push_emote_text(job: &mut egui::text::LayoutJob, text: &str, base_format: &egui::text::TextFormat) {
    let mut plain = String::new();
    let mut i = 0;
    while i < text.len() {
        if let Some((len, glyph, color)) = match_emote_at(text, i) {
            if !plain.is_empty() {
                job.append(&plain, 0.0, base_format.clone());
                plain.clear();
            }
            let mut fmt = base_format.clone();
            fmt.color = color;
            job.append(glyph, 0.0, fmt);
            i += len;
        } else {
            let ch = text[i..].chars().next().unwrap();
            plain.push(ch);
            i += ch.len_utf8();
        }
    }
    if !plain.is_empty() {
        job.append(&plain, 0.0, base_format.clone());
    }
}

/// Row of clickable colored emoticons that insert UTF-8 emoji into the chat input.
pub fn emoticon_picker_row(ui: &mut egui::Ui, input: &mut String) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Emoticons:")
                .size(10.0)
                .color(Color32::from_rgb(130, 140, 160)),
        );
        for (glyph, rgb) in EMOTICON_BUTTONS {
            let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            if ui
                .add(
                    egui::Button::new(RichText::new(*glyph).color(color).size(14.0))
                        .frame(false)
                        .min_size(egui::vec2(20.0, 18.0)),
                )
                .on_hover_text(format!("Send {glyph}"))
                .clicked()
            {
                input.push_str(glyph);
            }
        }
    });
}

fn push_irc_to_job(
    job: &mut egui::text::LayoutJob,
    text: &str,
    base_color: Color32,
    use_irc_colors: bool,
    font_id: &egui::FontId,
) {
    if !use_irc_colors {
        let fmt = egui::text::TextFormat {
            font_id: font_id.clone(),
            color: base_color,
            ..Default::default()
        };
        push_emote_text(job, &strip_irc(text), &fmt);
        return;
    }
    let spans = parse_irc(text);
    if spans.is_empty() {
        return;
    }
    for span in spans {
        let mut fg = span.fg.map(palette_color).unwrap_or(base_color);
        let mut bg = span.bg.map(palette_color);
        if span.reverse {
            let old_fg = fg;
            fg = bg.unwrap_or(Color32::from_rgb(12, 16, 24));
            bg = Some(old_fg);
        }
        let mut fmt = egui::text::TextFormat {
            font_id: font_id.clone(),
            color: fg,
            italics: span.italic,
            ..Default::default()
        };
        if span.underline {
            fmt.underline = egui::Stroke::new(1.0, fg);
        }
        if span.strikethrough {
            fmt.strikethrough = egui::Stroke::new(1.0, fg);
        }
        if let Some(bg) = bg {
            fmt.background = bg;
        }
        push_emote_text(job, &span.text, &fmt);
    }
}

/// Render one chat line as a single wrapped monospace text layout with
/// timestamp, colored username and IRC formatting.
pub fn draw_chat_line(
    ui: &mut egui::Ui,
    line: &ChatLine,
    my_username: &str,
    use_irc_colors: bool,
    team_color: Option<i32>,
) {
    let base_font = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Monospace)
        .cloned()
        .unwrap_or_else(|| egui::FontId::monospace(12.0));
    let ts_font = egui::FontId::monospace((base_font.size - 1.0).max(9.0));
    let ts = line.timestamp.format("%H:%M:%S").to_string();
    let muted = Color32::from_rgb(130, 140, 160);
    let base_text = Color32::from_rgb(225, 228, 234);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(60.0);

    // Timestamp.
    job.append(
        &format!("[{ts}] "),
        0.0,
        egui::text::TextFormat {
            font_id: ts_font,
            color: Color32::from_rgb(98, 108, 128),
            ..Default::default()
        },
    );

    let plain = |text: &str, color: Color32, italic: bool| {
        let mut fmt = egui::text::TextFormat {
            font_id: base_font.clone(),
            color,
            ..Default::default()
        };
        fmt.italics = italic;
        (text.to_string(), fmt)
    };

    match line.kind {
        ChatKind::Join => {
            let who = line.username.as_deref().unwrap_or("");
            let (t, f) = plain(
                &format!("* {who} has joined"),
                Color32::from_rgb(100, 175, 120),
                true,
            );
            job.append(&t, 0.0, f);
        }
        ChatKind::Leave => {
            let who = line.username.as_deref().unwrap_or("");
            let suffix = if line.text.is_empty() {
                String::new()
            } else {
                format!(" ({})", line.text)
            };
            let (t, f) = plain(
                &format!("* {who} has left{suffix}"),
                Color32::from_rgb(180, 120, 115),
                true,
            );
            job.append(&t, 0.0, f);
        }
        ChatKind::Info => {
            let (t, f) = plain(&line.text, muted, true);
            job.append(&t, 0.0, f);
        }
        ChatKind::Error => {
            let (t, f) = plain(&line.text, Color32::from_rgb(245, 100, 100), false);
            job.append(&t, 0.0, f);
        }
        ChatKind::Server => {
            let (t, f) = plain(&line.text, Color32::from_rgb(240, 180, 80), false);
            job.append(&t, 0.0, f);
        }
        ChatKind::Normal | ChatKind::Battle | ChatKind::Private | ChatKind::Action => {
            let who = line.username.as_deref().unwrap_or("");
            let is_me = !my_username.is_empty() && who.eq_ignore_ascii_case(my_username);
            let name_color = user_name_color(who, is_me, team_color);
            let prefix = if line.kind == ChatKind::Action {
                format!("* {who} ")
            } else {
                format!("{who}: ")
            };
            job.append(
                &prefix,
                0.0,
                egui::text::TextFormat {
                    font_id: base_font.clone(),
                    color: name_color,
                    ..Default::default()
                },
            );
            let text_color = if is_me {
                Color32::from_rgb(205, 220, 245)
            } else {
                base_text
            };
            push_irc_to_job(
                &mut job,
                &line.text,
                text_color,
                use_irc_colors,
                &base_font,
            );
        }
    }
    ui.add(egui::Label::new(job).wrap());
}

pub fn is_archive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".7z") || lower.ends_with(".zip")
}

pub fn startbox_color(ally: u8) -> Color32 {
    const COLORS: [[u8; 3]; 8] = [
        [255, 90, 90],
        [90, 160, 255],
        [100, 220, 120],
        [255, 210, 80],
        [230, 110, 255],
        [80, 220, 220],
        [255, 150, 70],
        [200, 200, 200],
    ];
    let c = COLORS[(ally as usize) % COLORS.len()];
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Fit a rectangle with the given aspect ratio (width/height) inside `outer`,
/// centered. Used to letterbox rectangular map previews with black padding
/// instead of stretching them into a square.
pub fn fit_aspect_rect(outer: egui::Rect, aspect: f32) -> egui::Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let outer_aspect = outer.width() / outer.height().max(0.001);
    if aspect > outer_aspect {
        let h = outer.width() / aspect;
        let y = outer.center().y - h * 0.5;
        egui::Rect::from_min_size(egui::pos2(outer.left(), y), egui::vec2(outer.width(), h))
    } else {
        let w = outer.height() * aspect;
        let x = outer.center().x - w * 0.5;
        egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(w, outer.height()))
    }
}

/// Draw a minimap preview (or placeholder) with optional start rectangle overlays.
/// Rectangular maps are fitted inside the square slot with black padding.
/// Returns the interaction response for the actual map image rect.
pub fn draw_map_preview(
    ui: &mut egui::Ui,
    preview: Option<&crate::app::MapPreviewTex>,
    map_name: &str,
    size: f32,
    start_rects: Option<&std::collections::BTreeMap<u8, StartRect>>,
) -> egui::Response {
    let sense = if start_rects.is_some() {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let (slot, _slot_resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(slot);
    painter.rect_filled(slot, 4.0, Color32::BLACK);
    let rect = if let Some(p) = preview {
        let image_rect = fit_aspect_rect(slot, p.aspect);
        painter.image(
            p.texture.id(),
            image_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        image_rect
    } else {
        let text = if map_name.trim().is_empty() {
            "No map"
        } else if map_name.contains(' ') && map_name.chars().count() > 24 {
            "Loading preview..."
        } else {
            map_name
        };
        painter.text(
            slot.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(11.0),
            Color32::from_rgb(140, 150, 170),
        );
        slot
    };
    painter.rect_stroke(
        slot,
        4.0,
        egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
        egui::StrokeKind::Inside,
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with(("map_preview_interact", map_name, size as i32)),
        sense,
    );
    if let Some(rects) = start_rects {
        let now = ui.ctx().input(|i| i.time);
        for (ally, r) in rects {
            let x0 = rect.left() + rect.width() * (r.left as f32 / 200.0).clamp(0.0, 1.0);
            let y0 = rect.top() + rect.height() * (r.top as f32 / 200.0).clamp(0.0, 1.0);
            let x1 = rect.left() + rect.width() * (r.right as f32 / 200.0).clamp(0.0, 1.0);
            let y1 = rect.top() + rect.height() * (r.bottom as f32 / 200.0).clamp(0.0, 1.0);
            let rr = egui::Rect::from_min_max(egui::pos2(x0.min(x1), y0.min(y1)), egui::pos2(x0.max(x1), y0.max(y1)));
            let color = startbox_color(*ally);
            let pulse = 0.75 + 0.25 * (now * 2.0).sin() as f32;
            painter.rect_filled(
                rr,
                1.0,
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 35),
            );
            painter.rect_stroke(
                rr,
                1.0,
                egui::Stroke::new(1.5, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (220.0 * pulse) as u8)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rr.min + egui::vec2(4.0, 3.0),
                egui::Align2::LEFT_TOP,
                format!("Ally {ally}"),
                egui::FontId::proportional(10.0),
                color,
            );
        }
    }
    response
}

/// Draw an interactive software-rendered 3D heightfield preview using the
/// heightmap (vertices/lookup) and the minimap texture (UV + colors).
/// Drag rotates, mouse wheel zooms.
pub fn draw_terrain_3d(
    ui: &mut egui::Ui,
    minimap: Option<&crate::app::MapPreviewTex>,
    height: Option<&crate::app::HeightmapRaw>,
    map_name: &str,
    size: f32,
    yaw: &mut f32,
    pitch: &mut f32,
    zoom: &mut f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(10, 14, 22));
    if response.dragged() {
        let delta = response.drag_delta();
        *yaw += delta.x * 0.012;
        *pitch = (*pitch - delta.y * 0.01).clamp(0.12, 1.45);
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            *zoom = (*zoom * (1.0 + scroll * 0.0015)).clamp(0.45, 2.6);
        }
    }
    let (Some(preview), Some(hm)) = (minimap, height) else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if minimap.is_none() {
                "Loading minimap..."
            } else {
                "Loading heightmap..."
            },
            egui::FontId::proportional(11.0),
            Color32::from_rgb(140, 150, 170),
        );
        painter.text(
            rect.left_bottom() + egui::vec2(6.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            &map_name,
            egui::FontId::proportional(10.0),
            Color32::from_rgb(120, 130, 150),
        );
        return response;
    };
    if hm.width < 2 || hm.height < 2 || hm.values.len() < (hm.width * hm.height) as usize {
        return response;
    }

    let hw = hm.width as usize;
    let hh = hm.height as usize;
    let sample = |u: f32, v: f32| -> f32 {
        let x = ((u * (hw.saturating_sub(1)) as f32).round() as usize).min(hw - 1);
        let y = ((v * (hh.saturating_sub(1)) as f32).round() as usize).min(hh - 1);
        hm.values[y * hw + x] as f32
    };
    let (mut min_h, mut max_h) = (u16::MAX, 0u16);
    // Subsample min/max for speed on large heightmaps.
    let stride = (hm.values.len() / 4096).max(1);
    for v in hm.values.iter().step_by(stride) {
        min_h = min_h.min(*v);
        max_h = max_h.max(*v);
    }
    let range = (max_h.saturating_sub(min_h)).max(1) as f32;

    let n: usize = 56;
    let map_aspect = if hw > 1 && hh > 1 {
        (hw - 1) as f32 / (hh - 1) as f32
    } else {
        preview.aspect
    };
    let (half_w, half_h) = if map_aspect >= 1.0 {
        (1.0, 1.0 / map_aspect)
    } else {
        (map_aspect, 1.0)
    };
    let (cy, sy) = ((*yaw).cos(), (*yaw).sin());
    let (cp, sp) = ((*pitch).cos(), (*pitch).sin());
    let scale = size * 0.40 * *zoom;
    let center = rect.center() + egui::vec2(0.0, size * 0.04);
    // Scale heights from the map's real world vertical range relative to its
    // world width, with a consistent 4x vertical exaggeration so relief stays
    // legible in the small preview while flat and tall maps keep their true
    // relative proportions. Heightmap samples map linearly across
    // [min_height, max_height]; normalize to the sampled extent so the peak
    // uses the full geometry range.
    let world_span = if hm.map_width > 0 && hm.map_height > 0 {
        hm.map_width.max(hm.map_height) as f32
    } else {
        // Fallback when map info is unavailable: heightmap samples are 8
        // world units apart (matching UnitSync's width calculation).
        (hw.max(hh).saturating_sub(1) as f32 * 8.0).max(1.0)
    };
    let declared_span = if hm.max_height > hm.min_height {
        hm.max_height - hm.min_height
    } else {
        0.0
    };
    let sampled_world_span = (range / (u16::MAX as f32)) * declared_span;
    let height_scale = if declared_span > 0.0 {
        // Full preview width is 2.0 normalized units; 4x vertical
        // exaggeration keeps typical map relief visible at preview size.
        const HEIGHT_EXAGGERATION: f32 = 4.0;
        (2.0 * sampled_world_span / world_span * HEIGHT_EXAGGERATION).clamp(0.05, 1.15)
    } else {
        0.35
    };
    let ln = (-0.45f32 * -0.45 + 0.78 * 0.78 + 0.43 * 0.43).sqrt();
    let light = (-0.45 / ln, 0.78 / ln, 0.43 / ln);
    // Spring's water plane is hard-coded at world height 0. Only maps whose
    // terrain actually dips below zero have water; maps entirely at/above
    // zero (or with unknown height range) get no water layer at all.
    let water_level = if hm.min_height < 0.0 && hm.max_height > hm.min_height {
        let span = hm.max_height - hm.min_height;
        // Heightmap samples are normally in [0, 65535] mapped across
        // [min_height, max_height]; convert world height 0 to that sample
        // space, then to the normalized display range used by `heights`.
        let water_sample = (-hm.min_height / span) * (u16::MAX as f32);
        let w = (water_sample - min_h as f32) / range;
        if w >= 0.0 && hm.max_height > 0.0 {
            Some(w.clamp(0.0, 1.0))
        } else if hm.max_height <= 0.0 {
            // Entire map is below the water plane.
            Some(1.0)
        } else {
            None
        }
    } else {
        None
    };

    let project = |x: f32, z: f32, y: f32| -> (egui::Pos2, f32) {
        let x1 = x * cy - z * sy;
        let z1 = x * sy + z * cy;
        let y2 = y * cp - z1 * sp;
        let z2 = y * sp + z1 * cp;
        (center + egui::vec2(x1 * scale, -y2 * scale), z2)
    };

    let mut grid: Vec<(egui::Pos2, f32, egui::Pos2)> = Vec::with_capacity((n + 1) * (n + 1));
    let mut heights = Vec::with_capacity((n + 1) * (n + 1));
    let mut xzs: Vec<(f32, f32)> = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0..=n {
        let v = j as f32 / n as f32;
        for i in 0..=n {
            let u = i as f32 / n as f32;
            let hn = ((sample(u, v) - min_h as f32) / range).clamp(0.0, 1.0);
            heights.push(hn);
            let x = (u * 2.0 - 1.0) * half_w;
            let z = (v * 2.0 - 1.0) * half_h;
            xzs.push((x, z));
            let (pos, z2) = project(x, z, (hn - 0.5) * height_scale);
            grid.push((pos, z2, egui::pos2(u, v)));
        }
    }

    struct Cell {
        depth: f32,
        i: usize,
        j: usize,
    }
    let mut cells: Vec<Cell> = Vec::with_capacity(n * n);
    let width = n + 1;
    for j in 0..n {
        for i in 0..n {
            let a = j * width + i;
            let b = j * width + i + 1;
            let c = (j + 1) * width + i;
            let d = (j + 1) * width + i + 1;
            let depth = (grid[a].1 + grid[b].1 + grid[c].1 + grid[d].1) * 0.25;
            cells.push(Cell { depth, i, j });
        }
    }
    cells.sort_by(|a, b| a.depth.partial_cmp(&b.depth).unwrap_or(std::cmp::Ordering::Equal));

    let mut mesh = egui::Mesh::with_texture(preview.texture.id());
    mesh.reserve_vertices(n * n * 4);
    mesh.reserve_triangles(n * n * 2);
    for cell in &cells {
        let i = cell.i;
        let j = cell.j;
        let idx = |i: usize, j: usize| j * width + i;
        let a = idx(i, j);
        let b = idx(i + 1, j);
        let c = idx(i, j + 1);
        let d = idx(i + 1, j + 1);
        // Slope-based normal for simple directional lighting.
        let h00 = heights[a];
        let h10 = heights[b];
        let h01 = heights[c];
        let h11 = heights[d];
        let dhu = ((h10 + h11) - (h00 + h01)) * 0.5 * 4.0;
        let dhv = ((h01 + h11) - (h00 + h10)) * 0.5 * 4.0;
        let nl = ((-dhu) * (-dhu) + 1.0 + (-dhv) * (-dhv)).sqrt();
        let normal = (-dhu / nl, 1.0 / nl, -dhv / nl);
        let dot = normal.0 * light.0 + normal.1 * light.1 + normal.2 * light.2;
        let shade = (0.42f32 + 0.58 * dot.max(0.0)).clamp(0.25, 1.0);
        let shade_u8 = (255.0f32 * shade).min(255.0) as u8;
        let underwater = water_level.is_some_and(|w| (h00 + h10 + h01 + h11) * 0.25 < w);
        let col = if underwater {
            let tint = |c: u8, t: u8, amount: f32| -> u8 {
                (c as f32 * (1.0 - amount) + t as f32 * amount).min(255.0) as u8
            };
            Color32::from_rgb(
                tint(shade_u8, 70, 0.48),
                tint(shade_u8, 155, 0.48),
                tint(shade_u8, 215, 0.48),
            )
        } else {
            Color32::from_rgb(shade_u8, shade_u8, shade_u8)
        };
        let base = mesh.vertices.len() as u32;
        for k in [a, b, c, d] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: grid[k].0,
                uv: grid[k].2,
                color: col,
            });
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
    if let Some(water_n) = water_level {
        let wy = (water_n - 0.5) * height_scale;
        let water_color = Color32::from_rgba_unmultiplied(48, 132, 205, 86);
        let width = n + 1;
        let idx = |i: usize, j: usize| j * width + i;
        // Draw a translucent flat water surface only over submerged cells.
        for cell in &cells {
            let i = cell.i;
            let j = cell.j;
            let a = idx(i, j);
            let b = idx(i + 1, j);
            let c = idx(i, j + 1);
            let d = idx(i + 1, j + 1);
            // Include any cell that touches the water, including shoreline
            // cells that are only partially submerged.
            if [heights[a], heights[b], heights[c], heights[d]]
                .iter()
                .all(|&h| h >= water_n)
            {
                continue;
            }
            let mut pts = Vec::with_capacity(4);
            for k in [a, b, d, c] {
                let (x, z) = xzs[k];
                pts.push(project(x, z, wy).0);
            }
            painter.add(egui::Shape::convex_polygon(
                pts,
                water_color,
                egui::Stroke::NONE,
            ));
        }
    }
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0, Color32::from_rgb(55, 66, 88)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.left_bottom() + egui::vec2(6.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{map_name} — drag: rotate, wheel: zoom"),
        egui::FontId::proportional(10.0),
        Color32::from_rgb(160, 175, 200),
    );
    response
}

/// Placeholder shown in place of a map preview when the map is not installed.
/// Draws a clickable download icon (arrow into a tray) and, for larger tiles,
/// a short label. Returns true when clicked.
pub fn draw_missing_map_prompt(ui: &mut egui::Ui, map_name: &str, size: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(
            if hovered { 1.5 } else { 1.0 },
            if hovered {
                Color32::from_rgb(255, 205, 110)
            } else {
                Color32::from_rgb(75, 86, 108)
            },
        ),
        egui::StrokeKind::Inside,
    );
    let large = size >= 90.0;
    let scale = (size / 150.0).clamp(0.42, 0.9);
    let center = if large {
        egui::pos2(rect.center().x, rect.top() + size * 0.42)
    } else {
        rect.center()
    };
    let icon_color = if hovered {
        Color32::from_rgb(255, 210, 115)
    } else {
        Color32::from_rgb(235, 190, 105)
    };
    let stroke = egui::Stroke::new((2.2 * scale).max(1.4), icon_color);
    // Down arrow shaft.
    painter.line_segment(
        [
            egui::pos2(center.x, center.y - 13.0 * scale),
            egui::pos2(center.x, center.y + 5.0 * scale),
        ],
        stroke,
    );
    // Arrow head.
    painter.line_segment(
        [
            egui::pos2(center.x - 8.0 * scale, center.y - 2.0 * scale),
            egui::pos2(center.x, center.y + 6.0 * scale),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x + 8.0 * scale, center.y - 2.0 * scale),
            egui::pos2(center.x, center.y + 6.0 * scale),
        ],
        stroke,
    );
    // Tray.
    let tray_l = center.x - 13.0 * scale;
    let tray_r = center.x + 13.0 * scale;
    let tray_y = center.y + 12.0 * scale;
    let tray_top = center.y + 6.0 * scale;
    painter.line_segment(
        [egui::pos2(tray_l, tray_top), egui::pos2(tray_l, tray_y)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(tray_l, tray_y), egui::pos2(tray_r, tray_y)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(tray_r, tray_y), egui::pos2(tray_r, tray_top)],
        stroke,
    );

    if large {
        let short_name: String = if map_name.chars().count() > 28 {
            let mut s: String = map_name.chars().take(27).collect();
            s.push_str("...");
            s
        } else {
            map_name.to_string()
        };
        painter.text(
            egui::pos2(rect.center().x, rect.top() + size * 0.68),
            egui::Align2::CENTER_TOP,
            "Download map",
            egui::FontId::proportional((13.0 * scale + 2.0).clamp(11.0, 14.0)),
            icon_color,
        );
        painter.text(
            egui::pos2(rect.center().x, rect.top() + size * 0.79),
            egui::Align2::CENTER_TOP,
            short_name,
            egui::FontId::proportional(10.0),
            Color32::from_rgb(160, 175, 200),
        );
    }
    let resp = resp.on_hover_text(format!(
        "Map '{map_name}' is not installed. Click to download it."
    ));
    resp.clicked()
}

/// Progress indicator shown in place of the download icon while a map is
/// downloading. Returns the allocated hover/click response.
pub fn draw_map_download_progress(
    ui: &mut egui::Ui,
    map_name: &str,
    frac: f32,
    size: f32,
) -> egui::Response {
    let frac = frac.clamp(0.0, 1.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let amber = Color32::from_rgb(235, 190, 105);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.5, amber),
        egui::StrokeKind::Inside,
    );
    let pct = (frac * 100.0).round() as u32;
    let large = size >= 90.0;
    if large {
        painter.text(
            egui::pos2(rect.center().x, rect.top() + size * 0.20),
            egui::Align2::CENTER_TOP,
            "Downloading map",
            egui::FontId::proportional(13.0),
            amber,
        );
        let short_name: String = if map_name.chars().count() > 28 {
            let mut s: String = map_name.chars().take(27).collect();
            s.push_str("...");
            s
        } else {
            map_name.to_string()
        };
        painter.text(
            egui::pos2(rect.center().x, rect.top() + size * 0.32),
            egui::Align2::CENTER_TOP,
            short_name,
            egui::FontId::proportional(10.0),
            Color32::from_rgb(160, 175, 200),
        );
        painter.text(
            egui::pos2(rect.center().x, rect.top() + size * 0.52),
            egui::Align2::CENTER_CENTER,
            format!("{pct}%"),
            egui::FontId::monospace(16.0),
            amber,
        );
    } else {
        painter.text(
            egui::pos2(rect.center().x, rect.center().y - 3.0),
            egui::Align2::CENTER_CENTER,
            format!("{pct}%"),
            egui::FontId::monospace(9.0),
            amber,
        );
    }
    let bar_h = (size * 0.12).clamp(4.0, 8.0);
    let bar_margin = if large { 14.0 } else { 4.0 };
    let bar_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.left() + bar_margin,
            rect.bottom() - bar_h - bar_margin,
        ),
        egui::vec2((rect.width() - bar_margin * 2.0).max(4.0), bar_h),
    );
    painter.rect_filled(bar_rect, 2.0, Color32::from_rgb(45, 54, 72));
    if frac > 0.0 {
        let fill = egui::Rect::from_min_size(
            bar_rect.min,
            egui::vec2(bar_rect.width() * frac, bar_rect.height()),
        );
        painter.rect_filled(fill, 2.0, amber);
    }
    resp.on_hover_text(format!(
        "Downloading map '{}': {}%",
        map_name, pct
    ))
}

#[cfg(all(test, unix))]
mod disk_tests {
    #[test]
    fn temp_dir_free_space_is_reported() {
        let path = std::env::temp_dir();
        assert!(crate::util::free_space_bytes(&path).is_some());
    }
}
