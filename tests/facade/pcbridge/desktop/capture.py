import dataclasses
import re
import time
from base64 import b64decode, b64encode
from dataclasses import dataclass
from pathlib import Path

from .._rust import asked, call, seam
from . import compositor as compositorlib  # noqa: F401 - patched by tests
from . import monitors as monitorslib
from ._parts import fake, own
from .errors import DesktopError, ErrorCode

SHOT_ID_RE = re.compile(r"^(?:m\d{1,2}|win)-[0-9a-f]{6}$")
META_SUFFIX, STAGING_PREFIX, STAGING_ABANDONED_SECONDS = ".json", ".staging-", 600
CLIENT_MAX_LONG_EDGE, REGION_MIN_EDGE, DEFAULT_MAX_PIXELS = 1568, 16, 1536 * 864
COORDINATE_SPACE = "pcbridge-canvas/logical"
PIL_AVAILABLE, PIL_IMPORT_ERROR = True, ""


class CaptureError(RuntimeError):
    pass


class ShotLayoutChanged(CaptureError):
    pass


def _ask(name, *args):
    """Errors as this module had them; the provider keeps the typed ones."""
    try:
        return call(f"capture.{name}", *args)
    except DesktopError as exc:
        if exc.code == ErrorCode.DISPLAY_CHANGED:
            raise ShotLayoutChanged(exc.message) from exc
        if exc.backend and exc.backend.startswith(("pcbridge.shot", "linux.")) and exc.code != ErrorCode.TARGET_MISMATCH:
            raise CaptureError(exc.message) from exc
        raise


def _tuple(value):
    return None if value is None else tuple(value)


@dataclass(frozen=True)
class Shot:
    path: Path
    monitor: monitorslib.Monitor | None
    offset: tuple[int, int] | None
    size: tuple[int, int]
    scaled: tuple[int, int]
    scale: float
    id: str = ""
    taken_at: float = 0.0
    desktop_size: tuple[int, int] | None = None
    topology: str = ""
    region: bool = False

    def _seen(self):
        return call("capture.shot", _raw(self))

    label = property(lambda self: self._seen()["label"])
    age = property(lambda self: self._seen()["age"])
    desktop_units = property(lambda self: tuple(self._seen()["units"]))
    scale_xy = property(lambda self: tuple(self.meta()["scale_xy"]))

    def meta(self):
        return self._seen()["record"]

    def to_global(self, x, y):
        return _tuple(call("capture.shot_to_global", _raw(self), x, y)[0])

    def covers_image_point(self, x, y):
        return call("capture.shot_to_global", _raw(self), x, y)[1]


def _raw(shot):
    """A shot as Rust reads it, also one that a test made up."""
    fields = {f.name: getattr(shot, f.name, None if f.default is dataclasses.MISSING else f.default)
              for f in dataclasses.fields(Shot)}
    monitor = fields["monitor"]
    return {**fields, "path": str(fields["path"]), "monitor": monitor and monitorslib._sent([monitor])[0]}


def _shot(raw):
    monitor = raw["monitor"]
    return Shot(**{**raw, "path": Path(raw["path"]), "monitor": monitor and monitorslib.Monitor(**monitor),
                   **{name: _tuple(raw[name]) for name in ("offset", "size", "scaled", "desktop_size")}})


def _region_tuple(raw):
    return tuple(raw["area"]), monitorslib.Monitor(**raw["monitor"])


def _raw_region(region):
    return region and {"area": list(region[0]), "monitor": monitorslib._sent([region[1]])[0]}


def _frame(screen, connector):
    import tempfile

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "frame.png"
        began = time.time()
        frame = screen.capture(connector, path)
        at = frame.get("taken_at") if isinstance(frame, dict) else None
        return [b64encode(path.read_bytes()).decode(), at if isinstance(at, (int, float)) else began]


def _guard(screen, what):
    guard = own(screen, "publication_guard", int(what) if what.isdigit() else what)
    return None if guard is None else asked(lambda: guard() and None)


def _screen_recording(screen, *question):
    from ._parts import _recording

    return _recording(screen, *question)


SCREEN = {
    "is_open": lambda s: bool(s.is_open()),
    "set_pointer": lambda s, shown: own(s, "ensure_cursor", shown) and None,
    "frame": _frame,
    "guard": _guard,
    "open": lambda s, pointer: s.start([m.connector for m in monitorslib.list_monitors()], cursor=pointer),
    "close": lambda s: s.close() and None,
    "keep_history": lambda s, wait: own(s, "keep_buffer", force=wait) and None,
    "recording": _screen_recording,
}


def available(screencast=None):
    if screencast is None or not screencast.is_open():
        return False, "the screen share is not open; desktop_unlock opens it (and it closes when the screen locks)"
    return True, ""


class _Closed:
    def is_open(self):
        return False


def capture(monitor="all", out_dir=None, scale_long_edge=1280, include_pointer=True, screencast=None, *,
            copy_meta_to=(), reserved_dirs=(), region=None):
    import tempfile

    return [_shot(raw) for raw in _ask(
        "capture", "all" if monitor is None else str(monitor), out_dir or tempfile.gettempdir(), scale_long_edge,
        include_pointer, fake(SCREEN, screencast or _Closed()), list(copy_meta_to), list(reserved_dirs),
        _raw_region(region))]


def _place(monitor, shot, dirs):
    return None if monitor is None else str(monitor), shot or None, list(dirs or ())


def to_global(x, y, *, monitor=None, shot=None, dirs=None, guard_age=0.0):
    return tuple(_ask("to_global", x, y, *_place(monitor, shot, dirs), guard_age))


def resolve_region(x, y, width, height, *, monitor=None, shot=None, dirs=None):
    return _region_tuple(_ask("region", [x, y, width, height], *_place(monitor, shot, dirs)))


def load_shot(shot_id, dirs):
    return _shot(_ask("load", shot_id, list(dirs)))


def save_meta(shot, out_dir=None):
    return Path(_ask("save_record", _raw(shot), out_dir)) if shot.id else None


def oversized(shot):
    return max(shot.scaled) > CLIENT_MAX_LONG_EDGE


def oversize_note(shot):
    return call("capture.shot", _raw(shot))["oversize_note"]


def legibility_note(shot):
    return call("capture.shot", _raw(shot))["legibility_note"]


def set_max_pixels(value):
    call("capture.set_max_pixels", max(0, int(value)))


def check_source_size(mon, size):
    _ask("check_source_size", monitorslib._sent([mon])[0], size)


def _scaled_size(w, h, long_edge, max_pixels=None):
    limit = call("capture.max_pixels") if max_pixels is None else max_pixels
    return tuple(call("picture.fitting", (w, h), long_edge, limit))


def _frame_box(mon, frame_size, region):
    if region is None:
        return None
    left, top, width, height = call("capture.frame_area", _raw_region((region, mon)), frame_size)
    return left, top, left + width, top + height


@seam("capture.publish", args=lambda source, dest: ((Path(source), Path(dest)), {}), result=lambda _: None)
def _publish_file(source, dest):
    call("capture.publish", source, dest, error=OSError)


def sweep_staging(directory, now=None):
    return call("capture.sweep_staging", directory, time.time() if now is None else now)


def enhanced_png(path):
    data, stats = call("picture.brighten", b64encode(Path(path).read_bytes()).decode())
    return b64decode(data), stats


def _window_region():
    return _region_tuple(_ask_focused())


def _ask_focused(work=None):
    try:
        return call("focused.region", work and asked(lambda: work() and None))
    except DesktopError as exc:
        if exc.code == ErrorCode.TARGET_MISMATCH:
            raise
        raise CaptureError(exc.message) from exc


_kwin_window_region = _window_region
