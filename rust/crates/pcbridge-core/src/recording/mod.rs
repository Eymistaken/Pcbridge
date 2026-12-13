//! Screen history: which parts of a frame changed, how the change is stored,
//! and the bounded history the last seconds are kept in.
//!
//! No I/O, no threads and no platform here. A transport hands over the
//! producer's buffer and a time; `pcbridge-native::recorder` decides which
//! thread runs which part.
//!
//! ## The three steps, and why they are apart
//!
//! 1. [`FrameComparer`] runs while the producer's buffer is mapped. It
//!    compares 64x64 tiles with the previous frame and copies out only the
//!    tiles that differ. A frame that changed nothing costs one comparison and
//!    no memory, and those are common: a still monitor gets up to 68 identical
//!    frames a second while the other one is busy (measured 2026-12-12).
//! 2. [`Encoder`] runs on another thread. It measures the change, writes it
//!    into its own copy of the picture and compresses it.
//! 3. [`History`] keeps the compressed frames within a time and a byte limit,
//!    and gives a picture back.
//!
//! ## The format
//!
//! Lossless for the three color channels; the fourth byte of a screen buffer
//! is padding or a constant alpha and is not kept. A stored frame is one zstd
//! block (level 1) over:
//!
//! ```text
//! u16 LE            how many tiles follow
//! per tile          u16 LE tile number (row by row), u8 how it is stored
//! per tile          its rows, three bytes a pixel (R, G, B)
//! ```
//!
//! A tile is stored whole (0) or as the wrapping difference from the previous
//! picture (1), whichever suits it. A full picture (a *key* frame) holds every
//! tile whole and starts a segment, so a frame in the middle is found by
//! decoding one segment, not the whole history.
//!
//! The numbers behind these choices are in `docs/dev/measured-facts.md`,
//! "Continuous capture and the recording format (2026-12-12)".

mod compare;
mod encode;
mod history;

pub use compare::{FrameComparer, TileUpdate};
pub use encode::{Change, Encoded, Encoder, MAX_BOXES};
pub use history::{
    ClipFrame, FrameEntry, FrameTime, History, HistoryLimits, Rebuilder, SEGMENT_SECONDS,
    StoredPicture,
};

use crate::frame::{FrameError, MAX_PIXELS};

/// Edge of one tile, in pixels.
pub const TILE: u32 = 64;

/// Largest step, in levels of 255, that the grant's breathing glow makes
/// between two frames (measured at 15 fps: no pixel moved by more). Ignored
/// in the change index inside the glow's strips, and only there: a slow fade
/// anywhere else moves by as little.
pub const GLOW_STEP: u8 = 2;

/// zstd's fastest regular level. Its faster ones save almost no time and grow
/// the data (measured).
const ZSTD_LEVEL: i32 = 1;

/// Bytes of one pixel as it is stored.
const STORED_PIXEL: usize = 3;

/// A box in the pixels of one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PixelBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelBox {
    #[must_use]
    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RecordingError {
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("zstd failed: {0}")]
    Zstd(String),
    #[error("a stored frame is damaged: {0}")]
    Damaged(&'static str),
}

/// The tiles of a picture, row by row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Grid {
    width: u32,
    height: u32,
    columns: u32,
    rows: u32,
}

impl Grid {
    /// Refuses sizes the pixel limit refuses, and shapes with more tiles than
    /// a tile number can name (only a picture a few pixels high gets there).
    fn new(width: u32, height: u32) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::EmptyFrame { width, height });
        }
        let pixels = u64::from(width) * u64::from(height);
        let columns = width.div_ceil(TILE);
        let rows = height.div_ceil(TILE);
        if pixels > MAX_PIXELS || u64::from(columns) * u64::from(rows) > u64::from(u16::MAX) {
            return Err(FrameError::TooManyPixels {
                pixels,
                limit: MAX_PIXELS,
            });
        }
        Ok(Self {
            width,
            height,
            columns,
            rows,
        })
    }

    const fn tiles(self) -> u32 {
        self.columns * self.rows
    }

    /// The box of a tile; the last column and row are cut at the edge.
    fn tile(self, number: u16) -> PixelBox {
        let number = u32::from(number);
        let x = number % self.columns * TILE;
        let y = number / self.columns * TILE;
        PixelBox {
            x,
            y,
            width: TILE.min(self.width - x),
            height: TILE.min(self.height - y),
        }
    }
}
