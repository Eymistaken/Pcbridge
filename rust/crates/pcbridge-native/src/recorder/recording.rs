//! Recordings the agent starts: written to disk while they run, ended by a
//! duration, a limit, the grant or the agent.
//!
//! A capture of its own, like the screen history: its own Mutter session and
//! its own streams. A recording asks for every frame the compositor paints,
//! or for a rate, and the history for 16 a second; one session cannot do both,
//! and a second consumer on a node that already streams gets no frame while
//! the screen is still (measured).
//!
//! One recording at a time. When it ends, for whatever reason, a thread of its
//! own stops its streams, completes its files and stops its session, so that
//! the sharing indicator goes with it: the end can come from the PipeWire
//! thread (a broken stream), the worker (a limit) or the lifecycle watchdog
//! (a revoke), and none of them may wait for a file or a D-Bus call.
//!
//! | Trigger | `end.code` |
//! |---|---|
//! | the duration asked for ran out | `DURATION` |
//! | the ceiling (30 min) | `CEILING` |
//! | its byte limit / the limit of all recordings / the disk's floor | `SIZE_LIMIT` / `TOTAL_LIMIT` / `DISK_FLOOR` |
//! | revoke, expiry, screen lock, unknown lock state | `REVOKED`, `SCREEN_LOCKED`, ... |
//! | the agent stopped it | `REQUESTED` |
//! | `shutdown`, host EOF | `HELPER_STOPPED` |
//! | the share stopped from outside, a broken stream | `STREAM_ENDED` |
//! | a frame of another size (new mode or scale) | `DISPLAY_CHANGED` |

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use pcbridge_core::recording::{ClipFrame, FrameTime};
use serde_json::{Value, json};

use super::buffer::{BufferError, BufferMonitor, BufferStatus, ask_for};
use super::requests::end_json;
pub use super::store::RecordingFiles;
use super::store::{FileStore, RecordingLimits, Track, new_recording_dir, recordings_root};
use super::{
    ContinuousSource, EndReason, Recorder, RecorderCounts, StreamShape, monotonic_ns, wall_ms,
};
use crate::lifecycle::{FailClosed, LifecycleFailure};
use crate::platform::linux::capture::CaptureError;
use crate::platform::linux::session::{
    CursorMode, ScreenCastBus, SessionFailure, SessionGuard, SessionHandle, StartRequest,
};

/// How long a stop waits for the files to be complete before it answers.
const FINISH_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingRequest {
    pub tracks: Vec<Track>,
    pub topology_id: String,
    pub cursor: CursorMode,
    /// 0 for every frame the compositor paints.
    pub fps: u32,
    pub limits: RecordingLimits,
}

impl RecordingRequest {
    /// What a stream is asked for: nothing, or the rate that delivers `fps`.
    #[must_use]
    pub fn asked_fps(&self) -> u32 {
        if self.fps == 0 { 0 } else { ask_for(self.fps) }
    }

    fn summary(&self, kind: &str) -> Value {
        json!({
            "kind": kind,
            "fps": self.fps,
            "asked_fps": self.asked_fps(),
            "max_seconds": self.limits.max_seconds,
            "duration_s": self.limits.duration.then_some(self.limits.max_seconds),
            "max_bytes": self.limits.max_bytes,
            "include_pointer": self.cursor == CursorMode::Embedded,
            "topology_id": self.topology_id,
        })
    }
}

/// A recording as the helper knows it.
#[derive(Clone, Debug)]
pub struct RecordingStatus {
    pub files: RecordingFiles,
    pub request: RecordingRequest,
    pub started: FrameTime,
    /// `None` while it runs.
    pub end: Option<EndReason>,
    /// Its files are complete.
    pub finished: bool,
    /// When it ended (`CLOCK_MONOTONIC`), once it has.
    pub ended_ns: Option<i64>,
    pub counts: RecorderCounts,
    pub frames: u64,
    pub bytes: u64,
}

/// What the dispatcher needs of a recorder, whatever it captures with.
pub trait RecordingService: Send + Sync + std::fmt::Debug {
    /// Start a recording into a new directory under `state_dir/recordings`.
    fn start(
        &self,
        request: &RecordingRequest,
        state_dir: &Path,
        guard: &dyn SessionGuard,
    ) -> Result<RecordingFiles, RecordingStartError>;

    /// The recording that runs, or the last one; `None` before the first.
    fn status(&self) -> Option<RecordingStatus>;

    /// End it for `reason` and wait (a few seconds at most) until its files
    /// are complete. True when one was running.
    fn stop_because(&self, reason: EndReason) -> bool;

    /// End it for `reason` without waiting for its files: the finisher
    /// completes them. True when one was running.
    fn end_because(&self, reason: EndReason) -> bool;

    /// Hand what the running recording wrote to the kernel, so that its
    /// files show every frame its status counts.
    fn flush(&self);
}

#[derive(Debug, thiserror::Error)]
pub enum RecordingStartError {
    #[error("a recording is running already ({0}); stop it first")]
    Running(String),
    #[error("the recording files could not be made: {0}")]
    Files(String),
    #[error("{0}")]
    Limit(String),
    #[error(transparent)]
    Capture(#[from] BufferError),
}

impl From<SessionFailure> for RecordingStartError {
    fn from(failure: SessionFailure) -> Self {
        Self::Capture(BufferError::Session(failure))
    }
}

impl From<CaptureError> for RecordingStartError {
    fn from(error: CaptureError) -> Self {
        Self::Capture(BufferError::Capture(error))
    }
}

/// What the end thread leaves.
#[derive(Debug, Default)]
struct Finished {
    done: bool,
    frames: u64,
    bytes: u64,
    /// When the finisher took it over: within milliseconds of the end.
    ended_ns: Option<i64>,
}

struct Current {
    recorder: Recorder<FileStore>,
    files: RecordingFiles,
    request: RecordingRequest,
    started: FrameTime,
    generation: AtomicU64,
    finished: Mutex<Finished>,
    finished_signal: Condvar,
}

impl Current {
    fn finished(&self) -> MutexGuard<'_, Finished> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_finished(&self, timeout: Duration) -> bool {
        let guard = self.finished();
        let (guard, _) = self
            .finished_signal
            .wait_timeout_while(guard, timeout, |finished| !finished.done)
            .unwrap_or_else(PoisonError::into_inner);
        guard.done
    }
}

pub struct ScreenRecorder<B: ScreenCastBus, S: ContinuousSource> {
    session: Arc<SessionHandle<B>>,
    source: Arc<S>,
    /// Held only to look or to swap, never across a bus call or the guard.
    current: Mutex<Option<Arc<Current>>>,
}

impl<B: ScreenCastBus, S: ContinuousSource> std::fmt::Debug for ScreenRecorder<B, S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScreenRecorder")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

fn now() -> FrameTime {
    FrameTime {
        monotonic_ns: monotonic_ns(),
        wall_ms: wall_ms(),
    }
}

impl<B: ScreenCastBus + Send + 'static, S: ContinuousSource + 'static> ScreenRecorder<B, S> {
    #[must_use]
    pub fn new(session: SessionHandle<B>, source: S) -> Self {
        Self {
            session: Arc::new(session),
            source: Arc::new(source),
            current: Mutex::new(None),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<Current>>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self) -> Option<Arc<Current>> {
        self.slot().clone()
    }

    /// End the running recording without waiting. True when it ran.
    fn end(&self, reason: EndReason) -> bool {
        let Some(current) = self.current() else {
            return false;
        };
        let running = current.recorder.end_reason().is_none();
        current.recorder.end(reason);
        running
    }

    fn begin(
        &self,
        request: &RecordingRequest,
        state_dir: &Path,
        guard: &dyn SessionGuard,
    ) -> Result<Arc<Current>, RecordingStartError> {
        self.session.open(
            &StartRequest {
                monitors: request
                    .tracks
                    .iter()
                    .map(|track| track.monitor.connector.clone())
                    .collect(),
                cursor: request.cursor,
                topology_id: request.topology_id.clone(),
            },
            guard,
        )?;
        let nodes = request
            .tracks
            .iter()
            .map(|track| {
                self.session
                    .node_for(&track.monitor.connector)
                    .ok_or_else(|| {
                        SessionFailure::MissingStream(vec![track.monitor.connector.clone()])
                    })
            })
            .collect::<Result<Vec<u32>, _>>()?;
        let files = recordings_root(state_dir)
            .and_then(|root| new_recording_dir(&root, "rec", wall_ms()))
            .map_err(|error| RecordingStartError::Files(error.to_string()))?;
        let started = now();
        let store = FileStore::create(
            files.clone(),
            request.tracks.clone(),
            request.limits,
            started,
            request.summary("recording"),
        )
        .map_err(|error| {
            let _ = std::fs::remove_dir_all(&files.dir);
            RecordingStartError::Files(error.to_string())
        })?;
        let depths: Vec<u32> = request.tracks.iter().map(glow_depth).collect();
        let shapes: Vec<StreamShape> = request
            .tracks
            .iter()
            .map(|track| StreamShape {
                crop: track.crop(),
                fixed_size: true,
            })
            .collect();
        let (ended, finished) = mpsc::channel::<(FileStore, EndReason)>();
        let (recorder, sink) = Recorder::start_with(
            store,
            &depths,
            &shapes,
            Box::new(move |store, reason| {
                let _ = ended.send((store, reason.clone()));
            }),
        )?;
        let current = Arc::new(Current {
            recorder,
            files,
            request: request.clone(),
            started,
            generation: AtomicU64::new(0),
            finished: Mutex::new(Finished::default()),
            finished_signal: Condvar::new(),
        });
        self.spawn_finisher(&current, finished);
        *self.slot() = Some(Arc::clone(&current));
        let generation = match self.source.start(&nodes, request.asked_fps(), sink) {
            Ok(generation) => generation,
            Err(error) => {
                current.recorder.end(EndReason::Stream(error.to_string()));
                return Err(error.into());
            }
        };
        // `end` sets the reason before the finisher reads the generation;
        // this stores it before it reads the reason (see `ScreenBuffer`).
        current.generation.store(generation, Ordering::SeqCst);
        if current.recorder.end_reason().is_some() {
            self.source.stop(generation);
        }
        if let Some(reason) = self.session.fail_closed_reason() {
            current.recorder.end(EndReason::Grant(reason));
            return Err(SessionFailure::Guard(reason).into());
        }
        if let Err(reason) = guard.check() {
            current.recorder.end(EndReason::Grant(reason));
            return Err(SessionFailure::Guard(reason).into());
        }
        Ok(current)
    }

    /// The thread that completes a recording once it is over: its streams
    /// stop, its files are completed, its session stops.
    fn spawn_finisher(
        &self,
        current: &Arc<Current>,
        ended: mpsc::Receiver<(FileStore, EndReason)>,
    ) {
        let current = Arc::clone(current);
        let session = Arc::clone(&self.session);
        let source = Arc::clone(&self.source);
        let spawned = thread::Builder::new()
            .name("pcbridge-recording-end".to_owned())
            .spawn(move || {
                // Gone without an end only when the recorder is: nothing to do.
                let Ok((store, reason)) = ended.recv() else {
                    return;
                };
                current.finished().ended_ns = Some(monotonic_ns());
                let generation = current.generation.load(Ordering::SeqCst);
                if generation != 0 {
                    source.stop(generation);
                }
                let (frames, bytes) = (store.frames(), store.written());
                let counts = current.recorder.counts();
                if let Err(error) = store.finish(&end_json(&reason), counts, wall_ms()) {
                    eprintln!("pcbridge-native: completing a recording failed: {error}");
                }
                let _ = session.stop();
                let mut finished = current.finished();
                *finished = Finished {
                    done: true,
                    frames,
                    bytes,
                    ended_ns: finished.ended_ns,
                };
                current.finished_signal.notify_all();
            });
        if let Err(error) = spawned {
            eprintln!("pcbridge-native: no thread to complete recordings: {error}");
        }
    }
}

/// How deep the grant's glow reaches into a track's picture: the monitor's
/// depth when the area touches an edge it is drawn on, else none.
fn glow_depth(track: &Track) -> u32 {
    let depth = track.monitor.glow_depth;
    if !track.region {
        return depth;
    }
    let (monitor, area) = (&track.monitor, &track.area);
    let near = i64::from(depth);
    let touches = i64::from(area.x - monitor.x) < near
        || i64::from(area.y - monitor.y) < near
        || i64::from(monitor.x) + i64::from(monitor.width)
            - (i64::from(area.x) + i64::from(area.width))
            < near
        || i64::from(monitor.y) + i64::from(monitor.height)
            - (i64::from(area.y) + i64::from(area.height))
            < near;
    if touches { depth } else { 0 }
}

impl Track {
    /// The crop of a region, in the monitor's logical pixels.
    #[must_use]
    pub fn crop(&self) -> Option<super::Crop> {
        self.region.then(|| super::Crop {
            x: u32::try_from(self.area.x - self.monitor.x).unwrap_or(0),
            y: u32::try_from(self.area.y - self.monitor.y).unwrap_or(0),
            width: self.area.width,
            height: self.area.height,
            monitor_width: self.monitor.width,
            monitor_height: self.monitor.height,
        })
    }

    /// A part of `monitor`, given on the global canvas: `None` unless it lies
    /// wholly inside it.
    #[must_use]
    pub fn region(monitor: &BufferMonitor, rect: [i64; 4]) -> Option<Self> {
        let [x, y, width, height] = rect;
        let inside = width > 0
            && height > 0
            && x >= i64::from(monitor.x)
            && y >= i64::from(monitor.y)
            && x + width <= i64::from(monitor.x) + i64::from(monitor.width)
            && y + height <= i64::from(monitor.y) + i64::from(monitor.height);
        inside.then(|| Self {
            monitor: monitor.clone(),
            area: BufferMonitor {
                x: i32::try_from(x).unwrap_or(0),
                y: i32::try_from(y).unwrap_or(0),
                width: u32::try_from(width).unwrap_or(0),
                height: u32::try_from(height).unwrap_or(0),
                ..monitor.clone()
            },
            region: true,
        })
    }
}

impl<B: ScreenCastBus + Send + 'static, S: ContinuousSource + 'static> RecordingService
    for ScreenRecorder<B, S>
{
    fn start(
        &self,
        request: &RecordingRequest,
        state_dir: &Path,
        guard: &dyn SessionGuard,
    ) -> Result<RecordingFiles, RecordingStartError> {
        guard.check().map_err(SessionFailure::Guard)?;
        if let Some(current) = self.current() {
            if current.recorder.end_reason().is_none() {
                return Err(RecordingStartError::Running(current.files.id.clone()));
            }
            // The last one is over; its session must be stopped before this
            // one opens.
            current.wait_finished(FINISH_WAIT);
        }
        let previous = self.current();
        match self.begin(request, state_dir, guard) {
            Ok(current) => Ok(current.files.clone()),
            Err(error) => {
                let began = self.current().filter(|current| {
                    !previous
                        .as_ref()
                        .is_some_and(|old| Arc::ptr_eq(old, current))
                });
                match began {
                    // Ended by `begin`; a start that failed and wrote nothing
                    // leaves no directory behind, and no status.
                    Some(current) => {
                        current.recorder.end(EndReason::Stream(error.to_string()));
                        if current.wait_finished(FINISH_WAIT) && current.finished().frames == 0 {
                            let _ = std::fs::remove_dir_all(&current.files.dir);
                            *self.slot() = previous;
                        }
                    }
                    None => {
                        let _ = self.session.stop();
                    }
                }
                Err(error)
            }
        }
    }

    fn status(&self) -> Option<RecordingStatus> {
        let current = self.current()?;
        let finished = current.finished();
        let (frames, bytes) = if finished.done {
            (finished.frames, finished.bytes)
        } else {
            current
                .recorder
                .with_store(|store| (store.frames(), store.written()))
                .unwrap_or((finished.frames, finished.bytes))
        };
        Some(RecordingStatus {
            files: current.files.clone(),
            request: current.request.clone(),
            started: current.started,
            end: current.recorder.end_reason(),
            finished: finished.done,
            ended_ns: finished.ended_ns,
            counts: current.recorder.counts(),
            frames,
            bytes,
        })
    }

    fn flush(&self) {
        if let Some(current) = self.current() {
            let _ = current.recorder.with_store_mut(FileStore::flush);
        }
    }

    fn end_because(&self, reason: EndReason) -> bool {
        self.end(reason)
    }

    fn stop_because(&self, reason: EndReason) -> bool {
        let running = self.end(reason);
        if let Some(current) = self.current() {
            current.wait_finished(FINISH_WAIT);
        }
        running
    }
}

impl<B: ScreenCastBus + Send + 'static, S: ContinuousSource + 'static> FailClosed
    for ScreenRecorder<B, S>
{
    fn close_fail_closed(&self, reason: LifecycleFailure) {
        // Never waits: the finisher completes the files.
        self.end(EndReason::Grant(reason));
        self.session.close_fail_closed(reason);
    }
}

impl<B: ScreenCastBus, S: ContinuousSource> Drop for ScreenRecorder<B, S> {
    fn drop(&mut self) {
        let current = self
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(current) = current {
            current.recorder.end(EndReason::HelperStopped);
            current.wait_finished(FINISH_WAIT);
        }
    }
}

/// Freeze frames of the screen history into a recording on disk: `frames`
/// from [`pcbridge_core::recording::History::clip`], `status` the history's.
/// The clip starts `seconds` before `now`.
pub fn clip_to_files(
    state_dir: &Path,
    status: &BufferStatus,
    frames: &[ClipFrame],
    seconds: u32,
    limits: RecordingLimits,
    now: FrameTime,
) -> Result<(RecordingFiles, u64, u64), RecordingStartError> {
    let files = recordings_root(state_dir)
        .and_then(|root| new_recording_dir(&root, "clip", now.wall_ms))
        .map_err(|error| RecordingStartError::Files(error.to_string()))?;
    let started = FrameTime {
        monotonic_ns: now.monotonic_ns - i64::from(seconds) * 1_000_000_000,
        wall_ms: now.wall_ms - i64::from(seconds) * 1000,
    };
    let tracks: Vec<Track> = status.request.monitors.iter().map(Track::whole).collect();
    let request = RecordingRequest {
        tracks: tracks.clone(),
        topology_id: status.request.topology_id.clone(),
        cursor: status.request.cursor,
        fps: status.request.fps,
        limits,
    };
    let mut summary = request.summary("clip");
    if let Some(object) = summary.as_object_mut() {
        object.insert("duration_s".to_owned(), json!(seconds));
        object.insert("asked_fps".to_owned(), json!(ask_for(status.request.fps)));
    }
    let written = (|| {
        let mut store = FileStore::create(files.clone(), tracks, limits, started, summary)
            .map_err(|error| EndReason::Stream(error.to_string()))?;
        for frame in frames {
            store.write_clip_frame(&frame.entry, &frame.block, frame.before)?;
        }
        let (count, bytes) = (store.frames(), store.written());
        let shown = frames.iter().filter(|frame| !frame.before).count() as u64;
        store
            .finish(
                &json!({"code": "CLIP", "message": format!("the last {seconds} s of the screen history")}),
                RecorderCounts {
                    bytes: usize::try_from(bytes).unwrap_or(usize::MAX),
                    delivered: shown,
                    lost: frames.iter().map(|frame| u64::from(frame.entry.lost)).sum(),
                    unkept: 0,
                },
                now.wall_ms,
            )
            .map_err(|error| EndReason::Stream(error.to_string()))?;
        Ok::<_, EndReason>((count, bytes))
    })();
    match written {
        Ok((count, bytes)) => Ok((files, count, bytes)),
        Err(reason) => {
            let _ = std::fs::remove_dir_all(&files.dir);
            Err(match reason {
                EndReason::Size | EndReason::TotalSize => RecordingStartError::Limit(
                    "the clip is larger than the room left for recordings".to_owned(),
                ),
                other => RecordingStartError::Files(
                    end_json(&other)["message"]
                        .as_str()
                        .unwrap_or("writing the clip failed")
                        .to_owned(),
                ),
            })
        }
    }
}
