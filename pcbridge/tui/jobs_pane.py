"""The Jobs tab: the running and recent jobs, and the selected one's output.

The jobs come from the job records (`<state_dir>/jobs`), read in a worker
every two seconds while the tab is shown. Cancel asks inline and keeps the
output so far; it is recorded in the audit log. Which agents may run is in
Settings › Agents.
"""

from __future__ import annotations

import time
from typing import Any

from rich.cells import cell_len
from rich.text import Text
from textual import on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical, VerticalScroll
from textual.widgets import DataTable, Static

from .overview_pane import elapsed, job_agent, short_id
from .pane import Pane, while_mounted
from .theme import PALETTE, SPINNER
from .widgets import Button, FitTable, Segmented, key_label

CSS = """
JobsPane #jobs-filter {
    margin-bottom: 1;
}
JobsPane #jobs-table {
    max-height: 40%;
}
JobsPane #job-detail {
    height: 1fr;
    margin-top: 1;
}
JobsPane #job-prompt {
    height: auto;
    max-height: 4;
}
.short JobsPane #job-prompt {
    max-height: 1;
}
JobsPane #job-about {
    height: auto;
    color: $pb-dim;
}
JobsPane #job-output {
    height: 1fr;
    min-height: 3;
    margin-top: 1;
    scrollbar-size-vertical: 1;
}
JobsPane #job-actions, JobsPane #job-confirm {
    height: auto;
    margin-top: 1;
}
JobsPane #job-confirm-text {
    width: 1fr;
    height: auto;
    color: $pb-warning;
}
"""

STATES = {
    "running": ("⠹ running", "working"),
    "finished": ("✓ done", "ok"),
    "failed": ("✕ failed", "error"),
    "timeout": ("✕ timed out", "error"),
    "vanished": ("⊘ vanished", "warning"),
    "cancelled": ("⊘ cancelled", "warning"),
}


def state_of(job: dict) -> str:
    if job.get("status") == "failed" and job.get("exit_code") == 130:
        return "cancelled"
    return str(job.get("status") or "")


def started(ts: float, now: float | None = None) -> str:
    """When a job started: "today HH:MM", or the date for an earlier day.

    "Today" is the local day of `now` (the clock when omitted), read through
    time.time() so that a test can hold the clock still across midnight.
    """
    if not ts:
        return ""
    day = time.strftime("%Y-%m-%d", time.localtime(ts))
    today = time.strftime("%Y-%m-%d", time.localtime(time.time() if now is None else now))
    clock = time.strftime("%H:%M", time.localtime(ts))
    return f"today {clock}" if day == today else f"{day} {clock}"


class JobsPane(Pane):
    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.jobs: list[dict] = []
        self.filter = "recent"
        self.selected: str | None = None
        self.detail: dict | None = None
        self._spin = 0
        self._timer: Any = None
        self._request = 0
        self._suppress = False

    def compose(self) -> ComposeResult:
        yield Segmented([("recent", "Recent"), ("running", "Running"), ("all", "All")], id="jobs-filter")
        yield FitTable(flex="PROMPT", drop=("TIME",), id="jobs-table", show_header=False)
        with Vertical(id="job-detail"):
            yield Static("", id="job-prompt")
            yield Static("", id="job-about")
            with VerticalScroll(id="job-output", classes="box"):
                yield Static("", id="job-tail")
            with Horizontal(id="job-actions"):
                yield Button(key_label("Cancel", "c"), id="job-cancel", classes="danger", compact=True)
                yield Button(key_label("Full output", "o"), id="job-full", compact=True)
                yield Button("Copy session id", id="job-copy", compact=True)
            with Horizontal(id="job-confirm"):
                yield Static("", id="job-confirm-text")
                yield Button("Stop the job", id="job-stop", classes="danger", compact=True)
                yield Button("Keep running", id="job-keep", compact=True)

    prompt = ""

    @on(FitTable.Fitted, "#jobs-table")
    def _prompt_if_cut(self) -> None:
        room = self.query_one("#jobs-table", FitTable).flex_width
        self.query_one("#job-prompt", Static).display = 0 < room < cell_len(self.prompt)

    def on_mount(self) -> None:
        self.query_one("#jobs-table", DataTable).add_columns("STATE", "PROMPT", "AGENT", "TIME")
        self.query_one("#job-confirm").display = False
        self.poll()

    def shown(self) -> None:
        self.poll()
        if self._timer is None:
            self._timer = self.set_interval(0.1, self._tick)

    def _tick(self) -> None:
        if self.app.active_tab() != "jobs":
            return
        self._spin += 1
        if self._spin % 20 == 0:
            self.poll()
        table = self.query_one("#jobs-table", FitTable)
        for j in self.jobs:
            if j.get("status") == "running" and j["id"] in table.rows:
                table.update_cell(j["id"], table.ordered_columns[0].key, self._running_text())

    def _running_text(self) -> Text:
        return Text(f"{SPINNER[self._spin % len(SPINNER)]} running", style=PALETTE["working"])

    # -- jobs ---------------------------------------------------------------------

    def poll(self) -> None:
        cfg = getattr(self.app, "cfg", None)
        if cfg is not None:
            self._request += 1
            self._jobs_worker(cfg, self.selected, self._request)

    @work(thread=True, group="jobs")
    def _jobs_worker(self, cfg: Any, selected: str | None, request: int) -> None:
        try:
            jobs = self.app.backend.jobs(cfg, limit=40)
        except Exception:  # noqa: BLE001 - the tab shows the last list
            jobs = []
        if selected is None and jobs:
            running = [j for j in jobs if j.get("status") == "running"]
            selected = (running or jobs)[0]["id"]
        detail = None
        if selected:
            try:
                detail = self.app.backend.job_detail(cfg, selected)
                detail["by"] = self.app.backend.job_started_by(cfg, selected)
            except Exception:  # noqa: BLE001 - a record being written
                detail = None
        self.app.post(self._jobs_loaded, jobs, selected, detail, request)

    @while_mounted
    def _jobs_loaded(self, jobs: list[dict], selected: str | None, detail: dict | None,
                     request: int = 0) -> None:
        if request and request != self._request:
            return  # a newer read is on its way
        self.jobs = jobs
        if self.selected is None:
            self.selected = selected
        if detail is not None and detail.get("id") == self.selected:
            self.detail = detail
        self.fill()
        self.show_detail()

    def visible(self) -> list[dict]:
        if self.filter == "running":
            return [j for j in self.jobs if j.get("status") == "running"]
        if self.filter == "recent":
            day = time.time() - 86400
            return [j for j in self.jobs if j.get("status") == "running" or (j.get("started") or 0) >= day]
        return self.jobs

    def fill(self) -> None:
        table = self.query_one("#jobs-table", FitTable)
        rows = self.visible()
        cells = []
        for j in rows:
            label, token = STATES.get(state_of(j), (state_of(j), "muted"))
            state = self._running_text() if state_of(j) == "running" else Text(label, style=PALETTE[token])
            cells.append((j["id"], [state,
                                    Text(" ".join((j.get("label") or "").split())),
                                    Text(job_agent(j) or j.get("kind", ""), style=PALETTE["muted"]),
                                    Text(elapsed(j.get("elapsed", 0)), style=PALETTE["muted"])]))
        ids = [k for k, _c in cells]
        if ids and ids == [str(k.value) for k in table.rows]:
            # Same jobs: update the cells in place, so the cursor stays put.
            for key, values in cells:
                for column, value in zip(table.ordered_columns, values):
                    table.update_cell(key, column.key, value)
            table.fit()
            return
        self._suppress = True
        table.clear()
        for key, values in cells:
            table.add_row(*values, key=key)
        if not rows:
            nothing = {"running": "No job is running.", "recent": "No job in the last day."}
            table.add_row("", Text(nothing.get(self.filter, "No job yet.") if self.jobs else
                                   "No job yet. Ask an agent to run one with agent_run.",
                                   style=PALETTE["dim"]), "", "")
        table.fit()
        if self.selected in ids:
            table.move_cursor(row=ids.index(self.selected), animate=False)
        self.call_after_refresh(self._unsuppress)

    def _unsuppress(self) -> None:
        self._suppress = False

    @on(Segmented.Changed, "#jobs-filter")
    def _filter(self, event: Segmented.Changed) -> None:
        if event.value and event.value != self.filter:
            self.filter = event.value
            self.fill()

    @on(DataTable.RowHighlighted, "#jobs-table")
    def _row(self, event: DataTable.RowHighlighted) -> None:
        key = event.row_key.value if event.row_key else None
        if self._suppress:
            return  # the table was rebuilt, not moved by a person
        if key and key != self.selected and any(j["id"] == key for j in self.jobs):
            self.select_job(str(key))

    def select_job(self, job_id: str) -> None:
        """Show one job (Home's running jobs open it here)."""
        self.selected = job_id
        self.detail = None
        if all(j["id"] != job_id for j in self.visible()):
            # Only a job the filter hides changes it, and the picker says so.
            self.filter = "all"
            picker = self.query_one("#jobs-filter", Segmented)
            picker.set_options(picker.options, self.filter)
        self._hide_confirm()
        self.show_detail()
        self.poll()

    def show_detail(self) -> None:
        d = self.detail
        job = next((j for j in self.jobs if j["id"] == self.selected), None)
        self.query_one("#job-detail").display = job is not None or d is not None
        if job is None and d is None:
            return
        info = {**(job or {}), **(d or {})}
        state = state_of(info)
        # The table already says what the job is and how it goes; here is the
        # rest of a prompt that did not fit in it.
        prompt = " ".join(str(info.get("prompt") or info.get("label") or "").split())
        self.prompt = prompt
        self.query_one("#job-prompt", Static).update(Text(prompt))
        self._prompt_if_cut()
        about = [f"job {short_id(info['id'])}", started(info.get("started") or 0), f"by {info['by']}" if info.get("by") else "",
                 str(info.get("model") or ""), str(info.get("cwd") or "")]
        self.query_one("#job-about", Static).update(Text(" · ".join(a for a in about if a)))
        tail = (d or {}).get("tail") if d else None
        box = self.query_one("#job-output", VerticalScroll)
        follow = box.scroll_y >= box.max_scroll_y - 1
        self.query_one("#job-tail", Static).update(
            Text(tail if tail else ("Reading the output…" if d is None else "No output yet."),
                 style=PALETTE["text"] if tail else PALETTE["dim"]))
        running = state == "running"
        if follow and running:
            box.call_after_refresh(box.scroll_end, animate=False)
        self.query_one("#job-cancel", Button).display = running
        self.query_one("#job-copy", Button).display = bool(info.get("session_id"))

    # -- actions --------------------------------------------------------------------

    @on(Button.Pressed, "#job-cancel")
    def press_c(self) -> None:
        job = next((j for j in self.jobs if j["id"] == self.selected), None)
        if job is None or job.get("status") != "running":
            return
        agent = job_agent(job)
        self.query_one("#job-confirm-text", Static).update(
            f"Stop job {short_id(job['id'])}{f' ({agent})' if agent else ''}? Its output so far is kept.")
        confirm = self.query_one("#job-confirm")
        confirm.display = True
        self.query_one("#job-actions").display = False
        self.query_one("#job-keep", Button).focus()

    def _hide_confirm(self) -> None:
        self.query_one("#job-confirm").display = False
        self.query_one("#job-actions").display = True

    @on(Button.Pressed, "#job-keep")
    def _keep(self) -> None:
        self._hide_confirm()

    @on(Button.Pressed, "#job-stop")
    def _stop(self) -> None:
        self._hide_confirm()
        if self.selected:
            self._cancel_worker(self.selected)

    @work(thread=True, group="jobs-cancel")
    def _cancel_worker(self, job_id: str) -> None:
        try:
            msg = self.app.backend.cancel_job(self.app.cfg, job_id)
            ok = True
        except Exception as exc:  # noqa: BLE001
            msg, ok = str(exc), False
        self.app.post(self._cancelled, job_id, msg, ok)

    @while_mounted
    def _cancelled(self, job_id: str, msg: str, ok: bool) -> None:
        self.app.notify(f"Job {short_id(job_id)}: {msg}." if ok else msg,
                        severity="information" if ok else "error")
        self.poll()

    @on(Button.Pressed, "#job-full")
    def press_o(self) -> None:
        if self.detail is None:
            return
        from .dialogs import TextView

        self.app.push_screen(TextView(f"Job {short_id(self.detail['id'])} · full output",
                                      self.detail.get("output") or "No output yet."))

    @on(Button.Pressed, "#job-copy")
    def _copy(self) -> None:
        sid = (self.detail or {}).get("session_id")
        if sid:
            if not self.app.backend.copy_text(sid):
                self.app.copy_to_clipboard(sid)
            self.app.notify("Session id copied.")
