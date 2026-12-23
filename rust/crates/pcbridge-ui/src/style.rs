//! The palette of `pcbridge/tui/theme.py`, and text that wraps.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

pub const ACCENT: Color = Color::Rgb(0x8e, 0xba, 0xf4);
pub const ACCENT_LIGHT: Color = Color::Rgb(0xb1, 0xcd, 0xf2);
pub const PRIMARY: Color = Color::Rgb(0x37, 0x63, 0xa1);
pub const OK: Color = Color::Rgb(0x8b, 0xc9, 0x97);
pub const WARNING: Color = Color::Rgb(0xdb, 0xb9, 0x70);
pub const ERROR: Color = Color::Rgb(0xeb, 0x8d, 0x8a);
pub const TEXT: Color = Color::Rgb(0xde, 0xde, 0xde);
pub const MUTED: Color = Color::Rgb(0xa8, 0xa8, 0xa8);
pub const DIM: Color = Color::Rgb(0x94, 0x94, 0x94);
pub const PANEL: Color = Color::Rgb(0x22, 0x22, 0x22);
pub const BUTTON: Color = Color::Rgb(0x3d, 0x3d, 0x3d);
pub const SELECTION: Color = Color::Rgb(0x37, 0x37, 0x37);
pub const RUNNING: Color = Color::Rgb(0x30, 0x30, 0x30);
pub const RULE: Color = Color::Rgb(0x42, 0x42, 0x42);
pub const BANNER: Color = Color::Rgb(0xe9, 0xce, 0x94);
pub const INPUT: Color = Color::Rgb(0x1d, 0x1d, 0x1d);
pub const BOX: Color = Color::Rgb(0x1b, 0x1b, 0x1b);
/// Planks not reached yet, and the empty part of a bar.
pub const FUTURE: Color = Color::Rgb(0x4d, 0x4d, 0x4d);
pub const TRACK: Color = Color::Rgb(0x30, 0x30, 0x30);

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub type Rgb = (u8, u8, u8);

#[must_use]
pub fn span(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color))
}

#[must_use]
pub fn bold(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// `a` moved `t` (0 to 1) of the way to `b`.
#[must_use]
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let one = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
    (one(a.0, b.0), one(a.1, b.1), one(a.2, b.2))
}

#[must_use]
pub const fn color(c: Rgb) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

/// `text` cut to `width` cells, with `…` when something is missing.
#[must_use]
pub fn cut(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.into();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + c.to_string().width() + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Word wrap that keeps every span's style. A word longer than a line breaks.
#[must_use]
pub fn wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    // Runs of spaces and runs of other characters, each with its style.
    let mut words: Vec<Vec<(char, Style)>> = Vec::new();
    for part in &line.spans {
        for c in part.content.chars() {
            match words.last_mut() {
                Some(word) if (word[0].0 == ' ') == (c == ' ') => word.push((c, part.style)),
                _ => words.push(vec![(c, part.style)]),
            }
        }
    }
    let cells =
        |word: &[(char, Style)]| -> usize { word.iter().map(|(c, _)| c.to_string().width()).sum() };
    let mut rows: Vec<Vec<(char, Style)>> = vec![Vec::new()];
    for mut word in words {
        let used = cells(rows.last().map_or(&[], Vec::as_slice));
        if used + cells(&word) > width {
            if word[0].0 == ' ' {
                rows.push(Vec::new());
                continue;
            }
            if used > 0 {
                rows.push(Vec::new());
            }
            while cells(&word) > width {
                let rest = word.split_off(width.min(word.len()));
                rows.push(std::mem::replace(&mut word, rest));
                let last = rows.len() - 1;
                if rows[last - 1].is_empty() {
                    rows.swap_remove(last - 1);
                }
                rows.push(Vec::new());
            }
        }
        // A line that was wrapped does not start with the space it broke at.
        let first = rows.len() > 1 && rows.last().is_some_and(Vec::is_empty);
        if !(first && word.first().is_some_and(|(c, _)| *c == ' ')) {
            rows.last_mut().expect("one row").extend(word);
        }
    }
    rows.into_iter()
        .map(|row| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (c, style) in row {
                match spans.last_mut() {
                    Some(last) if last.style == style => last.content.to_mut().push(c),
                    _ => spans.push(Span::styled(c.to_string(), style)),
                }
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, width: usize) -> Vec<String> {
        wrap(&Line::from(span(text.to_owned(), TEXT)), width)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn text_wraps_at_words_and_loses_nothing() {
        assert_eq!(rows("one two three", 8), ["one two ", "three"]);
        assert_eq!(rows("one two three", 7), ["one two", "three"]);
        assert_eq!(rows("abcdefghij kl", 4), ["abcd", "efgh", "ij ", "kl"]);
        assert_eq!(rows("", 4), [""]);
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cut("abcd", 4), "abcd");
    }
}
