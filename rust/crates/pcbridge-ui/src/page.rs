//! One step's page: text flows down it, it scrolls when the terminal is too
//! short, and it remembers what can be clicked.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::style::{BUTTON, MUTED, PRIMARY, TEXT, wrap};

/// Taller than any page gets.
const ROWS: u16 = 200;

pub struct Page<A> {
    buf: Buffer,
    pub hits: Vec<(Rect, A)>,
    left: u16,
    width: u16,
    pub y: u16,
    /// The rows of the item the cursor is on.
    pub cursor: Option<(u16, u16)>,
}

impl<A: Clone> Page<A> {
    #[must_use]
    pub fn new(width: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, ROWS)),
            hits: Vec::new(),
            left: 0,
            width,
            y: 0,
            cursor: None,
        }
    }

    #[must_use]
    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn gap(&mut self) {
        self.y += 1;
    }

    fn row(&mut self, line: &Line<'static>, background: Option<Color>) {
        if self.y >= ROWS {
            return;
        }
        if let Some(color) = background {
            let row = Rect::new(self.left, self.y, self.width, 1);
            self.buf.set_style(row, Style::new().bg(color));
        }
        self.buf.set_line(self.left, self.y, line, self.width);
        self.y += 1;
    }

    /// A paragraph, wrapped.
    pub fn text(&mut self, line: impl Into<Line<'static>>) {
        for row in wrap(&line.into(), self.width.into()) {
            self.row(&row, None);
        }
    }

    /// One row, cut at the edge; over `background` when it is chosen or runs.
    pub fn single(&mut self, line: impl Into<Line<'static>>, background: Option<Color>) {
        self.row(&line.into(), background);
    }

    /// Text on a dark panel of its own.
    pub fn boxed(&mut self, lines: &[Line<'static>], background: Color) {
        for line in lines {
            for mut row in wrap(line, usize::from(self.width.saturating_sub(2))) {
                row.spans.insert(0, Span::raw(" "));
                self.row(&row, Some(background));
            }
        }
    }

    /// The rows from `from` to here do `action` when clicked.
    pub fn click(&mut self, from: u16, action: A) {
        let area = Rect::new(self.left, from, self.width, self.y - from);
        self.hits.push((area, action));
    }

    /// The scroll nearest to `scroll` that shows the cursor's item.
    #[must_use]
    pub fn follow(&self, scroll: u16, height: u16) -> u16 {
        self.cursor.map_or(scroll, |(top, bottom)| {
            scroll.max(bottom.saturating_sub(height)).min(top)
        })
    }

    /// Two columns side by side, or one under the other when `stacked`.
    pub fn columns(
        &mut self,
        first: u16,
        stacked: bool,
        a: impl FnOnce(&mut Self),
        b: impl FnOnce(&mut Self),
    ) {
        if stacked {
            a(self);
            self.gap();
            b(self);
            return;
        }
        let (left, width, top) = (self.left, self.width, self.y);
        self.width = first.min(width);
        a(self);
        let bottom = self.y;
        (self.left, self.width, self.y) = (left + first, width.saturating_sub(first), top);
        b(self);
        (self.left, self.width, self.y) = (left, width, self.y.max(bottom));
    }

    /// Direct drawing, for the logo.
    pub fn draw(&mut self, height: u16, paint: impl FnOnce(&mut Buffer, u16, u16)) {
        paint(&mut self.buf, self.left, self.y);
        self.y += height;
    }

    /// Copies the part that fits to the screen and returns how far it can scroll.
    pub fn show(self, screen: &mut Buffer, area: Rect, scroll: u16) -> (u16, Vec<(Rect, A)>) {
        let most = self.y.saturating_sub(area.height);
        let scroll = scroll.min(most);
        for y in 0..area.height.min(self.y) {
            for x in 0..area.width {
                screen[(area.x + x, area.y + y)] = self.buf[(x, y + scroll)].clone();
            }
        }
        let shown = Rect::new(0, scroll, area.width, area.height);
        let hits = self.hits.into_iter().filter_map(|(hit, action)| {
            let hit = hit.intersection(shown);
            (!hit.is_empty()).then(|| {
                (
                    Rect::new(
                        area.x + hit.x,
                        area.y + hit.y - scroll,
                        hit.width,
                        hit.height,
                    ),
                    action,
                )
            })
        });
        (most, hits.collect())
    }
}

pub struct Button<A> {
    pub label: &'static str,
    pub key: &'static str,
    pub action: A,
    pub primary: bool,
}

/// Buttons in a row, the key after each label in a quieter gray.
pub fn buttons<A: Clone>(buf: &mut Buffer, x: u16, y: u16, row: &[Button<A>]) -> Vec<(Rect, A)> {
    let mut at = x;
    let mut hits = Vec::new();
    for button in row {
        let back = if button.primary { PRIMARY } else { BUTTON };
        let base = Style::new().fg(TEXT).bg(back);
        let label = if button.primary {
            base.add_modifier(Modifier::BOLD)
        } else {
            base
        };
        let line = Line::from(vec![
            Span::styled(format!("  {}", button.label), label),
            Span::styled(format!(" {}  ", button.key), base.fg(MUTED)),
        ]);
        let width = line.width() as u16;
        if at + width > buf.area.right() {
            break;
        }
        buf.set_line(at, y, &line, width);
        hits.push((Rect::new(at, y, width, 1), button.action.clone()));
        at += width + 1;
    }
    hits
}

/// `text`, padded with spaces to `width` cells.
#[must_use]
pub fn pad(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
}
