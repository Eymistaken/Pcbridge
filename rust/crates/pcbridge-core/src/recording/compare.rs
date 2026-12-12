//! Finding the tiles that differ from the previous frame, straight from the
//! producer's buffer.

use super::{Grid, PixelBox, TILE};
use crate::frame::{FrameError, FrameSpec, PixelFormat};

const SOURCE_PIXEL: usize = 4;

/// The tiles of one frame that differ from the frame before it, in the byte
/// order the producer used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TileUpdate {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    /// Tile numbers, row by row, ascending.
    pub tiles: Vec<u16>,
    /// The rows of those tiles one after the other, four bytes a pixel.
    pub pixels: Vec<u8>,
    /// Every tile is here because there is nothing to compare with: the first
    /// frame, or the first one after a change of size or format.
    pub fresh: bool,
}

/// Keeps the last frame of one stream and compares the next one with it.
///
/// Runs while the producer waits for its buffer, so it only compares and
/// copies: a full-HD frame takes about a millisecond.
#[derive(Debug, Default)]
pub struct FrameComparer {
    previous: Option<Previous>,
}

#[derive(Debug)]
struct Previous {
    grid: Grid,
    format: PixelFormat,
    /// Tightly packed, four bytes a pixel.
    pixels: Vec<u8>,
}

impl FrameComparer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The tiles that changed since the last frame given here, or `None` when
    /// every byte is the same.
    ///
    /// The frame becomes the one the next call compares with. A caller that
    /// cannot use an update must therefore not ask for it: skipping the call
    /// leaves the change to the next frame, losing the update would lose it.
    pub fn compare(
        &mut self,
        spec: &FrameSpec,
        data: &[u8],
    ) -> Result<Option<TileUpdate>, FrameError> {
        let data = spec.rows(data)?;
        let grid = Grid::new(spec.width, spec.height)?;
        let stride = spec.stride as usize;
        let row_bytes = spec.width as usize * SOURCE_PIXEL;

        let fresh = !self
            .previous
            .as_ref()
            .is_some_and(|previous| previous.grid == grid && previous.format == spec.format);
        if fresh {
            self.previous = Some(Previous {
                grid,
                format: spec.format,
                pixels: vec![0; row_bytes * spec.height as usize],
            });
        }
        let previous = self
            .previous
            .as_mut()
            .expect("a previous frame was just put here");

        let mut tiles = Vec::new();
        let mut pixels = Vec::new();
        let mut changed = vec![fresh; grid.columns as usize];
        for band in 0..grid.rows {
            let top = (band * TILE) as usize;
            let bottom = (top + TILE as usize).min(spec.height as usize);
            if !fresh {
                changed.fill(false);
                for y in top..bottom {
                    let new = &data[y * stride..y * stride + row_bytes];
                    let old = &previous.pixels[y * row_bytes..(y + 1) * row_bytes];
                    // Most rows of most frames are the same: one comparison
                    // of the whole row settles them.
                    if new == old {
                        continue;
                    }
                    let tile_bytes = TILE as usize * SOURCE_PIXEL;
                    for ((flag, new), old) in changed
                        .iter_mut()
                        .zip(new.chunks(tile_bytes))
                        .zip(old.chunks(tile_bytes))
                    {
                        *flag = *flag || new != old;
                    }
                }
            }
            for (column, _) in changed.iter().enumerate().filter(|(_, changed)| **changed) {
                let number = (band * grid.columns) as usize + column;
                let number = u16::try_from(number).expect("the grid names tiles with 16 bits");
                let PixelBox { x, width, .. } = grid.tile(number);
                let (left, length) = (x as usize * SOURCE_PIXEL, width as usize * SOURCE_PIXEL);
                tiles.push(number);
                for y in top..bottom {
                    let source = &data[y * stride + left..][..length];
                    previous.pixels[y * row_bytes + left..][..length].copy_from_slice(source);
                    pixels.extend_from_slice(source);
                }
            }
        }

        Ok((!tiles.is_empty()).then_some(TileUpdate {
            width: spec.width,
            height: spec.height,
            format: spec.format,
            tiles,
            pixels,
            fresh,
        }))
    }
}
