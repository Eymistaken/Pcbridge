#!/usr/bin/env python3
"""Which background jobs have a time limit, and which do not.

`shell_run_background` and `agent_run` jobs run until they end or job_cancel
stops them: a default limit used to apply to them too, and a browser opened
through `shell_run_background` closed when its job ran out after 30 minutes
(2026-11-28). `computer_task` drives the screen, so it alone keeps
`[limits] default_job_timeout` when the call sets no `timeout`.
"""

from __future__ import annotations

import asyncio
import re
import sys
import tempfile
import time
import unittest
import warnings
from pathlib import Path

from fastmcp import FastMCP

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge import tools as toolslib  # noqa: E402
from pcbridge.desktop.runtime import DesktopRuntime  # noqa: E402
from pcbridge.desktop.safety import ActivityState, SafetyGate, ScreenLockState  # noqa: E402
from pcbridge.jobs import JobManager  # noqa: E402
from pcbridge.shots import ShotStore  # noqa: E402
from tests.contracts.test_desktop_state import (  # noqa: E402
    AccessibilityProvider,
    AvailableInputProvider,
    CaptureOnlyProvider,
    FakeDesktopStateProvider,
    make_config as make_desktop_config,
)
from tests.contracts.test_mcp_errors import build_mcp, make_config  # noqa: E402


def started_job(text: str) -> str:
    found = re.search(r"(?:`|\*\*)(\d{8}-\d{6}-[0-9a-f]{6})(?:`|\*\*)", text)
    if not found:
        raise AssertionError(f"no job id in: {text!r}")
    return found.group(1)


def settle(jobs: JobManager, job_id: str) -> None:
    """Let the `true` job write its exit code before its directory goes."""
    exit_code = jobs.job_dir(job_id) / "exit_code"
    end = time.monotonic() + 5
    while not exit_code.exists() and time.monotonic() < end:
        time.sleep(0.02)


class JobManagerTimeLimitTests(unittest.TestCase):
    def test_a_job_without_timeout_has_no_deadline(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            jobs = JobManager(Path(raw) / "jobs")
            job_id = jobs.start(kind="shell", argv=["true"], cwd=Path(raw))
            meta = jobs.read_meta(job_id)
            settle(jobs, job_id)
        self.assertEqual(meta["timeout"], 0)
        self.assertIsNone(meta["deadline"])

    def test_a_job_with_timeout_keeps_its_deadline(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            jobs = JobManager(Path(raw) / "jobs")
            job_id = jobs.start(kind="shell", argv=["true"], cwd=Path(raw), timeout=5)
            meta = jobs.read_meta(job_id)
            settle(jobs, job_id)
        self.assertEqual(meta["timeout"], 5)
        self.assertAlmostEqual(meta["deadline"], meta["started_at"] + 5, delta=1)


class ToolTimeLimitTests(unittest.TestCase):
    """The configured `default_job_timeout` (60 in these configs) must not
    reach a shell or agent job."""

    def setUp(self) -> None:
        # A job outlives the Popen object that started it, by design.
        warnings.simplefilter("ignore", ResourceWarning)
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.mcp, _tree = build_mcp(self.root)
        self.jobs = JobManager(make_config(self.root).jobs_dir)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def start(self, name: str, **kwargs) -> dict:
        tool = asyncio.run(self.mcp.get_tool(name))
        job_id = started_job(tool.fn(**kwargs))
        settle(self.jobs, job_id)
        return self.jobs.read_meta(job_id)

    def test_shell_run_background_has_no_time_limit_by_default(self) -> None:
        meta = self.start("shell_run_background", command="true")
        self.assertEqual(meta["timeout"], 0)
        self.assertIsNone(meta["deadline"])

    def test_shell_run_background_keeps_a_timeout_the_call_sets(self) -> None:
        meta = self.start("shell_run_background", command="true", timeout=7)
        self.assertEqual(meta["timeout"], 7)

    def test_agent_run_has_no_time_limit_by_default(self) -> None:
        meta = self.start("agent_run", prompt="hello", agent="contract", wait_seconds=0)
        self.assertEqual(meta["timeout"], 0)
        self.assertIsNone(meta["deadline"])


class RecordingJobs:
    def __init__(self) -> None:
        self.timeouts: list[int | None] = []

    def start(self, **kwargs) -> str:
        self.timeouts.append(kwargs.get("timeout"))
        return "job-time-limit"


class ComputerTaskTimeLimitTests(unittest.TestCase):
    def run_task(self, **kwargs) -> tuple[list[int | None], int]:
        with tempfile.TemporaryDirectory() as raw:
            cfg = make_desktop_config(Path(raw))
            cfg.desktop.unlock_idle_seconds = 0
            state = FakeDesktopStateProvider(
                ScreenLockState.KNOWN_UNLOCKED, ActivityState.KNOWN, idle_ms=90_000)
            gate = SafetyGate(cfg, state_provider=state)
            gate.unlock(5)
            runtime = DesktopRuntime(
                capture_provider=CaptureOnlyProvider(),
                input_provider=AvailableInputProvider(),
                accessibility_provider=AccessibilityProvider(),
                desktop_state_provider=state,
                gate=gate,
            )
            jobs = RecordingJobs()
            mcp = FastMCP("time-limit-contract")
            toolslib.register(mcp, cfg, jobs, ShotStore(cfg), transport="stdio", runtime=runtime)
            tool = asyncio.run(mcp.get_tool("computer_task"))
            try:
                tool.fn(goal="Check the time limit", agent="contract", wait_seconds=0,
                        force=False, **kwargs)
            finally:
                runtime.close()
        return jobs.timeouts, cfg.default_job_timeout

    def test_computer_task_keeps_the_configured_limit(self) -> None:
        timeouts, configured = self.run_task()
        self.assertEqual(timeouts, [configured])

    def test_computer_task_takes_the_timeout_the_call_sets(self) -> None:
        timeouts, _configured = self.run_task(timeout=0)
        self.assertEqual(timeouts, [0])


if __name__ == "__main__":
    unittest.main()
