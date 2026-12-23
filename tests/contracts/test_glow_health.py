"""An alive process or a ready JSON field alone cannot authorize control."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

from pcbridge.desktop import glowstate
from pcbridge.desktop.lease import LeaseToken
from pcbridge.desktop import monitors
from tests.contracts.test_hyprland_monitors import output

# The program that runs, not a link or a wrapper that leads to it.
PYTHON = Path("/proc/self/exe").resolve()
FIXTURE = Path(__file__).resolve().parents[1] / "fixtures/native/glow_health_cases.json"


class GlowHealthTests(unittest.TestCase):
    def test_x11_frame_records_match_the_shared_fixture(self):
        data = json.loads(FIXTURE.read_text())
        token = LeaseToken(data["token"]["grant_id"], data["token"]["revoke_epoch"])
        x11 = data["x11"]
        for case in x11["cases"]:
            record = {**data["base"], **x11["patch"], **case["patch"]}
            with self.subTest(case["name"]):
                self.assertEqual(glowstate.matches(record, token, display="", signature="",
                                                   x11_display=x11["display"],
                                                   now_ms=case["now_ms"]), case["expected"])
        # A Hyprland reader never takes an X11 record, and the other way round.
        record = {**data["base"], **x11["patch"]}
        self.assertFalse(glowstate.matches(record, token, display=data["display"],
                                           signature=data["signature"], now_ms=10500))
        self.assertFalse(glowstate.matches(data["base"], token, display="", signature="",
                                           x11_display=":0", now_ms=10500))

    def test_output_identity_and_geometry_must_cover_the_current_table(self):
        table = monitors.resolve_state(monitors._hyprland_state([output("Virtual-1", 0, 0)]))
        record = {"topology_id": monitors.topology_id(table), "outputs": ["Virtual-1"], "strip_count": 4}
        self.assertTrue(glowstate.covers_outputs(record, table))
        renamed = monitors.resolve_state(monitors._hyprland_state([output("Virtual-2", 0, 0)]))
        self.assertEqual(monitors.topology_id(table), monitors.topology_id(renamed))
        self.assertFalse(glowstate.covers_outputs(record, renamed))
        changed = monitors.resolve_state(monitors._hyprland_state([output("Virtual-1", 0, 0, scale=1.25)]))
        self.assertFalse(glowstate.covers_outputs(record, changed))
        table = monitors.resolve_state(monitors._hyprland_state([
            output("Virtual-1", 0, 0), output("Virtual-2", 1280, 0)]))
        swapped = monitors.resolve_state(monitors._hyprland_state([
            output("Virtual-2", 0, 0), output("Virtual-1", 1280, 0)]))
        record = {"topology_id": monitors.topology_id(table),
                  "outputs": [m.connector for m in table], "strip_count": 8}
        self.assertEqual(monitors.topology_id(table), monitors.topology_id(swapped))
        self.assertFalse(glowstate.covers_outputs(record, swapped))

    def test_shared_native_refusal_fixture(self):
        data = json.loads(FIXTURE.read_text())
        token = LeaseToken(**data["token"])
        for case in data["cases"]:
            with self.subTest(case=case["name"]):
                self.assertIs(glowstate.matches({**data["base"], **case["patch"]}, token,
                    display=data["display"], signature=data["signature"], now_ms=case["now_ms"]), case["expected"])

    def writer(self, *words: str, **environment: str) -> subprocess.Popen:
        """A process with the words of a frame writer. Its program is this Python."""
        folder = tempfile.mkdtemp(prefix="pcb-glow-")
        self.addCleanup(shutil.rmtree, folder, ignore_errors=True)
        for name in ("glow-watch", "idle-watch"):
            Path(folder, name).write_text("print(flush=True); import sys; sys.stdin.read()")
        env = {**os.environ, "WAYLAND_DISPLAY": "wayland-1", "HYPRLAND_INSTANCE_SIGNATURE": "fixture-session",
               **environment}
        process = subprocess.Popen([PYTHON, *words], cwd=folder, env=env, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE)
        self.addCleanup(process.stdout.close)
        self.addCleanup(process.wait)
        self.addCleanup(process.stdin.close)
        process.stdout.readline()
        return process

    def test_writer_role_requires_actual_grant_and_session_arguments(self):
        token = LeaseToken("fixture-grant", 2)
        data = json.loads(FIXTURE.read_text())
        self.assertEqual((data["display"], data["signature"]), ("wayland-1", "fixture-session"))
        with tempfile.TemporaryDirectory() as temporary, mock.patch.dict(
                os.environ, WAYLAND_DISPLAY="wayland-1", HYPRLAND_INSTANCE_SIGNATURE="fixture-session"):
            directory = Path(temporary).resolve()

            def accepts(*words: str, binary: Path = PYTHON, **environment: str) -> bool:
                process = self.writer(*words, **environment)
                record = {**data["base"], "grant_id": token.grant_id, "revoke_epoch": 2, "pid": process.pid,
                          "owner_pid": os.getpid(),
                          "writer_start_ticks": glowstate._writer_start_ticks(process.pid),
                          "owner_start_ticks": glowstate._writer_start_ticks(os.getpid())}
                path = directory / glowstate.STATE_FILE
                path.write_text(json.dumps(record))
                path.chmod(0o600)
                return glowstate.read(directory, token, binary=binary, now_ms=10500) is not None

            valid = ("glow-watch", str(directory), "fixture-grant", "2")
            self.assertTrue(accepts(*valid))
            self.assertFalse(accepts("glow-watch", str(directory), "previous-grant", "2"))
            self.assertFalse(accepts("glow-watch", str(directory), "fixture-grant", "3"))
            self.assertFalse(accepts("glow-watch", "/another/state", "fixture-grant", "2"))
            self.assertFalse(accepts("idle-watch", str(directory), "fixture-grant", "2"))
            self.assertFalse(accepts(*valid, WAYLAND_DISPLAY="wayland-2"))
            self.assertFalse(accepts(*valid, HYPRLAND_INSTANCE_SIGNATURE="another"))
            self.assertFalse(accepts(*valid, binary=Path("/bin/sh")))

    def test_reader_rejects_untrusted_files_and_dead_or_reused_processes(self):
        data = json.loads(FIXTURE.read_text())
        token = LeaseToken(**data["token"])
        with tempfile.TemporaryDirectory() as temporary, mock.patch.dict(
                os.environ, WAYLAND_DISPLAY=data["display"], HYPRLAND_INSTANCE_SIGNATURE=data["signature"]):
            directory = Path(temporary).resolve()
            writer = self.writer("glow-watch", str(directory), token.grant_id, str(token.revoke_epoch))
            record = {**data["base"], "pid": writer.pid, "owner_pid": os.getpid(),
                      "writer_start_ticks": glowstate._writer_start_ticks(writer.pid),
                      "owner_start_ticks": glowstate._writer_start_ticks(os.getpid())}
            path = directory / glowstate.STATE_FILE

            def read(**changed):
                if changed:
                    path.write_text(json.dumps({**record, **changed}))
                return glowstate.read(directory, token, binary=PYTHON, now_ms=10500)

            self.assertIsNone(read())
            path.write_text(json.dumps(record))
            path.chmod(0o600)
            self.assertEqual({**read(), "x11_display": ""}, {**record, "x11_display": ""})
            # The number of either process belongs to another one by now.
            self.assertIsNone(read(writer_start_ticks=record["writer_start_ticks"] + 1))
            self.assertIsNone(read(owner_start_ticks=record["owner_start_ticks"] + 1))
            # A process that is not the writer's parent does not own it.
            self.assertIsNone(read(owner_pid=os.getppid(),
                                   owner_start_ticks=glowstate._writer_start_ticks(os.getppid())))
            self.assertIsNotNone(read(**record))
            path.chmod(0o644)
            self.assertIsNone(read())
            path.chmod(0o600)
            path.write_bytes(b"x" * 8193)
            self.assertIsNone(read())
            path.write_text("[]")
            self.assertIsNone(read())
            path.unlink()
            target = directory / "actual.json"
            target.write_text(json.dumps(record))
            target.chmod(0o600)
            path.symlink_to(target)
            self.assertIsNone(read())
            path.unlink()
            target.rename(path)
            self.assertIsNotNone(read())
            writer.stdin.close()
            writer.wait()
            self.assertIsNone(read())


if __name__ == "__main__":
    unittest.main()
