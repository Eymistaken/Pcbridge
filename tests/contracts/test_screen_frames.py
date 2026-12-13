#!/usr/bin/env python3
"""`screen_frames` (stage V3 of the recording plan), the host's side.

Which frames are picked, how they are cropped and scaled, what an answer may
carry, the contact sheet and the wait-for-change mode. A fake share answers
like the helper (`capture.buffer_*`, `capture.record_frame`), so no screen
is shared and no helper runs; `desktop/frames.py` is tested on its own.
"""

from __future__ import annotations

import asyncio
import io
import random
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from fastmcp import FastMCP  # noqa: E402

from pcbridge import tools as toolslib  # noqa: E402
from pcbridge.desktop import compositor as compositorlib  # noqa: E402
from pcbridge.desktop import frames as framelib  # noqa: E402
from pcbridge.desktop import monitors as monitorslib  # noqa: E402
from pcbridge.desktop.errors import DesktopError, ErrorCategory, ErrorCode  # noqa: E402
from pcbridge.desktop.runtime import create_runtime  # noqa: E402
from pcbridge.jobs import JobManager  # noqa: E402
from pcbridge.shots import ShotStore  # noqa: E402
from tests.contracts.test_screen_record import (  # noqa: E402
    GNOME,
    MONITORS,
    FakeRecordingShare,
    Gate,
    RecordingCapture,
    error_code,
    make_config,
    text,
    write_recording,
)


def line(n: int, at: float, monitor: int = 1, pixels: int = 0, boxes=None, *,
         first: bool = False, wall: float | None = None) -> dict:
    return {"n": n, "ms": at, "wall_ms": wall if wall is not None else 1_765_550_000_000 + at,
            "monitor": monitor, "first": first, "key": first, "lost": 0, "pixels": pixels,
            "step": 50 if pixels else 0, "boxes": boxes or []}


_PICTURES: dict[tuple[int, int, bool], bytes] = {}


def picture(width: int, height: int, *, noise: bool = False) -> bytes:
    """A PNG; with noise it compresses badly, like a busy screen."""
    key = (width, height, noise)
    if key not in _PICTURES:
        if noise:
            image = Image.frombytes("RGB", (width, height),
                                    random.Random(7).randbytes(width * height * 3))
        else:
            image = Image.new("RGB", (width, height), (10, 20, 30))
        out = io.BytesIO()
        image.save(out, format="PNG")
        _PICTURES[key] = out.getvalue()
    return _PICTURES[key]


def size_of(block) -> tuple[int, int]:
    import base64

    with Image.open(io.BytesIO(base64.b64decode(block.data))) as image:
        return image.size


def images(result) -> list:
    blocks = result if isinstance(result, list) else result.content
    return [block for block in blocks if block.type == "image"]


# A busy second: nothing on monitor 1, then a burst at 1.0-1.2 s near the top
# left, a small blink far away at 3 s, and one change on monitor 2.
HISTORY = [
    line(1, -20.0, 1, first=True),
    line(2, 0.0, 2, first=True),
    line(3, 500.0, 1, pixels=10, boxes=[[1500, 900, 10, 10]]),
    line(4, 1000.0, 1, pixels=4000, boxes=[[100, 100, 200, 100]]),
    line(5, 1100.0, 1, pixels=9000, boxes=[[100, 100, 300, 100]]),
    line(6, 1200.0, 1, pixels=3000, boxes=[[110, 100, 200, 100]]),
    line(7, 3000.0, 1, pixels=20, boxes=[[1800, 1000, 8, 8]]),
    line(8, 3500.0, 2, pixels=700, boxes=[[2000, 50, 40, 40]]),
]


class FramesTests(unittest.TestCase):
    areas = {1: (0, 0, 1920, 1080), 2: (1920, 0, 1920, 1080)}

    def test_a_region_must_lie_inside_one_recorded_monitor(self) -> None:
        scope = framelib.scope_for(self.areas, (100, 100, 400, 300), None)
        self.assertEqual(scope.monitors, frozenset({1}))
        with self.assertRaisesRegex(ValueError, "crosses the edge"):
            framelib.scope_for(self.areas, (1900, 0, 100, 100), None)
        with self.assertRaisesRegex(ValueError, "outside what was recorded"):
            framelib.scope_for(self.areas, (5000, 0, 100, 100), None)
        with self.assertRaisesRegex(ValueError, "monitor 3 is not"):
            framelib.scope_for(self.areas, None, 3)
        self.assertEqual(framelib.scope_for(self.areas, None, 2).monitors, frozenset({2}))

    def test_a_time_gives_the_frame_on_the_screen_then(self) -> None:
        scope = framelib.Scope(monitors=frozenset({1}))
        picks = framelib.at_times(HISTORY, [1150.0, -500.0, 99_000.0], scope)
        self.assertEqual([pick.number for pick in picks], [5, 1, 7])
        self.assertIn("before it", picks[1].why)
        both = framelib.at_times(HISTORY, [1150.0], framelib.Scope())
        self.assertEqual(sorted(pick.number for pick in both), [2, 5])

    def test_changes_come_before_peak_and_settled_in_time_order(self) -> None:
        # Within 4: before, then the peaks by size; where a burst settled last.
        picks = framelib.changes(HISTORY, framelib.Scope(), 4)
        self.assertEqual([pick.number for pick in picks], [1, 5, 7, 8])
        self.assertEqual(picks[0].why, "before the first change")
        picks = framelib.changes(HISTORY, framelib.Scope(), 6)
        self.assertEqual([pick.number for pick in picks], [1, 3, 5, 6, 7, 8])
        self.assertEqual(picks[3].why, "where the burst settled")
        # With room left, the changed frames in between fill it.
        picks = framelib.changes(HISTORY, framelib.Scope(), 7)
        self.assertEqual([pick.number for pick in picks], [1, 3, 4, 5, 6, 7, 8])
        self.assertEqual(picks[2].why, "during the change")
        # Within a region only its changes count, and the blink elsewhere does not.
        region = framelib.Scope(region=(50, 50, 500, 300), monitors=frozenset({1}))
        picks = framelib.changes(HISTORY, region, 6)
        self.assertEqual([pick.number for pick in picks], [3, 4, 5, 6])
        self.assertEqual(framelib.changes(HISTORY, region, 0), [])
        far = framelib.Scope(region=(600, 600, 100, 100), monitors=frozenset({1}))
        self.assertEqual(framelib.changes(HISTORY, far, 6), [])
        self.assertIn("Nothing changed inside [600, 600, 100, 100]",
                      framelib.timeline(HISTORY, far))

    def test_one_long_burst_fills_the_budget(self) -> None:
        animation = [line(1, 0.0, 1, first=True)] + [
            line(n, n * 16.7, 1, pixels=500, boxes=[[10, 10, 50, 50]]) for n in range(2, 122)]
        picks = framelib.changes(animation, framelib.Scope(), 8)
        self.assertEqual(len(picks), 8)
        self.assertEqual(picks[0].number, 1)
        self.assertEqual(picks[-1].number, 121)
        times = [framelib.ms(pick.line) for pick in picks]
        self.assertEqual(times, sorted(times))

    def test_the_timeline_names_times_clock_and_frames(self) -> None:
        out = framelib.timeline(HISTORY, framelib.Scope(monitors=frozenset({1})))
        self.assertIn("1.000-1.200 s", out)
        self.assertIn("3 frame(s), up to 9000 px changed in [100, 100, 300, 100]", out)
        self.assertIn("frames #4-#6", out)
        self.assertNotIn("monitor 2", out)

    def test_a_range_is_spread_with_both_ends(self) -> None:
        lines = [line(n, n * 10.0) for n in range(1, 101)]
        picked = [framelib.number(x) for x in framelib.spread(lines, 5)]
        self.assertEqual((len(picked), picked[0], picked[-1]), (5, 1, 100))
        self.assertEqual(picked, sorted(set(picked)))
        self.assertEqual(len(framelib.spread(lines[:3], 5)), 3)
        self.assertEqual(len(framelib.window(lines, 100.0, 200.0)), 11)

    def test_a_crop_is_rounded_outwards_in_the_pictures_pixels(self) -> None:
        meta = {"desktop_rect": [1920, 0, 1920, 1080], "pixel_size": [3840, 2160]}
        self.assertEqual(framelib.crop_box(meta, (2000, 10, 101, 51), (3840, 2160)),
                         (160, 20, 362, 122))
        self.assertIsNone(framelib.crop_box(meta, None, (3840, 2160)))
        with self.assertRaises(ValueError):
            framelib.crop_box(meta, (0, 0, 100, 100), (3840, 2160))

    def test_more_frames_get_fewer_pixels_each(self) -> None:
        self.assertEqual(framelib.frame_budget(1, 1536 * 864), 1536 * 864)
        self.assertEqual(framelib.frame_budget(12, 1536 * 864), framelib.TOTAL_PIXELS // 12)
        self.assertEqual(framelib.fit(3840, 2160, 1536, 0), (1536, 864))
        self.assertEqual(framelib.fit(100, 50, 1536, 0), (100, 50))

    def test_a_picture_too_large_in_bytes_is_scaled_until_it_fits(self) -> None:
        image = framelib.open_picture(picture(400, 400, noise=True))
        data, size = framelib.encode(image, long_edge=0, max_pixels=0, max_bytes=60_000)
        self.assertLessEqual(len(data), 60_000)
        self.assertLess(size[0], 400)

    def test_a_contact_sheet_stays_within_its_limits_with_labels(self) -> None:
        cells = [(Image.new("RGB", (1920, 1080), (200, 200, 200)), f"{n}.000 s  #{n}")
                 for n in range(24)]
        data, size, columns = framelib.sheet(cells)
        self.assertLessEqual(max(size), framelib.SHEET_LONG_EDGE)
        self.assertLessEqual(size[0] * size[1], framelib.SHEET_MAX_PIXELS)
        self.assertGreater(columns, 1)
        rows = -(-24 // columns)
        cell_height = size[1] // rows
        with Image.open(io.BytesIO(data)) as sheet:
            # The label strip under the first cell holds white text on black.
            strip = sheet.crop((0, cell_height - framelib.SHEET_LABEL,
                                size[0] // columns, cell_height))
            colors = {pixel for _count, pixel in strip.getcolors(1 << 16)}
        self.assertIn((0, 0, 0), colors)
        self.assertTrue(any(min(pixel) > 128 for pixel in colors))

    def test_waiting_for_a_start_and_for_a_stop(self) -> None:
        region = framelib.Scope(region=(50, 50, 500, 300), monitors=frozenset({1}))
        wait = framelib.ChangeWait(region, "start", 500, now_ms=0)
        self.assertIsNone(wait.feed([HISTORY[2]], now_ms=10))  # outside the region
        found = wait.feed([HISTORY[3]], now_ms=20)
        self.assertEqual((found.event, framelib.number(found.line)), ("started", 4))

        wait = framelib.ChangeWait(region, "stop", 500, now_ms=0)
        busy = [line(10, 0, 1, 100, [[100, 100, 10, 10]], wall=300.0)]
        self.assertIsNone(wait.feed(busy, now_ms=310))
        self.assertIsNone(wait.feed([], now_ms=700))
        found = wait.feed([], now_ms=801)
        self.assertEqual(found.event, "stopped")
        self.assertEqual(found.changes, 1)
        # Still from the start: stopped once quiet_ms went by.
        wait = framelib.ChangeWait(region, "stop", 500, now_ms=1000)
        self.assertEqual(wait.feed([], now_ms=1500).event, "stopped")


class FakeFramesShare(FakeRecordingShare):
    """Adds the screen history, answering like `capture.buffer_*`."""

    def __init__(self, root: Path) -> None:
        super().__init__(root)
        self.history = list(HISTORY)
        self.open = True
        self.end = None
        self.later: list[list[dict]] = []
        self.buffer_frames: list[int] = []
        self.big = False

    def buffer_status(self) -> dict:
        return {"open": self.open, "end": self.end, "seconds": 60, "fps": 15,
                "started_wall_ms": 1_765_550_000_000, "oldest_ms": -20.0, "newest_ms": 3500.0,
                "last": max(x["n"] for x in self.history),
                "monitors": [{"index": 1, "connector": "DP-4", "desktop_rect": [0, 0, 1920, 1080]},
                             {"index": 2, "connector": "DP-3",
                              "desktop_rect": [1920, 0, 1920, 1080]}]}

    def buffer_index(self, after: int = 0, limit: int = 5000) -> tuple[dict, list[dict]]:
        if not self.open:
            raise DesktopError(code=ErrorCode.BUFFER_NOT_OPEN, message="not open",
                               category=ErrorCategory.CAPTURE, retryable=True,
                               suggested_action="open it")
        if self.later and after >= max(x["n"] for x in self.history):
            self.history.extend(self.later.pop(0))
        lines = [x for x in self.history if x["n"] > after][:limit]
        return {"truncated": False, "last": max(x["n"] for x in self.history)}, lines

    def buffer_frame(self, number: int) -> tuple[dict, bytes]:
        self.buffer_frames.append(number)
        found = next(x for x in self.history if x["n"] == number)
        left = 0 if found["monitor"] == 1 else 1920
        return ({"number": number, "desktop_rect": [left, 0, 1920, 1080],
                 "pixel_size": [1920, 1080]},
                picture(1920, 1080, noise=self.big) if self.big else picture(1920, 1080))

    def record_frame(self, rid: str, number: int) -> tuple[dict, bytes]:
        self.frames.append((rid, number))
        left = 1920 if number == 4 else 0
        return ({"number": number, "desktop_rect": [left, 0, 1920, 1080],
                 "pixel_size": [3840, 2160]}, picture(3840, 2160))


class Harness:
    def __init__(self, root: Path, *, allowed: bool = True, **desktop) -> None:
        desktop.setdefault("screenshot_scale_long_edge", 800)
        self.cfg = make_config(root)
        self.cfg.desktop.screenshot_scale_long_edge = desktop.pop("screenshot_scale_long_edge")
        for key, value in desktop.items():
            setattr(self.cfg.desktop, key, value)
        self.share = FakeFramesShare(root)
        self.gate = Gate(allowed)
        mcp = FastMCP("frames")
        capture = RecordingCapture(self.cfg, self.share)
        with mock.patch.object(toolslib.safetylib, "SafetyGate", Gate):
            runtime = create_runtime(self.cfg, gate=self.gate, capture_provider=capture)
            toolslib.register(mcp, self.cfg, JobManager(self.cfg.jobs_dir), ShotStore(self.cfg),
                              transport="stdio", runtime=runtime)
        self.tool = asyncio.run(mcp.get_tool("screen_frames")).fn
        self.desktop = GNOME

    def __call__(self, **kwargs):
        with mock.patch.object(compositorlib, "current", return_value=self.desktop), \
                mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS):
            return self.tool(**kwargs)

    def audits(self) -> list[dict]:
        return [fields for event, fields in self.gate.audits if event == "screen_frames"]


class ScreenFramesToolTests(unittest.TestCase):
    def setUp(self) -> None:
        self.raw = tempfile.TemporaryDirectory()
        self.root = Path(self.raw.name)
        self.run = Harness(self.root)
        write_recording(self.root, "rec-1-0001")

    def tearDown(self) -> None:
        self.raw.cleanup()

    def test_the_timeline_is_text_only(self) -> None:
        result = self.run(source="rec-1-0001")
        self.assertEqual(images(result), [])
        out = text(result)
        self.assertIn("Recording `rec-1-0001`", out)
        self.assertIn("0.400-0.433 s", out)
        self.assertEqual(self.run.share.frames, [])
        self.assertEqual(self.run.audits(), [{"source": "recording", "mode": "timeline",
                                              "frames": 0, "region": None}])

    def test_changes_of_a_recording_are_cropped_and_carry_no_shot_id(self) -> None:
        result = self.run(source="rec-1-0001", mode="changes", region=[50, 150, 400, 200])
        out = text(result)
        self.assertEqual([n for _, n in self.run.share.frames], [1, 2, 3])
        shots = images(result)
        self.assertEqual(len(shots), 3)
        # 400x200 desktop units at scale 2 are 800x400 pixels; within the long edge.
        self.assertEqual(size_of(shots[0]), (800, 400))
        self.assertIn("crop [50, 150, 400, 200]", out)
        self.assertIn("no shot id", out)
        self.assertNotRegex(out, r"shot: ?m\d")
        audit = self.run.audits()[-1]
        self.assertLessEqual(set(audit), {"source", "mode", "frames", "images", "bytes",
                                          "region", "result", "seconds"})
        self.assertEqual((audit["frames"], audit["images"], audit["region"]), (3, 3, True))

    def test_frames_at_times_and_every_one_names_its_time(self) -> None:
        result = self.run(source="rec-1-0001", mode="frames", at_ms=[410, 5000], monitor="1")
        self.assertEqual([n for _, n in self.run.share.frames], [2, 3])
        out = text(result)
        self.assertIn("frame #2 · 0.400 s", out)
        self.assertIn("shown at 0.410 s", out)

    def test_a_sheet_is_one_picture(self) -> None:
        result = self.run(source="history", mode="sheet", max_frames=8)
        self.assertEqual(len(images(result)), 1)
        self.assertIn("contact sheet", text(result))
        self.assertGreaterEqual(len(self.run.share.buffer_frames), 4)

    def test_the_budget_holds_for_many_large_frames(self) -> None:
        self.run.share.big = True
        many = [line(100 + n, 4000.0 + n * 10, 1, pixels=100 + n,
                     boxes=[[10 * n, 10, 10, 10]]) for n in range(40)]
        self.run.share.history.extend(many)
        result = self.run(source="history", mode="frames", max_frames=24)
        shots = images(result)
        # Every frame asked for within the cap comes back, smaller.
        self.assertEqual(len(shots), framelib.MAX_FRAMES)
        self.assertNotIn("left out", text(result))
        total = sum(len(block.data) * 3 // 4 for block in shots)
        self.assertLessEqual(total, framelib.TOTAL_BYTES)
        for block in shots:
            width, height = size_of(block)
            self.assertLessEqual(width * height, framelib.TOTAL_PIXELS // framelib.MAX_FRAMES)

    def test_last_seconds_and_ranges(self) -> None:
        out = text(self.run(source="history", last_s=1))
        self.assertIn("Span 2.500-3.500 s", out)
        self.assertNotIn("1.000-1.200 s", out)
        self.assertIn("⛔", text(self.run(source="history", last_s=1, start_ms=0)))
        self.assertIn("⛔", text(self.run(source="history", start_ms=5, end_ms=1)))

    def test_the_history_off_or_not_running_is_said(self) -> None:
        self.run.share.open = False
        self.run.share.end = {"code": "SCREEN_LOCKED", "message": "m"}
        result = self.run(source="history")
        self.assertEqual(error_code(result), "BUFFER_NOT_OPEN")
        self.assertIn("the screen locked", text(result))
        off = Harness(self.root, screen_buffer_seconds=0)
        self.assertEqual(error_code(off(source="history")), "UNSUPPORTED")

    def test_unknown_recordings_and_bad_regions_are_refused(self) -> None:
        self.assertEqual(error_code(self.run(source="rec-9-0009")), "RECORDING_NOT_FOUND")
        self.assertIn("neither 'history'", text(self.run(source="../etc")))
        out = text(self.run(source="history", region=[1900, 10, 100, 100]))
        self.assertIn("does not fit inside one monitor", out)

    def test_the_guard_and_other_desktops_read_nothing(self) -> None:
        closed = Harness(self.root, allowed=False)
        result = closed(source="history", mode="changes")
        self.assertIn("screen_frames", closed.gate.checks)
        self.assertEqual(closed.share.buffer_frames, [])
        self.assertNotIsInstance(result, list)
        self.run.desktop = compositorlib.UNKNOWN
        self.assertEqual(error_code(self.run(source="history")), "UNSUPPORTED")
        self.assertEqual(self.run.share.buffer_frames, [])

    def test_wait_returns_when_the_region_starts_changing(self) -> None:
        self.run.share.later = [
            [line(20, 5000.0, 1, pixels=10, boxes=[[1800, 1000, 5, 5]])],
            [line(21, 5100.0, 1, pixels=500, boxes=[[120, 120, 30, 30]])],
        ]
        started = time.monotonic()
        result = self.run(mode="wait", region=[50, 50, 500, 300], timeout_s=5)
        self.assertLess(time.monotonic() - started, 4)
        out = text(result)
        self.assertIn("It started changing inside [50, 50, 500, 300]", out)
        self.assertIn("frame #21", out)
        self.assertEqual(len(images(result)), 1)
        self.assertEqual(self.run.audits()[-1]["result"], "started")

    def test_wait_for_a_stop_and_for_nothing(self) -> None:
        result = self.run(mode="wait", until="stop", quiet_ms=200, timeout_s=5)
        self.assertIn("Nothing changed for 200 ms", text(result))
        result = self.run(mode="wait", until="start", timeout_s=1)
        self.assertIn("No change within 1 s", text(result))
        self.assertIn("⛔", text(self.run(mode="wait", source="rec-1-0001")))

    def test_wait_says_when_the_history_ends(self) -> None:
        def gone(*_args, **_kwargs):
            raise DesktopError(code=ErrorCode.BUFFER_NOT_OPEN, message="ended",
                               category=ErrorCategory.CAPTURE, retryable=True,
                               suggested_action="open it")
        self.run.share.buffer_index = gone
        self.assertIn("ended while waiting", text(self.run(mode="wait", timeout_s=2)))


if __name__ == "__main__":
    unittest.main()
