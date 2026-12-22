"""Activity › Actions: what was done through pcbridge, from the audit log.

Newest first, read from the end of `audit.log` (and its rotated `.1`) a
page at a time in a worker, so a full log never slows the screen. Nothing
new is stored: the view only reads what the tools already record, and the
log never held contents (the command but not its output, the path but not
the file). Enter opens an entry as it was written.
"""

from __future__ import annotations

import json
import time
from typing import Any

from rich.text import Text
from textual import on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical
from textual.widgets import DataTable, Static

from . import auditlog
from .pane import Pane, while_mounted
from .theme import PALETTE
from .widgets import Button, FitTable, Segmented

PAGE = 22

CSS = """
ActivityPane .filters {
    height: auto;
    margin-bottom: 1;
}
ActivityPane #activity-kind {
    margin-bottom: 1;
}
.short ActivityPane #activity-kind {
    margin-bottom: 0;
}
ActivityPane #activity-table {
    height: 1fr;
}
ActivityPane #activity-error {
    height: auto;
    color: $pb-error;
}
ActivityPane #entry-nav {
    height: 1;
    margin-top: 1;
}
ActivityPane #entry-page {
    width: auto;
    color: $pb-muted;
    padding: 0 1;
}
"""

RESULT_TOKENS = {"refused": "error", "failed": "error", "stopped": "warning"}


class ActivityTable(FitTable, inherit_bindings=False):
    """The table without its own Page Up / Page Down: those page the log."""

    BINDINGS = [b for b in DataTable.BINDINGS
                if getattr(b, "key", "") not in ("pageup", "pagedown")]


def day_label(ts: str, now: float | None = None) -> str:
    day = ts[:10]
    now = time.time() if now is None else now
    if day == time.strftime("%Y-%m-%d", time.localtime(now)):
        return "Today"
    if day == time.strftime("%Y-%m-%d", time.localtime(now - 86400)):
        return "Yesterday"
    return day


def result_text(result: str) -> Text:
    return Text(result, style=PALETTE[RESULT_TOKENS.get(result, "dim" if result in ("ok", "exit 0")
                                                         else "text")])


class ActivityPane(Pane):
    FOOTER = [("enter", "Details", "key:enter"), ("pgdn", "Older", "key:pagedown"),
              ("pgup", "Newer", "key:pageup"), ("k", "Kind", "key:k"), ("c", "App", "key:c"),
              ("y", "Copy", "key:y")]

    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.page = 0
        self.kind = "all"
        self.client = "all"
        self.entries: list[auditlog.Entry] = []
        self.more = False
        self.loaded = False
        self._request = 0

    def compose(self) -> ComposeResult:
        with Vertical(classes="filters"):
            yield Segmented([("all", "Everything")] + [(k, auditlog.KIND_LABELS[k]) for k in auditlog.KINDS],
                            id="activity-kind")
            yield Segmented([("all", "Every app")], id="activity-client")
        yield Static("", id="activity-error")
        yield ActivityTable(flex="WHAT", drop=("KIND", "CLIENT"), id="activity-table", show_header=False)
        with Horizontal(id="entry-nav"):
            yield Button("‹ Newer", id="entry-newer", compact=True)
            yield Static("", id="entry-page")
            yield Button("Older ›", id="entry-older", compact=True)

    def on_mount(self) -> None:
        self.query_one("#activity-error").display = False
        self.query_one("#activity-table", DataTable).add_columns("TIME", "CLIENT", "KIND", "WHAT", "RESULT")

    def shown(self) -> None:
        if not self.loaded:
            self.loaded = True
            self.load()

    def config_changed(self) -> None:
        if self.loaded:
            self.load()

    # -- reading -------------------------------------------------------------------

    def keep(self):
        kind, client = self.kind, self.client

        def keep(e: auditlog.Entry) -> bool:
            if kind != "all" and e.kind != kind:
                return False
            return client == "all" or (e.client or "local") == client

        return keep

    def load(self) -> None:
        cfg = getattr(self.app, "cfg", None)
        if cfg is None:
            self._error("The config does not load; the audit log's place is in it.")
            return
        self._request += 1
        self._page_worker(cfg, self.page, self.keep(), self._request)

    @work(thread=True, group="activity")
    def _page_worker(self, cfg: Any, page: int, keep: Any, request: int) -> None:
        try:
            entries, more = self.app.backend.audit_page(cfg, page * PAGE, PAGE, keep)
            error = ""
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            entries, more, error = [], False, str(exc)
        self.app.post(self._page_loaded, entries, more, error, request)

    def _error(self, text: str) -> None:
        line = self.query_one("#activity-error", Static)
        line.update(f"✕ {text}" if text else "")
        line.display = bool(text)

    @while_mounted
    def _page_loaded(self, entries: list, more: bool, error: str, request: int) -> None:
        if request != self._request:
            return
        if error:
            self._error(f"The audit log could not be read: {error}")
            return
        self._error("")
        self.entries = entries
        self.more = more
        self._render_clients()
        self.fill()
        self._render_nav()

    def _render_clients(self) -> None:
        seen: dict[str, int] = {}
        for e in self.entries:
            name = e.client or "local"
            seen[name] = seen.get(name, 0) + 1
        top = sorted(seen, key=lambda n: -seen[n])[:5]
        if self.client != "all" and self.client not in top:
            top.insert(0, self.client)
        self.query_one("#activity-client", Segmented).set_options(
            [("all", "Every app")] + [(n, n) for n in top], self.client)

    def fill(self) -> None:
        table = self.query_one("#activity-table", ActivityTable)
        table.clear()
        day = None
        for i, e in enumerate(self.entries):
            label = day_label(e.ts)
            if label != day:
                day = label
                table.add_row("", "", "", Text(label, style=f"bold {PALETTE['muted']}"), "", key=f"day:{i}")
            table.add_row(Text(e.ts[11:19], style=PALETTE["dim"]),
                          Text(e.client or "local", style=PALETTE["muted"]),
                          Text(e.kind, style=PALETTE["dim"]),
                          Text(e.event).append(f"  {e.what()}", style=PALETTE["dim"]),
                          result_text(e.result), key=str(i))
        if not self.entries:
            table.add_row("", "", "", Text("Nothing here yet." if self.page == 0 else "No older entry.",
                                           style=PALETTE["dim"]), "")
        table.fit()
        first = next((r for r, k in enumerate(table.rows) if not str(k.value).startswith("day:")), 0)
        table.move_cursor(row=first)

    def _render_nav(self) -> None:
        self.query_one("#entry-page", Static).update(f"page {self.page + 1}")
        self.query_one("#entry-newer", Button).disabled = self.page == 0
        self.query_one("#entry-older", Button).disabled = not self.more
        self.query_one("#entry-nav").display = self.page > 0 or self.more

    def selected(self) -> auditlog.Entry | None:
        table = self.query_one("#activity-table", DataTable)
        if not table.row_count:
            return None
        key = str(table.coordinate_to_cell_key((table.cursor_row, 0)).row_key.value)
        return self.entries[int(key)] if key.isdigit() and int(key) < len(self.entries) else None

    @on(DataTable.RowSelected, "#activity-table")
    def press_enter(self) -> None:
        e = self.selected()
        if e is not None:
            from .dialogs import TextView

            self.app.push_screen(TextView(f"{e.event} · {e.ts.replace('T', ' ')}",
                                          json.dumps(e.data, indent=2, ensure_ascii=False)))

    # -- filters and pages ----------------------------------------------------------

    @on(Segmented.Changed, "#activity-kind")
    def _kind(self, event: Segmented.Changed) -> None:
        if event.value and event.value != self.kind:
            self.kind, self.page = event.value, 0
            self.load()

    @on(Segmented.Changed, "#activity-client")
    def _client(self, event: Segmented.Changed) -> None:
        if event.value and event.value != self.client:
            self.client, self.page = event.value, 0
            self.load()

    def press_k(self) -> None:
        self.query_one("#activity-kind", Segmented).action_move(1)

    def press_c(self) -> None:
        self.query_one("#activity-client", Segmented).action_move(1)

    @on(Button.Pressed, "#entry-older")
    def press_pagedown(self) -> None:
        if self.more:
            self.page += 1
            self.load()

    @on(Button.Pressed, "#entry-newer")
    def press_pageup(self) -> None:
        if self.page > 0:
            self.page -= 1
            self.load()

    def press_y(self) -> None:
        e = self.selected()
        if e is None:
            return
        if not self.app.backend.copy_text(e.raw):
            self.app.copy_to_clipboard(e.raw)
        self.app.notify("Copied the entry.")
