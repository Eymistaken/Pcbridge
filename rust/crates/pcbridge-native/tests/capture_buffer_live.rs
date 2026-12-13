//! The screen history against the compositor this machine is running.
//!
//! Skipped unless `PCBRIDGE_TEST_CAPTURE=1`: it opens real screen shares, so
//! GNOME shows the sharing indicator while it runs (about 15 s in all). It
//! reads the screen into memory and compares it, writes no file, opens no
//! grant and sends no input.
//!
//! `tests/screen_buffer.rs` covers the rules against fakes. This covers what a
//! fake cannot: that Mutter's streams deliver into the history, that a
//! stored frame decodes to what an on-demand capture of the same moment shows,
//! what a stream reports when its session is stopped, and what the history
//! costs. The numbers it prints go into docs/dev/measured-facts.md.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pcbridge_core::recording::{FrameEntry, HistoryLimits};
use pcbridge_native::lifecycle::{FailClosed, LifecycleFailure};
use pcbridge_native::platform::linux::capture::{CancelFlag, CaptureWorker};
use pcbridge_native::platform::linux::continuous::PipeWireContinuous;
use pcbridge_native::platform::linux::display::DisplayReader;
use pcbridge_native::platform::linux::pipewire_source::PipeWireFrameSource;
use pcbridge_native::platform::linux::session::{
    CaptureSession, CursorMode, MutterScreenCast, OpenOutcome, SessionGuard, SessionHandle,
    StartRequest,
};
use pcbridge_native::recorder::{
    BufferMonitor, BufferRequest, BufferService, ContinuousSource, EndReason, FrameSink, FrameView,
    ScreenBuffer, ask_for,
};

/// The compositor does not consult pcbridge's grant; this test is the
/// deliberate, flag-gated caller that stands in for it.
struct FlaggedRun {
    checks: AtomicUsize,
}

impl SessionGuard for FlaggedRun {
    fn check(&self) -> Result<(), LifecycleFailure> {
        self.checks.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

fn guard() -> FlaggedRun {
    FlaggedRun {
        checks: AtomicUsize::new(0),
    }
}

fn enabled() -> bool {
    std::env::var("PCBRIDGE_TEST_CAPTURE").as_deref() == Ok("1")
}

fn decode_rgba(png_bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder.read_info().expect("PNG header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("output size")];
    let info = reader.next_frame(&mut pixels).expect("PNG frame");
    pixels.truncate(info.buffer_size());
    (info.width, info.height, pixels)
}

/// Share of pixels that are exactly equal, 0.0 to 1.0.
fn agreement(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len(), "frames of different sizes");
    let equal = a
        .chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(left, right)| left[..3] == right[..3])
        .count();
    equal as f64 / (a.len() / 4) as f64
}

/// Seconds of CPU this process has used, from `/proc/self/stat`.
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("stat");
    let after = stat.rsplit_once(')').expect("comm").1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let ticks: f64 =
        fields[11].parse::<f64>().expect("utime") + fields[12].parse::<f64>().expect("stime");
    ticks / 100.0
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .expect("status")
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

fn request() -> BufferRequest {
    let display = DisplayReader::connect().expect("Mutter DisplayConfig");
    let snapshot = display.snapshot().expect("display snapshot");
    BufferRequest {
        monitors: snapshot.monitors.iter().map(BufferMonitor::new).collect(),
        topology_id: snapshot.topology_id.clone(),
        cursor: CursorMode::Embedded,
        fps: 15,
        limits: HistoryLimits {
            seconds: 60,
            bytes: 256 << 20,
        },
    }
}

#[test]
fn a_real_history_keeps_every_monitor_and_decodes_what_was_on_the_screen() {
    if !enabled() {
        eprintln!("skipped: set PCBRIDGE_TEST_CAPTURE=1 to open real screen shares");
        return;
    }
    let request = request();
    let buffer = Arc::new(ScreenBuffer::new(
        SessionHandle::new(CaptureSession::new(
            MutterScreenCast::connect().expect("Mutter ScreenCast"),
        )),
        PipeWireContinuous::new().expect("PipeWire"),
    ));
    let (cpu_before, rss_before) = (cpu_seconds(), rss_kb());
    let started = Instant::now();
    assert_eq!(
        buffer.open(&request, &guard()).expect("open"),
        OpenOutcome::Opened
    );
    eprintln!(
        "open: {:.1} ms, asked Mutter for {} fps",
        started.elapsed().as_secs_f64() * 1000.0,
        ask_for(request.fps)
    );
    assert_eq!(
        buffer.open(&request, &guard()).expect("again"),
        OpenOutcome::Reused
    );

    // Long enough for the first frame of every monitor and a few changes
    // (this test's own terminal output is one).
    let window = Duration::from_secs(5);
    thread::sleep(window);
    let status = buffer.status().expect("status");
    let cpu = (cpu_seconds() - cpu_before) / window.as_secs_f64() * 100.0;
    assert!(status.end.is_none(), "ended: {:?}", status.end);
    for (track, monitor) in request.monitors.iter().enumerate() {
        let frames = status
            .entries
            .iter()
            .filter(|entry| entry.track == track)
            .count();
        eprintln!(
            "{}: {frames} frames kept in {:?}",
            monitor.connector, window
        );
        assert!(frames >= 1, "{} delivered nothing", monitor.connector);
    }
    eprintln!(
        "delivered {} lost {} bytes {} | CPU {cpu:.1} % of a core, RSS {} -> {} KB",
        status.counts.delivered,
        status.counts.lost,
        status.counts.bytes,
        rss_before,
        rss_kb()
    );

    // The newest frame of the first monitor against an on-demand capture of
    // it, taken now from a session of its own.
    let first = &request.monitors[0];
    let newest = status
        .entries
        .iter()
        .rev()
        .find(|entry| entry.track == 0)
        .expect("a frame of the first monitor");
    let decoded = buffer
        .picture(newest.number)
        .expect("kept")
        .decode()
        .expect("decodes");
    let mut single = CaptureSession::new(MutterScreenCast::connect().expect("Mutter ScreenCast"));
    single
        .open(
            &StartRequest {
                monitors: vec![first.connector.clone()],
                cursor: CursorMode::Embedded,
                topology_id: request.topology_id.clone(),
            },
            &guard(),
        )
        .expect("a second session");
    let node = single.node_for(&first.connector).expect("node");
    let captured = CaptureWorker::new(PipeWireFrameSource::new().expect("PipeWire"))
        .capture(node, &guard(), &CancelFlag::new())
        .expect("a frame");
    let _ = single.stop();
    let (width, height, pixels) = decode_rgba(&captured.png);
    assert_eq!((width, height), (decoded.width, decoded.height));
    let equal = agreement(&decoded.pixels, &pixels);
    eprintln!(
        "{}: {width}x{height}, {:.2} % of the pixels equal to an on-demand capture",
        first.connector,
        equal * 100.0
    );
    assert!(equal > 0.9, "the stored frame is not the screen: {equal}");

    let closed = Instant::now();
    buffer.close_fail_closed(LifecycleFailure::Revoked);
    let freed = closed.elapsed();
    let status = buffer.status().expect("status");
    assert_eq!(
        status.end,
        Some(EndReason::Grant(LifecycleFailure::Revoked))
    );
    assert_eq!(status.counts.bytes, 0);
    eprintln!("revoke to freed history: {freed:?}");
    assert!(freed < Duration::from_millis(100));
    drop(buffer);
}

/// Counts frames and remembers the failure.
#[derive(Clone, Default)]
struct Watch {
    frames: Arc<AtomicUsize>,
    failed: Arc<Mutex<Option<(String, Instant)>>>,
}

impl FrameSink for Watch {
    fn frame(&mut self, _stream: usize, view: &FrameView<'_>) {
        assert!(view.data.len() >= view.spec.size as usize);
        self.frames.fetch_add(1, Ordering::AcqRel);
    }

    fn failed(&mut self, reason: &str) {
        let mut failed = self.failed.lock().expect("failed");
        if failed.is_none() {
            *failed = Some((reason.to_owned(), Instant::now()));
        }
    }
}

#[test]
fn a_stream_whose_session_stops_says_so() {
    if !enabled() {
        eprintln!("skipped: set PCBRIDGE_TEST_CAPTURE=1 to open a real screen share");
        return;
    }
    let request = request();
    let first = &request.monitors[0];
    let mut session = CaptureSession::new(MutterScreenCast::connect().expect("Mutter ScreenCast"));
    session
        .open(
            &StartRequest {
                monitors: vec![first.connector.clone()],
                cursor: CursorMode::Embedded,
                topology_id: request.topology_id.clone(),
            },
            &guard(),
        )
        .expect("a session");
    let node = session.node_for(&first.connector).expect("node");
    let source = PipeWireContinuous::new().expect("PipeWire");
    let watch = Watch::default();
    let generation = source
        .start(&[node], ask_for(15), Box::new(watch.clone()))
        .expect("streams");
    let deadline = Instant::now() + Duration::from_secs(5);
    while watch.frames.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < deadline, "no first frame");
        thread::sleep(Duration::from_millis(20));
    }

    // The share ends the way a user's "stop sharing" ends it: the session
    // goes, the stream stays connected on our side.
    let stopped = Instant::now();
    session.stop().expect("stop");
    let deadline = stopped + Duration::from_secs(5);
    while watch.failed.lock().expect("failed").is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let failed = watch.failed.lock().expect("failed").clone();
    match &failed {
        Some((reason, at)) => eprintln!(
            "session stopped -> stream reported {reason:?} after {:?}",
            at.duration_since(stopped)
        ),
        None => eprintln!("session stopped -> the stream reported nothing within 5 s"),
    }
    source.stop(generation);
    assert!(failed.is_some(), "a stopped share must end the history");
}

/// The grant's breathing glow changes every frame; the index must not call
/// that a change. Needs `PCBRIDGE_TEST_GLOW=1` as well, and a desktop grant
/// that is already open (the GNOME extension draws the glow only then): this
/// test opens no grant. Runs 20 s.
///
/// Only a change that lies wholly in the glow's strips counts against it:
/// something that moves elsewhere on the screen meanwhile (a clock, a
/// spinner) is a real change. The first run counted every change and failed
/// on exactly that: 77 frames of real activity mid-screen on one monitor, 0
/// of 234 changed on the other.
#[test]
fn a_still_screen_under_the_grant_glow_keeps_a_quiet_index() {
    if !enabled() || std::env::var("PCBRIDGE_TEST_GLOW").as_deref() != Ok("1") {
        eprintln!("skipped: needs PCBRIDGE_TEST_CAPTURE=1, PCBRIDGE_TEST_GLOW=1 and an open grant");
        return;
    }
    let request = request();
    let buffer = ScreenBuffer::new(
        SessionHandle::new(CaptureSession::new(
            MutterScreenCast::connect().expect("Mutter ScreenCast"),
        )),
        PipeWireContinuous::new().expect("PipeWire"),
    );
    buffer.open(&request, &guard()).expect("open");
    let (cpu_before, window) = (cpu_seconds(), Duration::from_secs(20));
    thread::sleep(window);
    let cpu = (cpu_seconds() - cpu_before) / window.as_secs_f64() * 100.0;
    let status = buffer.status().expect("status");
    // A history that ended or never ran would pass the check below empty.
    assert!(status.end.is_none(), "ended: {:?}", status.end);
    let mut glow_share = 0.0_f64;
    for (track, monitor) in request.monitors.iter().enumerate() {
        let entries: Vec<_> = status
            .entries
            .iter()
            .filter(|entry| entry.track == track && !entry.first)
            .collect();
        // The glow breathes: every monitor gets frames all the time.
        assert!(
            !entries.is_empty(),
            "{}: no frame in {window:?} under the glow",
            monitor.connector
        );
        let changed: Vec<_> = entries
            .iter()
            .filter(|entry| entry.change.pixels > 0)
            .collect();
        // In the strips: the box misses the rectangle inside them.
        let depth = monitor.glow_depth;
        let in_strips = |entry: &FrameEntry| {
            entry.change.boxes.iter().all(|pixels| {
                pixels.x + pixels.width <= depth
                    || pixels.y + pixels.height <= depth
                    || pixels.x >= entry.width.saturating_sub(depth)
                    || pixels.y >= entry.height.saturating_sub(depth)
            })
        };
        let glow_only: Vec<_> = changed.iter().filter(|entry| in_strips(entry)).collect();
        let share = glow_only.len() as f64 / entries.len() as f64;
        glow_share = glow_share.max(share);
        eprintln!(
            "{} (glow {} px): {} frames ({:.1} fps), {} with a change, {} only in the strips, \
             largest {:?}, largest in the strips {:?}",
            monitor.connector,
            depth,
            entries.len(),
            entries.len() as f64 / window.as_secs_f64(),
            changed.len(),
            glow_only.len(),
            changed
                .iter()
                .max_by_key(|entry| entry.change.pixels)
                .map(|entry| (entry.change.pixels, entry.change.step, &entry.change.boxes)),
            glow_only
                .iter()
                .max_by_key(|entry| entry.change.pixels)
                .map(|entry| (entry.change.pixels, entry.change.step, &entry.change.boxes)),
        );
    }
    eprintln!(
        "delivered {} lost {} bytes {} in {window:?} | CPU {cpu:.1} % of a core, RSS {} KB",
        status.counts.delivered,
        status.counts.lost,
        status.counts.bytes,
        rss_kb()
    );
    assert!(
        glow_share < 0.05,
        "a change only in the glow strips in {:.0} % of the frames",
        glow_share * 100.0
    );
    buffer.close();
}

/// Stage V3 ends the history and a recording on every `MonitorsChanged`. A
/// signal that Mutter sends for something else than a layout change, such as
/// a screen share starting, would end them for nothing. This opens the watch,
/// then a history (its own Mutter session and streams), keeps it 5 s and
/// counts the signals: none may come.
#[test]
fn opening_a_share_is_not_a_layout_change() {
    if !enabled() {
        eprintln!("skipped: set PCBRIDGE_TEST_CAPTURE=1 to open real screen shares");
        return;
    }
    let watch = pcbridge_native::recorder::LayoutWatch::mutter().expect("MonitorsChanged");
    let request = request();
    let buffer = ScreenBuffer::new(
        SessionHandle::new(CaptureSession::new(
            MutterScreenCast::connect().expect("Mutter ScreenCast"),
        )),
        PipeWireContinuous::new().expect("PipeWire"),
    );
    buffer.open(&request, &guard()).expect("open");
    thread::sleep(Duration::from_secs(5));
    let status = buffer.status().expect("status");
    buffer.close();
    // The watch sees a signal within its 250 ms poll.
    thread::sleep(Duration::from_millis(500));
    eprintln!(
        "MonitorsChanged while a history opened, ran 5 s and closed: {}",
        watch.changes()
    );
    assert!(status.end.is_none(), "ended: {:?}", status.end);
    assert_eq!(watch.changes(), 0);
}
