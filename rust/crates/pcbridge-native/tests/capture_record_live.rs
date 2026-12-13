//! Recordings against the compositor this machine is running.
//!
//! Skipped unless `PCBRIDGE_TEST_CAPTURE=1`: it opens real screen shares, so
//! GNOME shows the sharing indicator while it runs (about 25 s in all), and
//! it opens a small test window (`tests/live/motion_window.py`, which only
//! draws) whose box changes color 60 times a second. It writes recordings of
//! the real screen into a temporary directory and deletes them at the end.
//! It opens no grant and sends no input.
//!
//! `tests/screen_recording.rs` covers the rules against fakes. This covers
//! what a fake cannot: that Mutter's every frame reaches the file, how many
//! of a 60 Hz animation's changes a recording keeps, what a rate delivers,
//! that a frame read back from the file is what an on-demand capture shows,
//! how exactly the duration ends it, and what recording costs. The numbers
//! it prints go into docs/dev/measured-facts.md.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use pcbridge_native::lifecycle::{FailClosed, LifecycleFailure};
use pcbridge_native::platform::linux::capture::{CancelFlag, CaptureWorker};
use pcbridge_native::platform::linux::continuous::PipeWireContinuous;
use pcbridge_native::platform::linux::display::DisplayReader;
use pcbridge_native::platform::linux::pipewire_source::PipeWireFrameSource;
use pcbridge_native::platform::linux::session::{
    CaptureSession, CursorMode, MutterScreenCast, SessionGuard, SessionHandle, StartRequest,
};
use pcbridge_native::recorder::{
    BufferMonitor, EndReason, IndexLine, RecordingLimits, RecordingRequest, RecordingService,
    ScreenRecorder, Track, read_index, read_picture,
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

fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("stat");
    let after = stat.rsplit_once(')').expect("comm").1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let ticks: f64 =
        fields[11].parse::<f64>().expect("utime") + fields[12].parse::<f64>().expect("stime");
    ticks / 100.0
}

fn decode_rgba(png_bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder.read_info().expect("PNG header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("output size")];
    let info = reader.next_frame(&mut pixels).expect("PNG frame");
    pixels.truncate(info.buffer_size());
    (info.width, info.height, pixels)
}

fn state_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pcbridge-record-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("state dir");
    dir
}

fn monitors() -> (Vec<BufferMonitor>, String) {
    let display = DisplayReader::connect().expect("Mutter DisplayConfig");
    let snapshot = display.snapshot().expect("display snapshot");
    (
        snapshot.monitors.iter().map(BufferMonitor::new).collect(),
        snapshot.topology_id,
    )
}

fn request(fps: u32, seconds: u32) -> RecordingRequest {
    let (monitors, topology_id) = monitors();
    RecordingRequest {
        tracks: monitors.iter().map(Track::whole).collect(),
        topology_id,
        cursor: CursorMode::Embedded,
        fps,
        limits: RecordingLimits {
            max_seconds: seconds,
            duration: true,
            max_bytes: 2 << 30,
            room_bytes: 4 << 30,
            min_free_bytes: 256 << 20,
        },
    }
}

fn recorder() -> Arc<ScreenRecorder<MutterScreenCast, PipeWireContinuous>> {
    Arc::new(ScreenRecorder::new(
        SessionHandle::new(CaptureSession::new(
            MutterScreenCast::connect().expect("Mutter ScreenCast"),
        )),
        PipeWireContinuous::new().expect("PipeWire"),
    ))
}

struct MotionWindow {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl MotionWindow {
    fn open() -> Self {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/live/motion_window.py");
        let mut child = Command::new("/usr/bin/python3")
            .arg(script)
            .args(["--rate", "60", "--timeout", "40"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the motion window starts");
        let input = child.stdin.take().expect("stdin");
        let mut output = BufReader::new(child.stdout.take().expect("stdout"));
        let mut line = String::new();
        output.read_line(&mut line).expect("ready");
        assert!(line.starts_with("ready"), "{line}");
        // Let it map and settle before anything is counted.
        thread::sleep(Duration::from_millis(700));
        Self {
            child,
            input,
            output,
        }
    }

    fn changes(&mut self) -> u64 {
        writeln!(self.input, "count").expect("ask");
        let mut line = String::new();
        self.output.read_line(&mut line).expect("count");
        line.trim()
            .strip_prefix("count ")
            .and_then(|count| count.parse().ok())
            .expect("a count")
    }
}

impl Drop for MotionWindow {
    fn drop(&mut self) {
        let _ = writeln!(self.input, "quit");
        thread::sleep(Duration::from_millis(200));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_finished(recorder: &ScreenRecorder<MutterScreenCast, PipeWireContinuous>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !recorder.status().is_some_and(|status| status.finished) {
        assert!(Instant::now() < deadline, "never finished");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Frames per monitor and how many of them changed something.
fn per_monitor(index: &[IndexLine]) -> Vec<(u32, usize, usize)> {
    let mut monitors: Vec<u32> = index.iter().map(|line| line.monitor).collect();
    monitors.sort_unstable();
    monitors.dedup();
    monitors
        .into_iter()
        .map(|monitor| {
            let lines: Vec<&IndexLine> = index
                .iter()
                .filter(|line| line.monitor == monitor)
                .collect();
            let changed = lines.iter().filter(|line| line.pixels > 0).count();
            (monitor, lines.len(), changed)
        })
        .collect()
}

#[test]
fn a_real_recording_keeps_every_frame_of_an_animation_and_ends_on_time() {
    if !enabled() {
        eprintln!("skipped: set PCBRIDGE_TEST_CAPTURE=1 to open real screen shares");
        return;
    }
    let state = state_dir();
    let mut window = MotionWindow::open();
    let recorder = recorder();

    // Every frame, 5 s.
    let cpu_before = cpu_seconds();
    let shown_before = window.changes();
    let started = Instant::now();
    let files = recorder
        .start(&request(0, 5), &state, &guard())
        .expect("start");
    let opened = started.elapsed();
    while recorder.status().is_some_and(|status| status.end.is_none()) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "it never ended"
        );
        thread::sleep(Duration::from_millis(2));
    }
    let ended = started.elapsed();
    let shown = window.changes() - shown_before;
    wait_finished(&recorder);
    let finished = started.elapsed();
    let cpu = cpu_seconds() - cpu_before;
    let status = recorder.status().expect("status");
    assert_eq!(status.end, Some(EndReason::Duration));
    let index = read_index(&files.dir).expect("index");
    let on_disk: u64 = std::fs::read_dir(&files.dir)
        .expect("dir")
        .map(|entry| entry.expect("entry").metadata().expect("meta").len())
        .sum();
    eprintln!(
        "every frame, 5 s: open {:.1} ms, ended after {:.3} s, files complete after {:.3} s",
        opened.as_secs_f64() * 1000.0,
        ended.as_secs_f64(),
        finished.as_secs_f64()
    );
    eprintln!(
        "  delivered {}, written {}, lost {}, {:.1} MB on disk ({:.1} MB/s), {:.1} % of a core",
        status.counts.delivered,
        index.len(),
        status.counts.lost,
        on_disk as f64 / 1e6,
        on_disk as f64 / 1e6 / 5.0,
        cpu / ended.as_secs_f64() * 100.0
    );
    eprintln!("  the window showed {shown} colors while it recorded");
    for (monitor, frames, changed) in per_monitor(&index) {
        eprintln!("  monitor {monitor}: {frames} frames, {changed} with a change");
    }
    let busiest = per_monitor(&index)
        .into_iter()
        .map(|(_, _, changed)| changed)
        .max()
        .unwrap_or(0);
    // Measured 2026-12-12: 267-273 of 301-303 (89-90 %); some of the
    // frames Mutter sends repeat the one before, and the next one then holds
    // two of the window's steps. A recording that loses frames to a slow
    // worker would fall far below this.
    assert!(
        busiest as f64 >= shown as f64 * 0.8,
        "{busiest} changes kept of {shown} shown"
    );
    assert!(
        ended >= Duration::from_millis(4950) && ended < Duration::from_millis(5600),
        "{ended:?}"
    );

    // About 30 a second: what Mutter delivers when asked for 34.
    let files30 = recorder
        .start(&request(30, 5), &state, &guard())
        .expect("start at 30");
    wait_finished(&recorder);
    eprintln!(
        "fps 30: delivered {} in 5 s",
        recorder.status().expect("status").counts.delivered
    );
    let index30 = read_index(&files30.dir).expect("index");
    for (monitor, frames, changed) in per_monitor(&index30) {
        eprintln!(
            "fps 30 (asked {}): monitor {monitor}: {frames} frames in 5 s ({:.1} a second), {changed} with a change",
            request(30, 5).asked_fps(),
            frames as f64 / 5.0
        );
    }

    // A revoke in the middle: the watchdog does not wait, the files complete.
    let revoked = recorder
        .start(&request(0, 60), &state, &guard())
        .expect("start");
    thread::sleep(Duration::from_millis(1500));
    let at = Instant::now();
    recorder.close_fail_closed(LifecycleFailure::Revoked);
    let returned = at.elapsed();
    wait_finished(&recorder);
    eprintln!(
        "revoke: returned in {:.2} ms, files complete after {:.1} ms, {} frames kept",
        returned.as_secs_f64() * 1000.0,
        at.elapsed().as_secs_f64() * 1000.0,
        read_index(&revoked.dir).expect("index").len()
    );
    assert!(returned < Duration::from_millis(50));
    assert_eq!(
        recorder.status().expect("status").end,
        Some(EndReason::Grant(LifecycleFailure::Revoked))
    );
    drop(window);
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn a_frame_read_back_from_the_file_is_what_was_on_the_screen() {
    if !enabled() {
        eprintln!("skipped: set PCBRIDGE_TEST_CAPTURE=1 to open real screen shares");
        return;
    }
    let state = state_dir().join("readback");
    std::fs::create_dir_all(&state).expect("dir");
    let recorder = recorder();
    let request = request(0, 2);
    let monitor = request.tracks[0].monitor.clone();
    let files = recorder.start(&request, &state, &guard()).expect("start");
    wait_finished(&recorder);
    let index = read_index(&files.dir).expect("index");
    let last = index
        .iter()
        .rev()
        .find(|line| line.monitor == monitor.index)
        .expect("a frame of the first monitor");
    let (_, picture) = read_picture(&files.dir, last.n)
        .expect("read")
        .expect("shown");
    let stored = picture.decode().expect("decodes");

    // An on-demand frame of the same monitor right after.
    let mut single = CaptureSession::new(MutterScreenCast::connect().expect("Mutter ScreenCast"));
    single
        .open(
            &StartRequest {
                monitors: vec![monitor.connector.clone()],
                cursor: CursorMode::Embedded,
                topology_id: request.topology_id.clone(),
            },
            &guard(),
        )
        .expect("a session for one frame");
    let node = single.node_for(&monitor.connector).expect("node");
    let captured = CaptureWorker::new(PipeWireFrameSource::new().expect("PipeWire"))
        .capture(node, &guard(), &CancelFlag::new())
        .expect("a frame");
    let _ = single.stop();
    let (width, height, pixels) = decode_rgba(&captured.png);
    assert_eq!((width, height), (stored.width, stored.height));
    let equal = stored
        .pixels
        .chunks_exact(4)
        .zip(pixels.chunks_exact(4))
        .filter(|(a, b)| a[..3] == b[..3])
        .count() as f64
        / (stored.pixels.len() / 4) as f64;
    eprintln!(
        "read back: frame {} of monitor {} ({}x{}) equals an on-demand capture in {:.2} % of the pixels",
        last.n,
        monitor.index,
        stored.width,
        stored.height,
        equal * 100.0
    );
    assert!(equal > 0.95, "{equal}");
    let _ = std::fs::remove_dir_all(&state);
}
