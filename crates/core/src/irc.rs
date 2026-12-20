// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! IRC / mIRC formatting code parser used for chat rendering.
//!
//! Supports: `\x02` bold, `\x1d` italic, `\x1f` underline, `\x1e` strikethrough,
//! `\x16` reverse, `\x0f` reset, and `\x03` foreground/background colors.

/// The classic 16 color mIRC palette (taken from SpringLobby's chatpanel).
pub const IRC_PALETTE: [[u8; 3]; 16] = [
    [204, 204, 204], // 00 white
    [0, 0, 0],       // 01 black
    [54, 54, 178],   // 02 blue
    [42, 140, 42],   // 03 green
    [195, 59, 59],   // 04 red
    [199, 50, 50],   // 05 brown/red
    [128, 38, 127],  // 06 purple
    [102, 54, 31],   // 07 orange
    [217, 166, 65],  // 08 yellow
    [61, 204, 61],   // 09 light green
    [26, 85, 85],    // 10 teal
    [47, 140, 116],  // 11 cyan
    [69, 69, 230],   // 12 light blue
    [176, 55, 176],  // 13 pink
    [76, 76, 76],    // 14 dark gray
    [149, 149, 149], // 15 gray
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrcSpan {
    pub text: String,
    pub fg: Option<u8>,
    pub bg: Option<u8>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub reverse: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Option<u8>,
    bg: Option<u8>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    reverse: bool,
}

fn parse_color_index(chars: &[char], pos: &mut usize) -> Option<u8> {
    let start = *pos;
    let mut digits = String::new();
    // mIRC color codes are 1 or 2 digits, but tolerate 2 digits max.
    while *pos < chars.len() && digits.len() < 2 && chars[*pos].is_ascii_digit() {
        digits.push(chars[*pos]);
        *pos += 1;
    }
    if digits.is_empty() {
        *pos = start;
        return None;
    }
    digits.parse::<u8>().ok()
}

/// Parse IRC formatting codes into styled spans. Formatting codes are removed
/// from `span.text`. Adjacent characters with identical style are merged.
pub fn parse_irc(input: &str) -> Vec<IrcSpan> {
    let chars: Vec<char> = input.chars().collect();
    let mut spans: Vec<IrcSpan> = Vec::new();
    let mut style = Style::default();
    let mut current = String::new();

    let flush = |spans: &mut Vec<IrcSpan>, current: &mut String, style: Style| {
        if current.is_empty() {
            return;
        }
        let text = std::mem::take(current);
        if let Some(last) = spans.last_mut() {
            if last.fg == style.fg
                && last.bg == style.bg
                && last.bold == style.bold
                && last.italic == style.italic
                && last.underline == style.underline
                && last.strikethrough == style.strikethrough
                && last.reverse == style.reverse
            {
                last.text.push_str(&text);
                return;
            }
        }
        spans.push(IrcSpan {
            text,
            fg: style.fg,
            bg: style.bg,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            strikethrough: style.strikethrough,
            reverse: style.reverse,
        });
    };

    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\u{02}' => {
                flush(&mut spans, &mut current, style);
                style.bold = !style.bold;
                i += 1;
            }
            '\u{1d}' => {
                flush(&mut spans, &mut current, style);
                style.italic = !style.italic;
                i += 1;
            }
            '\u{1f}' => {
                flush(&mut spans, &mut current, style);
                style.underline = !style.underline;
                i += 1;
            }
            '\u{1e}' => {
                flush(&mut spans, &mut current, style);
                style.strikethrough = !style.strikethrough;
                i += 1;
            }
            '\u{16}' => {
                flush(&mut spans, &mut current, style);
                style.reverse = !style.reverse;
                i += 1;
            }
            '\u{0f}' => {
                flush(&mut spans, &mut current, style);
                style = Style::default();
                i += 1;
            }
            '\u{03}' => {
                flush(&mut spans, &mut current, style);
                i += 1;
                let mut fg = parse_color_index(&chars, &mut i);
                let mut bg = None;
                if i < chars.len() && chars[i] == ',' {
                    // Only treat comma as background separator if it is followed by digits.
                    let mut look = i + 1;
                    let candidate = parse_color_index(&chars, &mut look);
                    if candidate.is_some() {
                        i = look;
                        bg = candidate;
                    }
                }
                if fg == Some(99) {
                    fg = None;
                }
                if bg == Some(99) {
                    bg = None;
                }
                if fg.is_some() || bg.is_some() || chars.get(i.wrapping_sub(1)).is_some() {
                    // `\x03` with no numbers resets colors; with numbers sets them.
                    let had_digits = fg.is_some() || bg.is_some();
                    if had_digits {
                        if let Some(f) = fg {
                            if (f as usize) < IRC_PALETTE.len() {
                                style.fg = Some(f);
                            } else {
                                style.fg = None;
                            }
                        } else if chars.get(i.wrapping_sub(1)) != Some(&',') {
                            style.fg = None;
                        }
                        if let Some(b) = bg {
                            if (b as usize) < IRC_PALETTE.len() {
                                style.bg = Some(b);
                            } else {
                                style.bg = None;
                            }
                        }
                    } else {
                        style.fg = None;
                        style.bg = None;
                    }
                }
            }
            '\u{04}' => {
                // Hex color: \x04RRGGBB[,RRGGBB] - consume and ignore (not in 16-color palette)
                flush(&mut spans, &mut current, style);
                i += 1;
                let mut hex = String::new();
                while i < chars.len() && hex.len() < 6 && chars[i].is_ascii_hexdigit() {
                    hex.push(chars[i]);
                    i += 1;
                }
                if hex.len() == 6 {
                    // No RGB storage in IrcSpan; keep default color.
                }
            }
            _ => {
                current.push(c);
                i += 1;
            }
        }
    }
    flush(&mut spans, &mut current, style);
    spans
}

/// Remove all IRC formatting codes, returning plain text.
pub fn strip_irc(input: &str) -> String {
    parse_irc(input).into_iter().map(|s| s.text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_single_span() {
        let spans = parse_irc("hello world");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "hello world");
        assert_eq!(spans[0].fg, None);
        assert!(!spans[0].bold);
    }

    #[test]
    fn bold_toggles() {
        let spans = parse_irc("a\u{02}b\u{02}c");
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].text, "a");
        assert!(!spans[0].bold);
        assert_eq!(spans[1].text, "b");
        assert!(spans[1].bold);
        assert_eq!(spans[2].text, "c");
        assert!(!spans[2].bold);
    }

    #[test]
    fn colors_and_reset() {
        let spans = parse_irc("\u{03}04,01red on black\u{0f}normal");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "red on black");
        assert_eq!(spans[0].fg, Some(4));
        assert_eq!(spans[0].bg, Some(1));
        assert_eq!(spans[1].text, "normal");
        assert_eq!(spans[1].fg, None);
        assert_eq!(spans[1].bg, None);
    }

    #[test]
    fn one_digit_color() {
        let spans = parse_irc("\u{03}02green");
        assert_eq!(spans[0].fg, Some(2));
        assert_eq!(spans[0].text, "green");
    }

    #[test]
    fn color_99_resets_foreground() {
        let spans = parse_irc("\u{03}04red\u{03}99normal");
        assert_eq!(spans[0].fg, Some(4));
        assert_eq!(spans[1].fg, None);
        assert_eq!(spans[1].text, "normal");
    }

    #[test]
    fn strip_removes_codes() {
        assert_eq!(strip_irc("\u{02}bold\u{02} \u{03}01red"), "bold red");
    }

    #[test]
    fn italic_underline_strike() {
        let spans = parse_irc("\u{1d}i\u{1f}u\u{1e}s");
        assert!(spans[0].italic);
        assert!(spans[1].underline);
        assert!(spans[0].italic && spans[1].italic);
        assert!(spans[2].strikethrough);
    }
}
