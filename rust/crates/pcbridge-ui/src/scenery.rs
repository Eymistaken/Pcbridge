//! What moves: the stars, the bridge between this pc and the agents, the logo.

use std::f64::consts::PI;
use std::sync::LazyLock;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::style::{ACCENT, ACCENT_LIGHT, DIM, FUTURE, MUTED, OK, Rgb, TEXT, color, mix};

/// Below this many columns the narrow layout is used.
pub const NARROW: u16 = 100;
/// What colors blend into when the terminal did not say its background.
pub const FIXED_BASE: Rgb = (27, 27, 27);

const STARS: [&str; 15] = [
    "·", "·", "·", "·", "·", "·", "·", "⋅", "⋅", "˙", "˙", "+", "✦", "✧", "·",
];
const STAR_COLORS: [Rgb; 4] = [
    (0xb1, 0xcd, 0xf2),
    (0x8e, 0xba, 0xf4),
    (0xdb, 0xb9, 0x70),
    (0xde, 0xde, 0xde),
];

/// The night as it is now: how full, how bright, and over what.
#[derive(Clone, Copy)]
pub struct Sky {
    pub base: Rgb,
    pub level: f64,
    pub bright: bool,
    pub motion: bool,
    pub seconds: f64,
}

/// Three numbers from 0 to 1 that belong to this cell for good.
fn cell(x: u16, y: u16) -> [f64; 3] {
    let mut state = (u64::from(x) << 32 | u64::from(y)).wrapping_add(0x9e37_79b9_7f4a_7c15);
    std::array::from_fn(|_| {
        // SplitMix64
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    })
}

impl Sky {
    /// Stars in the empty cells of `area`, about `density` of them.
    pub fn draw(&self, buf: &mut Buffer, area: Rect, density: f64) {
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let [place, kind, rank] = cell(x, y);
                if place >= density || rank >= self.level || buf[(x, y)].symbol() != " " {
                    continue;
                }
                let kind = kind * STARS.len() as f64;
                let tint = STAR_COLORS[(kind.fract() * STAR_COLORS.len() as f64) as usize];
                let wave = if self.motion {
                    let period = 2.4 + place / density * 3.2;
                    0.5 - 0.5 * (2.0 * PI * (self.seconds / period + rank)).cos()
                } else {
                    0.5
                };
                let strength = if self.bright { 1.0 } else { 0.62 };
                let tint = mix(self.base, tint, 0.08 + strength * 0.75 * wave);
                buf[(x, y)]
                    .set_symbol(STARS[kind as usize])
                    .set_fg(color(tint));
            }
        }
    }
}

/// "this pc" and the agents, with a plank per step between them.
pub struct Bridge<'a> {
    pub labels: &'a [&'a str],
    pub index: usize,
    /// How much of the current plank is laid, 0 to 1.
    pub fill: f64,
    /// Frames since the last step began; the dot then runs over the bridge.
    pub done: Option<u64>,
    pub frame: u64,
    pub motion: bool,
}

impl Bridge<'_> {
    fn plank(width: u16) -> u16 {
        if width < NARROW { 6 } else { 11 }
    }

    /// Frames the dot needs from this pc to the agents.
    #[must_use]
    pub fn crossing(steps: usize, width: u16, motion: bool) -> u64 {
        if motion {
            (steps as u64 * u64::from(Self::plank(width))).div_ceil(3)
        } else {
            0
        }
    }

    /// Draws five rows and returns where each plank is, for a click.
    pub fn draw(&self, buf: &mut Buffer, area: Rect) -> Vec<Rect> {
        let mut put = |x: u16, y: u16, text: &str, style: Style| {
            for (i, c) in text.chars().enumerate() {
                let at = x + i as u16;
                if at < area.width {
                    buf[(area.x + at, area.y + y)]
                        .set_symbol(c.encode_utf8(&mut [0; 4]))
                        .set_style(style);
                }
            }
        };
        let strong = |c: Color| Style::new().fg(c).add_modifier(Modifier::BOLD);
        let plain = |c: Color| Style::new().fg(c);
        let steps = self.labels.len() as u16;
        let plank = Self::plank(area.width);
        let left = area.width.saturating_sub(14 + steps * (plank + 1)) / 2;
        let cursor = if self.motion && (self.frame / 5) % 2 == 1 {
            " "
        } else {
            "_"
        };
        put(left, 1, "┏━━━━┓", strong(ACCENT));
        put(left, 2, &format!("┃ >{cursor} ┃"), strong(ACCENT));
        put(left, 3, "┗━━━━┛", strong(ACCENT));
        put(left, 4, "this pc", plain(MUTED));
        let crossing = Self::crossing(self.labels.len(), area.width, self.motion);
        let arrived = self.done.is_some_and(|frames| frames >= crossing);
        let mut planks = Vec::new();
        for (i, label) in self.labels.iter().enumerate() {
            let x = left + 7 + i as u16 * (plank + 1);
            planks.push(Rect::new(area.x + x, area.y + 2, plank, 3));
            let reached = i < self.index || self.done.is_some();
            if reached {
                put(x, 2, &"━".repeat(plank.into()), strong(ACCENT));
                if let Some(frames) = self.done.filter(|_| !arrived) {
                    let at = frames * 3;
                    let start = i as u64 * u64::from(plank);
                    if (start..start + u64::from(plank)).contains(&at) {
                        put(x + (at - start) as u16, 2, "●", strong(ACCENT));
                    }
                }
            } else if i == self.index {
                let laid = ((self.fill * f64::from(plank - 1)).round() as u16).clamp(1, plank - 1);
                let light = self.motion && (self.frame / 4).is_multiple_of(2);
                put(x, 2, &"━".repeat(laid.into()), strong(ACCENT_LIGHT));
                put(
                    x + laid,
                    2,
                    "●",
                    strong(if light { ACCENT_LIGHT } else { ACCENT }),
                );
                put(
                    x + laid + 1,
                    2,
                    &"╌".repeat((plank - 1 - laid).into()),
                    plain(FUTURE),
                );
            } else {
                put(x, 2, &"╌".repeat(plank.into()), plain(FUTURE));
            }
            let pylon = if i <= self.index || reached {
                ACCENT
            } else {
                FUTURE
            };
            put(x + plank / 2, 3, "┃", plain(pylon));
            let name = if plank >= 8 {
                (*label).to_owned()
            } else {
                (i + 1).to_string()
            };
            let style = if reached {
                plain(ACCENT)
            } else if i == self.index {
                strong(TEXT)
            } else {
                plain(DIM)
            };
            put(
                x,
                4,
                &format!("{name:^width$}", width = plank.into()),
                style,
            );
        }
        let right = left + 7 + steps * (plank + 1);
        let shade = if arrived {
            OK
        } else if self.done.is_some() {
            ACCENT
        } else {
            MUTED
        };
        let eyes = match self.done {
            Some(frames) if self.motion && arrived && frames - crossing < 18 => "▀ ▀",
            _ if self.motion && self.frame % 46 < 2 => "▁ ▁",
            _ => "█ █",
        };
        put(right, 1, "┏━━━━━┓", strong(shade));
        put(right, 2, &format!("┃ {eyes} ┃"), strong(shade));
        put(right, 3, "┗━━━━━┛", strong(shade));
        put(right, 4, "agents", plain(MUTED));
        planks
    }

    /// Now and then a shooting star passes over it.
    pub fn shooting_star(&self, buf: &mut Buffer, area: Rect) {
        let phase = self.frame % 110;
        if !self.motion || phase >= 36 || area.width <= 20 {
            return;
        }
        let head = (phase * (u64::from(area.width) + 8) / 36) as i32 - 4;
        for (i, mark) in ["·", "∙", "•", "✦"].iter().enumerate() {
            let x = head - 3 + i as i32;
            if (0..i32::from(area.width)).contains(&x) {
                let at = (area.x + x as u16, area.y);
                let tint = mix(FIXED_BASE, (0xb1, 0xcd, 0xf2), 0.3 + 0.23 * i as f64);
                buf[at].set_symbol(mark).set_fg(color(tint));
            }
        }
    }
}

/// How much of each pixel is ink, 1 to f (Geist Bold, `pcbridge/tui/logo.py`).
const WORD: [&str; 12] = [
    "................44............66......44................",
    "................ef............ff......fe................",
    "................ef....................fe................",
    "ee9ffb1..8fffa1.ef8ffb1.fd9f3.ef.1bff9fe.1bff9ee..9fff8.",
    "efb6cf8.8fc6bf9.efc6cf8.ffda3.ef.8fc6bfe.8fb5bfe.8fb5bf6",
    "ef2.3fd.ef2.3a8.ef2.3fd.ff1...ef.df3.2fe.df2.1fe.ef435fc",
    "ef..1fe.ff......ef..1fe.fe....ef.ef1..fe.ef1..fe.ffffffe",
    "ef2.3fd.ef2.3b9.ef2.3fd.fe....ef.df3.2fe.cf6.4fe.ef2.121",
    "efb6cf8.8fc6bf9.efc6cf8.fe....ef.9fc6bfe.5ffcefe.8fb5af9",
    "ef9ffb1..9fffa1.ee9ffb1.fe....ef.1bff9ee..4993fe..9fffa1",
    "ef........................................8ea49fb.......",
    "ee........................................1afffb2.......",
];
const MARGIN_X: usize = 5;
const MARGIN_Y: usize = 3;
pub const LOGO_WIDTH: u16 = 66;
pub const LOGO_HEIGHT: u16 = 9;
const PIXEL_ROWS: usize = LOGO_HEIGHT as usize * 2;
type Grid = Vec<Vec<f64>>;

/// The letters, and the light they give off.
static LOGO: LazyLock<(Grid, Grid)> = LazyLock::new(|| {
    let mut ink = vec![vec![0.0; LOGO_WIDTH.into()]; PIXEL_ROWS];
    for (y, row) in WORD.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            ink[y + MARGIN_Y][x + MARGIN_X] = f64::from(c.to_digit(16).unwrap_or(0)) / 15.0;
        }
    }
    let kernel: Vec<f64> = (-6_i32..=6)
        .map(|d| (-f64::from(d * d) / 8.0).exp())
        .collect();
    let total: f64 = kernel.iter().sum();
    let blur = |rows: &Grid| -> Grid {
        rows.iter()
            .map(|row| {
                (0..row.len())
                    .map(|x| {
                        let near = kernel.iter().enumerate().filter_map(|(i, k)| {
                            (x + i)
                                .checked_sub(6)
                                .and_then(|at| row.get(at))
                                .map(|v| k * v)
                        });
                        near.sum::<f64>() / total
                    })
                    .collect()
            })
            .collect()
    };
    let turn = |rows: &Grid| -> Grid {
        (0..rows[0].len())
            .map(|x| rows.iter().map(|row| row[x]).collect())
            .collect()
    };
    let glow = turn(&blur(&turn(&blur(&ink))));
    (ink, glow)
});

/// The wordmark, drawn in from the left up to `reveal` pixels. It glows only
/// over a background the terminal reported: over a guessed one the glow is a
/// box of the wrong color.
pub fn logo(buf: &mut Buffer, x0: u16, y0: u16, base: Option<Rgb>, reveal: usize) {
    let (ink, glow) = &*LOGO;
    let pixel = |x: usize, y: usize| -> Option<Rgb> {
        if x == reveal && (MARGIN_Y..PIXEL_ROWS - MARGIN_Y).contains(&y) {
            return Some((0x8e, 0xba, 0xf4));
        }
        let light = if base.is_some() {
            glow[y][x] * 0.72
        } else {
            0.0
        };
        if x >= reveal || (ink[y][x] < 0.04 && light < 0.02) {
            return None;
        }
        let across = x as f64 / f64::from(LOGO_WIDTH);
        let letter = if base.is_some() {
            mix((255, 255, 255), (165, 196, 242), across)
        } else {
            mix((236, 236, 236), (150, 150, 150), across)
        };
        let under = mix(base.unwrap_or(FIXED_BASE), (92, 146, 226), light);
        Some(mix(under, letter, ink[y][x]))
    };
    for row in 0..LOGO_HEIGHT {
        for column in 0..LOGO_WIDTH {
            let (x, y) = (usize::from(column), usize::from(row) * 2);
            let cell = &mut buf[(x0 + column, y0 + row)];
            match (pixel(x, y), pixel(x, y + 1)) {
                (None, None) => {}
                (Some(top), None) => {
                    cell.set_symbol("▀").set_fg(color(top));
                }
                (None, Some(bottom)) => {
                    cell.set_symbol("▄").set_fg(color(bottom));
                }
                (Some(top), Some(bottom)) => {
                    cell.set_symbol("▀")
                        .set_fg(color(top))
                        .set_bg(color(bottom));
                }
            }
        }
    }
}
