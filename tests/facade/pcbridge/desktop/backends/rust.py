import json
import os  # noqa: F401 - patched by tests
import shutil  # noqa: F401 - patched by tests
from base64 import b64decode, b64encode
from contextlib import ExitStack
from pathlib import Path
from unittest import mock

from ... import sessionctx
from ..._rust import also, asked, call, seam
from ...config import complete
from ...native import NativeClient, discover_native_binary  # noqa: F401 - patched by tests
from .. import apps as appslib  # noqa: F401 - patched by tests
from .. import capture as capturelib
from .. import input as inputlib
from .. import compositor as compositorlib  # noqa: F401 - patched by tests
from .. import monitors as monitorslib
from .. import uitree as uitreelib
from .._parts import GATE, fake, made_clients, maker
from ..capabilities import _capabilities
from ..clipboard import Saved
from ..errors import DesktopError
from ..lease import LeaseToken  # noqa: F401 - patched by tests

BACKEND_NAME, KWIN_BACKEND_NAME = "linux.mutter.pipewire", "linux.kwin.screenshot2"
HYPRLAND_BACKEND_NAME, X11_BACKEND_NAME = "linux.hyprland.image-copy", "linux.x11.getimage"
ACCESSIBILITY_BACKEND, ACCESSIBILITY_TIMEOUT_SECONDS = "linux.atspi.native", 20.0
FRAME_TIMEOUT_MS, BUFFER_RECHECK_SECONDS, BUFFER_UNLOCK_WAIT_SECONDS = 8000, 5.0, 10.0
BUFFER_FEATURE, SESSION_OPEN_FEATURE = "capture.buffer", "capture.session_open"
RECORD_FEATURE, FOCUS_HINT_FEATURE = "capture.record", "accessibility.focus_hint"


class NativeCaptureError(RuntimeError):
    def __init__(self, message, *, cause=None):
        super().__init__(message)
        self.desktop_error = cause


def runtime_dir():
    from ... import paths

    return paths.session_dir()


@seam("helper.ready", args=lambda: ((None,), {}), result=lambda answer: None if answer[0] else answer[1])
def native_binary_ready(cfg):
    try:
        discover_native_binary(cfg.native)
    except DesktopError as exc:
        return False, exc.message
    return True, ""


also("native.discover", __name__, "discover_native_binary")


@seam("share.hyprland_ready", result=lambda answer: None if answer[0] else answer[1])
def _hyprland_ready():
    raise NotImplementedError


@seam("share.kwin_allows")
def _kwin_allows():
    raise NotImplementedError


class GrantBoundHelper:
    def __init__(self, create, client=None):
        self._made = {}
        make = maker(client, create)
        self._number = call("bound.new", make)

    client = property(lambda self: made_clients[-1] if call("bound.live", self._number, []) else None)

    def for_grant(self, grant, retire=None):
        stale = self.client
        call("bound.for_grant", self._number, [
            {"grant_id": grant[0], "revoke_epoch": grant[1]},
            retire and asked(lambda: retire(stale) and None)])
        return self.client

    def close(self):
        call("bound.close", self._number, [])


class _NoGate:
    spec = None

    def last_token(self):
        return None

    current_token = last_token


class _Part:
    """One of Rust's parts, made with this gate and these helpers."""

    module = ""

    def __init__(self, cfg, *, gate=None, client=None, client_factory=None):
        self.cfg, self.gate = cfg, gate
        self._client_given, self._factory = client, client_factory
        self._made = []
        make = maker(client, client_factory)
        self._number = call(f"{self.module}.new", complete(cfg), fake(GATE, gate or _NoGate()), make)

    def _ask(self, name, *args):
        return call(f"{self.module}.{name}", self._number, list(args))

    def capability_token(self):
        return json.dumps(self._ask("token"))

    def probe_capabilities(self):
        return _capabilities(self._ask("probe"))

    def available(self):
        why = self._ask("available")
        return why is None, why or ""

    def close(self):
        self._ask("close")


class NativeScreenCast(_Part):
    module = "share"

    def is_open(self):
        return self._ask("is_open")

    def start(self, monitors, cursor=True):
        return {**self._ask("open", bool(cursor)), "monitors": list(monitors)}

    def ensure_cursor(self, cursor):
        self._ask("set_pointer", bool(cursor))

    def capture(self, connector, path):
        png, at = self._ask("frame", connector)
        Path(path).write_bytes(b64decode(png))
        return {"ok": True, "path": str(path), "monitor": connector, "taken_at": at}

    def publication_guard(self, spec=None):
        what = "all" if spec is None else str(spec)
        if not self._ask("guarded", what, asked(lambda: None)):
            return None
        return lambda: self._ask("guarded", what, asked(lambda: None)) and None

    def keep_buffer(self, *, force=False):
        self._ask("keep_history", force)

    def _record(self, name, *args):
        result, data = self._ask(name, *args)
        return result, b64decode(data)

    def record_start(self, params):
        return self._record("record_start", params)[0]

    def record_status(self):
        return self._record("record_status")[0]

    def record_stop(self):
        return self._record("record_stop")[0]

    def record_frame(self, recording_id, number):
        return self._record("record_frame", recording_id, number)

    def buffer_status(self):
        return self._record("buffer_status")[0]

    def buffer_index(self, after=0, limit=5000):
        result, data = self._record("buffer_index", after, limit)
        return result, [json.loads(line) for line in data.decode().splitlines()]

    def buffer_frame(self, number):
        return self._record("buffer_frame", number)

    def buffer_clip(self, seconds, space):
        return self._record("buffer_clip", seconds, space)[0]


class RustCaptureProvider(NativeScreenCast):
    module = "screen"

    def __init__(self, cfg, *, gate=None, screencast=None):
        self.cfg = cfg
        self.screencast = screencast if screencast is not None else NativeScreenCast(cfg, gate=gate)
        self._number = call("screen.new", complete(cfg), fake(capturelib.SCREEN, self.screencast))

    def start(self, *, cursor=None):
        return self._ask("start", cursor)

    def probe_capabilities(self):
        """With what a test replaced on this one provider."""
        with ExitStack() as patches:
            for own, seamed in (("_hyprland_protocols_ready", "_hyprland_ready"), ("_kwin_authorized", "_kwin_allows")):
                if own in vars(self):
                    patches.enter_context(mock.patch(f"{__name__}.{seamed}", vars(self)[own]))
            return super().probe_capabilities()

    def _hyprland_protocols_ready(self):
        raise NotImplementedError

    def _kwin_authorized(self):
        raise NotImplementedError

    def backend_name(self):
        return self._ask("backend")

    def capture(self, spec, *, out_dir, scale_long_edge, include_pointer, copy_meta_to=(), reserved_dirs=(),
                region=None):
        return [capturelib._shot(raw) for raw in self._ask(
            "capture", str(spec), out_dir, scale_long_edge, include_pointer, list(copy_meta_to), list(reserved_dirs),
            capturelib._raw_region(region))]

    def list_monitors(self):
        try:
            return monitorslib.list_monitors()
        except monitorslib.MonitorError as exc:
            raise self._mapping(exc) from exc

    def _mapping(self, exc):
        return DesktopError(code="DISPLAY_MAPPING_UNKNOWN", message=str(exc), category="capture", retryable=True,
                            suggested_action="Refresh the screen layout and try again.",
                            backend=compositorlib.current().display_backend)

    def topology_id(self):
        return monitorslib.topology_id(self.list_monitors())

    def describe_monitors(self):
        return monitorslib.describe()

    def find_monitor(self, x, y):
        return monitorslib.find_monitor(x, y, self.list_monitors())

    def to_global(self, x, y, *, monitor=None, shot=None, dirs=None, guard_age=0.0):
        return tuple(call("capture.to_global", x, y, *capturelib._place(monitor, shot, dirs), guard_age))

    def resolve_region(self, x, y, width, height, *, monitor=None, shot=None, dirs=None):
        return capturelib._region_tuple(
            call("capture.region", [x, y, width, height], *capturelib._place(monitor, shot, dirs)))

    def load_shot(self, shot_id, dirs):
        return capturelib._shot(call("capture.load", shot_id or "", list(dirs)))

    save_meta = staticmethod(capturelib.save_meta)
    oversize_note = staticmethod(capturelib.oversize_note)


class NativeClipboard:
    def __init__(self, provider):
        self._provider = provider

    def save(self):
        saved = self._provider._ask("clipboard_save")
        return saved and Saved(saved[0], b64decode(saved[1]))

    def put_text(self, text):
        self._provider._ask("clipboard_put", text)

    def restore(self, saved):
        self._provider._ask("clipboard_restore", saved and [saved.mime, b64encode(saved.data).decode()])


class RustInputProvider(_Part):
    module = "input"

    def __init__(self, cfg, *, gate=None, client=None, client_factory=None):
        super().__init__(cfg, gate=gate, client=client, client_factory=client_factory)
        self.clipboard = NativeClipboard(self)

    def ensure(self, keyboard=False, pointer=False, relative=False):
        return self._ask("ensure", keyboard, pointer, relative)

    @property
    def position(self):
        at = self._ask("position")
        return at and tuple(at)

    def move(self, x, y, smooth=None):
        return tuple(self._ask("move_to", x, y, smooth))

    def move_by(self, dx, dy):
        return tuple(self._ask("move_by", dx, dy))

    def click(self, button="left", count=1, hold_ms=None):
        try:
            self._ask("click", button, count, hold_ms)
        except DesktopError as exc:
            if exc.backend == "desktop.input":
                raise inputlib.InputError(exc.message) from exc
            raise

    def drag(self, x, y, to_x, to_y, button="left"):
        self._ask("drag", x, y, to_x, to_y, button)

    def scroll(self, amount, horizontal=False):
        self._ask("scroll", amount, horizontal)

    def mouse_down(self, button="left"):
        self._ask("button", button, True)

    def mouse_up(self, button="left"):
        self._ask("button", button, False)

    def key(self, combo):
        self._ask("key", combo)

    def key_down(self, combo):
        self._ask("hold_key", combo, True)

    def key_up(self, combo):
        self._ask("hold_key", combo, False)

    def type_text(self, text, raw=False, restore_clipboard=True):
        return self._ask("type_text", text, raw, restore_clipboard)

    def held(self):
        return self._ask("held")

    def release_all(self):
        return self._ask("release_all")

    def take_auto_released(self):
        return self._ask("auto_released")


RustKeyboardInputProvider = RustInputProvider


class RustAccessibilityProvider(_Part, uitreelib.UiTree):
    module = "tree"
    _last = None

    def _ask(self, name, *args):
        return call(f"tree.{name}", self._number, sessionctx.given(), list(args))

    def dump(self, target="focused", interactive_only=True, max_nodes=400):
        self._last = uitreelib._dump(self._ask("dump", target, interactive_only, max_nodes), ACCESSIBILITY_BACKEND)
        return self._last

    def focused_window(self):
        return tuple(self._ask("focused"))

    def windows(self):
        return [uitreelib._window(raw) for raw in self._ask("list")]

    def click(self, node_id, action="click"):
        return self._ask("click", node_id, action)

    def set_text(self, node_id, text):
        return self._ask("set_text", node_id, text)

    def describe_dump(self, dump):
        return uitreelib.describe(dump)

    def describe_windows(self, windows):
        return uitreelib.describe_windows(windows)
