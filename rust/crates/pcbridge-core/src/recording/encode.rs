//! Measuring a change and turning it into a compressed block, and back.

use std::collections::VecDeque;
use std::sync::Arc;

use super::{GLOW_STEP, Grid, PixelBox, RecordingError, STORED_PIXEL, TileUpdate, ZSTD_LEVEL};
use crate::frame::PixelFormat;

/// Most boxes one change is described with. A change in more places keeps the
/// largest ones and joins the rest into one.
pub const MAX_BOXES: usize = 16;

/// A pixel that moved by at most this much belongs to a fade. When most of
/// the pixels that changed in a tile did, the tile is stored as a difference.
const FADE_STEP: u8 = 8;

/// Scratch memory kept between frames. Larger blocks (a full picture needs
/// 6 MB twice) are given back.
const KEEP_SCRATCH: usize = 2 * 1024 * 1024;

const WHOLE: u8 = 0;
const DIFFERENCE: u8 = 1;

/// Where a frame differs from the one before it, and by how much.
///
/// The grant's own glow is not a change: see [`GLOW_STEP`]. The frame is
/// still stored with every pixel of it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Change {
    /// Tight boxes around the changed pixels, in the frame's own pixels,
    /// largest first. Changes in neighboring tiles share one box.
    pub boxes: Vec<PixelBox>,
    /// How many pixels changed.
    pub pixels: u32,
    /// The largest step of any channel of those pixels, 1 to 255.
    pub step: u8,
}

/// One frame, ready to be kept.
#[derive(Clone, Debug)]
pub struct Encoded {
    pub width: u32,
    pub height: u32,
    /// A full picture rather than the tiles that changed.
    pub key: bool,
    /// The first picture of its stream or size: there was nothing to compare
    /// it with, so `change` is empty.
    pub first: bool,
    pub change: Change,
    pub block: Arc<[u8]>,
}

/// What one stream looked like after the last frame encoded for it.
#[derive(Debug)]
struct Track {
    glow_depth: u32,
    picture: Option<Picture>,
}

/// Measures and compresses the updates of every stream of one recording.
pub struct Encoder {
    tracks: Vec<Track>,
    compressor: zstd::bulk::Compressor<'static>,
    raw: Vec<u8>,
    packed: Vec<u8>,
}

impl std::fmt::Debug for Encoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Encoder")
            .field("tracks", &self.tracks.len())
            .finish_non_exhaustive()
    }
}

impl Encoder {
    /// One track per stream. `glow_depths` says how deep the grant's glow
    /// reaches into each picture, in its pixels; 0 where there is none.
    pub fn new(glow_depths: &[u32]) -> Result<Self, RecordingError> {
        Ok(Self {
            tracks: glow_depths
                .iter()
                .map(|glow_depth| Track {
                    glow_depth: *glow_depth,
                    picture: None,
                })
                .collect(),
            compressor: zstd::bulk::Compressor::new(ZSTD_LEVEL)
                .map_err(|error| RecordingError::Zstd(error.to_string()))?,
            raw: Vec::new(),
            packed: Vec::new(),
        })
    }

    /// Take `update` into the picture of `track` and compress it: the changed
    /// tiles, or the whole picture when `key` asks for it or there is no
    /// earlier one.
    ///
    /// `None` when only the padding byte moved: nothing on the screen did.
    pub fn encode(
        &mut self,
        track: usize,
        update: &TileUpdate,
        key: bool,
    ) -> Result<Option<Encoded>, RecordingError> {
        let grid = Grid::new(update.width, update.height)?;
        let track = &mut self.tracks[track];
        let first = update.fresh
            || !track
                .picture
                .as_ref()
                .is_some_and(|picture| picture.grid == grid);
        if first {
            track.picture = Some(Picture::blank(grid));
        }
        let picture = track.picture.as_mut().expect("a picture was just put here");

        self.raw.clear();
        let mut seen = Seen::new(grid, track.glow_depth);
        let moved = match update.format {
            PixelFormat::Rgba | PixelFormat::Rgbx => {
                absorb::<0>(picture, update, &mut seen, &mut self.raw)?
            }
            PixelFormat::Bgra | PixelFormat::Bgrx => {
                absorb::<2>(picture, update, &mut seen, &mut self.raw)?
            }
        };
        if !moved && !first {
            return Ok(None);
        }
        let key = key || first;
        if key {
            picture.write_whole(&mut self.raw);
        }
        let encoded = Encoded {
            width: grid.width,
            height: grid.height,
            key,
            first,
            change: if first {
                Change::default()
            } else {
                seen.finish()
            },
            block: self.compress()?,
        };
        Ok(Some(encoded))
    }

    fn compress(&mut self) -> Result<Arc<[u8]>, RecordingError> {
        let bound = zstd::zstd_safe::compress_bound(self.raw.len());
        if self.packed.len() < bound {
            self.packed.resize(bound, 0);
        }
        let written = self
            .compressor
            .compress_to_buffer(&self.raw, &mut self.packed[..])
            .map_err(|error| RecordingError::Zstd(error.to_string()))?;
        let block = Arc::from(&self.packed[..written]);
        for scratch in [&mut self.raw, &mut self.packed] {
            if scratch.capacity() > KEEP_SCRATCH {
                *scratch = Vec::new();
            }
        }
        Ok(block)
    }
}

/// Write the changed tiles of `update` into `picture` and into `raw` as they
/// are stored, and note what changed in `seen`. False when no color moved.
///
/// `RED` is where red sits in a source pixel; blue is at `2 - RED`.
fn absorb<const RED: usize>(
    picture: &mut Picture,
    update: &TileUpdate,
    seen: &mut Seen,
    raw: &mut Vec<u8>,
) -> Result<bool, RecordingError> {
    const SOURCE_PIXEL: usize = 4;
    let grid = picture.grid;
    let row_bytes = grid.width as usize * STORED_PIXEL;

    // The header comes first, so its place is kept and filled in afterwards.
    let mut modes: Vec<(u16, u8)> = Vec::with_capacity(update.tiles.len());
    raw.resize(2 + 3 * update.tiles.len(), 0);

    let mut offset = 0;
    for &number in &update.tiles {
        if u32::from(number) >= grid.tiles() {
            return Err(RecordingError::Damaged("a tile outside the picture"));
        }
        let tile = grid.tile(number);
        let (width, height) = (tile.width as usize, tile.height as usize);
        let source = update
            .pixels
            .get(offset..offset + width * height * SOURCE_PIXEL)
            .ok_or(RecordingError::Damaged("a tile is cut short"))?;
        offset += source.len();

        let (mut moved, mut faded) = (0_u32, 0_u32);
        for (line, new) in source.chunks_exact(width * SOURCE_PIXEL).enumerate() {
            let y = tile.y as usize + line;
            let old = &picture.rgb[y * row_bytes + tile.x as usize * STORED_PIXEL..]
                [..width * STORED_PIXEL];
            for (column, (new, old)) in new
                .chunks_exact(SOURCE_PIXEL)
                .zip(old.chunks_exact(STORED_PIXEL))
                .enumerate()
            {
                let step = new[RED]
                    .abs_diff(old[0])
                    .max(new[1].abs_diff(old[1]))
                    .max(new[2 - RED].abs_diff(old[2]));
                if step > 0 {
                    moved += 1;
                    faded += u32::from(step <= FADE_STEP);
                    seen.pixel(number, tile.x + column as u32, y as u32, step);
                }
            }
        }
        if moved == 0 {
            continue;
        }

        let mode = if faded * 2 > moved { DIFFERENCE } else { WHOLE };
        modes.push((number, mode));
        for (line, new) in source.chunks_exact(width * SOURCE_PIXEL).enumerate() {
            let y = tile.y as usize + line;
            let old = &mut picture.rgb[y * row_bytes + tile.x as usize * STORED_PIXEL..]
                [..width * STORED_PIXEL];
            for (new, old) in new
                .chunks_exact(SOURCE_PIXEL)
                .zip(old.chunks_exact_mut(STORED_PIXEL))
            {
                let new = [new[RED], new[1], new[2 - RED]];
                if mode == DIFFERENCE {
                    raw.extend_from_slice(&[
                        new[0].wrapping_sub(old[0]),
                        new[1].wrapping_sub(old[1]),
                        new[2].wrapping_sub(old[2]),
                    ]);
                } else {
                    raw.extend_from_slice(&new);
                }
                old.copy_from_slice(&new);
            }
        }
    }

    // Tiles where only the padding byte moved were skipped, so the header can
    // be shorter than the place kept for it.
    let header = 2 + 3 * modes.len();
    raw.drain(header..2 + 3 * update.tiles.len());
    write_header(&mut raw[..header], &modes);
    Ok(!modes.is_empty())
}

fn write_header(header: &mut [u8], modes: &[(u16, u8)]) {
    let count = u16::try_from(modes.len()).expect("the grid names tiles with 16 bits");
    header[..2].copy_from_slice(&count.to_le_bytes());
    for (entry, (number, mode)) in header[2..].chunks_exact_mut(3).zip(modes) {
        entry[..2].copy_from_slice(&number.to_le_bytes());
        entry[2] = *mode;
    }
}

/// Collects what moved in one frame.
struct Seen {
    grid: Grid,
    glow_depth: u32,
    pixels: u32,
    step: u8,
    tiles: Vec<Option<PixelBox>>,
}

impl Seen {
    fn new(grid: Grid, glow_depth: u32) -> Self {
        Self {
            grid,
            glow_depth,
            pixels: 0,
            step: 0,
            tiles: vec![None; grid.tiles() as usize],
        }
    }

    fn pixel(&mut self, tile: u16, x: u32, y: u32, step: u8) {
        if step <= GLOW_STEP && self.in_glow(x, y) {
            return;
        }
        self.pixels += 1;
        self.step = self.step.max(step);
        let here = PixelBox {
            x,
            y,
            width: 1,
            height: 1,
        };
        let seen = &mut self.tiles[usize::from(tile)];
        *seen = Some(seen.map_or(here, |seen| seen.union(here)));
    }

    fn in_glow(&self, x: u32, y: u32) -> bool {
        let depth = self.glow_depth;
        x < depth || y < depth || x + depth >= self.grid.width || y + depth >= self.grid.height
    }

    /// Join the boxes of neighboring tiles, corners included.
    fn finish(mut self) -> Change {
        let columns = self.grid.columns as usize;
        let rows = self.grid.rows as usize;
        let mut boxes = Vec::new();
        for start in 0..self.tiles.len() {
            let Some(mut joined) = self.tiles[start].take() else {
                continue;
            };
            let mut queue = VecDeque::from([start]);
            while let Some(tile) = queue.pop_front() {
                let (row, column) = (tile / columns, tile % columns);
                for row in row.saturating_sub(1)..=(row + 1).min(rows - 1) {
                    for column in column.saturating_sub(1)..=(column + 1).min(columns - 1) {
                        let next = row * columns + column;
                        if let Some(neighbor) = self.tiles[next].take() {
                            joined = joined.union(neighbor);
                            queue.push_back(next);
                        }
                    }
                }
            }
            boxes.push(joined);
        }
        boxes.sort_by_key(|joined| (std::cmp::Reverse(joined.area()), joined.y, joined.x));
        if boxes.len() > MAX_BOXES {
            let rest = boxes
                .drain(MAX_BOXES - 1..)
                .reduce(PixelBox::union)
                .expect("more boxes than the limit leaves some over");
            boxes.push(rest);
        }
        Change {
            boxes,
            pixels: self.pixels,
            step: self.step,
        }
    }
}

/// A whole picture, three bytes a pixel, tightly packed.
#[derive(Clone, Debug)]
pub(super) struct Picture {
    grid: Grid,
    pub(super) rgb: Vec<u8>,
}

impl Picture {
    fn blank(grid: Grid) -> Self {
        Self {
            grid,
            rgb: vec![0; grid.width as usize * grid.height as usize * STORED_PIXEL],
        }
    }

    pub(super) fn sized(width: u32, height: u32) -> Result<Self, RecordingError> {
        Ok(Self::blank(Grid::new(width, height)?))
    }

    pub(super) const fn width(&self) -> u32 {
        self.grid.width
    }

    pub(super) const fn height(&self) -> u32 {
        self.grid.height
    }

    /// Every tile whole, as a key frame stores it.
    fn write_whole(&self, raw: &mut Vec<u8>) {
        let tiles = u16::try_from(self.grid.tiles()).expect("the grid names tiles with 16 bits");
        raw.clear();
        raw.reserve(2 + 3 * usize::from(tiles) + self.rgb.len());
        raw.extend_from_slice(&tiles.to_le_bytes());
        for number in 0..tiles {
            raw.extend_from_slice(&number.to_le_bytes());
            raw.push(WHOLE);
        }
        let row_bytes = self.grid.width as usize * STORED_PIXEL;
        for number in 0..tiles {
            let tile = self.grid.tile(number);
            for y in tile.y..tile.y + tile.height {
                let start = y as usize * row_bytes + tile.x as usize * STORED_PIXEL;
                raw.extend_from_slice(&self.rgb[start..][..tile.width as usize * STORED_PIXEL]);
            }
        }
    }

    /// Write one stored frame onto this picture.
    pub(super) fn apply(
        &mut self,
        block: &[u8],
        decompressor: &mut zstd::bulk::Decompressor<'_>,
    ) -> Result<(), RecordingError> {
        let most = 2 + 3 * self.grid.tiles() as usize + self.rgb.len();
        let raw = decompressor
            .decompress(block, most)
            .map_err(|error| RecordingError::Zstd(error.to_string()))?;
        let cut = RecordingError::Damaged("the block is cut short");
        let count = raw
            .first_chunk::<2>()
            .map(|count| usize::from(u16::from_le_bytes(*count)))
            .ok_or(cut.clone())?;
        let (header, mut pixels) = raw[2..].split_at_checked(3 * count).ok_or(cut.clone())?;
        let row_bytes = self.grid.width as usize * STORED_PIXEL;
        for entry in header.chunks_exact(3) {
            let number = u16::from_le_bytes([entry[0], entry[1]]);
            if u32::from(number) >= self.grid.tiles() {
                return Err(RecordingError::Damaged("a tile outside the picture"));
            }
            let tile = self.grid.tile(number);
            for y in tile.y..tile.y + tile.height {
                let (stored, rest) = pixels
                    .split_at_checked(tile.width as usize * STORED_PIXEL)
                    .ok_or(cut.clone())?;
                pixels = rest;
                let start = y as usize * row_bytes + tile.x as usize * STORED_PIXEL;
                let row = &mut self.rgb[start..][..stored.len()];
                match entry[2] {
                    WHOLE => row.copy_from_slice(stored),
                    DIFFERENCE => {
                        for (byte, difference) in row.iter_mut().zip(stored) {
                            *byte = byte.wrapping_add(*difference);
                        }
                    }
                    _ => return Err(RecordingError::Damaged("an unknown tile mode")),
                }
            }
        }
        if pixels.is_empty() {
            Ok(())
        } else {
            Err(RecordingError::Damaged(
                "the block holds more than its tiles",
            ))
        }
    }
}
