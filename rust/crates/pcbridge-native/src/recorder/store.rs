//! A recording on disk: the compressed frames in one file, the change index
//! next to it, and a summary.
//!
//! ```text
//! state_dir/recordings/<id>/      mode 700
//!   recording.json                the summary: what was asked, how it ended
//!   index.jsonl                   one line per frame, boxes on the global canvas
//!   frames.bin                    the zstd blocks of the history's format, back to back
//! ```
//!
//! The blocks are the ones the screen history keeps in memory
//! (`pcbridge_core::recording`): lossless, the tiles that changed, a full
//! picture every [`SEGMENT_SECONDS`] per stream, so a frame in the middle is
//! rebuilt from at most that much. The index says where each block is.
//!
//! **What ends it on its own**: the duration or the ceiling (by the frames'
//! own time, and by a tick while none come), its byte limit, the room left
//! under the limit of all recordings together, and the disk's free space
//! falling to the floor. A frame that would cross a byte limit is not
//! written: the file never holds more than it was allowed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pcbridge_core::frame::FrameSpec;
use pcbridge_core::recording::{Encoded, FrameEntry, FrameTime, SEGMENT_SECONDS, StoredPicture};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::requests::{relative_ms, to_global};
use super::{BufferMonitor, EndReason, FrameStore, Kept, RecorderCounts};

pub const SUMMARY_FILE: &str = "recording.json";
pub const INDEX_FILE: &str = "index.jsonl";
pub const FRAMES_FILE: &str = "frames.bin";
/// What this helper writes. A reader refuses another.
pub const FORMAT: u32 = 1;

const SECOND_NS: i64 = 1_000_000_000;

/// How often a recording looks at the clock and the disk while no frame
/// comes, and how often what it wrote is handed to the kernel.
const TICK: Duration = Duration::from_millis(100);
const FLUSH_NS: i64 = 100_000_000;
/// How often the free space is asked for: a `statvfs` is cheap, but not per
/// frame at 95 frames a second.
const FREE_CHECK_NS: i64 = SECOND_NS;

/// A part of one monitor, in the monitor's logical pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The monitor's logical size, to scale the crop to the frame's pixels.
    pub monitor_width: u32,
    pub monitor_height: u32,
}

impl Crop {
    /// The part of `spec` this crop covers, in the frame's pixels (rounded
    /// outwards), or `None` when nothing of it is inside the frame.
    #[must_use]
    pub fn apply(&self, spec: &FrameSpec) -> Option<FrameSpec> {
        let scale_x = f64::from(spec.width) / f64::from(self.monitor_width.max(1));
        let scale_y = f64::from(spec.height) / f64::from(self.monitor_height.max(1));
        let x0 = ((f64::from(self.x) * scale_x).floor() as u32).min(spec.width);
        let y0 = ((f64::from(self.y) * scale_y).floor() as u32).min(spec.height);
        let x1 = ((f64::from(self.x + self.width) * scale_x).ceil() as u32).min(spec.width);
        let y1 = ((f64::from(self.y + self.height) * scale_y).ceil() as u32).min(spec.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let skip = u64::from(y0) * u64::from(spec.stride) + u64::from(x0) * 4;
        Some(FrameSpec {
            format: spec.format,
            width: x1 - x0,
            height: y1 - y0,
            stride: spec.stride,
            offset: u32::try_from(u64::from(spec.offset) + skip).ok()?,
            size: u32::try_from(u64::from(spec.size).checked_sub(skip)?).ok()?,
        })
    }
}

/// The limits of one recording.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingLimits {
    /// How long it may run: the duration asked for, or the ceiling.
    pub max_seconds: u32,
    /// `max_seconds` is the duration the agent asked for (`DURATION` when it
    /// runs out), not the ceiling (`CEILING`).
    pub duration: bool,
    /// Bytes of this recording, the index included.
    pub max_bytes: u64,
    /// Bytes left under the limit of all recordings together.
    pub room_bytes: u64,
    /// Stop when the disk has less than this free.
    pub min_free_bytes: u64,
}

/// What one stream of a recording covers on the global canvas: a monitor, or
/// a part of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub monitor: BufferMonitor,
    /// The area recorded, on the global canvas.
    pub area: BufferMonitor,
    pub region: bool,
}

impl Track {
    #[must_use]
    pub fn whole(monitor: &BufferMonitor) -> Self {
        Self {
            monitor: monitor.clone(),
            area: monitor.clone(),
            region: false,
        }
    }

    #[must_use]
    pub fn json(&self, track: usize) -> Value {
        json!({
            "track": track,
            "monitor": self.monitor.index,
            "connector": self.monitor.connector,
            "desktop_rect": [self.area.x, self.area.y, self.area.width, self.area.height],
            "region": self.region,
        })
    }
}

/// One line of `index.jsonl`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct IndexLine {
    pub n: u64,
    /// Milliseconds since the recording started; the first frame of a stream
    /// can be negative (it was on the screen already).
    pub ms: f64,
    pub wall_ms: i64,
    pub monitor: u32,
    pub track: usize,
    pub key: bool,
    pub first: bool,
    pub lost: u32,
    pub pixels: u32,
    pub step: u8,
    /// On the global canvas, at most 16, largest first.
    pub boxes: Vec<[i64; 4]>,
    pub bytes: u64,
    pub offset: u64,
    pub w: u32,
    pub h: u32,
    /// A clip's frame from before the clip, kept only to rebuild the ones
    /// after it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
}

/// The files of one recording, and where it is.
#[derive(Clone, Debug)]
pub struct RecordingFiles {
    pub id: String,
    pub dir: PathBuf,
}

/// A recording directory's parent, mode 700, created on first use.
pub fn recordings_root(state_dir: &Path) -> io::Result<PathBuf> {
    let root = state_dir.join("recordings");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    // An older directory, or one made by hand, gets the same mode.
    fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(root)
}

/// A new recording directory with a fresh id: `rec-<wall ms>-<4 hex>`.
pub fn new_recording_dir(root: &Path, kind: &str, wall_ms: i64) -> io::Result<RecordingFiles> {
    let mut salt = (super::monotonic_ns() as u64) ^ u64::from(std::process::id()) << 32;
    for _ in 0..16 {
        salt = salt
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let id = format!("{kind}-{wall_ms}-{:04x}", (salt >> 48) as u16);
        let dir = root.join(&id);
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(RecordingFiles { id, dir }),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no free recording id"))
}

/// A recording id this helper made, and nothing that could leave the
/// directory.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !id.starts_with('-')
}

fn private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Write the summary in place of the old one, never half of it.
pub fn write_summary(dir: &Path, summary: &Value) -> io::Result<()> {
    let temporary = dir.join(format!("{SUMMARY_FILE}.tmp"));
    let _ = fs::remove_file(&temporary);
    let mut file = private_file(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(summary).map_err(io::Error::other)?)?;
    file.sync_all()?;
    fs::rename(&temporary, dir.join(SUMMARY_FILE))
}

/// Bytes free for this user on the disk of `dir`; `None` when it cannot be
/// asked.
#[must_use]
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(dir).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

#[derive(Debug, Default)]
struct TrackState {
    last_key_ns: Option<i64>,
}

/// A recording's frames, written as they come.
#[derive(Debug)]
pub struct FileStore {
    pub files: RecordingFiles,
    tracks: Vec<Track>,
    state: Vec<TrackState>,
    limits: RecordingLimits,
    started: FrameTime,
    deadline_ns: i64,
    frames_file: BufWriter<File>,
    index_file: BufWriter<File>,
    offset: u64,
    bytes: u64,
    frames: u64,
    number: u64,
    last_ms: f64,
    flushed_ns: i64,
    free_checked_ns: i64,
    /// The summary written at the start; `finish` completes it.
    summary: Value,
}

impl FileStore {
    /// Create the files and write the summary of a recording that runs.
    pub fn create(
        files: RecordingFiles,
        tracks: Vec<Track>,
        limits: RecordingLimits,
        started: FrameTime,
        mut summary: Value,
    ) -> io::Result<Self> {
        let frames_file = BufWriter::new(private_file(&files.dir.join(FRAMES_FILE))?);
        let index_file = BufWriter::new(private_file(&files.dir.join(INDEX_FILE))?);
        if let Some(object) = summary.as_object_mut() {
            object.insert("format".to_owned(), json!(FORMAT));
            object.insert("id".to_owned(), json!(files.id));
            object.insert("state".to_owned(), json!("recording"));
            object.insert("started_wall_ms".to_owned(), json!(started.wall_ms));
            object.insert(
                "tracks".to_owned(),
                Value::Array(
                    tracks
                        .iter()
                        .enumerate()
                        .map(|(at, track)| track.json(at))
                        .collect(),
                ),
            );
            object.insert("end".to_owned(), Value::Null);
        }
        write_summary(&files.dir, &summary)?;
        Ok(Self {
            state: tracks.iter().map(|_| TrackState::default()).collect(),
            files,
            tracks,
            limits,
            started,
            deadline_ns: started
                .monotonic_ns
                .saturating_add(i64::from(limits.max_seconds) * SECOND_NS),
            frames_file,
            index_file,
            offset: 0,
            bytes: 0,
            frames: 0,
            number: 0,
            last_ms: 0.0,
            flushed_ns: started.monotonic_ns,
            free_checked_ns: i64::MIN,
            summary,
        })
    }

    #[must_use]
    pub const fn frames(&self) -> u64 {
        self.frames
    }

    #[must_use]
    pub const fn written(&self) -> u64 {
        self.bytes
    }

    #[must_use]
    pub const fn started(&self) -> FrameTime {
        self.started
    }

    fn time_up(&self) -> EndReason {
        if self.limits.duration {
            EndReason::Duration
        } else {
            EndReason::Ceiling
        }
    }

    /// Hand what was written to the kernel now and then, and stop at the
    /// free-space floor.
    fn maintain(&mut self, now_ns: i64) -> Option<EndReason> {
        if now_ns - self.flushed_ns >= FLUSH_NS {
            self.flushed_ns = now_ns;
            if let Err(error) = self.flush() {
                return Some(EndReason::Stream(format!("writing the recording: {error}")));
            }
        }
        if now_ns.saturating_sub(self.free_checked_ns) >= FREE_CHECK_NS {
            self.free_checked_ns = now_ns;
            if free_bytes(&self.files.dir).is_some_and(|free| free < self.limits.min_free_bytes) {
                return Some(EndReason::DiskFull);
            }
        }
        None
    }

    /// Hand what was written to the kernel, so that a reader of the files
    /// sees every frame counted so far.
    pub fn flush(&mut self) -> io::Result<()> {
        self.frames_file.flush()?;
        self.index_file.flush()
    }

    /// One frame's line and block, or why the recording must end instead.
    fn write(&mut self, line: &IndexLine, block: &[u8]) -> Result<(), EndReason> {
        let text =
            serde_json::to_string(line).map_err(|error| EndReason::Stream(error.to_string()))?;
        let adds = block.len() as u64 + text.len() as u64 + 1;
        if self.bytes + adds > self.limits.max_bytes {
            return Err(EndReason::Size);
        }
        if self.bytes + adds > self.limits.room_bytes {
            return Err(EndReason::TotalSize);
        }
        let failed =
            |error: io::Error| EndReason::Stream(format!("writing the recording: {error}"));
        self.frames_file.write_all(block).map_err(failed)?;
        self.index_file
            .write_all(text.as_bytes())
            .and_then(|()| self.index_file.write_all(b"\n"))
            .map_err(failed)?;
        self.offset += block.len() as u64;
        self.bytes += adds;
        self.frames += 1;
        self.last_ms = self.last_ms.max(line.ms);
        Ok(())
    }

    /// Put a frame of a clip into the files as it was kept in the history.
    pub fn write_clip_frame(
        &mut self,
        entry: &FrameEntry,
        block: &[u8],
        before: bool,
    ) -> Result<(), EndReason> {
        self.number += 1;
        let line = self.line(self.number, entry.track, entry, block.len(), before);
        self.write(&line, block)
    }

    fn line(
        &self,
        number: u64,
        track: usize,
        entry: &FrameEntry,
        block: usize,
        before: bool,
    ) -> IndexLine {
        let area = self.tracks.get(track).map(|track| &track.area);
        IndexLine {
            n: number,
            ms: relative_ms(entry.at.monotonic_ns, self.started.monotonic_ns),
            wall_ms: entry.at.wall_ms,
            monitor: self
                .tracks
                .get(track)
                .map_or(0, |track| track.monitor.index),
            track,
            key: entry.key,
            first: entry.first,
            lost: entry.lost,
            pixels: entry.change.pixels,
            step: entry.change.step,
            boxes: area.map_or_else(Vec::new, |area| {
                entry
                    .change
                    .boxes
                    .iter()
                    .map(|pixels| to_global(*pixels, area, entry.width, entry.height))
                    .collect()
            }),
            bytes: block as u64,
            offset: self.offset,
            w: entry.width,
            h: entry.height,
            before,
        }
    }

    /// Flush, and complete the summary: how it ended, how much it holds.
    pub fn finish(
        mut self,
        reason: &Value,
        counts: RecorderCounts,
        ended_wall_ms: i64,
    ) -> io::Result<u64> {
        let flushed = self.flush();
        let frames_file = self
            .frames_file
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        let index_file = self
            .index_file
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        frames_file.sync_all()?;
        index_file.sync_all()?;
        if let Some(object) = self.summary.as_object_mut() {
            object.insert("state".to_owned(), json!("finished"));
            object.insert("end".to_owned(), reason.clone());
            object.insert("ended_wall_ms".to_owned(), json!(ended_wall_ms));
            object.insert("frames".to_owned(), json!(self.frames));
            object.insert("bytes".to_owned(), json!(self.bytes));
            object.insert("last_ms".to_owned(), json!(self.last_ms));
            object.insert("delivered".to_owned(), json!(counts.delivered));
            object.insert("lost".to_owned(), json!(counts.lost));
            object.insert("unkept".to_owned(), json!(counts.unkept));
        }
        write_summary(&self.files.dir, &self.summary)?;
        flushed.map(|()| self.bytes)
    }
}

impl FrameStore for FileStore {
    fn wants_key(&self, track: usize, at_ns: i64) -> bool {
        self.state[track]
            .last_key_ns
            .is_none_or(|key| at_ns.saturating_sub(key) >= SEGMENT_SECONDS * SECOND_NS)
    }

    fn push(&mut self, track: usize, encoded: Encoded, at: FrameTime, lost: u32) -> Kept {
        if at.monotonic_ns > self.deadline_ns {
            return Kept::End(self.time_up());
        }
        if !encoded.key && self.state[track].last_key_ns.is_none() {
            return Kept::Unkept;
        }
        let number = self.number + 1;
        let entry = FrameEntry {
            number,
            track,
            at,
            width: encoded.width,
            height: encoded.height,
            key: encoded.key,
            first: encoded.first,
            lost,
            change: encoded.change,
            bytes: encoded.block.len(),
        };
        let line = self.line(number, track, &entry, encoded.block.len(), false);
        if let Err(reason) = self.write(&line, &encoded.block) {
            return Kept::End(reason);
        }
        self.number = number;
        if encoded.key {
            self.state[track].last_key_ns = Some(at.monotonic_ns);
        }
        match self.maintain(at.monotonic_ns) {
            Some(reason) => Kept::End(reason),
            None => Kept::Number(number),
        }
    }

    fn tick(&mut self, now_ns: i64) -> Option<EndReason> {
        if now_ns > self.deadline_ns {
            return Some(self.time_up());
        }
        self.maintain(now_ns)
    }

    fn tick_interval(&self) -> Duration {
        TICK
    }

    fn bytes(&self) -> usize {
        usize::try_from(self.bytes).unwrap_or(usize::MAX)
    }

    fn drains(&self) -> bool {
        true
    }
}

/// The index of a recording, in the order it was written; a last line cut
/// short by a crash is left out.
pub fn read_index(dir: &Path) -> io::Result<Vec<IndexLine>> {
    let file = File::open(dir.join(INDEX_FILE))?;
    let mut lines = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        match serde_json::from_str::<IndexLine>(&line) {
            Ok(entry) => lines.push(entry),
            Err(_) => break,
        }
    }
    Ok(lines)
}

/// The stored frames that rebuild frame `number`, read from the files: back
/// to the full picture of its stream. `None` when the index does not show
/// it (a clip's frames from before the clip included).
pub fn read_picture(dir: &Path, number: u64) -> io::Result<Option<(IndexLine, StoredPicture)>> {
    let index = read_index(dir)?;
    let Some(at) = index.iter().position(|line| line.n == number) else {
        return Ok(None);
    };
    let target = &index[at];
    if target.before {
        return Ok(None);
    }
    let Some(key) = index[..=at]
        .iter()
        .rposition(|line| line.track == target.track && line.key)
    else {
        return Ok(None);
    };
    let mut frames = File::open(dir.join(FRAMES_FILE))?;
    let mut blocks: Vec<Arc<[u8]>> = Vec::new();
    for line in index[key..=at]
        .iter()
        .filter(|line| line.track == target.track)
    {
        let length = usize::try_from(line.bytes).map_err(io::Error::other)?;
        let mut block = vec![0_u8; length];
        frames.seek(SeekFrom::Start(line.offset))?;
        frames.read_exact(&mut block)?;
        blocks.push(Arc::from(block));
    }
    let entry = FrameEntry {
        number: target.n,
        track: target.track,
        at: FrameTime {
            monotonic_ns: 0,
            wall_ms: target.wall_ms,
        },
        width: target.w,
        height: target.h,
        key: target.key,
        first: target.first,
        lost: target.lost,
        change: pcbridge_core::recording::Change::default(),
        bytes: blocks.last().map_or(0, |block| block.len()),
    };
    Ok(Some((
        target.clone(),
        StoredPicture::from_blocks(entry, blocks),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcbridge_core::frame::PixelFormat;

    fn spec() -> FrameSpec {
        FrameSpec {
            format: PixelFormat::Bgrx,
            width: 1920,
            height: 1080,
            stride: 1920 * 4 + 64,
            offset: 128,
            size: (1920 * 4 + 64) * 1080,
        }
    }

    #[test]
    fn a_crop_moves_the_start_and_keeps_the_stride() {
        let crop = Crop {
            x: 100,
            y: 10,
            width: 200,
            height: 50,
            monitor_width: 1920,
            monitor_height: 1080,
        };
        let cropped = crop.apply(&spec()).expect("inside");
        assert_eq!((cropped.width, cropped.height), (200, 50));
        assert_eq!(cropped.stride, spec().stride);
        assert_eq!(cropped.offset, 128 + 10 * spec().stride + 400);
        assert_eq!(cropped.size, spec().size - 10 * spec().stride - 400);
    }

    #[test]
    fn a_crop_on_a_scaled_monitor_is_rounded_outwards_and_cut_at_the_edge() {
        // Frame pixels at 1.5 times the logical ones.
        let crop = Crop {
            x: 1,
            y: 1,
            width: 1279,
            height: 1,
            monitor_width: 1280,
            monitor_height: 720,
        };
        let cropped = crop.apply(&spec()).expect("inside");
        assert_eq!((cropped.width, cropped.height), (1920 - 1, 2));
        let outside = Crop { x: 2000, ..crop };
        assert!(outside.apply(&spec()).is_none());
    }

    #[test]
    fn ids_cannot_leave_the_directory() {
        assert!(valid_id("rec-1765550000123-0a1b"));
        for bad in ["", "../x", "a/b", "-x", ".", "a b", &"x".repeat(65)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }
}
