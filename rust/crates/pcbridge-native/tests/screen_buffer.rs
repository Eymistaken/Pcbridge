//! The screen history against a fake compositor and a fake stream.
//!
//! Nothing here talks to D-Bus or PipeWire, shares a screen or needs a
//! display. The bus and the source are traits so that the ways a history has
//! to end -- a revoke, a screen lock, an expiry, a revoke that lands while it
//! starts, a stream that breaks -- are ordinary test cases.
//!
//! The worker falling behind is tested next to the recorder
//! (`recorder::tests`), where the test can hold the history and stall it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pcbridge_core::frame::{FrameSpec, PixelFormat};
use pcbridge_core::recording::{FrameTime, HistoryLimits};
use pcbridge_native::lifecycle::{FailClosed, Lifecycle, LifecycleFailure};
use pcbridge_native::platform::linux::capture::CaptureError;
use pcbridge_native::platform::linux::desktop_state::{
    ActivityObservation, DesktopStateProvider, ScreenLockObservation, ScreenLockState,
};
use pcbridge_native::platform::linux::session::{
    BusError, CaptureSession, CursorMode, OpenOutcome, ScreenCastBus, SessionFailure, SessionGuard,
    SessionHandle, StreamAdded,
};
use pcbridge_native::recorder::{
    BufferError, BufferMonitor, BufferRequest, BufferService, ContinuousSource, EndReason,
    FrameSink, FrameView, ScreenBuffer, ask_for, monotonic_ns, wall_ms,
};

// ----------------------------------------------------------------- fake bus

#[derive(Clone, Default)]
struct FakeBus {
    ops: Arc<Mutex<Vec<String>>>,
    queued: Arc<Mutex<Vec<StreamAdded>>>,
    counter: Arc<AtomicUsize>,
}

impl FakeBus {
    fn ops(&self) -> Vec<String> {
        self.ops.lock().expect("ops").clone()
    }

    fn op(&self, op: impl Into<String>) {
        self.ops.lock().expect("ops").push(op.into());
    }
}

impl ScreenCastBus for FakeBus {
    fn create_session(&self) -> Result<String, BusError> {
        self.op("create");
        Ok(format!(
            "/session/{}",
            self.counter.fetch_add(1, Ordering::AcqRel)
        ))
    }

    fn record_monitor(
        &self,
        _session: &str,
        connector: &str,
        _cursor: CursorMode,
    ) -> Result<String, BusError> {
        self.op(format!("record:{connector}"));
        let number = self.counter.fetch_add(1, Ordering::AcqRel);
        let stream = format!("/stream/{number}");
        let node = match connector {
            "DP-3" => 101,
            "DP-4" => 102,
            _ => 199,
        };
        self.queued.lock().expect("queued").push(StreamAdded {
            stream: stream.clone(),
            node,
        });
        Ok(stream)
    }

    fn start(&self, _session: &str) -> Result<(), BusError> {
        self.op("start");
        Ok(())
    }

    fn stop(&self, _session: &str) -> Result<(), BusError> {
        self.op("stop");
        self.queued.lock().expect("queued").clear();
        Ok(())
    }

    fn next_stream(&self, _deadline: Instant) -> Result<Option<StreamAdded>, BusError> {
        let mut queued = self.queued.lock().expect("queued");
        Ok((!queued.is_empty()).then(|| queued.remove(0)))
    }
}

// -------------------------------------------------------------- fake source

type Hook = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct SourceState {
    sink: Option<Box<dyn FrameSink>>,
    /// The generation of the last start.
    generation: u64,
    starts: Vec<(Vec<u32>, u32)>,
    /// The generations asked to stop, in order.
    stops: Vec<u64>,
    refuse: bool,
}

/// Delivers what the test hands it, on the test's thread.
#[derive(Clone, Default)]
struct FakeSource {
    state: Arc<Mutex<SourceState>>,
    on_start: Arc<OnceLock<Hook>>,
}

impl FakeSource {
    fn starts(&self) -> Vec<(Vec<u32>, u32)> {
        self.state.lock().expect("source").starts.clone()
    }

    fn stops(&self) -> Vec<u64> {
        self.state.lock().expect("source").stops.clone()
    }

    fn delivering(&self) -> bool {
        self.state.lock().expect("source").sink.is_some()
    }

    fn deliver(&self, stream: usize, value: u8) {
        let (spec, data) = frame(value);
        if let Some(sink) = self.state.lock().expect("source").sink.as_mut() {
            sink.frame(
                stream,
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
    }

    fn break_stream(&self, reason: &str) {
        if let Some(sink) = self.state.lock().expect("source").sink.as_mut() {
            sink.failed(reason);
        }
    }
}

impl ContinuousSource for FakeSource {
    fn start(
        &self,
        nodes: &[u32],
        max_fps: u32,
        sink: Box<dyn FrameSink>,
    ) -> Result<u64, CaptureError> {
        let generation = {
            let mut state = self.state.lock().expect("source");
            state.starts.push((nodes.to_vec(), max_fps));
            if state.refuse {
                return Err(CaptureError::Stream("scripted refusal".to_owned()));
            }
            state.generation += 1;
            state.sink = Some(sink);
            state.generation
        };
        if let Some(hook) = self.on_start.get() {
            hook();
        }
        Ok(generation)
    }

    /// Like the PipeWire source: only the start named stops.
    fn stop(&self, generation: u64) {
        let mut state = self.state.lock().expect("source");
        state.stops.push(generation);
        if state.generation == generation {
            state.sink = None;
        }
    }
}

// -------------------------------------------------------------- fake guards

/// Says yes until the given call, then reports a failure.
struct StepGuard {
    calls: AtomicUsize,
    fail_at: usize,
}

impl StepGuard {
    fn open() -> Self {
        Self::failing_at(usize::MAX)
    }

    const fn failing_at(fail_at: usize) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail_at,
        }
    }
}

impl SessionGuard for StepGuard {
    fn check(&self) -> Result<(), LifecycleFailure> {
        if self.calls.fetch_add(1, Ordering::AcqRel) >= self.fail_at {
            Err(LifecycleFailure::Revoked)
        } else {
            Ok(())
        }
    }
}

// ------------------------------------------------------------------ helpers

type Buffer = ScreenBuffer<FakeBus, FakeSource>;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 64;

fn frame(value: u8) -> (FrameSpec, Vec<u8>) {
    (
        FrameSpec {
            format: PixelFormat::Bgrx,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            offset: 0,
            size: WIDTH * HEIGHT * 4,
        },
        (0..WIDTH * HEIGHT)
            .flat_map(|pixel| [value, value.wrapping_add(1), (pixel % 251) as u8, 0])
            .collect(),
    )
}

fn monitor(index: u32, connector: &str, x: i32) -> BufferMonitor {
    BufferMonitor {
        index,
        connector: connector.to_owned(),
        x,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
        glow_depth: 0,
    }
}

fn request(fps: u32) -> BufferRequest {
    BufferRequest {
        monitors: vec![monitor(1, "DP-3", 0), monitor(2, "DP-4", 128)],
        topology_id: "v1|test".to_owned(),
        cursor: CursorMode::Embedded,
        fps,
        limits: HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        },
    }
}

fn buffer() -> (Arc<Buffer>, FakeBus, FakeSource) {
    let bus = FakeBus::default();
    let source = FakeSource::default();
    let buffer = Arc::new(ScreenBuffer::new(
        SessionHandle::new(CaptureSession::new(bus.clone())),
        source.clone(),
    ));
    (buffer, bus, source)
}

fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    done()
}

fn entries(buffer: &Buffer) -> usize {
    buffer.status().map_or(0, |status| status.entries.len())
}

/// Ended, held nothing, and let go of the stream and the share.
fn assert_released(buffer: &Buffer, bus: &FakeBus, source: &FakeSource, reason: &EndReason) {
    let status = buffer.status().expect("it ran");
    assert_eq!(status.end.as_ref(), Some(reason));
    assert_eq!(status.counts.bytes, 0);
    assert!(status.entries.is_empty());
    assert!(buffer.picture(1).is_none());
    assert!(!source.delivering(), "the stream is still delivering");
    assert_eq!(bus.ops().last().map(String::as_str), Some("stop"));
}

// -------------------------------------------------------------------- tests

#[test]
fn asking_for_15_fps_asks_mutter_for_16() {
    assert_eq!(ask_for(15), 16);
    assert_eq!(ask_for(30), 34);
    assert_eq!(ask_for(1), 1);
}

#[test]
fn an_open_buffer_keeps_every_monitor_and_gives_the_pictures_back() {
    let (buffer, bus, source) = buffer();
    assert!(buffer.status().is_none());

    let outcome = buffer.open(&request(15), &StepGuard::open()).expect("open");

    assert_eq!(outcome, OpenOutcome::Opened);
    assert_eq!(
        bus.ops(),
        vec!["create", "record:DP-3", "record:DP-4", "start"]
    );
    assert_eq!(source.starts(), vec![(vec![101, 102], 16)]);

    source.deliver(0, 10);
    source.deliver(1, 20);
    source.deliver(0, 30);
    // The same picture again is no frame.
    source.deliver(0, 30);
    assert!(wait_for(|| entries(&buffer) == 3));

    let status = buffer.status().expect("status");
    assert!(status.end.is_none());
    assert_eq!(status.counts.delivered, 4);
    assert_eq!(status.counts.lost, 0);
    assert!(status.counts.bytes > 0);
    let tracks: Vec<usize> = status.entries.iter().map(|entry| entry.track).collect();
    assert_eq!(tracks, vec![0, 1, 0]);
    assert!(status.entries[0].first && status.entries[0].key);
    assert!(!status.entries[2].first);
    assert_eq!(status.entries[2].change.pixels, WIDTH * HEIGHT);

    let last = &status.entries[2];
    let picture = buffer
        .picture(last.number)
        .expect("kept")
        .decode()
        .expect("decodes");
    let (_, expected) = frame(30);
    let rgba: Vec<u8> = expected
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 0xFF])
        .collect();
    assert_eq!(picture.pixels, rgba);
}

#[test]
fn the_same_request_reuses_and_another_one_rebuilds() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));

    let operations = bus.ops().len();
    assert_eq!(
        buffer
            .open(&request(15), &StepGuard::open())
            .expect("again"),
        OpenOutcome::Reused
    );
    assert_eq!(bus.ops().len(), operations, "a reuse touched the bus");
    assert_eq!(source.starts().len(), 1);
    assert_eq!(entries(&buffer), 1);

    assert_eq!(
        buffer
            .open(&request(10), &StepGuard::open())
            .expect("another rate"),
        OpenOutcome::Recreated
    );
    assert_eq!(source.starts().len(), 2);
    assert_eq!(source.stops(), vec![1], "the first start, and only it");
    let ops = bus.ops();
    assert_eq!(&ops[operations..operations + 2], ["stop", "create"]);
    // The history starts over.
    assert_eq!(entries(&buffer), 0);
    source.deliver(1, 2);
    assert!(wait_for(|| entries(&buffer) == 1));
}

#[test]
fn a_late_stop_for_an_earlier_start_leaves_the_new_one_running() {
    // What a watchdog's stop for a history that has since been rebuilt
    // looks like to the source: it names the old start.
    let (buffer, _bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    buffer
        .open(&request(10), &StepGuard::open())
        .expect("rebuild");
    source.stop(1);
    assert!(source.delivering(), "the new streams were stopped");
    source.deliver(0, 7);
    assert!(wait_for(|| entries(&buffer) == 1));

    assert!(buffer.close());
    assert_eq!(source.stops(), vec![1, 1, 2]);
    assert!(!source.delivering());
}

#[test]
fn a_failed_rebuild_reports_why_it_failed() {
    let (buffer, _bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.state.lock().expect("source").refuse = true;
    assert!(buffer.open(&request(10), &StepGuard::open()).is_err());
    let status = buffer.status().expect("status");
    assert_eq!(
        status.end,
        Some(EndReason::Stream(
            "the stream failed: scripted refusal".to_owned()
        ))
    );
    assert_eq!(status.request.fps, 10, "the request that failed");

    source.state.lock().expect("source").refuse = false;
    buffer
        .open(&request(10), &StepGuard::open())
        .expect("again");
    assert!(buffer.status().expect("status").end.is_none());
}

#[test]
fn a_layout_change_closes_it_with_its_own_reason() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));

    assert!(buffer.close_because(EndReason::Layout));
    assert_released(&buffer, &bus, &source, &EndReason::Layout);
    assert_eq!(EndReason::Layout.code(), "DISPLAY_CHANGED");
}

#[test]
fn closing_frees_everything_and_is_idempotent() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));

    assert!(buffer.close());
    assert_released(&buffer, &bus, &source, &EndReason::Requested);
    assert!(!buffer.close());
}

#[test]
fn a_revoke_frees_the_history_before_anything_else() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));

    buffer.close_fail_closed(LifecycleFailure::Revoked);
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::Revoked),
    );

    // Frames still in flight go nowhere.
    source.deliver(0, 2);
    assert_eq!(entries(&buffer), 0);
}

#[test]
fn a_guard_that_fails_at_the_end_of_the_start_leaves_nothing_open() {
    // Checks: the open's own, five of the session's for two monitors, then
    // the one after the streams started.
    let (buffer, bus, source) = buffer();
    let error = buffer
        .open(&request(15), &StepGuard::failing_at(6))
        .expect_err("refused");
    assert!(matches!(
        error,
        BufferError::Session(SessionFailure::Guard(LifecycleFailure::Revoked))
    ));
    assert_eq!(source.starts().len(), 1);
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::Revoked),
    );
}

#[test]
fn a_guard_that_fails_before_anything_starts_never_touches_the_bus() {
    let (buffer, bus, source) = buffer();
    let error = buffer
        .open(&request(15), &StepGuard::failing_at(0))
        .expect_err("refused");
    assert!(matches!(
        error,
        BufferError::Session(SessionFailure::Guard(LifecycleFailure::Revoked))
    ));
    assert!(bus.ops().is_empty());
    assert!(source.starts().is_empty());
}

#[test]
fn a_revoke_that_lands_while_the_streams_start_is_not_missed() {
    // The watchdog closes registered resources from inside a start: the
    // guard that `Lifecycle` is calls them on the thread that holds the
    // session. Here the source does it as its streams start.
    let (buffer, bus, source) = buffer();
    let weak: Weak<Buffer> = Arc::downgrade(&buffer);
    let _ = source.on_start.set(Box::new(move || {
        if let Some(buffer) = weak.upgrade() {
            buffer.close_fail_closed(LifecycleFailure::ScreenLocked);
        }
    }));

    let error = buffer
        .open(&request(15), &StepGuard::open())
        .expect_err("refused");
    assert!(matches!(
        error,
        BufferError::Session(SessionFailure::Guard(LifecycleFailure::ScreenLocked))
    ));
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::ScreenLocked),
    );
}

#[test]
fn a_source_that_refuses_to_start_closes_the_share() {
    let (buffer, bus, source) = buffer();
    source.state.lock().expect("source").refuse = true;
    let error = buffer
        .open(&request(15), &StepGuard::open())
        .expect_err("refused");
    assert!(matches!(
        error,
        BufferError::Capture(CaptureError::Stream(_))
    ));
    let status = buffer.status().expect("it tried");
    assert!(matches!(status.end, Some(EndReason::Stream(_))));
    assert_eq!(bus.ops().last().map(String::as_str), Some("stop"));
}

#[test]
fn a_broken_stream_ends_the_history_and_the_next_open_starts_again() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));

    source.break_stream("the share was stopped");
    let status = buffer.status().expect("status");
    assert_eq!(
        status.end,
        Some(EndReason::Stream("the share was stopped".to_owned()))
    );
    assert_eq!(status.counts.bytes, 0);
    assert!(status.entries.is_empty());

    let creates = bus.ops().iter().filter(|op| *op == "create").count();
    assert_eq!(
        buffer
            .open(&request(15), &StepGuard::open())
            .expect("again"),
        OpenOutcome::Opened
    );
    assert_eq!(
        bus.ops().iter().filter(|op| *op == "create").count(),
        creates + 1
    );
    assert!(buffer.status().expect("status").end.is_none());
    source.deliver(0, 2);
    assert!(wait_for(|| entries(&buffer) == 1));
}

#[test]
fn dropping_the_buffer_stops_the_share() {
    let (buffer, bus, source) = buffer();
    buffer.open(&request(15), &StepGuard::open()).expect("open");
    drop(buffer);
    assert!(!source.delivering());
    assert_eq!(bus.ops().last().map(String::as_str), Some("stop"));
}

// ------------------------------------------- registered with `Lifecycle`

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should follow the Unix epoch")
        .as_secs_f64()
}

fn state_dir(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "pcbridge-screen-buffer-{name}-{}-{}",
        std::process::id(),
        now()
    ));
    fs::create_dir_all(&root).expect("state dir");
    root
}

fn write_grant(dir: &Path, seconds: f64) {
    let moment = now();
    let temporary = dir.join("desktop_unlock.json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "grant_id": "screen-buffer-test",
            "revoke_epoch": 1,
            "until": moment + seconds,
            "hard_until": moment + seconds,
            "reason": "screen buffer contract",
            "granted": moment,
            "granted_by": "desktop_unlock",
        }))
        .expect("grant json"),
    )
    .expect("write grant");
    fs::rename(temporary, dir.join("desktop_unlock.json")).expect("publish grant");
}

struct FakeScreen {
    locked: AtomicBool,
}

impl DesktopStateProvider for FakeScreen {
    fn screen_lock(&self) -> ScreenLockObservation {
        ScreenLockObservation::new(if self.locked.load(Ordering::Acquire) {
            ScreenLockState::KnownLocked
        } else {
            ScreenLockState::KnownUnlocked
        })
    }

    fn user_activity(&self) -> ActivityObservation {
        ActivityObservation::unknown()
    }
}

fn registered(name: &str, grant_seconds: f64) -> (Lifecycle, Arc<FakeScreen>, PathBuf) {
    let dir = state_dir(name);
    write_grant(&dir, grant_seconds);
    let screen = Arc::new(FakeScreen {
        locked: AtomicBool::new(false),
    });
    let lifecycle =
        Lifecycle::start_with_provider(&dir, Arc::clone(&screen) as Arc<dyn DesktopStateProvider>)
            .expect("lifecycle");
    (lifecycle, screen, dir)
}

fn open_registered(lifecycle: &Lifecycle) -> (Arc<Buffer>, FakeBus, FakeSource) {
    let (buffer, bus, source) = buffer();
    lifecycle.register_fail_closed(Arc::clone(&buffer) as Arc<dyn FailClosed>);
    buffer.open(&request(15), lifecycle).expect("open");
    source.deliver(0, 1);
    assert!(wait_for(|| entries(&buffer) == 1));
    (buffer, bus, source)
}

fn ended(buffer: &Buffer) -> Option<EndReason> {
    buffer.status().and_then(|status| status.end)
}

#[test]
fn revoking_the_grant_ends_the_buffer() {
    let (lifecycle, _screen, dir) = registered("revoke", 30.0);
    let (buffer, bus, source) = open_registered(&lifecycle);

    write_grant(&dir, -1.0);

    assert!(wait_for(|| ended(&buffer).is_some()));
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::Revoked),
    );
    // And it cannot be opened again under that grant.
    assert!(buffer.open(&request(15), &lifecycle).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_expiring_grant_ends_the_buffer() {
    let (lifecycle, _screen, dir) = registered("expiry", 0.6);
    let (buffer, bus, source) = open_registered(&lifecycle);

    assert!(wait_for(|| ended(&buffer).is_some()));
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::Revoked),
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn locking_the_screen_ends_the_buffer_and_unlocking_does_not_reopen_it() {
    let (lifecycle, screen, dir) = registered("lock", 30.0);
    let (buffer, bus, source) = open_registered(&lifecycle);

    screen.locked.store(true, Ordering::Release);
    assert!(wait_for(|| ended(&buffer).is_some()));
    assert_released(
        &buffer,
        &bus,
        &source,
        &EndReason::Grant(LifecycleFailure::ScreenLocked),
    );

    screen.locked.store(false, Ordering::Release);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        ended(&buffer),
        Some(EndReason::Grant(LifecycleFailure::ScreenLocked))
    );
    assert_eq!(source.starts().len(), 1);

    // The host asks again; the lock is over, so it opens.
    assert_eq!(
        buffer.open(&request(15), &lifecycle).expect("reopen"),
        OpenOutcome::Opened
    );
    let _ = fs::remove_dir_all(&dir);
}
