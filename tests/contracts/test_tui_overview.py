"""The Home tab: the logo and its state, the rows that say whether everything
is fine, health with Fix, the running jobs and recent activity, with a fake
backend."""

from __future__ import annotations

import asyncio
import json
import sys
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge.tui import auditlog, logo as logo_module, overview_pane  # noqa: E402
from pcbridge.tui.app import PcbridgeApp  # noqa: E402
from pcbridge.tui.logo import Logo  # noqa: E402
from tests.contracts.test_tui import (NARROW, SIZE, FakeBackend, flat, frozen_clock, screen_text,  # noqa: E402
                                     settle, show)


def entry(seconds_ago: float, now: float | None = None, **data) -> auditlog.Entry:
    now = time.time() if now is None else now
    data.setdefault("ts", time.strftime("%Y-%m-%dT%H:%M:%S", time.localtime(now - seconds_ago)))
    return auditlog.Entry(json.dumps(data), data)


def running_job(seconds: int = 134) -> dict:
    return {"id": "20261114-021133-7f3a9c", "kind": "agent:claude", "label": "Fix the tests",
            "status": "running", "agent": "claude", "model": "opus", "effort": "", "cwd": "/x",
            "started": time.time() - seconds, "elapsed": seconds}


def run(backend, body, size=SIZE):
    async def go():
        app = PcbridgeApp(backend)
        async with app.run_test(size=size) as pilot:
            await settle(app, pilot)
            await body(app, pilot)

    asyncio.run(go())


class OverviewTests(unittest.TestCase):
    def test_home_is_quiet_when_all_is_well_and_its_rows_lead_on(self) -> None:
        async def body(app, pilot):
            for box in ("#daemon-row", "#jobs-box", "#logo-line", "#health-panel"):
                self.assertFalse(app.query_one(box).display, box)
            text = flat(app)
            self.assertRegex(text, r"Apps None connected yet › +Remote Off › +Health ▲ 2 warnings ›")
            for row, page in (("#row-apps", "connections"), ("#row-remote", "remote")):
                await show(app, pilot, "overview")
                await pilot.click(row)
                await pilot.pause()
                self.assertEqual(app.active_tab(), page)

        run(FakeBackend(), body)

    def test_nothing_is_said_twice(self) -> None:
        """A running job is in Running, remote access in its row, and a
        stopped daemon in its own: no second place repeats them on Home."""
        backend = FakeBackend()
        backend.job_rows = [running_job()]
        backend.status = lambda: {"daemon": {"reachable": False}, "remote_tunnel": "open"}

        async def body(app, pilot):
            text = flat(app)
            for words in ("claude", "Remote", "not running"):
                self.assertEqual(text.count(words), 1, (words, text))

        run(backend, body)

    def test_a_daemon_that_needs_something_gets_a_row(self) -> None:
        cases = [({"daemon": {"reachable": False, "why": "no answer"}}, "✕ pcbridge is not running: no answer Start"),
                 ({"daemon": {"version": "1.0", "pid": 4}, "daemon_current": False},
                  "is installed, 1.0 runs Load it")]
        for status, expected in cases:
            backend = FakeBackend()
            backend.status = lambda status=status: status

            async def body(app, pilot, expected=expected):
                self.assertIn(expected, flat(app))

            with self.subTest(expected=expected):
                run(backend, body)

    def test_health_opens_and_fixes_one_check(self) -> None:
        backend = FakeBackend()

        async def body(app, pilot):
            self.assertNotIn("pcbridge.service differs", flat(app))    # closed until asked
            await pilot.press("f")                                     # and `f` does nothing yet
            await settle(app, pilot)
            self.assertEqual(backend.doctor_calls, ["doctor"])
            await pilot.click("#row-health")
            await pilot.pause()
            text = flat(app)
            self.assertIn("▲ daemon: pcbridge.service differs from this version's unit", text)
            await pilot.press("f")
            await settle(app, pilot)
            self.assertEqual(backend.doctor_calls, ["doctor", "doctor pcbridge.service"])
            text = flat(app)
            self.assertIn("▲ 1 warning", text)
            self.assertNotIn("pcbridge.service differs", text)
            # The remaining warning has no unattended fix: its hint, no button.
            self.assertIn("To fix it: sudo apt install tmux", text)
            self.assertFalse(app.query_one("#health-fix").display)

        run(backend, body)

    def test_no_problem_offers_another_check(self) -> None:
        backend = FakeBackend()
        backend.checks = [c for c in backend.checks if c["status"] == "ok"]

        async def body(app, pilot):
            self.assertIn("✓ Everything works", flat(app))
            await pilot.click("#row-health")
            await settle(app, pilot)
            self.assertEqual(backend.doctor_calls, ["doctor", "doctor"])

        run(backend, body)

    def test_the_logo_follows_jobs_and_errors(self) -> None:
        """The clock is held still: a reaction ends on the monotonic clock
        after 1.0-1.6 s and the error's age is read from the wall clock, so on
        a slow runner the reaction had ended (and "12 s ago" had become 15)
        before the assertions read them (CI, Python 3.13 and the deb job)."""
        now = float(int(time.time()))   # the audit's ts has whole seconds
        backend = FakeBackend()
        backend.audit_rows = [entry(12, now=now, event="ui_click_denied", client="claude-code",
                                    reason="USER_ACTIVE: the keyboard was used 3 s ago")]

        async def body(app, pilot):
            logo = app.query_one(Logo)
            self.assertEqual(logo.state, "error")
            self.assertIn("✕ Click · the keyboard was used 3 s ago · refused 12 s ago", flat(app))

            backend.audit_rows = [entry(200, now=now, event="shell_run", client="codex", cmd="ls", exit=0)]
            backend.job_rows = [running_job()]
            app.panes["overview"].poll_activity()
            await settle(app, pilot)
            self.assertEqual(logo.state, "active")
            self.assertRegex(flat(app), r"Running \S Fix the tests claude 2m [1-5]\ds")

        with frozen_clock(now, auditlog, overview_pane, logo_module):
            run(backend, body)

    def test_checks_with_the_same_name_each_get_a_row(self) -> None:
        """doctor reports every native helper finding as "native helper · native";
        2.9.1 crashed on the second one (a duplicate option id)."""
        backend = FakeBackend()
        backend.checks = backend.checks + [
            {"group": "native helper", "name": "native", "status": "warn", "detail": f"finding {i}",
             "fix": "", "fixed": False, "fixable": False} for i in range(3)]

        async def body(app, pilot):
            await pilot.click("#row-health")
            await pilot.pause()
            text = flat(app)
            for i in range(3):
                self.assertIn(f"finding {i}", text)
            menu = app.query_one("#health-list")
            menu.highlighted = menu.option_count - 1
            await pilot.pause()
            self.assertEqual(app.panes["overview"].selected_check()["detail"], "finding 2")
            await pilot.press("r")          # anything that redraws the list keeps working
            await pilot.press("escape")
            app.panes["overview"]._render_health()
            await pilot.pause()
            self.assertEqual(app.panes["overview"].selected_check()["detail"], "finding 2")

        run(backend, body)

    def test_a_small_terminal_drops_the_logo_and_wraps_the_findings(self) -> None:
        backend = FakeBackend()
        long = "a finding whose explanation is longer than one line of a small terminal, to the last word"
        backend.checks = [{"group": "agents", "name": "tool", "status": "warn", "detail": long,
                           "fix": "", "fixed": False, "fixable": False}]

        async def body(app, pilot):
            self.assertFalse(app.query_one("#logo-row").display)
            await pilot.click("#row-health")
            await pilot.pause()
            self.assertIn(long, flat(app))
            self.assertIn("? Help  q Quit", screen_text(app)[-1])

        run(backend, body, size=(60, 24))

    def test_logo_state_rules(self) -> None:
        now = time.time()
        ok = entry(1, event="screen_capture", client="claude.ai")
        old_error = entry(90, event="mouse_denied", client="x", reason="locked")
        fresh_error = entry(5, event="mouse_denied", client="x", reason="locked")
        self.assertEqual(auditlog.logo_state([ok], 0, now)[0], "active")
        self.assertEqual(auditlog.logo_state([old_error], 0, now)[0], "idle")
        self.assertEqual(auditlog.logo_state([fresh_error], 0, now)[0], "error")
        self.assertEqual(auditlog.logo_state([ok, fresh_error], 0, now)[0], "active")
        self.assertEqual(auditlog.logo_state([], 1, now)[0], "active")
        self.assertEqual(auditlog.logo_state([], 0, now)[0], "idle")
        # Calls a few seconds apart keep it lit (the tab polls every 2 s).
        call = entry(0, event="fs_read", client="x")
        self.assertEqual(auditlog.logo_state([call], 0, call.when + 3.5)[0], "active")
        self.assertEqual(auditlog.logo_state([call], 0, call.when + 4.5)[0], "idle")

    def test_the_logo_stays_in_its_column_when_jobs_make_the_tab_scroll(self) -> None:
        places = []
        for jobs in (0, 5):
            backend = FakeBackend()
            rows = []
            for i in range(jobs):
                j = running_job()
                j["id"] = f"20261114-02113{i}-7f3a9{i}"
                rows.append(j)
            backend.job_rows = rows

            async def body(app, pilot):
                await pilot.pause(2.5)
                await settle(app, pilot)
                places.append(app.query_one(Logo).region.x)

            run(backend, body, size=(120, 30))
        self.assertEqual(places[0], places[1])

    def test_a_job_breathes_and_a_lone_call_glows_lighter(self) -> None:
        backend = FakeBackend()
        backend.job_rows = [running_job()]

        async def body(app, pilot):
            logo = app.query_one(Logo)
            self.assertEqual(logo.targets["breathe"], 1.0)
            self.assertEqual(logo.targets["blue"], 1.0)

        run(backend, body)
        backend = FakeBackend()
        backend.audit_rows = [entry(0, event="fs_read", client="claude-code")]

        async def body2(app, pilot):
            # The first poll runs at start; a call is lit for 4 s, which a
            # slow machine can use up while waiting for a second poll.
            logo = app.query_one(Logo)
            self.assertEqual(logo.state, "active")
            self.assertEqual(logo.targets["breathe"], 0.0)
            self.assertLess(logo.targets["blue"], 1.0)

        run(backend, body2)

    def test_the_logo_is_centered(self) -> None:
        async def body(app, pilot):
            logo, row = app.query_one(Logo), app.query_one("#logo-row")
            middle = row.region.x + row.region.width / 2
            self.assertLessEqual(abs(logo.region.x + logo.region.width / 2 - middle), 1)

        run(FakeBackend(), body)
        run(FakeBackend(), body, size=NARROW)


if __name__ == "__main__":
    unittest.main()
