//! The rolling screen history that runs while the desktop grant is open.
//!
//! A capture of its own: its own Mutter session and its own streams. A second
//! consumer on a node that already streams gets no frame while the screen is
//! still (measured: 0 in 10 s), so sharing the session of `screen_capture`
//! would make screenshots time out.
//!
//! ## What ends it
//!
//! | Trigger | What happens |
//! |---|---|
//! | Revoke, expiry, screen lock, unknown lock state | [`FailClosed`]: the history is freed first, then the streams and the session go |
//! | The share stopped from outside, a broken stream | the source reports it, the history is freed |
//! | A new layout, pointer mode or setting | `open` rebuilds it; the history starts over |
//! | `close`, host EOF, process death | the same as `open`'s teardown, or `Drop` |
//!
//! It does not reopen by itself, like the session of `screen_capture`: a
//! screen lock ends when the user comes back, and the next `open` (the host
//! asks on the next admitted desktop call) starts a new one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pcbridge_core::display::Monitor;
use pcbridge_core::recording::{ClipFrame, FrameEntry, FrameTime, HistoryLimits, StoredPicture};

use super::{ContinuousSource, EndReason, Recorder, RecorderCounts, monotonic_ns, wall_ms};
use crate::glow::appearance;
use crate::lifecycle::{FailClosed, LifecycleFailure};
use crate::platform::linux::capture::CaptureError;
use crate::platform::linux::session::{
    CursorMode, OpenOutcome, ScreenCastBus, SessionFailure, SessionGuard, SessionHandle,
    StartRequest,
};

/// Mutter sends the next frame on the first refresh after the interval it was
/// asked for, so it delivers less than that: asked for 15 it gave 13.8, asked
/// for 16 exactly 15.0 (165 Hz).
const CAP_DELAY_MS: f64 = 4.2;

/// What to ask the compositor for to get about `fps` frames a second.
#[must_use]
pub fn ask_for(fps: u32) -> u32 {
    let interval = 1000.0 / f64::from(fps.max(1)) - CAP_DELAY_MS;
    (1000.0 / interval.max(1.0)).round() as u32
}

/// One monitor the history covers.
#[derive(Clone, Debug, PartialEq)]
pub struct BufferMonitor {
    /// The number `monitor=` uses, from 1.
    pub index: u32,
    pub connector: String,
    /// The monitor on the global canvas.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// How far the grant's glow reaches into the picture, in its pixels.
    pub glow_depth: u32,
}

impl BufferMonitor {
    #[must_use]
    pub fn new(monitor: &Monitor) -> Self {
        let depth = f64::from(appearance::depth(monitor.width, monitor.height));
        Self {
            index: monitor.index,
            connector: monitor.connector.clone(),
            x: monitor.x,
            y: monitor.y,
            width: monitor.width,
            height: monitor.height,
            glow_depth: (depth * monitor.pixel_ratio()).ceil() as u32,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BufferRequest {
    pub monitors: Vec<BufferMonitor>,
    pub topology_id: String,
    pub cursor: CursorMode,
    pub fps: u32,
    pub limits: HistoryLimits,
}

#[derive(Debug, thiserror::Error)]
pub enum BufferError {
    #[error(transparent)]
    Session(#[from] SessionFailure),
    #[error(transparent)]
    Capture(#[from] CaptureError),
}

#[derive(Clone, Debug)]
pub struct BufferStatus {
    pub request: BufferRequest,
    pub started: FrameTime,
    /// `None` while it runs.
    pub end: Option<EndReason>,
    pub counts: RecorderCounts,
    pub entries: Vec<FrameEntry>,
}

/// What the dispatcher needs of a history, whatever it captures with.
pub trait BufferService: Send + Sync + std::fmt::Debug {
    /// Start the history, keep the one that matches, or rebuild it.
    fn open(
        &self,
        request: &BufferRequest,
        guard: &dyn SessionGuard,
    ) -> Result<OpenOutcome, BufferError>;

    /// `None` before the first `open`. After an `open` that failed, the
    /// request it was given and why it failed.
    fn status(&self) -> Option<BufferStatus>;

    fn picture(&self, number: u64) -> Option<StoredPicture>;

    /// The last `seconds` of the running history, to be frozen into a
    /// recording; `None` when none runs.
    fn clip(&self, seconds: u32) -> Option<Vec<ClipFrame>>;

    /// End it for `reason`, free what it held and stop its share. True when
    /// one was running.
    fn close_because(&self, reason: EndReason) -> bool;

    /// True when one was running.
    fn close(&self) -> bool {
        self.close_because(EndReason::Requested)
    }
}

struct Current {
    recorder: Recorder,
    request: BufferRequest,
    started: FrameTime,
    /// The source's start this recorder is fed by; 0 until it is known.
    generation: AtomicU64,
}

pub struct ScreenBuffer<B: ScreenCastBus, S: ContinuousSource> {
    session: SessionHandle<B>,
    source: S,
    /// Held only to look or to swap, never across a bus call or the guard:
    /// the guard can close this very object from this very thread.
    current: Mutex<Option<Arc<Current>>>,
    /// The last `open` failed: what it was asked for and why. Newer than
    /// `current`, which every `open` ends first.
    failure: Mutex<Option<BufferStatus>>,
}

impl<B: ScreenCastBus, S: ContinuousSource> std::fmt::Debug for ScreenBuffer<B, S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScreenBuffer")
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

impl<B: ScreenCastBus, S: ContinuousSource> ScreenBuffer<B, S> {
    #[must_use]
    pub fn new(session: SessionHandle<B>, source: S) -> Self {
        Self {
            session,
            source,
            current: Mutex::new(None),
            failure: Mutex::new(None),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<Current>>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn failure(&self) -> MutexGuard<'_, Option<BufferStatus>> {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self) -> Option<Arc<Current>> {
        self.slot().clone()
    }

    /// Free the history and stop the streams that fed it, and only those: a
    /// stop that arrives late must not end a history opened since. True when
    /// it was running.
    fn end(&self, reason: EndReason) -> bool {
        let Some(current) = self.current() else {
            return false;
        };
        let running = current.recorder.end_reason().is_none();
        current.recorder.end(reason);
        let generation = current.generation.load(Ordering::SeqCst);
        if generation != 0 {
            self.source.stop(generation);
        }
        running
    }

    fn start(&self, request: &BufferRequest, guard: &dyn SessionGuard) -> Result<(), BufferError> {
        self.session.open(
            &StartRequest {
                monitors: request
                    .monitors
                    .iter()
                    .map(|monitor| monitor.connector.clone())
                    .collect(),
                cursor: request.cursor,
                topology_id: request.topology_id.clone(),
            },
            guard,
        )?;
        let nodes = request
            .monitors
            .iter()
            .map(|monitor| {
                self.session
                    .node_for(&monitor.connector)
                    .ok_or_else(|| SessionFailure::MissingStream(vec![monitor.connector.clone()]))
            })
            .collect::<Result<Vec<u32>, _>>()?;
        let depths: Vec<u32> = request
            .monitors
            .iter()
            .map(|monitor| monitor.glow_depth)
            .collect();
        let (recorder, sink) = Recorder::start(request.limits, &depths)?;
        let current = Arc::new(Current {
            recorder,
            request: request.clone(),
            started: now(),
            generation: AtomicU64::new(0),
        });
        *self.slot() = Some(Arc::clone(&current));
        let generation = self.source.start(&nodes, ask_for(request.fps), sink)?;
        // `end` sets the reason before it reads the generation; this stores
        // the generation before it reads the reason. Whichever runs second
        // sees the other, so an end during the start still stops these
        // streams.
        current.generation.store(generation, Ordering::SeqCst);
        if current.recorder.end_reason().is_some() {
            self.source.stop(generation);
        }
        // A revoke or a lock that came during the start closed what existed
        // then: the session, perhaps not the streams started after it. The
        // flag remembers it even if the screen is unlocked again by now.
        if let Some(reason) = self.session.fail_closed_reason() {
            return Err(SessionFailure::Guard(reason).into());
        }
        guard.check().map_err(SessionFailure::Guard)?;
        Ok(())
    }
}

impl<B: ScreenCastBus + Send, S: ContinuousSource> BufferService for ScreenBuffer<B, S> {
    fn open(
        &self,
        request: &BufferRequest,
        guard: &dyn SessionGuard,
    ) -> Result<OpenOutcome, BufferError> {
        guard.check().map_err(SessionFailure::Guard)?;
        let running = self
            .current()
            .filter(|current| current.recorder.end_reason().is_none());
        let outcome = match &running {
            Some(current) if current.request == *request => return Ok(OpenOutcome::Reused),
            Some(_) => OpenOutcome::Recreated,
            None => OpenOutcome::Opened,
        };
        drop(running);
        // Also after a failure: the streams are gone but the session a broken
        // stream came from may still be open.
        self.close();
        let started = now();
        match self.start(request, guard) {
            Ok(()) => {
                *self.failure() = None;
                Ok(outcome)
            }
            Err(error) => {
                let reason = match &error {
                    BufferError::Session(SessionFailure::Guard(failure)) => {
                        EndReason::Grant(*failure)
                    }
                    other => EndReason::Stream(other.to_string()),
                };
                self.end(reason.clone());
                let _ = self.session.stop();
                *self.failure() = Some(BufferStatus {
                    request: request.clone(),
                    started,
                    end: Some(reason),
                    counts: RecorderCounts::default(),
                    entries: Vec::new(),
                });
                Err(error)
            }
        }
    }

    fn status(&self) -> Option<BufferStatus> {
        if let Some(failure) = self.failure().clone() {
            return Some(failure);
        }
        let current = self.current()?;
        Some(BufferStatus {
            request: current.request.clone(),
            started: current.started,
            end: current.recorder.end_reason(),
            counts: current.recorder.counts(),
            entries: current.recorder.entries(),
        })
    }

    fn picture(&self, number: u64) -> Option<StoredPicture> {
        self.current()?.recorder.picture(number)
    }

    fn clip(&self, seconds: u32) -> Option<Vec<ClipFrame>> {
        self.current()?
            .recorder
            .with_history(|history| history.clip(seconds, monotonic_ns()))
    }

    fn close_because(&self, reason: EndReason) -> bool {
        let running = self.end(reason);
        let _ = self.session.stop();
        running
    }
}

impl<B: ScreenCastBus + Send, S: ContinuousSource> FailClosed for ScreenBuffer<B, S> {
    fn close_fail_closed(&self, reason: LifecycleFailure) {
        // The pictures first: freeing them waits for nobody.
        self.end(EndReason::Grant(reason));
        self.session.close_fail_closed(reason);
    }
}

impl<B: ScreenCastBus, S: ContinuousSource> Drop for ScreenBuffer<B, S> {
    /// The session stops itself when it is dropped.
    fn drop(&mut self) {
        self.end(EndReason::Requested);
    }
}
