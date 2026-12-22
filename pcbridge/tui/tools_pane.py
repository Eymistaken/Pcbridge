"""Settings › Tools: every MCP tool, what the profile offers, search as you type.

The catalog comes from `toolcatalog.build`, the server's own registration,
built in a worker thread (about 0.65 s). The search box matches every word
against the name, title and description, name matches first. The profile
picker saves `tools.profile` at once and raises the restart notice (the
daemon and the clients, which cache the tool list).
"""

from __future__ import annotations

from typing import Any

from rich.console import Group
from rich.text import Text
from textual import on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical, VerticalScroll
from textual.widgets import DataTable, Input, Static

from .pane import Pane, while_mounted
from .theme import PALETTE
from .widgets import FitTable, SectionTitle, Segmented, tag

CSS = """
ToolsPane .tools-row {
    height: 1;
    margin-bottom: 1;
}
ToolsPane .tools-row .label {
    width: auto;
    padding-right: 1;
}
ToolsPane #tools-profile {
    width: 1fr;
}
ToolsPane #tools-search {
    width: 1fr;
    max-width: 40;
    margin-right: 2;
}
ToolsPane #tools-count {
    width: auto;
    color: $pb-dim;
}
ToolsPane .split-detail {
    scrollbar-size-vertical: 1;
}
"""

SHORT_GROUP = {"Agents and jobs": "agents", "Shell, files and terminals": "shell",
               "Desktop": "desktop", "System": "system"}


def hint_tags(tool: Any) -> Text:
    out = Text()
    parts = [tag("read-only", "ok") if tool.read_only else tag("changes things", "muted")]
    if tool.destructive:
        parts.append(tag("destructive", "error"))
    if tool.idempotent:
        parts.append(tag("idempotent", "muted"))
    if tool.open_world:
        parts.append(tag("open world", "muted"))
    for i, p in enumerate(parts):
        if i:
            out.append(" ")
        out.append_text(p)
    return out


def describe(tool: Any, profile: str) -> Group:
    head = Text()
    head.append(tool.title, style="bold")
    head.append(f"  {SHORT_GROUP.get(tool.group, tool.group)}\n", style=PALETTE["dim"])
    head.append_text(hint_tags(tool))
    head.append("\n")
    if not tool.active:
        head.append(f"Off: not in the {profile} set.\n", style=PALETTE["warning"])
    elif tool.note:
        head.append(f"On, but {tool.note}.\n", style=PALETTE["warning"])
    body = Text()
    for para in tool.description.split("\n\n"):
        body.append(" ".join(para.split()) + "\n\n", style=PALETTE["text"])
    if not tool.params:
        body.append("No parameters.", style=PALETTE["dim"])
        return Group(head, body)
    body.append("Parameters\n", style="bold")
    for p in tool.params:
        body.append(p.name, style=PALETTE["accent"])
        body.append(f"  {p.type}{', required' if p.required else ''}\n", style=PALETTE["muted"])
        if p.description:
            body.append(f"{p.description}\n", style=PALETTE["dim"])
    return Group(head, body)


class ToolsPane(Pane):
    FOOTER = [("/", "Search", "key:slash"), ("p", "Profile", "key:p"),
              ("a", "All/On/Off", "key:a")]

    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.catalog: list = []
        self.profile = ""
        self.showing = "all"
        self.quiet = False

    def compose(self) -> ComposeResult:
        with Horizontal(classes="tools-row"):
            yield Static("Tool set", classes="label")
            yield Segmented([(p, p) for p in ("full", "core", "desktop", "readonly")], id="tools-profile")
        with Horizontal(classes="tools-row"):
            yield Input(placeholder="Search tools", id="tools-search")
            yield Segmented([("all", "All"), ("offered", "On"), ("hidden", "Off")], id="tools-show")
        with Horizontal(classes="split"):
            with Vertical(classes="split-list"):
                yield FitTable(flex="TOOL", id="tools-table", show_header=False)
                yield Static("Loading the tools…", id="tools-count")
            with VerticalScroll(classes="split-detail"):
                yield SectionTitle("", id="tool-title")
                yield Static("", id="tool-body")

    def on_mount(self) -> None:
        self.query_one("#tools-table", DataTable).add_columns("ON", "TOOL")
        if getattr(self.app, "cfg", None) is not None:
            self.reload()

    def config_changed(self) -> None:
        self.reload()

    def reload(self) -> None:
        cfg = getattr(self.app, "cfg", None)
        if cfg is None:
            self.query_one("#tools-count", Static).update(
                "The config does not load; the tool list needs it.")
            return
        self.query_one("#tools-count", Static).update("Loading the tools…")
        self._load(cfg)

    @work(thread=True, exclusive=True, group="tools")
    def _load(self, cfg: Any) -> None:
        try:
            tools = self.app.backend.tools(cfg)
            error = ""
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            tools, error = [], str(exc)
        self.app.post(self._loaded, tools, error, getattr(cfg, "tools_profile", ""))

    @while_mounted
    def _loaded(self, tools: list, error: str, profile: str) -> None:
        self.catalog = tools
        self.profile = profile
        self.quiet = True
        if profile:
            self.query_one("#tools-profile", Segmented).value = profile
        self.call_after_refresh(self._unquiet)
        self.fill()
        if error:
            self.query_one("#tools-count", Static).update(f"The tool list could not be built: {error}")

    def _unquiet(self) -> None:
        self.quiet = False

    def matching(self) -> list:
        from ..toolcatalog import search

        found = search(self.catalog, self.query_one("#tools-search", Input).value)
        if self.showing == "offered":
            found = [t for t in found if t.active]
        elif self.showing == "hidden":
            found = [t for t in found if not t.active]
        return found

    def fill(self) -> None:
        table = self.query_one("#tools-table", FitTable)
        keep = None
        if table.row_count and table.cursor_row < table.row_count:
            keep = table.coordinate_to_cell_key((table.cursor_row, 0)).row_key.value
        table.clear()
        found = self.matching()
        for t in found:
            mark = Text("✓", style=PALETTE["ok"]) if t.active else Text("·", style=PALETTE["dim"])
            name = Text(t.name, style="bold" if t.active else PALETTE["dim"])
            table.add_row(mark, name, key=t.name)
        table.fit()
        active = sum(1 for t in self.catalog if t.active)
        self.query_one("#tools-count", Static).update(f"{active} of {len(self.catalog)} tools on")
        names = [t.name for t in found]
        table.move_cursor(row=names.index(keep) if keep in names else 0)
        self.show_tool(found[table.cursor_row] if found and table.cursor_row < len(found) else None)

    def show_tool(self, tool: Any) -> None:
        title = self.query_one("#tool-title", SectionTitle)
        body = self.query_one("#tool-body", Static)
        if tool is None:
            title.set("No tool matches." if self.catalog else "")
            body.update("")
            return
        title.set(tool.name)
        body.update(describe(tool, self.profile))

    @on(Input.Changed, "#tools-search")
    def _filter(self) -> None:
        self.fill()

    @on(Segmented.Changed, "#tools-show")
    def _show(self, event: Segmented.Changed) -> None:
        self.showing = event.value or "all"
        self.fill()

    @on(Segmented.Changed, "#tools-profile")
    def _profile(self, event: Segmented.Changed) -> None:
        if self.quiet or not self.profile or event.value == self.profile:
            return
        if not self.app.apply_settings({"tools.profile": event.value}):
            self.quiet = True
            self.query_one("#tools-profile", Segmented).value = self.profile
            self.call_after_refresh(self._unquiet)

    @on(DataTable.RowHighlighted, "#tools-table")
    def _row(self, event: DataTable.RowHighlighted) -> None:
        if event.row_key is None:
            return
        tool = next((t for t in self.catalog if t.name == event.row_key.value), None)
        self.show_tool(tool)

    def press_slash(self) -> None:
        self.query_one("#tools-search", Input).focus()

    def press_p(self) -> None:
        self.query_one("#tools-profile", Segmented).focus()

    def press_a(self) -> None:
        self.query_one("#tools-show", Segmented).action_move(1)
