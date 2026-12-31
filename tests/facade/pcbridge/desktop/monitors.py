import dataclasses
from dataclasses import dataclass

from .._rust import call, seam

TOPOLOGY_VERSION = "v1"


class MonitorError(RuntimeError):
    pass


@dataclass(frozen=True)
class Monitor:
    index: int
    connector: str
    x: int
    y: int
    width: int
    height: int
    scale: float
    primary: bool
    name: str = ""
    transform: int = 0
    serial: str = ""
    platform_x: int | None = None
    platform_y: int | None = None
    physical_layout: bool = False
    primary_is_focus: bool = False

    @property
    def platform(self):
        return (self.x if self.platform_x is None else self.platform_x,
                self.y if self.platform_y is None else self.platform_y)

    pixel_ratio = property(lambda self: call("monitors.pixels", _sent([self]), [])[0])
    source_pixel_size = property(lambda self: tuple(call("monitors.pixels", _sent([self]), [])[1]))
    bbox = property(lambda self: (self.x, self.y, self.x + self.width, self.y + self.height))
    center = property(lambda self: (self.x + self.width // 2, self.y + self.height // 2))

    def contains(self, x, y):
        return find_monitor(x, y, [self]) is not None

    def describe(self):
        return call("monitors.describe_one", _sent([self]), [])


def _sent(monitors):
    # A test that replaces the layout's name as well lists anything at all.
    monitors = [m if hasattr(m, "connector") else Monitor(i, "?", 0, 0, 1, 1, 1.0, False)
                for i, m in enumerate(monitors, 1)]
    return [{**vars(m), "platform_x": m.platform[0], "platform_y": m.platform[1]} for m in monitors]


def _table(raw):
    return [Monitor(**m) for m in raw]


def _ask(name, *args):
    return call(f"monitors.{name}", *args, error=MonitorError)


@seam("monitors.list", args=lambda: ((), {"use_cache": False}), result=_sent)
def list_monitors(use_cache=True):
    return _table(_ask("list", use_cache))


def invalidate_cache():
    _ask("forget")


class _Raw(dict):
    """What a compositor answered, before Rust reads it."""


def _mutter_state(data):
    return _Raw(kind="from_mutter", data=data)


def _kscreen_state(data):
    return _Raw(kind="from_kscreen", data=data)


def _hyprland_state(data):
    return _Raw(kind="from_hyprland", data=data)


def resolve_state(state):
    if isinstance(state, _Raw):
        return _table(_ask(state["kind"], state["data"]))
    return _table(_ask("resolve_state", state))


@seam("monitors.from_mutter", result=_sent)
def _from_mutter():
    raise NotImplementedError


@seam("monitors.from_kscreen", result=_sent)
def _from_kscreen():
    raise NotImplementedError


@seam("monitors.from_xrandr", result=_sent)
def _from_xrandr():
    raise NotImplementedError


def _given(mons):
    return list_monitors() if mons is None else mons


def round_half_away(value):
    return int(value + 0.5) if value >= 0 else -int(-value + 0.5)


def _ordered(mons):
    """Numbered from the left, as `resolve_state` does it."""
    return [dataclasses.replace(m, index=i) for i, m in enumerate(sorted(mons, key=lambda m: (m.x, m.y)), 1)]


@seam("monitors.topology_id", ask=lambda now: now())
def topology_id(mons=None):
    return _ask("topology_id", _sent(_given(mons)), [])


def canvas_size(mons=None):
    return tuple(_ask("canvas_size", _sent(_given(mons)), []))


def platform_origin(mons=None):
    return tuple(_ask("platform_origin", _sent(_given(mons)), []))


def resolve(spec, mons=None):
    if isinstance(spec, bool):
        raise MonitorError(f"Invalid monitor: {spec!r}")
    return Monitor(**_ask("find", _sent(_given(mons)), ["" if spec is None else str(spec)]))


def primary(mons=None):
    return resolve(None, mons)


def to_global(x, y, monitor=None, mons=None):
    if monitor is None:
        return x, y
    m = resolve(monitor, mons)
    return m.x + x, m.y + y


def find_monitor(x, y, mons=None):
    raw = _ask("at", _sent(_given(mons)), [x, y])
    return raw and Monitor(**raw)


def describe():
    return _ask("describe")
