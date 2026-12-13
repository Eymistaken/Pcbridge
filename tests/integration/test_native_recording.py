#!/usr/bin/env python3
"""Recordings across the real helper and the host's reader (stage V2).

The helper's test mode records with a compositor and a stream that exist
only in that process: every start delivers three made-up frames of one
128x64 monitor. Nothing is shared or captured. This checks what the unit
tests on each side cannot: that the files the helper writes are the files
`desktop/recording.py` reads, and that the helper's error codes arrive as
the host's.
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge.desktop import recording as recordinglib  # noqa: E402
from pcbridge.desktop.errors import DesktopError, ErrorCode  # noqa: E402
from pcbridge.desktop.safety import SafetyGate  # noqa: E402
from pcbridge.native.client import NativeClient  # noqa: E402

SPACE = {"max_bytes": 1 << 30, "room_bytes": 2 << 30, "min_free_bytes": 0}


def _config(root: Path) -> SimpleNamespace:
    return SimpleNamespace(
        state_dir=root / "state",
        audit_log=root / "audit.log",
        audit_max_bytes=0,
        desktop=SimpleNamespace(
            enabled=True,
            unlock_default_minutes=15,
            unlock_max_minutes=120,
            unlock_idle_seconds=90,
            max_actions_per_second=0,
            idle_guard_seconds=0,
            shot_keep_hours=24,
        ),
    )


@unittest.skipUnless(sys.platform.startswith("linux"), "native lifecycle uses Linux")
class NativeRecordingIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        if not (ROOT / "rust" / "Cargo.toml").is_file():
            raise unittest.SkipTest("builds the native test harness; needs the rust/ workspace of a git checkout")
        from pcbridge.desktop.safety import ScreenLockState, observe_screen_lock

        if observe_screen_lock().state != ScreenLockState.KNOWN_UNLOCKED:
            raise unittest.SkipTest("needs an unlocked desktop session: the helper checks the real screen lock")
        completed = subprocess.run(
            ["cargo", "build", "-p", "pcbridge-native", "--features", "test-harness"],
            cwd=ROOT / "rust", capture_output=True, text=True, timeout=300,
        )
        if completed.returncode != 0:
            raise RuntimeError(completed.stderr)
        cls.native_binary = ROOT / "rust/target/debug/pcbridge-native"

    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.addCleanup(self._dir.cleanup)
        self.root = Path(self._dir.name)
        self.cfg = _config(self.root)
        gate = SafetyGate(self.cfg)
        gate.unlock(5, reason="integration")
        token = gate.current_token()
        assert token is not None
        self.grant = {"grant_id": token.grant_id, "revoke_epoch": token.revoke_epoch}
        # `--test-mode`, always: the production helper would record the real
        # screen.
        wrapper = self.root / "native-test-mode"
        wrapper.write_text(
            f'#!/bin/sh\nexec "{self.native_binary}" --test-mode "$@"\n', encoding="utf-8"
        )
        wrapper.chmod(0o700)
        self.client = NativeClient(wrapper, state_dir=self.cfg.state_dir,
                                   runtime_dir=self.root / "runtime")
        self.addCleanup(self.client.close)

    def status(self) -> dict:
        return self.client.request("capture.record_status").result

    def wait_frames(self, frames: int) -> dict:
        deadline = time.monotonic() + 5
        while True:
            status = self.status()
            if (status.get("recording") or {}).get("frames") == frames:
                return status
            self.assertLess(time.monotonic(), deadline, status)
            time.sleep(0.02)

    def test_what_the_helper_writes_is_what_the_host_reads(self) -> None:
        started = self.client.request("capture.record_start", {
            **self.grant, **SPACE, "topology_id": "v1|test", "fps": 0,
            "max_seconds": 60, "duration": True,
        }).result
        rid = started["id"]
        self.assertTrue(recordinglib.valid_id(rid), rid)
        self.wait_frames(3)

        with self.assertRaises(DesktopError) as busy:
            self.client.request("capture.record_start", {
                **self.grant, **SPACE, "topology_id": "v1|test", "max_seconds": 5,
            })
        self.assertIs(busy.exception.code, ErrorCode.RECORDING_ACTIVE)

        stopped = self.client.request("capture.record_stop").result
        self.assertTrue(stopped["stopped"])
        found = recordinglib.find(self.cfg, rid)
        self.assertIsNotNone(found)
        assert found is not None
        self.assertEqual(found.state, "finished")
        self.assertEqual(found.end_code, "REQUESTED")
        self.assertEqual(found.directory.stat().st_mode & 0o777, 0o700)
        index = recordinglib.read_index(found.directory)
        self.assertEqual([line["n"] for line in index], [1, 2, 3])
        self.assertEqual(index[1]["boxes"], [[0, 0, 128, 64]])
        self.assertIn("monitor 1 · 2 frame(s), up to 8192 px changed", recordinglib.timeline(index))
        self.assertEqual(recordinglib.key_frames(index), [1, 2, 3])
        self.assertIn(f"**{rid}** (recording) · finished",
                      recordinglib.describe(dict(found.summary)))
        self.assertEqual([item.id for item in recordinglib.list_recordings(self.cfg)], [rid])

        frame = self.client.request("capture.record_frame",
                                    {**self.grant, "id": rid, "number": 3})
        self.assertTrue(frame.binary.startswith(b"\x89PNG"))
        with self.assertRaises(DesktopError) as gone:
            self.client.request("capture.record_frame", {**self.grant, "id": rid, "number": 9})
        self.assertIs(gone.exception.code, ErrorCode.RECORDING_NOT_FOUND)

    def test_a_clip_and_a_helper_that_stops_mid_recording(self) -> None:
        with self.assertRaises(DesktopError) as no_history:
            self.client.request("capture.buffer_clip", {
                **self.grant, **SPACE, "topology_id": "v1|test", "seconds": 10})
        self.assertIs(no_history.exception.code, ErrorCode.BUFFER_NOT_OPEN)
        self.client.request("capture.buffer_open", {
            **self.grant, "topology_id": "v1|test", "seconds": 60, "fps": 15,
            "max_bytes": 64 << 20})
        deadline = time.monotonic() + 5
        while self.client.request("capture.buffer_status", {
                **self.grant, "topology_id": "v1|test"}).result.get("frames") != 3:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.02)
        clip = self.client.request("capture.buffer_clip", {
            **self.grant, **SPACE, "topology_id": "v1|test", "seconds": 10}).result
        found = recordinglib.find(self.cfg, clip["id"])
        assert found is not None
        self.assertEqual((found.kind, found.end_code), ("clip", "CLIP"))
        self.assertEqual(len(recordinglib.read_index(found.directory)), 3)

        started = self.client.request("capture.record_start", {
            **self.grant, **SPACE, "topology_id": "v1|test", "max_seconds": 60}).result
        self.wait_frames(3)
        self.client.close()
        running = recordinglib.find(self.cfg, started["id"])
        assert running is not None
        self.assertEqual(running.state, "finished")
        self.assertEqual(running.end_code, "HELPER_STOPPED")


if __name__ == "__main__":
    unittest.main()
