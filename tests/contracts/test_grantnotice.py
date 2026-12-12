"""The grant notification: a courtesy on GNOME, the grant's signal on Plasma and X11."""

from __future__ import annotations

import io
import json
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from pcbridge import paths as pathslib  # noqa: E402
from pcbridge.desktop import compositor, grantnotice  # noqa: E402


class FakeProc:
    def __init__(self, lines: str) -> None:
        self.stdout = io.StringIO(lines)
        self.pid = 4242
        self.terminated = False

    def wait(self) -> int:
        return 0

    def terminate(self) -> None:
        self.terminated = True


class GrantNoticeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        patcher = mock.patch.object(pathslib, "runtime_base", return_value=Path(self.tmp.name))
        patcher.start()
        self.addCleanup(patcher.stop)
        self.state = Path(self.tmp.name) / "pcbridge" / grantnotice.STATE_FILE

    def _show_on_gnome(self, printed: str, *, print_id: bool = True):
        answer = subprocess.CompletedProcess([], 0, printed, "")
        with mock.patch.object(compositor, "is_kde", return_value=False), \
                mock.patch.object(grantnotice, "lasting", return_value=False), \
                mock.patch.object(grantnotice, "_notify_send_has_actions",
                                  return_value=print_id), \
                mock.patch.object(grantnotice.subprocess, "run", return_value=answer) as run, \
                mock.patch.object(grantnotice.subprocess, "Popen") as popen:
            grantnotice.show("Desktop control granted", "10 min")
        popen.assert_not_called()
        return [call.args[0] for call in run.call_args_list]

    def test_gnome_shows_a_plain_notification_and_keeps_its_id(self) -> None:
        """Critical, so GNOME keeps it until it is closed (measured 2026-12-12:
        it stayed after the grant ended, and in captures). The id is kept,
        without a pid: nothing waits for a button."""
        calls = self._show_on_gnome("12\n")
        self.assertEqual(len(calls), 1)
        argv = calls[0]
        self.assertEqual(argv[0], "notify-send")
        self.assertIn("-p", argv)
        self.assertNotIn("-w", argv)
        self.assertNotIn("-A", argv)
        self.assertEqual(json.loads(self.state.read_text()), {"id": 12})

    def test_the_end_of_a_gnome_grant_closes_its_notification(self) -> None:
        self._show_on_gnome("12\n")
        with mock.patch.object(grantnotice.subprocess, "run") as run, \
                mock.patch.object(grantnotice.os, "kill") as kill:
            self.assertTrue(grantnotice.close())
        self.assertEqual(run.call_args.args[0][-3:], ["CloseNotification", "u", "12"])
        kill.assert_not_called()
        self.assertFalse(self.state.exists())

    def test_a_second_gnome_grant_does_not_leave_the_first_notification(self) -> None:
        self._show_on_gnome("12\n")
        calls = self._show_on_gnome("13\n")
        self.assertEqual(calls[0][-3:], ["CloseNotification", "u", "12"])
        self.assertEqual(calls[1][0], "notify-send")
        self.assertEqual(json.loads(self.state.read_text()), {"id": 13})

    def test_gnome_without_print_id_asks_the_notification_server(self) -> None:
        """libnotify 0.7.9 has no `-p`; the server's Notify answers the id."""
        calls = self._show_on_gnome("u 14\n", print_id=False)
        argv = calls[0]
        self.assertEqual(argv[:2], ["busctl", "--user"])
        self.assertIn("Notify", argv)
        self.assertNotIn("Lock now", argv)
        self.assertEqual(json.loads(self.state.read_text()), {"id": 14})

    def test_a_gnome_notification_without_an_id_saves_nothing(self) -> None:
        self._show_on_gnome("")
        self.assertFalse(self.state.exists())

    def test_plasma_keeps_it_open_with_a_lock_button_that_runs_the_kill_switch(self) -> None:
        locked = []
        with mock.patch.object(compositor, "is_kde", return_value=True), \
                mock.patch.object(grantnotice, "_notify_send_has_actions", return_value=True), \
                mock.patch.object(grantnotice, "_lock_now", side_effect=lambda: locked.append(1)), \
                mock.patch.object(grantnotice.subprocess, "Popen",
                                  return_value=FakeProc("7\nlock\n")) as popen:
            grantnotice.show("Desktop control granted", "10 min")
            for _ in range(100):
                if locked:
                    break
                time.sleep(0.01)
        argv = popen.call_args.args[0]
        self.assertIn("-w", argv)
        self.assertIn("lock=Lock now", argv)
        self.assertEqual(locked, [1])
        self.assertEqual(json.loads(self.state.read_text()), {"id": 7, "pid": 4242})

    def test_without_notify_send_buttons_the_bus_carries_the_lock_button(self) -> None:
        """libnotify 0.7.9 (Ubuntu 22.04, Mint 21) has no --action: busctl
        sends the notification and a busctl monitor waits for the button."""
        locked = []
        signals = "\n".join(json.dumps(line) for line in (
            {"member": "ActionInvoked", "payload": {"type": "us", "data": [8, "lock"]}},
            {"member": "ActionInvoked", "payload": {"type": "us", "data": [7, "lock"]}},
            {"member": "NotificationClosed", "payload": {"type": "uu", "data": [7, 2]}},
        )) + "\n"
        monitor = FakeProc(signals)
        sent = subprocess.CompletedProcess([], 0, "u 7\n", "")
        with mock.patch.object(compositor, "is_kde", return_value=True), \
                mock.patch.object(grantnotice, "_notify_send_has_actions", return_value=False), \
                mock.patch.object(grantnotice, "_lock_now", side_effect=lambda: locked.append(1)), \
                mock.patch.object(grantnotice.subprocess, "Popen", return_value=monitor) as popen, \
                mock.patch.object(grantnotice.subprocess, "run", return_value=sent) as run:
            grantnotice.show("Desktop control granted", "10 min")
            for _ in range(100):
                if monitor.terminated:
                    break
                time.sleep(0.01)
        self.assertEqual(popen.call_args.args[0][:3], ["busctl", "--user", "monitor"])
        notify = run.call_args.args[0]
        self.assertIn("Notify", notify)
        self.assertIn("Lock now", notify)
        # Only this notification's button counts, and only once.
        self.assertEqual(locked, [1])
        self.assertTrue(monitor.terminated)
        self.assertEqual(json.loads(self.state.read_text()), {"id": 7, "pid": 4242})

    def test_close_closes_the_notification_by_id_from_any_process(self) -> None:
        self.state.parent.mkdir(parents=True, exist_ok=True)
        # A pid that is not notify-send must not be signalled.
        self.state.write_text(json.dumps({"id": 9, "pid": 1}), encoding="utf-8")
        with mock.patch.object(grantnotice.subprocess, "run") as run, \
                mock.patch.object(grantnotice.os, "kill") as kill:
            self.assertTrue(grantnotice.close())
        self.assertEqual(run.call_args.args[0][-3:], ["CloseNotification", "u", "9"])
        kill.assert_not_called()
        self.assertFalse(self.state.exists())
        self.assertFalse(grantnotice.close(), "nothing open, nothing to close")

    def test_a_notify_send_process_is_ended(self) -> None:
        proc = subprocess.Popen(["sleep", "30"])
        self.addCleanup(proc.kill)
        self.state.parent.mkdir(parents=True, exist_ok=True)
        self.state.write_text(json.dumps({"id": 3, "pid": proc.pid}), encoding="utf-8")
        with mock.patch.object(grantnotice.subprocess, "run"), \
                mock.patch.object(grantnotice.Path, "read_bytes",
                                  return_value=b"/usr/bin/notify-send\0-w\0"), \
                mock.patch.object(grantnotice.os, "kill") as kill:
            grantnotice.close()
        kill.assert_called_once_with(proc.pid, grantnotice.signal.SIGTERM)


if __name__ == "__main__":
    unittest.main()
