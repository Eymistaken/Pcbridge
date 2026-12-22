"""Settings › Agents: the default agent, and which ones agent_run may start.

Both save at once, like Settings › Desktop. Everything else about an agent
(its models, efforts and command) is under All settings.
"""

from __future__ import annotations

from typing import Any

from rich.text import Text
from textual import on
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical
from textual.widgets import Static, Switch

from .desktop_pane import item_text
from .pane import ScrollPane
from .theme import PALETTE
from .widgets import Button, SectionTitle, Segmented

CSS = """
AgentsPane #default-agent {
    margin-bottom: 1;
}
AgentsPane #agents-list {
    height: auto;
    margin-top: 1;
}
"""


class AgentsPane(ScrollPane):
    FOOTER = [("space", "Toggle", "key:space")]

    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.quiet = False

    def compose(self) -> ComposeResult:
        with Vertical(classes="page"):
            yield Static(item_text("Default agent", "Used when a request does not name one."),
                         id="default-text")
            yield Segmented([], id="default-agent")
            yield SectionTitle("Agents pcbridge may start")
            yield Vertical(id="agents-list")
            yield Button("Models, commands and more ›", id="agent-advanced", classes="link", compact=True)

    def on_mount(self) -> None:
        self.config_changed()

    def agents(self) -> dict[str, Any]:
        return dict(getattr(getattr(self.app, "cfg", None), "agents", None) or {})

    def config_changed(self) -> None:
        self.run_worker(self._fill(), group="agents-fill", exclusive=True)

    async def _fill(self) -> None:
        agents = self.agents()
        self.quiet = True
        try:
            self.query_one("#default-agent", Segmented).set_options(
                [(n, n) for n in agents], str(getattr(self.app.cfg, "default_agent", "") or ""))
            box = self.query_one("#agents-list", Vertical)
            await box.remove_children()
            if not agents:
                await box.mount(Static(Text("No agent is configured.", style=PALETTE["dim"])))
            for name, spec in agents.items():
                models = ", ".join(getattr(spec, "models", None) or [])
                await box.mount(Horizontal(
                    Static(item_text(name, models), classes="item-text"),
                    Switch(bool(getattr(spec, "enabled", True)), name=name, classes="agent-enabled"),
                    classes="item"))
        finally:
            self.call_after_refresh(self._unquiet)

    def _unquiet(self) -> None:
        self.quiet = False

    @on(Segmented.Changed, "#default-agent")
    def _default(self, event: Segmented.Changed) -> None:
        cfg = getattr(self.app, "cfg", None)
        if self.quiet or cfg is None or not event.value or event.value == getattr(cfg, "default_agent", ""):
            return
        if not self.app.apply_settings({"default_agent": event.value}):
            self.config_changed()

    @on(Switch.Changed, ".agent-enabled")
    def _enabled(self, event: Switch.Changed) -> None:
        name = event.switch.name or ""
        spec = self.agents().get(name)
        if self.quiet or spec is None or bool(event.value) == bool(getattr(spec, "enabled", True)):
            return
        if not self.app.apply_settings({f"agents.{name}.enabled": bool(event.value)}):
            self.config_changed()

    def press_space(self) -> None:
        if isinstance(self.app.focused, Switch):
            self.app.focused.toggle()

    @on(Button.Pressed, "#agent-advanced")
    def _advanced(self) -> None:
        self.app.action_show_tab("advanced")
        self.app.panes["advanced"].show_section(f"agents.{self.query_one('#default-agent', Segmented).value}")
