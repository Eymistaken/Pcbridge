//! Keeping the frames of continuous streams, off the thread that delivers
//! them.
//!
//! ```text
//! transport thread          worker thread             request thread
//! FrameSink::frame  ─job─►  encode, compress  ─►  History  ◄─  entries, picture
//! (compare, copy tiles)     (no lock held)        (short lock)
//! ```
//!
//! The compositor waits for its buffer while [`FrameSink::frame`] runs, so
//! that part only compares and copies the tiles that changed. Compression has
//! a thread of its own: at full rate one scrolling monitor needs most of a
//! core (measured).
//!
//! **Nothing is lost silently.** When the worker falls behind, a frame is
//! skipped *before* it is compared, so the next one still carries its change,
//! and the index says how many were skipped.
//!
//! **Ending drops everything at once.** [`Recorder::end`] frees the history
//! under the same lock a push takes; a frame that is being compressed at that
//! moment finds no history to go into.

mod buffer;
pub mod export;
#[cfg(feature = "test-harness")]
pub mod fixture;
mod layout;
pub mod record_requests;
mod recording;
pub mod requests;
mod store;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pcbridge_core::frame::FrameSpec;
use pcbridge_core::recording::{
    Encoded, Encoder, FrameComparer, FrameEntry, FrameTime, History, HistoryLimits, RecordingError,
    StoredPicture, TileUpdate,
};

pub use buffer::{
    BufferError, BufferMonitor, BufferRequest, BufferService, BufferStatus, ScreenBuffer, ask_for,
};
pub use layout::LayoutWatch;
pub use recording::{
    RecordingFiles, RecordingRequest, RecordingService, RecordingStartError, RecordingStatus,
    ScreenRecorder, clip_to_files,
};
pub use store::{
    Crop, FileStore, IndexLine, RecordingLimits, Track, free_bytes, read_index, read_picture,
    recordings_root, valid_id,
};

use crate::lifecycle::LifecycleFailure;
use crate::platform::linux::capture::CaptureError;

/// Updates waiting for the worker. One holds the tiles that changed, at most
/// a whole picture (8 MB on a full-HD monitor).
const QUEUE: usize = 8;

/// The worker drops what is past the time limit this often while no frame
/// comes: a still screen must not keep what left the window.
const TRIM_INTERVAL: Duration = Duration::from_secs(1);

/// A presentation time further than this from the arrival is not on our
/// clock. Measured: 1.5 to 11 ms.
const MAX_PTS_DISTANCE_NS: i64 = 1_000_000_000;

/// One frame in the producer's memory.
pub struct FrameView<'a> {
    pub spec: FrameSpec,
    /// The whole mapped region.
    pub data: &'a [u8],
    pub at: FrameTime,
}

/// Where a continuous source delivers. Called on the source's own thread,
/// while the producer waits for the buffer.
pub trait FrameSink: Send {
    fn frame(&mut self, stream: usize, view: &FrameView<'_>);

    /// A stream ended or broke. No more frames are expected.
    fn failed(&mut self, reason: &str);
}

/// The transport of a continuous capture: PipeWire, or a fake in the tests.
pub trait ContinuousSource: Send + Sync {
    /// Deliver every frame of every node to `sink`, at most `max_fps` a
    /// second each; 0 for every frame the compositor paints. Stream numbers
    /// are the positions in `nodes`. Returns the start's generation, never
    /// 0, which `stop` names.
    fn start(
        &self,
        nodes: &[u32],
        max_fps: u32,
        sink: Box<dyn FrameSink>,
    ) -> Result<u64, CaptureError>;

    /// Stop delivering for the start `generation`, and nothing started
    /// after it. Returns without waiting: a fail-closed path calls it.
    fn stop(&self, generation: u64);
}

/// Why a recording is over.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndReason {
    /// The grant closed, the screen locked, or one of them is unknown.
    Grant(LifecycleFailure),
    /// The capture broke: the share was stopped from outside, the compositor
    /// left, or a frame could not be stored.
    Stream(String),
    /// The monitors moved, were added or removed, or changed their scale:
    /// the boxes of the index would no longer be on the global canvas.
    Layout,
    Requested,
    /// A recording on disk: the duration it was asked for ran out.
    Duration,
    /// A recording on disk: it reached the longest a recording may run.
    Ceiling,
    /// A recording on disk: it reached its own byte limit.
    Size,
    /// A recording on disk: all recordings together reached their limit.
    TotalSize,
    /// A recording on disk: the disk's free space fell to the floor.
    DiskFull,
    /// The helper stopped (`shutdown`, the host went away): the grant it was
    /// started for has closed, or the server stopped.
    HelperStopped,
}

impl EndReason {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Grant(failure) => failure.code(),
            Self::Stream(_) => "STREAM_ENDED",
            Self::Layout => "DISPLAY_CHANGED",
            Self::Requested => "REQUESTED",
            Self::Duration => "DURATION",
            Self::Ceiling => "CEILING",
            Self::Size => "SIZE_LIMIT",
            Self::TotalSize => "TOTAL_LIMIT",
            Self::DiskFull => "DISK_FLOOR",
            Self::HelperStopped => "HELPER_STOPPED",
        }
    }
}

/// What became of one frame handed to a [`FrameStore`].
#[derive(Debug, Eq, PartialEq)]
pub enum Kept {
    /// Kept under this number.
    Number(u64),
    /// Not kept, and the recording goes on: a full picture larger than the
    /// limit, or a frame that builds on one that is gone.
    Unkept,
    /// Not kept: the recording must end.
    End(EndReason),
}

/// Where the compressed frames of a recording go: the history in memory, or
/// a file.
pub trait FrameStore: Send + 'static {
    /// Must the next frame of `track`, taken at `at_ns`, be a full picture?
    fn wants_key(&self, track: usize, at_ns: i64) -> bool;

    fn push(&mut self, track: usize, encoded: Encoded, at: FrameTime, lost: u32) -> Kept;

    /// Called while no frame comes, every [`Self::tick_interval`].
    fn tick(&mut self, now_ns: i64) -> Option<EndReason>;

    fn tick_interval(&self) -> Duration;

    fn bytes(&self) -> usize;

    /// Does an end from outside (a stop, a revoke) let the worker write what
    /// is already queued first? The history is freed at once instead: what
    /// it holds is gone with the grant, while a file keeps what was recorded.
    fn drains(&self) -> bool {
        false
    }
}

impl FrameStore for History {
    fn wants_key(&self, track: usize, at_ns: i64) -> bool {
        Self::wants_key(self, track, at_ns)
    }

    fn push(&mut self, track: usize, encoded: Encoded, at: FrameTime, lost: u32) -> Kept {
        Self::push(self, track, encoded, at, lost).map_or(Kept::Unkept, Kept::Number)
    }

    fn tick(&mut self, now_ns: i64) -> Option<EndReason> {
        self.trim(now_ns);
        None
    }

    fn tick_interval(&self) -> Duration {
        TRIM_INTERVAL
    }

    fn bytes(&self) -> usize {
        Self::bytes(self)
    }
}

/// A part of a monitor to keep instead of the whole picture, in the
/// monitor's own logical pixels, and whether a change of the frame size ends
/// the recording.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StreamShape {
    pub crop: Option<Crop>,
    /// A recording's boxes are written out as they come, converted with the
    /// layout it started with: a new frame size means a new mode or scale.
    pub fixed_size: bool,
}

/// `CLOCK_MONOTONIC` in nanoseconds: the clock of PipeWire's presentation
/// times, and the one `std::time::Instant` reads without saying so.
#[must_use]
pub fn monotonic_ns() -> i64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec * 1_000_000_000 + now.tv_nsec
}

#[must_use]
pub fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(i64::MAX))
}

/// When a frame was on the screen: the producer's presentation time, or the
/// arrival where it gives none or one from another clock. `wall_ms` is the
/// wall clock at the arrival, moved back by the same distance.
#[must_use]
pub fn frame_time(pts_ns: Option<i64>, arrival_ns: i64, wall_ms: i64) -> FrameTime {
    let monotonic_ns = pts_ns
        .filter(|pts| *pts > 0 && pts.abs_diff(arrival_ns) < MAX_PTS_DISTANCE_NS as u64)
        .unwrap_or(arrival_ns);
    FrameTime {
        monotonic_ns,
        wall_ms: wall_ms - (arrival_ns - monotonic_ns) / 1_000_000,
    }
}

struct Job {
    track: usize,
    update: TileUpdate,
    at: FrameTime,
    lost: u32,
}

type Finish<S> = Box<dyn Fn(S, &EndReason) + Send + Sync>;

struct Shared<S: FrameStore> {
    state: Mutex<State<S>>,
    /// What happens to the store once the recording is over: dropped (the
    /// history), or finished and closed (a file).
    finish: Finish<S>,
    /// An end from outside lets the worker write what is already queued
    /// first (a file), instead of freeing the store at once (the history).
    drain: bool,
    /// Read by the transport and the worker on every frame, so that neither
    /// does work for a recording that is over.
    ended: AtomicBool,
    waiting: AtomicUsize,
    delivered: AtomicU64,
    lost: AtomicU64,
    unkept: AtomicU64,
}

/// `history` is `None` exactly when `end` is set.
struct State<S> {
    history: Option<S>,
    end: Option<EndReason>,
}

impl<S: FrameStore> Shared<S> {
    fn state(&self) -> MutexGuard<'_, State<S>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first reason stays. Unless the store drains, it is let go at
    /// once; otherwise the worker lets go of it once the queue is empty.
    fn end(&self, reason: EndReason) {
        self.ended.store(true, Ordering::Release);
        {
            let mut state = self.state();
            if state.end.is_none() {
                state.end = Some(reason);
            }
        }
        if !self.drain {
            self.release();
        }
    }

    fn is_over(&self) -> bool {
        self.state().end.is_some()
    }

    /// Hand the store of a recording that is over to `finish`.
    fn release(&self) {
        let (store, reason) = {
            let mut state = self.state();
            (state.history.take(), state.end.clone())
        };
        // Freeing up to the byte limit, or closing a file, happens outside
        // the lock.
        if let (Some(store), Some(reason)) = (store, reason) {
            (self.finish)(store, &reason);
        }
    }

    /// End for `reason` and let go of the store now, queue or not.
    fn end_now(&self, reason: EndReason) {
        self.end(reason);
        self.release();
    }
}

/// One recording: the worker thread and the store it fills, the history in
/// memory unless said otherwise.
pub struct Recorder<S: FrameStore = History> {
    shared: Arc<Shared<S>>,
}

impl<S: FrameStore> std::fmt::Debug for Recorder<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Recorder")
            .field("end", &self.shared.state().end)
            .finish_non_exhaustive()
    }
}

/// Counters of one recording.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecorderCounts {
    /// Bytes the history holds.
    pub bytes: usize,
    /// Frames the compositor delivered, identical ones included.
    pub delivered: u64,
    /// Frames skipped because the worker was behind or the buffer was bad.
    pub lost: u64,
    /// Frames compressed but not kept: a full picture larger than the byte
    /// limit, and the frames that would have built on it. While it grows,
    /// the history holds less than its time limit, or nothing.
    pub unkept: u64,
}

impl Recorder<History> {
    /// Start the worker. One stream per entry of `glow_depths` (how far the
    /// grant's glow reaches into that picture, in its pixels).
    ///
    /// The worker ends when the recording does or when the sink is dropped.
    pub fn start(
        limits: HistoryLimits,
        glow_depths: &[u32],
    ) -> Result<(Self, Box<dyn FrameSink>), CaptureError> {
        let shapes = vec![StreamShape::default(); glow_depths.len()];
        Self::start_with(
            History::new(limits, glow_depths.len()),
            glow_depths,
            &shapes,
            Box::new(|history, _| drop(history)),
        )
    }

    /// The change index as of now; empty once the recording is over.
    #[must_use]
    pub fn entries(&self) -> Vec<FrameEntry> {
        self.shared
            .state()
            .history
            .as_ref()
            .map_or_else(Vec::new, |history| {
                history
                    .entries(monotonic_ns())
                    .into_iter()
                    .cloned()
                    .collect()
            })
    }

    /// The stored frames behind frame `number`, to be decoded without
    /// holding up the recording.
    #[must_use]
    pub fn picture(&self, number: u64) -> Option<StoredPicture> {
        self.shared
            .state()
            .history
            .as_ref()?
            .picture(number, monotonic_ns())
    }

    /// Run `read` on the history while the recording runs.
    pub fn with_history<T>(&self, read: impl FnOnce(&History) -> T) -> Option<T> {
        self.shared.state().history.as_ref().map(read)
    }
}

impl<S: FrameStore> Recorder<S> {
    /// Start the worker for `store`. One stream per entry of `glow_depths`
    /// and of `shapes`. `finish` gets the store once the recording is over,
    /// on the thread that ended it.
    pub fn start_with(
        store: S,
        glow_depths: &[u32],
        shapes: &[StreamShape],
        finish: Finish<S>,
    ) -> Result<(Self, Box<dyn FrameSink>), CaptureError> {
        let encoder = Encoder::new(glow_depths)
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let tracks = glow_depths.len();
        let drain = store.drains();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                history: Some(store),
                end: None,
            }),
            finish,
            drain,
            ended: AtomicBool::new(false),
            waiting: AtomicUsize::new(0),
            delivered: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            unkept: AtomicU64::new(0),
        });
        let (jobs, received) = mpsc::sync_channel(QUEUE);
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name(format!("pcbridge-recorder-{}", std::process::id()))
            .spawn(move || work(&worker, encoder, &received, tracks))
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let sink = Sink {
            shared: Arc::clone(&shared),
            jobs,
            streams: shapes
                .iter()
                .map(|shape| Stream {
                    shape: *shape,
                    ..Stream::default()
                })
                .collect(),
        };
        Ok((Self { shared }, Box::new(sink)))
    }

    /// End the recording and free everything it kept. Idempotent; returns at
    /// once.
    pub fn end(&self, reason: EndReason) {
        self.shared.end(reason);
    }

    /// Why it is over, or `None` while it runs.
    #[must_use]
    pub fn end_reason(&self) -> Option<EndReason> {
        self.shared.state().end.clone()
    }

    #[must_use]
    pub fn counts(&self) -> RecorderCounts {
        RecorderCounts {
            bytes: self
                .shared
                .state()
                .history
                .as_ref()
                .map_or(0, FrameStore::bytes),
            delivered: self.shared.delivered.load(Ordering::Relaxed),
            lost: self.shared.lost.load(Ordering::Relaxed),
            unkept: self.shared.unkept.load(Ordering::Relaxed),
        }
    }

    /// Run `read` on the store while the recording runs.
    pub fn with_store<T>(&self, read: impl FnOnce(&S) -> T) -> Option<T> {
        self.shared.state().history.as_ref().map(read)
    }

    /// Run `change` on the store while the recording runs.
    pub fn with_store_mut<T>(&self, change: impl FnOnce(&mut S) -> T) -> Option<T> {
        self.shared.state().history.as_mut().map(change)
    }
}

#[derive(Default)]
struct Stream {
    comparer: FrameComparer,
    last_ns: i64,
    lost: u32,
    shape: StreamShape,
    /// The first frame's size, for `StreamShape::fixed_size`.
    size: Option<(u32, u32)>,
}

/// The transport's end of a recording.
struct Sink<S: FrameStore> {
    shared: Arc<Shared<S>>,
    jobs: SyncSender<Job>,
    streams: Vec<Stream>,
}

impl<S: FrameStore> FrameSink for Sink<S> {
    fn frame(&mut self, stream: usize, view: &FrameView<'_>) {
        if self.shared.ended.load(Ordering::Acquire) {
            return;
        }
        let Some(state) = self.streams.get_mut(stream) else {
            return;
        };
        self.shared.delivered.fetch_add(1, Ordering::Relaxed);
        if state.shape.fixed_size {
            let size = (view.spec.width, view.spec.height);
            if *state.size.get_or_insert(size) != size {
                self.shared.end(EndReason::Layout);
                return;
            }
        }
        let cropped;
        let view = match state.shape.crop {
            None => view,
            Some(crop) => {
                let Some(spec) = crop.apply(&view.spec) else {
                    state.lost += 1;
                    self.shared.lost.fetch_add(1, Ordering::Relaxed);
                    return;
                };
                cropped = FrameView {
                    spec,
                    data: view.data,
                    at: view.at,
                };
                &cropped
            }
        };
        // Before the comparison: a comparison whose update goes nowhere would
        // lose the change for good.
        let behind = self.shared.waiting.load(Ordering::Acquire) >= QUEUE;
        let update = if behind {
            None
        } else {
            // A buffer the checks refuse leaves the comparer as it was.
            state.comparer.compare(&view.spec, view.data).ok()
        };
        let Some(update) = update else {
            state.lost += 1;
            self.shared.lost.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let Some(update) = update else {
            return;
        };
        // Time never stands still or runs back within a stream: the index is
        // ordered by it.
        let mut at = view.at;
        at.monotonic_ns = at.monotonic_ns.max(state.last_ns + 1);
        state.last_ns = at.monotonic_ns;
        let job = Job {
            track: stream,
            update,
            at,
            lost: std::mem::take(&mut state.lost),
        };
        self.shared.waiting.fetch_add(1, Ordering::AcqRel);
        // Never full: this is the only sender and it counted the free places.
        if self.jobs.try_send(job).is_err() {
            self.shared
                .end(EndReason::Stream("the recorder stopped".to_owned()));
        }
    }

    fn failed(&mut self, reason: &str) {
        self.shared.end(EndReason::Stream(reason.to_owned()));
    }
}

fn work<S: FrameStore>(
    shared: &Shared<S>,
    mut encoder: Encoder,
    jobs: &Receiver<Job>,
    tracks: usize,
) {
    // Frames lost before an update that turned out to change nothing on the
    // screen (only the padding byte moved) belong to the next frame kept.
    let mut carried = vec![0_u32; tracks];
    let Some(interval) = shared
        .state()
        .history
        .as_ref()
        .map(FrameStore::tick_interval)
    else {
        return;
    };
    loop {
        let job = match jobs.recv_timeout(interval) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => {
                // Ended from outside, and nothing is queued: let go.
                if shared.is_over() {
                    shared.release();
                    return;
                }
                let ended = match shared.state().history.as_mut() {
                    Some(store) => store.tick(monotonic_ns()),
                    None => return,
                };
                if let Some(reason) = ended {
                    shared.end_now(reason);
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                // The transport let go of its end without saying why.
                shared.end_now(EndReason::Stream("the stream stopped".to_owned()));
                return;
            }
        };
        let kept = keep(shared, &mut encoder, job, &mut carried);
        let waiting = shared.waiting.fetch_sub(1, Ordering::AcqRel) - 1;
        match kept {
            Ok(true) if waiting == 0 && shared.is_over() => {
                shared.release();
                return;
            }
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                shared.end_now(EndReason::Stream(error.to_string()));
                return;
            }
        }
    }
}

/// Encode one update and put it into the history. False once the recording
/// is over.
fn keep<S: FrameStore>(
    shared: &Shared<S>,
    encoder: &mut Encoder,
    job: Job,
    carried: &mut [u32],
) -> Result<bool, RecordingError> {
    let key = match shared.state().history.as_ref() {
        Some(history) => history.wants_key(job.track, job.at.monotonic_ns),
        None => return Ok(false),
    };
    let encoded = encoder.encode(job.track, &job.update, key)?;
    drop(job.update);
    let lost = job.lost.saturating_add(carried[job.track]);
    let Some(encoded) = encoded else {
        carried[job.track] = lost;
        return Ok(true);
    };
    let kept = match shared.state().history.as_mut() {
        Some(store) => store.push(job.track, encoded, job.at, lost),
        None => return Ok(false),
    };
    match kept {
        // Only a frame the index shows can carry the count.
        Kept::Number(_) => carried[job.track] = 0,
        Kept::Unkept => {
            carried[job.track] = lost;
            shared.unkept.fetch_add(1, Ordering::Relaxed);
        }
        Kept::End(reason) => {
            shared.end_now(reason);
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_presentation_time_is_used_and_moves_the_wall_clock_with_it() {
        let at = frame_time(Some(5_000_000_000), 5_004_000_000, 1_700_000_000_100);
        assert_eq!(at.monotonic_ns, 5_000_000_000);
        assert_eq!(at.wall_ms, 1_700_000_000_096);
    }

    #[test]
    fn a_missing_or_foreign_presentation_time_falls_back_to_the_arrival() {
        for pts in [None, Some(0), Some(-1), Some(1), Some(9_000_000_000)] {
            let at = frame_time(pts, 5_004_000_000, 1_700_000_000_100);
            assert_eq!(at.monotonic_ns, 5_004_000_000, "{pts:?}");
            assert_eq!(at.wall_ms, 1_700_000_000_100);
        }
    }

    /// 640x64 BGRx: ten 64x64 tiles side by side.
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 64;

    fn blank() -> Vec<u8> {
        vec![0; (WIDTH * HEIGHT * 4) as usize]
    }

    /// Every pixel of tile `tile` gets `value` in its three color bytes.
    fn paint(data: &mut [u8], tile: u32, value: u8) {
        for y in 0..HEIGHT {
            for x in tile * 64..(tile + 1) * 64 {
                let at = ((y * WIDTH + x) * 4) as usize;
                data[at..at + 3].fill(value);
            }
        }
    }

    fn deliver(sink: &mut Box<dyn FrameSink>, data: &[u8]) {
        let spec = FrameSpec {
            format: pcbridge_core::frame::PixelFormat::Bgrx,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            offset: 0,
            size: WIDTH * HEIGHT * 4,
        };
        sink.frame(
            0,
            &FrameView {
                spec,
                data,
                at: FrameTime {
                    monotonic_ns: monotonic_ns(),
                    wall_ms: wall_ms(),
                },
            },
        );
    }

    fn settle(recorder: &Recorder, entries: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while recorder.shared.waiting.load(Ordering::Acquire) > 0
            || recorder.entries().len() < entries
        {
            assert!(std::time::Instant::now() < deadline, "the worker stalled");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn limits() -> HistoryLimits {
        HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        }
    }

    /// Frame 1, then, with the worker stalled, frames 2-9 (accepted, each
    /// painting one more tile) and 12 more that are skipped. Returns the
    /// picture of frame 9.
    fn stall_and_skip(
        recorder: &Recorder,
        sink: &mut Box<dyn FrameSink>,
        skipped: &[u8],
    ) -> Vec<u8> {
        let mut screen = blank();
        deliver(sink, &screen);
        settle(recorder, 1);
        // Holding the history stalls the worker at its next frame.
        let held = recorder.shared.state();
        for value in 2..=9_u8 {
            paint(&mut screen, u32::from(value) - 1, value);
            deliver(sink, &screen);
        }
        let accepted = screen.clone();
        for _ in 10..=21 {
            deliver(sink, skipped);
        }
        drop(held);
        settle(recorder, 1 + QUEUE);
        assert_eq!(recorder.counts().lost, 12);
        assert_eq!(recorder.counts().delivered, 21);
        accepted
    }

    #[test]
    fn a_worker_that_falls_behind_loses_frames_but_not_their_change() {
        let (recorder, mut sink) = Recorder::start(limits(), &[0]).expect("start");
        // Only the skipped frames bring tile 0's change, and the next frame
        // delivered is identical to them: if a skipped frame had been
        // compared, that change would be lost for good.
        let mut skipped = blank();
        for value in 2..=9_u8 {
            paint(&mut skipped, u32::from(value) - 1, value);
        }
        paint(&mut skipped, 0, 200);
        let _ = stall_and_skip(&recorder, &mut sink, &skipped);

        deliver(&mut sink, &skipped);
        settle(&recorder, 2 + QUEUE);
        let entries = recorder.entries();
        let last = entries.last().expect("the last frame");
        assert_eq!(last.lost, 12);
        assert_eq!(last.change.pixels, 64 * 64, "tile 0 alone changed");
        let picture = recorder
            .picture(last.number)
            .expect("kept")
            .decode()
            .expect("decodes");
        assert_eq!(&picture.pixels[..4], &[200, 200, 200, 0xFF]);
    }

    #[test]
    fn frames_lost_before_an_update_of_nothing_are_counted_on_the_next_frame() {
        let (recorder, mut sink) = Recorder::start(limits(), &[0]).expect("start");
        let mut screen = stall_and_skip(&recorder, &mut sink, &blank());
        // Only the fourth byte moves: compared and sent, but nothing on the
        // screen changed, so nothing is kept.
        for pixel in screen.chunks_exact_mut(4) {
            pixel[3] = 0x55;
        }
        deliver(&mut sink, &screen);
        settle(&recorder, 1 + QUEUE);
        assert_eq!(recorder.entries().len(), 1 + QUEUE);

        paint(&mut screen, 9, 77);
        deliver(&mut sink, &screen);
        settle(&recorder, 2 + QUEUE);
        assert_eq!(recorder.entries().last().expect("kept").lost, 12);
    }

    #[test]
    fn frames_lost_before_a_picture_too_large_to_keep_count_on_the_next_one() {
        let small = HistoryLimits {
            seconds: 60,
            bytes: 16 * 1024,
        };
        // `keep` straight, with the recorder's history and an idle worker.
        let (recorder, _sink) = Recorder::start(small, &[0]).expect("start");
        let mut comparer = pcbridge_core::recording::FrameComparer::new();
        let mut encoder = Encoder::new(&[0]).expect("zstd");
        let mut carried = vec![0_u32];
        let spec = FrameSpec {
            format: pcbridge_core::frame::PixelFormat::Bgrx,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            offset: 0,
            size: WIDTH * HEIGHT * 4,
        };
        let mut job = |data: &[u8], lost: u32| Job {
            track: 0,
            update: comparer
                .compare(&spec, data)
                .expect("valid")
                .expect("a change"),
            at: FrameTime {
                monotonic_ns: monotonic_ns(),
                wall_ms: wall_ms(),
            },
            lost,
        };
        // Noise does not compress: 160 KB, ten times the limit.
        let mut seed = 0x2545_f491_u32;
        let noise: Vec<u8> = (0..WIDTH * HEIGHT * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed.to_le_bytes()[0]
            })
            .collect();
        assert!(keep(&recorder.shared, &mut encoder, job(&noise, 5), &mut carried).expect("kept"));
        assert_eq!(recorder.counts().unkept, 1);
        assert!(recorder.entries().is_empty());

        // A plain picture fits, and it carries the 5 frames lost before.
        let mut screen = blank();
        paint(&mut screen, 2, 9);
        assert!(
            keep(
                &recorder.shared,
                &mut encoder,
                job(&screen, 0),
                &mut carried
            )
            .expect("kept")
        );
        let entries = recorder.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].lost, 5);
        assert_eq!(carried[0], 0);
    }

    #[test]
    fn a_picture_larger_than_the_byte_limit_is_counted() {
        let tiny = HistoryLimits {
            seconds: 60,
            bytes: 64,
        };
        let (recorder, mut sink) = Recorder::start(tiny, &[0]).expect("start");
        let mut screen = blank();
        paint(&mut screen, 3, 9);
        deliver(&mut sink, &screen);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while recorder.counts().unkept == 0 {
            assert!(std::time::Instant::now() < deadline, "nothing counted");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(recorder.entries().is_empty());
        assert!(recorder.end_reason().is_none());
    }

    #[test]
    fn ending_frees_the_history_and_ignores_later_frames() {
        let limits = HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        };
        let (recorder, mut sink) = Recorder::start(limits, &[0]).expect("start");
        deliver(&mut sink, &blank());
        settle(&recorder, 1);
        assert!(recorder.counts().bytes > 0);

        recorder.end(EndReason::Grant(LifecycleFailure::Revoked));
        recorder.end(EndReason::Requested);
        let mut screen = blank();
        paint(&mut screen, 1, 2);
        deliver(&mut sink, &screen);
        assert_eq!(
            recorder.end_reason(),
            Some(EndReason::Grant(LifecycleFailure::Revoked))
        );
        assert_eq!(recorder.counts().bytes, 0);
        assert_eq!(recorder.counts().delivered, 1);
        assert!(recorder.entries().is_empty());
        assert!(recorder.picture(1).is_none());
    }

    #[test]
    fn the_monotonic_clock_is_the_one_instant_uses() {
        let (a, before) = (monotonic_ns(), std::time::Instant::now());
        thread::sleep(Duration::from_millis(20));
        let (b, passed) = (monotonic_ns(), before.elapsed());
        let difference = (b - a) - i64::try_from(passed.as_nanos()).expect("short");
        assert!(difference.abs() < 5_000_000, "{difference} ns apart");
    }
}
