//! `pcbridge-native export-frames`: the frames of one track of a recording on
//! disk, decoded in order and written to stdout as raw video for an encoder.
//!
//! Stage V4 of `docs/dev/screen-recording-plan.md`. The daemon pipes this
//! straight into ffmpeg, so the pictures never pass through Python, and the
//! format stays the helper's own: nothing else reads `frames.bin`.
//!
//! **A constant rate.** A recording keeps a frame only when something was
//! painted, at the time Mutter gave it. The output has one picture every
//! `1000 / fps` ms from `start_ms` to `end_ms`: the one on the screen at that
//! moment, which is the last frame at or before it (or the first frame, for a
//! moment before any). A still screen repeats one picture; the encoder makes
//! those repeats almost free.
//!
//! **In order, once.** Each stored frame is applied once, from the last full
//! picture at or before `start_ms`. Reading every frame through
//! `capture.record_frame` would decode up to a whole segment for each.
//!
//! **No grant.** It reads files this user's recordings already are, and shows
//! them to no one: the daemon asks for the grant before it starts an export,
//! and the result goes into the recording's own directory.
//!
//! **The reader may stop early.** When ffmpeg closes the pipe (its size limit
//! reached, or it failed), writing fails with a broken pipe; the export ends
//! there and says so in its summary, and the daemon decides from ffmpeg's
//! answer what that means.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use pcbridge_core::recording::{Rebuilder, RecordingError};
use serde_json::{Value, json};

use super::store::{FRAMES_FILE, IndexLine, read_index};

/// The highest rate an export writes.
pub const MAX_FPS: u32 = 60;
/// The most pictures one export writes: 30 minutes at 60 fps.
pub const MAX_PICTURES: u64 = 30 * 60 * 60 + 1;

/// What to export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportRequest {
    pub dir: PathBuf,
    pub track: usize,
    pub fps: u32,
    /// Milliseconds on the recording's clock; `None` from 0.
    pub start_ms: Option<f64>,
    /// `None` up to the track's last frame.
    pub end_ms: Option<f64>,
}

/// What was written.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExportSummary {
    pub width: u32,
    pub height: u32,
    /// Pictures written to the output.
    pub pictures: u64,
    /// Pictures the range asked for.
    pub planned: u64,
    /// Stored frames decoded.
    pub decoded: u64,
    /// The reader closed the pipe before every picture was written.
    pub stopped_early: bool,
}

impl ExportSummary {
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "width": self.width,
            "height": self.height,
            "pictures": self.pictures,
            "planned": self.planned,
            "decoded": self.decoded,
            "stopped_early": self.stopped_early,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("{0}")]
    Invalid(String),
    #[error("the recording cannot be read: {0}")]
    Read(#[from] io::Error),
    #[error(transparent)]
    Damaged(#[from] RecordingError),
}

impl ExportRequest {
    /// The command line after `export-frames`: `<dir> <track> <fps>
    /// <start_ms|-> <end_ms|->`.
    pub fn from_args(arguments: &[&str]) -> Result<Self, String> {
        let [dir, track, fps, start, end] = arguments else {
            return Err("export-frames takes <dir> <track> <fps> <start_ms|-> <end_ms|->".into());
        };
        let track = track
            .parse::<usize>()
            .map_err(|_| "the track must be a number".to_owned())?;
        let fps = fps
            .parse::<u32>()
            .map_err(|_| "fps must be a number".to_owned())?;
        let time = |value: &str, name: &str| -> Result<Option<f64>, String> {
            if value == "-" {
                return Ok(None);
            }
            value
                .parse::<f64>()
                .ok()
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .map(Some)
                .ok_or_else(|| format!("{name} must be a time in ms of at least 0, or -"))
        };
        let request = Self {
            dir: PathBuf::from(dir),
            track,
            fps,
            start_ms: time(start, "start_ms")?,
            end_ms: time(end, "end_ms")?,
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_FPS).contains(&self.fps) {
            return Err(format!("fps must be between 1 and {MAX_FPS}"));
        }
        if let (Some(start), Some(end)) = (self.start_ms, self.end_ms)
            && end < start
        {
            return Err("end_ms is before start_ms".into());
        }
        Ok(())
    }
}

/// The track's lines in the order written, the ones from before a clip
/// included (they rebuild the frames after them).
fn track_lines(index: Vec<IndexLine>, track: usize) -> Vec<IndexLine> {
    index
        .into_iter()
        .filter(|line| line.track == track)
        .collect()
}

/// Write the pictures of `request` to `out`; see the module.
pub fn export_frames(
    request: &ExportRequest,
    out: &mut impl Write,
) -> Result<ExportSummary, ExportError> {
    request.validate().map_err(ExportError::Invalid)?;
    let dir: &Path = &request.dir;
    let lines = track_lines(read_index(dir)?, request.track);
    let shown: Vec<&IndexLine> = lines.iter().filter(|line| !line.before).collect();
    let (Some(first), Some(last)) = (shown.first(), shown.last()) else {
        return Err(ExportError::Invalid(format!(
            "track {} of this recording has no frame",
            request.track
        )));
    };
    let (width, height) = (lines[0].w, lines[0].h);
    if lines.iter().any(|line| line.w != width || line.h != height) {
        return Err(ExportError::Invalid(
            "the frames of this track are not all the same size".into(),
        ));
    }
    let start = request.start_ms.unwrap_or(0.0);
    let end = request.end_ms.unwrap_or_else(|| last.ms.max(start));
    let step = 1000.0 / f64::from(request.fps);
    // Whole steps from start to end, both ends included.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let planned = (((end - start) / step).floor() as u64 + 1).min(MAX_PICTURES);
    let first_shown_ms = first.ms;

    // Begin at the last full picture whose frame is on the screen at `start`,
    // or at the track's first one.
    let begin = lines
        .iter()
        .rposition(|line| line.key && line.ms <= start.max(first_shown_ms))
        .or_else(|| lines.iter().position(|line| line.key))
        .ok_or_else(|| ExportError::Invalid("the track has no full picture".into()))?;

    let mut frames = BufReader::with_capacity(1 << 20, File::open(dir.join(FRAMES_FILE))?);
    let mut rebuilder = Rebuilder::new(width, height)?;
    let mut block = Vec::new();
    let mut summary = ExportSummary {
        width,
        height,
        planned,
        ..ExportSummary::default()
    };
    let mut next = begin;
    let mut shown_yet = false;
    for picture in 0..planned {
        #[allow(clippy::cast_precision_loss)]
        let at = start + picture as f64 * step;
        // Apply every frame on the screen by `at`; before the first shown
        // frame, that one (and the frames from before a clip it builds on).
        while let Some(line) = lines.get(next) {
            if line.before || line.ms <= at || !shown_yet {
                read_block(&mut frames, line, &mut block)?;
                rebuilder.apply(&block)?;
                summary.decoded += 1;
                next += 1;
                if !line.before {
                    shown_yet = true;
                }
            } else {
                break;
            }
        }
        match out.write_all(rebuilder.rgb()) {
            Ok(()) => summary.pictures += 1,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                summary.stopped_early = true;
                return Ok(summary);
            }
            Err(error) => return Err(error.into()),
        }
    }
    match out.flush() {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => summary.stopped_early = true,
        Err(error) => return Err(error.into()),
    }
    Ok(summary)
}

fn read_block(
    frames: &mut BufReader<File>,
    line: &IndexLine,
    block: &mut Vec<u8>,
) -> Result<(), ExportError> {
    let length = usize::try_from(line.bytes)
        .map_err(|_| ExportError::Invalid("a frame larger than memory".into()))?;
    block.resize(length, 0);
    frames.seek(SeekFrom::Start(line.offset))?;
    frames.read_exact(block)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcbridge_core::frame::{FrameSpec, PixelFormat};
    use pcbridge_core::recording::{Encoder, FrameComparer};
    use std::fs;

    const W: u32 = 96;
    const H: u32 = 40;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pcb-export-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    /// A BGRX frame of one gray `value`.
    fn frame(value: u8) -> (FrameSpec, Vec<u8>) {
        (
            FrameSpec {
                format: PixelFormat::Bgrx,
                width: W,
                height: H,
                stride: W * 4,
                offset: 0,
                size: W * H * 4,
            },
            (0..W * H).flat_map(|_| [value, value, value, 0]).collect(),
        )
    }

    /// A recording of one track with a frame of gray `value` at each `ms`;
    /// `key` frames every `key_every`, and `before` frames for a clip.
    fn write_recording(dir: &Path, frames: &[(f64, u8, bool)], key_every: usize) {
        let mut comparer = FrameComparer::new();
        let mut encoder = Encoder::new(&[0]).expect("encoder");
        let mut bin = Vec::new();
        let mut index = String::new();
        for (at, (ms, value, before)) in frames.iter().enumerate() {
            let (spec, data) = frame(*value);
            let update = comparer
                .compare(&spec, &data)
                .expect("compare")
                .expect("a change");
            let encoded = encoder
                .encode(0, &update, at % key_every == 0)
                .expect("encode")
                .expect("stored");
            let line = json!({
                "n": at + 1, "ms": ms, "wall_ms": 1_000 + at, "monitor": 1, "track": 0,
                "key": encoded.key, "first": encoded.first, "lost": 0, "pixels": 0,
                "step": 0, "boxes": [], "bytes": encoded.block.len(), "offset": bin.len(),
                "w": W, "h": H, "before": before,
            });
            bin.extend_from_slice(&encoded.block);
            index.push_str(&line.to_string());
            index.push('\n');
        }
        fs::write(dir.join(FRAMES_FILE), bin).expect("frames");
        fs::write(dir.join("index.jsonl"), index).expect("index");
    }

    fn request(dir: &Path, fps: u32, start: Option<f64>, end: Option<f64>) -> ExportRequest {
        ExportRequest {
            dir: dir.to_path_buf(),
            track: 0,
            fps,
            start_ms: start,
            end_ms: end,
        }
    }

    /// The gray value of each picture written.
    fn grays(bytes: &[u8]) -> Vec<u8> {
        let size = (W * H * 3) as usize;
        assert_eq!(bytes.len() % size, 0);
        bytes
            .chunks_exact(size)
            .map(|picture| {
                assert!(picture.iter().all(|byte| *byte == picture[0]), "one gray");
                picture[0]
            })
            .collect()
    }

    #[test]
    fn each_picture_is_the_frame_on_the_screen_then() {
        let dir = temp_dir("timing");
        write_recording(
            &dir,
            &[
                (0.0, 10, false),
                (90.0, 20, false),
                (100.0, 30, false),
                (250.0, 40, false),
            ],
            3,
        );
        let mut out = Vec::new();
        let summary = export_frames(&request(&dir, 10, None, Some(300.0)), &mut out).expect("ok");
        // Pictures at 0, 100, 200 and 300 ms.
        assert_eq!(grays(&out), vec![10, 30, 30, 40]);
        assert_eq!(summary.pictures, 4);
        assert_eq!(summary.planned, 4);
        assert_eq!(summary.decoded, 4);
        assert!(!summary.stopped_early);
        assert_eq!((summary.width, summary.height), (W, H));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_range_starts_from_the_last_full_picture_before_it() {
        let dir = temp_dir("range");
        let frames: Vec<(f64, u8, bool)> = (0..10)
            .map(|at| {
                (
                    f64::from(at) * 100.0,
                    10 * u8::try_from(at + 1).expect("small"),
                    false,
                )
            })
            .collect();
        write_recording(&dir, &frames, 4);
        let mut out = Vec::new();
        let summary =
            export_frames(&request(&dir, 5, Some(650.0), Some(900.0)), &mut out).expect("ok");
        // 650 and 850 ms show the frames of 600 and 800 ms.
        assert_eq!(grays(&out), vec![70, 90]);
        // From the full picture at 400 ms: 400, 500, 600, then 700 and 800.
        assert_eq!(summary.decoded, 5);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_clip_rebuilds_from_frames_it_does_not_show() {
        let dir = temp_dir("clip");
        write_recording(
            &dir,
            &[(-500.0, 5, true), (-100.0, 50, false), (200.0, 60, false)],
            10,
        );
        let mut out = Vec::new();
        export_frames(&request(&dir, 10, None, Some(200.0)), &mut out).expect("ok");
        assert_eq!(grays(&out), vec![50, 50, 60]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_moment_before_the_first_frame_shows_the_first_frame() {
        let dir = temp_dir("early");
        write_recording(&dir, &[(150.0, 70, false), (160.0, 80, false)], 10);
        let mut out = Vec::new();
        let summary = export_frames(&request(&dir, 10, None, None), &mut out).expect("ok");
        // 0 and 100 ms are before the first frame; 160 ms is the end.
        assert_eq!(grays(&out), vec![70, 70]);
        assert_eq!(summary.planned, 2);
        fs::remove_dir_all(dir).ok();
    }

    struct Closing(usize);

    impl Write for Closing {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            self.0 -= 1;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_reader_that_closes_ends_it_without_an_error() {
        let dir = temp_dir("closed");
        write_recording(&dir, &[(0.0, 1, false), (500.0, 2, false)], 10);
        let summary =
            export_frames(&request(&dir, 10, None, None), &mut Closing(2)).expect("ends cleanly");
        assert!(summary.stopped_early);
        assert_eq!(summary.pictures, 2);
        assert_eq!(summary.planned, 6);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_command_line_is_checked() {
        assert!(ExportRequest::from_args(&["/d", "0", "30", "-", "-"]).is_ok());
        let parsed = ExportRequest::from_args(&["/d", "1", "60", "10.5", "200"]).expect("ok");
        assert_eq!(parsed.track, 1);
        assert_eq!(parsed.start_ms, Some(10.5));
        assert_eq!(parsed.end_ms, Some(200.0));
        assert!(ExportRequest::from_args(&["/d", "0", "0", "-", "-"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "0", "61", "-", "-"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "x", "30", "-", "-"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "0", "30", "-1", "-"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "0", "30", "NaN", "-"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "0", "30", "200", "100"]).is_err());
        assert!(ExportRequest::from_args(&["/d", "0", "30", "-"]).is_err());
    }

    #[test]
    fn a_track_without_frames_is_refused() {
        let dir = temp_dir("empty");
        write_recording(&dir, &[(0.0, 1, false)], 10);
        let mut out = Vec::new();
        let mut asked = request(&dir, 10, None, None);
        asked.track = 3;
        assert!(matches!(
            export_frames(&asked, &mut out),
            Err(ExportError::Invalid(_))
        ));
        assert!(out.is_empty());
        fs::remove_dir_all(dir).ok();
    }
}
