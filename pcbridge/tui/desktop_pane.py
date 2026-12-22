"""Settings › Desktop: what agents may do with this desktop, one row per setting.

Every switch and number here saves at once (the same checked, backed-up
write as All settings). Turning desktop control on asks first. The grant
itself is in the bar, on every tab; the native helper and the operating
system's permissions are part of Health on Home.
"""

from __future__ import annotations

from typing import Any

from rich.text import Text
from textual import on, work
from textual.app import ComposeResult
from textual.containers import Horizontal, Vertical
from textual.widgets import Static, Switch

from .. import settings as S
from .dialogs import Confirm
from .pane import ScrollPane, while_mounted
from .theme import PALETTE
from .widgets import NumberInput

CSS = ""

SWITCHES = [
    ("desktop.enabled", "Desktop control",
     "Agents can see the screen and use the keyboard and pointer, but only while it is unlocked."),
    ("desktop.unlock_notification", "Notify me when it unlocks", ""),
    ("desktop.block_gui_launch_in_shell", "Keep the shell from opening apps",
     "Agents open apps with their window tools instead."),
    ("power.keep_awake", "Stay awake while jobs run", ""),
]

NUMBERS = [
    ("desktop.unlock_idle_seconds", "Lock when agents stop using it",
     "After this long without agent input. 0 keeps it unlocked for the whole time you chose."),
    ("desktop.idle_guard_seconds", "Hold agents back while I use the computer",
     "For this long after your last key or click."),
]


def item_text(title: str, help_text: str = "") -> Text:
    """A setting's words: its name, then what it does, muted."""
    out = Text(title, style="bold")
    if help_text:
        out.append(f"\n{help_text}", style=f"not bold {PALETTE['muted']}")
    return out


class DesktopPane(ScrollPane):
    FOOTER = [("space", "Toggle", "key:space")]

    def __init__(self, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.quiet = False
        self.panel_mode: str | None = None
        self._panel_request = 0

    def compose(self) -> ComposeResult:
        with Vertical(classes="page"):
            for key, title, help_text in SWITCHES:
                with Horizontal(classes="item"):
                    yield Static(item_text(title, help_text), classes="item-text")
                    yield Switch(id=f"sw-{key.replace('.', '-')}")
            for key, title, help_text in NUMBERS:
                with Horizontal(classes="item"):
                    yield Static(item_text(title, help_text), classes="item-text")
                    low, high, zero, unit = S.BOUNDS.get(key, (0, None, False, "s"))
                    yield NumberInput(0, unit or "s", low=0 if zero else low, high=high,
                                      id=f"num-{key.split('.')[1]}")
            with Horizontal(classes="item", id="panel-row"):
                yield Static("", id="panel-text", classes="item-text")
                yield Switch(id="sw-panel-icon")

    def on_mount(self) -> None:
        self.query_one("#panel-row").display = False
        self.config_changed()

    def shown(self) -> None:
        self.reload_panel_icon()

    # -- config -----------------------------------------------------------------------

    @while_mounted
    def config_changed(self) -> None:
        cfg = getattr(self.app, "cfg", None)
        self.quiet = True
        try:
            for key, _title, _help in SWITCHES:
                sw = self.query_one(f"#sw-{key.replace('.', '-')}", Switch)
                sw.disabled = cfg is None
                sw.value = bool(self.current(key))
            for key, _title, _help in NUMBERS:
                number = self.query_one(f"#num-{key.split('.')[1]}", NumberInput)
                number.disabled = cfg is None
                number.set_value(int(self.current(key) or 0), notify=False)
        finally:
            self.call_after_refresh(self._unquiet)

    def current(self, key: str) -> Any:
        """The value the loaded config has for one of this page's keys."""
        cfg = getattr(self.app, "cfg", None)
        if cfg is None:
            return None
        if key == "power.keep_awake":
            return getattr(cfg, "keep_awake", False)
        defaults = {"desktop.unlock_notification": True, "desktop.unlock_idle_seconds": 90,
                    "desktop.idle_guard_seconds": 60}
        return getattr(cfg.desktop, key.partition(".")[2], defaults.get(key))

    def _unquiet(self) -> None:
        self.quiet = False

    @on(Switch.Changed)
    def _switched(self, event: Switch.Changed) -> None:
        sid = event.switch.id or ""
        if self.quiet or not sid.startswith("sw-"):
            return
        if sid == "sw-panel-icon":
            self._change_panel_icon("always" if event.value else "when-granted")
            return
        key = sid.removeprefix("sw-").replace("-", ".", 1)
        if bool(event.value) == bool(self.current(key)):
            return  # moved by code to the value already saved
        if key == "desktop.enabled" and event.value:
            def answer(yes: bool | None) -> None:
                if yes:
                    self.app.apply_settings({key: True})
                self.config_changed()

            self.app.push_screen(Confirm(
                "Turn desktop control on?\n\nAgents can then use this desktop whenever it is "
                "unlocked. It stays locked until you or an agent unlocks it.", yes="Turn on",
                kind="unlocks"), answer)
            return
        if not self.app.apply_settings({key: bool(event.value)}):
            self.config_changed()

    @on(NumberInput.Changed)
    def _number(self, event: NumberInput.Changed) -> None:
        if self.quiet:
            return
        name = (event.number.id or "").removeprefix("num-")
        key = f"desktop.{name}"
        if event.value == self.current(key):
            return
        if not S.in_bounds(key, event.value):
            self.app.notify(f"It takes {S.describe_bounds(key)}.", severity="warning")
            self.config_changed()
            return
        if not self.app.apply_settings({key: event.value}):
            self.config_changed()

    def press_space(self) -> None:
        focused = self.app.focused
        if isinstance(focused, Switch):
            focused.toggle()

    # -- the GNOME panel icon --------------------------------------------------------------

    def reload_panel_icon(self) -> None:
        self._panel_request += 1
        self.query_one("#sw-panel-icon", Switch).disabled = True
        self._read_panel_icon(self._panel_request)

    @work(thread=True, exclusive=True, group="panel-icon")
    def _read_panel_icon(self, request: int) -> None:
        try:
            mode, note = self.app.backend.panel_icon_status()
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            mode, note = None, str(exc)
        self.app.post(self._panel_loaded, request, mode, note)

    @while_mounted
    def _panel_loaded(self, request: int, mode: str | None, note: str) -> None:
        if request != self._panel_request:
            return
        self.panel_mode = mode
        # No row where there is nothing to switch: only GNOME's own panel
        # icon has this setting; a system tray has its own way to hide one.
        self.query_one("#panel-row").display = mode is not None
        self.query_one("#panel-text", Static).update(item_text("Always show the panel icon", note))
        switch = self.query_one("#sw-panel-icon", Switch)
        self.quiet = True
        switch.value = mode == "always"
        switch.disabled = mode is None
        self.call_after_refresh(self._unquiet)

    def _change_panel_icon(self, mode: str) -> None:
        if self.panel_mode is None or self.panel_mode == mode:
            return
        self._panel_request += 1
        self.query_one("#sw-panel-icon", Switch).disabled = True
        self._write_panel_icon(self._panel_request, mode, self.panel_mode)

    @work(thread=True, exclusive=True, group="panel-icon")
    def _write_panel_icon(self, request: int, mode: str, previous: str) -> None:
        try:
            actual, note = self.app.backend.set_panel_icon_mode(mode)
        except Exception as exc:  # noqa: BLE001 - shown in the tab
            actual, note = previous, f"It could not be changed: {exc}"
        self.app.post(self._panel_loaded, request, actual, note)
