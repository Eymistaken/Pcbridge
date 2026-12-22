"""The tray icon's daemon side (what a click does, which terminal opens, on
which desktops it runs) and the grant's frame on KDE Plasma. No icon, frame
or terminal is opened: every process is a stub."""

from __future__ import annotations

import os
import stat
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import anyio

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge import daemon  # noqa: E402
from pcbridge.desktop import glowowner, idlewatch, session, tray  # noqa: E402
from pcbridge.desktop.lease import LeaseStore  # noqa: E402


class ClickTests(unittest.TestCase):
    def test_a_word_from_the_helper_acts_on_the_daemons_own_grant(self) -> None:
        gate = mock.Mock()
        runtime = SimpleNamespace(gate=gate)
        with mock.patch.object(tray, "open_ui") as open_ui:
            tray.act("lock", runtime)
            tray.act("unlock", runtime)
            tray.act("open", runtime)
            tray.act("anything else", runtime)
        gate.lock.assert_called_once_with()
        gate.unlock.assert_called_once()
        self.assertEqual(gate.unlock.call_args.kwargs["granted_by"], "pcbridge tray")
        open_ui.assert_called_once_with()

    def test_a_refused_unlock_is_shown_and_does_not_stop_the_icon(self) -> None:
        gate = mock.Mock()
        gate.unlock.side_effect = RuntimeError("the screen is locked")
        with mock.patch.object(tray, "_notify") as notify:
            tray.act("unlock", SimpleNamespace(gate=gate))
        notify.assert_called_once_with("the screen is locked")

    def test_the_terminal_is_the_users_or_the_first_installed(self) -> None:
        installed = {"konsole", "kitty", "myterm"}
        with mock.patch.object(tray.shutil, "which",
                               side_effect=lambda p: f"/bin/{p}" if p in installed else None):
            with mock.patch.dict(os.environ, {"TERMINAL": ""}):
                self.assertEqual(tray.terminal_argv(["pcbridge"]), ["/bin/konsole", "-e", "pcbridge"])
            with mock.patch.dict(os.environ, {"TERMINAL": "kitty"}):
                self.assertEqual(tray.terminal_argv(["pcbridge"]), ["/bin/kitty", "pcbridge"])
            with mock.patch.dict(os.environ, {"TERMINAL": "myterm"}):
                self.assertEqual(tray.terminal_argv(["pcbridge"]), ["/bin/myterm", "-e", "pcbridge"])
            installed.clear()
            self.assertIsNone(tray.terminal_argv(["pcbridge"]))


class WhereTests(unittest.TestCase):
    def test_the_frame_and_the_icon_run_only_where_nothing_else_shows_them(self) -> None:
        frames, icons = set(), set()
        binary = Path("/opt/pcbridge-native")
        for kind in (session.GNOME, session.KDE, session.HYPRLAND, session.CINNAMON, session.XFCE,
                     session.UNKNOWN):
            cfg = SimpleNamespace(desktop=SimpleNamespace(enabled=True), native=None)
            off = SimpleNamespace(desktop=SimpleNamespace(enabled=False), native=None)
            with mock.patch.object(session, "desktop_kind", return_value=kind), \
                    mock.patch("pcbridge.native.discover_native_binary", return_value=binary):
                if daemon.grant_frame_binary(cfg):
                    frames.add(kind)
                if daemon.tray_icon_binary(off):     # the icon does not need desktop control
                    icons.add(kind)
                self.assertIsNone(daemon.grant_frame_binary(off))
        self.assertEqual(frames, {session.KDE})
        self.assertEqual(icons, {session.KDE, session.HYPRLAND, session.XFCE})


class _Nothing:
    """A helper's stderr that is already at its end."""

    def __aiter__(self):
        return self

    async def __anext__(self) -> bytes:
        raise StopAsyncIteration


class HelperTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name).resolve()
        self.log = self.dir / "calls"

    def helper(self, body: str) -> Path:
        path = self.dir / "helper"
        path.write_text(f'#!/bin/sh\necho "$@" >> "{self.log}"\n{body}\n')
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        return path

    def calls(self) -> list[str]:
        return self.log.read_text().splitlines() if self.log.exists() else []

    def run_until(self, function, *args, done, **kwargs) -> None:
        async def go() -> None:
            async with anyio.create_task_group() as tg:
                async def start() -> None:
                    await function(*args, **kwargs)

                tg.start_soon(start)
                with anyio.fail_after(10):
                    while not done():
                        await anyio.sleep(0.02)
                tg.cancel_scope.cancel()

        anyio.run(go)

    def test_each_printed_line_is_handed_over_whole(self) -> None:
        got: list[str] = []
        binary = self.helper("printf 'lo'; sleep 0.1; printf 'ck\\nopen\\n'; sleep 30")
        self.run_until(idlewatch.supervise_helper, [str(binary), "tray"], "tray icon",
                       on_line=got.append, done=lambda: len(got) >= 2)
        self.assertEqual(got, ["lock", "open"])

    def test_plasma_gets_one_frame_per_grant_whoever_opened_it(self) -> None:
        store = LeaseStore(self.dir)
        binary = self.helper("exit 0")
        started: list = []

        def done() -> bool:
            if not started:
                started.append(store.grant(until=time.time() + 60, reason="", granted=time.time(), granted_by="pcbridge unlock"))
            return bool(self.calls())

        with mock.patch.object(glowowner, "GRANT_POLL_S", 0.02):
            self.run_until(glowowner.show_grants, self.dir, binary, done=done)
        token = started[0].token()
        self.assertEqual(self.calls()[0], f"glow-watch {self.dir} {token.grant_id} {token.revoke_epoch}")

    def test_stopping_a_helper_that_just_ended_is_no_error(self) -> None:
        """Seen on a slow CI runner: the daemon stopped between the helper's
        end and its wait(), and kill() raised ProcessLookupError."""
        LeaseStore(self.dir).grant(until=time.time() + 60, reason="", granted=time.time(),
                                   granted_by="desktop_unlock")
        binary = self.helper("exit 0")
        for function, args in ((glowowner.show_grants, (self.dir, binary)),
                               (idlewatch.supervise_helper, ([str(binary)], "tray icon"))):
            waiting: list = []

            async def wait(self) -> int:
                waiting.append(self)
                await anyio.sleep(0 if len(waiting) > 1 else 30)
                return 0

            process = type("Ended", (), {"stdout": None, "stderr": _Nothing(), "wait": wait,
                                         "kill": mock.Mock(side_effect=ProcessLookupError)})()
            with self.subTest(function.__name__), \
                    mock.patch("anyio.open_process", mock.AsyncMock(return_value=process)):
                self.run_until(function, *args, done=lambda: bool(waiting))
                process.kill.assert_called_once_with()

    def test_a_frame_that_cannot_be_drawn_keeps_the_grant_and_waits(self) -> None:
        store = LeaseStore(self.dir)
        store.grant(until=time.time() + 60, reason="", granted=time.time(), granted_by="desktop_unlock")
        binary = self.helper("echo 'no layer shell' >&2; exit 1")
        seen: list[str] = []
        with mock.patch.object(glowowner.log, "warning", side_effect=lambda *a: seen.append(a[0] % a[1:])):
            self.run_until(glowowner.show_grants, self.dir, binary, done=lambda: bool(seen))
        self.assertIn("no layer shell", seen[0])
        self.assertEqual(len(self.calls()), 1)
        self.assertTrue(store.snapshot().is_active())


if __name__ == "__main__":
    unittest.main()
