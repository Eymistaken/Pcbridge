//! The grant frame's look: white light coming in from the screen's edges, its
//! easing, and the premultiplied pixels of the four strips that show it.
//!
//! Every pixel has the light of its column's side and of its row's side,
//! added the way light adds, so the corners round off by themselves and the
//! strips meet without a seam. Alpha has few levels this low (about 110 over
//! 120 pixels, six of them over the last half), which showed
//! as bands: an ordered 8x8 dither spreads each step. The pattern repeats
//! every 8 pixels, so the screen history still compresses it to nothing.

pub const EDGE_ALPHA: f64 = 0.40;
/// A thin line of light on the very edge, over the wide glow.
pub const RIM_ALPHA: f64 = 0.28;
const RIM_PIXELS: f64 = 1.6;
/// Full alpha, in 1/256 of a level: what the dither rounds.
const OPAQUE: u32 = 255 * 256;
pub const FADE_IN_MS: f64 = 700.0;
pub const FADE_OUT_MS: f64 = 500.0;
pub const BREATH_HALF_MS: f64 = 5500.0;
#[must_use]
pub fn depth(width: u32, height: u32) -> u32 {
    (f64::from(width.min(height)) * 0.085)
        .clamp(48.0, 150.0)
        .round() as u32
}

#[must_use]
pub fn breath(elapsed_ms: f64) -> f64 {
    1.0 - 0.12 * (1.0 - (std::f64::consts::PI * elapsed_ms / BREATH_HALF_MS).cos()) / 2.0
}

#[must_use]
pub fn fade_in(elapsed_ms: f64) -> f64 {
    1.0 - (1.0 - (elapsed_ms / FADE_IN_MS).clamp(0.0, 1.0)).powi(3)
}

#[must_use]
pub fn fade_out(elapsed_ms: f64) -> f64 {
    (1.0 - (elapsed_ms / FADE_OUT_MS).clamp(0.0, 1.0)).powi(2)
}

/// The wide glow at `position`, 0 on the edge and 1 where it ends: an
/// exponential that reaches zero with no slope, so nothing marks its end.
#[must_use]
pub fn falloff(position: f64) -> f64 {
    let left = (1.0 - position.max(0.0)).max(0.0);
    left * left * (-3.2 * position.max(0.0)).exp()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    /// Where this edge's strip lies on its monitor: (x, y, width, height).
    /// The side strips fit between the top and the bottom one.
    #[must_use]
    pub const fn rect(self, width: u32, height: u32, depth: u32) -> (u32, u32, u32, u32) {
        let sides = height.saturating_sub(2 * depth);
        match self {
            Self::Top => (0, 0, width, depth),
            Self::Bottom => (0, height - depth, width, depth),
            Self::Left => (0, depth, depth, sides),
            Self::Right => (width - depth, depth, depth, sides),
        }
    }
}

/// One strip's part of the light: how far, as a part of the depth, each of
/// its columns and rows is from the nearest side of the screen.
pub struct Plane {
    depth: f64,
    columns: Vec<f64>,
    rows: Vec<f64>,
}

impl Plane {
    /// `scale`: buffer pixels for each of the monitor's logical ones.
    #[must_use]
    pub fn new(edge: Edge, monitor: (u32, u32), depth: u32, scale: u32) -> Self {
        let (x, y, width, height) = edge.rect(monitor.0, monitor.1, depth);
        let depth = f64::from(depth * scale);
        let distances = |start: u32, length: u32, size: u32| {
            let size = f64::from(size * scale);
            (start * scale..(start + length) * scale)
                .map(|at| f64::from(at) + 0.5)
                .map(|at| at.min(size - at) / depth)
                .collect()
        };
        Self {
            depth,
            columns: distances(x, width, monitor.0),
            rows: distances(y, height, monitor.1),
        }
    }

    /// The strip's premultiplied ARGB pixels. White's channels equal its
    /// alpha, so all four bytes are the same in any byte order.
    #[must_use]
    pub fn pixels(&self, opacity: f64, breathing: f64) -> Vec<u8> {
        let light = |position: &f64| {
            let rim = RIM_ALPHA * (-position * self.depth / RIM_PIXELS).exp();
            let alpha = EDGE_ALPHA * falloff(position / breathing) + rim;
            (f64::from(OPAQUE) * opacity * alpha) as u32
        };
        let columns: Vec<u32> = self.columns.iter().map(light).collect();
        let mut bytes = Vec::with_capacity(self.rows.len() * columns.len() * 4);
        for (y, row) in self.rows.iter().map(light).enumerate() {
            let dither = &DITHER[y % 8];
            for (x, column) in columns.iter().enumerate() {
                let both = row + column - row * column / OPAQUE;
                bytes.extend([((both + dither[x % 8]) >> 8).min(255) as u8; 4]);
            }
        }
        bytes
    }
}

/// Bayer's 8x8 thresholds, in 1/256 of a level.
const DITHER: [[u32; 8]; 8] = {
    let mut out = [[0; 8]; 8];
    let mut y = 0;
    while y < 8 {
        let mut x = 0;
        while x < 8 {
            let (mut value, mut bit) = (0, 0);
            while bit < 3 {
                let (a, b) = ((x >> bit) & 1, (y >> bit) & 1);
                value |= (((a ^ b) << 1) | b) << (2 * (2 - bit));
                bit += 1;
            }
            out[y][x] = value as u32 * 4 + 2;
            x += 1;
        }
        y += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];

    #[test]
    fn sizes_and_easing() {
        assert_eq!(depth(1920, 1080), 92);
        assert_eq!(depth(320, 240), 48);
        assert_eq!(depth(7680, 4320), 150);
        assert_eq!(depth(1280, 800), 68);
        assert_eq!((falloff(0.0), falloff(1.0), falloff(1.2)), (1.0, 0.0, 0.0));
        assert!((breath(0.0) - 1.0).abs() < 1e-10);
        assert!((breath(5500.0) - 0.88).abs() < 1e-10);
        assert!((breath(11000.0) - 1.0).abs() < 1e-10);
        assert_eq!((fade_in(0.0), fade_in(700.0)), (0.0, 1.0));
        assert_eq!((fade_out(0.0), fade_out(500.0)), (1.0, 0.0));
    }

    #[test]
    fn the_strips_cover_the_edges_once_and_meet_without_a_seam() {
        let (width, height, depth) = (640_u32, 400_u32, 48_u32);
        let mut screen = vec![None; (width * height) as usize];
        for edge in EDGES {
            let (x0, y0, w, h) = edge.rect(width, height, depth);
            let bytes = Plane::new(edge, (width, height), depth, 1).pixels(1.0, 1.0);
            assert_eq!(bytes.len(), (w * h * 4) as usize);
            for (index, pixel) in bytes.chunks_exact(4).enumerate() {
                let (x, y) = (x0 + index as u32 % w, y0 + index as u32 / w);
                let cell = &mut screen[(y * width + x) as usize];
                assert!(cell.replace(i32::from(pixel[0])).is_none(), "{edge:?}");
            }
        }
        let at = |x: u32, y: u32| screen[(y * width + x) as usize];
        for x in 0..depth {
            let (above, below) = (at(x, depth - 1).unwrap(), at(x, depth).unwrap());
            assert!((above - below).abs() <= 1, "seam at {x}: {above} {below}");
        }
        // A corner is brighter than its edges, and fades like them.
        assert!(at(20, 20) > at(20, height / 2));
        assert!(at(20, 20) < at(5, 5));
        assert_eq!(at(width / 2, height / 2), None);
    }

    #[test]
    fn the_glow_fades_inward_without_bands() {
        let plane = Plane::new(Edge::Top, (640, 400), 120, 1);
        let bytes = plane.pixels(1.0, 1.0);
        assert!(bytes.chunks_exact(4).all(|pixel| pixel == [pixel[0]; 4]));
        // The mean of every 8x8 block falls steadily: a band would repeat it.
        let mean = |row: usize| {
            (0..64)
                .map(|cell| {
                    let (x, y) = (320 + cell % 8, row * 8 + cell / 8);
                    f64::from(bytes[(y * 640 + x) * 4])
                })
                .sum::<f64>()
                / 64.0
        };
        let means: Vec<_> = (0..14).map(mean).collect();
        assert!(means.windows(2).all(|pair| pair[0] > pair[1]), "{means:?}");
        assert!(bytes[320 * 4] > 150, "the rim is the brightest");
        assert!(plane.pixels(0.0, 1.0).iter().all(|byte| *byte == 0));
        let thin = plane.pixels(1.0, 0.88);
        assert!(thin.iter().zip(&bytes).all(|(thin, full)| thin <= full));
    }
}
