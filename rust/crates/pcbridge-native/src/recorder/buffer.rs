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

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pcbridge_core::display::Monitor;
use pcbridge_core::recording::{FrameEntry, FrameTime, HistoryLimits, StoredPicture};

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

    /// `None` before the first `open`.
    fn status(&self) -> Option<BufferStatus>;

    fn picture(&self, number: u64) -> Option<StoredPicture>;

    /// True when one was running.
    fn close(&self) -> bool;
}

struct Current {
    recorder: Recorder,
    request: BufferRequest,
    started: FrameTime,
}

pub struct ScreenBuffer<B: ScreenCastBus, S: ContinuousSource> {
    session: SessionHandle<B>,
    source: S,
    /// Held only to look or to swap, never across a bus call or the guard:
    /// the guard can close this very object from this very thread.
    current: Mutex<Option<Arc<Current>>>,
}

impl<B: ScreenCastBus, S: ContinuousSource> std::fmt::Debug for ScreenBuffer<B, S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScreenBuffer")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl<B: ScreenCastBus, S: ContinuousSource> ScreenBuffer<B, S> {
    #[must_use]
    pub fn new(session: SessionHandle<B>, source: S) -> Self {
        Self {
            session,
            source,
            current: Mutex::new(None),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<Current>>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self) -> Option<Arc<Current>> {
        self.slot().clone()
    }

    /// Free the history and stop delivering. True when it was running.
    fn end(&self, reason: EndReason) -> bool {
        let running = self.current().is_some_and(|current| {
            let running = current.recorder.end_reason().is_none();
            current.recorder.end(reason);
            running
        });
        self.source.stop();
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
        *self.slot() = Some(Arc::new(Current {
            recorder,
            request: request.clone(),
            started: FrameTime {
                monotonic_ns: monotonic_ns(),
                wall_ms: wall_ms(),
            },
        }));
        self.source.start(&nodes, ask_for(request.fps), sink)?;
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
        match self.start(request, guard) {
            Ok(()) => Ok(outcome),
            Err(error) => {
                self.end(match &error {
                    BufferError::Session(SessionFailure::Guard(failure)) => {
                        EndReason::Grant(*failure)
                    }
                    other => EndReason::Stream(other.to_string()),
                });
                let _ = self.session.stop();
                Err(error)
            }
        }
    }

    fn status(&self) -> Option<BufferStatus> {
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

    fn close(&self) -> bool {
        let running = self.end(EndReason::Requested);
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
