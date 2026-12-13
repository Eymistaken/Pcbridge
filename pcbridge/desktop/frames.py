"""Frames of a recording or of the screen history: which, cropped how, and
how many fit in one answer.

Stage V3 of docs/dev/screen-recording-plan.md (`screen_frames`). The native
helper keeps the frames and rebuilds one on request (`capture.buffer_frame`,
`capture.record_frame`); this module only decides which frames to ask for,
cuts and scales what comes back, and lays out a contact sheet. It knows no
helper and no device, so every rule here is tested without a screen.

THE INDEX
    One line per frame, from the history (`capture.buffer_index`) or from a
    recording's `index.jsonl`: `n`, `ms` (since the source started), `wall_ms`,
    `monitor`, `pixels`, `boxes` (changed areas, global canvas), `first`.
    A frame stays on the screen until the next one of its monitor: Mutter
    sends a frame only when something is painted.

ONE COORDINATE SPACE
    Regions are global canvas boxes. `monitor=` and `shot=` are turned into
    one by `capture.to_global()` (through `resolve_region`) before they reach
    this module, never here.

BUDGETS
    An answer carries at most `MAX_FRAMES` pictures, together at most
    `TOTAL_PIXELS` pixels and `TOTAL_BYTES` bytes of PNG, each at most
    `FRAME_BYTES`; more frames means smaller ones. A contact sheet is one
    picture of at most `SHEET_MAX_FRAMES` frames within `SHEET_LONG_EDGE`.
    A client that is sent more refuses the whole answer, so the budget is
    kept here, not hoped for.

NOT CLICK TARGETS
    These pictures show the past. They get no `shot=` id: acting on them
    needs a fresh `screen_capture` (the 2026-08-03 accident, a click from a
    69-second-old screenshot).
"""

from __future__ import annotations

import io
import math
import time
from dataclasses import dataclass, field
from typing import Any, Iterable

#: Pictures in one answer at most.
MAX_FRAMES = 12
#: Pictures when the agent names no count.
DEFAULT_FRAMES = 6
#: All pictures of one answer together, in pixels: four full screenshots.
TOTAL_PIXELS = 4 * 1536 * 864
#: One picture's PNG at most; a larger one is scaled down until it fits.
FRAME_BYTES = 1_500_000
#: All pictures of one answer together, in PNG bytes (base64 adds a third).
TOTAL_BYTES = 6_000_000
#: Frames on one contact sheet at most, and the sheet's longest edge.
SHEET_MAX_FRAMES = 24
SHEET_LONG_EDGE = 2048
SHEET_MAX_PIXELS = 2048 * 1536
#: Height of the label strip under each frame of a sheet.
SHEET_LABEL = 20
#: The longest a wait may block: no call may take 110 s.
WAIT_MAX_SECONDS = 95
#: A region counts as still after this long without a change, by default.
QUIET_MS = 1000
#: How often a wait reads the history's new lines.
WAIT_POLL_SECONDS = 0.1

Rect = tuple[int, int, int, int]


# ------------------------------------------------------------------ boxes
def _rect(value: Any) -> Rect | None:
    if not isinstance(value, (list, tuple)) or len(value) != 4:
        return None
    try:
        x, y, w, h = (int(v) for v in value)
    except (TypeError, ValueError):
        return None
    return (x, y, w, h) if w > 0 and h > 0 else None


def intersects(a: Rect, b: Rect) -> bool:
    return a[0] < b[0] + b[2] and b[0] < a[0] + a[2] and a[1] < b[1] + b[3] and b[1] < a[1] + a[3]


def contains(outer: Rect, inner: Rect) -> bool:
    return (outer[0] <= inner[0] and outer[1] <= inner[1]
            and inner[0] + inner[2] <= outer[0] + outer[2]
            and inner[1] + inner[3] <= outer[1] + outer[3])


def ms(line: dict[str, Any]) -> float:
    try:
        return float(line.get("ms") or 0.0)
    except (TypeError, ValueError):
        return 0.0


def number(line: dict[str, Any]) -> int:
    try:
        return int(line.get("n") or 0)
    except (TypeError, ValueError):
        return 0


def monitor_of(line: dict[str, Any]) -> int:
    try:
        return int(line.get("monitor") or 0)
    except (TypeError, ValueError):
        return 0


@dataclass(frozen=True)
class Scope:
    """Which frames count: those of `monitors` (all when empty), and for
    changes only those whose boxes touch `region` (global canvas)."""

    region: Rect | None = None
    monitors: frozenset[int] = frozenset()

    def holds(self, line: dict[str, Any]) -> bool:
        return not self.monitors or monitor_of(line) in self.monitors

    def changed(self, line: dict[str, Any]) -> bool:
        """The frame changed something inside the scope."""
        if line.get("first") or not int(line.get("pixels") or 0) or not self.holds(line):
            return False
        if self.region is None:
            return True
        return any(
            box is not None and intersects(box, self.region)
            for box in (_rect(raw) for raw in line.get("boxes") or [])
        )


def scope_for(areas: dict[int, Rect], region: Rect | None,
              monitor: int | None) -> Scope:
    """The scope of a region (the monitor it lies in) or a monitor.

    `areas` maps each monitor (or a recording's track) to its box on the
    global canvas. A region that lies in none of them is refused: its frames
    do not exist, and a silent empty answer would read as "nothing moved".
    """
    if region is not None:
        found = [index for index, area in areas.items() if contains(area, region)]
        if not found:
            touching = [index for index, area in areas.items() if intersects(area, region)]
            if touching:
                raise ValueError(
                    f"the region {list(region)} crosses the edge of what was recorded "
                    f"({_areas_text(areas)}): give one inside a single monitor"
                )
            raise ValueError(
                f"the region {list(region)} lies outside what was recorded "
                f"({_areas_text(areas)})"
            )
        return Scope(region=region, monitors=frozenset(found[:1]))
    if monitor is not None:
        if monitor not in areas:
            raise ValueError(
                f"monitor {monitor} is not in this source ({_areas_text(areas)})"
            )
        return Scope(monitors=frozenset({monitor}))
    return Scope()


def _areas_text(areas: dict[int, Rect]) -> str:
    return ", ".join(f"monitor {index}: {list(area)}" for index, area in sorted(areas.items()))


def areas_of(entries: Iterable[dict[str, Any]], *, key: str = "index") -> dict[int, Rect]:
    """Monitor number -> global box, from the history's `monitors` (`index`)
    or a recording's `tracks` (`monitor`)."""
    found: dict[int, Rect] = {}
    for entry in entries:
        if not isinstance(entry, dict):
            continue
        rect = _rect(entry.get("desktop_rect"))
        try:
            index = int(entry.get(key))
        except (TypeError, ValueError):
            continue
        if rect is not None:
            found.setdefault(index, rect)
    return found


# -------------------------------------------------------------- selection
def window(index: list[dict[str, Any]], start_ms: float | None,
           end_ms: float | None) -> list[dict[str, Any]]:
    """The lines inside [start_ms, end_ms], either end open."""
    return [line for line in index
            if (start_ms is None or ms(line) >= start_ms)
            and (end_ms is None or ms(line) <= end_ms)]


def shown_at(index: list[dict[str, Any]], at_ms: float, monitor: int) -> dict[str, Any] | None:
    """The frame of `monitor` on the screen at `at_ms`: the last one painted
    at or before it, or the first one when it is earlier than every frame."""
    best: dict[str, Any] | None = None
    first: dict[str, Any] | None = None
    for line in index:
        if monitor_of(line) != monitor:
            continue
        if first is None or ms(line) < ms(first):
            first = line
        if ms(line) <= at_ms and (best is None or ms(line) >= ms(best)):
            best = line
    return best if best is not None else first


@dataclass
class Pick:
    """A frame chosen for an answer, and why."""

    line: dict[str, Any]
    why: str
    asked_ms: float | None = None

    @property
    def number(self) -> int:
        return number(self.line)


def at_times(index: list[dict[str, Any]], times: list[float], scope: Scope) -> list[Pick]:
    """For each time, the frame shown then on each monitor of the scope."""
    monitors = sorted(scope.monitors or {monitor_of(line) for line in index})
    picks: list[Pick] = []
    for at in times:
        for monitor in monitors:
            line = shown_at(index, at, monitor)
            if line is not None:
                why = (f"shown at {at / 1000:.3f} s" if ms(line) <= at else
                       f"the first frame ({at / 1000:.3f} s is before it)")
                picks.append(Pick(line, why, asked_ms=at))
    return picks


def spread(lines: list[dict[str, Any]], count: int) -> list[dict[str, Any]]:
    """`count` lines evenly over `lines`, the first and the last included."""
    if count <= 0 or not lines:
        return []
    if len(lines) <= count:
        return list(lines)
    if count == 1:
        return [lines[0]]
    step = (len(lines) - 1) / (count - 1)
    return [lines[round(i * step)] for i in range(count)]


def in_range(index: list[dict[str, Any]], scope: Scope, count: int) -> list[Pick]:
    """Frames spread evenly over a range (already cut with `window`)."""
    lines = [line for line in index if scope.holds(line)]
    return [Pick(line, "evenly spread") for line in spread(lines, count)]


def change_bursts(index: list[dict[str, Any]], scope: Scope,
                  gap_ms: float = 250.0) -> list[dict[str, Any]]:
    """Frames that changed something in the scope, per monitor, grouped into
    bursts: frames less than `gap_ms` apart belong together."""
    by_monitor: dict[int, list[dict[str, Any]]] = {}
    for line in index:
        if scope.changed(line) and ms(line) >= 0:
            by_monitor.setdefault(monitor_of(line), []).append(line)
    found: list[dict[str, Any]] = []
    for monitor, lines in by_monitor.items():
        current: dict[str, Any] | None = None
        for line in lines:
            if current is None or ms(line) - current["end_ms"] > gap_ms:
                current = {"monitor": monitor, "start_ms": ms(line), "end_ms": ms(line),
                           "frames": 0, "pixels": 0, "boxes": [], "lost": 0,
                           "first": line, "last": line, "peak": line}
                found.append(current)
            current["end_ms"] = ms(line)
            current["frames"] += 1
            current["last"] = line
            pixels = int(line.get("pixels") or 0)
            current["pixels"] = max(current["pixels"], pixels)
            current["lost"] += int(line.get("lost") or 0)
            current["boxes"].extend(line.get("boxes") or [])
            if pixels > int(current["peak"].get("pixels") or 0):
                current["peak"] = line
    found.sort(key=lambda burst: (burst["start_ms"], burst["monitor"]))
    return found


def changes(index: list[dict[str, Any]], scope: Scope, count: int) -> list[Pick]:
    """The frames where something changed, within `count`.

    In this order of need: the frame just before the first change (what it
    looked like), the frame of each burst's largest change (largest bursts
    first), then each burst's last frame (where it settled), and with the
    room left, changed frames spread evenly over the bursts (a long
    animation is one burst, and two frames of it show little). Returned in
    time order.
    """
    found = change_bursts(index, scope)
    if not found or count <= 0:
        return []
    chosen: dict[int, Pick] = {}

    def take(line: dict[str, Any], why: str) -> None:
        if len(chosen) < count and number(line) not in chosen:
            chosen[number(line)] = Pick(line, why)

    first = found[0]
    earlier = [line for line in index
               if monitor_of(line) == first["monitor"] and ms(line) < first["start_ms"]]
    if earlier and count > 1:
        take(earlier[-1], "before the first change")
    ranked = sorted(range(len(found)), key=lambda at: found[at]["pixels"], reverse=True)
    for at in ranked:
        burst = found[at]
        span = (f"{burst['start_ms'] / 1000:.3f}-{burst['end_ms'] / 1000:.3f} s"
                if burst["frames"] > 1 else f"{burst['start_ms'] / 1000:.3f} s")
        take(burst["peak"], f"largest change of the burst at {span}")
    for at in ranked:
        burst = found[at]
        if burst["frames"] > 1:
            take(burst["last"], "where the burst settled")
    if len(chosen) < count:
        changed = sorted((line for line in index if scope.changed(line) and ms(line) >= 0),
                         key=lambda line: (ms(line), number(line)))
        spare = [line for line in changed if number(line) not in chosen]
        for line in spread(spare, count - len(chosen)):
            take(line, "during the change")
    return sorted(chosen.values(), key=lambda pick: (ms(pick.line), pick.number))


# ------------------------------------------------------------------- text
def clock(wall_ms: Any) -> str:
    """Local wall-clock time of a frame, to the millisecond."""
    try:
        value = float(wall_ms) / 1000.0
    except (TypeError, ValueError):
        return "?"
    if value <= 0:
        return "?"
    return time.strftime("%H:%M:%S", time.localtime(value)) + f".{int(value * 1000) % 1000:03d}"


def label(line: dict[str, Any]) -> str:
    """How a frame is named on a sheet: its time in the source."""
    return f"{ms(line) / 1000:.3f} s  #{number(line)}"


def timeline(index: list[dict[str, Any]], scope: Scope, *, lines: int = 40) -> str:
    """The motion in the scope as text: one line per burst of change."""
    found = change_bursts(index, scope)
    if not found:
        where = f" inside {list(scope.region)}" if scope.region else ""
        return f"Nothing changed{where} in this span."
    out = []
    for burst in found[:lines]:
        area = _union([_rect(raw) for raw in burst["boxes"]])
        span = (f"{burst['start_ms'] / 1000:.3f} s" if burst["frames"] == 1 else
                f"{burst['start_ms'] / 1000:.3f}-{burst['end_ms'] / 1000:.3f} s")
        where = f" in [{', '.join(str(v) for v in area)}]" if area else ""
        lost = f", {burst['lost']} frame(s) skipped" if burst["lost"] else ""
        out.append(
            f"- {span} ({clock(burst['first'].get('wall_ms'))}) · monitor {burst['monitor']} · "
            f"{burst['frames']} frame(s), up to {burst['pixels']} px changed{where}{lost} "
            f"· frames #{number(burst['first'])}-#{number(burst['last'])}"
        )
    if len(found) > lines:
        out.append(f"- … {len(found) - lines} more burst(s); narrow the range or the region")
    return "\n".join(out)


def _union(boxes: list[Rect | None]) -> Rect | None:
    real = [box for box in boxes if box is not None]
    if not real:
        return None
    x0 = min(box[0] for box in real)
    y0 = min(box[1] for box in real)
    x1 = max(box[0] + box[2] for box in real)
    y1 = max(box[1] + box[3] for box in real)
    return (x0, y0, x1 - x0, y1 - y0)


# ------------------------------------------------------------------ pictures
def crop_box(meta: dict[str, Any], region: Rect | None,
             picture: tuple[int, int]) -> tuple[int, int, int, int] | None:
    """`region` (global canvas) as a pixel box of the frame's picture, rounded
    outwards; None for the whole picture, or when the region misses it.

    `meta` is what the helper answered with the frame: `desktop_rect` (where
    the picture is on the canvas) and `pixel_size`.
    """
    if region is None:
        return None
    rect = _rect(meta.get("desktop_rect"))
    if rect is None or not intersects(rect, region):
        raise ValueError("the region is not on this frame")
    width, height = picture
    sx, sy = width / rect[2], height / rect[3]
    left = max(0, math.floor((region[0] - rect[0]) * sx))
    top = max(0, math.floor((region[1] - rect[1]) * sy))
    right = min(width, math.ceil((region[0] + region[2] - rect[0]) * sx))
    bottom = min(height, math.ceil((region[1] + region[3] - rect[1]) * sy))
    if right <= left or bottom <= top:
        raise ValueError("the region is not on this frame")
    return (left, top, right, bottom)


def fit(width: int, height: int, long_edge: int, max_pixels: int) -> tuple[int, int]:
    """Scaled down (never up) so the long edge and the area fit."""
    ratio = 1.0
    if long_edge > 0:
        ratio = min(ratio, long_edge / max(width, height))
    if max_pixels > 0 and width * height * ratio * ratio > max_pixels:
        ratio = math.sqrt(max_pixels / (width * height))
    if ratio >= 1.0:
        return (width, height)
    return (max(1, int(width * ratio)), max(1, int(height * ratio)))


def frame_budget(count: int, max_pixels: int) -> int:
    """The pixels one picture may have when `count` go in one answer."""
    count = max(1, count)
    share = TOTAL_PIXELS // count
    return min(max_pixels, share) if max_pixels > 0 else share


def open_picture(png: bytes):
    from PIL import Image

    image = Image.open(io.BytesIO(png))
    image.load()
    return image.convert("RGB")


def encode(image, *, long_edge: int, max_pixels: int,
           max_bytes: int = FRAME_BYTES) -> tuple[bytes, tuple[int, int]]:
    """PNG bytes within the size and byte limits; smaller tries until it fits."""
    from PIL import Image

    size = fit(image.width, image.height, long_edge, max_pixels)
    for _ in range(8):
        scaled = image if size == (image.width, image.height) else image.resize(size, Image.LANCZOS)
        out = io.BytesIO()
        scaled.save(out, format="PNG", optimize=False)
        data = out.getvalue()
        if len(data) <= max_bytes or min(size) <= 16:
            return data, size
        size = (max(1, int(size[0] * 0.8)), max(1, int(size[1] * 0.8)))
    return data, size


def cut(png: bytes, meta: dict[str, Any], region: Rect | None):
    """The frame as an image, cropped to `region` when one is given."""
    image = open_picture(png)
    box = crop_box(meta, region, (image.width, image.height))
    return image.crop(box) if box is not None else image


@dataclass
class Rendered:
    data: bytes
    size: tuple[int, int]


@dataclass
class Spend:
    """What an answer's pictures have used of the budget."""

    pictures: int = 0
    bytes: int = 0
    refused: list[str] = field(default_factory=list)

    def room(self, size: int) -> bool:
        return self.pictures < MAX_FRAMES and self.bytes + size <= TOTAL_BYTES

    def full(self) -> bool:
        return self.pictures >= MAX_FRAMES or self.bytes >= TOTAL_BYTES - 16_384

    def share(self, left: int) -> int:
        """Bytes the next picture may take so that `left` pictures still fit."""
        return max(16_384, min(FRAME_BYTES, (TOTAL_BYTES - self.bytes) // max(1, left)))

    def take(self, size: int) -> None:
        self.pictures += 1
        self.bytes += size


def sheet(cells: list[tuple[Any, str]]) -> tuple[bytes, tuple[int, int], int]:
    """Many frames in one picture, each with its label drawn under it.

    `cells` are (PIL image, label) in order. Returns the PNG, its size and the
    number of columns. Every cell gets the same box, the largest frame's
    aspect; the sheet stays within `SHEET_LONG_EDGE` and `SHEET_MAX_PIXELS`.
    """
    from PIL import Image, ImageDraw, ImageFont

    count = len(cells)
    if not count:
        raise ValueError("no frames for a contact sheet")
    aspect = max(image.width for image, _ in cells) / max(image.height for image, _ in cells)
    columns = max(1, min(count, round(math.sqrt(count * 1.6 / max(aspect, 0.25)))))
    rows = math.ceil(count / columns)
    # The widest cell that keeps the whole sheet within both limits.
    cell_w = SHEET_LONG_EDGE // columns
    for _ in range(64):
        cell_h = max(1, round(cell_w / aspect))
        width, height = columns * cell_w, rows * (cell_h + SHEET_LABEL)
        if max(width, height) <= SHEET_LONG_EDGE and width * height <= SHEET_MAX_PIXELS:
            break
        cell_w = max(16, int(cell_w * 0.9))
    cell_h = max(1, round(cell_w / aspect))
    width, height = columns * cell_w, rows * (cell_h + SHEET_LABEL)
    canvas = Image.new("RGB", (width, height), (32, 32, 32))
    draw = ImageDraw.Draw(canvas)
    try:
        font = ImageFont.load_default(size=14)
    except TypeError:  # Pillow before 10.1
        font = ImageFont.load_default()
    for at, (image, text) in enumerate(cells):
        column, row = at % columns, at // columns
        x0, y0 = column * cell_w, row * (cell_h + SHEET_LABEL)
        thumb = image.copy()
        thumb.thumbnail((cell_w - 2, cell_h - 2), Image.LANCZOS)
        canvas.paste(thumb, (x0 + (cell_w - thumb.width) // 2, y0 + (cell_h - thumb.height) // 2))
        draw.rectangle([x0, y0 + cell_h, x0 + cell_w - 1, y0 + cell_h + SHEET_LABEL - 1],
                       fill=(0, 0, 0))
        draw.text((x0 + 4, y0 + cell_h + 3), text, fill=(255, 255, 255), font=font)
    out = io.BytesIO()
    canvas.save(out, format="PNG")
    return out.getvalue(), (width, height), columns


# ---------------------------------------------------------------- waiting
@dataclass
class WaitResult:
    event: str  # "started" | "stopped" | "timeout"
    line: dict[str, Any] | None
    waited_s: float
    changes: int


class ChangeWait:
    """Decide, from the history's new lines, when a region starts or stops
    changing.

    `start`: the first new frame that changes something in the scope.
    `stop`: once the scope has gone `quiet_ms` without a change, counted on
    the wall clock (a still screen sends no frames, so the frames' own time
    cannot tell how long it has been still). A scope that is still from the
    start stops after `quiet_ms`.
    """

    def __init__(self, scope: Scope, until: str, quiet_ms: int, now_ms: float) -> None:
        if until not in ("start", "stop"):
            raise ValueError("until must be 'start' or 'stop'")
        self.scope = scope
        self.until = until
        self.quiet_ms = max(50, int(quiet_ms))
        self.began_ms = now_ms
        self.last_change_ms = now_ms
        self.last_change: dict[str, Any] | None = None
        self.changes = 0

    def feed(self, lines: list[dict[str, Any]], now_ms: float) -> WaitResult | None:
        for line in lines:
            if not self.scope.changed(line):
                continue
            self.changes += 1
            if self.until == "start":
                return WaitResult("started", line, (now_ms - self.began_ms) / 1000.0, self.changes)
            try:
                wall = float(line.get("wall_ms") or now_ms)
            except (TypeError, ValueError):
                wall = now_ms
            self.last_change_ms = max(self.last_change_ms, wall)
            self.last_change = line
        if self.until == "stop" and now_ms - self.last_change_ms >= self.quiet_ms:
            return WaitResult("stopped", self.last_change, (now_ms - self.began_ms) / 1000.0,
                              self.changes)
        return None
