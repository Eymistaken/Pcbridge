"""The live pcbridge logo at the top of Home.

Drawn with half blocks: one cell holds two pixels stacked, the upper one in
the cell's foreground color (`▀`) and the lower one in its background, so a
pixel is close to square. The letters are Geist Bold, rasterized with smooth
edges: every pixel says how much of it is ink. Behind them lies a bloom, the
same letters blurred, which is the state: none when idle, blue while a job
or a tool runs, red after an error. It eases in and out, and breathes while
a job runs. A click sends one band of light across the letters.

When a newer release is out the letters turn into a green arrow
(`show_arrow`), which fills from the bottom while the upgrade installs
(`set_fill`) and then rises and fades (`launch`). A click on the arrow posts
`UpgradeClicked`.

Everything is blended over the terminal's own background (OSC 11). When the
terminal does not say, there is no bloom: over a guessed color it would be a
box of the wrong one.
"""

from __future__ import annotations

import math
import os
import select
import sys
import time
from typing import Any

from rich.segment import Segment
from rich.style import Style
from textual import events
from textual.message import Message
from textual.strip import Strip
from textual.widget import Widget

RGB = tuple[int, int, int]
Grid = list[list[float]]

# How much of each pixel is ink, 1 to f; a dot is none.
WORD = [
    "................44............66......44................",
    "................ef............ff......fe................",
    "................ef....................fe................",
    "ee9ffb1..8fffa1.ef8ffb1.fd9f3.ef.1bff9fe.1bff9ee..9fff8.",
    "efb6cf8.8fc6bf9.efc6cf8.ffda3.ef.8fc6bfe.8fb5bfe.8fb5bf6",
    "ef2.3fd.ef2.3a8.ef2.3fd.ff1...ef.df3.2fe.df2.1fe.ef435fc",
    "ef..1fe.ff......ef..1fe.fe....ef.ef1..fe.ef1..fe.ffffffe",
    "ef2.3fd.ef2.3b9.ef2.3fd.fe....ef.df3.2fe.cf6.4fe.ef2.121",
    "efb6cf8.8fc6bf9.efc6cf8.fe....ef.9fc6bfe.5ffcefe.8fb5af9",
    "ef9ffb1..9fffa1.ee9ffb1.fe....ef.1bff9ee..4993fe..9fffa1",
    "ef........................................8ea49fb.......",
    "ee........................................1afffb2.......",
]
ARROW = [
    "......4......",
    ".....afa.....",
    "....9fff9....",
    "...8fffff8...",
    "..6fffffff6..",
    "..dfffffffd..",
    "...1bfffb1...",
    "....8fff8....",
    "....7fff7....",
    "....7fff7....",
    "....7fff7....",
    "....3bdb3....",
]
# Pixels kept free around the letters for the bloom, and its softness.
MARGIN_X, MARGIN_TOP, MARGIN_BOTTOM = 5, 3, 3
SIGMA = 2.0

WHITE = (255, 255, 255)
FIXED_BASE = (27, 27, 27)    # what the letters' edges blend into without OSC 11
IDLE = ((236, 236, 236), (150, 150, 150))       # the letters, left to right
ACTIVE = ((255, 255, 255), (165, 196, 242))
ERROR = ((255, 246, 245), (240, 168, 165))
GREEN = ((206, 240, 213), (122, 196, 138))
BLUE_GLOW, RED_GLOW, GREEN_GLOW = (92, 146, 226), (222, 88, 86), (96, 184, 116)
GREEN_DIM = (52, 78, 58)     # not filled yet, while the upgrade installs

GLOW = 0.72                  # the bloom's strength behind a full letter
BLIP = 0.62                  # a tool call without a job: a lighter one
BREATH_S = 3.6               # one breath while a job runs
BREATH_LOW = 0.5             # the bloom at the bottom of a breath
# The time (s) a level takes to come and to go; red goes slower, so an error
# is not missed.
TAU = {"blue": (0.22, 0.40), "red": (0.15, 0.7), "breathe": (0.3, 0.3)}
SWEEP_S, MORPH_S, LAUNCH_S = 0.9, 0.7, 0.6
FPS = 30


def mix(a: RGB, b: RGB, t: float) -> RGB:
    """`a` moved `t` (0 to 1) of the way to `b`."""
    t = max(0.0, min(1.0, t))
    return (round(a[0] + (b[0] - a[0]) * t), round(a[1] + (b[1] - a[1]) * t),
            round(a[2] + (b[2] - a[2]) * t))


def smooth(t: float) -> float:
    """0 to 1 with no jerk at either end."""
    t = max(0.0, min(1.0, t))
    return t * t * (3 - 2 * t)


def _canvas(rows: list[str]) -> Grid:
    """The bitmap on the logo's canvas, centered, as ink from 0 to 1."""
    left = MARGIN_X + (len(WORD[0]) - len(rows[0])) // 2
    out = [[0.0] * (len(WORD[0]) + 2 * MARGIN_X) for _ in range(len(WORD) + MARGIN_TOP + MARGIN_BOTTOM)]
    for y, row in enumerate(rows):
        for x, ch in enumerate(row):
            if ch != ".":
                out[y + MARGIN_TOP][x + left] = int(ch, 16) / 15
    return out


def _bloom(ink: Grid) -> Grid:
    """The ink blurred: the light the letters give off."""
    reach = math.ceil(3 * SIGMA)
    kernel = [math.exp(-(d * d) / (2 * SIGMA * SIGMA)) for d in range(-reach, reach + 1)]
    total = sum(kernel)

    def blur(rows: Grid) -> Grid:
        return [[sum(k * row[x + i - reach] for i, k in enumerate(kernel)
                     if 0 <= x + i - reach < len(row)) / total for x in range(len(row))] for row in rows]

    across = blur(ink)
    down = blur([list(column) for column in zip(*across)])
    return [list(row) for row in zip(*down)]


WORD_INK, ARROW_INK = _canvas(WORD), _canvas(ARROW)
WORD_BLOOM, ARROW_BLOOM = _bloom(WORD_INK), _bloom(ARROW_INK)


def query_terminal_background(timeout: float = 0.15) -> RGB | None:
    """Ask the terminal for its background color (OSC 11); None when it does not answer.

    Runs before Textual takes the terminal, on the controlling tty only.
    """
    if not (sys.stdin.isatty() and sys.stdout.isatty()):
        return None
    try:
        import termios
        import tty
    except ImportError:  # pragma: no cover - not POSIX
        return None
    try:
        fd = os.open("/dev/tty", os.O_RDWR | os.O_NOCTTY)
    except OSError:
        return None
    old = None
    try:
        old = termios.tcgetattr(fd)
        tty.setraw(fd)
        os.write(fd, b"\x1b]11;?\x07")
        data = b""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            ready, _, _ = select.select([fd], [], [], max(0.0, end - time.monotonic()))
            if not ready:
                break
            data += os.read(fd, 64)
            if data.endswith(b"\x07") or data.endswith(b"\x1b\\"):
                break
        return parse_osc11(data.decode("ascii", "replace"))
    except (OSError, termios.error):
        return None
    finally:
        if old is not None:
            try:
                termios.tcsetattr(fd, termios.TCSANOW, old)
            except termios.error:
                pass
        os.close(fd)


def parse_osc11(reply: str) -> RGB | None:
    """`ESC ] 11 ; rgb:RRRR/GGGG/BBBB BEL` -> (r, g, b)."""
    marker = "rgb:"
    i = reply.find(marker)
    if i < 0:
        return None
    body = reply[i + len(marker):].rstrip("\x07").split("\x1b")[0]
    parts = body.split("/")
    if len(parts) != 3:
        return None
    try:
        out = []
        for p in parts:
            value = int(p, 16)
            out.append(round(value * 255 / (16 ** len(p) - 1)))
        return (out[0], out[1], out[2])
    except ValueError:
        return None


class Logo(Widget):
    """The wordmark and its bloom.

    `state` is "idle", "active" or "error"; `base` is the terminal's
    background, None when it is not known. One timer runs while something
    moves; an idle logo uses none.
    """

    DEFAULT_CSS = """
    Logo {
        width: auto;
        height: auto;
    }
    """

    class UpgradeClicked(Message):
        """The upgrade arrow was clicked."""

    def __init__(self, state: str = "idle", base: RGB | None = None, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.state = state
        self.base = base
        self.pw, self.ph = len(WORD_INK[0]), len(WORD_INK)
        # The upgrade: None, "morph", "arrow", "fill", "launch" or "gone".
        self.upgrade: str | None = None
        self.fill = 0.0
        self.progress: float | None = None      # of the sweep, the morph or the launch
        self._length = 1.0
        # Levels from 0 to 1, and where they are heading.
        self.levels = {**self._targets(state, working=True), "breathe": 0.0}
        self.targets = dict(self.levels)
        self._timer: Any = None
        self._last = self._began = self._t0 = time.monotonic()
        self._frames: dict[tuple, list[Strip]] = {}

    # -- geometry ----------------------------------------------------------------

    @property
    def cells(self) -> tuple[int, int]:
        """(columns, rows) the logo takes."""
        return self.pw, (self.ph + 1) // 2

    def get_content_width(self, container, viewport) -> int:
        return self.cells[0]

    def get_content_height(self, container, viewport, width) -> int:
        return self.cells[1]

    # -- state -------------------------------------------------------------------

    @staticmethod
    def _targets(state: str, working: bool) -> dict[str, float]:
        active = state == "active"
        return {"blue": (1.0 if working else BLIP) if active else 0.0, "red": float(state == "error"),
                "breathe": float(active and working)}

    def set_state(self, state: str, working: bool = True) -> None:
        """Head for `state`'s look; `working`: a job runs, so it breathes."""
        self.state = state
        self.targets = self._targets(state, working)
        if not self._motion():
            self.levels = dict(self.targets)
        self._move()

    def _motion(self) -> bool:
        return self.is_attached and self.app.animation_level != "none"

    def _move(self) -> None:
        """Draw now, and keep drawing while something moves."""
        self.refresh()
        if self._timer is None and self._motion():
            self._last = time.monotonic()
            self._timer = self.set_interval(1 / FPS, self._tick)

    def _tick(self) -> None:
        now = time.monotonic()
        passed, self._last = min(0.25, now - self._last), now
        before = self.frame_key()
        for name, goal in self.targets.items():
            value = self.levels[name]
            value += (goal - value) * (1 - math.exp(-passed / TAU[name][goal < value]))
            self.levels[name] = goal if abs(goal - value) < 0.004 else value
        if self.progress is not None:
            self.progress = min(1.0, (now - self._began) / self._length)
            if self.progress >= 1.0:
                self.progress = None
                self.upgrade = {"morph": "arrow", "launch": "gone"}.get(self.upgrade or "", self.upgrade)
        if self.frame_key() != before:
            self.refresh()
        still = self.progress is None and self.levels == self.targets and self.upgrade != "arrow"
        if still and not self.levels["breathe"] and self._timer is not None:
            self._timer.stop()
            self._timer = None

    def _play(self, seconds: float) -> None:
        """Run `progress` from 0 to 1 over this long; straight to its end without motion."""
        self._began, self._length = time.monotonic(), seconds
        self.progress = 0.0 if self._motion() else None
        self._move()

    def sweep(self) -> None:
        """One band of light across the letters."""
        if self.upgrade is None and self.progress is None:
            self._play(SWEEP_S)

    # -- the upgrade arrow ----------------------------------------------------------

    def show_arrow(self) -> None:
        """Turn the letters into the arrow (at once without motion)."""
        if self.upgrade not in ("morph", "arrow"):
            self.upgrade = "morph" if self._motion() else "arrow"
            self._play(MORPH_S)

    def set_fill(self, fraction: float) -> None:
        """The arrow fills from the bottom while the upgrade installs."""
        self.upgrade, self.progress = "fill", None
        self.fill = max(0.0, min(1.0, fraction))
        self._move()

    def launch(self) -> None:
        """The arrow rises and is gone."""
        self.upgrade = "launch" if self._motion() else "gone"
        self._play(LAUNCH_S)

    def clear_upgrade(self) -> None:
        """Back to the letters."""
        self.upgrade = self.progress = None
        self._move()

    def on_click(self, event: events.Click) -> None:
        event.stop()
        if self.upgrade == "arrow":
            self.post_message(self.UpgradeClicked())
        else:
            self.sweep()

    # -- drawing -----------------------------------------------------------------

    def breath(self) -> float:
        """The breathing's factor on the bloom now, from BREATH_LOW to 1."""
        amount = 1.0 if self.upgrade == "arrow" else self.levels["breathe"]
        wave = 0.5 - 0.5 * math.cos(2 * math.pi * (time.monotonic() - self._t0) / BREATH_S)
        return 1 - amount * (1 - BREATH_LOW) * (1 - wave)

    def frame_key(self) -> tuple:
        """What this frame looks like. Rounded, so that a breath's frames
        come round again and are drawn once."""
        return (self.base, self.upgrade, round(self.fill * 40), self.progress,
                round(self.levels["blue"] * 40), round(self.levels["red"] * 40),
                round(self.breath() * 80))

    def pixels(self) -> dict[tuple[int, int], RGB]:
        """The color of every lit pixel of this frame; the others are absent."""
        mode, progress = self.upgrade, self.progress or 0.0
        if mode == "gone":
            return {}
        blue, red = self.levels["blue"], self.levels["red"]
        arrow = 0.0 if mode is None else smooth(progress) if mode == "morph" else 1.0
        rise = smooth(progress) * self.ph if mode == "launch" else 0.0
        left, right = (mix(mix(mix(IDLE[i], ACTIVE[i], blue), ERROR[i], red), GREEN[i], arrow)
                       for i in (0, 1))
        glow = mix(mix(BLUE_GLOW, RED_GLOW, red / (blue + red) if red else 0.0), GREEN_GLOW, arrow)
        strength = GLOW * self.breath() * max(blue, red, arrow) * (1 - rise / self.ph)
        band = -8 + progress * (self.pw + 16) if mode is None and self.progress is not None else None
        filled = self.ph - MARGIN_BOTTOM - self.fill * len(ARROW) if mode == "fill" else 0.0
        base = self.base or FIXED_BASE
        out: dict[tuple[int, int], RGB] = {}
        for y in range(self.ph):
            source = y + round(rise)
            if source >= self.ph:
                break
            for x in range(self.pw):
                ink = WORD_INK[source][x] * (1 - arrow) + ARROW_INK[source][x] * arrow
                bloom = WORD_BLOOM[source][x] * (1 - arrow) + ARROW_BLOOM[source][x] * arrow
                near = math.exp(-((x - band) / 5) ** 2) if band is not None else 0.0
                light = bloom * max(strength, 0.5 * near) if self.base else 0.0
                if ink < 0.04 and light < 0.02:
                    continue
                color = mix(base, mix(glow, WHITE, 0.4 * near), light) if light else base
                letter = mix(mix(left, right, x / self.pw), WHITE, 0.85 * near)
                if mode == "fill":
                    letter = mix(GREEN_DIM, letter, y - filled + 1)
                out[(x, y)] = mix(color, letter, ink * (1 - rise / self.ph))
        return out

    def _strips(self) -> list[Strip]:
        pixels, out = self.pixels(), []
        for y in range(0, self.ph, 2):
            cells = []
            for x in range(self.pw):
                a, b = pixels.get((x, y)), pixels.get((x, y + 1))
                if a is None and b is None:
                    cells.append(Segment(" "))
                elif a is None:
                    cells.append(Segment("▄", Style(color=_hex(b))))
                else:
                    cells.append(Segment("▀", Style(color=_hex(a), bgcolor=_hex(b) if b else None)))
            out.append(Strip(cells, self.pw))
        return out

    def render_line(self, y: int) -> Strip:
        key = self.frame_key()
        if key not in self._frames:
            if len(self._frames) > 200:
                self._frames.clear()
            self._frames[key] = self._strips()
        return self._frames[key][y]


def _hex(c: RGB) -> str:
    return f"#{c[0]:02x}{c[1]:02x}{c[2]:02x}"
