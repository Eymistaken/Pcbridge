//! The parameters of the `capture.record_*` and `capture.buffer_clip`
//! requests, their checks, and their answers (docs/native/protocol-v1.md).

use std::path::Path;

use pcbridge_core::ErrorBody;
use serde::Deserialize;
use serde_json::{Value, json};

use super::recording::RecordingStatus;
use super::requests::{BufferGrantParams, BufferReadParams, end_json};
use super::store::{IndexLine, SUMMARY_FILE, valid_id};
use super::{RecordingLimits, monotonic_ns};

/// The longest a recording may run: 30 minutes, the maintainer's ceiling.
pub const MAX_RECORD_SECONDS: u32 = 1800;
/// Every frame (0), or a rate up to this.
pub const MAX_RECORD_FPS: u32 = 60;
pub const MIN_RECORD_BYTES: u64 = 1024 * 1024;
pub const MAX_RECORD_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_TOPOLOGY_BYTES: usize = 16 * 1024;
const MAX_MONITORS: usize = 16;

#[derive(Debug, Deserialize)]
pub(crate) struct RecordSpace {
    pub(crate) max_bytes: u64,
    pub(crate) room_bytes: u64,
    #[serde(default)]
    pub(crate) min_free_bytes: u64,
}

impl RecordSpace {
    fn validate(&self) -> Result<(), &'static str> {
        if !(MIN_RECORD_BYTES..=MAX_RECORD_BYTES).contains(&self.max_bytes) {
            return Err("max_bytes must be between 1 MiB and 64 GiB");
        }
        if self.room_bytes == 0 {
            return Err("room_bytes must be above 0");
        }
        Ok(())
    }

    pub(crate) fn limits(&self, max_seconds: u32, duration: bool) -> RecordingLimits {
        RecordingLimits {
            max_seconds,
            duration,
            max_bytes: self.max_bytes,
            room_bytes: self.room_bytes,
            min_free_bytes: self.min_free_bytes,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct RecordStartParams {
    #[serde(flatten)]
    pub(crate) grant: BufferGrantParams,
    pub(crate) topology_id: String,
    #[serde(default = "default_true")]
    pub(crate) include_pointer: bool,
    /// The monitors to record, by the number `monitor=` uses; all of them
    /// when left out.
    #[serde(default)]
    pub(crate) monitors: Option<Vec<u32>>,
    /// A part of one monitor on the global canvas, instead of `monitors`.
    #[serde(default)]
    pub(crate) region: Option<[i64; 4]>,
    /// 0 for every frame the compositor paints.
    #[serde(default)]
    pub(crate) fps: u32,
    pub(crate) max_seconds: u32,
    /// `max_seconds` is a duration the agent asked for, not the ceiling.
    #[serde(default)]
    pub(crate) duration: bool,
    #[serde(flatten)]
    pub(crate) space: RecordSpace,
}

impl RecordStartParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.grant.validate()?;
        if self.topology_id.is_empty() || self.topology_id.len() > MAX_TOPOLOGY_BYTES {
            return Err("topology_id must be nonempty and bounded");
        }
        if self.fps > MAX_RECORD_FPS {
            return Err("fps must be 0 (every frame) or up to 60");
        }
        if !(1..=MAX_RECORD_SECONDS).contains(&self.max_seconds) {
            return Err("max_seconds must be between 1 and 1800");
        }
        if self
            .monitors
            .as_ref()
            .is_some_and(|monitors| monitors.is_empty() || monitors.len() > MAX_MONITORS)
        {
            return Err("monitors must name 1 to 16 monitors");
        }
        if self.monitors.is_some() && self.region.is_some() {
            return Err("give monitors or region, not both");
        }
        if self
            .region
            .is_some_and(|[_, _, width, height]| width <= 0 || height <= 0)
        {
            return Err("region must have a positive width and height");
        }
        self.space.validate()
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct RecordFrameParams {
    #[serde(flatten)]
    pub(crate) grant: BufferGrantParams,
    pub(crate) id: String,
    pub(crate) number: u64,
}

impl RecordFrameParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.grant.validate()?;
        if !valid_id(&self.id) {
            return Err("id must name a recording");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct BufferClipParams {
    #[serde(flatten)]
    pub(crate) read: BufferReadParams,
    pub(crate) seconds: u32,
    #[serde(flatten)]
    pub(crate) space: RecordSpace,
}

impl BufferClipParams {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.read.validate()?;
        if !(1..=super::requests::MAX_SECONDS).contains(&self.seconds) {
            return Err("seconds must be between 1 and 600");
        }
        self.space.validate()
    }
}

const fn default_true() -> bool {
    true
}

/// The answer of `capture.record_status` and `capture.record_stop`.
#[must_use]
pub fn record_status_json(status: Option<&RecordingStatus>) -> Value {
    let Some(status) = status else {
        return json!({"active": false, "recording": null});
    };
    let request = &status.request;
    let state = match (&status.end, status.finished) {
        (None, _) => "recording",
        (Some(_), false) => "finishing",
        (Some(_), true) => "finished",
    };
    json!({
        "active": status.end.is_none(),
        "recording": {
            "id": status.files.id,
            "dir": status.files.dir,
            "kind": "recording",
            "state": state,
            "end": status.end.as_ref().map(end_json),
            "started_wall_ms": status.started.wall_ms,
            "elapsed_ms": (status.ended_ns.unwrap_or_else(monotonic_ns)
                - status.started.monotonic_ns)
                / 1_000_000,
            "frames": status.frames,
            "bytes": status.bytes,
            "delivered": status.counts.delivered,
            "lost": status.counts.lost,
            "unkept": status.counts.unkept,
            "fps": request.fps,
            "asked_fps": request.asked_fps(),
            "max_seconds": request.limits.max_seconds,
            "duration_s": request.limits.duration.then_some(request.limits.max_seconds),
            "max_bytes": request.limits.max_bytes,
            "tracks": request
                .tracks
                .iter()
                .enumerate()
                .map(|(at, track)| track.json(at))
                .collect::<Vec<_>>(),
        },
    })
}

/// The answer of `capture.record_frame`: one frame of a recording on disk as
/// a PNG.
pub fn record_frame_reply(
    dir: &Path,
    line: &IndexLine,
    picture: &pcbridge_core::recording::StoredPicture,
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
    let summary: Value = std::fs::read(dir.join(SUMMARY_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let rect = summary["tracks"]
        .as_array()
        .and_then(|tracks| tracks.get(line.track))
        .map_or(Value::Null, |track| track["desktop_rect"].clone());
    Ok((
        json!({
            "number": line.n,
            "ms": line.ms,
            "wall_ms": line.wall_ms,
            "monitor": line.monitor,
            "desktop_rect": rect,
            "pixel_size": [line.w, line.h],
            "key": line.key,
            "mime_type": "image/png",
        }),
        png,
    ))
}

/// A recording this helper cannot find, or a frame its index does not show.
#[must_use]
pub fn record_gone(message: String) -> ErrorBody {
    ErrorBody {
        code: "RECORDING_NOT_FOUND".to_owned(),
        message,
        retryable: false,
        category: "capture".to_owned(),
    }
}

/// A recording runs already.
#[must_use]
pub fn recording_running(id: &str) -> ErrorBody {
    ErrorBody {
        code: "RECORDING_ACTIVE".to_owned(),
        message: format!("a recording is running already ({id}): stop it first"),
        retryable: true,
        category: "capture".to_owned(),
    }
}

/// A clip larger than the room left for recordings.
#[must_use]
pub fn recording_limit(message: String) -> ErrorBody {
    ErrorBody {
        code: "RECORDING_LIMIT".to_owned(),
        message,
        retryable: false,
        category: "capture".to_owned(),
    }
}

/// The files could not be written.
#[must_use]
pub fn recording_files(message: String) -> ErrorBody {
    ErrorBody {
        code: "RECORDING_FILES".to_owned(),
        message,
        retryable: false,
        category: "capture".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(extra: Value) -> RecordStartParams {
        let mut params = json!({
            "grant_id": "grant", "revoke_epoch": 1, "topology_id": "v1|x",
            "max_seconds": 15, "max_bytes": 1u64 << 30, "room_bytes": 1u64 << 31,
        });
        params
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        serde_json::from_value(params).expect("parses")
    }

    #[test]
    fn start_parameters_are_bounded() {
        assert!(start(json!({})).validate().is_ok());
        assert_eq!(start(json!({})).fps, 0, "every frame by default");
        assert!(start(json!({"fps": 61})).validate().is_err());
        assert!(start(json!({"max_seconds": 0})).validate().is_err());
        assert!(start(json!({"max_seconds": 1801})).validate().is_err());
        assert!(start(json!({"max_seconds": 1800})).validate().is_ok());
        assert!(start(json!({"monitors": []})).validate().is_err());
        assert!(
            start(json!({"monitors": [1], "region": [0, 0, 10, 10]}))
                .validate()
                .is_err()
        );
        assert!(start(json!({"region": [0, 0, 0, 10]})).validate().is_err());
        assert!(start(json!({"max_bytes": 1024})).validate().is_err());
        assert!(start(json!({"room_bytes": 0})).validate().is_err());
    }
}
