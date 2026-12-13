use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use pcbridge_core::{
    ErrorBody, Frame, PROTOCOL_MAJOR, PROTOCOL_MINOR, ProtocolError, RequestHeader, ResponseHeader,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::accessibility::requests::{
    AccessibilityActParams, AccessibilityDumpParams, AccessibilityGrant, AccessibilityGrantParams,
    AccessibilityRead, AccessibilitySetTextParams, DUMP_DEADLINE_MS, DUMP_DEADLINE_MS_MAX,
    DumpRegistry, FocusParams, MAX_DUMP_NODES, accessibility_error_body, action_target,
};
use crate::input::requests::{
    KeyboardActionParams, KeyboardGrantParams, POINTER_STEP, PointerButtonParams,
    PointerClickParams, PointerDragParams, PointerEnsureParams, PointerGrantParams,
    PointerMoveParams, PointerScrollParams, RelativeGrantParams, RelativeMoveParams,
    parse_pointer_params, parse_relative_params,
};
#[cfg(feature = "test-harness")]
use crate::lifecycle::LeaseFailure;
use crate::lifecycle::{FailClosed, Lifecycle, LifecycleFailure};
use crate::platform::linux::accessibility::action;
use crate::platform::linux::accessibility::bus::AtspiBus;
#[cfg(feature = "test-harness")]
use crate::platform::linux::accessibility::fixture::FixtureTree;
use crate::platform::linux::accessibility::{
    self, AccessibilityError, DumpRecord, DumpRequest, NodeRecord, Tree,
};
use crate::platform::linux::capture::{
    CaptureError, HYPRLAND_BACKEND, KWIN_BACKEND, MUTTER_BACKEND, NativeCapture,
    NativeCaptureError, X11_BACKEND,
};
use crate::platform::linux::clipboard::{self, Clipboard, ClipboardError, Dialect, SystemPrograms};
use crate::platform::linux::desktop::DesktopKind;
#[cfg(feature = "test-harness")]
use crate::platform::linux::desktop_state::DeterministicDesktopState;
use crate::platform::linux::display::DisplayReader;
use crate::platform::linux::display::DisplaySnapshot;
use crate::platform::linux::input::{
    DEFAULT_CLICK_HOLD, DEVICE_SETTLE, EvdevKeyboardDevice, EvdevPointerDevice,
    EvdevRelativeDevice, KeyboardError, KeyboardService, MAX_CLICK_HOLD_MS, NativeKeyboard,
    NativePointer, NativeRelativePointer, PointerConfig, PointerError, PointerGeometry,
    PointerService, RelativeService, SystemClock, SystemPointerClock,
};
#[cfg(feature = "test-harness")]
use crate::platform::linux::input::{
    Keyboard, KeyboardDevice, KeyboardEvent, Pointer, PointerDevice, PointerEvent, Relative,
    RelativeDevice, RelativeEvent,
};
use crate::platform::linux::polled::{self, PolledKind};
use crate::platform::linux::readiness;
use crate::platform::linux::session::{
    CaptureSession, CursorMode, OpenOutcome, SessionFailure, SessionHandle,
};
use crate::platform::linux::x11::{WindowInfo, X11};
use crate::recorder::record_requests::{
    BufferClipParams, RecordFrameParams, RecordStartParams, record_frame_reply, record_gone,
    record_status_json, recording_files, recording_limit, recording_running,
};
use crate::recorder::requests::{
    BufferFrameParams, BufferGrantParams, BufferIndexParams, BufferOpenParams, BufferReadParams,
    frame_gone, frame_reply, index_reply, monitors_json, not_open, status_json,
};

use crate::recorder::{
    BufferError, BufferMonitor, BufferRequest, BufferService, BufferStatus, EndReason, LayoutWatch,
    RecordingRequest, RecordingService, RecordingStartError, ScreenBuffer, ScreenRecorder, Track,
    ask_for, clip_to_files, read_picture, recordings_root,
};

#[derive(Debug)]
pub enum BackendMode {
    Production {
        instance_id: String,
    },
    #[cfg(feature = "test-harness")]
    DeterministicTest,
}

impl BackendMode {
    #[must_use]
    pub fn production() -> Self {
        Self::Production {
            instance_id: format!("native-{}", std::process::id()),
        }
    }

    #[cfg(feature = "test-harness")]
    #[must_use]
    pub const fn deterministic_test() -> Self {
        Self::DeterministicTest
    }

    fn instance_id(&self) -> &str {
        match self {
            Self::Production { instance_id } => instance_id,
            #[cfg(feature = "test-harness")]
            Self::DeterministicTest => "test-native-instance",
        }
    }

    fn platform(&self) -> &str {
        match self {
            Self::Production { .. } => std::env::consts::OS,
            #[cfg(feature = "test-harness")]
            Self::DeterministicTest => "test",
        }
    }

    fn features(&self) -> Vec<&'static str> {
        match self {
            Self::Production { .. } => {
                let mut features = vec![
                    "display.snapshot",
                    "capture.on_demand",
                    "capture.session_open",
                    "input.keyboard",
                    "input.pointer",
                    "input.pointer_relative",
                    "clipboard",
                    "accessibility.read",
                    "accessibility.action",
                    "accessibility.focus_hint",
                    "window.focused",
                    "window.activate",
                ];
                // The screen history and recordings: a stream on GNOME,
                // polled frames on KDE Plasma, Hyprland and X11 (V5). The
                // host asks only a helper that offers them.
                if records_screen(DesktopKind::detect()) {
                    features.insert(3, "capture.buffer");
                    features.insert(4, "capture.record");
                }
                features
            }
            #[cfg(feature = "test-harness")]
            Self::DeterministicTest => vec![
                "test.fixture",
                "test.lease",
                "capture.buffer",
                "capture.record",
                "input.keyboard",
                "input.pointer",
                "input.pointer_relative",
                "clipboard",
                "accessibility.read",
                "accessibility.action",
                "accessibility.focus_hint",
            ],
        }
    }

    fn capabilities(&self) -> Value {
        match self {
            // Probed on every request, and cheaply: a bus name owner and a
            // socket, never a session. This used to be a fixed `supported`,
            // true even where capture could not work.
            Self::Production { .. } => {
                let [read, windows, act] =
                    readiness::accessibility(&readiness::accessibility_bus_owned());
                let kind = DesktopKind::detect();
                let (paste, copy) = if kind.is_x11() {
                    ("xclip", "xclip")
                } else {
                    ("wl-paste", "wl-copy")
                };
                let (backend, capture) = match kind {
                    DesktopKind::Cinnamon | DesktopKind::Xfce => (
                        X11_BACKEND,
                        readiness::capture_monitor_x11(&readiness::probe_x11()),
                    ),
                    DesktopKind::Kde => (
                        KWIN_BACKEND,
                        readiness::capture_monitor_kwin(&readiness::probe_kwin()),
                    ),
                    DesktopKind::Gnome => (
                        MUTTER_BACKEND,
                        readiness::capture_monitor(&readiness::probe()),
                    ),
                    DesktopKind::Hyprland => (
                        HYPRLAND_BACKEND,
                        readiness::capture_monitor_hyprland(
                            &super::platform::linux::image_copy::ImageCopy::probe()
                                .map_err(|error| error.to_string()),
                        ),
                    ),
                    DesktopKind::Unknown => (
                        "unavailable",
                        json!({
                            "name": "capture.monitor",
                            "status": "unavailable",
                            "permission_scope": "os.capture",
                            "reason_code": "BACKEND_UNAVAILABLE",
                            "reason": "the desktop capture backend is not ready",
                        }),
                    ),
                };
                json!({
                    "backend": backend,
                    "capabilities": [
                        capture,
                        readiness::input_keyboard(),
                        readiness::input_pointer(),
                        readiness::input_pointer_relative(),
                        readiness::clipboard("clipboard.read", paste),
                        readiness::clipboard("clipboard.write", copy),
                        read,
                        windows,
                        act,
                    ],
                })
            }
            #[cfg(feature = "test-harness")]
            Self::DeterministicTest => json!({
                "backend": "test.fake",
                "capabilities": [
                    {
                        "name": "capture.monitor",
                        "status": "unavailable",
                        "reason": "deterministic protocol fixture",
                    }
                ],
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseConnection {
    Shutdown,
    IncompatibleProtocol,
}

#[derive(Debug)]
pub struct DispatchOutcome {
    pub response: ResponseHeader,
    pub binary: Vec<u8>,
    pub close: Option<CloseConnection>,
}

struct KeyboardFailClosed(Weak<dyn KeyboardService>);

impl FailClosed for KeyboardFailClosed {
    fn close_fail_closed(&self, reason: LifecycleFailure) {
        if let Some(keyboard) = self.0.upgrade() {
            keyboard.close_fail_closed(reason);
        }
    }
}

struct PointerFailClosed(Weak<dyn PointerService>);

impl FailClosed for PointerFailClosed {
    fn close_fail_closed(&self, reason: LifecycleFailure) {
        if let Some(pointer) = self.0.upgrade() {
            pointer.close_fail_closed(reason);
        }
    }
}

/// Without this a revoke would leave a live injection device open, which is
/// the whole point of the lifecycle.
struct RelativeFailClosed(Weak<dyn RelativeService>);

impl FailClosed for RelativeFailClosed {
    fn close_fail_closed(&self, reason: LifecycleFailure) {
        if let Some(relative) = self.0.upgrade() {
            relative.close_fail_closed(reason);
        }
    }
}

#[cfg(feature = "test-harness")]
#[derive(Debug)]
struct NullKeyboardDevice;

#[cfg(feature = "test-harness")]
impl KeyboardDevice for NullKeyboardDevice {
    fn emit(&mut self, _events: &[KeyboardEvent]) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(feature = "test-harness")]
#[derive(Debug)]
struct NullPointerDevice;

#[cfg(feature = "test-harness")]
impl PointerDevice for NullPointerDevice {
    fn emit(&mut self, _events: &[PointerEvent]) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(feature = "test-harness")]
#[derive(Debug)]
struct NullRelativeDevice;

#[cfg(feature = "test-harness")]
impl RelativeDevice for NullRelativeDevice {
    fn emit(&mut self, _events: &[RelativeEvent]) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum KeyAction {
    Key,
    Down,
    Up,
}

enum KeyboardSetupError {
    HoldChanged,
    Device(std::io::Error),
}

enum PointerRequestError {
    Lifecycle(LifecycleFailure),
    DisplayChanged,
    DisplayUnknown(String),
    SettingsChanged,
    Geometry(PointerError),
    Device(std::io::Error),
}

/// Where accessibility reads come from: the session's bus, or in the test
/// harness a fixture desktop and never the user's applications.
#[derive(Debug)]
enum AccessibilitySource {
    Bus(AtspiBus),
    #[cfg(feature = "test-harness")]
    Fixture(Box<FixtureTree>),
}

impl AccessibilitySource {
    fn tree(&self) -> &dyn Tree {
        match self {
            Self::Bus(bus) => bus,
            #[cfg(feature = "test-harness")]
            Self::Fixture(fixture) => fixture.as_ref(),
        }
    }
}

#[derive(Debug)]
pub struct Dispatcher {
    mode: BackendMode,
    initialized: bool,
    negotiated_minor: Option<u16>,
    lifecycle: Option<Lifecycle>,
    /// Built on the first `display.snapshot`, never by this field at startup.
    /// Task 3.1 measured one baseline session-bus connection from desktop-state
    /// monitoring and exactly one additional connection for this reader.
    display: Option<DisplayReader>,
    /// Session and PipeWire loop, both created only by the first real capture.
    capture: Option<NativeCapture>,
    /// The screen history: a Mutter session and PipeWire loop of its own,
    /// created by the first `capture.buffer_open` and registered with the
    /// lifecycle, which ends it fail-closed.
    buffer: Option<Arc<dyn BufferService>>,
    /// Recordings on disk: a Mutter session and PipeWire loop of their own,
    /// created by the first `capture.record_start` and registered with the
    /// lifecycle, which ends a running one fail-closed.
    recorder: Option<Arc<dyn RecordingService>>,
    /// Mutter's `MonitorsChanged`, watched from the first history or
    /// recording on: any change ends both (`recorder/layout.rs`). Polled
    /// elsewhere, while a polling thread runs.
    layout: Option<Arc<LayoutWatch>>,
    /// The polling threads of the history and of a recording that run, on
    /// the desktops whose frames are polled; the layout watch reads it.
    polling: Arc<std::sync::atomic::AtomicUsize>,
    /// Created only by the first explicit native keyboard request. Capability
    /// probes never open `/dev/uinput`.
    keyboard: Option<(u64, Arc<dyn KeyboardService>)>,
    /// Created only by an explicit pointer request. The topology id and
    /// geometry are replaced together when the display layout changes.
    pointer: Option<(String, PointerConfig, Arc<dyn PointerService>)>,
    /// The SECOND, relative device. Keyed on nothing: it has no ABS range, so
    /// a monitor hotplug cannot invalidate it, and `PointerConfig` describes
    /// an interpolated absolute path that means nothing here.
    relative: Option<Arc<dyn RelativeService>>,
    /// Connected by the first accessibility request, never at startup.
    accessibility: Option<AccessibilitySource>,
    /// What the dumps listed, for the actions that name them.
    accessibility_dumps: DumpRegistry,
    /// The X11 connection for window requests and the clipboard clear,
    /// opened by the first of them (Cinnamon and XFCE only).
    x11: Option<X11>,
    state_dir: Option<PathBuf>,
    /// The layout test mode reports as live, for the screen history.
    #[cfg(feature = "test-harness")]
    test_topology: String,
}

impl Dispatcher {
    #[must_use]
    pub fn new(mode: BackendMode) -> Self {
        Self {
            mode,
            initialized: false,
            negotiated_minor: None,
            lifecycle: None,
            display: None,
            capture: None,
            buffer: None,
            recorder: None,
            layout: None,
            polling: Arc::default(),
            keyboard: None,
            pointer: None,
            relative: None,
            accessibility: None,
            accessibility_dumps: DumpRegistry::default(),
            x11: None,
            state_dir: None,
            #[cfg(feature = "test-harness")]
            test_topology: crate::recorder::fixture::TOPOLOGY.to_owned(),
        }
    }

    pub fn dispatch(&mut self, frame: Frame) -> Result<DispatchOutcome, ProtocolError> {
        let request = RequestHeader::from_value(frame.header)?;
        if request.id.is_empty() {
            return Err(ProtocolError::InvalidRequest);
        }
        if request.method.is_empty() {
            return Err(ProtocolError::InvalidRequest);
        }
        if request.binary_len != frame.binary.len() as u64 {
            return Err(ProtocolError::BinaryLengthMismatch {
                declared: request.binary_len,
                actual: frame.binary.len(),
            });
        }

        if request.protocol.major != PROTOCOL_MAJOR {
            return Ok(self.error(
                request.id,
                "UNSUPPORTED_PROTOCOL",
                format!(
                    "protocol major {} is unsupported; server major is {PROTOCOL_MAJOR}",
                    request.protocol.major
                ),
                Some(CloseConnection::IncompatibleProtocol),
            ));
        }

        if request.method == "initialize" {
            return Ok(self.initialize(request));
        }

        if !self.initialized {
            return Ok(self.error(
                request.id,
                "NOT_INITIALIZED",
                "initialize must be the first request",
                None,
            ));
        }

        if request.protocol.minor != self.negotiated_minor.unwrap_or(PROTOCOL_MINOR) {
            return Ok(self.error(
                request.id,
                "UNSUPPORTED_PROTOCOL_MINOR",
                "request minor version does not match the negotiated version",
                None,
            ));
        }

        // Two requests carry bytes: clipboard content and the text for a
        // field. Neither fits, and neither must be put, in a JSON header.
        if !frame.binary.is_empty()
            && request.method != "clipboard.write"
            && request.method != "accessibility.set_text"
        {
            return Ok(self.error(
                request.id,
                "UNEXPECTED_BINARY",
                "control methods do not accept a binary payload",
                None,
            ));
        }

        let outcome = match request.method.as_str() {
            "ping" => self.success(request.id, ping_result(request.params), None),
            "capabilities" => self.success(request.id, self.mode.capabilities(), None),
            "display.snapshot" => self.display_snapshot(request.id),
            "capture.frame" => self.capture_frame(request.id, request.params),
            "capture.session_open" => self.capture_session_open(request.id, request.params),
            "capture.buffer_open" => self.buffer_open(request.id, request.params),
            "capture.buffer_status" => self.buffer_status(request.id, request.params),
            "capture.buffer_index" => self.buffer_index(request.id, request.params),
            "capture.buffer_frame" => self.buffer_frame(request.id, request.params),
            "capture.buffer_close" => self.buffer_close(request.id),
            "capture.buffer_clip" => self.buffer_clip(request.id, request.params),
            "capture.record_start" => self.record_start(request.id, request.params),
            "capture.record_status" => self.record_status(request.id),
            "capture.record_stop" => self.record_stop(request.id),
            "capture.record_frame" => self.record_frame(request.id, request.params),
            "input.keyboard.ensure" => self.keyboard_ensure(request.id, request.params),
            "input.keyboard.key" => {
                self.keyboard_action(request.id, request.params, KeyAction::Key)
            }
            "input.keyboard.key_down" => {
                self.keyboard_action(request.id, request.params, KeyAction::Down)
            }
            "input.keyboard.key_up" => {
                self.keyboard_action(request.id, request.params, KeyAction::Up)
            }
            "input.keyboard.held" => self.keyboard_held(request.id),
            "input.keyboard.release_all" => self.keyboard_release_all(request.id),
            "input.keyboard.take_auto_released" => self.keyboard_take_auto_released(request.id),
            "input.pointer.ensure" => self.pointer_ensure(request.id, request.params),
            "input.pointer.move" => self.pointer_move(request.id, request.params),
            "input.pointer.move_by" => self.pointer_move_by(request.id, request.params),
            "input.pointer.click" => self.pointer_click(request.id, request.params),
            "input.pointer.drag" => self.pointer_drag(request.id, request.params),
            "input.pointer.scroll" => self.pointer_scroll(request.id, request.params),
            "input.pointer.mouse_down" => self.pointer_button(request.id, request.params, true),
            "input.pointer.mouse_up" => self.pointer_button(request.id, request.params, false),
            "input.pointer.held" => self.pointer_held(request.id),
            "input.pointer.release_all" => self.pointer_release_all(request.id),
            "input.pointer.take_auto_released" => self.pointer_take_auto_released(request.id),
            "input.pointer.position" => self.pointer_position(request.id),
            "clipboard.read" => self.clipboard_read(request.id, request.params),
            "clipboard.write" => self.clipboard_write(request.id, request.params, frame.binary),
            "clipboard.clear" => self.clipboard_clear(request.id, request.params),
            "accessibility.dump" => self.accessibility_dump(request.id, request.params),
            "accessibility.windows" => {
                self.accessibility_read(request.id, request.params, &|tree, hint| {
                    accessibility::windows_hinted(tree, hint)
                })
            }
            "accessibility.focused" => {
                self.accessibility_read(request.id, request.params, &|tree, hint| {
                    accessibility::focused_hinted(tree, hint)
                })
            }
            "window.focused" => self.window_focused(request.id, request.params),
            "window.activate" => self.window_activate(request.id, request.params),
            "accessibility.act" => self.accessibility_act(request.id, request.params),
            "accessibility.set_text" => {
                self.accessibility_set_text(request.id, request.params, frame.binary)
            }
            #[cfg(feature = "test-harness")]
            "test.accessibility_desktop" => {
                self.test_accessibility_desktop(request.id, request.params)
            }
            #[cfg(feature = "test-harness")]
            "test.accessibility_performed" => self.test_accessibility_performed(request.id),
            #[cfg(feature = "test-harness")]
            "test.buffer_layout" => match request.params.get("topology_id").and_then(Value::as_str)
            {
                Some(topology) if !topology.is_empty() => {
                    self.test_topology = topology.to_owned();
                    self.success(request.id, json!({"topology_id": topology}), None)
                }
                _ => self.error(
                    request.id,
                    "INVALID_PARAMS",
                    "topology_id must be nonempty",
                    None,
                ),
            },
            #[cfg(feature = "test-harness")]
            "test.layout_changed" => match self.layout_watch() {
                Ok(watch) => {
                    watch.notify();
                    self.success(request.id, json!({"changes": watch.changes()}), None)
                }
                Err(error) => self.typed_error(request.id, error),
            },
            "cancel" => match parse_cancel(request.params) {
                Ok(target_id) => self.success(
                    request.id,
                    json!({"target_id": target_id, "canceled": false}),
                    None,
                ),
                Err(message) => self.error(request.id, "INVALID_PARAMS", message, None),
            },
            "shutdown" => {
                self.close_recording();
                self.close_buffer();
                self.close_keyboard();
                self.close_pointer();
                self.close_relative();
                self.success(
                    request.id,
                    json!({"shutdown": true}),
                    Some(CloseConnection::Shutdown),
                )
            }
            #[cfg(feature = "test-harness")]
            "test.hold_resource" => match self.lifecycle.as_ref() {
                Some(lifecycle) => match lifecycle.open_test_resource() {
                    Ok(()) => self.success(request.id, json!({"open": true}), None),
                    Err(failure) => self.lease_error(request.id, failure),
                },
                None => self.lease_error(request.id, LeaseFailure::GrantRequired),
            },
            #[cfg(feature = "test-harness")]
            "test.resource_status" => self.success(
                request.id,
                json!({
                    "open": self.lifecycle
                        .as_ref()
                        .is_some_and(Lifecycle::test_resource_is_open),
                }),
                None,
            ),
            _ => self.error(
                request.id,
                "UNKNOWN_METHOD",
                format!("method '{}' is not available", request.method),
                None,
            ),
        };
        Ok(outcome)
    }

    fn initialize(&mut self, request: RequestHeader) -> DispatchOutcome {
        if self.initialized {
            return self.error(
                request.id,
                "ALREADY_INITIALIZED",
                "initialize may only be called once",
                None,
            );
        }
        if request.binary_len != 0 {
            return self.error(
                request.id,
                "UNEXPECTED_BINARY",
                "initialize does not accept a binary payload",
                None,
            );
        }

        let params = match serde_json::from_value::<InitializeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    request.id,
                    "INVALID_PARAMS",
                    format!("invalid initialize parameters: {error}"),
                    None,
                );
            }
        };
        if params.client_version.is_empty() {
            return self.error(
                request.id,
                "INVALID_PARAMS",
                "client_version must be nonempty",
                None,
            );
        }
        if !Path::new(&params.state_dir).is_absolute()
            || !Path::new(&params.runtime_dir).is_absolute()
        {
            return self.error(
                request.id,
                "INVALID_PARAMS",
                "state_dir and runtime_dir must be absolute paths",
                None,
            );
        }
        if !params.supported_minor.contains(&PROTOCOL_MINOR) {
            return self.error(
                request.id,
                "UNSUPPORTED_PROTOCOL",
                "client and server have no shared protocol minor version",
                Some(CloseConnection::IncompatibleProtocol),
            );
        }

        let lifecycle = match &self.mode {
            BackendMode::Production { .. } => Lifecycle::start(Path::new(&params.state_dir)),
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => Lifecycle::start_with_provider(
                Path::new(&params.state_dir),
                Arc::new(DeterministicDesktopState),
            ),
        };
        let lifecycle = match lifecycle {
            Ok(lifecycle) => lifecycle,
            Err(_) => {
                return self.error(
                    request.id,
                    "BACKEND_UNAVAILABLE",
                    "native lease watchdog could not start",
                    None,
                );
            }
        };
        let lease_bound = lifecycle.lease_bound();
        self.lifecycle = Some(lifecycle);
        self.state_dir = Some(PathBuf::from(&params.state_dir));
        self.initialized = true;
        self.negotiated_minor = Some(PROTOCOL_MINOR);
        self.success(
            request.id,
            json!({
                "instance_id": self.mode.instance_id(),
                "native_version": crate::build_info::VERSION,
                "build_id": crate::build_info::build_id(),
                "platform": self.mode.platform(),
                "features": self.mode.features(),
                "lease_bound": lease_bound,
            }),
            None,
        )
    }

    /// Read-only display metadata: no pixels, no grant, no device. Mirrors the
    /// host's `screen_info`, which is likewise outside the desktop grant.
    fn display_snapshot(&mut self, id: String) -> DispatchOutcome {
        match self.current_display_snapshot() {
            Ok(snapshot) => {
                let (width, height) = pcbridge_core::display::canvas_size(&snapshot.monitors);
                let monitors: Vec<Value> = snapshot
                    .monitors
                    .iter()
                    .map(|monitor| {
                        json!({
                            "index": monitor.index,
                            "connector": monitor.connector,
                            "x": monitor.x,
                            "y": monitor.y,
                            "width": monitor.width,
                            "height": monitor.height,
                            "scale": monitor.scale,
                            "pixel_ratio": monitor.pixel_ratio(),
                            "primary": monitor.primary,
                            "primary_is_focus": monitor.primary_is_focus,
                            "name": monitor.name,
                            "transform": monitor.transform,
                            "serial": monitor.serial,
                        })
                    })
                    .collect();
                self.success(
                    id,
                    json!({
                        "topology_id": snapshot.topology_id,
                        "canvas": [width, height],
                        "monitors": monitors,
                    }),
                    None,
                )
            }
            Err(err) => self.error(id, "DISPLAY_MAPPING_UNKNOWN", err.to_string(), None),
        }
    }

    fn current_display_snapshot(&mut self) -> Result<DisplaySnapshot, String> {
        if self.display.is_none() {
            self.display = Some(
                DisplayReader::connect()
                    .map_err(|error| format!("display config unavailable: {error}"))?,
            );
        }
        let reader = self
            .display
            .as_ref()
            .expect("display reader was just constructed");
        if DesktopKind::detect() == DesktopKind::Hyprland {
            // Request metadata and pointer mapping must use the same fresh
            // topology as the grant's presentation coverage validation.
            reader.invalidate();
        }
        reader.snapshot().map_err(|error| error.to_string())
    }

    fn success(
        &self,
        id: String,
        result: Value,
        close: Option<CloseConnection>,
    ) -> DispatchOutcome {
        DispatchOutcome {
            response: ResponseHeader::success(id, result),
            binary: Vec::new(),
            close,
        }
    }

    fn success_binary(&self, id: String, result: Value, binary: Vec<u8>) -> DispatchOutcome {
        DispatchOutcome {
            response: ResponseHeader::success_with_binary(id, result, binary.len() as u64),
            binary,
            close: None,
        }
    }

    fn error(
        &self,
        id: String,
        code: &str,
        message: impl Into<String>,
        close: Option<CloseConnection>,
    ) -> DispatchOutcome {
        DispatchOutcome {
            response: ResponseHeader::error(id, ErrorBody::protocol(code, message)),
            binary: Vec::new(),
            close,
        }
    }

    fn typed_error(&self, id: String, error: ErrorBody) -> DispatchOutcome {
        DispatchOutcome {
            response: ResponseHeader::error(id, error),
            binary: Vec::new(),
            close: None,
        }
    }

    #[cfg(feature = "test-harness")]
    fn lease_error(&self, id: String, failure: LeaseFailure) -> DispatchOutcome {
        DispatchOutcome {
            response: ResponseHeader::error(
                id,
                ErrorBody {
                    code: failure.code().to_owned(),
                    message: "desktop grant is unavailable or revoked".to_owned(),
                    retryable: true,
                    category: "safety".to_owned(),
                },
            ),
            binary: Vec::new(),
            close: None,
        }
    }

    fn capture_frame(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match serde_json::from_value::<CaptureFrameParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid capture parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }

        match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => {
                let frame = pcbridge_core::frame::RgbaFrame {
                    width: 2,
                    height: 1,
                    id: pcbridge_core::frame::FrameId {
                        sequence: 42,
                        captured_at_ns: 4242,
                    },
                    pixels: vec![0x11, 0x22, 0x33, 0xFF, 0xAA, 0xBB, 0xCC, 0xFF],
                };
                match frame.to_png() {
                    Ok(png) => self.success_binary(
                        id,
                        json!({
                            "display_id": params.display_id,
                            "topology_id": params.topology_id,
                            "session_id": params.session_id,
                            "frame_sequence": frame.id.sequence,
                            "frame_timestamp_ns": frame.id.captured_at_ns,
                            "frame_identity_source": "test_fixture",
                            "pixel_size": [frame.width, frame.height],
                            "desktop_rect": [0, 0, frame.width, frame.height],
                            "stale_frames": 0,
                            "include_pointer": params.include_pointer,
                            "revoke_epoch": params.revoke_epoch,
                            "backend": "test.fake",
                            "mime_type": "image/png",
                        }),
                        png,
                    ),
                    Err(error) => self.error(id, "CAPTURE_FAILED", error.to_string(), None),
                }
            }
            BackendMode::Production { .. } => self.capture_frame_production(id, params),
        }
    }

    fn capture_frame_production(
        &mut self,
        id: String,
        params: CaptureFrameParams,
    ) -> DispatchOutcome {
        let Some((scheme, connector)) = params.display_id.split_once(':') else {
            return self.error(
                id,
                "INVALID_PARAMS",
                "production display_id must be '<scheme>:<connector>' (mutter or kwin)",
                None,
            );
        };
        let (scheme, connector) = (scheme.to_owned(), connector.to_owned());
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        if !lifecycle.matches_token(&params.grant_id, params.revoke_epoch) {
            return self.typed_error(
                id,
                ErrorBody {
                    code: "REVOKED".to_owned(),
                    message: "capture request does not match the bound desktop grant".to_owned(),
                    retryable: false,
                    category: "safety".to_owned(),
                },
            );
        }

        let snapshot = match self.current_display_snapshot() {
            Ok(snapshot) => snapshot,
            Err(message) => {
                return self.typed_error(
                    id,
                    ErrorBody {
                        code: "DISPLAY_MAPPING_UNKNOWN".to_owned(),
                        message,
                        retryable: true,
                        category: "capture".to_owned(),
                    },
                );
            }
        };
        if self.capture.is_none() {
            let lifecycle = self
                .lifecycle
                .as_ref()
                .expect("initialized dispatcher has a lifecycle");
            match NativeCapture::connect(lifecycle) {
                Ok(capture) => self.capture = Some(capture),
                Err(error) => return self.native_capture_error(id, error),
            }
        }
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let capture = self
            .capture
            .as_ref()
            .expect("capture resources were just constructed");
        // A scheme names the compositor that produced the id; an id from the
        // other one cannot be read correctly here.
        if scheme != capture.display_scheme() {
            return self.error(
                id,
                "INVALID_PARAMS",
                format!(
                    "display_id scheme '{scheme}' does not match this session's '{}'",
                    capture.display_scheme()
                ),
                None,
            );
        }
        let backend = capture.backend_name();
        match capture.capture(
            &snapshot,
            &params.topology_id,
            &connector,
            params.include_pointer,
            std::time::Duration::from_millis(params.timeout_ms),
            lifecycle,
        ) {
            Ok(captured) => {
                let image = captured.image;
                self.success_binary(
                    id,
                    json!({
                        "display_id": params.display_id,
                        "topology_id": params.topology_id,
                        "session_id": params.session_id,
                        "frame_sequence": image.id.sequence,
                        "frame_timestamp_ns": image.id.captured_at_ns,
                        "frame_identity_source": image.identity_source.as_str(),
                        "pixel_size": [image.width, image.height],
                        "desktop_rect": [
                            captured.x,
                            captured.y,
                            captured.expected_width,
                            captured.expected_height,
                        ],
                        "stale_frames": image.stale_frames,
                        "include_pointer": params.include_pointer,
                        "revoke_epoch": params.revoke_epoch,
                        "wait_ms": image.waited.as_secs_f64() * 1000.0,
                        "encode_ms": image.encoded_in.as_secs_f64() * 1000.0,
                        "backend": backend,
                        "mime_type": "image/png",
                    }),
                    image.png,
                )
            }
            Err(error) => self.native_capture_error(id, error),
        }
    }

    fn capture_session_open(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match serde_json::from_value::<SessionOpenParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid session parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }

        match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => self.success(
                id,
                json!({
                    "session_id": params.session_id,
                    "topology_id": params.topology_id,
                    "outcome": "opened",
                    "monitors": ["TEST-1"],
                    "include_pointer": params.include_pointer,
                    "backend": "test.fake",
                }),
                None,
            ),
            BackendMode::Production { .. } => self.capture_session_open_production(id, params),
        }
    }

    /// Open the share without reading a frame (Task 4.3).
    ///
    /// `desktop_unlock` reaches this, so GNOME's sharing indicator appears with
    /// the grant, when the Python path has always shown it. The grant, layout
    /// and session rules are the ones `capture.frame` uses, because both go
    /// through `NativeCapture::open_session`.
    fn capture_session_open_production(
        &mut self,
        id: String,
        params: SessionOpenParams,
    ) -> DispatchOutcome {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        if !lifecycle.matches_token(&params.grant_id, params.revoke_epoch) {
            return self.typed_error(
                id,
                ErrorBody {
                    code: "REVOKED".to_owned(),
                    message: "session request does not match the bound desktop grant".to_owned(),
                    retryable: false,
                    category: "safety".to_owned(),
                },
            );
        }

        let snapshot = match self.current_display_snapshot() {
            Ok(snapshot) => snapshot,
            Err(message) => {
                return self.typed_error(
                    id,
                    ErrorBody {
                        code: "DISPLAY_MAPPING_UNKNOWN".to_owned(),
                        message,
                        retryable: true,
                        category: "capture".to_owned(),
                    },
                );
            }
        };
        if self.capture.is_none() {
            let lifecycle = self
                .lifecycle
                .as_ref()
                .expect("initialized dispatcher has a lifecycle");
            match NativeCapture::connect(lifecycle) {
                Ok(capture) => self.capture = Some(capture),
                Err(error) => return self.native_capture_error(id, error),
            }
        }
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let capture = self
            .capture
            .as_ref()
            .expect("capture resources were just constructed");
        let backend = capture.backend_name();
        match capture.open_session(
            &snapshot,
            &params.topology_id,
            params.include_pointer,
            lifecycle,
        ) {
            Ok(outcome) => {
                let outcome = match outcome {
                    OpenOutcome::Opened => "opened",
                    OpenOutcome::Reused => "reused",
                    OpenOutcome::Recreated => "recreated",
                    OpenOutcome::NotNeeded => "not_needed",
                };
                let monitors: Vec<&str> = snapshot
                    .monitors
                    .iter()
                    .map(|monitor| monitor.connector.as_str())
                    .collect();
                self.success(
                    id,
                    json!({
                        "session_id": params.session_id,
                        "topology_id": params.topology_id,
                        "outcome": outcome,
                        "monitors": monitors,
                        "include_pointer": params.include_pointer,
                        "backend": backend,
                    }),
                    None,
                )
            }
            Err(error) => self.native_capture_error(id, error),
        }
    }

    // ---------------------------------------------------- screen history

    fn parse<T: DeserializeOwned>(params: Value) -> Result<T, String> {
        serde_json::from_value::<T>(params)
            .map_err(|error| format!("invalid screen history parameters: {error}"))
    }

    /// The grant named, still valid, the screen unlocked: asked before a
    /// history is touched and again before what it holds leaves the helper.
    fn buffer_grant(&self, grant: &BufferGrantParams) -> Result<(), ErrorBody> {
        self.validate_grant(&grant.grant_id, grant.revoke_epoch)
            .map_err(|failure| ErrorBody {
                code: failure.code().to_owned(),
                message: "the desktop grant or session is not usable".to_owned(),
                retryable: failure != LifecycleFailure::Revoked,
                category: "safety".to_owned(),
            })
    }

    /// The watch on layout changes, started with the first history or
    /// recording; each of them registers to be ended by any change.
    fn layout_watch(&mut self) -> Result<Arc<LayoutWatch>, ErrorBody> {
        if let Some(watch) = &self.layout {
            return Ok(Arc::clone(watch));
        }
        let watch = match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => LayoutWatch::manual(),
            BackendMode::Production { .. } => {
                let kind = DesktopKind::detect();
                let unwatched = |error: String| ErrorBody {
                    code: "BACKEND_UNAVAILABLE".to_owned(),
                    message: format!("display layout changes cannot be watched: {error}"),
                    retryable: true,
                    category: "capability".to_owned(),
                };
                if kind == DesktopKind::Gnome {
                    LayoutWatch::mutter().map_err(|error| unwatched(error.to_string()))?
                } else if PolledKind::for_desktop(kind).is_some() {
                    LayoutWatch::polling(
                        polled::read_topology,
                        Arc::clone(&self.polling),
                        LAYOUT_POLL,
                    )
                    .map_err(|error| unwatched(error.to_string()))?
                } else {
                    return Err(not_recorded());
                }
            }
        };
        let watch = Arc::new(watch);
        self.layout = Some(Arc::clone(&watch));
        Ok(watch)
    }

    /// The monitors of the layout the host named.
    fn buffer_monitors(&mut self, topology_id: &str) -> Result<Vec<BufferMonitor>, ErrorBody> {
        match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => {
                use crate::recorder::fixture::{CONNECTOR, HEIGHT, WIDTH};
                if topology_id != self.test_topology {
                    return Err(ErrorBody {
                        code: "DISPLAY_CHANGED".to_owned(),
                        message: "the display layout changed before the screen history opened"
                            .to_owned(),
                        retryable: true,
                        category: "capture".to_owned(),
                    });
                }
                Ok(vec![BufferMonitor {
                    index: 1,
                    connector: CONNECTOR.to_owned(),
                    x: 0,
                    y: 0,
                    width: WIDTH,
                    height: HEIGHT,
                    glow_depth: 0,
                }])
            }
            BackendMode::Production { .. } => {
                if !records_screen(DesktopKind::detect()) {
                    return Err(not_recorded());
                }
                let snapshot = self
                    .current_display_snapshot()
                    .map_err(|message| ErrorBody {
                        code: "DISPLAY_MAPPING_UNKNOWN".to_owned(),
                        message,
                        retryable: true,
                        category: "capture".to_owned(),
                    })?;
                if snapshot.topology_id != topology_id {
                    return Err(ErrorBody {
                        code: "DISPLAY_CHANGED".to_owned(),
                        message: "the display layout changed before the screen history opened"
                            .to_owned(),
                        retryable: true,
                        category: "capture".to_owned(),
                    });
                }
                Ok(snapshot.monitors.iter().map(BufferMonitor::new).collect())
            }
        }
    }

    /// The history, created on first use.
    fn screen_buffer(&mut self) -> Result<Arc<dyn BufferService>, ErrorBody> {
        if let Some(buffer) = &self.buffer {
            return Ok(Arc::clone(buffer));
        }
        let unavailable = |message: String| ErrorBody {
            code: "BACKEND_UNAVAILABLE".to_owned(),
            message,
            retryable: true,
            category: "capability".to_owned(),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let buffer: Arc<dyn BufferService> = match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => {
                use crate::recorder::fixture::{FixtureBus, FixtureSource};
                let buffer = Arc::new(ScreenBuffer::new(
                    SessionHandle::new(CaptureSession::new(FixtureBus::default())),
                    FixtureSource::default(),
                ));
                lifecycle.register_fail_closed(Arc::clone(&buffer) as Arc<dyn FailClosed>);
                buffer
            }
            BackendMode::Production { .. } => {
                use crate::platform::linux::continuous::PipeWireContinuous;
                use crate::platform::linux::session::MutterScreenCast;
                let kind = DesktopKind::detect();
                if let Some(polled_kind) = PolledKind::for_desktop(kind) {
                    let (bus, source) = polled::LocalBus::pair(
                        polled::DesktopGrabbers(polled_kind),
                        Arc::clone(&self.polling),
                    );
                    let buffer = Arc::new(ScreenBuffer::new(
                        SessionHandle::new(CaptureSession::new(bus)),
                        source,
                    ));
                    lifecycle.register_fail_closed(Arc::clone(&buffer) as Arc<dyn FailClosed>);
                    buffer
                } else if kind == DesktopKind::Gnome {
                    let bus = MutterScreenCast::connect().map_err(|error| {
                        unavailable(format!("Mutter ScreenCast unavailable: {error}"))
                    })?;
                    let source = PipeWireContinuous::new()
                        .map_err(|error| unavailable(error.to_string()))?;
                    let buffer = Arc::new(ScreenBuffer::new(
                        SessionHandle::new(CaptureSession::new(bus)),
                        source,
                    ));
                    lifecycle.register_fail_closed(Arc::clone(&buffer) as Arc<dyn FailClosed>);
                    buffer
                } else {
                    return Err(not_recorded());
                }
            }
        };
        let watch = self.layout_watch()?;
        let weak = Arc::downgrade(&buffer);
        watch.register(move || {
            if let Some(buffer) = weak.upgrade() {
                buffer.close_because(EndReason::Layout);
            }
        });
        self.buffer = Some(Arc::clone(&buffer));
        Ok(buffer)
    }

    fn buffer_open(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<BufferOpenParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_grant(&params.grant) {
            return self.typed_error(id, error);
        }
        let watch = match self.layout_watch() {
            Ok(watch) => watch,
            Err(error) => return self.typed_error(id, error),
        };
        let changes = watch.changes();
        let monitors = match self.buffer_monitors(&params.topology_id) {
            Ok(monitors) => monitors,
            Err(error) => return self.typed_error(id, error),
        };
        let buffer = match self.screen_buffer() {
            Ok(buffer) => buffer,
            Err(error) => return self.typed_error(id, error),
        };
        let request = BufferRequest {
            monitors,
            topology_id: params.topology_id.clone(),
            cursor: CursorMode::embedded(params.include_pointer),
            fps: params.fps,
            limits: pcbridge_core::recording::HistoryLimits {
                seconds: params.seconds,
                bytes: usize::try_from(params.max_bytes).unwrap_or(usize::MAX),
            },
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let opened = buffer.open(&request, lifecycle);
        if opened.is_ok() && watch.changes() != changes {
            // The layout changed while it opened, before it could hear it.
            buffer.close_because(EndReason::Layout);
            return self.typed_error(id, layout_moved());
        }
        match opened {
            Ok(outcome) => self.success(
                id,
                json!({
                    "outcome": match outcome {
                        OpenOutcome::Opened => "opened",
                        OpenOutcome::Reused => "reused",
                        OpenOutcome::Recreated => "recreated",
                        OpenOutcome::NotNeeded => "not_needed",
                    },
                    "seconds": params.seconds,
                    "fps": params.fps,
                    "asked_fps": ask_for(params.fps),
                    "max_bytes": params.max_bytes,
                    "include_pointer": params.include_pointer,
                    "monitors": monitors_json(&request.monitors),
                    "backend": self.recording_backend(),
                }),
                None,
            ),
            Err(BufferError::Session(error)) => {
                self.native_capture_error(id, NativeCaptureError::Session(error))
            }
            Err(BufferError::Capture(error)) => {
                self.native_capture_error(id, NativeCaptureError::Capture(error))
            }
        }
    }

    /// The layout the helper sees now. Test mode: the one
    /// `test.buffer_layout` set, `v1|test` until then.
    fn live_topology(&mut self) -> Result<String, ErrorBody> {
        match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => Ok(self.test_topology.clone()),
            BackendMode::Production { .. } => self
                .current_display_snapshot()
                .map(|snapshot| snapshot.topology_id)
                .map_err(|message| ErrorBody {
                    code: "DISPLAY_MAPPING_UNKNOWN".to_owned(),
                    message,
                    retryable: true,
                    category: "capture".to_owned(),
                }),
        }
    }

    /// Every read converts to global coordinates with the monitors the
    /// history opened with. When the live layout is another one, those are
    /// wrong: the history ends (`DISPLAY_CHANGED`), the host opens a new one.
    /// A reader that names another layout than the live one is refused.
    fn buffer_layout(&mut self, requested: &str) -> Result<(), ErrorBody> {
        let live = self.live_topology()?;
        if let Some(buffer) = &self.buffer {
            let stale = buffer
                .status()
                .is_some_and(|status| status.end.is_none() && status.request.topology_id != live);
            if stale {
                buffer.close_because(EndReason::Layout);
            }
        }
        if requested != live {
            return Err(ErrorBody {
                code: "DISPLAY_CHANGED".to_owned(),
                message: "the display layout is not the one the request names".to_owned(),
                retryable: true,
                category: "capture".to_owned(),
            });
        }
        Ok(())
    }

    /// The checks every read starts with, in order: parameters, grant,
    /// layout.
    fn buffer_read(&mut self, read: &BufferReadParams) -> Result<(), ErrorBody> {
        self.buffer_grant(&read.grant)?;
        self.buffer_layout(&read.topology_id)
    }

    fn buffer_status(&mut self, id: String, params: Value) -> DispatchOutcome {
        let read = match Self::parse::<BufferReadParams>(params) {
            Ok(read) => read,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = read.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_read(&read) {
            return self.typed_error(id, error);
        }
        let status = self.buffer.as_ref().and_then(|buffer| buffer.status());
        self.success(id, status_json(status.as_ref()), None)
    }

    /// A running history, or the reason there is none.
    fn running_buffer(&self) -> Result<(Arc<dyn BufferService>, BufferStatus), ErrorBody> {
        let status = self.buffer.as_ref().and_then(|buffer| buffer.status());
        match (&self.buffer, status) {
            (Some(buffer), Some(status)) if status.end.is_none() => {
                Ok((Arc::clone(buffer), status))
            }
            (_, status) => Err(not_open(status.as_ref())),
        }
    }

    fn buffer_index(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<BufferIndexParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_read(&params.read) {
            return self.typed_error(id, error);
        }
        let (_, status) = match self.running_buffer() {
            Ok(running) => running,
            Err(error) => return self.typed_error(id, error),
        };
        let (result, lines) = index_reply(&status, params.after, params.limit);
        if let Err(error) = self.buffer_grant(&params.read.grant) {
            return self.typed_error(id, error);
        }
        self.success_binary(id, result, lines)
    }

    fn buffer_frame(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<BufferFrameParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.read.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_read(&params.read) {
            return self.typed_error(id, error);
        }
        let (buffer, status) = match self.running_buffer() {
            Ok(running) => running,
            Err(error) => return self.typed_error(id, error),
        };
        let Some(picture) = buffer.picture(params.number) else {
            return self.typed_error(id, frame_gone(params.number));
        };
        let (result, png) = match frame_reply(&status, &picture) {
            Ok(reply) => reply,
            Err(error) => return self.typed_error(id, error),
        };
        // Decoding takes time; a revoke in between keeps the pixels here.
        if let Err(error) = self.buffer_grant(&params.read.grant) {
            return self.typed_error(id, error);
        }
        self.success_binary(id, result, png)
    }

    /// Needs no grant: letting go is always allowed.
    fn buffer_close(&mut self, id: String) -> DispatchOutcome {
        let closed = self.buffer.as_ref().is_some_and(|buffer| buffer.close());
        self.success(id, json!({"closed": closed}), None)
    }

    fn close_buffer(&mut self) {
        if let Some(buffer) = &self.buffer {
            buffer.close();
        }
    }

    /// The helper stops: a running recording ends with `HELPER_STOPPED`, its
    /// files complete before the answer goes out.
    fn close_recording(&mut self) {
        if let Some(recorder) = &self.recorder {
            recorder.stop_because(EndReason::HelperStopped);
        }
    }

    /// The recorder, created on first use.
    fn screen_recorder(&mut self) -> Result<Arc<dyn RecordingService>, ErrorBody> {
        if let Some(recorder) = &self.recorder {
            return Ok(Arc::clone(recorder));
        }
        let unavailable = |message: String| ErrorBody {
            code: "BACKEND_UNAVAILABLE".to_owned(),
            message,
            retryable: true,
            category: "capability".to_owned(),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let recorder: Arc<dyn RecordingService> = match &self.mode {
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => {
                use crate::recorder::fixture::{FixtureBus, FixtureSource};
                let recorder = Arc::new(ScreenRecorder::new(
                    SessionHandle::new(CaptureSession::new(FixtureBus::default())),
                    FixtureSource::default(),
                ));
                lifecycle.register_fail_closed(Arc::clone(&recorder) as Arc<dyn FailClosed>);
                recorder
            }
            BackendMode::Production { .. } => {
                use crate::platform::linux::continuous::PipeWireContinuous;
                use crate::platform::linux::session::MutterScreenCast;
                let kind = DesktopKind::detect();
                if let Some(polled_kind) = PolledKind::for_desktop(kind) {
                    let (bus, source) = polled::LocalBus::pair(
                        polled::DesktopGrabbers(polled_kind),
                        Arc::clone(&self.polling),
                    );
                    let recorder = Arc::new(ScreenRecorder::new(
                        SessionHandle::new(CaptureSession::new(bus)),
                        source,
                    ));
                    lifecycle.register_fail_closed(Arc::clone(&recorder) as Arc<dyn FailClosed>);
                    recorder
                } else if kind == DesktopKind::Gnome {
                    let bus = MutterScreenCast::connect().map_err(|error| {
                        unavailable(format!("Mutter ScreenCast unavailable: {error}"))
                    })?;
                    let source = PipeWireContinuous::new()
                        .map_err(|error| unavailable(error.to_string()))?;
                    let recorder = Arc::new(ScreenRecorder::new(
                        SessionHandle::new(CaptureSession::new(bus)),
                        source,
                    ));
                    lifecycle.register_fail_closed(Arc::clone(&recorder) as Arc<dyn FailClosed>);
                    recorder
                } else {
                    return Err(not_recorded());
                }
            }
        };
        let watch = self.layout_watch()?;
        let weak = Arc::downgrade(&recorder);
        watch.register(move || {
            if let Some(recorder) = weak.upgrade() {
                recorder.end_because(EndReason::Layout);
            }
        });
        self.recorder = Some(Arc::clone(&recorder));
        Ok(recorder)
    }

    /// The backend a history or recording reports: the stream on GNOME, the
    /// polled call elsewhere.
    fn recording_backend(&self) -> &'static str {
        match &self.mode {
            BackendMode::Production { .. } => PolledKind::for_desktop(DesktopKind::detect())
                .map_or(MUTTER_BACKEND, PolledKind::backend_name),
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => "test.fake",
        }
    }

    fn state_dir_or_error(&self) -> Result<PathBuf, ErrorBody> {
        self.state_dir.clone().ok_or_else(|| ErrorBody {
            code: "BACKEND_UNAVAILABLE".to_owned(),
            message: "the helper was given no state directory".to_owned(),
            retryable: false,
            category: "capability".to_owned(),
        })
    }

    fn record_start(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<RecordStartParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_grant(&params.grant) {
            return self.typed_error(id, error);
        }
        let watch = match self.layout_watch() {
            Ok(watch) => watch,
            Err(error) => return self.typed_error(id, error),
        };
        let changes = watch.changes();
        let monitors = match self.buffer_monitors(&params.topology_id) {
            Ok(monitors) => monitors,
            Err(error) => return self.typed_error(id, error),
        };
        let tracks: Vec<Track> = if let Some(region) = params.region {
            match monitors
                .iter()
                .find_map(|monitor| Track::region(monitor, region))
            {
                Some(track) => vec![track],
                None => {
                    return self.error(
                        id,
                        "INVALID_PARAMS",
                        "region must lie wholly inside one monitor",
                        None,
                    );
                }
            }
        } else if let Some(wanted) = &params.monitors {
            let mut tracks = Vec::new();
            for index in wanted {
                match monitors.iter().find(|monitor| monitor.index == *index) {
                    Some(monitor)
                        if !tracks
                            .iter()
                            .any(|track: &Track| track.monitor.index == *index) =>
                    {
                        tracks.push(Track::whole(monitor));
                    }
                    Some(_) => {}
                    None => {
                        return self.error(
                            id,
                            "INVALID_PARAMS",
                            format!("monitor {index} is not in the layout"),
                            None,
                        );
                    }
                }
            }
            tracks
        } else {
            monitors.iter().map(Track::whole).collect()
        };
        let state_dir = match self.state_dir_or_error() {
            Ok(state_dir) => state_dir,
            Err(error) => return self.typed_error(id, error),
        };
        let recorder = match self.screen_recorder() {
            Ok(recorder) => recorder,
            Err(error) => return self.typed_error(id, error),
        };
        let request = RecordingRequest {
            tracks,
            topology_id: params.topology_id.clone(),
            cursor: CursorMode::embedded(params.include_pointer),
            fps: params.fps,
            limits: params.space.limits(params.max_seconds, params.duration),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        let started = recorder.start(&request, &state_dir, lifecycle);
        if started.is_ok() && watch.changes() != changes {
            // The layout changed while it started, before it could hear it:
            // it ends at once, and what it wrote says why.
            recorder.end_because(EndReason::Layout);
        }
        match started {
            Ok(files) => self.success(
                id,
                json!({
                    "id": files.id,
                    "dir": files.dir,
                    "fps": request.fps,
                    "asked_fps": request.asked_fps(),
                    "max_seconds": request.limits.max_seconds,
                    "duration_s": request.limits.duration.then_some(request.limits.max_seconds),
                    "max_bytes": request.limits.max_bytes,
                    "include_pointer": params.include_pointer,
                    "tracks": request
                        .tracks
                        .iter()
                        .enumerate()
                        .map(|(at, track)| track.json(at))
                        .collect::<Vec<_>>(),
                    "backend": self.recording_backend(),
                }),
                None,
            ),
            Err(RecordingStartError::Running(running)) => {
                self.typed_error(id, recording_running(&running))
            }
            Err(RecordingStartError::Files(message)) => {
                self.typed_error(id, recording_files(message))
            }
            Err(RecordingStartError::Limit(message)) => {
                self.typed_error(id, recording_limit(message))
            }
            Err(RecordingStartError::Capture(BufferError::Session(error))) => {
                self.native_capture_error(id, NativeCaptureError::Session(error))
            }
            Err(RecordingStartError::Capture(BufferError::Capture(error))) => {
                self.native_capture_error(id, NativeCaptureError::Capture(error))
            }
        }
    }

    /// Needs no grant: it shows no pixels.
    fn record_status(&mut self, id: String) -> DispatchOutcome {
        // The host may read the index next: it shows what is counted here.
        if let Some(recorder) = &self.recorder {
            recorder.flush();
        }
        let status = self
            .recorder
            .as_ref()
            .and_then(|recorder| recorder.status());
        self.success(id, record_status_json(status.as_ref()), None)
    }

    /// Needs no grant: stopping is always allowed. Answers once the files
    /// are complete (a few seconds at most).
    fn record_stop(&mut self, id: String) -> DispatchOutcome {
        let stopped = self
            .recorder
            .as_ref()
            .is_some_and(|recorder| recorder.stop_because(EndReason::Requested));
        let status = self
            .recorder
            .as_ref()
            .and_then(|recorder| recorder.status());
        let mut answer = record_status_json(status.as_ref());
        answer["stopped"] = json!(stopped);
        self.success(id, answer, None)
    }

    fn record_frame(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<RecordFrameParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_grant(&params.grant) {
            return self.typed_error(id, error);
        }
        let state_dir = match self.state_dir_or_error() {
            Ok(state_dir) => state_dir,
            Err(error) => return self.typed_error(id, error),
        };
        let dir = state_dir.join("recordings").join(&params.id);
        if let Some(recorder) = &self.recorder {
            recorder.flush();
        }
        let found = match read_picture(&dir, params.number) {
            Ok(found) => found,
            Err(error) => {
                return self.typed_error(
                    id,
                    record_gone(format!("recording {} cannot be read: {error}", params.id)),
                );
            }
        };
        let Some((line, picture)) = found else {
            return self.typed_error(
                id,
                record_gone(format!(
                    "frame {} is not in recording {}",
                    params.number, params.id
                )),
            );
        };
        let (result, png) = match record_frame_reply(&dir, &line, &picture) {
            Ok(reply) => reply,
            Err(error) => return self.typed_error(id, error),
        };
        // Decoding takes time; a revoke in between keeps the pixels here.
        if let Err(error) = self.buffer_grant(&params.grant) {
            return self.typed_error(id, error);
        }
        self.success_binary(id, result, png)
    }

    fn buffer_clip(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match Self::parse::<BufferClipParams>(params) {
            Ok(params) => params,
            Err(message) => return self.error(id, "INVALID_PARAMS", message, None),
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(error) = self.buffer_read(&params.read) {
            return self.typed_error(id, error);
        }
        let (buffer, status) = match self.running_buffer() {
            Ok(running) => running,
            Err(error) => return self.typed_error(id, error),
        };
        let state_dir = match self.state_dir_or_error() {
            Ok(state_dir) => state_dir,
            Err(error) => return self.typed_error(id, error),
        };
        let now = pcbridge_core::recording::FrameTime {
            monotonic_ns: crate::recorder::monotonic_ns(),
            wall_ms: crate::recorder::wall_ms(),
        };
        let frames = buffer.clip(params.seconds).unwrap_or_default();
        if frames.iter().all(|frame| frame.before) {
            return self.typed_error(
                id,
                record_gone("the screen history holds no frame yet".to_owned()),
            );
        }
        if let Err(error) = recordings_root(&state_dir) {
            return self.typed_error(id, recording_files(error.to_string()));
        }
        let limits = params.space.limits(params.seconds, true);
        match clip_to_files(&state_dir, &status, &frames, params.seconds, limits, now) {
            Ok((files, count, bytes)) => self.success(
                id,
                json!({
                    "id": files.id,
                    "dir": files.dir,
                    "seconds": params.seconds,
                    "frames": frames.iter().filter(|frame| !frame.before).count(),
                    "written": count,
                    "bytes": bytes,
                    "monitors": monitors_json(&status.request.monitors),
                }),
                None,
            ),
            Err(RecordingStartError::Limit(message)) => {
                self.typed_error(id, recording_limit(message))
            }
            Err(error) => self.typed_error(id, recording_files(error.to_string())),
        }
    }

    fn keyboard_ensure(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match serde_json::from_value::<KeyboardGrantParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid keyboard parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(failure) = self.validate_keyboard_grant(&params) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match self.ensure_keyboard(params.hold_max_seconds) {
            Ok((keyboard, waited_seconds)) => {
                // Device creation includes a 1.2 s compositor settle. The
                // grant can be revoked during that wait, so validate again
                // before reporting the keyboard as ready.
                if let Err(failure) = self.validate_keyboard_grant(&params) {
                    self.close_keyboard();
                    return self.keyboard_lifecycle_error(id, failure);
                }
                self.success(
                    id,
                    json!({
                        "already": waited_seconds == 0.0,
                        "waited_seconds": waited_seconds,
                        "held": keyboard.held(),
                        "backend": "linux.uinput.native",
                    }),
                    None,
                )
            }
            Err(error) => self.keyboard_setup_error(id, error),
        }
    }

    fn keyboard_action(&mut self, id: String, params: Value, action: KeyAction) -> DispatchOutcome {
        let params = match serde_json::from_value::<KeyboardActionParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid keyboard parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(failure) = self.validate_keyboard_grant(&params.grant) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        let keyboard = match self.ensure_keyboard(params.grant.hold_max_seconds) {
            Ok((keyboard, _)) => keyboard,
            Err(error) => return self.keyboard_setup_error(id, error),
        };
        // The first request may spend DEVICE_SETTLE constructing the device.
        // Recheck after that wait so a revoke cannot be followed by a key.
        if let Err(failure) = self.validate_keyboard_grant(&params.grant) {
            self.close_keyboard();
            return self.keyboard_lifecycle_error(id, failure);
        }
        let result = match action {
            KeyAction::Key => keyboard.key(&params.combo),
            KeyAction::Down => keyboard.key_down(&params.combo),
            KeyAction::Up => keyboard.key_up(&params.combo),
        };
        match result {
            Ok(()) => self.success(
                id,
                json!({
                    "held": keyboard.held(),
                    "backend": "linux.uinput.native",
                }),
                None,
            ),
            Err(error) => self.keyboard_operation_error(id, error),
        }
    }

    fn keyboard_held(&self, id: String) -> DispatchOutcome {
        self.success(
            id,
            json!({
                "held": self
                    .keyboard
                    .as_ref()
                    .map_or_else(Vec::new, |(_, keyboard)| keyboard.held()),
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    fn keyboard_release_all(&self, id: String) -> DispatchOutcome {
        let Some((_, keyboard)) = self.keyboard.as_ref() else {
            return self.success(
                id,
                json!({"released": [], "backend": "linux.uinput.native"}),
                None,
            );
        };
        match keyboard.release_all() {
            Ok(released) => self.success(
                id,
                json!({"released": released, "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.keyboard_operation_error(id, error),
        }
    }

    fn keyboard_take_auto_released(&self, id: String) -> DispatchOutcome {
        self.success(
            id,
            json!({
                "released": self.keyboard.as_ref().map_or_else(
                    Vec::new,
                    |(_, keyboard)| keyboard.take_auto_released(),
                ),
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    /// The programs a clipboard request runs.
    ///
    /// The test harness never reaches the user's clipboard: it runs only the
    /// programs a test names, and refuses when none are named.
    fn clipboard(&self) -> Result<Clipboard<SystemPrograms>, ErrorBody> {
        match &self.mode {
            BackendMode::Production { .. } => Ok(if DesktopKind::detect().is_x11() {
                Clipboard::xclip(SystemPrograms::xclip("xclip", clipboard::PROGRAM_TIMEOUT))
            } else {
                Clipboard::new(SystemPrograms::default())
            }),
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => {
                match (
                    std::env::var_os("PCBRIDGE_TEST_WL_PASTE"),
                    std::env::var_os("PCBRIDGE_TEST_WL_COPY"),
                ) {
                    (Some(paste), Some(copy)) => Ok(Clipboard::new(SystemPrograms::with_programs(
                        paste,
                        copy,
                        clipboard::PROGRAM_TIMEOUT,
                    ))),
                    _ => Err(ErrorBody {
                        code: "UNSUPPORTED".to_owned(),
                        message: "the test harness has no clipboard programs".to_owned(),
                        retryable: false,
                        category: "capability".to_owned(),
                    }),
                }
            }
        }
    }

    fn clipboard_grant<T: DeserializeOwned + ClipboardGrant>(
        &self,
        id: &str,
        params: Value,
    ) -> Result<(T, Clipboard<SystemPrograms>), Box<DispatchOutcome>> {
        let params = serde_json::from_value::<T>(params).map_err(|error| {
            Box::new(self.error(
                id.to_owned(),
                "INVALID_PARAMS",
                format!("invalid clipboard parameters: {error}"),
                None,
            ))
        })?;
        params.validate().map_err(|message| {
            Box::new(self.error(id.to_owned(), "INVALID_PARAMS", message, None))
        })?;
        self.validate_grant_token(params.grant_id(), params.revoke_epoch())
            .map_err(|failure| Box::new(self.keyboard_lifecycle_error(id.to_owned(), failure)))?;
        let clipboard = self
            .clipboard()
            .map_err(|error| Box::new(self.typed_error(id.to_owned(), error)))?;
        Ok((params, clipboard))
    }

    /// The first offered type and its bytes, as the response's binary payload.
    fn clipboard_read(&self, id: String, params: Value) -> DispatchOutcome {
        let (params, clipboard) = match self.clipboard_grant::<ClipboardGrantParams>(&id, params) {
            Ok(ready) => ready,
            Err(outcome) => return *outcome,
        };
        let saved = clipboard.save();
        // Reading can take up to the program timeout. A revoke in that window
        // must not be answered with the user's clipboard.
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match saved {
            Ok(Some(saved)) => self.success_binary(
                id,
                json!({"empty": false, "mime": saved.mime, "backend": clipboard_backend(clipboard.dialect())}),
                saved.data,
            ),
            Ok(None) => self.success(
                id,
                json!({"empty": true, "mime": null, "backend": clipboard_backend(clipboard.dialect())}),
                None,
            ),
            Err(error) => self.clipboard_error(id, error),
        }
    }

    fn clipboard_write(&self, id: String, params: Value, data: Vec<u8>) -> DispatchOutcome {
        let (params, clipboard) = match self.clipboard_grant::<ClipboardWriteParams>(&id, params) {
            Ok(ready) => ready,
            Err(outcome) => return *outcome,
        };
        match clipboard.put(&params.mime, &data) {
            Ok(()) => self.success(
                id,
                json!({"written": data.len(), "backend": clipboard_backend(clipboard.dialect())}),
                None,
            ),
            Err(error) => self.clipboard_error(id, error),
        }
    }

    fn clipboard_clear(&mut self, id: String, params: Value) -> DispatchOutcome {
        let (_params, clipboard) = match self.clipboard_grant::<ClipboardGrantParams>(&id, params) {
            Ok(ready) => ready,
            Err(outcome) => return *outcome,
        };
        if clipboard.dialect() == Dialect::Xclip {
            let cleared = self
                .x11_connection()
                .and_then(|x11| x11.clear_clipboard().map_err(|error| error.to_string()));
            return match cleared {
                Ok(()) => self.success(
                    id,
                    json!({"cleared": true, "backend": clipboard_backend(Dialect::Xclip)}),
                    None,
                ),
                Err(message) => self.typed_error(
                    id,
                    ErrorBody {
                        code: "EXECUTION_UNKNOWN".to_owned(),
                        message: format!("the X clipboard could not be cleared: {message}"),
                        retryable: false,
                        category: "execution".to_owned(),
                    },
                ),
            };
        }
        match clipboard.clear() {
            Ok(()) => self.success(
                id,
                json!({"cleared": true, "backend": clipboard_backend(clipboard.dialect())}),
                None,
            ),
            Err(error) => self.clipboard_error(id, error),
        }
    }

    /// The X11 connection, opened on first use; an error outside X11.
    fn x11_connection(&mut self) -> Result<&X11, String> {
        if !matches!(self.mode, BackendMode::Production { .. }) || !DesktopKind::detect().is_x11() {
            return Err("window requests need an X11 desktop (Cinnamon or XFCE)".into());
        }
        if self.x11.is_none() {
            self.x11 = Some(X11::connect().map_err(|error| error.to_string())?);
        }
        Ok(self
            .x11
            .as_ref()
            .expect("the X11 connection was just opened"))
    }

    /// X11 only: the active window's process and title, for `focused`.
    fn x11_focus_hint(&mut self) -> Option<accessibility::FocusHint> {
        let x11 = self.x11_connection().ok()?;
        let active = x11.active_window().ok()??;
        let pid = x11.window_pid(active).ok()??;
        let title = x11
            .window_info(active)
            .map(|info| info.title)
            .unwrap_or_default();
        Some(accessibility::FocusHint {
            pid,
            title,
            apps: Vec::new(),
        })
    }

    fn window_unavailable(&self, id: String, message: String) -> DispatchOutcome {
        self.typed_error(
            id,
            ErrorBody {
                code: "BACKEND_UNAVAILABLE".to_owned(),
                message,
                retryable: true,
                category: "capability".to_owned(),
            },
        )
    }

    /// The focused window with its frame, under the grant: a title is
    /// screen content.
    fn window_focused(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match serde_json::from_value::<ClipboardGrantParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid window parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        let read = self.x11_connection().and_then(|x11| {
            let Some(active) = x11.active_window().map_err(|error| error.to_string())? else {
                return Ok(describe_window(None, None));
            };
            let window = x11.window_info(active).map_err(|error| error.to_string())?;
            let frame = x11.frame(active).ok();
            Ok(describe_window(Some(&window), frame))
        });
        match read {
            Ok(mut result) => {
                result["backend"] = json!("linux.x11.ewmh");
                self.success(id, result, None)
            }
            Err(message) => self.window_unavailable(id, message),
        }
    }

    /// Activate the one window `target` names (the KWin script's rules).
    fn window_activate(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match serde_json::from_value::<WindowActivateParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid window parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        let done = self.x11_connection().and_then(|x11| {
            let activation = x11
                .activate(&params.target)
                .map_err(|error| error.to_string())?;
            let mut result = describe_window(activation.active.as_ref(), None);
            result["activated"] = json!(activation.activated);
            result["ambiguous"] = json!(activation.ambiguous);
            result["backend"] = json!("linux.x11.ewmh");
            Ok(result)
        });
        match done {
            Ok(result) => self.success(id, result, None),
            Err(message) => self.window_unavailable(id, message),
        }
    }

    fn clipboard_error(&self, id: String, error: ClipboardError) -> DispatchOutcome {
        let (code, category, retryable) = match &error {
            ClipboardError::InvalidMime => {
                return self.error(id, "INVALID_PARAMS", error.to_string(), None);
            }
            ClipboardError::Missing { .. } => ("DEPENDENCY_MISSING", "capability", false),
            ClipboardError::Timeout { .. } => ("TIMEOUT", "execution", true),
            ClipboardError::Failed { .. } => ("EXECUTION_UNKNOWN", "execution", false),
            ClipboardError::TooLarge { .. } => ("UNSUPPORTED", "capability", false),
            ClipboardError::Io { .. } => ("BACKEND_UNAVAILABLE", "capability", true),
        };
        self.typed_error(
            id,
            ErrorBody {
                code: code.to_owned(),
                message: error.to_string(),
                retryable,
                category: category.to_owned(),
            },
        )
    }

    /// The tree an accessibility request reads, connected on first use.
    ///
    /// The harness never reaches the user's applications: it reads only the
    /// fixture desktop a test names, and refuses when none is named.
    fn accessibility_tree(&mut self) -> Result<&dyn Tree, ErrorBody> {
        if self.accessibility.is_none() {
            let source = match &self.mode {
                BackendMode::Production { .. } => AtspiBus::connect()
                    .map(AccessibilitySource::Bus)
                    .map_err(|error| accessibility_error_body(&error))?,
                #[cfg(feature = "test-harness")]
                BackendMode::DeterministicTest => {
                    let desktop = std::env::var("PCBRIDGE_TEST_A11Y_DESKTOP").unwrap_or_default();
                    AccessibilitySource::Fixture(Box::new(load_fixture_desktop(&desktop)?))
                }
            };
            self.accessibility = Some(source);
        }
        Ok(self
            .accessibility
            .as_ref()
            .expect("accessibility source was just set")
            .tree())
    }

    fn accessibility_grant<T: DeserializeOwned + AccessibilityGrant>(
        &self,
        id: &str,
        params: Value,
    ) -> Result<T, Box<DispatchOutcome>> {
        let params = serde_json::from_value::<T>(params).map_err(|error| {
            Box::new(self.error(
                id.to_owned(),
                "INVALID_PARAMS",
                format!("invalid accessibility parameters: {error}"),
                None,
            ))
        })?;
        validate_grant_id(params.grant_id()).map_err(|message| {
            Box::new(self.error(id.to_owned(), "INVALID_PARAMS", message, None))
        })?;
        self.validate_grant_token(params.grant_id(), params.revoke_epoch())
            .map_err(|failure| Box::new(self.keyboard_lifecycle_error(id.to_owned(), failure)))?;
        Ok(params)
    }

    /// Answer with what was read, unless the grant ended while reading:
    /// the tree names what is on screen, and a revoke in that window must
    /// not be answered with it.
    fn accessibility_reply(
        &self,
        id: String,
        grant: (&str, u64),
        read: Result<Value, AccessibilityError>,
    ) -> DispatchOutcome {
        if let Err(failure) = self.validate_grant_token(grant.0, grant.1) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match read {
            Ok(result) => self.success(id, result, None),
            Err(error) => self.typed_error(id, accessibility_error_body(&error)),
        }
    }

    fn accessibility_dump(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match self.accessibility_grant::<AccessibilityDumpParams>(&id, params) {
            Ok(params) => params,
            Err(outcome) => return *outcome,
        };
        let deadline_ms = match params.deadline_ms {
            0 => DUMP_DEADLINE_MS,
            value => value.min(DUMP_DEADLINE_MS_MAX),
        };
        let focus = self
            .x11_focus_hint()
            .or_else(|| params.focus.as_ref().map(FocusParams::hint));
        let request = DumpRequest {
            focus,
            target: match params.target.trim() {
                "" => "focused".to_owned(),
                target => target.to_owned(),
            },
            interactive_only: params.interactive_only,
            max_nodes: match params.max_nodes {
                0 => accessibility::DEFAULT_MAX_NODES,
                value => usize::try_from(value.min(MAX_DUMP_NODES))
                    .unwrap_or(accessibility::DEFAULT_MAX_NODES),
            },
            deadline: Some(std::time::Instant::now() + Duration::from_millis(deadline_ms)),
            deadline_seconds: deadline_ms.div_ceil(1000),
        };
        let read = match self.accessibility_tree() {
            Ok(tree) => accessibility::read_dump(tree, &request),
            Err(error) => return self.typed_error(id, error),
        };
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match read {
            Ok((mut dump, record)) => {
                let snapshot = self.accessibility_dumps.insert(record);
                dump["snapshot"] = Value::String(snapshot);
                self.success(id, dump, None)
            }
            Err(error) => self.typed_error(id, accessibility_error_body(&error)),
        }
    }

    /// The dumped node an action names, and the tree to act on. Nothing is
    /// read from the application yet.
    fn accessibility_target(
        &mut self,
        snapshot: &str,
        reference: &str,
    ) -> Result<(DumpRecord, NodeRecord), ErrorBody> {
        let found = self
            .accessibility_dumps
            .node(snapshot, reference)
            .map_err(|error| accessibility_error_body(&error))?;
        self.accessibility_tree()?;
        Ok(found)
    }

    fn connected_tree(&self) -> &dyn Tree {
        self.accessibility
            .as_ref()
            .expect("accessibility source is connected before an action")
            .tree()
    }

    /// Click: resolve, check the grant once more, then send the action once.
    fn accessibility_act(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match self.accessibility_grant::<AccessibilityActParams>(&id, params) {
            Ok(params) => params,
            Err(outcome) => return *outcome,
        };
        let (record, node) = match self.accessibility_target(&params.snapshot, &params.reference) {
            Ok(found) => found,
            Err(error) => return self.typed_error(id, error),
        };
        let target = action_target(&record, &node);
        let tree = self.connected_tree();
        let prepared = match action::prepare_act(tree, &target, &params.action) {
            Ok(prepared) => prepared,
            Err(error) => return self.typed_error(id, accessibility_error_body(&error)),
        };
        // Resolving reads the application and takes time; a grant that ended
        // meanwhile sends nothing.
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match action::perform_act(tree, prepared) {
            Ok(result) => self.success(id, result, None),
            Err(error) => self.typed_error(id, accessibility_error_body(&error)),
        }
    }

    /// Replace a field's text, the text itself in the binary payload so it
    /// never sits in a JSON header.
    fn accessibility_set_text(
        &mut self,
        id: String,
        params: Value,
        data: Vec<u8>,
    ) -> DispatchOutcome {
        let params = match self.accessibility_grant::<AccessibilitySetTextParams>(&id, params) {
            Ok(params) => params,
            Err(outcome) => return *outcome,
        };
        let Ok(text) = String::from_utf8(data) else {
            return self.error(id, "INVALID_PARAMS", "the text is not UTF-8", None);
        };
        let (record, node) = match self.accessibility_target(&params.snapshot, &params.reference) {
            Ok(found) => found,
            Err(error) => return self.typed_error(id, error),
        };
        let target = action_target(&record, &node);
        let tree = self.connected_tree();
        let prepared = match action::prepare_set_text(tree, &target) {
            Ok(prepared) => prepared,
            Err(error) => return self.typed_error(id, accessibility_error_body(&error)),
        };
        if let Err(failure) = self.validate_grant_token(&params.grant_id, params.revoke_epoch) {
            return self.keyboard_lifecycle_error(id, failure);
        }
        match action::perform_set_text(tree, prepared, &text, action::TEXT_SETTLE) {
            Ok(result) => self.success(id, result, None),
            Err(error) => self.typed_error(id, accessibility_error_body(&error)),
        }
    }

    fn accessibility_read(
        &mut self,
        id: String,
        params: Value,
        read: &AccessibilityRead,
    ) -> DispatchOutcome {
        let params = match self.accessibility_grant::<AccessibilityGrantParams>(&id, params) {
            Ok(params) => params,
            Err(outcome) => return *outcome,
        };
        let hint = self
            .x11_focus_hint()
            .or_else(|| params.focus.as_ref().map(FocusParams::hint));
        let result = match self.accessibility_tree() {
            Ok(tree) => read(tree, hint.as_ref()),
            Err(error) => return self.typed_error(id, error),
        };
        self.accessibility_reply(id, (&params.grant_id, params.revoke_epoch), result)
    }

    /// Harness only: what the fixture desktop saw take effect, and every
    /// text it holds now.
    #[cfg(feature = "test-harness")]
    fn test_accessibility_performed(&self, id: String) -> DispatchOutcome {
        match &self.accessibility {
            Some(AccessibilitySource::Fixture(tree)) => self.success(
                id,
                json!({
                    "performed": tree
                        .performed()
                        .into_iter()
                        .map(|(path, action)| json!([path, action]))
                        .collect::<Vec<_>>(),
                    "texts": tree.texts(),
                }),
                None,
            ),
            _ => self.error(id, "INVALID_PARAMS", "no fixture desktop is loaded", None),
        }
    }

    /// Harness only: read another fixture desktop from now on, the way an
    /// application changes its tree between a dump and an action.
    #[cfg(feature = "test-harness")]
    fn test_accessibility_desktop(&mut self, id: String, params: Value) -> DispatchOutcome {
        let desktop = params
            .get("desktop")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        match load_fixture_desktop(&desktop) {
            Ok(tree) => {
                self.accessibility = Some(AccessibilitySource::Fixture(Box::new(tree)));
                self.success(id, json!({"desktop": desktop}), None)
            }
            Err(error) => self.typed_error(id, error),
        }
    }

    fn validate_grant_token(
        &self,
        grant_id: &str,
        revoke_epoch: u64,
    ) -> Result<(), LifecycleFailure> {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        if !lifecycle.matches_token(grant_id, revoke_epoch) {
            return Err(LifecycleFailure::Revoked);
        }
        lifecycle.validate_now()
    }

    fn validate_keyboard_grant(
        &self,
        params: &KeyboardGrantParams,
    ) -> Result<(), LifecycleFailure> {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        if !lifecycle.matches_token(&params.grant_id, params.revoke_epoch) {
            return Err(LifecycleFailure::Revoked);
        }
        lifecycle.validate_now()
    }

    fn keyboard_lifecycle_error(&self, id: String, failure: LifecycleFailure) -> DispatchOutcome {
        self.typed_error(
            id,
            ErrorBody {
                code: failure.code().to_owned(),
                message: "the desktop grant or session is not usable".to_owned(),
                retryable: failure != LifecycleFailure::Revoked,
                category: "safety".to_owned(),
            },
        )
    }

    fn ensure_keyboard(
        &mut self,
        hold_max_seconds: u64,
    ) -> Result<(Arc<dyn KeyboardService>, f64), KeyboardSetupError> {
        if self
            .keyboard
            .as_ref()
            .is_some_and(|(_, keyboard)| keyboard.is_closed())
        {
            self.keyboard.take();
        }
        if let Some((configured, keyboard)) = self.keyboard.as_ref() {
            if *configured != hold_max_seconds {
                return Err(KeyboardSetupError::HoldChanged);
            }
            return Ok((Arc::clone(keyboard), 0.0));
        }

        let (keyboard, settle): (Arc<dyn KeyboardService>, Duration) = match &self.mode {
            BackendMode::Production { .. } => {
                let device = EvdevKeyboardDevice::create().map_err(KeyboardSetupError::Device)?;
                (
                    Arc::new(NativeKeyboard::new(
                        device,
                        SystemClock::default(),
                        Duration::from_secs(hold_max_seconds),
                    )),
                    DEVICE_SETTLE,
                )
            }
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => (
                Arc::new(Keyboard::new(
                    NullKeyboardDevice,
                    SystemClock::default(),
                    Duration::from_secs(hold_max_seconds),
                )),
                Duration::ZERO,
            ),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        lifecycle.register_fail_closed(Arc::new(KeyboardFailClosed(Arc::downgrade(&keyboard))));
        self.keyboard = Some((hold_max_seconds, Arc::clone(&keyboard)));
        // Register before waiting: a revoke during device settling reaches
        // this resource, and the caller revalidates before any key write.
        std::thread::sleep(settle);
        Ok((keyboard, settle.as_secs_f64()))
    }

    fn keyboard_setup_error(&self, id: String, error: KeyboardSetupError) -> DispatchOutcome {
        match error {
            KeyboardSetupError::HoldChanged => self.error(
                id,
                "INVALID_PARAMS",
                "hold_max_seconds cannot change while the native keyboard is open",
                None,
            ),
            KeyboardSetupError::Device(error) => {
                let (code, category, retryable) = match error.kind() {
                    std::io::ErrorKind::NotFound => ("DEPENDENCY_MISSING", "capability", false),
                    std::io::ErrorKind::PermissionDenied => {
                        ("DEVICE_NOT_GRANTED", "permission", true)
                    }
                    _ => ("BACKEND_UNAVAILABLE", "capability", true),
                };
                self.typed_error(
                    id,
                    ErrorBody {
                        code: code.to_owned(),
                        message: format!("native keyboard could not open /dev/uinput: {error}"),
                        retryable,
                        category: category.to_owned(),
                    },
                )
            }
        }
    }

    fn keyboard_operation_error(&self, id: String, error: KeyboardError) -> DispatchOutcome {
        match error {
            KeyboardError::UnknownKey(_) | KeyboardError::EmptyCombo => {
                self.error(id, "INVALID_PARAMS", error.to_string(), None)
            }
            KeyboardError::Closed => self.typed_error(
                id,
                ErrorBody {
                    code: "BACKEND_UNAVAILABLE".to_owned(),
                    message: error.to_string(),
                    retryable: true,
                    category: "capability".to_owned(),
                },
            ),
            KeyboardError::Device(source) => self.typed_error(
                id,
                ErrorBody {
                    code: "EXECUTION_UNKNOWN".to_owned(),
                    message: format!("native keyboard write failed: {source}"),
                    retryable: false,
                    category: "execution".to_owned(),
                },
            ),
        }
    }

    fn close_keyboard(&mut self) {
        if let Some((_, keyboard)) = self.keyboard.take() {
            let _ = keyboard.close();
        }
    }

    fn pointer_ensure(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params =
            match parse_pointer_params::<PointerEnsureParams>(params, &["pointer", "relative"]) {
                Ok(params) => params,
                Err(error) => {
                    return self.error(
                        id,
                        "INVALID_PARAMS",
                        format!("invalid pointer parameters: {error}"),
                        None,
                    );
                }
            };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        if let Err(failure) = self.validate_pointer_grant(&params.grant) {
            return self.pointer_request_error(id, PointerRequestError::Lifecycle(failure));
        }

        // Open whatever was asked for, then pay ONE settle. Asking twice
        // would hand the native path back the second 1.2 s the Python path
        // was measured avoiding.
        let mut owed = Duration::ZERO;
        let mut pointer = None;
        if params.pointer {
            let geometry = match self.pointer_geometry(&params.grant.topology_id) {
                Ok(geometry) => geometry,
                Err(error) => return self.pointer_request_error(id, error),
            };
            match self.ensure_pointer(&params.grant.topology_id, geometry, params.grant.config()) {
                Ok((opened, settle)) => {
                    owed = owed.max(settle);
                    pointer = Some(opened);
                }
                Err(error) => return self.pointer_request_error(id, error),
            }
        }
        if params.relative {
            match self.ensure_relative() {
                Ok((_, settle)) => owed = owed.max(settle),
                Err(error) => return self.pointer_request_error(id, error),
            }
        }
        std::thread::sleep(owed);

        if let Err(failure) = self.validate_pointer_grant(&params.grant) {
            self.close_pointer();
            self.close_relative();
            return self.pointer_request_error(id, PointerRequestError::Lifecycle(failure));
        }
        if params.pointer
            && let Err(error) = self.pointer_geometry(&params.grant.topology_id)
        {
            self.close_pointer();
            self.close_relative();
            return self.pointer_request_error(id, error);
        }

        let waited_seconds = owed.as_secs_f64();
        self.success(
            id,
            json!({
                "already": waited_seconds == 0.0,
                "waited_seconds": waited_seconds,
                "position": pointer.as_ref().and_then(|pointer| pointer.position()),
                "held": pointer.as_ref().map_or_else(Vec::new, |pointer| pointer.held()),
                "relative": params.relative,
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    fn pointer_move_by(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match parse_relative_params::<RelativeMoveParams>(params, &["dx", "dy"]) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid relative pointer parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let relative = match self.relative_for_request(&params.grant) {
            Ok(relative) => relative,
            Err(error) => return self.pointer_request_error(id, error),
        };
        // Forget BEFORE sending. If a write dies mid-sequence some deltas have
        // landed and the cached position is wrong; "unknown" is then the true
        // answer. Forgetting afterwards would state a position a partial
        // failure had already falsified.
        self.forget_pointer_position();
        match relative.move_by(params.dx, params.dy) {
            Ok(sent) => self.success(
                id,
                json!({
                    "sent": [sent.0, sent.1],
                    "position": Value::Null,
                    "backend": "linux.uinput.native",
                }),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_move(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match parse_pointer_params::<PointerMoveParams>(params, &["x", "y", "smooth"])
        {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid pointer parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let pointer = match self.pointer_for_request(&params.grant) {
            Ok((pointer, _)) => pointer,
            Err(error) => return self.pointer_request_error(id, error),
        };
        match pointer.move_to(params.x, params.y, params.smooth, 1) {
            Ok(position) => self.success(
                id,
                json!({"position": position, "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_click(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match parse_pointer_params::<PointerClickParams>(
            params,
            &["button", "count", "hold_ms"],
        ) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid pointer parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let pointer = match self.pointer_for_request(&params.grant) {
            Ok((pointer, _)) => pointer,
            Err(error) => return self.pointer_request_error(id, error),
        };
        let hold = match params.hold_ms {
            None => DEFAULT_CLICK_HOLD,
            Some(ms) if ms <= MAX_CLICK_HOLD_MS => Duration::from_millis(ms),
            Some(ms) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("hold_ms must be at most {MAX_CLICK_HOLD_MS}, got {ms}"),
                    None,
                );
            }
        };
        match pointer.click(&params.button, params.count, hold) {
            Ok(()) => self.success(
                id,
                json!({"held": pointer.held(), "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_drag(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params = match parse_pointer_params::<PointerDragParams>(
            params,
            &["x1", "y1", "x2", "y2", "button"],
        ) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid pointer parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let pointer = match self.pointer_for_request(&params.grant) {
            Ok((pointer, _)) => pointer,
            Err(error) => return self.pointer_request_error(id, error),
        };
        match pointer.drag(params.x1, params.y1, params.x2, params.y2, &params.button) {
            Ok(()) => self.success(
                id,
                json!({"position": pointer.position(), "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_scroll(&mut self, id: String, params: Value) -> DispatchOutcome {
        let params =
            match parse_pointer_params::<PointerScrollParams>(params, &["amount", "horizontal"]) {
                Ok(params) => params,
                Err(error) => {
                    return self.error(
                        id,
                        "INVALID_PARAMS",
                        format!("invalid pointer parameters: {error}"),
                        None,
                    );
                }
            };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let pointer = match self.pointer_for_request(&params.grant) {
            Ok((pointer, _)) => pointer,
            Err(error) => return self.pointer_request_error(id, error),
        };
        match pointer.scroll(params.amount, params.horizontal) {
            Ok(()) => self.success(
                id,
                json!({"position": pointer.position(), "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_button(&mut self, id: String, params: Value, down: bool) -> DispatchOutcome {
        let params = match parse_pointer_params::<PointerButtonParams>(params, &["button"]) {
            Ok(params) => params,
            Err(error) => {
                return self.error(
                    id,
                    "INVALID_PARAMS",
                    format!("invalid pointer parameters: {error}"),
                    None,
                );
            }
        };
        if let Err(message) = params.grant.validate() {
            return self.error(id, "INVALID_PARAMS", message, None);
        }
        let pointer = match self.pointer_for_request(&params.grant) {
            Ok((pointer, _)) => pointer,
            Err(error) => return self.pointer_request_error(id, error),
        };
        let result = if down {
            pointer.mouse_down(&params.button)
        } else {
            pointer.mouse_up(&params.button)
        };
        match result {
            Ok(()) => self.success(
                id,
                json!({"held": pointer.held(), "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_held(&self, id: String) -> DispatchOutcome {
        self.success(
            id,
            json!({
                "held": self.pointer.as_ref().map_or_else(
                    Vec::new,
                    |(_, _, pointer)| pointer.held(),
                ),
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    fn pointer_release_all(&self, id: String) -> DispatchOutcome {
        let Some((_, _, pointer)) = self.pointer.as_ref() else {
            return self.success(
                id,
                json!({"released": [], "backend": "linux.uinput.native"}),
                None,
            );
        };
        match pointer.release_all() {
            Ok(released) => self.success(
                id,
                json!({"released": released, "backend": "linux.uinput.native"}),
                None,
            ),
            Err(error) => self.pointer_operation_error(id, error),
        }
    }

    fn pointer_take_auto_released(&self, id: String) -> DispatchOutcome {
        self.success(
            id,
            json!({
                "released": self.pointer.as_ref().map_or_else(
                    Vec::new,
                    |(_, _, pointer)| pointer.take_auto_released(),
                ),
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    fn pointer_position(&self, id: String) -> DispatchOutcome {
        self.success(
            id,
            json!({
                "position": self.pointer.as_ref().and_then(
                    |(_, _, pointer)| pointer.position(),
                ),
                "backend": "linux.uinput.native",
            }),
            None,
        )
    }

    fn pointer_for_request(
        &mut self,
        params: &PointerGrantParams,
    ) -> Result<(Arc<dyn PointerService>, f64), PointerRequestError> {
        self.validate_pointer_grant(params)
            .map_err(PointerRequestError::Lifecycle)?;
        let geometry = self.pointer_geometry(&params.topology_id)?;
        let (pointer, owed) =
            self.ensure_pointer(&params.topology_id, geometry, params.config())?;
        std::thread::sleep(owed);
        let waited_seconds = owed.as_secs_f64();
        if let Err(failure) = self.validate_pointer_grant(params) {
            self.close_pointer();
            return Err(PointerRequestError::Lifecycle(failure));
        }
        if let Err(error) = self.pointer_geometry(&params.topology_id) {
            self.close_pointer();
            return Err(error);
        }
        Ok((pointer, waited_seconds))
    }

    fn validate_pointer_grant(&self, params: &PointerGrantParams) -> Result<(), LifecycleFailure> {
        self.validate_grant(&params.grant_id, params.revoke_epoch)
    }

    fn validate_grant(&self, grant_id: &str, revoke_epoch: u64) -> Result<(), LifecycleFailure> {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        if !lifecycle.matches_token(grant_id, revoke_epoch) {
            return Err(LifecycleFailure::Revoked);
        }
        lifecycle.validate_now()
    }

    fn pointer_geometry(
        &mut self,
        expected_topology: &str,
    ) -> Result<PointerGeometry, PointerRequestError> {
        #[cfg(feature = "test-harness")]
        if matches!(self.mode, BackendMode::DeterministicTest) {
            let (width, height) = match expected_topology {
                "test-layout" => (3840, 1080),
                "test-layout-wide" => (5120, 1440),
                _ => return Err(PointerRequestError::DisplayChanged),
            };
            return PointerGeometry::new(width, height).map_err(PointerRequestError::Geometry);
        }

        let snapshot = self
            .current_display_snapshot()
            .map_err(PointerRequestError::DisplayUnknown)?;
        if snapshot.topology_id != expected_topology {
            return Err(PointerRequestError::DisplayChanged);
        }
        let (width, height) = pcbridge_core::display::canvas_size(&snapshot.monitors);
        PointerGeometry::new(width, height).map_err(PointerRequestError::Geometry)
    }

    /// Open the absolute pointer and report the settle it OWES.
    ///
    /// The sleep belongs to the caller so that opening this device and the
    /// relative one in the same request costs one settle, not two. Paying it
    /// twice is the 2.61 s the Python path was measured getting down to 1.41 s.
    fn ensure_pointer(
        &mut self,
        topology_id: &str,
        geometry: PointerGeometry,
        config: PointerConfig,
    ) -> Result<(Arc<dyn PointerService>, Duration), PointerRequestError> {
        if self
            .pointer
            .as_ref()
            .is_some_and(|(_, _, pointer)| pointer.is_closed())
        {
            self.pointer.take();
        }
        if self
            .pointer
            .as_ref()
            .is_some_and(|(open_topology, _, _)| open_topology != topology_id)
        {
            self.close_pointer();
        }
        if let Some((_, configured, pointer)) = self.pointer.as_ref() {
            if *configured != config {
                return Err(PointerRequestError::SettingsChanged);
            }
            return Ok((Arc::clone(pointer), Duration::ZERO));
        }

        let state_file = self
            .state_dir
            .as_ref()
            .expect("initialized dispatcher has a state directory")
            .join("pointer.json");
        let (pointer, settle): (Arc<dyn PointerService>, Duration) = match &self.mode {
            BackendMode::Production { .. } => {
                let device =
                    EvdevPointerDevice::create(geometry).map_err(PointerRequestError::Device)?;
                (
                    Arc::new(NativePointer::new(
                        device,
                        SystemPointerClock::default(),
                        geometry,
                        config,
                        Some(state_file),
                    )),
                    DEVICE_SETTLE,
                )
            }
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => (
                Arc::new(Pointer::new(
                    NullPointerDevice,
                    SystemPointerClock::default(),
                    geometry,
                    config,
                    Some(state_file),
                )),
                Duration::ZERO,
            ),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        lifecycle.register_fail_closed(Arc::new(PointerFailClosed(Arc::downgrade(&pointer))));
        self.pointer = Some((topology_id.to_owned(), config, Arc::clone(&pointer)));
        Ok((pointer, settle))
    }

    /// Open the relative device and report the settle it OWES. Same contract
    /// as `ensure_pointer`: the caller sleeps.
    fn ensure_relative(
        &mut self,
    ) -> Result<(Arc<dyn RelativeService>, Duration), PointerRequestError> {
        if self
            .relative
            .as_ref()
            .is_some_and(|relative| relative.is_closed())
        {
            self.relative.take();
        }
        if let Some(relative) = self.relative.as_ref() {
            return Ok((Arc::clone(relative), Duration::ZERO));
        }

        let (relative, settle): (Arc<dyn RelativeService>, Duration) = match &self.mode {
            BackendMode::Production { .. } => {
                let device = EvdevRelativeDevice::create().map_err(PointerRequestError::Device)?;
                (
                    Arc::new(NativeRelativePointer::new(
                        device,
                        SystemPointerClock::default(),
                        POINTER_STEP,
                    )),
                    DEVICE_SETTLE,
                )
            }
            #[cfg(feature = "test-harness")]
            BackendMode::DeterministicTest => (
                Arc::new(Relative::new(
                    NullRelativeDevice,
                    SystemPointerClock::default(),
                    POINTER_STEP,
                )),
                Duration::ZERO,
            ),
        };
        let lifecycle = self
            .lifecycle
            .as_ref()
            .expect("initialized dispatcher has a lifecycle");
        lifecycle.register_fail_closed(Arc::new(RelativeFailClosed(Arc::downgrade(&relative))));
        self.relative = Some(Arc::clone(&relative));
        Ok((relative, settle))
    }

    fn relative_for_request(
        &mut self,
        params: &RelativeGrantParams,
    ) -> Result<Arc<dyn RelativeService>, PointerRequestError> {
        self.validate_grant(&params.grant_id, params.revoke_epoch)
            .map_err(PointerRequestError::Lifecycle)?;
        let (relative, owed) = self.ensure_relative()?;
        std::thread::sleep(owed);
        // The settle can outlive the grant, so ask again afterwards -- the
        // same reason the absolute path re-validates.
        if let Err(failure) = self.validate_grant(&params.grant_id, params.revoke_epoch) {
            self.close_relative();
            return Err(PointerRequestError::Lifecycle(failure));
        }
        Ok(relative)
    }

    /// Tell the absolute pointer that the relative one moved the cursor.
    ///
    /// Three caches hold it: this process's `Pointer`, the file, and the
    /// Python side's own copy. Only the dispatcher can reach the first two,
    /// and the relative device has no handle on the pointer.
    fn forget_pointer_position(&mut self) {
        if let Some((_, _, pointer)) = self.pointer.as_ref() {
            pointer.note_external_motion();
            return;
        }
        // No absolute device was ever opened in this process, so only the
        // file can be stale.
        if let Some(directory) = self.state_dir.as_ref() {
            let _ = std::fs::remove_file(directory.join("pointer.json"));
        }
    }

    fn pointer_request_error(&self, id: String, error: PointerRequestError) -> DispatchOutcome {
        match error {
            PointerRequestError::Lifecycle(failure) => self.keyboard_lifecycle_error(id, failure),
            PointerRequestError::DisplayChanged => self.typed_error(
                id,
                ErrorBody {
                    code: "DISPLAY_CHANGED".to_owned(),
                    message: "the pointer topology no longer matches the resolved coordinate"
                        .to_owned(),
                    retryable: true,
                    category: "coordinate".to_owned(),
                },
            ),
            PointerRequestError::DisplayUnknown(message) => self.typed_error(
                id,
                ErrorBody {
                    code: "DISPLAY_MAPPING_UNKNOWN".to_owned(),
                    message,
                    retryable: true,
                    category: "coordinate".to_owned(),
                },
            ),
            PointerRequestError::SettingsChanged => self.error(
                id,
                "INVALID_PARAMS",
                "pointer settings cannot change while the native pointer is open",
                None,
            ),
            PointerRequestError::Geometry(error) => {
                self.error(id, "INVALID_PARAMS", error.to_string(), None)
            }
            PointerRequestError::Device(error) => {
                let (code, category, retryable) = match error.kind() {
                    std::io::ErrorKind::NotFound => ("DEPENDENCY_MISSING", "capability", false),
                    std::io::ErrorKind::PermissionDenied => {
                        ("DEVICE_NOT_GRANTED", "permission", true)
                    }
                    _ => ("BACKEND_UNAVAILABLE", "capability", true),
                };
                self.typed_error(
                    id,
                    ErrorBody {
                        code: code.to_owned(),
                        message: format!("native pointer could not open /dev/uinput: {error}"),
                        retryable,
                        category: category.to_owned(),
                    },
                )
            }
        }
    }

    fn pointer_operation_error(&self, id: String, error: PointerError) -> DispatchOutcome {
        match error {
            PointerError::InvalidGeometry
            | PointerError::UnknownButton(_)
            | PointerError::InvalidClickCount
            | PointerError::InvalidClickHold => {
                self.error(id, "INVALID_PARAMS", error.to_string(), None)
            }
            PointerError::Closed => self.typed_error(
                id,
                ErrorBody {
                    code: "BACKEND_UNAVAILABLE".to_owned(),
                    message: error.to_string(),
                    retryable: true,
                    category: "capability".to_owned(),
                },
            ),
            PointerError::Device(source) => self.typed_error(
                id,
                ErrorBody {
                    code: "EXECUTION_UNKNOWN".to_owned(),
                    message: format!("native pointer write failed: {source}"),
                    retryable: false,
                    category: "execution".to_owned(),
                },
            ),
        }
    }

    fn close_pointer(&mut self) {
        if let Some((_, _, pointer)) = self.pointer.take() {
            let _ = pointer.close();
        }
    }

    fn close_relative(&mut self) {
        if let Some(relative) = self.relative.take() {
            relative.close();
        }
    }

    fn native_capture_error(&self, id: String, error: NativeCaptureError) -> DispatchOutcome {
        let (code, category, retryable) = match &error {
            NativeCaptureError::DisplayChanged => ("DISPLAY_CHANGED", "capture", true),
            NativeCaptureError::DisplayUnknown(_) => ("DISPLAY_MAPPING_UNKNOWN", "capture", true),
            NativeCaptureError::Session(SessionFailure::Guard(failure))
            | NativeCaptureError::Capture(CaptureError::Guard(failure)) => {
                (failure.code(), "safety", true)
            }
            NativeCaptureError::Session(SessionFailure::Busy(_)) => ("BUSY", "execution", true),
            NativeCaptureError::Capture(CaptureError::Timeout(_)) => {
                ("FRAME_TIMEOUT", "capture", true)
            }
            NativeCaptureError::Capture(CaptureError::Canceled) => ("CANCELLED", "execution", true),
            NativeCaptureError::Capture(CaptureError::UnsupportedFormat(_)) => {
                ("FRAME_FORMAT_UNSUPPORTED", "capture", false)
            }
            NativeCaptureError::Capture(CaptureError::Frame(
                pcbridge_core::frame::FrameError::TooManyPixels { .. }
                | pcbridge_core::frame::FrameError::PayloadTooLarge { .. },
            )) => ("FRAME_TOO_LARGE", "capture", false),
            NativeCaptureError::Capture(CaptureError::Frame(_)) => {
                ("INVALID_FRAME", "capture", false)
            }
            NativeCaptureError::Session(_)
            | NativeCaptureError::Capture(CaptureError::Unavailable(_))
            | NativeCaptureError::Capture(CaptureError::Stream(_)) => {
                ("BACKEND_UNAVAILABLE", "capability", true)
            }
        };
        self.typed_error(
            id,
            ErrorBody {
                code: code.to_owned(),
                message: error.to_string(),
                retryable,
                category: category.to_owned(),
            },
        )
    }
}

impl Drop for Dispatcher {
    fn drop(&mut self) {
        self.close_recording();
        self.close_buffer();
        self.close_keyboard();
        self.close_pointer();
    }
}

#[derive(Debug, Deserialize)]
struct InitializeParams {
    client_version: String,
    supported_minor: Vec<u16>,
    state_dir: String,
    runtime_dir: String,
}

#[derive(Debug, Deserialize)]
struct CancelParams {
    target_id: String,
}

#[derive(Debug, Deserialize)]
struct CaptureFrameParams {
    display_id: String,
    topology_id: String,
    session_id: String,
    grant_id: String,
    revoke_epoch: u64,
    timeout_ms: u64,
    freshness: String,
    #[serde(default = "default_true")]
    include_pointer: bool,
}

#[derive(Debug, Deserialize)]
struct SessionOpenParams {
    topology_id: String,
    session_id: String,
    grant_id: String,
    revoke_epoch: u64,
    #[serde(default = "default_true")]
    include_pointer: bool,
}

#[cfg(feature = "test-harness")]
fn load_fixture_desktop(desktop: &str) -> Result<FixtureTree, ErrorBody> {
    let unsupported = |message: String| ErrorBody {
        code: "UNSUPPORTED".to_owned(),
        message,
        retryable: false,
        category: "capability".to_owned(),
    };
    let path = std::env::var_os("PCBRIDGE_TEST_A11Y_FIXTURE")
        .ok_or_else(|| unsupported("the test harness has no accessibility fixture".to_owned()))?;
    let text = std::fs::read_to_string(&path).map_err(|error| {
        unsupported(format!("the accessibility fixture is unreadable: {error}"))
    })?;
    let fixture: Value = serde_json::from_str(&text)
        .map_err(|error| unsupported(format!("the accessibility fixture is not JSON: {error}")))?;
    FixtureTree::from_fixture(&fixture, desktop).map_err(unsupported)
}

/// How often the layout is read where it is polled (KDE Plasma, Hyprland,
/// X11), while a history or a recording runs: `hyprctl` and RANDR answer in
/// a millisecond, `kscreen-doctor` is a process of its own.
const LAYOUT_POLL: Duration = Duration::from_secs(1);
const CLIPBOARD_BACKEND: &str = "linux.wl-clipboard.native";
const XCLIP_BACKEND: &str = "linux.xclip.native";

const fn clipboard_backend(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::WlClipboard => CLIPBOARD_BACKEND,
        Dialect::Xclip => XCLIP_BACKEND,
    }
}

/// `window.activate`: the grant and the window to bring to the front.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowActivateParams {
    grant_id: String,
    revoke_epoch: u64,
    target: String,
}

fn describe_window(
    window: Option<&WindowInfo>,
    frame: Option<crate::platform::linux::x11::Frame>,
) -> Value {
    match window {
        Some(window) => json!({
            "found": true,
            "app": window.app(),
            "title": window.title,
            "geometry": frame.map(|(x, y, width, height)| json!([x, y, width, height])),
        }),
        None => json!({"found": false, "app": "", "title": "", "geometry": null}),
    }
}

trait ClipboardGrant {
    fn grant_id(&self) -> &str;
    fn revoke_epoch(&self) -> u64;
    fn validate(&self) -> Result<(), &'static str>;
}

/// Clipboard requests name the grant and nothing else: the content is the
/// binary payload, never a header field that could reach a log.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardGrantParams {
    grant_id: String,
    revoke_epoch: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardWriteParams {
    grant_id: String,
    revoke_epoch: u64,
    mime: String,
}

/// The screen history and recordings exist only on GNOME until V5.
/// Does this desktop have a screen history and recordings: a stream on
/// GNOME, polled frames on KDE Plasma, Hyprland and X11.
fn records_screen(kind: DesktopKind) -> bool {
    kind == DesktopKind::Gnome || PolledKind::for_desktop(kind).is_some()
}

fn not_recorded() -> ErrorBody {
    ErrorBody {
        code: "UNSUPPORTED".to_owned(),
        message: "the screen history and recordings need GNOME, KDE Plasma, Hyprland or an \
                  X11 desktop"
            .to_owned(),
        retryable: false,
        category: "capability".to_owned(),
    }
}

/// The layout changed while a history opened.
fn layout_moved() -> ErrorBody {
    ErrorBody {
        code: "DISPLAY_CHANGED".to_owned(),
        message: "the display layout changed while the screen history opened".to_owned(),
        retryable: true,
        category: "capture".to_owned(),
    }
}

fn validate_grant_id(grant_id: &str) -> Result<(), &'static str> {
    const MAX_ID_BYTES: usize = 256;
    if grant_id.is_empty() || grant_id.len() > MAX_ID_BYTES {
        return Err("grant_id must be nonempty and bounded");
    }
    Ok(())
}

impl ClipboardGrant for ClipboardGrantParams {
    fn grant_id(&self) -> &str {
        &self.grant_id
    }

    fn revoke_epoch(&self) -> u64 {
        self.revoke_epoch
    }

    fn validate(&self) -> Result<(), &'static str> {
        validate_grant_id(&self.grant_id)
    }
}

impl ClipboardGrant for ClipboardWriteParams {
    fn grant_id(&self) -> &str {
        &self.grant_id
    }

    fn revoke_epoch(&self) -> u64 {
        self.revoke_epoch
    }

    fn validate(&self) -> Result<(), &'static str> {
        validate_grant_id(&self.grant_id)?;
        clipboard::validate_mime(&self.mime)
            .map_err(|_| "mime must be 1 to 256 bytes without control characters")
    }
}

impl SessionOpenParams {
    fn validate(&self) -> Result<(), &'static str> {
        const MAX_ID_BYTES: usize = 256;
        const MAX_TOPOLOGY_BYTES: usize = 16 * 1024;

        if self.topology_id.is_empty() || self.topology_id.len() > MAX_TOPOLOGY_BYTES {
            return Err("topology_id must be nonempty and bounded");
        }
        if self.session_id.is_empty() || self.session_id.len() > MAX_ID_BYTES {
            return Err("session_id must be nonempty and bounded");
        }
        if self.grant_id.is_empty() || self.grant_id.len() > MAX_ID_BYTES {
            return Err("grant_id must be nonempty and bounded");
        }
        Ok(())
    }
}

const fn default_true() -> bool {
    true
}

impl CaptureFrameParams {
    fn validate(&self) -> Result<(), &'static str> {
        const MAX_ID_BYTES: usize = 256;
        const MAX_TOPOLOGY_BYTES: usize = 16 * 1024;

        let display = self
            .display_id
            .split_once(':')
            .filter(|(scheme, target)| !scheme.is_empty() && !target.is_empty());
        if display.is_none() || self.display_id.len() > MAX_ID_BYTES {
            return Err("display_id must be a scoped, nonempty identifier");
        }
        if self.topology_id.is_empty() || self.topology_id.len() > MAX_TOPOLOGY_BYTES {
            return Err("topology_id must be nonempty and bounded");
        }
        if self.session_id.is_empty() || self.session_id.len() > MAX_ID_BYTES {
            return Err("session_id must be nonempty and bounded");
        }
        if self.grant_id.is_empty() || self.grant_id.len() > MAX_ID_BYTES {
            return Err("grant_id must be nonempty and bounded");
        }
        if !(1..=8_000).contains(&self.timeout_ms) {
            return Err("timeout_ms must be between 1 and 8000");
        }
        if self.freshness != "after_request" {
            return Err("freshness must be 'after_request'");
        }
        Ok(())
    }
}

fn parse_cancel(params: Value) -> Result<String, String> {
    let params: CancelParams = serde_json::from_value(params)
        .map_err(|error| format!("invalid cancel parameters: {error}"))?;
    if params.target_id.is_empty() {
        return Err("target_id must be nonempty".to_owned());
    }
    Ok(params.target_id)
}

fn ping_result(params: Value) -> Value {
    match params.get("nonce") {
        Some(nonce) => json!({"pong": true, "nonce": nonce}),
        None => json!({"pong": true}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_mode_never_advertises_fake_backend() {
        let mode = BackendMode::production();
        let capabilities = mode.capabilities();
        // The backend of the desktop the tests run in (Mutter in CI, KWin
        // inside a Plasma session), never the fake one.
        let expected = match DesktopKind::detect() {
            DesktopKind::Cinnamon | DesktopKind::Xfce => X11_BACKEND,
            DesktopKind::Kde => KWIN_BACKEND,
            DesktopKind::Gnome => MUTTER_BACKEND,
            DesktopKind::Hyprland => HYPRLAND_BACKEND,
            DesktopKind::Unknown => "unavailable",
        };
        assert_eq!(capabilities["backend"], expected);
        assert_ne!(capabilities["backend"], "test.fake");
        let mut expected = vec![
            "display.snapshot",
            "capture.on_demand",
            "capture.session_open",
            "input.keyboard",
            "input.pointer",
            "input.pointer_relative",
            "clipboard",
            "accessibility.read",
            "accessibility.action",
            "accessibility.focus_hint",
            "window.focused",
            "window.activate",
        ];
        if records_screen(DesktopKind::detect()) {
            expected.insert(3, "capture.buffer");
            expected.insert(4, "capture.record");
        }
        assert_eq!(mode.features(), expected);
        let monitor = &capabilities["capabilities"][0];
        assert_eq!(monitor["name"], "capture.monitor");
        // A runtime probe now: `supported` needs Mutter and PipeWire on this
        // machine, and anything else has to say why. Under KWin a binary its
        // .desktop file does not authorize (this test) is `permission_required`.
        match monitor["status"].as_str() {
            Some("supported") => assert!(monitor.get("reason").is_none()),
            Some("unavailable" | "permission_required") => assert!(
                monitor["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            ),
            other => panic!("unexpected capture.monitor status {other:?}"),
        }
        let keyboard = &capabilities["capabilities"][1];
        assert_eq!(keyboard["name"], "input.keyboard");
        match keyboard["status"].as_str() {
            Some("degraded") => assert!(
                keyboard["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            ),
            Some("unavailable") => {
                assert_eq!(keyboard["reason_code"], "DEPENDENCY_MISSING")
            }
            other => panic!("unexpected input.keyboard status {other:?}"),
        }
        let pointer = &capabilities["capabilities"][2];
        assert_eq!(pointer["name"], "input.pointer");
        match pointer["status"].as_str() {
            Some("degraded") => assert!(
                pointer["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            ),
            Some("unavailable") => {
                assert_eq!(pointer["reason_code"], "DEPENDENCY_MISSING")
            }
            other => panic!("unexpected input.pointer status {other:?}"),
        }
        // The SECOND, relative device: separate capability name, SAME
        // permission scope -- one door, not two.
        let relative = &capabilities["capabilities"][3];
        assert_eq!(relative["name"], "input.pointer_relative");
        assert_eq!(relative["permission_scope"], "os.pointer");
        match relative["status"].as_str() {
            Some("degraded") => assert!(
                relative["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            ),
            Some("unavailable") => {
                assert_eq!(relative["reason_code"], "DEPENDENCY_MISSING")
            }
            other => panic!("unexpected input.pointer_relative status {other:?}"),
        }
        // Probed without running either program: a capability request must
        // not read the user's clipboard.
        for (index, name) in [(4, "clipboard.read"), (5, "clipboard.write")] {
            let entry = &capabilities["capabilities"][index];
            assert_eq!(entry["name"], name);
            assert_eq!(entry["permission_scope"], "os.clipboard");
            match entry["status"].as_str() {
                Some("supported") => assert_eq!(
                    entry["limitations"],
                    if name == "clipboard.write" {
                        json!([readiness::SINGLE_MIME_LIMITATION])
                    } else {
                        json!([])
                    }
                ),
                Some("unavailable") => assert!(
                    entry["reason"]
                        .as_str()
                        .is_some_and(|reason| !reason.is_empty())
                ),
                other => panic!("unexpected {name} status {other:?}"),
            }
        }
        // Asked of the bus daemon only: no application tree is read.
        for (index, name) in [
            (6, "accessibility.read"),
            (7, "window.list"),
            (8, "accessibility.action"),
        ] {
            let entry = &capabilities["capabilities"][index];
            assert_eq!(entry["name"], name);
            assert_eq!(entry["permission_scope"], "os.accessibility");
            match entry["status"].as_str() {
                Some("supported") => assert_ne!(name, "window.list"),
                Some("degraded") => assert_eq!(
                    entry["limitations"],
                    json!([readiness::WINDOW_LIST_LIMITATION])
                ),
                Some("unavailable") => assert!(
                    entry["reason"]
                        .as_str()
                        .is_some_and(|reason| !reason.is_empty())
                ),
                other => panic!("unexpected {name} status {other:?}"),
            }
        }
    }
}
