"""Connections › This computer: which local agents and apps use pcbridge's tools.

A table, the clients on this computer first and the ones not found last,
each with a small switch: on when the client has an enabled pcbridge entry.
The selected client shows what a change would write, from `connect
--dry-run`, before anything is written. Turning one on registers
`<launcher> stdio`; turning it off switches the entry off where the client
allows it and removes it otherwise (`cli/connect.py`). Every file is backed
up first. Reading the states runs the clients' own commands, so it happens
in a worker; so does every change.
"""

from __future__ import annotations

from typing import Any

from rich.text import Text
from textual import on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, VerticalScroll
from textual.widgets import DataTable, Static

from .pane import Pane, while_mounted
from .theme import PALETTE
from .widgets import Button, FitTable, SectionTitle, key_label, set_kind

CSS = """
ConnectionsPane #conn-status {
    height: auto;
    margin-bottom: 1;
}
ConnectionsPane #conn-state, ConnectionsPane #conn-diff {
    height: auto;
    margin-bottom: 1;
}
ConnectionsPane #conn-actions {
    height: auto;
}
"""

ON_STATES = ("connected", "outdated")


def mini_switch(on: bool, disabled: bool = False) -> Text:
    """A one-row switch: the knob right in green when on, left in gray when off."""
    if disabled:
        return Text("[ ·· ]", style=PALETTE["dim"])
    if on:
        return Text.assemble(("[ ", PALETTE["rule"]), ("━●", PALETTE["ok"]), (" ]", PALETTE["rule"]))
    return Text.assemble(("[ ", PALETTE["rule"]), ("●━", PALETTE["muted"]), (" ]", PALETTE["rule"]))


def state_text(state: str, busy: bool = False) -> Text:
    if busy:
        return Text("⠹ working…", style=PALETTE["working"])
    return {
        "connected": Text("● connected", style=PALETTE["ok"]),
        "outdated": Text("▲ needs an update", style=PALETTE["warning"]),
        "switched off": Text("off", style=PALETTE["dim"]),
        "not connected": Text("off", style=PALETTE["dim"]),
        "not installed": Text("not installed", style=PALETTE["dim"]),
    }.get(state, Text(state, style=PALETTE["dim"]))


def short_path(path: str) -> str:
    import os

    home = os.path.expanduser("~")
    return "~" + path[len(home):] if path and path.startswith(home) else (path or "")


class ConnectionsPane(Pane):
    FOOTER = [("space", "Connect/Disconnect", "key:space"), ("g", "Look again", "key:g")]

    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.rows: dict[str, dict] = {}
        self.busy: set[str] = set()
        self.changed: dict[str, str] = {}     # client -> the backup of its last change
        self.selected: str | None = None
        self._preview_request = 0

    def compose(self) -> ComposeResult:
        yield Static("Looking for your apps…", id="conn-status", classes="muted")
        with Horizontal(classes="split"):
            yield FitTable(flex="CLIENT", id="conn-table", classes="split-list", show_header=False)
            with VerticalScroll(classes="split-detail"):
                yield SectionTitle("", id="conn-title")
                yield Static("", id="conn-state")
                yield Static("", id="conn-diff", classes="box")
                with Horizontal(id="conn-actions"):
                    yield Button(key_label("Update", "u"), id="conn-update", classes="primary", compact=True)
                    yield Button("Connect", id="conn-toggle", compact=True)
                    yield Button("Open its config", id="conn-open", classes="link", compact=True)

    def on_mount(self) -> None:
        self.query_one("#conn-table", DataTable).add_columns("ON", "CLIENT", "STATE")
        self.reload()

    def reload(self) -> None:
        self._load()

    @work(thread=True, exclusive=True, group="connections")
    def _load(self) -> None:
        try:
            rows = self.app.backend.clients()
            error = ""
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            rows, error = [], str(exc)
        self.app.post(self._loaded, rows, error)

    @while_mounted
    def _loaded(self, rows: list[dict], error: str) -> None:
        status = self.query_one("#conn-status", Static)
        if error:
            status.update(Text(f"✕ The clients could not be read: {error}", style=PALETTE["error"]))
            return
        self.rows = {r["client"]: r for r in rows}
        on = sum(1 for r in rows if r["state"] in ON_STATES)
        status.update(f"{on} of {len(rows)} connected. Turn one on to give it pcbridge's tools.")
        overview = self.app.panes.get("overview")
        if overview is not None:
            overview.clients_loaded(rows)
        self.fill()

    def order(self) -> list[str]:
        here = [c for c, r in self.rows.items() if r["state"] != "not installed"]
        missing = [c for c, r in self.rows.items() if r["state"] == "not installed"]
        return here + missing

    def fill(self) -> None:
        table = self.query_one("#conn-table", FitTable)
        keep = self.selected
        table.clear()
        for cid in self.order():
            r = self.rows[cid]
            busy = cid in self.busy
            installed = r["state"] != "not installed"
            table.add_row(mini_switch(r["state"] in ON_STATES, disabled=not installed or busy),
                          Text(r["name"], style="bold" if installed else PALETTE["dim"]),
                          state_text(r["state"], busy), key=cid)
        table.fit()
        keys = [str(k.value) for k in table.rows]
        target = keep if keep in keys else next(iter(keys), None)
        if target is not None:
            table.move_cursor(row=keys.index(target))
            self.show_client(target)

    @on(DataTable.RowHighlighted, "#conn-table")
    def _row(self, event: DataTable.RowHighlighted) -> None:
        key = str(event.row_key.value) if event.row_key else ""
        if key and key != self.selected:
            self.show_client(key)

    @on(DataTable.CellSelected, "#conn-table")
    def _cell(self, event: DataTable.CellSelected) -> None:
        key = str(event.cell_key.row_key.value)
        if event.coordinate.column == 0 and key in self.rows:
            self.toggle(key)

    def show_client(self, cid: str) -> None:
        r = self.rows.get(cid)
        if r is None:
            return
        self.selected = cid
        installed = r["state"] != "not installed"
        self.query_one("#conn-title", SectionTitle).set(r["name"])
        note = self.query_one("#conn-state", Static)
        note.display = cid in self.changed
        note.update(Text(f"▲ Restart {r['name']} to finish. The old file is kept in "
                         f"{self.changed.get(cid)}.", style=PALETTE["warning"]))
        update = self.query_one("#conn-update", Button)
        toggle = self.query_one("#conn-toggle", Button)
        update.display = r["state"] == "outdated"
        update.disabled = cid in self.busy
        on = r["state"] in ON_STATES
        toggle.label = key_label("Disconnect" if on else "Connect", "space")
        set_kind(toggle, "" if on else ("" if r["state"] == "outdated" else "primary"))
        toggle.disabled = cid in self.busy or not installed
        toggle.display = installed
        self.query_one("#conn-open", Button).display = installed and bool(r.get("config"))
        diff = self.query_one("#conn-diff", Static)
        if not installed:
            diff.update(Text(f"Install {r['name']}, then press g to look again.", style=PALETTE["muted"]))
            return
        diff.update(Text("Reading its config…", style=PALETTE["dim"]))
        self._preview_request += 1
        self._preview_worker(self._preview_request, cid, not on or r["state"] == "outdated")

    @work(thread=True, exclusive=True, group="connections-preview")
    def _preview_worker(self, request: int, cid: str, connect: bool) -> None:
        try:
            status, detail = self.app.backend.connection_preview(cid, connect)
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            status, detail = "warn", str(exc)
        self.app.post(self._preview_loaded, request, cid, connect, status, detail)

    @while_mounted
    def _preview_loaded(self, request: int, cid: str, connect: bool, status: str, detail: str) -> None:
        if request != self._preview_request or cid != self.selected:
            return
        out = Text()
        verb = "Connect" if connect else "Disconnect"
        out.append(f"{verb} changes this file, after a backup:\n", style=PALETTE["muted"])
        if status == "plan" and " -> " in detail:
            change, _, where = detail.rpartition("  [")
            before, _, after = change.partition(" -> ")
            out.append(f"{short_path(where.rstrip(']'))}\n", style=PALETTE["dim"])
            if before and before != "(not registered)":
                out.append(f"- {before}\n", style=PALETTE["error"])
            out.append(f"+ {after}" if after != "off" else "+ (switched off or removed)",
                       style=PALETTE["ok"])
        elif status == "ok":
            out.append(f"  nothing: {detail}", style=PALETTE["dim"])
        else:
            out.append(f"  {detail}", style=PALETTE["warning"])
        self.query_one("#conn-diff", Static).update(out)

    # -- changes ---------------------------------------------------------------

    def toggle(self, cid: str) -> None:
        r = self.rows.get(cid)
        if r is None or cid in self.busy or r["state"] == "not installed":
            return
        self._change(cid, connect=r["state"] not in ON_STATES)

    @on(Button.Pressed, "#conn-toggle")
    def _toggle_button(self) -> None:
        if self.selected:
            self.toggle(self.selected)

    @on(Button.Pressed, "#conn-update")
    def press_u(self) -> None:
        cid = self.selected
        if cid and self.rows.get(cid, {}).get("state") == "outdated" and cid not in self.busy:
            self._change(cid, connect=True)

    @on(Button.Pressed, "#conn-open")
    def _open(self) -> None:
        r = self.rows.get(self.selected or "")
        if r and r.get("config"):
            try:
                self.app.backend.open_file(str(r["config"]))
            except Exception as exc:  # noqa: BLE001
                self.app.notify(f"The file could not be opened: {exc}", severity="error")

    def press_g(self) -> None:
        self.query_one("#conn-status", Static).update("Looking for your apps…")
        self.reload()

    def press_space(self) -> None:
        if self.selected:
            self.toggle(self.selected)

    def _change(self, cid: str, connect: bool) -> None:
        self.busy.add(cid)
        self.fill()
        self._change_worker(cid, connect)

    @work(thread=True, group="connections-change")
    def _change_worker(self, cid: str, connect: bool) -> None:
        try:
            status, detail = self.app.backend.set_connection(cid, connect)
        except Exception as exc:  # noqa: BLE001
            status, detail = "warn", str(exc)
        self.app.post(self._changed, cid, connect, status, detail)

    @while_mounted
    def _changed(self, cid: str, connect: bool, status: str, detail: str) -> None:
        self.busy.discard(cid)
        name = self.rows.get(cid, {}).get("name", cid)
        verb = "connected" if connect else "disconnected"
        if status == "warn":
            self.app.notify(f"{name}: {detail}", title="Not changed", severity="error", timeout=12)
        else:
            backup = detail.rsplit("(backup in ", 1)[1].rstrip(")") if "(backup in " in detail else ""
            self.changed[cid] = short_path(backup) if backup else "place"
            self.app.notify(f"{name} {verb}. Restart {name} to pick this up.", timeout=8)
        self.reload()
