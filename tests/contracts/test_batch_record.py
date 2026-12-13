#!/usr/bin/env python3
"""The `record` step of `computer_batch` (stage V3 of the recording plan).

The batch engine knows no device (`ops` -> `batch` only), so the budget and
the stop rules of a recording step are tested here without a click, a
screen share or a helper: the step reaches `Ops.record`, the engine waits
for it with `Ops.record_finish`, and the plan pays for its length up front.
The recorder behind `Ops` is tested through `computer_batch` with the fake
share of `test_screen_frames`.
"""

from __future__ import annotations

import asyncio
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from fastmcp import FastMCP  # noqa: E402

from pcbridge import tools as toolslib  # noqa: E402
from pcbridge.desktop import batch as batchlib  # noqa: E402
from pcbridge.desktop import compositor as compositorlib  # noqa: E402
from pcbridge.desktop import monitors as monitorslib  # noqa: E402
from pcbridge.desktop import ops as opslib  # noqa: E402
from pcbridge.desktop.runtime import create_runtime  # noqa: E402
from pcbridge.jobs import JobManager  # noqa: E402
from pcbridge.shots import ShotStore  # noqa: E402
from tests.contracts.test_batch_safety import Desk, RecordingOps, TempDirTest  # noqa: E402
from tests.contracts.test_screen_frames import FakeFramesShare  # noqa: E402
from tests.contracts.test_screen_record import (  # noqa: E402
    GNOME,
    MONITORS,
    Gate,
    RecordingCapture,
    make_config,
    text,
)


def plan(*items: dict) -> list[batchlib.Action]:
    return batchlib.parse(json.dumps(list(items)))


class RecordOps(RecordingOps):
    """Ops that write down the recording's start and finish too."""

    def __init__(self, **kwargs) -> None:
        super().__init__(**kwargs)
        self.finished: list[float] = []

    def record(self, ms, monitor, region, shot, fps):
        return self._do("record", f"{ms} {region}")

    def record_finish(self, budget_left):
        self.finished.append(budget_left)
        return "`rec-1-0001`, 3 frame(s)"


class ParseTests(unittest.TestCase):
    def test_a_record_step_needs_its_length_within_bounds(self) -> None:
        step = plan({"a": "record", "ms": 2000, "region": [10, 20, 300, 200]})[0]
        self.assertEqual(step.args, {"ms": 2000, "monitor": None,
                                     "region": [10, 20, 300, 200], "shot": None, "fps": None})
        self.assertEqual(step.describe(), "record 2000 ms of [10, 20, 300, 200]")
        for bad in ({"a": "record"}, {"a": "record", "ms": 50},
                    {"a": "record", "ms": batchlib.MAX_RECORD_MS + 1},
                    {"a": "record", "ms": 500, "region": [1, 2, 3]},
                    {"a": "record", "ms": 500, "region": [1, 2, 3, "4"]},
                    {"a": "record", "ms": 500, "shot": "m1-abc123"},
                    {"a": "record", "ms": 500, "region": [1, 2, 30, 40], "shot": "m1-abc123",
                     "monitor": 1},
                    {"a": "record", "ms": 500, "fps": 90}):
            with self.assertRaises(batchlib.BatchError, msg=bad):
                plan(bad)

    def test_one_recording_per_list(self) -> None:
        with self.assertRaisesRegex(batchlib.BatchError, "one `record` step"):
            plan({"a": "record", "ms": 500}, {"a": "wait", "ms": 10},
                 {"a": "record", "ms": 500})

    def test_its_length_is_paid_for_in_the_estimate(self) -> None:
        steps = plan({"a": "record", "ms": 2000}, {"a": "wait", "ms": 1000})
        self.assertAlmostEqual(batchlib.estimate(steps),
                               (batchlib.COST_MS["record"] + 2000 + 1000) / 1000)


class EngineTests(TempDirTest):
    def test_the_steps_after_it_run_at_once_and_the_end_waits_for_it(self) -> None:
        ops = RecordOps()
        result = batchlib.run(
            plan({"a": "record", "ms": 2000}, {"a": "key", "keys": "a"},
                 {"a": "wait", "ms": 100}),
            ops, budget=30.0, sleep=lambda _s: None)
        self.assertEqual(ops.log, ["record 2000 None", "key a"])
        self.assertEqual(len(ops.finished), 1)
        self.assertGreater(ops.finished[0], 25.0)
        self.assertEqual(result.recording, "`rec-1-0001`, 3 frame(s)")
        self.assertIn("🎞 Recording: `rec-1-0001`", batchlib.describe(result))

    def test_a_plan_that_does_not_fit_starts_no_recording(self) -> None:
        ops = RecordOps()
        result = batchlib.run(
            plan({"a": "record", "ms": 60_000}, {"a": "wait", "ms": 30_000}),
            ops, budget=90.0, sleep=lambda _s: None)
        self.assertEqual(result.stopped, "budget")
        self.assertIsNotNone(result.plan_seconds)
        self.assertEqual((ops.log, ops.finished, result.recording), ([], [], ""))

    def test_a_stop_after_it_still_reads_the_recording_back(self) -> None:
        ops = RecordOps()
        ops.fail_on = "key"
        result = batchlib.run(
            plan({"a": "record", "ms": 1000}, {"a": "key", "keys": "a"},
                 {"a": "key", "keys": "b"}),
            ops, budget=30.0, sleep=lambda _s: None)
        self.assertEqual(result.stopped, "error")
        self.assertEqual(len(ops.finished), 1)
        self.assertTrue(result.recording)

    def test_a_failed_start_finishes_nothing(self) -> None:
        ops = RecordOps()
        ops.fail_on = "record"
        result = batchlib.run(plan({"a": "record", "ms": 1000}, {"a": "key", "keys": "a"}),
                              ops, budget=30.0, sleep=lambda _s: None)
        self.assertEqual(result.stopped, "error")
        self.assertEqual((ops.log, ops.finished), ([], []))

    def test_a_record_step_does_not_hide_repeated_clicks(self) -> None:
        ops = RecordOps()
        result = batchlib.run(
            plan({"a": "click", "x": 5, "y": 5}, {"a": "record", "ms": 500},
                 {"a": "click", "x": 5, "y": 5}, {"a": "click", "x": 5, "y": 5}),
            ops, budget=30.0, sleep=lambda _s: None, check_focus=False)
        self.assertEqual(result.stopped, "repeat")
        self.assertEqual(len(ops.finished), 1)

    def test_the_grant_is_checked_before_the_recording_starts(self) -> None:
        desk = Desk(self.root)
        desk.grant()
        desk.admit()
        # The grant closes after the first action, before the record step.
        ops = RecordOps(on_action=lambda _kind, count: desk.gate.lock() if count == 1 else None)
        result = desk.run(plan({"a": "key", "keys": "a"}, {"a": "record", "ms": 500},
                               {"a": "key", "keys": "b"}), ops)
        self.assertEqual(result.stopped, "safety")
        self.assertEqual((ops.log, ops.finished), (["key a"], []))

    def test_pcb_do_has_no_recorder(self) -> None:
        ops = opslib.DeviceOps(object(), object(), mock.Mock(shot_search_dirs=[],
                               desktop=mock.Mock(ambiguous_coord_guard=False)), mock.Mock())
        with self.assertRaisesRegex(RuntimeError, "needs the pcbridge server"):
            ops.record(500, None, None, None, None)
        self.assertEqual(ops.record_finish(5.0), "")


class VerifyingGate(Gate):
    """The tool tests' gate, with the re-check a write sequence makes."""

    def verify(self, token):
        return self.check("verify")


class BatchRecorderTests(unittest.TestCase):
    """The recorder behind `computer_batch`, against the fake share."""

    def setUp(self) -> None:
        self.raw = tempfile.TemporaryDirectory()
        root = Path(self.raw.name)
        self.cfg = make_config(root)
        self.share = FakeFramesShare(root)
        self.share.finish_after = 0.05
        self.gate = VerifyingGate(True)
        mcp = FastMCP("batch-record")
        capture = RecordingCapture(self.cfg, self.share)
        with mock.patch.object(toolslib.safetylib, "SafetyGate", VerifyingGate):
            runtime = create_runtime(self.cfg, gate=self.gate, capture_provider=capture)
            toolslib.register(mcp, self.cfg, JobManager(self.cfg.jobs_dir), ShotStore(self.cfg),
                              transport="stdio", runtime=runtime)
        self.batch = asyncio.run(mcp.get_tool("computer_batch")).fn

    def tearDown(self) -> None:
        self.raw.cleanup()

    def call(self, actions: list[dict]):
        with mock.patch.object(compositorlib, "current", return_value=GNOME), \
                mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS), \
                mock.patch.object(toolslib.appslib, "extension_focus_available",
                                  return_value=True):
            return self.batch(actions=json.dumps(actions), final="none")

    def test_a_recording_step_starts_times_and_reads_back_the_recording(self) -> None:
        result = self.call([{"a": "record", "ms": 300, "region": [100, 100, 400, 300]},
                            {"a": "wait", "ms": 50}])
        out = text(result)
        self.assertEqual(len(self.share.starts), 1)
        started = self.share.starts[0]
        self.assertEqual(started["region"], [100, 100, 400, 300])
        self.assertEqual((started["max_seconds"], started["duration"], started["fps"]),
                         (1, True, 0))
        self.assertIn("🎞 Recording: `rec-", out)
        self.assertIn("screen_frames(source='rec-", out)
        self.assertIn("0.400-0.433 s", out)
        audits = {event: fields for event, fields in self.gate.audits}
        self.assertTrue(audits["screen_record_start"]["batch"])
        self.assertIn("screen_record_end", audits)

    def test_a_refused_start_stops_the_list(self) -> None:
        from pcbridge.desktop.errors import DesktopError, ErrorCategory, ErrorCode

        self.share.refuse = DesktopError(
            code=ErrorCode.RECORDING_ACTIVE, message="a recording is running already",
            category=ErrorCategory.CAPTURE, retryable=True, suggested_action="stop it")
        out = text(self.call([{"a": "record", "ms": 300}, {"a": "wait", "ms": 10}]))
        self.assertIn("a recording is running already", out)
        self.assertIn("Action failed", out)


if __name__ == "__main__":
    unittest.main()
