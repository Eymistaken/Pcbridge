import subprocess  # noqa: F401 - patched by tests
import time
from dataclasses import dataclass

from .._rust import RustError, also, asked, call, seam
from . import compositor as compositorlib  # noqa: F401 - patched by tests
from ._parts import INPUT, WINDOWS, Callables, fake
from ._time import clock
from .errors import DesktopError, ErrorCode

SEARCH_SETTLE, SEARCH_RESULTS, SEARCH_ACTIVATE, SEARCH_COST = 1.2, 1.5, 3.0, 8.0
LAUNCH_OBSERVE, LAUNCH_POLL, LAUNCH_FOCUS_GRACE, LAUNCH_COST, LAUNCH_TIMEOUT = 10.0, 0.1, 1.0, 1.5, 15
SEARCH_TEXT_MAX = 120


class AppError(RuntimeError):
    pass


class NoTimeLeft(AppError):
    pass


class ExtensionFrameUnavailable(RuntimeError):
    def __init__(self, message, *, loaded=True):
        super().__init__(message)
        self.loaded = loaded


@dataclass(frozen=True)
class ShellWindowFrame:
    app: str
    title: str
    box: tuple[int, int, int, int]


@dataclass(frozen=True)
class Entry:
    entry_id: str
    name: str
    no_display: bool
    names: tuple[str, ...] = ()
    alt_names: tuple[str, ...] = ()
    exec_name: str = ""


@dataclass(frozen=True)
class Application:
    text: str
    key: str = ""
    entry: Entry | None = None
    rivals: tuple[str, ...] = ()
    pool: tuple[Entry, ...] = ()


@dataclass(frozen=True)
class Outcome:
    path: str
    note: str
    app: str = ""
    window: str = ""


def _raw_entry(entry):
    return entry and {"id": entry.entry_id, "name": entry.name, "hidden": entry.no_display,
                      "names": list(entry.names), "other_names": list(entry.alt_names), "program": entry.exec_name}


def _entry(raw):
    return raw and Entry(raw["id"], raw["name"], raw["hidden"], tuple(raw["names"]), tuple(raw["other_names"]),
                         raw["program"])


def _raw_app(app):
    app = app or Application("")
    return {"text": app.text, "entry": _raw_entry(app.entry), "rivals": list(app.rivals),
            "all": [_raw_entry(e) for e in app.pool]}


def _pool(pool):
    return [_raw_entry(e) for e in (entries() if pool is None else pool)]


@seam("apps.installed", result=lambda pool: [_raw_entry(e) for e in pool])
def entries():
    return [_entry(raw) for raw in call("apps.installed")]


def _norm(text):
    return call("apps.plain", text)


def find(name, pool=None):
    return _entry(call("apps.find", name, _pool(pool)))


def resolve_application(name, pool=None):
    raw = call("apps.resolve", name, _pool(pool))
    return Application(raw["text"], _norm(raw["text"]), _entry(raw["entry"]), tuple(raw["rivals"]),
                       tuple(_entry(e) for e in raw["all"]))


def _is_app(entry, app):
    return call("apps.is_app", _raw_entry(entry), app)


def _shows(target, app, window):
    return call("apps.is_shown", _raw_app(target), app, window)


def looks_like_gui_launch(command, blocklist, pool=None):
    if pool is None:
        return call("apps.blocked_launch", command, list(blocklist))
    from unittest import mock

    with mock.patch(f"{__name__}.entries", return_value=list(pool)):
        return call("apps.blocked_launch", command, list(blocklist))


@seam("focused.can_activate")
def extension_focus_available():
    return call("focused.can_activate")


@seam("focused.activate")
def activate_window(window):
    return call("focused.activate", window)


def _extension_activate(window):
    return call("focused.activate", window)


also("focused.activate", __name__, "_extension_activate")
_FOCUS_BUS_NAME = "io.github.eymistaken.Pcbridge.WindowFocus"


@seam("focused.window", result=lambda window: window and list(window))
def extension_focused_window():
    window = call("focused.window")
    return window and tuple(window)


@seam("focused.hint")
def compositor_focus_hint():
    return call("focused.hint")


@seam("focused.extension_tells_frames")
def extension_frame_support():
    return call("focused.extension_tells_frames")


@seam("focused.gnome_frame", result=lambda frame: frame and [frame.app, frame.title, list(frame.box)])
def extension_focused_frame():
    try:
        frame = call("focused.gnome_frame")
    except RustError as exc:
        raise ExtensionFrameUnavailable(str(exc), loaded="not running" not in str(exc)) from None
    return frame and ShellWindowFrame(frame[0], frame[1], tuple(int(v) for v in frame[2]))


@seam("focused.kwin")
def _kwin(request):
    raise NotImplementedError


@seam("apps.start", ask=lambda now, entry: now(_entry(entry), LAUNCH_TIMEOUT) and None)
def _gtk_launch(entry, timeout):
    raise NotImplementedError


def _launch_argv(entry):
    return call("apps.in_own_scope", entry.entry_id, ["gtk-launch", entry.entry_id])


def _asked(name, *args):
    try:
        return Outcome(**call(f"apps.{name}", *args))
    except DesktopError as exc:
        if exc.backend == "desktop.budget":
            raise NoTimeLeft(exc.message) from exc
        if exc.code == ErrorCode.TARGET_MISMATCH and "needs a window or application name" in exc.message:
            raise AppError(exc.message) from exc
        raise


def launch_application(target, focused, windows, *, timeout=LAUNCH_TIMEOUT, deadline=None):
    return _asked("launch", _raw_app(target), fake(WINDOWS, Callables(focused, windows)), deadline)


def bring_to_front(window, backend, focused, windows=None, *, settle=SEARCH_SETTLE, deadline=None, pool=None,
                   checkpoint=None):
    from unittest import mock

    args = (window, fake(INPUT, backend), fake(WINDOWS, Callables(focused, windows)), deadline,
            checkpoint and asked(lambda: checkpoint() and None))
    if pool is None:
        return _asked("bring_to_front", *args)
    with mock.patch(f"{__name__}.entries", return_value=list(pool)):
        return _asked("bring_to_front", *args)


def focus(window, backend, focused, settle=SEARCH_SETTLE, *, windows=None, deadline=None):
    return bring_to_front(window, backend, focused, windows, settle=settle, deadline=deadline).note


def prepare(app, backend, focused, windows=None):
    return bring_to_front(app, backend, focused, windows).note


clock(__name__)
_ = time
