//! Recordings on disk against a fake compositor and a fake stream.
//!
//! Nothing here talks to D-Bus or PipeWire, shares a screen or needs a
//! display. Every way a recording ends is an ordinary test case: its
//! duration, the ceiling, its byte limits, the disk's floor, a revoke, the
//! agent's stop, a broken stream, a new frame size and the helper stopping.
//! Each one leaves complete files whose frames come back byte for byte.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pcbridge_core::frame::{FrameSpec, PixelFormat};
use pcbridge_core::recording::{FrameTime, HistoryLimits};
use pcbridge_native::lifecycle::{FailClosed, LifecycleFailure};
use pcbridge_native::platform::linux::capture::CaptureError;
use pcbridge_native::platform::linux::session::{
    BusError, CaptureSession, CursorMode, ScreenCastBus, SessionGuard, SessionHandle, StreamAdded,
};
use pcbridge_native::recorder::{
    BufferMonitor, BufferRequest, BufferService, ContinuousSource, EndReason, FrameSink, FrameView,
    RecordingLimits, RecordingRequest, RecordingService, RecordingStartError, ScreenBuffer,
    ScreenRecorder, Track, clip_to_files, monotonic_ns, read_index, read_picture, wall_ms,
};
use serde_json::Value;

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
        self.deliver_sized(stream, value, WIDTH, HEIGHT);
    }

    fn deliver_sized(&self, stream: usize, value: u8, width: u32, height: u32) {
        let (spec, data) = sized_frame(value, width, height);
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

type Recorder = ScreenRecorder<FakeBus, FakeSource>;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 64;
const SECOND: u32 = 1;

fn sized_frame(value: u8, width: u32, height: u32) -> (FrameSpec, Vec<u8>) {
    (
        FrameSpec {
            format: PixelFormat::Bgrx,
            width,
            height,
            stride: width * 4,
            offset: 0,
            size: width * height * 4,
        },
        (0..width * height)
            .flat_map(|pixel| {
                [
                    value,
                    value.wrapping_add(1),
                    (pixel % 251) as u8 ^ (pixel / width) as u8,
                    0,
                ]
            })
            .collect(),
    )
}

/// What a decoded frame of `value` looks like: RGBA, in `area` of the frame.
fn rgba(value: u8, area: (u32, u32, u32, u32)) -> Vec<u8> {
    let (_, data) = sized_frame(value, WIDTH, HEIGHT);
    let (x0, y0, width, height) = area;
    let mut out = Vec::new();
    for y in y0..y0 + height {
        for x in x0..x0 + width {
            let at = ((y * WIDTH + x) * 4) as usize;
            out.extend_from_slice(&[data[at + 2], data[at + 1], data[at], 0xFF]);
        }
    }
    out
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

fn limits(max_seconds: u32) -> RecordingLimits {
    RecordingLimits {
        max_seconds,
        duration: true,
        max_bytes: 64 << 20,
        room_bytes: 128 << 20,
        min_free_bytes: 0,
    }
}

fn request(tracks: Vec<Track>, limits: RecordingLimits) -> RecordingRequest {
    RecordingRequest {
        tracks,
        topology_id: "v1|test".to_owned(),
        cursor: CursorMode::Embedded,
        fps: 0,
        limits,
    }
}

fn both() -> Vec<Track> {
    vec![
        Track::whole(&monitor(1, "DP-3", 0)),
        Track::whole(&monitor(2, "DP-4", 128)),
    ]
}

fn state_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!(
        "pcbridge-recording-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).expect("state dir");
    dir
}

fn recorder() -> (Arc<Recorder>, FakeBus, FakeSource) {
    let bus = FakeBus::default();
    let source = FakeSource::default();
    let recorder = Arc::new(ScreenRecorder::new(
        SessionHandle::new(CaptureSession::new(bus.clone())),
        source.clone(),
    ));
    (recorder, bus, source)
}

fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    done()
}

fn frames(recorder: &Recorder) -> u64 {
    recorder.status().map_or(0, |status| status.frames)
}

fn summary(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("recording.json")).expect("summary")).expect("json")
}

/// Ended for `code`, its files complete, and its stream and share let go.
fn assert_finished(recorder: &Recorder, bus: &FakeBus, source: &FakeSource, code: &str) -> PathBuf {
    assert!(
        wait_for(|| recorder.status().is_some_and(|status| status.finished)),
        "the files were never completed"
    );
    let status = recorder.status().expect("it ran");
    assert_eq!(status.end.as_ref().map(EndReason::code), Some(code));
    let summary = summary(&status.files.dir);
    assert_eq!(summary["state"], "finished");
    assert_eq!(summary["end"]["code"], code);
    assert_eq!(summary["frames"], status.frames);
    assert_eq!(summary["format"], 1);
    assert!(!source.delivering(), "the stream is still delivering");
    assert_eq!(bus.ops().last().map(String::as_str), Some("stop"));
    status.files.dir
}

// -------------------------------------------------------------------- tests

#[test]
fn a_recording_writes_every_frame_and_gives_each_one_back() {
    let (recorder, bus, source) = recorder();
    let state = state_dir();
    let files = recorder
        .start(&request(both(), limits(60)), &state, &StepGuard::open())
        .expect("start");
    assert!(files.dir.starts_with(state.join("recordings")));
    assert_eq!(source.starts(), vec![(vec![101, 102], 0)], "every frame");
    assert_eq!(summary(&files.dir)["state"], "recording");

    source.deliver(0, 10);
    source.deliver(1, 20);
    source.deliver(0, 30);
    source.deliver(0, 30);
    assert!(wait_for(|| frames(&recorder) == 3));
    assert!(recorder.stop_because(EndReason::Requested));
    let dir = assert_finished(&recorder, &bus, &source, "REQUESTED");

    let index = read_index(&dir).expect("index");
    assert_eq!(index.len(), 3);
    assert_eq!(
        index.iter().map(|line| line.monitor).collect::<Vec<_>>(),
        vec![1, 2, 1]
    );
    assert!(index[0].key && index[0].first);
    assert_eq!(index[2].pixels, WIDTH * HEIGHT);
    // Boxes on the global canvas: monitor 2 starts at x = 128.
    assert_eq!(
        index[1].boxes,
        Vec::<[i64; 4]>::new(),
        "a first frame has none"
    );
    assert_eq!(index[2].boxes, vec![[0, 0, 128, 64]]);
    for (line, value) in index.iter().zip([10, 20, 30]) {
        let (found, picture) = read_picture(&dir, line.n).expect("read").expect("shown");
        assert_eq!(found.n, line.n);
        let decoded = picture.decode().expect("decodes");
        assert_eq!(
            decoded.pixels,
            rgba(value, (0, 0, WIDTH, HEIGHT)),
            "frame {}",
            line.n
        );
    }
    assert!(read_picture(&dir, 99).expect("read").is_none());
    let summary = summary(&dir);
    assert_eq!(summary["delivered"], 4);
    assert_eq!(
        summary["tracks"][1]["desktop_rect"],
        serde_json::json!([128, 0, 128, 64])
    );
    // A second stop finds nothing running.
    assert!(!recorder.stop_because(EndReason::Requested));
    assert_eq!(source.stops(), vec![1], "its own start, once");
}

#[test]
fn a_stop_still_writes_the_frames_already_taken() {
    let (recorder, bus, source) = recorder();
    recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    // Taken and queued for the worker, then stopped at once.
    for value in 1..=6 {
        source.deliver(0, value);
    }
    recorder.stop_because(EndReason::Requested);
    let dir = assert_finished(&recorder, &bus, &source, "REQUESTED");
    assert_eq!(read_index(&dir).expect("index").len(), 6);
}

#[test]
fn the_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (recorder, _bus, source) = recorder();
    let state = state_dir();
    let files = recorder
        .start(&request(both(), limits(60)), &state, &StepGuard::open())
        .expect("start");
    source.deliver(0, 1);
    recorder.stop_because(EndReason::Requested);
    let mode = |path: &Path| fs::metadata(path).expect("exists").permissions().mode() & 0o777;
    assert_eq!(mode(&state.join("recordings")), 0o700);
    assert_eq!(mode(&files.dir), 0o700);
    for name in ["recording.json", "index.jsonl", "frames.bin"] {
        assert_eq!(mode(&files.dir.join(name)), 0o600, "{name}");
    }
}

#[test]
fn the_duration_ends_it_by_itself_even_on_a_still_screen() {
    let (recorder, bus, source) = recorder();
    let started = Instant::now();
    recorder
        .start(
            &request(both(), limits(SECOND)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    source.deliver(0, 1);
    assert!(wait_for(|| recorder
        .status()
        .is_some_and(|status| status.end.is_some())));
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(950), "{took:?}");
    assert!(took < Duration::from_millis(1800), "{took:?}");
    assert_finished(&recorder, &bus, &source, "DURATION");
    // Its length stays what it was once it is over.
    let ended = recorder.status().expect("status").ended_ns.expect("ended");
    thread::sleep(Duration::from_millis(50));
    assert_eq!(recorder.status().expect("status").ended_ns, Some(ended));
}

#[test]
fn without_a_duration_it_ends_at_the_ceiling() {
    let (recorder, bus, source) = recorder();
    let mut ceiling = limits(SECOND);
    ceiling.duration = false;
    recorder
        .start(&request(both(), ceiling), &state_dir(), &StepGuard::open())
        .expect("start");
    assert_finished(&recorder, &bus, &source, "CEILING");
}

#[test]
fn a_frame_that_would_cross_a_byte_limit_ends_it_and_is_not_written() {
    for (code, mut space) in [("SIZE_LIMIT", limits(60)), ("TOTAL_LIMIT", limits(60))] {
        let (recorder, bus, source) = recorder();
        let state = state_dir();
        recorder
            .start(&request(both(), space), &state, &StepGuard::open())
            .expect("start");
        source.deliver(0, 1);
        assert!(wait_for(|| frames(&recorder) == 1));
        let first = recorder.status().expect("status").bytes;
        recorder.stop_because(EndReason::Requested);

        // The same frame again, with room for it and no other.
        let (recorder, bus2, source2) = self::recorder();
        let room = first + 16;
        if code == "SIZE_LIMIT" {
            space.max_bytes = room;
        } else {
            space.room_bytes = room;
        }
        drop((bus, source));
        recorder
            .start(&request(both(), space), &state, &StepGuard::open())
            .expect("start");
        source2.deliver(0, 1);
        source2.deliver(0, 2);
        let dir = assert_finished(&recorder, &bus2, &source2, code);
        let status = recorder.status().expect("status");
        assert_eq!(status.frames, 1);
        assert!(status.bytes <= room);
        assert_eq!(read_index(&dir).expect("index").len(), 1);
    }
}

#[test]
fn the_free_space_floor_ends_it() {
    let (recorder, bus, source) = recorder();
    let mut floor = limits(60);
    floor.min_free_bytes = u64::MAX;
    recorder
        .start(&request(both(), floor), &state_dir(), &StepGuard::open())
        .expect("start");
    source.deliver(0, 1);
    assert_finished(&recorder, &bus, &source, "DISK_FLOOR");
}

#[test]
fn a_revoke_ends_it_without_waiting_and_keeps_what_it_recorded() {
    let (recorder, bus, source) = recorder();
    recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    source.deliver(0, 1);
    assert!(wait_for(|| frames(&recorder) == 1));
    let started = Instant::now();
    recorder.close_fail_closed(LifecycleFailure::Revoked);
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "the watchdog waited"
    );
    // A frame after the revoke goes nowhere.
    source.deliver(0, 2);
    let dir = assert_finished(&recorder, &bus, &source, "REVOKED");
    assert_eq!(read_index(&dir).expect("index").len(), 1);

    let (recorder, bus, source) = self::recorder();
    recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    recorder.close_fail_closed(LifecycleFailure::ScreenLocked);
    assert_finished(&recorder, &bus, &source, "SCREEN_LOCKED");
}

#[test]
fn one_recording_at_a_time_and_the_next_one_after_it_ends() {
    let (recorder, _bus, source) = recorder();
    let state = state_dir();
    let first = recorder
        .start(&request(both(), limits(60)), &state, &StepGuard::open())
        .expect("start");
    match recorder.start(&request(both(), limits(60)), &state, &StepGuard::open()) {
        Err(RecordingStartError::Running(id)) => assert_eq!(id, first.id),
        other => panic!("a second recording started: {other:?}"),
    }
    recorder.stop_because(EndReason::Requested);
    let second = recorder
        .start(&request(both(), limits(60)), &state, &StepGuard::open())
        .expect("again");
    assert_ne!(first.id, second.id);
    assert_eq!(source.starts().len(), 2);
    source.deliver(1, 9);
    assert!(wait_for(|| frames(&recorder) == 1));
}

#[test]
fn a_region_keeps_only_its_part_and_its_boxes_are_global() {
    let (recorder, bus, source) = recorder();
    // 32x16 at (16, 8) of the monitor at x = 128.
    let track = Track::region(&monitor(2, "DP-4", 128), [144, 8, 32, 16]).expect("inside");
    assert!(Track::region(&monitor(2, "DP-4", 128), [100, 8, 32, 16]).is_none());
    recorder
        .start(
            &request(vec![track], limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    assert_eq!(source.starts(), vec![(vec![102], 0)]);
    source.deliver(0, 1);
    source.deliver(0, 2);
    assert!(wait_for(|| frames(&recorder) == 2));
    recorder.stop_because(EndReason::Requested);
    let dir = assert_finished(&recorder, &bus, &source, "REQUESTED");
    let index = read_index(&dir).expect("index");
    assert_eq!((index[0].w, index[0].h), (32, 16));
    assert_eq!(index[1].boxes, vec![[144, 8, 32, 16]]);
    let (_, picture) = read_picture(&dir, index[1].n)
        .expect("read")
        .expect("shown");
    assert_eq!(
        picture.decode().expect("decodes").pixels,
        rgba(2, (16, 8, 32, 16))
    );
    assert_eq!(summary(&dir)["tracks"][0]["region"], true);
}

#[test]
fn a_broken_stream_or_a_new_frame_size_ends_it() {
    let (recorder, bus, source) = recorder();
    recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    source.break_stream("target not found");
    assert_finished(&recorder, &bus, &source, "STREAM_ENDED");

    let (recorder, bus, source) = self::recorder();
    recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    source.deliver(0, 1);
    source.deliver_sized(0, 2, WIDTH * 2, HEIGHT);
    let dir = assert_finished(&recorder, &bus, &source, "DISPLAY_CHANGED");
    assert_eq!(read_index(&dir).expect("index").len(), 1);
}

#[test]
fn a_start_that_fails_leaves_no_directory() {
    let (recorder, bus, source) = recorder();
    let state = state_dir();
    source.state.lock().expect("source").refuse = true;
    assert!(
        recorder
            .start(&request(both(), limits(60)), &state, &StepGuard::open())
            .is_err()
    );
    let left: Vec<_> = fs::read_dir(state.join("recordings"))
        .expect("root")
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(recorder.status().is_none());
    assert_eq!(bus.ops().last().map(String::as_str), Some("stop"));

    // A revoked guard: nothing opens at all.
    let (recorder, bus, _source) = self::recorder();
    assert!(
        recorder
            .start(
                &request(both(), limits(60)),
                &state,
                &StepGuard::failing_at(0)
            )
            .is_err()
    );
    assert!(bus.ops().is_empty());
}

#[test]
fn the_helper_stopping_completes_the_files() {
    let (recorder, _bus, source) = recorder();
    let files = recorder
        .start(
            &request(both(), limits(60)),
            &state_dir(),
            &StepGuard::open(),
        )
        .expect("start");
    source.deliver(0, 1);
    assert!(wait_for(|| frames(&recorder) == 1));
    drop(recorder);
    let summary = summary(&files.dir);
    assert_eq!(summary["state"], "finished");
    assert_eq!(summary["end"]["code"], "HELPER_STOPPED");
    assert_eq!(summary["frames"], 1);
}

#[test]
fn a_clip_freezes_the_last_seconds_of_the_history() {
    let bus = FakeBus::default();
    let source = FakeSource::default();
    let buffer = ScreenBuffer::new(SessionHandle::new(CaptureSession::new(bus)), source.clone());
    let history = BufferRequest {
        monitors: vec![monitor(1, "DP-3", 0), monitor(2, "DP-4", 128)],
        topology_id: "v1|test".to_owned(),
        cursor: CursorMode::Embedded,
        fps: 15,
        limits: HistoryLimits {
            seconds: 60,
            bytes: 64 << 20,
        },
    };
    buffer.open(&history, &StepGuard::open()).expect("open");
    for value in 1..=4 {
        source.deliver(usize::from(value % 2), value);
    }
    assert!(wait_for(|| buffer
        .status()
        .is_some_and(|status| status.entries.len() == 4)));
    let status = buffer.status().expect("status");
    let frames = buffer.clip(10).expect("running");
    assert_eq!(frames.len(), 4);
    let state = state_dir();
    let now = FrameTime {
        monotonic_ns: monotonic_ns(),
        wall_ms: wall_ms(),
    };
    let (files, written, bytes) =
        clip_to_files(&state, &status, &frames, 10, limits(10), now).expect("clip");
    assert_eq!(written, 4);
    assert!(bytes > 0);
    assert!(files.id.starts_with("clip-"));
    let summary = summary(&files.dir);
    assert_eq!(summary["kind"], "clip");
    assert_eq!(summary["state"], "finished");
    assert_eq!(summary["end"]["code"], "CLIP");
    let index = read_index(&files.dir).expect("index");
    assert_eq!(index.len(), 4);
    for (line, value) in index.iter().zip(1..=4_u8) {
        assert_eq!(line.monitor, u32::from(1 + value % 2));
        // About 10 s after the clip's start.
        assert!(line.ms > 9_000.0 && line.ms < 11_000.0, "{}", line.ms);
        let (_, picture) = read_picture(&files.dir, line.n)
            .expect("read")
            .expect("shown");
        assert_eq!(
            picture.decode().expect("decodes").pixels,
            rgba(value, (0, 0, WIDTH, HEIGHT))
        );
    }

    // A clip that does not fit leaves nothing behind.
    let mut tight = limits(10);
    tight.room_bytes = 10;
    assert!(matches!(
        clip_to_files(&state, &status, &frames, 10, tight, now),
        Err(RecordingStartError::Limit(_))
    ));
    assert_eq!(
        fs::read_dir(state.join("recordings"))
            .expect("root")
            .count(),
        1
    );
}
