//! The last seconds of one or more streams, within a time and a byte limit.

use std::collections::VecDeque;
use std::sync::Arc;

use super::encode::Picture;
use super::{Change, Encoded, RecordingError};
use crate::frame::{FrameId, RgbaFrame};

/// A full picture starts a new segment after this long, so that the oldest
/// part of the history can go without taking much more with it, and a frame in
/// the middle is found by decoding this much at most.
pub const SEGMENT_SECONDS: i64 = 10;

/// A segment also ends at this share of the byte limit, or constant
/// full-screen motion would fill the history with one segment that cannot be
/// dropped in parts.
const SEGMENT_SHARE: usize = 8;

const SECOND_NS: i64 = 1_000_000_000;

/// When a frame was on the screen, on both clocks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameTime {
    /// `CLOCK_MONOTONIC`, nanoseconds. The producer's presentation time where
    /// it gives one.
    pub monotonic_ns: i64,
    /// Milliseconds since the Unix epoch.
    pub wall_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryLimits {
    pub seconds: u32,
    pub bytes: usize,
}

/// One line of the change index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameEntry {
    /// Counts every frame kept, over all streams, from 1. Never reused.
    pub number: u64,
    pub track: usize,
    pub at: FrameTime,
    pub width: u32,
    pub height: u32,
    pub key: bool,
    /// The first picture of its stream or size; nothing to compare it with.
    pub first: bool,
    /// Frames of this stream that were lost right before this one because the
    /// compression could not keep up. Their changes are in this frame.
    pub lost: u32,
    pub change: Change,
    /// What the frame takes in the history.
    pub bytes: usize,
}

#[derive(Debug)]
struct StoredFrame {
    entry: FrameEntry,
    block: Arc<[u8]>,
}

#[derive(Debug, Default)]
struct Segment {
    /// The first one is a full picture; the rest build on it.
    frames: Vec<StoredFrame>,
    bytes: usize,
}

impl Segment {
    fn started_ns(&self) -> i64 {
        self.frames
            .first()
            .map_or(i64::MIN, |frame| frame.entry.at.monotonic_ns)
    }
}

#[derive(Debug, Default)]
struct Track {
    segments: VecDeque<Segment>,
    /// The segment a next frame would build on was dropped.
    broken: bool,
}

/// The stored frames that rebuild one picture.
#[derive(Clone, Debug)]
pub struct StoredPicture {
    pub entry: FrameEntry,
    blocks: Vec<Arc<[u8]>>,
}

impl StoredPicture {
    /// The frames that rebuild a picture, read back from wherever they were
    /// kept: the full picture first, `entry`'s own frame last.
    #[must_use]
    pub fn from_blocks(entry: FrameEntry, blocks: Vec<Arc<[u8]>>) -> Self {
        Self { entry, blocks }
    }

    /// Decode the picture: at most one segment of frames.
    pub fn decode(&self) -> Result<RgbaFrame, RecordingError> {
        let mut picture = Picture::sized(self.entry.width, self.entry.height)?;
        let mut decompressor = zstd::bulk::Decompressor::new()
            .map_err(|error| RecordingError::Zstd(error.to_string()))?;
        for block in &self.blocks {
            picture.apply(block, &mut decompressor)?;
        }
        Ok(RgbaFrame {
            width: self.entry.width,
            height: self.entry.height,
            id: FrameId {
                sequence: self.entry.number,
                captured_at_ns: self.entry.at.monotonic_ns,
            },
            pixels: picture
                .rgb
                .chunks_exact(3)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 0xFF])
                .collect(),
        })
    }
}

/// Rebuilds the pictures of one stream in the order they were stored, one
/// frame at a time, for an export that reads every frame: decoding each one
/// from its full picture, as [`StoredPicture`] does, would decode a segment
/// per frame.
pub struct Rebuilder {
    picture: Picture,
    decompressor: zstd::bulk::Decompressor<'static>,
}

impl std::fmt::Debug for Rebuilder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Rebuilder")
            .field("width", &self.width())
            .field("height", &self.height())
            .finish_non_exhaustive()
    }
}

impl Rebuilder {
    /// A black picture of this size; the stream's first stored frame is a
    /// full picture and covers it.
    pub fn new(width: u32, height: u32) -> Result<Self, RecordingError> {
        Ok(Self {
            picture: Picture::sized(width, height)?,
            decompressor: zstd::bulk::Decompressor::new()
                .map_err(|error| RecordingError::Zstd(error.to_string()))?,
        })
    }

    /// Write the next stored frame of the stream onto the picture.
    pub fn apply(&mut self, block: &[u8]) -> Result<(), RecordingError> {
        self.picture.apply(block, &mut self.decompressor)
    }

    /// The picture as it stands: three bytes a pixel (R, G, B), row by row,
    /// tightly packed.
    #[must_use]
    pub fn rgb(&self) -> &[u8] {
        &self.picture.rgb
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.picture.width()
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.picture.height()
    }
}

/// One frame of a clip taken out of the history.
#[derive(Clone, Debug)]
pub struct ClipFrame {
    pub entry: FrameEntry,
    pub block: Arc<[u8]>,
    /// Older than the clip: kept only so that the frames after it can be
    /// rebuilt, never shown.
    pub before: bool,
}

/// Frames go in at the end and leave at the front, a segment at a time.
#[derive(Debug)]
pub struct History {
    limits: HistoryLimits,
    tracks: Vec<Track>,
    bytes: usize,
    last_number: u64,
}

impl History {
    #[must_use]
    pub fn new(limits: HistoryLimits, tracks: usize) -> Self {
        Self {
            limits,
            tracks: (0..tracks).map(|_| Track::default()).collect(),
            bytes: 0,
            last_number: 0,
        }
    }

    #[must_use]
    pub const fn limits(&self) -> HistoryLimits {
        self.limits
    }

    /// Bytes held, the index included.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Must the next frame of `track`, taken at `at_ns`, be a full picture?
    #[must_use]
    pub fn wants_key(&self, track: usize, at_ns: i64) -> bool {
        let track = &self.tracks[track];
        track.broken
            || track.segments.back().is_none_or(|segment| {
                at_ns.saturating_sub(segment.started_ns()) >= SEGMENT_SECONDS * SECOND_NS
                    || segment.bytes >= self.limits.bytes / SEGMENT_SHARE
            })
    }

    /// Keep one frame. Returns its number, or `None` when it alone is larger
    /// than the byte limit, or builds on a picture that is no longer here.
    ///
    /// A caller asks [`Self::wants_key`] first and encodes accordingly.
    pub fn push(
        &mut self,
        track: usize,
        encoded: Encoded,
        at: FrameTime,
        lost: u32,
    ) -> Option<u64> {
        if !encoded.key && self.wants_start(track) {
            return None;
        }
        self.last_number += 1;
        let number = self.last_number;
        let bytes = encoded.block.len()
            + size_of::<StoredFrame>()
            + encoded.change.boxes.len() * size_of::<super::PixelBox>();
        let frame = StoredFrame {
            entry: FrameEntry {
                number,
                track,
                at,
                width: encoded.width,
                height: encoded.height,
                key: encoded.key,
                first: encoded.first,
                lost,
                change: encoded.change,
                bytes,
            },
            block: encoded.block,
        };
        let held = &mut self.tracks[track];
        if frame.entry.key {
            held.segments.push_back(Segment::default());
            held.broken = false;
        }
        let segment = held
            .segments
            .back_mut()
            .expect("a frame that is no full picture has a segment");
        segment.frames.push(frame);
        segment.bytes += bytes;
        self.bytes += bytes;

        self.trim(at.monotonic_ns);
        self.enforce_bytes();
        (!self.tracks[track].broken).then_some(number)
    }

    fn wants_start(&self, track: usize) -> bool {
        self.tracks[track].broken || self.tracks[track].segments.is_empty()
    }

    /// Drop what is older than the time limit. A segment goes when the next
    /// one already covers the limit, so up to [`SEGMENT_SECONDS`] more than
    /// asked is held; [`Self::entries`] does not show the surplus.
    pub fn trim(&mut self, now_ns: i64) {
        let oldest = self.window_start(now_ns);
        for track in &mut self.tracks {
            while track
                .segments
                .get(1)
                .is_some_and(|next| next.started_ns() <= oldest)
            {
                let gone = track.segments.pop_front().expect("two segments are here");
                self.bytes -= gone.bytes;
            }
        }
    }

    /// Stay under the byte limit, whatever it costs. The oldest segment that
    /// has a successor goes first, of whichever stream. Only when none is left
    /// does a segment still being written go, the largest: the picture of a
    /// monitor where nothing moves is small, and no new frame would bring it
    /// back.
    fn enforce_bytes(&mut self) {
        while self.bytes > self.limits.bytes {
            let finished = (0..self.tracks.len())
                .filter(|track| self.tracks[*track].segments.len() > 1)
                .min_by_key(|track| self.tracks[*track].segments[0].started_ns());
            let Some(track) = finished.or_else(|| {
                (0..self.tracks.len())
                    .filter(|track| !self.tracks[*track].segments.is_empty())
                    .max_by_key(|track| self.tracks[*track].segments[0].bytes)
            }) else {
                return;
            };
            let track = &mut self.tracks[track];
            let gone = track.segments.pop_front().expect("a segment is here");
            self.bytes -= gone.bytes;
            track.broken = track.segments.is_empty();
        }
    }

    fn window_start(&self, now_ns: i64) -> i64 {
        now_ns.saturating_sub(i64::from(self.limits.seconds) * SECOND_NS)
    }

    /// The change index: every frame within the time limit, oldest first, and
    /// before them, per stream, the one that was on the screen when it began.
    #[must_use]
    pub fn entries(&self, now_ns: i64) -> Vec<&FrameEntry> {
        let oldest = self.window_start(now_ns);
        let mut entries: Vec<&FrameEntry> = Vec::new();
        for track in &self.tracks {
            let frames: Vec<&FrameEntry> = track
                .segments
                .iter()
                .flat_map(|segment| segment.frames.iter().map(|frame| &frame.entry))
                .collect();
            let inside = frames.partition_point(|entry| entry.at.monotonic_ns < oldest);
            entries.extend(&frames[inside.saturating_sub(1)..]);
        }
        entries.sort_by_key(|entry| (entry.at.monotonic_ns, entry.number));
        entries
    }

    /// The last `seconds` of every stream, to be kept somewhere else: per
    /// stream, the frame that was on the screen when the clip begins and every
    /// one after it, and before them the frames back to the full picture they
    /// build on (`before`). Oldest first by time; the blocks are shared, not
    /// copied.
    #[must_use]
    pub fn clip(&self, seconds: u32, now_ns: i64) -> Vec<ClipFrame> {
        let oldest = self
            .window_start(now_ns)
            .max(now_ns.saturating_sub(i64::from(seconds) * SECOND_NS));
        let mut frames: Vec<ClipFrame> = Vec::new();
        for track in &self.tracks {
            let held: Vec<&StoredFrame> = track
                .segments
                .iter()
                .flat_map(|segment| &segment.frames)
                .collect();
            if held.is_empty() {
                continue;
            }
            let inside = held.partition_point(|frame| frame.entry.at.monotonic_ns < oldest);
            // The frame on the screen when the clip begins, then back to the
            // full picture it builds on.
            let shown = inside.saturating_sub(1);
            let Some(start) = held[..=shown].iter().rposition(|frame| frame.entry.key) else {
                continue;
            };
            frames.extend(
                held[start..]
                    .iter()
                    .enumerate()
                    .map(|(at, frame)| ClipFrame {
                        entry: frame.entry.clone(),
                        block: Arc::clone(&frame.block),
                        before: start + at < shown,
                    }),
            );
        }
        frames.sort_by_key(|frame| (frame.entry.at.monotonic_ns, frame.entry.number));
        frames
    }

    /// What is needed to rebuild the picture of frame `number`, or `None`
    /// when it is gone or [`Self::entries`] does not show it: the surplus of
    /// up to [`SEGMENT_SECONDS`] that is held but outside the time limit
    /// stays hidden here too. The frames are shared, not copied, so decoding
    /// does not have to hold on to the history.
    #[must_use]
    pub fn picture(&self, number: u64, now_ns: i64) -> Option<StoredPicture> {
        let oldest = self.window_start(now_ns);
        self.tracks.iter().find_map(|track| {
            let frames = || track.segments.iter().flat_map(|segment| &segment.frames);
            // The window, or the frame that was on the screen when it began.
            let shown_from = frames()
                .take_while(|frame| frame.entry.at.monotonic_ns < oldest)
                .last()
                .map_or(oldest, |frame| frame.entry.at.monotonic_ns);
            track.segments.iter().find_map(|segment| {
                let last = segment
                    .frames
                    .iter()
                    .position(|frame| frame.entry.number == number)?;
                let entry = &segment.frames[last].entry;
                (entry.at.monotonic_ns >= shown_from).then(|| StoredPicture {
                    entry: entry.clone(),
                    blocks: segment.frames[..=last]
                        .iter()
                        .map(|frame| Arc::clone(&frame.block))
                        .collect(),
                })
            })
        })
    }
}
