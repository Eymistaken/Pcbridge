//! The screen history of `--test-mode`: a compositor and a stream that exist
//! only in this process, so the `capture.buffer_*` contract can be tested
//! byte for byte without sharing a screen.
//!
//! Every start delivers [`FRAMES`] made-up frames of one [`WIDTH`] x
//! [`HEIGHT`] monitor at once, each one different from the last.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use pcbridge_core::frame::{FrameSpec, PixelFormat};
use pcbridge_core::recording::FrameTime;

use super::{ContinuousSource, FrameSink, FrameView, monotonic_ns, wall_ms};
use crate::platform::linux::capture::CaptureError;
use crate::platform::linux::session::{BusError, CursorMode, ScreenCastBus, StreamAdded};

pub const WIDTH: u32 = 128;
pub const HEIGHT: u32 = 64;
pub const CONNECTOR: &str = "TEST-1";
pub const FRAMES: u8 = 3;
/// The layout test mode reports until `test.buffer_layout` changes it.
pub const TOPOLOGY: &str = "v1|test";

/// Announces one node per recorded monitor, right away.
#[derive(Debug, Default)]
pub struct FixtureBus {
    next: AtomicU32,
    queued: Mutex<Vec<StreamAdded>>,
}

impl ScreenCastBus for FixtureBus {
    fn create_session(&self) -> Result<String, BusError> {
        Ok(format!(
            "/test/session/{}",
            self.next.fetch_add(1, Ordering::AcqRel)
        ))
    }

    fn record_monitor(
        &self,
        _session: &str,
        _connector: &str,
        _cursor: CursorMode,
    ) -> Result<String, BusError> {
        let number = self.next.fetch_add(1, Ordering::AcqRel);
        let stream = format!("/test/stream/{number}");
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(StreamAdded {
                stream: stream.clone(),
                node: 1000 + number,
            });
        Ok(stream)
    }

    fn start(&self, _session: &str) -> Result<(), BusError> {
        Ok(())
    }

    fn stop(&self, _session: &str) -> Result<(), BusError> {
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }

    fn next_stream(&self, _deadline: Instant) -> Result<Option<StreamAdded>, BusError> {
        let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
        Ok((!queued.is_empty()).then(|| queued.remove(0)))
    }
}

/// The generation of the last start and its sink, while it runs.
#[derive(Default)]
struct Started {
    generation: u64,
    sink: Option<Box<dyn FrameSink>>,
}

/// Delivers [`FRAMES`] frames when it starts, then holds the sink until it
/// is stopped.
#[derive(Default)]
pub struct FixtureSource {
    sink: Arc<Mutex<Started>>,
}

impl std::fmt::Debug for FixtureSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FixtureSource")
            .finish_non_exhaustive()
    }
}

/// The picture of frame `value`: BGRx, every pixel the same.
#[must_use]
pub fn pixels(value: u8) -> Vec<u8> {
    [value, value, value, 0].repeat((WIDTH * HEIGHT) as usize)
}

impl ContinuousSource for FixtureSource {
    fn start(
        &self,
        _nodes: &[u32],
        _max_fps: u32,
        mut sink: Box<dyn FrameSink>,
    ) -> Result<u64, CaptureError> {
        let spec = FrameSpec {
            format: PixelFormat::Bgrx,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            offset: 0,
            size: WIDTH * HEIGHT * 4,
        };
        for value in 1..=FRAMES {
            let data = pixels(value * 40);
            sink.frame(
                0,
                &FrameView {
                    spec,
                    data: &data,
                    at: FrameTime {
                        monotonic_ns: monotonic_ns(),
                        wall_ms: wall_ms(),
                    },
                },
            );
        }
        let mut started = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        started.generation += 1;
        started.sink = Some(sink);
        Ok(started.generation)
    }

    fn stop(&self, generation: u64) {
        let mut started = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        if started.generation == generation {
            started.sink = None;
        }
    }
}
