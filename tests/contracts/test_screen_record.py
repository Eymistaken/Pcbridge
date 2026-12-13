#!/usr/bin/env python3
"""`screen_record` (stage V2 of the recording plan), the host's side.

The native helper records and writes the files; the host decides what to
ask for (the rate, the limits, the room left), waits within the 110 s rule,
reads what was written and sweeps it with the screenshots. A fake share
answers like the helper and writes files in the helper's format, so no
screen is shared and no helper runs. The helper's own side is tested in
`rust/crates/pcbridge-native/tests/screen_recording.rs` and `record_ipc.rs`.
"""

from __future__ import annotations

import asyncio
import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from fastmcp import FastMCP  # noqa: E402

from pcbridge import tools as toolslib  # noqa: E402
from pcbridge.config import AgentSpec, Config, DesktopSpec, load_config  # noqa: E402
from pcbridge.desktop import compositor as compositorlib  # noqa: E402
from pcbridge.desktop import monitors as monitorslib  # noqa: E402
from pcbridge.desktop import recording as recordinglib  # noqa: E402
from pcbridge.desktop.backends.rust import NativeScreenCast, RustCaptureProvider  # noqa: E402
from pcbridge.desktop.errors import DesktopError, ErrorCategory, ErrorCode  # noqa: E402
from pcbridge.desktop.lease import LeaseToken  # noqa: E402
from pcbridge.desktop.runtime import create_runtime  # noqa: E402
from pcbridge.jobs import JobManager  # noqa: E402
from pcbridge.native import NativeResponse  # noqa: E402
from pcbridge.shots import ShotStore  # noqa: E402

MONITORS = [
    monitorslib.Monitor(index=1, connector="DP-4", x=0, y=0, width=1920, height=1080,
                        scale=1.0, primary=False, name="left"),
    monitorslib.Monitor(index=2, connector="DP-3", x=1920, y=0, width=1920, height=1080,
                        scale=1.0, primary=True, name="right"),
]
GNOME = compositorlib.GNOME_SHELL


def png(width: int = 64, height: int = 32, color=(10, 20, 30)) -> bytes:
    import io

    out = io.BytesIO()
    Image.new("RGB", (width, height), color).save(out, format="PNG")
    return out.getvalue()


def write_recording(root: Path, rid: str, *, state: str = "finished", started_ms: int | None = None,
                    end: str | None = "DURATION", frames: list[dict] | None = None,
                    kind: str = "recording", size: int = 1000) -> Path:
    """A recording directory as the helper leaves it."""
    directory = root / "recordings" / rid
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    started = int(time.time() * 1000) if started_ms is None else started_ms
    frames = frames if frames is not None else [
        {"n": 1, "ms": 0.0, "wall_ms": started, "monitor": 1, "track": 0, "key": True,
         "first": True, "lost": 0, "pixels": 0, "step": 0, "boxes": [], "bytes": 10,
         "offset": 0, "w": 1920, "h": 1080},
        {"n": 2, "ms": 400.0, "wall_ms": started + 400, "monitor": 1, "track": 0, "key": False,
         "first": False, "lost": 0, "pixels": 5120, "step": 87, "boxes": [[100, 200, 80, 64]],
         "bytes": 10, "offset": 10, "w": 1920, "h": 1080},
        {"n": 3, "ms": 433.0, "wall_ms": started + 433, "monitor": 1, "track": 0, "key": False,
         "first": False, "lost": 2, "pixels": 9000, "step": 40, "boxes": [[120, 200, 80, 64]],
         "bytes": 10, "offset": 20, "w": 1920, "h": 1080},
        {"n": 4, "ms": 2000.0, "wall_ms": started + 2000, "monitor": 2, "track": 1, "key": False,
         "first": False, "lost": 0, "pixels": 100, "step": 5, "boxes": [[2000, 5, 10, 10]],
         "bytes": 10, "offset": 30, "w": 1920, "h": 1080},
    ]
    with open(directory / "index.jsonl", "w", encoding="utf-8") as handle:
        for line in frames:
            handle.write(json.dumps(line) + "\n")
    (directory / "frames.bin").write_bytes(b"\0" * size)
    summary = {
        "format": 1, "id": rid, "kind": kind, "state": state, "started_wall_ms": started,
        "fps": 0, "asked_fps": 0, "max_seconds": 10, "duration_s": 10,
        "max_bytes": 1 << 30, "include_pointer": True,
        "tracks": [
            {"track": 0, "monitor": 1, "connector": "DP-4", "desktop_rect": [0, 0, 1920, 1080],
             "region": False},
            {"track": 1, "monitor": 2, "connector": "DP-3",
             "desktop_rect": [1920, 0, 1920, 1080], "region": False},
        ],
        "end": None if end is None else {"code": end, "message": "m"},
    }
    if state == "finished":
        summary.update(ended_wall_ms=started + 10_000, frames=len(frames), bytes=size,
                       delivered=9, lost=2, unkept=0)
    (directory / "recording.json").write_text(json.dumps(summary))
    return directory


class FakeRecordingShare:
    """The screen share's recording methods, answering like the helper."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.starts: list[dict] = []
        self.clips: list[tuple[int, dict]] = []
        self.frames: list[tuple[str, int]] = []
        self.current: dict | None = None
        self.finish_after: float | None = None
        self.refuse: DesktopError | None = None

    def is_open(self) -> bool:
        return True

    def close(self) -> None:
        return None

    def record_start(self, params: dict) -> dict:
        if self.refuse is not None:
            raise self.refuse
        self.starts.append(dict(params))
        rid = f"rec-{int(time.time() * 1000)}-{len(self.starts):04x}"
        directory = write_recording(self.root, rid, state="recording", end=None)
        self.current = {"id": rid, "dir": str(directory), "kind": "recording",
                        "state": "recording", "end": None,
                        "started_wall_ms": int(time.time() * 1000), "elapsed_ms": 0,
                        "frames": 0, "bytes": 0, "fps": params["fps"],
                        "max_seconds": params["max_seconds"],
                        "duration_s": params["max_seconds"] if params["duration"] else None,
                        "tracks": []}
        self.started_at = time.monotonic()
        return {"id": rid, "dir": str(directory), "tracks": [{"track": 0}], "fps": params["fps"]}

    def _finish(self, code: str) -> None:
        assert self.current is not None
        write_recording(self.root, self.current["id"], end=code)
        self.current.update(state="finished", end={"code": code, "message": "m"}, frames=4,
                            bytes=1000, elapsed_ms=2000)

    def record_status(self) -> dict | None:
        if self.current is None:
            return {"active": False, "recording": None}
        if (self.current["state"] == "recording" and self.finish_after is not None
                and time.monotonic() - self.started_at >= self.finish_after):
            self._finish("DURATION")
        return {"active": self.current["state"] == "recording", "recording": dict(self.current)}

    def record_stop(self) -> dict | None:
        if self.current is None or self.current["state"] != "recording":
            return {"active": False, "recording": self.current, "stopped": False}
        self._finish("REQUESTED")
        return {"active": False, "recording": dict(self.current), "stopped": True}

    def record_frame(self, rid: str, number: int) -> tuple[dict, bytes]:
        self.frames.append((rid, number))
        return {"number": number}, png(3840, 2160)

    def buffer_clip(self, seconds: int, space: dict) -> dict:
        self.clips.append((seconds, dict(space)))
        rid = f"clip-{int(time.time() * 1000)}-0001"
        directory = write_recording(self.root, rid, kind="clip", end="CLIP")
        return {"id": rid, "dir": str(directory), "frames": 4, "bytes": 1000}


class RecordingCapture(RustCaptureProvider):
    def __init__(self, cfg: Config, share: FakeRecordingShare) -> None:
        super().__init__(cfg, screencast=share)

    def available(self) -> tuple[bool, str]:
        return True, ""

    def start(self, *, cursor: bool | None = None) -> dict:
        return {"already": True}


class Gate:
    def __init__(self, allowed: bool = True) -> None:
        self.allowed = allowed
        self.audits: list[tuple[str, dict]] = []
        self.checks: list[str] = []

    def check(self, tool, *args, **kwargs):
        self.checks.append(tool)
        return SimpleNamespace(allowed=self.allowed, reason="" if self.allowed else
                               "Desktop control is locked.", code=None)

    def audit(self, event, **fields) -> None:
        self.audits.append((event, fields))

    def is_unlocked(self) -> bool:
        return self.allowed

    def remaining_seconds(self) -> float:
        return 60.0

    def current_token(self):
        return LeaseToken("grant", 1)

    def last_token(self):
        return LeaseToken("grant", 1)

    def events(self) -> list[str]:
        return [event for event, _ in self.audits]


def make_config(root: Path, **desktop) -> Config:
    config = Config(
        public_url="https://example.invalid", host="127.0.0.1", port=8765, mcp_path="/mcp",
        password="contract-password", static_token="", access_token_ttl=60,
        refresh_token_ttl=120, auth_code_ttl=30, max_failed_attempts=3, lockout_seconds=60,
        manual_redirect=False, default_workdir=root, state_dir=root, max_output_chars=4000,
        default_job_timeout=60, max_sync_timeout=60,
        agents={"contract": AgentSpec(name="contract", command=["true"])},
        inline_images="true", default_agent="contract",
        desktop=DesktopSpec(enabled=True, screenshot_scale_long_edge=80, **desktop),
    )
    config.jobs_dir.mkdir(parents=True, exist_ok=True)
    return config


class Harness:
    def __init__(self, root: Path, *, allowed: bool = True, **desktop) -> None:
        self.root = root
        self.cfg = make_config(root, **desktop)
        self.share = FakeRecordingShare(root)
        self.gate = Gate(allowed)
        mcp = FastMCP("record")
        capture = RecordingCapture(self.cfg, self.share)
        with mock.patch.object(toolslib.safetylib, "SafetyGate", Gate):
            runtime = create_runtime(self.cfg, gate=self.gate, capture_provider=capture)
            toolslib.register(mcp, self.cfg, JobManager(self.cfg.jobs_dir), ShotStore(self.cfg),
                              transport="stdio", runtime=runtime)
        self.tool = asyncio.run(mcp.get_tool("screen_record")).fn
        self.patches = [
            mock.patch.object(compositorlib, "current", return_value=GNOME),
            mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS),
        ]

    def __call__(self, **kwargs):
        for patch in self.patches:
            patch.start()
        try:
            return self.tool(**kwargs)
        finally:
            for patch in reversed(self.patches):
                patch.stop()


def text(result) -> str:
    if isinstance(result, list):
        return "\n".join(block.text for block in result if block.type == "text")
    return "\n".join(block.text for block in result.content if block.type == "text")


def error_code(result) -> str | None:
    content = getattr(result, "structured_content", None) or {}
    error = content.get("error") if isinstance(content, dict) else None
    return error.get("code") if isinstance(error, dict) else None


class RecordingFilesTests(unittest.TestCase):
    def test_the_default_rate_is_every_frame_up_to_two_minutes_then_thirty(self) -> None:
        cfg = SimpleNamespace(desktop=DesktopSpec())
        self.assertEqual(recordinglib.default_fps(cfg, 10), 0)
        self.assertEqual(recordinglib.default_fps(cfg, 120), 0)
        self.assertEqual(recordinglib.default_fps(cfg, 121), 30)
        self.assertEqual(recordinglib.default_fps(cfg, None), 30)
        cfg = SimpleNamespace(desktop=DesktopSpec(recording_fps=20, recording_long_fps=10))
        self.assertEqual(recordinglib.default_fps(cfg, 60), 20)
        self.assertEqual(recordinglib.default_fps(cfg, None), 10)

    def test_the_timeline_groups_frames_into_bursts_per_monitor(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            directory = write_recording(Path(raw), "rec-1-0001")
            index = recordinglib.read_index(directory)
        found = recordinglib.bursts(index)
        self.assertEqual([(b["monitor"], b["frames"]) for b in found], [(1, 2), (2, 1)])
        self.assertEqual(found[0]["lost"], 2)
        line = recordinglib.timeline(index)
        self.assertIn("0.400-0.433 s · monitor 1 · 2 frame(s), up to 9000 px changed "
                      "in [100, 200, 100, 64], 2 frame(s) skipped", line)
        self.assertIn("2.000 s · monitor 2", line)
        self.assertEqual(recordinglib.key_frames(index), [1, 3, 4])
        self.assertIn("Nothing changed", recordinglib.timeline(index[:1]))

    def test_a_change_painted_before_a_clip_started_is_not_in_its_timeline(self) -> None:
        shown_at_start = {"n": 1, "ms": -60.0, "monitor": 2, "pixels": 500, "step": 40,
                          "boxes": [[0, 0, 10, 10]]}
        later = {"n": 2, "ms": 100.0, "monitor": 2, "pixels": 700, "step": 40,
                 "boxes": [[0, 0, 10, 10]]}
        found = recordinglib.bursts([shown_at_start, later])
        self.assertEqual([(b["start_ms"], b["frames"]) for b in found], [(100.0, 1)])

    def test_a_clips_frames_from_before_it_are_not_shown(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            directory = write_recording(Path(raw), "clip-1-0001")
            with open(directory / "index.jsonl", "a", encoding="utf-8") as handle:
                handle.write(json.dumps({"n": 5, "ms": -900.0, "before": True}) + "\n")
                handle.write('{"n": 6, "ms": 3')  # cut short by a crash
            self.assertEqual([line["n"] for line in recordinglib.read_index(directory)],
                             [1, 2, 3, 4])

    def test_the_sweep_takes_old_recordings_only_and_nothing_else(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            cfg = SimpleNamespace(state_dir=root, desktop=DesktopSpec(shot_keep_hours=24))
            old = write_recording(root, "rec-1-0001",
                                  started_ms=int((time.time() - 25 * 3600) * 1000))
            new = write_recording(root, "rec-2-0002")
            stranger = root / "recordings" / "notes"
            stranger.mkdir()
            self.assertEqual(recordinglib.sweep(cfg), 1)
            self.assertFalse(old.exists())
            self.assertTrue(new.exists())
            self.assertTrue(stranger.exists())
            keep_all = SimpleNamespace(state_dir=root, desktop=DesktopSpec(shot_keep_hours=0))
            write_recording(root, "rec-3-0003", started_ms=1000)
            self.assertEqual(recordinglib.sweep(keep_all), 0)

    def test_the_screenshot_sweep_takes_old_recordings_too(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            old = write_recording(root, "rec-1-0001",
                                  started_ms=int((time.time() - 25 * 3600) * 1000))
            ShotStore(make_config(root))
            self.assertFalse(old.exists())

    def test_a_start_is_refused_at_the_total_limit_or_the_disk_floor(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            write_recording(root, "rec-1-0001", size=3 * 1024 * 1024)
            cfg = SimpleNamespace(state_dir=root, desktop=DesktopSpec(
                recording_total_max_mb=3, recording_min_free_mb=1))
            room = recordinglib.space(cfg)
            self.assertIn("recording_total_max_mb", room.refusal or "")
            cfg = SimpleNamespace(state_dir=root, desktop=DesktopSpec(
                recording_total_max_mb=100, recording_min_free_mb=1))
            room = recordinglib.space(cfg)
            self.assertIsNone(room.refusal)
            self.assertEqual(room.params()["max_bytes"], 2048 * 1024 * 1024)
            self.assertLess(room.params()["room_bytes"], 100 * 1024 * 1024)
            with mock.patch.object(recordinglib, "free_bytes", return_value=1024):
                self.assertIn("recording_min_free_mb", recordinglib.space(cfg).refusal or "")

    def test_ids_are_checked_before_any_path_is_made(self) -> None:
        for good in ("rec-1765550000123-0a1b", "clip-1-ffff"):
            self.assertTrue(recordinglib.valid_id(good), good)
        for bad in ("../x", "rec-1-0a1b/..", "rec-1", "notes", "", "rec-1-0A1B"):
            self.assertFalse(recordinglib.valid_id(bad), bad)


class ScreenRecordToolTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.addCleanup(self._dir.cleanup)
        self.root = Path(self._dir.name)

    def test_a_short_start_records_every_frame_of_every_monitor(self) -> None:
        run = Harness(self.root)
        result = run(action="start", duration_s=10)
        self.assertIn("⏺ Recording `rec-", text(result))
        params = run.share.starts[0]
        self.assertEqual(params["fps"], 0)
        self.assertEqual(params["max_seconds"], 10)
        self.assertTrue(params["duration"])
        self.assertNotIn("monitors", params)
        self.assertNotIn("region", params)
        self.assertEqual(params["max_bytes"], 2048 * 1024 * 1024)
        self.assertIn("screen_record", run.gate.checks)
        self.assertIn("screen_record_start", run.gate.events())

    def test_a_long_or_open_recording_asks_for_thirty_and_an_explicit_rate_wins(self) -> None:
        run = Harness(self.root)
        run(action="start")
        run.share.current = None
        run(action="start", duration_s=300)
        run.share.current = None
        run(action="start", duration_s=10, fps=5)
        starts = run.share.starts
        self.assertEqual((starts[0]["fps"], starts[0]["max_seconds"], starts[0]["duration"]),
                         (30, 1800, False))
        self.assertEqual((starts[1]["fps"], starts[1]["max_seconds"]), (30, 300))
        self.assertEqual(starts[2]["fps"], 5)

    def test_a_monitor_or_a_region_is_sent_in_global_coordinates(self) -> None:
        run = Harness(self.root)
        run(action="start", duration_s=5, monitor="2")
        run.share.current = None
        run(action="start", duration_s=5, monitor="2", region=[100, 50, 400, 200])
        self.assertEqual(run.share.starts[0]["monitors"], [2])
        self.assertEqual(run.share.starts[1]["region"], [2020, 50, 400, 200])
        refused = run(action="start", duration_s=5, monitor="window")
        self.assertIn("not a window", text(refused))

    def test_the_ceiling_setting_caps_a_duration(self) -> None:
        run = Harness(self.root, recording_max_minutes=1)
        self.assertIn("at most 60", text(run(action="start", duration_s=61)))
        run(action="start")
        self.assertEqual(run.share.starts[0]["max_seconds"], 60)

    def test_wait_needs_a_short_duration(self) -> None:
        run = Harness(self.root)
        for kwargs in ({}, {"duration_s": 96}):
            self.assertIn("wait=true needs duration_s", text(run(action="start", wait=True, **kwargs)))
        self.assertEqual(run.share.starts, [])

    def test_wait_returns_the_timeline_and_key_frames_without_shot_ids(self) -> None:
        run = Harness(self.root)
        run.share.finish_after = 0.2
        started = time.monotonic()
        result = run(action="start", duration_s=1, wait=True)
        self.assertLess(time.monotonic() - started, 10)
        body = text(result)
        self.assertIn("**Motion**", body)
        self.assertIn("the duration ran out (`DURATION`)", body)
        self.assertIn("no shot id", body)
        self.assertNotIn("shot: `", body)
        images = [block for block in result if block.type == "image"]
        self.assertEqual(len(images), 3)
        import base64
        import io

        with Image.open(io.BytesIO(base64.b64decode(images[0].data))) as image:
            self.assertLessEqual(max(image.size), 80, "scaled like a screenshot")
        self.assertEqual([number for _, number in run.share.frames], [1, 3, 4])
        ends = [fields for event, fields in run.gate.audits if event == "screen_record_end"]
        self.assertEqual(len(ends), 1)
        self.assertEqual(ends[0]["reason"], "DURATION")
        # Asking again does not audit the end twice.
        run(action="status")
        self.assertEqual(run.gate.events().count("screen_record_end"), 1)

    def test_stop_status_and_list(self) -> None:
        run = Harness(self.root)
        self.assertIn("No recording yet", text(run(action="status")))
        run(action="start", duration_s=30)
        self.assertIn("still recording", text(run(action="status")))
        stopped = text(run(action="stop"))
        self.assertIn("⏹ Stopped", stopped)
        self.assertIn("it was stopped (`REQUESTED`)", stopped)
        self.assertIn("**Motion**", stopped)
        self.assertIn("No recording was running", text(run(action="stop")))
        listed = text(run(action="list"))
        self.assertIn("**Recordings**", listed)
        self.assertIn(run.share.current["id"], listed)
        self.assertEqual(run.gate.events().count("screen_record_end"), 1)

    def test_a_recording_its_helper_never_completed_is_interrupted(self) -> None:
        run = Harness(self.root)
        write_recording(self.root, "rec-5-0005", state="recording", end=None)
        body = text(run(action="status", recording_id="rec-5-0005"))
        self.assertIn("interrupted", body)
        self.assertIn("`INTERRUPTED`", body)
        self.assertIn("interrupted", text(run(action="list")))
        missing = run(action="status", recording_id="rec-6-0006")
        self.assertEqual(error_code(missing), "RECORDING_NOT_FOUND")
        self.assertIn("not a recording id", text(run(action="status", recording_id="../x")))

    def test_without_the_grant_only_what_shows_no_pixels_answers(self) -> None:
        run = Harness(self.root, allowed=False)
        write_recording(self.root, "rec-5-0005")
        for action in ("start", "clip"):
            refused = run(action=action, duration_s=5)
            self.assertIsInstance(refused, toolslib.ToolResult, action)
            self.assertIn("⛔", text(refused))
        self.assertEqual(run.share.starts, [])
        self.assertEqual(run.share.clips, [])
        self.assertIn("rec-5-0005", text(run(action="list")))
        self.assertIn("rec-5-0005", text(run(action="status", recording_id="rec-5-0005")))
        self.assertIn("No recording was running", text(run(action="stop")))

    def test_an_unknown_desktop_is_not_supported(self) -> None:
        run = Harness(self.root)
        run.patches[0] = mock.patch.object(compositorlib, "current", return_value=compositorlib.UNKNOWN)
        self.assertEqual(error_code(run(action="start", duration_s=5)), "UNSUPPORTED")
        self.assertEqual(run.share.starts, [])

    def test_the_polled_desktops_record(self) -> None:
        for desktop in (compositorlib.KWIN, compositorlib.HYPRLAND, compositorlib.XFCE,
                        compositorlib.CINNAMON):
            run = Harness(self.root / desktop.kind)
            run.patches[0] = mock.patch.object(compositorlib, "current", return_value=desktop)
            result = run(action="start", duration_s=5)
            self.assertIsInstance(result, list, desktop.kind)
            self.assertEqual(len(run.share.starts), 1, desktop.kind)

    def test_no_room_refuses_and_a_running_one_is_named(self) -> None:
        run = Harness(self.root, recording_total_max_mb=1)
        write_recording(self.root, "rec-5-0005", size=2 * 1024 * 1024)
        self.assertEqual(error_code(run(action="start", duration_s=5)), "RECORDING_LIMIT")
        run = Harness(self.root / "other")
        run.share.refuse = DesktopError(
            code=ErrorCode.RECORDING_ACTIVE, message="a recording is running already",
            category=ErrorCategory.CAPTURE, retryable=True,
            suggested_action="check_native_request")
        self.assertEqual(error_code(run(action="start", duration_s=5)), "RECORDING_ACTIVE")

    def test_a_clip_asks_for_at_most_the_history(self) -> None:
        run = Harness(self.root, screen_buffer_seconds=20)
        body = text(run(action="clip", seconds=30))
        self.assertIn("The last 20 s", body)
        self.assertEqual(run.share.clips[0][0], 20)
        self.assertIn("screen_record_clip", run.gate.events())
        off = Harness(self.root / "off", screen_buffer_seconds=0)
        self.assertEqual(error_code(off(action="clip")), "UNSUPPORTED")


class RecordHelper:
    """A helper that answers the recording methods and records what it was sent."""

    def __init__(self, features: frozenset[str]) -> None:
        self.features = features
        self.handshake = object()
        self.requests: list[tuple[str, dict]] = []
        self.is_running = True

    def ensure_started(self) -> None:
        return None

    def request(self, method, params=None, *, binary=b"", timeout=None):
        self.requests.append((method, dict(params or {})))
        results = {
            "capture.session_open": {"outcome": "opened"},
            "capture.record_start": {"id": "rec-1-0001", "dir": "/x"},
            "capture.record_status": {"active": False, "recording": None},
            "capture.record_stop": {"stopped": False, "recording": None},
            "capture.buffer_clip": {"id": "clip-1-0001"},
        }
        if method == "capture.record_frame":
            return NativeResponse(request_id="f", result={"number": 3}, binary=png(),
                                  error=None)
        return NativeResponse(request_id="r", result=results.get(method, {}), binary=b"",
                              error=None)

    def close(self) -> None:
        self.is_running = False


class NativeRecordingRequestTests(unittest.TestCase):
    """What the host sends the helper; the helper's answers are its own tests."""

    def setUp(self) -> None:
        self.cfg = load_config(str(ROOT / "config.example.toml"))
        self.gate = Gate()
        self.helpers: list[RecordHelper] = []
        self.features = frozenset({"capture.session_open", "capture.buffer", "capture.record"})
        for patcher in (
            mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS),
            mock.patch.object(compositorlib, "current", return_value=GNOME),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)
        self.handle = NativeScreenCast(self.cfg, gate=self.gate, client_factory=self._helper)

    def _helper(self) -> RecordHelper:
        helper = RecordHelper(self.features)
        self.helpers.append(helper)
        return helper

    def sent(self, method: str) -> dict:
        return next(params for name, params in self.helpers[0].requests if name == method)

    def test_a_start_carries_the_grant_and_the_live_layout(self) -> None:
        self.handle.record_start({"fps": 0, "max_seconds": 10, "duration": True,
                                  "max_bytes": 1, "room_bytes": 2, "min_free_bytes": 3,
                                  "include_pointer": False})
        params = self.sent("capture.record_start")
        self.assertEqual((params["grant_id"], params["revoke_epoch"]), ("grant", 1))
        self.assertEqual(params["topology_id"], monitorslib.topology_id(MONITORS))
        self.assertFalse(params["include_pointer"])
        self.assertEqual(params["room_bytes"], 2)
        result, frame = self.handle.record_frame("rec-1-0001", 3)
        self.assertEqual(self.sent("capture.record_frame")["id"], "rec-1-0001")
        self.assertTrue(frame.startswith(b"\x89PNG"))
        self.handle.buffer_clip(10, {"max_bytes": 1, "room_bytes": 2, "min_free_bytes": 3})
        self.assertEqual(self.sent("capture.buffer_clip")["seconds"], 10)

    def test_status_and_stop_never_start_a_helper(self) -> None:
        self.assertIsNone(self.handle.record_status())
        self.assertIsNone(self.handle.record_stop())
        self.assertEqual(self.helpers, [])

    def test_a_helper_that_does_not_record_is_unsupported(self) -> None:
        self.features = frozenset({"capture.session_open"})
        with self.assertRaises(DesktopError) as refused:
            self.handle.record_start({})
        self.assertIs(refused.exception.code, ErrorCode.UNSUPPORTED)
        self.assertNotIn("capture.record_start", [name for name, _ in self.helpers[0].requests])


class RecordingAuditTests(unittest.TestCase):
    def test_the_audit_says_what_how_long_and_how_big_never_what_it_showed(self) -> None:
        from pcbridge.tui import auditlog

        with tempfile.TemporaryDirectory() as raw:
            run = Harness(Path(raw))
            run.share.finish_after = 0.1
            run(action="start", duration_s=1, wait=True)
            run(action="clip", seconds=5)
        allowed = {
            "screen_record_start": {"id", "duration_s", "fps", "monitors", "region", "wait",
                                    "max_mb", "swept", "batch"},
            "screen_record_end": {"id", "reason", "seconds", "frames", "bytes"},
            "screen_record_clip": {"id", "seconds", "frames", "bytes", "swept"},
        }
        seen = {event: fields for event, fields in run.gate.audits if event in allowed}
        self.assertEqual(set(seen), set(allowed))
        for event, fields in seen.items():
            self.assertLessEqual(set(fields), allowed[event], event)
        line = auditlog.summary_of("screen_record_end", seen["screen_record_end"])
        self.assertTrue(line.startswith(f"{seen['screen_record_end']['id']} · DURATION · "), line)


class DoctorRecordingTests(unittest.TestCase):
    def test_doctor_reports_the_room_and_fixes_a_readable_directory(self) -> None:
        from pcbridge.cli import doctor as doctorlib

        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            write_recording(root, "rec-1-0001", size=2 * 1024 * 1024)
            (root / "recordings").chmod(0o755)
            check = doctorlib.Doctor(fix=True)
            check.cfg = make_config(root, recording_total_max_mb=1)
            check.recordings()
            found = {c.name: c for c in check.checks}
            self.assertEqual(found["privacy"].status, "fail")
            self.assertTrue(found["privacy"].fixed)
            self.assertEqual((root / "recordings").stat().st_mode & 0o777, 0o700)
            self.assertEqual(found["recordings"].status, "warn")
            self.assertIn("1 in", found["recordings"].detail)
            self.assertIn(found["free space"].status, ("ok", "warn", "info"))


if __name__ == "__main__":
    unittest.main()
