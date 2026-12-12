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
#[cfg(feature = "test-harness")]
pub mod fixture;
pub mod requests;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pcbridge_core::frame::FrameSpec;
use pcbridge_core::recording::{
    Encoder, FrameComparer, FrameEntry, FrameTime, History, HistoryLimits, RecordingError,
    StoredPicture, TileUpdate,
};

pub use buffer::{
    BufferError, BufferMonitor, BufferRequest, BufferService, BufferStatus, ScreenBuffer, ask_for,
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
    /// are the positions in `nodes`.
    fn start(
        &self,
        nodes: &[u32],
        max_fps: u32,
        sink: Box<dyn FrameSink>,
    ) -> Result<(), CaptureError>;

    /// Stop delivering. Returns without waiting: a fail-closed path calls it.
    fn stop(&self);
}

/// Why a recording is over.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndReason {
    /// The grant closed, the screen locked, or one of them is unknown.
    Grant(LifecycleFailure),
    /// The capture broke: the share was stopped from outside, the compositor
    /// left, or a frame could not be stored.
    Stream(String),
    Requested,
}

impl EndReason {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Grant(failure) => failure.code(),
            Self::Stream(_) => "STREAM_ENDED",
            Self::Requested => "REQUESTED",
        }
    }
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

struct Shared {
    state: Mutex<State>,
    /// Read by the transport and the worker on every frame, so that neither
    /// does work for a recording that is over.
    ended: AtomicBool,
    waiting: AtomicUsize,
    delivered: AtomicU64,
    lost: AtomicU64,
}

/// `history` is `None` exactly when `end` is set.
struct State {
    history: Option<History>,
    end: Option<EndReason>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first reason stays.
    fn end(&self, reason: EndReason) {
        self.ended.store(true, Ordering::Release);
        let dropped = {
            let mut state = self.state();
            if state.end.is_none() {
                state.end = Some(reason);
            }
            state.history.take()
        };
        // Freeing up to the byte limit happens outside the lock.
        drop(dropped);
    }
}

/// One recording in memory: the worker thread and the history it fills.
pub struct Recorder {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Recorder {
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
}

impl Recorder {
    /// Start the worker. One stream per entry of `glow_depths` (how far the
    /// grant's glow reaches into that picture, in its pixels).
    ///
    /// The worker ends when the recording does or when the sink is dropped.
    pub fn start(
        limits: HistoryLimits,
        glow_depths: &[u32],
    ) -> Result<(Self, Box<dyn FrameSink>), CaptureError> {
        let encoder = Encoder::new(glow_depths)
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                history: Some(History::new(limits, glow_depths.len())),
                end: None,
            }),
            ended: AtomicBool::new(false),
            waiting: AtomicUsize::new(0),
            delivered: AtomicU64::new(0),
            lost: AtomicU64::new(0),
        });
        let (jobs, received) = mpsc::sync_channel(QUEUE);
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name(format!("pcbridge-recorder-{}", std::process::id()))
            .spawn(move || work(&worker, encoder, &received))
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let sink = Sink {
            shared: Arc::clone(&shared),
            jobs,
            streams: glow_depths.iter().map(|_| Stream::default()).collect(),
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
                .map_or(0, History::bytes),
            delivered: self.shared.delivered.load(Ordering::Relaxed),
            lost: self.shared.lost.load(Ordering::Relaxed),
        }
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
        self.shared.state().history.as_ref()?.picture(number)
    }
}

#[derive(Default)]
struct Stream {
    comparer: FrameComparer,
    last_ns: i64,
    lost: u32,
}

/// The transport's end of a recording.
struct Sink {
    shared: Arc<Shared>,
    jobs: SyncSender<Job>,
    streams: Vec<Stream>,
}

impl FrameSink for Sink {
    fn frame(&mut self, stream: usize, view: &FrameView<'_>) {
        if self.shared.ended.load(Ordering::Acquire) {
            return;
        }
        let Some(state) = self.streams.get_mut(stream) else {
            return;
        };
        self.shared.delivered.fetch_add(1, Ordering::Relaxed);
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

fn work(shared: &Shared, mut encoder: Encoder, jobs: &Receiver<Job>) {
    loop {
        let job = match jobs.recv_timeout(TRIM_INTERVAL) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => {
                match shared.state().history.as_mut() {
                    Some(history) => history.trim(monotonic_ns()),
                    None => return,
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let kept = keep(shared, &mut encoder, job);
        shared.waiting.fetch_sub(1, Ordering::AcqRel);
        match kept {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                shared.end(EndReason::Stream(error.to_string()));
                return;
            }
        }
    }
}

/// Encode one update and put it into the history. False once the recording
/// is over.
fn keep(shared: &Shared, encoder: &mut Encoder, job: Job) -> Result<bool, RecordingError> {
    let key = match shared.state().history.as_ref() {
        Some(history) => history.wants_key(job.track, job.at.monotonic_ns),
        None => return Ok(false),
    };
    let encoded = encoder.encode(job.track, &job.update, key)?;
    drop(job.update);
    let Some(encoded) = encoded else {
        return Ok(true);
    };
    match shared.state().history.as_mut() {
        Some(history) => {
            history.push(job.track, encoded, job.at, job.lost);
            Ok(true)
        }
        None => Ok(false),
    }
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

    fn deliver(sink: &mut Box<dyn FrameSink>, value: u8) {
        let (width, height) = (128_u32, 64_u32);
        let data = vec![value; (width * height * 4) as usize];
        let spec = FrameSpec {
            format: pcbridge_core::frame::PixelFormat::Bgrx,
            width,
            height,
            stride: width * 4,
            offset: 0,
            size: width * height * 4,
        };
        let now = monotonic_ns();
        sink.frame(
            0,
            &FrameView {
                spec,
                data: &data,
                at: FrameTime {
                    monotonic_ns: now,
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

    #[test]
    fn a_worker_that_falls_behind_loses_frames_but_not_their_change() {
        let limits = HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        };
        let (recorder, mut sink) = Recorder::start(limits, &[0]).expect("start");
        deliver(&mut sink, 1);
        settle(&recorder, 1);

        // Holding the history stalls the worker at its next frame.
        let held = recorder.shared.state();
        for value in 2..=21 {
            deliver(&mut sink, value);
        }
        drop(held);
        settle(&recorder, 1 + QUEUE);
        assert_eq!(recorder.counts().lost, 20 - QUEUE as u64);
        assert_eq!(recorder.counts().delivered, 21);

        deliver(&mut sink, 22);
        settle(&recorder, 2 + QUEUE);
        let entries = recorder.entries();
        let last = entries.last().expect("the last frame");
        assert_eq!(last.lost, 20 - QUEUE as u32);
        let picture = recorder
            .picture(last.number)
            .expect("kept")
            .decode()
            .expect("decodes");
        assert!(
            picture
                .pixels
                .chunks_exact(4)
                .all(|pixel| pixel == [22, 22, 22, 0xFF])
        );
    }

    #[test]
    fn ending_frees_the_history_and_ignores_later_frames() {
        let limits = HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        };
        let (recorder, mut sink) = Recorder::start(limits, &[0]).expect("start");
        deliver(&mut sink, 1);
        settle(&recorder, 1);
        assert!(recorder.counts().bytes > 0);

        recorder.end(EndReason::Grant(LifecycleFailure::Revoked));
        recorder.end(EndReason::Requested);
        deliver(&mut sink, 2);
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
