import io
from base64 import b64decode, b64encode
from dataclasses import dataclass, field
from typing import Any

from .._rust import call

MAX_FRAMES, DEFAULT_FRAMES, TOTAL_PIXELS = 12, 6, 4 * 1536 * 864
FRAME_BYTES, TOTAL_BYTES = 1_500_000, 6_000_000
SHEET_MAX_FRAMES, SHEET_LONG_EDGE, SHEET_MAX_PIXELS, SHEET_LABEL = 24, 2048, 2048 * 1536, 20
WAIT_MAX_SECONDS, QUIET_MS, WAIT_POLL_SECONDS = 95, 1000, 0.1


def _ask(name, *args):
    return call(f"frames.{name}", *args, error=ValueError)


@dataclass(frozen=True)
class Scope:
    region: tuple[int, int, int, int] | None = None
    monitors: frozenset[int] = frozenset()

    def _sent(self):
        return {"region": self.region and list(self.region), "monitors": sorted(self.monitors)}

    def changed(self, line):
        return _ask("changed", self._sent(), line)


def _scope(raw):
    return Scope(raw["region"] and tuple(raw["region"]), frozenset(raw["monitors"]))


@dataclass
class Pick:
    line: dict[str, Any]
    why: str
    asked_ms: float | None = None

    @property
    def number(self):
        return self.line["n"]


def _picks(raw):
    return [Pick(p["line"], p["why"]) for p in raw]


def areas_of(entries, *, key="index"):
    return {number: tuple(area) for number, area in _ask("areas_of", list(entries), key)}


def scope_for(areas, region, monitor):
    return _scope(_ask("scope_for", [[n, list(a)] for n, a in areas.items()], region and list(region), monitor))


def window(index, start_ms, end_ms):
    return _ask("window", index, start_ms, end_ms)


def shown_at(index, at_ms, monitor):
    picks = at_times(index, [at_ms], Scope(monitors=frozenset({monitor})))
    return picks[0].line if picks else None


def at_times(index, times, scope):
    return _picks(_ask("at_times", index, times, scope._sent()))


def in_range(index, scope, count):
    return _picks(_ask("in_range", index, scope._sent(), count))


def changes(index, scope, count):
    return _picks(_ask("changes", index, scope._sent(), count))


def change_bursts(index, scope):
    return _ask("bursts", index, scope._sent())


def timeline(index, scope, *, lines=40):
    return _ask("timeline", index, scope._sent())


def clock(wall_ms):
    return _ask("clock", wall_ms)


def label(line):
    return _ask("label", line)


def crop_box(meta, region, picture):
    if region is None:
        return None
    left, top, width, height = _ask("crop", meta, list(region), picture)
    return left, top, left + width, top + height


def fit(width, height, long_edge, max_pixels):
    return tuple(call("picture.fitting", (width, height), long_edge or 1 << 31, max_pixels))


def frame_budget(count, max_pixels):
    return _ask("pixel_budget", count, max_pixels)


def open_picture(png):
    from PIL import Image

    image = Image.open(io.BytesIO(png))
    image.load()
    return image.convert("RGB")


def _png(image):
    out = io.BytesIO()
    image.save(out, format="PNG")
    return b64encode(out.getvalue()).decode()


def encode(image, *, long_edge, max_pixels, max_bytes=FRAME_BYTES):
    data, size = _ask("encode", _png(image), long_edge, max_pixels, max_bytes)
    return b64decode(data), tuple(size)


def cut(png, meta, region):
    return open_picture(b64decode(_ask("cut", b64encode(png).decode(), meta, region and list(region))))


@dataclass
class Spend:
    pictures: int = 0
    bytes: int = 0
    refused: list[str] = field(default_factory=list)

    def _seen(self, size=0, left=1):
        return _ask("spent", {"pictures": self.pictures, "bytes": self.bytes}, size, left)

    def room(self, size):
        return self._seen(size)[0][0]

    def full(self):
        return self._seen()[0][1]

    def share(self, left):
        return self._seen(left=left)[0][2]

    def take(self, size):
        now = self._seen(size)[1]
        self.pictures, self.bytes = now["pictures"], now["bytes"]


def sheet(cells):
    data, size, columns = _ask("sheet", [[_png(image), text] for image, text in cells])
    return b64decode(data), tuple(size), columns


@dataclass
class WaitResult:
    event: str
    line: dict[str, Any] | None
    waited_s: float
    changes: int


class ChangeWait:
    def __init__(self, scope, until, quiet_ms, now_ms):
        if until not in ("start", "stop"):
            raise ValueError("until must be 'start' or 'stop'")
        self._state = _ask("wait_new", scope._sent(), until == "start", quiet_ms, now_ms)

    def feed(self, lines, now_ms):
        done, self._state = _ask("wait_feed", self._state, lines, now_ms)
        return done and WaitResult(done["event"], done["line"], done["seconds"], done["changes"])
