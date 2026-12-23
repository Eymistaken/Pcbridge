"""The Home tab: is everything fine, and what is running.

The logo, whose color is the state; the apps, remote access and health, each a
row that leads to more; the running jobs; the last actions. Every fact is
here once: a job is in Running, so no line says that it runs. Health is `pcbridge doctor` in a worker; Fix repairs that one check only.

When a newer release is out the logo turns into a green arrow (the app
checks at start, `PcbridgeApp.upgrade_phase`); the arrow or `u` installs
it, the arrow shoots away, and "Restart to update" takes its place. In a
small terminal the logo makes room; the bar and `u` offer the same.
"""

from __future__ import annotations

import subprocess
import sys
import time
from typing import Any

from rich.text import Text
from textual import events, on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical
from textual.widgets import DataTable, OptionList, Static
from textual.widgets.option_list import Option

from .. import __version__
from . import auditlog
from .logo import Logo
from .pane import ScrollPane, while_mounted
from .theme import PALETTE, SPINNER
from .widgets import Button, FitTable, Row, SectionTitle, key_label

CSS = """
/* The scrollbar's column is always kept, so the centered logo does not
   jump one column when the jobs make the tab scroll (measured: 32 -> 31). */
OverviewPane {
    scrollbar-gutter: stable;
    align-horizontal: center;
}
OverviewPane #logo-row {
    height: auto;
    width: 100%;
    align-horizontal: center;
}
.short OverviewPane #logo-row, .tiny OverviewPane #logo-row {
    display: none;
}
OverviewPane #facts {
    height: auto;
    border: round $pb-rule;
}
.short OverviewPane #facts, .tiny OverviewPane #facts {
    border: none;
}
OverviewPane #logo-line {
    width: 100%;
    height: auto;
    text-align: center;
    margin-bottom: 1;
    display: none;
}
OverviewPane #logo-restart-box {
    width: auto;
    height: auto;
    align: center middle;
    display: none;
}
OverviewPane #logo-restart {
    background: $pb-ok;
    color: $pb-box;
    text-style: bold;
    border: none;
    height: 3;
    min-width: 24;
}
OverviewPane #logo-restart:hover {
    background: $pb-text;
}
OverviewPane #logo-restart:disabled {
    background: $pb-button;
    color: $pb-muted;
}
OverviewPane #health-panel {
    height: auto;
    margin: 1 1 0 1;
    display: none;
}
OverviewPane #health-panel.shown {
    display: block;
}
OverviewPane #health-list {
    height: auto;
    border: none;
    background: ansi_default;
    padding: 0;
}
OverviewPane #health-list > .option-list--option-highlighted {
    background: $pb-selection;
}
OverviewPane #health-fix-row {
    height: auto;
    margin-top: 1;
}
OverviewPane #health-fix-command {
    width: 1fr;
    height: auto;
    color: $pb-muted;
}
OverviewPane SectionTitle {
    margin: 1 0 0 1;
}
OverviewPane #jobs-box {
    height: auto;
}
"""


def ago(seconds: float) -> str:
    seconds = max(0, int(seconds))
    if seconds < 60:
        return f"{seconds} s ago"
    if seconds < 3600:
        return f"{seconds // 60} min ago"
    return f"{seconds // 3600} h ago"


def elapsed(seconds: float) -> str:
    seconds = max(0, int(seconds))
    if seconds < 60:
        return f"{seconds}s"
    if seconds < 3600:
        return f"{seconds // 60}m {seconds % 60:02d}s"
    return f"{seconds // 3600}h {seconds % 3600 // 60:02d}m"


def short_id(job_id: str) -> str:
    """`20261114-021133-7f3a9c` -> `7f3a`."""
    return job_id.rsplit("-", 1)[-1][:4]


def job_agent(job: dict) -> str:
    return job.get("agent") or job.get("kind", "").removeprefix("agent:")


class OverviewPane(ScrollPane):
    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.checks: list[dict] = []
        self.listed: list[dict] = []      # the problem rows, in the order shown
        self.doctor_busy = False
        self.fix_busy = False
        self.jobs: list[dict] = []
        self.recent: list[auditlog.Entry] = []
        self.state = "idle"
        self.state_entry: auditlog.Entry | None = None
        self.clients_summary = ""
        self.remote_apps: int | None = None
        self._spin = 0

    def footer(self) -> list[tuple[str, str, str]]:
        offered = getattr(self.app, "upgrade_phase", "none") not in ("none", "done")
        return [("u", "Update", "app.upgrade")] if offered else []

    # -- layout ---------------------------------------------------------------------

    def compose(self) -> ComposeResult:
        with Vertical(classes="page"):
            with Horizontal(id="logo-row"):
                yield Logo(id="logo")
                with Vertical(id="logo-restart-box"):
                    yield Button(key_label("Restart to update", "u"), id="logo-restart")
            yield Static("", id="logo-line")
            with Vertical(id="facts"):
                with Horizontal(classes="item", id="daemon-row"):
                    yield Static("", id="svc-daemon", classes="item-text")
                    yield Button("Restart", id="svc-restart", classes="primary", compact=True)
                yield Row("Apps", "svc-clients", id="row-apps")
                yield Row("Remote", "svc-remote", id="row-remote")
                yield Row("Health", "health-counts", id="row-health")
            with Vertical(id="health-panel"):
                yield OptionList(id="health-list")
                with Horizontal(id="health-fix-row"):
                    yield Button(key_label("Fix", "f"), id="health-fix", classes="primary", compact=True)
                    yield Static("", id="health-fix-command")
                    yield Button("Check again", id="health-run", classes="link", compact=True)
            with Vertical(id="jobs-box"):
                yield SectionTitle("Running")
                yield FitTable(flex="PROMPT", id="overview-jobs", show_header=False)
            yield SectionTitle("Recent")
            yield FitTable(flex="ACTION", drop=("CLIENT",), id="overview-activity", show_header=False)

    def on_mount(self) -> None:
        self.query_one("#overview-jobs", DataTable).add_columns("SPIN", "PROMPT", "AGENT", "TIME")
        self.query_one("#overview-activity", DataTable).add_columns("TIME", "ACTION", "CLIENT")
        self.query_one("#daemon-row").display = False
        self.query_one("#jobs-box").display = False
        self._show_cursors()
        logo = self.query_one("#logo", Logo)
        logo.base = getattr(self.app, "terminal_background", None)
        self.run_doctor()
        self.load_clients()
        self.set_interval(2.0, self.poll_activity)
        self.set_interval(0.1, self._tick)
        self.poll_activity()

    @on(events.DescendantFocus)
    @on(events.DescendantBlur)
    def _show_cursors(self) -> None:
        """A row is marked only while its table has the focus."""
        for table in self.query(FitTable):
            table.show_cursor = table.has_focus

    # -- the logo -------------------------------------------------------------------

    def _upgrade_line(self) -> Text | None:
        """The logo line while an upgrade is offered or runs; None otherwise."""
        app = self.app
        phase = getattr(app, "upgrade_phase", "none")
        rel = getattr(app, "upgrade_release", None)
        spin = SPINNER[int(time.monotonic() * 10) % len(SPINNER)]
        out = Text()
        if phase == "available" and rel is not None:
            out.append("Update available", style=f"bold {PALETTE['ok']}")
            out.append(f" · {__version__} → {rel.version}", style=PALETTE["muted"])
        elif phase == "installing":
            out.append(f"{spin} ", style=PALETTE["working"])
            out.append(app.upgrade_text)
            if app.upgrade_pct is not None:
                out.append(f"  {app.upgrade_pct}%", style=PALETTE["dim"])
        elif phase == "installed" and rel is not None:
            out.append(f"✓ {rel.version} is installed", style=PALETTE["ok"])
            out.append(" · restart to use it; jobs keep running", style=PALETTE["muted"])
        elif phase == "finishing":
            out.append(f"{spin} restarting", style=PALETTE["warning"])
            out.append(f" · {app.upgrade_text}", style=PALETTE["muted"])
        elif phase == "failed":
            out.append(f"✕ update failed: {app.upgrade_error}", style=PALETTE["error"])
        elif phase == "done" and app.upgrade_note:
            out.append(f"✓ updated to {app.upgrade_note.get('to')}", style=f"bold {PALETTE['ok']}")
            out.append(f" · what's new: {app.upgrade_note.get('url', '')}", style=PALETTE["muted"])
        else:
            return None
        return out

    def _logo_line(self) -> Text:
        upgrade = self._upgrade_line()
        if upgrade is not None:
            return upgrade
        if self.state == "error" and self.state_entry is not None:
            e = self.state_entry
            return Text(f"✕ {e.title} {e.what()} · {e.result} {ago(time.time() - e.when)}",
                        style=PALETTE["error"])
        return Text()

    @while_mounted
    def _render_logo_line(self) -> None:
        line = self._logo_line()
        hint = {"available": "press u", "failed": "press u to try again"}.get(
            getattr(self.app, "upgrade_phase", "none"))
        if hint:
            line.append(f" · {hint}", style=PALETTE["dim"])
        self.query_one("#logo-line", Static).update(line)
        self.query_one("#logo-line").display = bool(line)

    # -- the upgrade --------------------------------------------------------------------

    @while_mounted
    def upgrade_changed(self) -> None:
        """The app's upgrade phase changed: the arrow, the button, the line."""
        logo = self.query_one("#logo", Logo)
        box = self.query_one("#logo-restart-box")
        button = self.query_one("#logo-restart", Button)
        phase = self.app.upgrade_phase
        if phase in ("available", "failed"):
            box.display = False
            logo.display = True
            if logo.upgrade not in ("morph", "arrow"):
                logo.clear_upgrade()
                logo.show_arrow()
        elif phase == "installing":
            box.display = False
            logo.display = True
            logo.set_fill(self.app.upgrade_fill)
        elif phase in ("installed", "finishing"):
            button.disabled = phase == "finishing"
            button.label = "Restarting…" if phase == "finishing" else key_label("Restart to update", "u")
            if logo.display and logo.upgrade not in ("launch", "gone"):
                logo.launch()
                self.set_timer(0.9, self._show_restart)
            elif not logo.display or logo.upgrade == "gone":
                self._show_restart()
        else:
            box.display = False
            logo.display = True
            if logo.upgrade is not None:
                logo.clear_upgrade()
            if phase == "done":
                logo.sweep()
        self.upgrade_line_changed()

    @while_mounted
    def _show_restart(self) -> None:
        if self.app.upgrade_phase not in ("installed", "finishing"):
            return
        logo = self.query_one("#logo", Logo)
        box = self.query_one("#logo-restart-box")
        cols, rows = logo.cells
        box.styles.width = cols
        box.styles.height = rows
        logo.display = False
        box.display = True

    def upgrade_line_changed(self) -> None:
        self._render_logo_line()

    @on(Logo.UpgradeClicked)
    def _arrow_clicked(self) -> None:
        self.app.action_upgrade()

    @on(Button.Pressed, "#logo-restart")
    def _restart_to_upgrade(self) -> None:
        self.app.action_upgrade()

    def set_state(self, state: str, entry: auditlog.Entry | None, working: bool = True) -> None:
        self.state, self.state_entry = state, entry
        # A job breathes; a tool call without one is a lighter blue and still.
        self.query_one("#logo", Logo).set_state(state, working=working)
        self._render_logo_line()

    # -- polling --------------------------------------------------------------------

    def poll_activity(self) -> None:
        cfg = getattr(self.app, "cfg", None)
        if cfg is not None:
            self._activity_worker(cfg)

    @work(thread=True, exclusive=True, group="overview-activity")
    def _activity_worker(self, cfg: Any) -> None:
        try:
            entries, _more = self.app.backend.audit_page(cfg, 0, 40)
        except Exception:  # noqa: BLE001 - the overview must not fail on this
            entries = []
        try:
            jobs = self.app.backend.jobs(cfg, limit=8)
        except Exception:  # noqa: BLE001
            jobs = []
        self.app.post(self._activity_loaded, entries, jobs)

    @while_mounted
    def _activity_loaded(self, entries: list, jobs: list[dict]) -> None:
        self.recent = entries
        self.jobs = jobs
        running = [j for j in jobs if j.get("status") == "running"]
        state, entry = auditlog.logo_state(entries, len(running))
        self.set_state(state, entry, working=bool(running))
        self._render_jobs()
        self._render_activity()

    def _tick(self) -> None:
        """Ten times a second: the spinners turn, and the times count."""
        running = [j for j in self.jobs if j.get("status") == "running"]
        if not running or self.app.active_tab() != "overview":
            return
        self._spin += 1
        table = self.query_one("#overview-jobs", FitTable)
        if [str(k.value) for k in table.rows] != [j["id"] for j in running[:5]]:
            return
        spin, _prompt, _agent, clock = table.ordered_columns
        for j in running[:5]:
            table.update_cell(j["id"], spin.key, self._spinner())
            if self._spin % 10 == 0:
                table.update_cell(j["id"], clock.key, self._clock(j))
        if self._spin % 10 == 0:
            table.fit()

    def _spinner(self) -> Text:
        return Text(SPINNER[self._spin % len(SPINNER)], style=PALETTE["working"])

    def _clock(self, job: dict) -> Text:
        seconds = time.time() - job["started"] if job.get("started") else job.get("elapsed", 0)
        return Text(elapsed(seconds), style=PALETTE["muted"])

    @while_mounted
    def _render_jobs(self) -> None:
        table = self.query_one("#overview-jobs", FitTable)
        running = [j for j in self.jobs if j.get("status") == "running"]
        self.query_one("#jobs-box").display = bool(running)
        table.clear()
        for j in running[:5]:
            table.add_row(self._spinner(), Text(" ".join((j.get("label") or "").split())),
                          Text(job_agent(j), style=PALETTE["muted"]), self._clock(j), key=j["id"])
        table.fit()

    @while_mounted
    def _render_activity(self) -> None:
        table = self.query_one("#overview-activity", FitTable)
        table.clear()
        shown = [e for e in self.recent if e.kind != "remote" or e.client][:5] or self.recent[:5]
        for i, e in enumerate(shown):
            what = Text(e.title, style=PALETTE["error" if e.failed else "text"])
            what.append(f" {e.what()}", style=PALETTE["muted"])
            table.add_row(Text(e.ts[11:16], style=PALETTE["dim"]), what,
                          Text(e.client or "local", style=PALETTE["dim"]), key=str(i))
        if not shown:
            table.add_row("", Text("Nothing yet.", style=PALETTE["dim"]), "")
        table.fit()

    @on(DataTable.RowSelected, "#overview-jobs")
    def _job_selected(self, event: DataTable.RowSelected) -> None:
        job = event.row_key.value if event.row_key else None
        self.app.action_show_tab("jobs")
        pane = self.app.panes.get("jobs")
        if job and pane is not None and hasattr(pane, "select_job"):
            pane.select_job(str(job))

    @on(DataTable.RowSelected, "#overview-activity")
    def _activity_selected(self) -> None:
        self.app.action_show_tab("activity")

    # -- service ----------------------------------------------------------------------

    def status_changed(self, info: dict) -> None:
        self._render_service(info)
        if self.remote_apps is None and getattr(self.app, "cfg", None) is not None:
            self._remote_worker(self.app.cfg)

    def config_changed(self) -> None:
        self._render_service(self.app.status_info)

    @work(thread=True, exclusive=True, group="overview-remote")
    def _remote_worker(self, cfg: Any) -> None:
        try:
            n = self.app.backend.remote_apps(cfg)
        except Exception:  # noqa: BLE001
            n = 0
        self.app.post(self._remote_loaded, n)

    @while_mounted
    def _remote_loaded(self, n: int) -> None:
        self.remote_apps = n
        self._render_service(self.app.status_info)

    @while_mounted
    def _render_service(self, info: dict) -> None:
        """A row for the daemon only when something is wrong with it."""
        cfg_error = "" if getattr(self.app, "cfg", None) is not None else self.app.cfg_error
        daemon = info.get("daemon") or {}
        running = bool(daemon) and daemon.get("reachable") is not False
        row, button = self.query_one("#daemon-row"), self.query_one("#svc-restart", Button)
        text, label = "", ""
        if cfg_error:
            text = Text(f"✕ The config does not load: {cfg_error}", style=PALETTE["error"])
        elif "error" in info:
            text = Text(f"✕ Its status could not be read: {info['error']}", style=PALETTE["error"])
        elif info and not running:
            text = Text(f"✕ pcbridge is not running: {daemon.get('why', 'no answer')}",
                        style=PALETTE["error"])
            label = "Start"
        elif info.get("daemon_current") is False:
            text = Text(f"▲ {__version__} is installed, {daemon.get('version') or 'an older one'} runs",
                        style=PALETTE["warning"])
            label = "Load it"
        row.display = bool(text)
        self.query_one("#svc-daemon", Static).update(text)
        button.display = bool(label)
        if label:
            button.label = label
        remote = Text()
        if info.get("remote_tunnel") == "open":
            remote.append("◉ On", style=PALETTE["warning"])
            if self.remote_apps:
                remote.append(f" · {self.remote_apps} app{'s' if self.remote_apps != 1 else ''} signed in",
                              style=PALETTE["muted"])
        else:
            remote.append("Off", style=PALETTE["muted"])
        self.query_one("#svc-remote", Static).update(remote)

    @on(Button.Pressed, "#svc-restart")
    def _restart(self) -> None:
        # "Load it" and "Start" are the same thing: restart into the installed code.
        self.app.action_update()

    @on(Row.Chosen, "#row-apps")
    def _clients(self) -> None:
        self.app.action_show_tab("connections")

    @on(Row.Chosen, "#row-remote")
    def _remote(self) -> None:
        self.app.action_show_tab("remote")

    @on(Row.Chosen, "#row-health")
    def _health(self) -> None:
        """Open or close what was found; with nothing found, look again."""
        if not self.problems():
            self.run_doctor()
            return
        self.query_one("#health-panel").toggle_class("shown")
        self._show_check()

    def press_u(self) -> None:
        self.app.action_upgrade()

    def load_clients(self) -> None:
        self._clients_worker()

    @work(thread=True, exclusive=True, group="overview-clients")
    def _clients_worker(self) -> None:
        try:
            rows = self.app.backend.clients()
        except Exception:  # noqa: BLE001
            rows = []
        self.app.post(self.clients_loaded, rows)

    @while_mounted
    def clients_loaded(self, rows: list[dict]) -> None:
        on = [r["name"] for r in rows if r["state"] in ("connected", "outdated")]
        self.clients_summary = ", ".join(on) if on else "None connected yet"
        self.query_one("#svc-clients", Static).update(self.clients_summary)

    # -- health -------------------------------------------------------------------------

    def run_doctor(self) -> None:
        if self.doctor_busy:
            return
        self.doctor_busy = True
        self.query_one("#health-run", Button).disabled = True
        self.query_one("#health-counts", Static).update(Text("Checking…", style=PALETTE["muted"]))
        self._doctor_worker(None)

    @on(Button.Pressed, "#health-run")
    def _run_again(self) -> None:
        self.run_doctor()

    @work(thread=True, exclusive=True, group="doctor")
    def _doctor_worker(self, only: tuple[str, str] | None) -> None:
        try:
            checks, error = self.app.backend.doctor(only), ""
        except Exception as exc:  # noqa: BLE001 - shown in the section
            checks, error = [], str(exc)
        self.app.post(self._doctor_done, checks, error, only)

    @while_mounted
    def _doctor_done(self, checks: list[dict], error: str, only: tuple[str, str] | None) -> None:
        self.doctor_busy = False
        self.fix_busy = False
        self.query_one("#health-run", Button).disabled = False
        if error:
            self.query_one("#health-counts", Static).update(
                Text(f"✕ The checks could not run: {error}", style=PALETTE["error"]))
            return
        self.checks = checks
        if only is not None:
            fixed = next((c for c in checks if (c["group"], c["name"]) == only), None)
            if fixed is not None and (fixed.get("fixed") or fixed["status"] in ("ok", "info")):
                self.app.notify(f"Fixed: {only[0]} · {only[1]}.")
            else:
                self.app.notify(f"{only[0]} · {only[1]} is not fixed yet; see the explanation.",
                                severity="warning")
        self._render_health()

    def problems(self) -> list[dict]:
        out = [c for c in self.checks if c["status"] in ("warn", "fail") and not c.get("fixed")]
        return sorted(out, key=lambda c: 0 if c["status"] == "fail" else 1)

    def health_open(self) -> bool:
        return self.query_one("#health-panel").has_class("shown")

    @while_mounted
    def _render_health(self) -> None:
        problems = self.problems()
        failed = sum(1 for c in problems if c["status"] == "fail")
        warned = len(problems) - failed
        counts = Text()
        if failed:
            counts.append(f"✕ {failed} problem{'s' if failed != 1 else ''}", style=PALETTE["error"])
        if warned:
            counts.append("  " if failed else "")
            counts.append(f"▲ {warned} warning{'s' if warned != 1 else ''}", style=PALETTE["warning"])
        if not problems:
            counts.append("✓ Everything works", style=PALETTE["ok"])
        self.query_one("#health-counts", Static).update(counts)
        menu = self.query_one("#health-list", OptionList)
        kept = self.selected_check()
        menu.clear_options()
        self.listed = problems
        for i, c in enumerate(problems):
            bad = c["status"] == "fail"
            line = Text("✕ " if bad else "▲ ", style=PALETTE["error" if bad else "warning"])
            line.append(f"{c['group']}: {c['detail']}", style=PALETTE["text"])
            # By position: doctor gives several checks the same group and
            # name (each native helper finding is "native helper · native").
            menu.add_option(Option(line, id=f"check-{i}"))
        if problems:
            same = [i for i, c in enumerate(problems) if kept is not None
                    and (c["group"], c["name"], c["detail"]) == (kept["group"], kept["name"], kept["detail"])]
            menu.highlighted = same[0] if same else 0
        else:
            self.query_one("#health-panel").remove_class("shown")
        self._show_check()

    @on(OptionList.OptionHighlighted, "#health-list")
    def _highlighted(self) -> None:
        self._show_check()

    def selected_check(self) -> dict | None:
        menu = self.query_one("#health-list", OptionList)
        option = menu.highlighted_option
        if option is None or not option.id:
            return None
        index = int(option.id.removeprefix("check-"))
        listed = getattr(self, "listed", [])
        return listed[index] if index < len(listed) else None

    @while_mounted
    def _show_check(self) -> None:
        go = self.query_one("#row-health .row-go", Static)
        go.update("⌄" if self.health_open() else "›" if self.problems() else "")
        check = self.selected_check()
        fixable = check is not None and (bool(check.get("fixable")) or self._asks(check))
        hint = check.get("fix") if check is not None and not fixable else ""
        fix = self.query_one("#health-fix", Button)
        fix.display = fixable
        fix.disabled = self.fix_busy
        fix.label = "Fixing…" if self.fix_busy else key_label("Fix", "f")
        self.query_one("#health-fix-command", Static).update(Text(f"To fix it: {hint}") if hint else "")
        self.app._update_footer()

    @staticmethod
    def _asks(check: dict) -> bool:
        """`doctor --fix` repairs it, but asks or needs a password."""
        return not check.get("fixable") and str(check.get("fix") or "").startswith("pcbridge doctor --fix")

    def _fix_in_terminal(self) -> None:
        with self.app.suspend():
            subprocess.run([sys.executable, "-m", "pcbridge", "doctor", "--fix"], check=False)
            try:
                input("\nPress Enter to go back to pcbridge. ")
            except (EOFError, KeyboardInterrupt):
                pass
        self.run_doctor()

    @on(Button.Pressed, "#health-fix")
    def press_f(self) -> None:
        check = self.selected_check()
        if check is None or not self.health_open() or self.fix_busy or self.doctor_busy:
            return
        if self._asks(check):
            self._fix_in_terminal()
            return
        if not check.get("fixable"):
            return
        self.fix_busy = self.doctor_busy = True
        self.query_one("#health-fix", Button).disabled = True
        self.query_one("#health-fix", Button).label = "Fixing…"
        self._doctor_worker((check["group"], check["name"]))

    def shown(self) -> None:
        self.poll_activity()
