#!/usr/bin/env python3
"""The host's side of the screen history (stage V1 of the recording plan).

The native helper keeps the history; the host only asks it to stay open:
at `desktop_unlock` and again on admitted desktop calls, at most every few
seconds, because the helper drops it on a screen lock and never reopens it
by itself. Asking must never fail the tool that happened to ask.

No helper process and no D-Bus: a fake helper records what it is asked.
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge import config as configlib  # noqa: E402
from pcbridge import settings as settingslib  # noqa: E402
from pcbridge.config import load_config  # noqa: E402
from pcbridge.desktop import compositor as compositorlib  # noqa: E402
from pcbridge.desktop import monitors as monitorslib  # noqa: E402
from pcbridge.desktop.backends import rust as rustlib  # noqa: E402
from pcbridge.desktop.backends.rust import NativeScreenCast, RustCaptureProvider  # noqa: E402
from pcbridge.desktop.lease import LeaseToken  # noqa: E402
from pcbridge.desktop.runtime import DesktopRuntime  # noqa: E402
from pcbridge.native import NativeResponse  # noqa: E402

MONITORS = [
    monitorslib.Monitor(
        index=1, connector="DP-4", x=0, y=0, width=1920, height=1080,
        scale=1.0, primary=False, name="left",
    ),
    monitorslib.Monitor(
        index=2, connector="DP-3", x=1920, y=0, width=1920, height=1080,
        scale=1.0, primary=True, name="right",
    ),
]


class FakeHelper:
    """Answers `capture.buffer_open` with the outcomes it is given, in order."""

    def __init__(self, outcomes: list[object]) -> None:
        self.outcomes = list(outcomes)
        self.requests: list[tuple[str, dict]] = []
        self.closed = False
        self.is_running = True

    def request(self, method, params=None, *, binary=b"", timeout=None):
        self.requests.append((method, dict(params or {})))
        if method == "capture.session_open":
            return NativeResponse(request_id="s", result={"outcome": "opened"},
                                  binary=b"", error=None)
        outcome = self.outcomes.pop(0) if self.outcomes else "reused"
        if isinstance(outcome, Exception):
            raise outcome
        if isinstance(outcome, dict):
            return NativeResponse(request_id="b", result=None, binary=b"", error=outcome)
        return NativeResponse(
            request_id="b",
            result={"outcome": outcome, "monitors": [{"index": 1}, {"index": 2}]},
            binary=b"",
            error=None,
        )

    def buffer_requests(self) -> list[dict]:
        return [params for method, params in self.requests if method == "capture.buffer_open"]

    def close(self) -> None:
        self.closed = True
        self.is_running = False


class FakeGate:
    def __init__(self) -> None:
        self.token = LeaseToken(grant_id="grant-1", revoke_epoch=3)
        self.audits: list[tuple[str, dict]] = []

    def current_token(self):
        return self.token

    def last_token(self):
        return self.token

    def audit(self, event: str, **fields) -> None:
        self.audits.append((event, fields))


class ScreenBufferTests(unittest.TestCase):
    def setUp(self) -> None:
        self.cfg = load_config(str(ROOT / "config.example.toml"))
        self.gate = FakeGate()
        self.helpers: list[FakeHelper] = []
        self.outcomes: list[object] = ["opened"]
        for patcher in (
            mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS),
            mock.patch.object(compositorlib, "current", return_value=compositorlib.GNOME_SHELL),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)
        self.clock = [1000.0]
        patcher = mock.patch.object(rustlib.time, "monotonic", side_effect=lambda: self.clock[0])
        patcher.start()
        self.addCleanup(patcher.stop)
        self.handle = NativeScreenCast(self.cfg, gate=self.gate, client_factory=self._helper)

    def _helper(self) -> FakeHelper:
        helper = FakeHelper(self.outcomes)
        self.helpers.append(helper)
        return helper

    def start(self) -> None:
        self.handle.start([monitor.connector for monitor in MONITORS], cursor=False)

    def test_the_settings_are_sent_as_asked(self) -> None:
        self.start()
        result = self.handle.keep_buffer(force=True)
        self.assertEqual(result["outcome"], "opened")
        (params,) = self.helpers[0].buffer_requests()
        self.assertEqual(params["seconds"], 60)
        self.assertEqual(params["fps"], 15)
        self.assertEqual(params["max_bytes"], 256 * 1024 * 1024)
        self.assertEqual(params["include_pointer"], False)
        self.assertEqual(params["grant_id"], "grant-1")
        self.assertEqual(params["revoke_epoch"], 3)
        self.assertEqual(params["topology_id"], monitorslib.topology_id(MONITORS))

    def test_one_audit_line_when_it_opens_none_when_it_is_kept(self) -> None:
        self.outcomes[:] = ["opened", "reused", "recreated"]
        self.start()
        for _ in range(3):
            self.handle.keep_buffer(force=True)
        events = [(event, fields["outcome"]) for event, fields in self.gate.audits]
        self.assertEqual(events, [("screen_buffer_open", "opened"),
                                  ("screen_buffer_open", "recreated")])
        fields = self.gate.audits[0][1]
        self.assertEqual(
            fields, {"outcome": "opened", "seconds": 60, "fps": 15, "max_mb": 256, "monitors": 2})

    def test_an_admitted_call_asks_at_most_every_few_seconds(self) -> None:
        self.start()
        self.handle.keep_buffer(force=True)
        self.clock[0] += 1.0
        self.assertIsNone(self.handle.keep_buffer())
        self.clock[0] += rustlib.BUFFER_RECHECK_SECONDS
        self.assertIsNotNone(self.handle.keep_buffer())
        self.assertEqual(len(self.helpers[0].buffer_requests()), 2)

    def test_nothing_is_asked_before_the_share_opens_or_after_it_closes(self) -> None:
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.start()
        self.handle.close()
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.assertTrue(all(not h.buffer_requests() for h in self.helpers))

    def test_off_and_other_desktops_ask_nothing(self) -> None:
        self.start()
        self.cfg.desktop.screen_buffer_seconds = 0
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.cfg.desktop.screen_buffer_seconds = 60
        with mock.patch.object(compositorlib, "current", return_value=compositorlib.KWIN):
            self.assertIsNone(self.handle.keep_buffer(force=True))
        self.assertEqual(self.helpers[0].buffer_requests(), [])

    def test_a_refusal_or_a_broken_helper_never_raises(self) -> None:
        self.outcomes[:] = [
            {"code": "SCREEN_LOCKED", "message": "locked"},
            RuntimeError("the helper died"),
            "opened",
        ]
        self.start()
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.assertIsNone(self.handle.keep_buffer(force=True))
        # After a lock the next admitted call opens it again.
        self.assertEqual(self.handle.keep_buffer(force=True)["outcome"], "opened")

    def test_a_helper_from_before_v1_is_not_asked_again(self) -> None:
        self.outcomes[:] = [{"code": "UNKNOWN_METHOD", "message": "unknown"}]
        self.start()
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.assertIsNone(self.handle.keep_buffer(force=True))
        self.assertEqual(len(self.helpers[0].buffer_requests()), 1)

    def test_a_new_grant_starts_at_once(self) -> None:
        self.start()
        self.handle.keep_buffer(force=True)
        self.handle.close()
        self.start()
        self.assertIsNotNone(self.handle.keep_buffer())

    def test_the_runtime_asks_through_the_provider_and_swallows_errors(self) -> None:
        provider = RustCaptureProvider(self.cfg, gate=self.gate, screencast=self.handle)
        runtime = DesktopRuntime(
            capture_provider=provider,
            input_provider=mock.Mock(),
            accessibility_provider=mock.Mock(),
            gate=self.gate,
        )
        self.start()
        runtime.keep_screen_buffer(force=True)
        self.assertEqual(len(self.helpers[0].buffer_requests()), 1)
        with mock.patch.object(self.handle, "keep_buffer", side_effect=RuntimeError("boom")):
            runtime.keep_screen_buffer(force=True)


class ScreenBufferSettingsTests(unittest.TestCase):
    def test_the_example_values_are_read(self) -> None:
        desktop = load_config(str(ROOT / "config.example.toml")).desktop
        self.assertEqual(
            (desktop.screen_buffer_seconds, desktop.screen_buffer_fps,
             desktop.screen_buffer_max_mb),
            (60, 15, 256),
        )

    def test_out_of_range_values_stop_the_load(self) -> None:
        for key, value in (("screen_buffer_seconds", 3), ("screen_buffer_seconds", 301),
                           ("screen_buffer_fps", 0), ("screen_buffer_fps", 31),
                           ("screen_buffer_max_mb", 8), ("screen_buffer_max_mb", 4096)):
            text = (ROOT / "config.example.toml").read_text(encoding="utf-8")
            text = text.replace(f"\n{key} = ", f"\n{key} = {value}\n# was ", 1)
            with self.subTest(key=key, value=value), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / "config.toml"
                path.write_text(text, encoding="utf-8")
                with self.assertRaises(SystemExit):
                    configlib.load_config(str(path))

    def test_zero_turns_it_off(self) -> None:
        text = (ROOT / "config.example.toml").read_text(encoding="utf-8")
        text = text.replace("\nscreen_buffer_seconds = 60", "\nscreen_buffer_seconds = 0", 1)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "config.toml"
            path.write_text(text, encoding="utf-8")
            self.assertEqual(configlib.load_config(str(path)).desktop.screen_buffer_seconds, 0)

    def test_the_settings_command_knows_the_bounds(self) -> None:
        self.assertTrue(settingslib.in_bounds("desktop.screen_buffer_seconds", 0))
        self.assertFalse(settingslib.in_bounds("desktop.screen_buffer_seconds", 4))
        self.assertTrue(settingslib.in_bounds("desktop.screen_buffer_fps", 30))
        self.assertFalse(settingslib.in_bounds("desktop.screen_buffer_max_mb", 2049))


if __name__ == "__main__":
    unittest.main()
