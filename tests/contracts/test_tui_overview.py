"""The Overview tab: the logo and its state, service, health with Fix, jobs
and recent activity, at 120 and 80 columns, with a fake backend."""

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
                                     settle, words_of)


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
    def test_service_lines_at_120_columns(self) -> None:
        async def body(app, pilot):
            text = flat(app)
            self.assertIn("SERVICE", text)
            self.assertIn("Daemon ● running · 9.9 · pid 42 Restart r", text)
            self.assertIn("Desktop ◆ locked · desktop control enabled Unlock ▾", text)
            self.assertIn("Remote ○ tunnel closed · 2 apps hold tokens Remote ›", text)
            self.assertIn("Tools core · 24 of 42 offered · remote: core, 24", text)
            self.assertIn("/nowhere/config.toml", text)
            self.assertEqual(app.query_one(Logo).glyph, "word")
            self.assertIn("idle · listening, nothing running · click the logo for the reason", text)
            footer = screen_text(app)[-1]
            self.assertIn("l Lock/Unlock  r Restart  u Upgrade  f Fix  ^p Commands  1-9 Tabs", footer)

        run(FakeBackend(), body)

    def test_health_counts_and_fixing_one_check(self) -> None:
        backend = FakeBackend()

        async def body(app, pilot):
            text = flat(app)
            self.assertIn("✓ 5 ok ▲ 2 warnings ✕ 0 failed", text)
            self.assertIn("▲ daemon pcbridge.service differs", text)
            self.assertIn("Fix this check f", text)
            self.assertEqual(backend.doctor_calls, ["doctor"])
            await pilot.press("f")
            await settle(app, pilot)
            self.assertEqual(backend.doctor_calls, ["doctor", "doctor pcbridge.service"])
            text = flat(app)
            self.assertIn("✓ 6 ok ▲ 1 warning ✕ 0 failed", text)
            self.assertNotIn("pcbridge.service differs", text)
            # The remaining warning has no unattended fix: its hint, no button.
            self.assertIn("fix: sudo apt install tmux", text)
            self.assertFalse(app.query_one("#health-fix").display)

        run(backend, body)

    def test_the_logo_follows_jobs_and_errors_and_a_click_shows_the_reason(self) -> None:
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
            self.assertIn("✕ ui_click refused · 12 s ago", flat(app))
            logo.click()
            await pilot.pause()
            reason = flat(app)
            self.assertIn("LAST ERROR ui_click from claude-code was refused at", reason)
            self.assertIn("USER_ACTIVE: the keyboard was used 3 s ago.", reason)
            self.assertIn("Activity ›", reason)
            self.assertFalse(logo.click())   # a reaction is still playing: ignored
            logo.finish()
            logo.click()
            await pilot.pause()
            self.assertNotIn("LAST ERROR", flat(app))
            logo.finish()

            backend.audit_rows = [entry(200, now=now, event="shell_run", client="codex", cmd="ls", exit=0)]
            backend.job_rows = [running_job()]
            app.panes["overview"].poll_activity()
            await settle(app, pilot)
            self.assertEqual(logo.state, "active")
            text = flat(app)
            self.assertRegex(text, r"● agent_run · claude · 2m 1[4-9]s")   # the 1 s ticker still runs
            self.assertIn("JOBS 1 running", text)
            self.assertIn("7f3a claude Fix the tests", text)

        with frozen_clock(now, auditlog, overview_pane, logo_module):
            run(backend, body)

    def test_the_logo_stays_centered_when_the_reason_opens(self) -> None:
        """2.9.2 centered the logo, its state line and the reason box as one
        block, so the logo sat at the block's left edge and moved left when
        the 84-column reason box opened with a click."""
        async def body(app, pilot):
            logo = app.query_one(Logo)
            area = app.query_one("#logo-area")
            before = logo.region.x
            middle = area.region.x + area.region.width / 2
            if logo.glyph == "word":   # the icon is centered together with its text
                self.assertLessEqual(abs(logo.region.x + logo.region.width / 2 - middle), 1)
            logo.click()
            await pilot.pause()
            self.assertTrue(app.query_one("#logo-reason").has_class("shown"))
            self.assertEqual(logo.region.x, before)
            reason = app.query_one("#logo-reason")
            self.assertLessEqual(abs(reason.region.x + reason.region.width / 2 - middle), 1)
            logo.finish()
            logo.click()
            await pilot.pause()
            self.assertEqual(logo.region.x, before)
            logo.finish()

        run(FakeBackend(), body)
        run(FakeBackend(), body, size=NARROW)

    def test_checks_with_the_same_name_each_get_a_row(self) -> None:
        """doctor reports every native helper finding as "native helper · native";
        2.9.1 crashed on the second one (a duplicate option id)."""
        backend = FakeBackend()
        backend.checks = backend.checks + [
            {"group": "native helper", "name": "native", "status": "warn", "detail": f"finding {i}",
             "fix": "", "fixed": False, "fixable": False} for i in range(3)]

        async def body(app, pilot):
            text = flat(app)
            for i in range(3):
                self.assertIn(f"finding {i}", text)
            menu = app.query_one("#health-list")
            menu.highlighted = menu.option_count - 1
            await pilot.pause()
            self.assertIn("finding 2", words_of(app.query_one("#health-detail")))
            await pilot.press("r")          # anything that redraws the list keeps working
            await pilot.press("escape")
            app.panes["overview"]._render_health()
            await pilot.pause()
            self.assertIn("finding 2", words_of(app.query_one("#health-detail")))

        run(backend, body)

    def test_the_narrow_layout_stacks_and_shows_the_icon(self) -> None:
        backend = FakeBackend()
        backend.checks = backend.checks + [
            {"group": "agents", "name": f"tool {i}", "status": "warn", "detail": f"missing {i}",
             "fix": "", "fixed": False, "fixable": False} for i in range(2)]

        async def body(app, pilot):
            rows = screen_text(app)
            self.assertTrue(all(len(r) == 80 for r in rows))
            self.assertEqual(app.query_one(Logo).glyph, "icon")
            self.assertIn("below 96 columns the wordmark gives way to the icon",
                          words_of(app.query_one("#logo-side")))
            text = flat(app)
            self.assertIn("+2 more · Show all warnings ›", text)
            await pilot.click("#health-more")
            await pilot.pause()
            self.assertIn("missing 1", flat(app))
            self.assertNotIn("1-9 Tabs", rows[-1])
            self.assertIn("? Help  q Quit", rows[-1])

        run(backend, body, size=NARROW)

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


if __name__ == "__main__":
    unittest.main()
