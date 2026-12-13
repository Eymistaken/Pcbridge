//! The screen history and recordings on desktops without a stream (V5):
//! KDE Plasma (KWin `ScreenShot2`), Hyprland (`ext_image_copy_capture_v1`)
//! and X11 (`GetImage`).
//!
//! GNOME hands the helper a PipeWire stream that delivers what Mutter paints
//! (`continuous.rs`). The other desktops have no such stream that pcbridge can
//! use without a dialog, so their history and recordings are **polled**: a
//! thread takes one frame of every monitor with the same call `screen_capture`
//! uses, then sleeps until the next one is due. Everything after that is the
//! GNOME path: the comparison drops a frame that did not change, the worker
//! compresses, the index keeps the time.
//!
//! What this costs and gives, against a stream:
//! - **A fixed rate, not every frame painted.** "Every frame" becomes
//!   [`POLL_CEILING_FPS`]; a change shorter than the interval can fall between
//!   two frames.
//! - **The time is the arrival**, not a presentation time: the end of the call
//!   that took the frame.
//! - **A still screen still costs a call a monitor per interval**, which the
//!   compositor answers by copying the whole monitor. Nothing is stored for it.
//!
//! [`LocalBus`] stands in for Mutter's `ScreenCast` session, so `ScreenBuffer`
//! and `ScreenRecorder` stay the same on every desktop: it opens nothing and
//! names a node per monitor, which [`PolledSource`] maps back to the monitor.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pcbridge_core::frame::{FrameSpec, PixelFormat, RgbaFrame};

use crate::fail_closed::LifecycleFailure;
use crate::platform::linux::capture::CaptureError;
use crate::platform::linux::desktop::DesktopKind;
use crate::platform::linux::session::{
    BusError, CursorMode, ScreenCastBus, SessionGuard, StreamAdded,
};
use crate::recorder::{ContinuousSource, FrameSink, FrameView, frame_time, monotonic_ns, wall_ms};

/// What "every frame" means where frames are polled. Decided by the VM
/// measurements of V5 (`measured-facts.md`).
pub const POLL_CEILING_FPS: u32 = 30;

/// Mutter delivers its next frame on the first refresh after the interval it
/// was asked for, and `recorder::ask_for` asks for a little more to make up
/// for it. A polled source waits the interval Mutter would, so the rate the
/// host asks for comes out the same on every desktop.
const CAP_DELAY: Duration = Duration::from_micros(4200);

/// The longest a stop waits for the polling thread to notice: it looks this
/// often while it sleeps.
const STOP_SLICE: Duration = Duration::from_millis(20);

/// How long one frame may take before the capture counts as broken.
const GRAB_TIMEOUT: Duration = Duration::from_secs(4);

/// The polled backends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolledKind {
    KWin,
    Hyprland,
    X11,
}

impl PolledKind {
    /// The backend this desktop polls with; `None` on GNOME (a stream) and on
    /// an unknown desktop.
    #[must_use]
    pub const fn for_desktop(kind: DesktopKind) -> Option<Self> {
        match kind {
            DesktopKind::Kde => Some(Self::KWin),
            DesktopKind::Hyprland => Some(Self::Hyprland),
            DesktopKind::Cinnamon | DesktopKind::Xfce => Some(Self::X11),
            DesktopKind::Gnome | DesktopKind::Unknown => None,
        }
    }

    #[must_use]
    pub const fn backend_name(self) -> &'static str {
        match self {
            Self::KWin => crate::platform::linux::capture::KWIN_BACKEND,
            Self::Hyprland => crate::platform::linux::capture::HYPRLAND_BACKEND,
            Self::X11 => crate::platform::linux::capture::X11_BACKEND,
        }
    }
}

/// The interval between two polled frames for a rate the host asked for
/// (`ask_for`'s answer); 0 asks for [`POLL_CEILING_FPS`].
#[must_use]
pub fn poll_interval(asked_fps: u32) -> Duration {
    if asked_fps == 0 {
        return Duration::from_secs(1) / POLL_CEILING_FPS;
    }
    (Duration::from_secs(1) / asked_fps + CAP_DELAY).max(Duration::from_secs(1) / POLL_CEILING_FPS)
}

/// One monitor a node stands for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub connector: String,
    pub cursor: CursorMode,
}

type Targets = Arc<Mutex<HashMap<u32, Target>>>;

/// A `ScreenCast` session that opens nothing: every monitor gets a node at
/// once, and the node is how [`PolledSource`] finds the monitor again.
#[derive(Debug, Default)]
pub struct LocalBus {
    next: AtomicU32,
    targets: Targets,
    queued: Mutex<Vec<StreamAdded>>,
}

impl LocalBus {
    /// The bus and the source that reads its nodes.
    #[must_use]
    pub fn pair<G: GrabberFactory>(
        factory: G,
        active: Arc<AtomicUsize>,
    ) -> (Self, PolledSource<G>) {
        let bus = Self::default();
        let source = PolledSource {
            factory: Arc::new(factory),
            targets: Arc::clone(&bus.targets),
            running: Mutex::new(None),
            active,
        };
        (bus, source)
    }
}

impl ScreenCastBus for LocalBus {
    fn create_session(&self) -> Result<String, BusError> {
        Ok(format!(
            "/pcbridge/polled/{}",
            self.next.fetch_add(1, Ordering::AcqRel)
        ))
    }

    fn record_monitor(
        &self,
        _session: &str,
        connector: &str,
        cursor: CursorMode,
    ) -> Result<String, BusError> {
        let node = 1 + self.next.fetch_add(1, Ordering::AcqRel);
        self.targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                node,
                Target {
                    connector: connector.to_owned(),
                    cursor,
                },
            );
        let stream = format!("/pcbridge/polled/stream/{node}");
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(StreamAdded {
                stream: stream.clone(),
                node,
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

/// Takes one frame of a monitor. Made on the polling thread, so each start
/// has a connection of its own.
pub trait Grabber: Send {
    fn grab(&mut self, target: &Target, stop: &StopFlag) -> Result<RgbaFrame, CaptureError>;
}

/// Makes the grabber of one start.
pub trait GrabberFactory: Send + Sync + 'static {
    fn open(&self) -> Result<Box<dyn Grabber>, CaptureError>;
}

/// Raised by `stop`; a grab that can be interrupted asks it as its guard.
#[derive(Clone, Debug, Default)]
pub struct StopFlag(Arc<AtomicBool>);

impl StopFlag {
    #[must_use]
    pub fn is_raised(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn raise(&self) {
        self.0.store(true, Ordering::Release);
    }
}

impl SessionGuard for StopFlag {
    fn check(&self) -> Result<(), LifecycleFailure> {
        if self.is_raised() {
            Err(LifecycleFailure::Revoked)
        } else {
            Ok(())
        }
    }
}

struct Running {
    generation: u64,
    stop: StopFlag,
    thread: Option<JoinHandle<()>>,
}

/// The polling transport of the history and of recordings.
pub struct PolledSource<G: GrabberFactory> {
    factory: Arc<G>,
    targets: Targets,
    running: Mutex<Option<Running>>,
    /// Starts whose thread still runs, shared with the layout watch: it reads
    /// the layout only while something depends on it.
    active: Arc<AtomicUsize>,
}

impl<G: GrabberFactory> std::fmt::Debug for PolledSource<G> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PolledSource")
            .field("active", &self.active.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Counts a running polling thread for as long as it lives.
struct Active(Arc<AtomicUsize>);

impl Active {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(count))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<G: GrabberFactory> PolledSource<G> {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<G: GrabberFactory> ContinuousSource for PolledSource<G> {
    fn start(
        &self,
        nodes: &[u32],
        max_fps: u32,
        sink: Box<dyn FrameSink>,
    ) -> Result<u64, CaptureError> {
        let targets = {
            let known = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
            nodes
                .iter()
                .map(|node| {
                    known.get(node).cloned().ok_or_else(|| {
                        CaptureError::Unavailable(format!("no monitor for node {node}"))
                    })
                })
                .collect::<Result<Vec<Target>, _>>()?
        };
        let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let stop = StopFlag::default();
        // The previous start goes first: one polling thread at a time.
        if let Some(previous) = self.slot().take() {
            previous.stop.raise();
        }
        // The grabber is made here, on the caller's thread, so a desktop
        // that refuses (KWin without authorization) fails the start rather
        // than the stream right after it.
        let grabber = self.factory.open()?;
        let interval = poll_interval(max_fps);
        let thread_stop = stop.clone();
        let active = Active::new(&self.active);
        let thread = thread::Builder::new()
            .name(format!("pcbridge-polled-{generation}"))
            .spawn(move || {
                let _active = active;
                poll(grabber, &targets, interval, sink, &thread_stop);
            })
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        *self.slot() = Some(Running {
            generation,
            stop,
            thread: Some(thread),
        });
        Ok(generation)
    }

    fn stop(&self, generation: u64) {
        let mut slot = self.slot();
        if slot
            .as_ref()
            .is_some_and(|running| running.generation == generation)
            && let Some(running) = slot.take()
        {
            running.stop.raise();
        }
    }
}

impl<G: GrabberFactory> Drop for PolledSource<G> {
    fn drop(&mut self) {
        if let Some(mut running) = self.slot().take() {
            running.stop.raise();
            if let Some(thread) = running.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Sleep until `until`, or less once `stop` is raised.
fn sleep_until(until: Instant, stop: &StopFlag) {
    loop {
        if stop.is_raised() {
            return;
        }
        let now = Instant::now();
        if now >= until {
            return;
        }
        thread::sleep((until - now).min(STOP_SLICE));
    }
}

/// The polling loop: every monitor once per interval. The first failure
/// ends it, as a broken stream ends the GNOME history.
fn poll(
    mut grabber: Box<dyn Grabber>,
    targets: &[Target],
    interval: Duration,
    mut sink: Box<dyn FrameSink>,
    stop: &StopFlag,
) {
    let mut due = Instant::now();
    while !stop.is_raised() {
        for (index, target) in targets.iter().enumerate() {
            let started = Instant::now();
            let frame = match grabber.grab(target, stop) {
                Ok(frame) => frame,
                Err(_) if stop.is_raised() => return,
                Err(error) => {
                    sink.failed(&format!("{}: {error}", target.connector));
                    return;
                }
            };
            if stop.is_raised() {
                return;
            }
            if started.elapsed() > GRAB_TIMEOUT {
                sink.failed(&format!(
                    "{}: one frame took longer than {GRAB_TIMEOUT:?}",
                    target.connector
                ));
                return;
            }
            let arrival = monotonic_ns();
            let view = FrameView {
                spec: FrameSpec {
                    // RGBA with the alpha ignored: a monitor shows none, and
                    // KWin's is blending residue.
                    format: PixelFormat::Rgbx,
                    width: frame.width,
                    height: frame.height,
                    stride: frame.width * 4,
                    offset: 0,
                    size: u32::try_from(frame.pixels.len()).unwrap_or(u32::MAX),
                },
                data: &frame.pixels,
                at: frame_time(None, arrival, wall_ms()),
            };
            sink.frame(index, &view);
        }
        // A frame that is late moves the next one: no burst to catch up.
        due = (due + interval).max(Instant::now());
        sleep_until(due, stop);
    }
}

/// The production grabbers.
#[derive(Clone, Copy, Debug)]
pub struct DesktopGrabbers(pub PolledKind);

impl GrabberFactory for DesktopGrabbers {
    fn open(&self) -> Result<Box<dyn Grabber>, CaptureError> {
        match self.0 {
            PolledKind::KWin => Ok(Box::new(KWinGrabber(
                crate::platform::linux::kwin_screenshot::KWinScreenShot::connect()?,
            ))),
            PolledKind::Hyprland => Ok(Box::new(HyprlandGrabber(
                crate::platform::linux::image_copy::ImageCopy::default(),
            ))),
            PolledKind::X11 => X11Grabber::open().map(|grabber| Box::new(grabber) as _),
        }
    }
}

struct KWinGrabber(crate::platform::linux::kwin_screenshot::KWinScreenShot);

impl Grabber for KWinGrabber {
    fn grab(&mut self, target: &Target, _stop: &StopFlag) -> Result<RgbaFrame, CaptureError> {
        self.0
            .capture_screen(&target.connector, target.cursor == CursorMode::Embedded)
            .map(|source| source.frame)
    }
}

struct HyprlandGrabber(crate::platform::linux::image_copy::ImageCopy);

impl Grabber for HyprlandGrabber {
    fn grab(&mut self, target: &Target, stop: &StopFlag) -> Result<RgbaFrame, CaptureError> {
        self.0
            .capture(
                &target.connector,
                target.cursor == CursorMode::Embedded,
                GRAB_TIMEOUT,
                stop,
            )
            .map(|source| source.frame)
    }
}

/// X11 reads a rectangle of the root window: the monitors' rectangles are
/// read once per start, from the same table the host's layout id comes from.
/// A layout change ends the start (the layout watch), so they cannot go
/// stale under it.
struct X11Grabber {
    x11: crate::platform::linux::x11::X11,
    rects: HashMap<String, (i32, i32, u32, u32)>,
}

impl X11Grabber {
    fn open() -> Result<Self, CaptureError> {
        let unavailable = |error: String| CaptureError::Unavailable(error);
        let reader = crate::platform::linux::display::DisplayReader::connect()
            .map_err(|error| unavailable(error.to_string()))?;
        let snapshot = reader
            .snapshot()
            .map_err(|error| unavailable(error.to_string()))?;
        let rects = snapshot
            .monitors
            .iter()
            .map(|monitor| {
                (
                    monitor.connector.clone(),
                    (monitor.x, monitor.y, monitor.width, monitor.height),
                )
            })
            .collect();
        let x11 = crate::platform::linux::x11::X11::connect()
            .map_err(|error| unavailable(error.to_string()))?;
        Ok(Self { x11, rects })
    }
}

impl Grabber for X11Grabber {
    fn grab(&mut self, target: &Target, _stop: &StopFlag) -> Result<RgbaFrame, CaptureError> {
        let rect = *self.rects.get(&target.connector).ok_or_else(|| {
            CaptureError::Stream(format!("{} is no longer a monitor", target.connector))
        })?;
        self.x11
            .capture(rect, target.cursor == CursorMode::Embedded)
            .map(|(frame, _)| frame)
            .map_err(|error| CaptureError::Stream(format!("X11 GetImage: {error}")))
    }
}

/// The layout id the host would compute now, for the polled layout watch.
#[must_use]
pub fn read_topology() -> Option<String> {
    let reader = crate::platform::linux::display::DisplayReader::connect().ok()?;
    reader.invalidate();
    reader.snapshot().ok().map(|snapshot| snapshot.topology_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcbridge_core::frame::FrameId;

    #[derive(Default)]
    struct Seen {
        frames: Vec<(usize, u32, u8)>,
        failed: Option<String>,
    }

    struct Sink(Arc<Mutex<Seen>>);

    impl FrameSink for Sink {
        fn frame(&mut self, stream: usize, view: &FrameView<'_>) {
            self.0
                .lock()
                .unwrap()
                .frames
                .push((stream, view.spec.width, view.data[0]));
        }

        fn failed(&mut self, reason: &str) {
            self.0.lock().unwrap().failed = Some(reason.to_owned());
        }
    }

    /// Frames of 2x1 pixels whose first byte counts the grabs; fails at
    /// `fail_at` when given.
    struct Fake {
        count: u8,
        fail_at: Option<u8>,
        widths: HashMap<String, u32>,
    }

    impl Grabber for Fake {
        fn grab(&mut self, target: &Target, _stop: &StopFlag) -> Result<RgbaFrame, CaptureError> {
            self.count += 1;
            if self.fail_at == Some(self.count) {
                return Err(CaptureError::Stream("gone".to_owned()));
            }
            let width = self.widths[&target.connector];
            Ok(RgbaFrame {
                width,
                height: 1,
                id: FrameId {
                    sequence: u64::from(self.count),
                    captured_at_ns: 0,
                },
                pixels: [self.count, 0, 0, 255].repeat(width as usize),
            })
        }
    }

    struct Factory(Option<u8>);

    impl GrabberFactory for Factory {
        fn open(&self) -> Result<Box<dyn Grabber>, CaptureError> {
            Ok(Box::new(Fake {
                count: 0,
                fail_at: self.0,
                widths: HashMap::from([("A-1".to_owned(), 2), ("B-1".to_owned(), 3)]),
            }))
        }
    }

    struct Refuses;

    impl GrabberFactory for Refuses {
        fn open(&self) -> Result<Box<dyn Grabber>, CaptureError> {
            Err(CaptureError::Unavailable("not authorized".to_owned()))
        }
    }

    fn nodes(bus: &LocalBus, connectors: &[&str]) -> Vec<u32> {
        let session = bus.create_session().unwrap();
        for connector in connectors {
            bus.record_monitor(&session, connector, CursorMode::Hidden)
                .unwrap();
        }
        let mut nodes = Vec::new();
        while let Some(added) = bus.next_stream(Instant::now()).unwrap() {
            nodes.push(added.node);
        }
        nodes
    }

    fn wait_for(seen: &Arc<Mutex<Seen>>, done: impl Fn(&Seen) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&seen.lock().unwrap()) {
            assert!(Instant::now() < deadline, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_interval_follows_the_rate_mutter_would_deliver() {
        assert_eq!(poll_interval(0), Duration::from_secs(1) / POLL_CEILING_FPS);
        // ask_for(15) is 16: Mutter delivers 15 for it, and so does this.
        let fifteen = poll_interval(crate::recorder::ask_for(15));
        assert!(
            (fifteen.as_secs_f64() - 1.0 / 15.0).abs() < 0.002,
            "{fifteen:?}"
        );
        // Never faster than the ceiling, whatever is asked.
        assert_eq!(
            poll_interval(1000),
            Duration::from_secs(1) / POLL_CEILING_FPS
        );
    }

    #[test]
    fn every_monitor_is_polled_under_its_stream_number() {
        let active = Arc::new(AtomicUsize::new(0));
        let (bus, source) = LocalBus::pair(Factory(None), Arc::clone(&active));
        let nodes = nodes(&bus, &["A-1", "B-1"]);
        assert_eq!(nodes.len(), 2);
        let seen = Arc::new(Mutex::new(Seen::default()));
        let generation = source
            .start(&nodes, 0, Box::new(Sink(Arc::clone(&seen))))
            .unwrap();
        wait_for(&seen, |seen| seen.frames.len() >= 4);
        assert_eq!(active.load(Ordering::SeqCst), 1);
        source.stop(generation);
        let frames = seen.lock().unwrap().frames.clone();
        assert_eq!(&frames[..4], &[(0, 2, 1), (1, 3, 2), (0, 2, 3), (1, 3, 4)]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::SeqCst) != 0 {
            assert!(Instant::now() < deadline, "the thread did not end");
            thread::sleep(Duration::from_millis(5));
        }
        let count = seen.lock().unwrap().frames.len();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            seen.lock().unwrap().frames.len(),
            count,
            "frames after the stop"
        );
        assert!(seen.lock().unwrap().failed.is_none());
    }

    #[test]
    fn the_rate_is_held() {
        let (bus, source) = LocalBus::pair(Factory(None), Arc::default());
        let nodes = nodes(&bus, &["A-1"]);
        let seen = Arc::new(Mutex::new(Seen::default()));
        let started = Instant::now();
        let generation = source
            .start(&nodes, 10, Box::new(Sink(Arc::clone(&seen))))
            .unwrap();
        thread::sleep(Duration::from_millis(550));
        source.stop(generation);
        let count = seen.lock().unwrap().frames.len();
        // About one every 104 ms: the first at once, then 5 more.
        assert!(
            (5..=7).contains(&count),
            "{count} frames in {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_failure_is_reported_once_and_ends_the_polling() {
        let active = Arc::new(AtomicUsize::new(0));
        let (bus, source) = LocalBus::pair(Factory(Some(3)), Arc::clone(&active));
        let nodes = nodes(&bus, &["A-1"]);
        let seen = Arc::new(Mutex::new(Seen::default()));
        source
            .start(&nodes, 0, Box::new(Sink(Arc::clone(&seen))))
            .unwrap();
        wait_for(&seen, |seen| seen.failed.is_some());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.frames.len(), 2);
        assert_eq!(seen.failed.as_deref(), Some("A-1: the stream failed: gone"));
        drop(seen);
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::SeqCst) != 0 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_refused_grabber_fails_the_start() {
        let (bus, source) = LocalBus::pair(Refuses, Arc::default());
        let nodes = nodes(&bus, &["A-1"]);
        let error = source
            .start(&nodes, 0, Box::new(Sink(Arc::default())))
            .unwrap_err();
        assert!(error.to_string().contains("not authorized"), "{error}");
    }

    #[test]
    fn an_unknown_node_fails_the_start() {
        let (_bus, source) = LocalBus::pair(Factory(None), Arc::default());
        assert!(
            source
                .start(&[77], 0, Box::new(Sink(Arc::default())))
                .is_err()
        );
    }

    #[test]
    fn a_stale_stop_leaves_a_newer_start_running() {
        let (bus, source) = LocalBus::pair(Factory(None), Arc::default());
        let nodes = nodes(&bus, &["A-1"]);
        let old = source
            .start(&nodes, 0, Box::new(Sink(Arc::default())))
            .unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let new = source
            .start(&nodes, 0, Box::new(Sink(Arc::clone(&seen))))
            .unwrap();
        assert_ne!(old, new);
        source.stop(old);
        let before = seen.lock().unwrap().frames.len();
        wait_for(&seen, |seen| seen.frames.len() > before + 2);
        source.stop(new);
    }

    #[test]
    fn the_desktops_poll_with_their_own_backend() {
        assert_eq!(PolledKind::for_desktop(DesktopKind::Gnome), None);
        assert_eq!(PolledKind::for_desktop(DesktopKind::Unknown), None);
        assert_eq!(
            PolledKind::for_desktop(DesktopKind::Kde).map(PolledKind::backend_name),
            Some("linux.kwin.screenshot2")
        );
        assert_eq!(
            PolledKind::for_desktop(DesktopKind::Xfce),
            Some(PolledKind::X11)
        );
    }
}
