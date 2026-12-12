//! The parameters of the `capture.buffer_*` requests, their checks, and how
//! the change index is written out (docs/native/protocol-v1.md).
//!
//! The index leaves the helper in **global canvas coordinates**, the one
//! coordinate space every other API uses. It is kept in the pixels of each
//! frame, because that is what the comparison sees.

use std::fmt::Write as _;

use pcbridge_core::ErrorBody;
use pcbridge_core::recording::{FrameEntry, PixelBox, StoredPicture};
use serde::Deserialize;
use serde_json::{Value, json};

use super::EndReason;
use super::buffer::{BufferMonitor, BufferStatus, ask_for};

const MAX_ID_BYTES: usize = 256;
const MAX_TOPOLOGY_BYTES: usize = 16 * 1024;

/// The longest history a request may ask for. The host's own setting stops
/// well below it; this only refuses nonsense.
pub const MAX_SECONDS: u32 = 600;
pub const MAX_FPS: u32 = 60;
pub const MIN_BYTES: u64 = 1024 * 1024;
pub const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Lines of one `capture.buffer_index` answer by default, and at most. A
/// reader that gets `truncated` asks again with `after`.
pub const INDEX_LINES: usize = 5000;
pub const MAX_INDEX_LINES: usize = 50_000;
/// Bytes of one index answer, far below the pipe's 128 MiB payload limit: a
/// payload over that limit would end the helper.
pub const MAX_INDEX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub(crate) struct BufferGrantParams {
    pub(crate) grant_id: String,
    pub(crate) revoke_epoch: u64,
}

impl BufferGrantParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.grant_id.is_empty() || self.grant_id.len() > MAX_ID_BYTES {
            return Err("grant_id must be nonempty and bounded");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct BufferOpenParams {
    #[serde(flatten)]
    pub(crate) grant: BufferGrantParams,
    pub(crate) topology_id: String,
    #[serde(default = "default_true")]
    pub(crate) include_pointer: bool,
    pub(crate) seconds: u32,
    pub(crate) fps: u32,
    pub(crate) max_bytes: u64,
}

impl BufferOpenParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.grant.validate()?;
        if self.topology_id.is_empty() || self.topology_id.len() > MAX_TOPOLOGY_BYTES {
            return Err("topology_id must be nonempty and bounded");
        }
        if !(1..=MAX_SECONDS).contains(&self.seconds) {
            return Err("seconds must be between 1 and 600");
        }
        if !(1..=MAX_FPS).contains(&self.fps) {
            return Err("fps must be between 1 and 60");
        }
        if !(MIN_BYTES..=MAX_BYTES).contains(&self.max_bytes) {
            return Err("max_bytes must be between 1 MiB and 4 GiB");
        }
        Ok(())
    }
}

/// What every read carries: the grant, and the layout the reader converts
/// the answer's global coordinates with.
#[derive(Debug, Deserialize)]
pub(crate) struct BufferReadParams {
    #[serde(flatten)]
    pub(crate) grant: BufferGrantParams,
    pub(crate) topology_id: String,
}

impl BufferReadParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.grant.validate()?;
        if self.topology_id.is_empty() || self.topology_id.len() > MAX_TOPOLOGY_BYTES {
            return Err("topology_id must be nonempty and bounded");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct BufferIndexParams {
    #[serde(flatten)]
    pub(crate) read: BufferReadParams,
    /// Only the frames numbered above this one: a reader that keeps up asks
    /// for what is new since its last call.
    #[serde(default)]
    pub(crate) after: u64,
    #[serde(default = "default_index_lines")]
    pub(crate) limit: usize,
}

impl BufferIndexParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.read.validate()?;
        if !(1..=MAX_INDEX_LINES).contains(&self.limit) {
            return Err("limit must be between 1 and 50000");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct BufferFrameParams {
    #[serde(flatten)]
    pub(crate) read: BufferReadParams,
    pub(crate) number: u64,
}

const fn default_index_lines() -> usize {
    INDEX_LINES
}

const fn default_true() -> bool {
    true
}

/// Milliseconds since the buffer started, to a tenth. Negative for the frame
/// that was already on the screen when it started.
#[must_use]
pub fn relative_ms(at_ns: i64, started_ns: i64) -> f64 {
    ((at_ns - started_ns) / 100_000) as f64 / 10.0
}

/// A box in the pixels of a frame of `monitor`, on the global canvas. Rounded
/// outwards, so a box never shrinks on a scaled monitor.
#[must_use]
pub fn to_global(pixels: PixelBox, monitor: &BufferMonitor, width: u32, height: u32) -> [i64; 4] {
    let scale_x = f64::from(monitor.width) / f64::from(width.max(1));
    let scale_y = f64::from(monitor.height) / f64::from(height.max(1));
    let x0 = (f64::from(pixels.x) * scale_x).floor() as i64;
    let y0 = (f64::from(pixels.y) * scale_y).floor() as i64;
    let x1 = (f64::from(pixels.x + pixels.width) * scale_x).ceil() as i64;
    let y1 = (f64::from(pixels.y + pixels.height) * scale_y).ceil() as i64;
    [
        i64::from(monitor.x) + x0,
        i64::from(monitor.y) + y0,
        x1 - x0,
        y1 - y0,
    ]
}

/// One line of the index.
#[must_use]
pub fn index_line(entry: &FrameEntry, status: &BufferStatus) -> Value {
    let monitor = status.request.monitors.get(entry.track);
    let boxes: Vec<[i64; 4]> = monitor.map_or_else(Vec::new, |monitor| {
        entry
            .change
            .boxes
            .iter()
            .map(|pixels| to_global(*pixels, monitor, entry.width, entry.height))
            .collect()
    });
    json!({
        "n": entry.number,
        "ms": relative_ms(entry.at.monotonic_ns, status.started.monotonic_ns),
        "wall_ms": entry.at.wall_ms,
        "monitor": monitor.map_or(0, |monitor| monitor.index),
        "key": entry.key,
        "first": entry.first,
        "lost": entry.lost,
        "pixels": entry.change.pixels,
        "step": entry.change.step,
        "boxes": boxes,
        "bytes": entry.bytes,
    })
}

/// A part of the index as JSON lines.
#[derive(Debug, Default)]
pub struct IndexPart {
    pub text: Vec<u8>,
    pub lines: usize,
    /// More frames follow: ask again with `after` = `last_listed`.
    pub truncated: bool,
    pub last_listed: Option<u64>,
}

/// The frames numbered above `after`, in number order (the order they
/// arrived, so `after` pages through them without a gap), at most `limit`
/// lines and [`MAX_INDEX_BYTES`]. It goes in the payload: a busy minute
/// does not fit a 64 KiB header.
#[must_use]
pub fn index_lines(status: &BufferStatus, after: u64, limit: usize) -> IndexPart {
    let mut entries: Vec<&FrameEntry> = status
        .entries
        .iter()
        .filter(|entry| entry.number > after)
        .collect();
    entries.sort_by_key(|entry| entry.number);
    let mut part = IndexPart::default();
    let mut text = String::new();
    for entry in &entries {
        let line = index_line(entry, status).to_string();
        if part.lines == limit || text.len() + line.len() + 1 > MAX_INDEX_BYTES {
            part.truncated = true;
            break;
        }
        let _ = writeln!(text, "{line}");
        part.lines += 1;
        part.last_listed = Some(entry.number);
    }
    part.text = text.into_bytes();
    part
}

/// The lowest and the highest frame number the history shows.
fn numbers(status: &BufferStatus) -> (Option<u64>, Option<u64>) {
    let numbers = status.entries.iter().map(|entry| entry.number);
    (numbers.clone().min(), numbers.max())
}

/// Why a history is over, for the host.
#[must_use]
pub fn end_json(reason: &EndReason) -> Value {
    let message = match reason {
        EndReason::Grant(_) => "the desktop grant closed or the screen locked".to_owned(),
        EndReason::Stream(message) => message.clone(),
        EndReason::Layout => {
            "the display layout changed: open it again for the new layout".to_owned()
        }
        EndReason::Requested => "it was closed".to_owned(),
        EndReason::Duration => "the duration it was asked for ran out".to_owned(),
        EndReason::Ceiling => "it reached the longest a recording may run".to_owned(),
        EndReason::Size => "it reached the size limit of one recording".to_owned(),
        EndReason::TotalSize => "all recordings together reached their size limit".to_owned(),
        EndReason::DiskFull => "the disk's free space fell to the floor".to_owned(),
        EndReason::HelperStopped => {
            "the helper stopped: the desktop grant closed or the server stopped".to_owned()
        }
    };
    json!({"code": reason.code(), "message": message})
}

/// The answer of `capture.buffer_status`; `None` before the first open.
#[must_use]
pub fn status_json(status: Option<&BufferStatus>) -> Value {
    let Some(status) = status else {
        return json!({"open": false, "end": null});
    };
    let request = &status.request;
    let started = status.started.monotonic_ns;
    let (first, last) = numbers(status);
    let oldest = status.entries.first();
    let newest = status.entries.last();
    json!({
        "open": status.end.is_none(),
        "end": status.end.as_ref().map(end_json),
        "seconds": request.limits.seconds,
        "fps": request.fps,
        "asked_fps": ask_for(request.fps),
        "max_bytes": request.limits.bytes,
        "include_pointer": request.cursor == crate::platform::linux::session::CursorMode::Embedded,
        "started_wall_ms": status.started.wall_ms,
        "bytes": status.counts.bytes,
        "delivered": status.counts.delivered,
        "lost": status.counts.lost,
        "unkept": status.counts.unkept,
        "frames": status.entries.len(),
        "first": first,
        "last": last,
        "oldest_ms": oldest.map(|entry| relative_ms(entry.at.monotonic_ns, started)),
        "newest_ms": newest.map(|entry| relative_ms(entry.at.monotonic_ns, started)),
        "monitors": monitors_json(&request.monitors),
    })
}

/// A read of a history that is not running.
#[must_use]
pub fn not_open(status: Option<&BufferStatus>) -> ErrorBody {
    let message = match status.and_then(|status| status.end.as_ref()) {
        Some(reason) => format!(
            "the screen history is not running ({}): open it again with capture.buffer_open",
            reason.code()
        ),
        None => "the screen history is not open".to_owned(),
    };
    ErrorBody {
        code: "BUFFER_NOT_OPEN".to_owned(),
        message,
        retryable: true,
        category: "capture".to_owned(),
    }
}

/// The answer of `capture.buffer_index`: a summary, and the lines in the
/// payload.
#[must_use]
pub fn index_reply(status: &BufferStatus, after: u64, limit: usize) -> (Value, Vec<u8>) {
    let part = index_lines(status, after, limit);
    (
        json!({
            "frames": part.lines,
            "after": after,
            "truncated": part.truncated,
            "next_after": part.last_listed.unwrap_or(after),
            "last": numbers(status).1,
            "started_wall_ms": status.started.wall_ms,
            "monitors": monitors_json(&status.request.monitors),
            "mime_type": "application/x-ndjson",
        }),
        part.text,
    )
}

/// The answer of `capture.buffer_frame`: one frame as a PNG.
pub fn frame_reply(
    status: &BufferStatus,
    picture: &StoredPicture,
) -> Result<(Value, Vec<u8>), ErrorBody> {
    let damaged = |message: String| ErrorBody {
        code: "INVALID_FRAME".to_owned(),
        message,
        retryable: false,
        category: "capture".to_owned(),
    };
    let frame = picture
        .decode()
        .map_err(|error| damaged(error.to_string()))?;
    let png = frame.to_png().map_err(|error| damaged(error.to_string()))?;
    let entry = &picture.entry;
    let monitor = status.request.monitors.get(entry.track);
    Ok((
        json!({
            "number": entry.number,
            "ms": relative_ms(entry.at.monotonic_ns, status.started.monotonic_ns),
            "wall_ms": entry.at.wall_ms,
            "monitor": monitor.map_or(0, |monitor| monitor.index),
            "desktop_rect": monitor.map(|monitor| [
                i64::from(monitor.x),
                i64::from(monitor.y),
                i64::from(monitor.width),
                i64::from(monitor.height),
            ]),
            "pixel_size": [entry.width, entry.height],
            "key": entry.key,
            "mime_type": "image/png",
        }),
        png,
    ))
}

/// A frame number the history no longer holds, or never did.
#[must_use]
pub fn frame_gone(number: u64) -> ErrorBody {
    ErrorBody {
        code: "FRAME_GONE".to_owned(),
        message: format!("frame {number} is not in the screen history"),
        retryable: false,
        category: "capture".to_owned(),
    }
}

/// The monitors the buffer covers, as the host knows them.
#[must_use]
pub fn monitors_json(monitors: &[BufferMonitor]) -> Value {
    Value::Array(
        monitors
            .iter()
            .map(|monitor| {
                json!({
                    "index": monitor.index,
                    "connector": monitor.connector,
                    "desktop_rect": [monitor.x, monitor.y, monitor.width, monitor.height],
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(x: i32, width: u32, height: u32) -> BufferMonitor {
        BufferMonitor {
            index: 2,
            connector: "DP-4".to_owned(),
            x,
            y: 0,
            width,
            height,
            glow_depth: 0,
        }
    }

    #[test]
    fn a_box_moves_onto_its_monitor() {
        let pixels = PixelBox {
            x: 64,
            y: 128,
            width: 10,
            height: 20,
        };
        assert_eq!(
            to_global(pixels, &monitor(1920, 1920, 1080), 1920, 1080),
            [1984, 128, 10, 20]
        );
    }

    #[test]
    fn a_box_on_a_scaled_monitor_is_rounded_outwards() {
        // Frame pixels at 1.5 times the canvas.
        let pixels = PixelBox {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        assert_eq!(
            to_global(pixels, &monitor(0, 1280, 720), 1920, 1080),
            [0, 0, 2, 2]
        );
    }

    #[test]
    fn milliseconds_count_from_the_start() {
        assert!((relative_ms(1_012_345_678, 1_000_000_000) - 12.3).abs() < 1e-9);
        assert!((relative_ms(999_000_000, 1_000_000_000) + 1.0).abs() < 1e-9);
    }

    #[test]
    fn open_parameters_are_bounded() {
        let open = |seconds, fps, max_bytes| BufferOpenParams {
            grant: BufferGrantParams {
                grant_id: "grant".to_owned(),
                revoke_epoch: 1,
            },
            topology_id: "v1|x".to_owned(),
            include_pointer: true,
            seconds,
            fps,
            max_bytes,
        };
        assert!(open(60, 15, 256 << 20).validate().is_ok());
        assert!(open(0, 15, 256 << 20).validate().is_err());
        assert!(open(601, 15, 256 << 20).validate().is_err());
        assert!(open(60, 0, 256 << 20).validate().is_err());
        assert!(open(60, 61, 256 << 20).validate().is_err());
        assert!(open(60, 15, 1024).validate().is_err());
        assert!(open(60, 15, MAX_BYTES + 1).validate().is_err());
    }
}
