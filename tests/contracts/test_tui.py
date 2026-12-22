"""The terminal UI, driven headless with Textual's pilot: real widgets, real
mouse clicks and keys, a fake backend. Nothing here touches the machine's
config, grant or daemon.
"""

from __future__ import annotations

import asyncio
import contextlib
import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge.cli.grant import GrantError, GrantState  # noqa: E402
from pcbridge.config import ConfigError  # noqa: E402
from pcbridge.tui.app import PcbridgeApp  # noqa: E402
from pcbridge.tui.dialogs import Confirm, UnlockConfirm  # noqa: E402
from pcbridge.tui.backend import Backend  # noqa: E402

SIZE = (120, 38)
NARROW = (80, 38)


class FakeBackend(Backend):
    def __init__(self, enabled: bool = True, config_error: str = "") -> None:
        self.enabled = enabled
        self.config_error = config_error
        self.open = False
        self.calls: list[str] = []
        self.cfg = SimpleNamespace(
            db_path=Path("/nowhere/oauth.db"), audit_log=Path("/nowhere/audit.log"),
            jobs_dir=Path("/nowhere/jobs"), audit_max_bytes=5_000_000,
            desktop=SimpleNamespace(enabled=enabled, unlock_default_minutes=15, unlock_max_minutes=120,
                                    unlock_idle_seconds=90),
            tools_profile="core", source_path=Path("/nowhere/config.toml"), warnings=[],
        )

    def load_config(self):
        if self.config_error:
            raise ConfigError(self.config_error)
        return self.cfg

    def grant_state(self, cfg):
        return GrantState(self.open, 754 if self.open else 0, self.enabled, "",
                          754 if self.open else 0)

    def lock(self, cfg):
        self.calls.append("lock")
        self.open = False
        return "Desktop control closed."

    def unlock(self, cfg, minutes):
        self.calls.append(f"unlock {minutes}")
        if not self.enabled:
            raise GrantError("disabled")
        self.open = True
        return "Desktop control open for 15 min."

    def status(self):
        return {"version": "x", "install": "git", "service": "active", "socket_unit": "active",
                "daemon": {"version": "9.9", "pid": 42}, "jobs_running": [], "remote_tunnel": "closed"}

    def restart(self, cfg):
        self.calls.append("restart")
        return "daemon 9.9 running, pid 43"

    def editor(self):
        raise NotImplementedError

    def tools(self, cfg):
        return []

    def clients(self):
        return []

    def remote_clients(self, cfg):
        return {"clients": [], "registrations": 0, "static_token": False,
                "remote_profile": "core", "remote_profile_set": False}

    def connected_remote(self, cfg):
        return 0

    checks = [
        {"group": "install", "name": "version", "status": "info", "detail": "pcbridge x", "fix": "",
         "fixed": False, "fixable": False},
        {"group": "daemon", "name": "pcbridge.service", "status": "warn",
         "detail": "pcbridge.service differs from this version's unit", "fix": "pcbridge doctor --fix",
         "fixed": False, "fixable": True},
        {"group": "agents", "name": "tmux", "status": "warn", "detail": "missing (tmux tools)",
         "fix": "sudo apt install tmux", "fixed": False, "fixable": False},
    ] + [{"group": "config", "name": f"check {i}", "status": "ok", "detail": "fine", "fix": "",
          "fixed": False, "fixable": False} for i in range(5)]

    def doctor(self, only=None):
        self.doctor_calls = getattr(self, "doctor_calls", [])
        self.doctor_calls.append(f"doctor {only[1]}" if only else "doctor")
        out = [dict(c) for c in self.checks]
        if only:
            for c in out:
                if (c["group"], c["name"]) == only:
                    c["fixed"] = True
            self.checks = out
        return out

    def remote_apps(self, cfg):
        return 2

    def journal(self, lines=300, before=""):
        return []

    def journal_follow(self, after=""):
        return iter(())

    panel_mode = "always"

    def panel_icon_status(self):
        return self.panel_mode, "Changes apply immediately and persist across logins."

    def set_panel_icon_mode(self, mode):
        self.calls.append(f"panel {mode}")
        self.panel_mode = mode
        return self.panel_icon_status()

    def jobs(self, cfg, limit=40, only_running=False):
        return list(getattr(self, "job_rows", []))

    def audit_page(self, cfg, skip, count, keep=None):
        rows = list(getattr(self, "audit_rows", []))
        if keep is not None:
            rows = [e for e in rows if keep(e)]
        return rows[skip:skip + count], len(rows) > skip + count


def run(coro):
    return asyncio.run(coro)


async def settle(app, pilot) -> None:
    await pilot.pause()
    await app.workers.wait_for_complete()
    await pilot.pause()


async def show(app, pilot, page: str) -> None:
    """Open one page, as the palette's "Go to" does."""
    app.action_show_tab(page)
    await settle(app, pilot)


class FrozenTime:
    """The time module with time() and monotonic() held still.

    TUI code reads the clock as `time.time()` and `time.monotonic()`; patching
    a module's `time` with this one makes ages, "today" and the logo's
    reactions independent of how slow the runner is or when the run starts.
    Everything else (localtime, strftime with a value, ...) is the real module.
    """

    def __init__(self, wall: float, mono: float = 1000.0) -> None:
        self.wall = wall
        self.mono = mono

    def time(self) -> float:
        return self.wall

    def monotonic(self) -> float:
        return self.mono

    def __getattr__(self, name: str):
        return getattr(time, name)


@contextlib.contextmanager
def frozen_clock(wall: float, *modules, mono: float = 1000.0):
    """Hold the clock at `wall` (and `mono`) for the given modules."""
    fake = FrozenTime(wall, mono)
    with contextlib.ExitStack() as stack:
        for module in modules:
            stack.enter_context(mock.patch.object(module, "time", fake))
        yield fake


def text_of(app, selector: str) -> str:
    return str(app.query_one(selector).render())


def screen_text(app) -> list[str]:
    """The screen as plain text, one string per row (what a person reads)."""
    return ["".join(seg.text for seg in strip) for strip in app.screen._compositor.render_strips()]


def flat(app) -> str:
    """The screen's words with the wrapping and the box borders taken out."""
    return " ".join(" ".join(screen_text(app)).replace("│", " ").split())


def words_of(node) -> str:
    """The words a widget and its children show, wrapping taken out."""
    from textual.widgets import Button, Static

    from rich.console import Console

    parts = []
    for w in [node, *node.query("*")]:
        if isinstance(w, Button):
            parts.append(str(w.label))
        elif hasattr(w, "label") and type(w).__name__ == "CheckLine":
            parts.append(("[x] " if w.value else "[ ] ") + w.label)
        elif isinstance(w, Static):
            visual = w.render()
            renderable = getattr(visual, "_renderable", visual)
            if isinstance(renderable, str) or hasattr(renderable, "plain"):
                parts.append(str(renderable))
            else:
                console = Console(width=500, record=True, file=open("/dev/null", "w"))
                console.print(renderable)
                parts.append(console.export_text())
    return " ".join(" ".join(parts).split())


class FrameTests(unittest.TestCase):
    def test_the_bar_shows_the_grant_and_a_click_unlocks_then_locks(self) -> None:
        backend = FakeBackend()

        async def go():
            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                self.assertIn("◆ Locked", text_of(app, "#bar-grant"))
                button = app.query_one("#grant-button")
                self.assertEqual(str(button.label), "Unlock 15 min")
                self.assertFalse(button.disabled)
                self.assertEqual("pcbridge", text_of(app, "#bar-title"))

                await pilot.click("#grant-button")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["unlock None"])
                self.assertIn("◇ Unlocked 12:34", text_of(app, "#bar-grant"))
                self.assertEqual(str(button.label), "Lock l")

                await pilot.press("l")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["unlock None", "lock"])
                self.assertIn("Locked", text_of(app, "#bar-grant"))

        run(go())

    def test_the_duration_menu_unlocks_at_once_for_the_picked_time(self) -> None:
        backend = FakeBackend()

        async def go():
            from pcbridge.tui.app import DurationMenu
            from textual.widgets import OptionList

            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                await pilot.click("#grant-menu")
                await pilot.pause()
                self.assertIsInstance(app.screen, DurationMenu)
                menu = app.screen.query_one(OptionList)
                labels = [str(menu.get_option_at_index(i).prompt) for i in range(menu.option_count)]
                self.assertEqual(labels, ["Unlock desktop control for", "  5 min", "● 15 min",
                                          "  30 min", "  1 h", "  2 h (max)"])
                menu.highlighted = 4
                await pilot.press("enter")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["unlock 60"])
                await pilot.press("l")
                await settle(app, pilot)
                self.assertEqual(str(app.query_one("#grant-button").label), "Unlock 1 h")
                # While it is unlocked, a pick starts the clock over.
                await pilot.click("#grant-button")
                await settle(app, pilot)
                await pilot.click("#grant-menu")
                await pilot.pause()
                app.screen.query_one(OptionList).highlighted = 3
                await pilot.press("enter")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["unlock 60", "lock", "unlock 60", "unlock 30"])

        run(go())

    def test_the_durations_stop_at_the_maximum(self) -> None:
        from pcbridge.tui.dialogs import durations

        self.assertEqual(durations(15, 120), [5, 15, 30, 60, 120])
        self.assertEqual(durations(20, 45), [5, 15, 20, 30, 45])
        self.assertEqual(durations(10, 10), [5, 10])

    def test_the_key_asks_before_it_unlocks_but_locks_at_once(self) -> None:
        backend = FakeBackend()

        async def go():
            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                await pilot.press("l")
                await pilot.pause()
                self.assertIsInstance(app.screen, UnlockConfirm)
                text = words_of(app.screen)
                self.assertIn("Unlock desktop control?", text)
                self.assertIn("It locks after 90 s without agent input, at the latest in 2 h.", text)
                await pilot.click("#confirm-no")
                await settle(app, pilot)
                self.assertEqual(backend.calls, [])
                await pilot.press("l")
                await pilot.pause()
                await pilot.press("right")  # 15 min -> 30 min in the picker
                await pilot.pause()
                self.assertEqual(str(app.screen.query_one("#confirm-yes").label), "Unlock for 30 min enter")
                await pilot.press("enter")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["unlock 30"])
                await pilot.press("l")
                await settle(app, pilot)
                self.assertNotIsInstance(app.screen, (Confirm, UnlockConfirm))
                self.assertEqual(backend.calls, ["unlock 30", "lock"])

        run(go())

    def test_desktop_control_off_leads_to_its_setting(self) -> None:
        backend = FakeBackend(enabled=False)

        async def go():
            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                self.assertIn("Desktop control is off", text_of(app, "#bar-grant"))
                self.assertFalse(app.query_one("#grant-menu").display)
                await pilot.press("l")
                await settle(app, pilot)
                await pilot.click("#grant-button")
                await settle(app, pilot)
                self.assertEqual(app.active_tab(), "desktop")
                self.assertEqual(backend.calls, [])

        run(go())

    def test_a_broken_config_still_opens(self) -> None:
        backend = FakeBackend(config_error="port must be a number")

        async def go():
            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                self.assertIn("config error", text_of(app, "#bar-grant"))
                self.assertEqual(app.cfg_error, "port must be a number")
                await pilot.press("r")
                await settle(app, pilot)
                self.assertNotIsInstance(app.screen, Confirm)

        run(go())

    def test_five_tabs_and_their_pages_switch_with_the_mouse_and_keys(self) -> None:
        async def go():
            app = PcbridgeApp(FakeBackend())
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                header = screen_text(app)[1]
                self.assertRegex(header, r"^  pcbridge   Home  Jobs  Connections  Activity  Settings .*Unlock")
                self.assertIsNone(app.focused)
                await pilot.click("#tabs", offset=(header.index("Activity") - app.query_one("#tabs").region.x, 0))
                await pilot.pause()
                self.assertEqual(app.active_tab(), "activity")
                pressed = []
                for key in "1233344455555":
                    await pilot.press(key)
                    await pilot.pause()
                    pressed.append(app.active_tab())
                self.assertEqual(pressed, ["overview", "jobs", "connections", "remote", "connections",
                                           "activity", "logs", "activity", "desktop", "agents", "tools",
                                           "advanced", "desktop"])
                for page in app.panes:
                    app.action_show_tab(page)
                    await pilot.pause()
                    self.assertEqual(app.active_tab(), page)
                    self.assertTrue(app.active_pane().display)

        run(go())

    def test_every_page_fits_small_and_large_terminals(self) -> None:
        """No row is wider than the terminal, the bar and the footer stay,
        and nothing is laid out past the right edge."""
        async def go(size):
            app = PcbridgeApp(FakeBackend())
            async with app.run_test(size=size) as pilot:
                await settle(app, pilot)
                for page in app.panes:
                    await show(app, pilot, page)
                    rows = screen_text(app)
                    self.assertEqual({len(r) for r in rows}, {size[0]}, page)
                    self.assertIn("pcbridge", rows[0] + rows[1], page)
                    self.assertIn("Unlock", rows[0] + rows[1], page)
                    self.assertIn("? Help  q Quit", rows[-1], page)
                    for w in app.active_pane().query("*"):
                        if w.display and w.region.width and w.is_on_screen:
                            self.assertLessEqual(w.region.right, size[0], (page, size, w))

        for size in ((36, 14), (50, 20), (80, 24), (120, 38), (200, 50)):
            with self.subTest(size=size):
                run(go(size))

    def test_the_layout_follows_a_resize(self) -> None:
        async def go():
            app = PcbridgeApp(FakeBackend())
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                self.assertTrue(app.query_one("#logo-row").display)
                await pilot.resize_terminal(50, 20)
                await pilot.pause()
                base = app.screen_stack[0]
                self.assertTrue(all(base.has_class(c) for c in ("narrow", "tiny", "short")))
                self.assertFalse(app.query_one("#logo-row").display)
                self.assertTrue(base.has_class("stacked"))      # the tabs on a row of their own
                self.assertIn("Home  Jobs  Connections  Activity  Settings", screen_text(app)[1])
                # The kill switch stays on screen however small it gets.
                await pilot.click("#grant-button")
                await settle(app, pilot)
                await pilot.resize_terminal(34, 12)
                await pilot.pause()
                self.assertIn("Lock l", screen_text(app)[0])
                await pilot.resize_terminal(*SIZE)
                await pilot.pause()
                self.assertFalse(any(base.has_class(c) for c in ("narrow", "tiny", "short", "stacked")))
                self.assertTrue(app.query_one("#logo-row").display)

        run(go())

    def test_a_picker_without_room_shows_the_choice_between_arrows(self) -> None:
        from textual.app import App

        from pcbridge.tui.widgets import Segmented

        class Small(App):
            def compose(self):
                yield Segmented([("a", "Everything"), ("b", "Warnings"), ("c", "Errors")], id="pick")

        async def go():
            app = Small()
            async with app.run_test(size=(20, 5)) as pilot:
                pick = app.query_one("#pick")
                self.assertEqual(str(pick.render()), "‹  Everything  ›")
                await pilot.click("#pick", offset=(15, 0))
                self.assertEqual(pick.value, "b")
                await pilot.click("#pick", offset=(0, 0))
                self.assertEqual(pick.value, "a")

        run(go())

    def test_a_table_gives_its_space_to_one_column(self) -> None:
        from textual.app import App

        from pcbridge.tui.widgets import FitTable

        class Table(App):
            def compose(self):
                yield FitTable(flex="WHAT", drop=("EXTRA",), show_header=False, id="t")

            def on_mount(self):
                t = self.query_one("#t")
                t.add_columns("TIME", "WHAT", "EXTRA")
                t.add_row("12:00", "a long sentence that needs room", "[not markup]")
                t.fit()

        async def go(width):
            app = Table()
            async with app.run_test(size=(width, 5)) as pilot:
                await pilot.pause()
                return screen_text(app)[0]

        self.assertRegex(run(go(70)), r"12:00  a long sentence that needs room +\[not markup\]")
        self.assertNotIn("markup", run(go(35)))
        self.assertIn("…", run(go(30)))

    def test_the_footer_shows_the_tab_keys_and_is_clickable(self) -> None:
        backend = FakeBackend()

        async def go():
            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                footer = screen_text(app)[-1]
                self.assertTrue(footer.lstrip().startswith("l Lock/Unlock"), footer)
                self.assertIn("^p Commands", footer)
                self.assertTrue(footer.rstrip().endswith("? Help  q Quit"), footer)
                await pilot.click("#footer", offset=(2, 0))  # "l Lock/Unlock": asks first
                await pilot.pause()
                self.assertIsInstance(app.screen, UnlockConfirm)

        run(go())

    def test_callbacks_after_teardown_do_nothing(self) -> None:
        """The 1 s timer and worker callbacks can land while the app is shutting
        down and its widgets are gone (seen on a slow CI runner); they must
        return quietly instead of raising NoMatches."""
        from pcbridge.tui.tools_pane import ToolsPane

        async def go():
            app = PcbridgeApp(FakeBackend())
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                tools = app.query_one(ToolsPane)
                await app.query_one("#bar").remove()
                await tools.query_one("#tools-table").remove()
                await pilot.pause()
                app.refresh_grant()
                app._show_status(FakeBackend().status())
                app._grant_done()
                tools._loaded([], "", "full")
                await pilot.pause()

        run(go())

    def test_restart_asks_first_and_clears_the_notice(self) -> None:
        backend = FakeBackend()

        async def go():
            from pcbridge import settings as S

            app = PcbridgeApp(backend)
            async with app.run_test(size=SIZE) as pilot:
                await settle(app, pilot)
                app.note_restart_due(2, S.RESTART_DAEMON)
                await pilot.press("r")
                await pilot.pause()
                self.assertIsInstance(app.screen, Confirm)
                await pilot.click("#confirm-no")
                await settle(app, pilot)
                self.assertEqual(backend.calls, [])
                self.assertEqual(app.restart_due, 2)
                await pilot.press("r")
                await pilot.pause()
                await pilot.click("#confirm-yes")
                await settle(app, pilot)
                self.assertEqual(backend.calls, ["restart"])
                self.assertEqual(app.restart_due, 0)

        run(go())


if __name__ == "__main__":
    unittest.main()
