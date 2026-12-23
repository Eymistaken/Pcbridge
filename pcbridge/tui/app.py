"""The terminal UI's frame: the header with its five tabs, and the footer.

The header is on every page: whether pcbridge runs, the tabs, whether the
tunnel is open, and the desktop grant with its button (key `l`) and the
duration menu. The tabs take a row of their own when one row is too short
for everything, and a tab with more than one page shows them below. Slow work (lock, unlock,
restart, status) runs in worker threads so the screen never freezes. The
palette is our own (`theme.py`); the background stays the terminal's.
"""

from __future__ import annotations

import shlex
import subprocess
import sys
from typing import Any

from rich.cells import cell_len
from rich.text import Text
from textual import events, on, work
from textual.app import App, ComposeResult
from textual.binding import Binding
from textual.containers import Horizontal, Vertical
from textual.screen import ModalScreen, Screen
from textual.widgets import ContentSwitcher, OptionList, Static
from textual.widgets.option_list import Option

from .. import __version__
from .backend import Backend
from .dialogs import CSS as DIALOG_CSS
from .dialogs import Confirm, HelpScreen, ShowOnce, UnlockConfirm, copy_secret, durations, minutes_label
from .pane import while_mounted
from .theme import CSS as THEME_CSS
from .theme import PALETTE, THEME, css_variables
from .widgets import CSS as WIDGET_CSS
from .widgets import Button, Pages, RestartBanner, Segmented, Tabs, key_label, set_kind

__all__ = ["Confirm", "PcbridgeApp", "ShowOnce", "copy_secret", "while_mounted"]

# (id, label, its pages as (id, label)). A page is one pane.
TABS = [
    ("home", "Home", [("overview", "Home")]),
    ("jobs", "Jobs", [("jobs", "Jobs")]),
    ("connections", "Connections", [("connections", "This computer"), ("remote", "Remote")]),
    ("activity", "Activity", [("activity", "Actions"), ("logs", "Logs")]),
    ("settings", "Settings", [("desktop", "Desktop"), ("agents", "Agents"), ("tools", "Tools"),
                              ("advanced", "All settings")]),
]
PAGE_LABELS = {page: title for _tab, _label, pages in TABS for page, title in pages}

# Classes on the screen for its size, which every pane's rules use: below
# NARROW columns side-by-side parts stack, below TINY labels shorten, below
# SHORT rows the logo and the empty lines go.
NARROW = 100
TINY = 72
SHORT = 28

# Upgrade phases in which nothing is offered (no badge, a plain footer key).
UPGRADE_QUIET = ("none", "done")

# Keys a tab may claim; the app hands each to the active tab (`Pane.FOOTER`).
PANE_KEYS = ["u", "f", "c", "o", "d", "t", "y", "p", "x", "k", "g", "a", "v", "slash", "space",
             "ctrl+s", "ctrl+z", "pageup", "pagedown"]

CSS = THEME_CSS + WIDGET_CSS + DIALOG_CSS + """
#header {
    height: auto;
    padding: 1 1 0 1;
}
.short #header {
    padding: 0 1;
}
#bar {
    height: 1;
    padding: 0 1;
}
#bar Static {
    width: auto;
}
#bar #bar-fill {
    width: 1fr;
}
#bar Tabs {
    margin-left: 2;
}
#bar-upgrade, #bar-remote, #bar-grant {
    margin-right: 2;
}
#bar #bar-upgrade {
    color: $pb-ok;
    text-style: bold;
    display: none;
}
#bar #bar-upgrade.shown {
    display: block;
}
#bar #bar-upgrade:hover {
    text-style: bold underline;
}
#bar-grant.open {
    color: $pb-warning;
    text-style: bold;
}
#bar Button.-textual-compact {
    width: auto;
    margin-right: 0;
}
#bar #grant-menu {
    padding: 0 1 0 0;
}
#tabs-row, .stacked #tabs {
    display: none;
}
.stacked #tabs-row {
    display: block;
}
#tabs-row, #pages-row {
    height: 1;
    margin-top: 1;
}
.tiny.short #tabs-row, .short #pages-row, .stacked #pages-row {
    margin-top: 0;
}
#body {
    height: 1fr;
}
KeyFooter {
    dock: bottom;
    height: 2;
    padding: 1 2 0 2;
}
.short KeyFooter {
    height: 1;
    padding: 0 2;
}
DurationMenu {
    align: right top;
    background: transparent;
}
#duration-box {
    width: 32;
    height: auto;
    margin: 2 2 0 0;
    border: round $pb-rule;
    background: $pb-panel;
}
#duration-list {
    background: $pb-panel;
    border: none;
    height: auto;
}
"""


class Header(Vertical):
    def compose(self) -> ComposeResult:
        tabs = [(tab, label) for tab, label, _pages in TABS]
        with Horizontal(id="bar"):
            yield Static("pcbridge", id="bar-title")
            yield Tabs(tabs, id="tabs")
            yield Static("", id="bar-fill")
            yield UpgradeBadge("", id="bar-upgrade")
            yield Static("", id="bar-remote")
            yield Static("", id="bar-grant")
            yield Button("…", id="grant-button", compact=True, disabled=True)
            yield Button("▾", id="grant-menu", compact=True)
        with Horizontal(id="tabs-row"):
            yield Tabs(tabs, id="tabs-below")
        with Horizontal(id="pages-row"):
            yield Pages([], id="pages")

    def fit(self, width: int = 0) -> None:
        """One row while everything has room in it, else the tabs go below."""
        bar = self.query_one("#bar")
        others = [w for w in bar.children if w.display and w.id not in ("tabs", "bar-fill")]
        need = 2 + self.query_one("#tabs", Tabs).full_width() + 2 + sum(
            w.get_content_width(self.app.size, self.app.size) + w.gutter.width + w.styles.margin.width
            for w in others)
        # During a resize the app still has its old size, so it passes the new
        # width. 4: the padding of both sides.
        self.screen.set_class(need > (width or self.app.size.width) - 4, "stacked")


class UpgradeBadge(Static):
    """`↑ Update to 2.10.1`: a click installs it, as `u` on Home does."""

    def on_click(self, event: events.Click) -> None:
        event.stop()
        self.app.action_show_tab("overview")
        self.app.action_upgrade()


class KeyFooter(Static):
    """The keys of this page that fit, then right-aligned `? Help` and
    `q Quit`. Each key can be clicked."""

    def __init__(self, **kwargs: Any) -> None:
        super().__init__("", **kwargs)
        self.entries: list[tuple[str, str, str]] = []
        self._spans: list[tuple[int, int, str]] = []

    def set_entries(self, entries: list[tuple[str, str, str]]) -> None:
        self.entries = entries
        self.refresh()

    def render(self) -> Text:
        right = [("?", "Help", "app.help"), ("q", "Quit", "app.quit")]
        width = self.size.width
        right_len = sum(len(k) + len(lbl) + 1 for k, lbl, _ in right) + 2 * (len(right) - 1)
        out = Text()
        self._spans = []

        def add(entries: list[tuple[str, str, str]], room: int) -> None:
            for i, (key, label, action) in enumerate(entries):
                if out.cell_len + cell_len(f"  {key} {label}") > room:
                    return
                if i:
                    out.append("  ")
                start = out.cell_len
                green = action == "app.upgrade" and getattr(self.app, "upgrade_phase", "none") not in UPGRADE_QUIET
                out.append(key, style=f"bold {PALETTE['ok' if green else 'text']}")
                out.append(f" {label}", style=PALETTE["ok" if green else "dim"])
                self._spans.append((start, out.cell_len, action))

        add(self.entries, width - right_len - 2)
        out.append(" " * max(0, width - out.cell_len - right_len))
        add(right, width + 2)
        return out

    async def on_click(self, event: events.Click) -> None:
        for start, end, action in self._spans:
            if start <= event.x - self.styles.padding.left < end:
                if action.startswith("key:"):
                    self.app.action_pane_key(action[4:])
                else:
                    await self.run_action(action)
                return


class DurationMenu(ModalScreen["int | None"]):
    """`Unlock for` 5 min … 2 h (max); a pick unlocks at once, or starts the
    clock over while it is unlocked."""

    BINDINGS = [Binding("escape", "close", "Close")]

    def __init__(self, choices: list[int], current: int, maximum: int) -> None:
        super().__init__()
        self.choices = choices
        self.current = current
        self.maximum = maximum

    def compose(self) -> ComposeResult:
        options: list[Option] = [Option(Text("Unlock desktop control for", style=PALETTE["muted"]),
                                        disabled=True)]
        for m in self.choices:
            label = Text()
            label.append("● " if m == self.current else "  ", style=PALETTE["accent"])
            label.append(minutes_label(m))
            if m == self.maximum:
                label.append(" (max)", style=PALETTE["dim"])
            options.append(Option(label, id=str(m)))
        with Vertical(id="duration-box"):
            yield OptionList(*options, id="duration-list")

    def on_mount(self) -> None:
        menu = self.query_one(OptionList)
        menu.focus()
        menu.highlighted = 1 + self.choices.index(self.current) if self.current in self.choices else 1

    @on(OptionList.OptionSelected)
    def _picked(self, event: OptionList.OptionSelected) -> None:
        self.dismiss(int(event.option.id or 0) or None)

    def on_click(self, event: events.Click) -> None:
        if self.get_widget_at(event.screen_x, event.screen_y)[0] is self:
            self.dismiss(None)

    def action_close(self) -> None:
        self.dismiss(None)


def _stylesheet() -> str:
    """The frame's rules and every tab's: one stylesheet, ranked by specificity."""
    from . import (activity_pane, agents_pane, connections_pane, desktop_pane, jobs_pane, logs_pane,
                   overview_pane, palette, remote_pane, settings_pane, tools_pane)

    return CSS + "".join(m.CSS for m in (overview_pane, desktop_pane, agents_pane, jobs_pane,
                                          connections_pane, remote_pane, tools_pane, activity_pane,
                                          logs_pane, settings_pane, palette))


class PcbridgeApp(App):
    TITLE = "pcbridge"
    # Our own palette (palette.py): grouped, with questions and an output view.
    ENABLE_COMMAND_PALETTE = False
    CSS = _stylesheet()
    BINDINGS = [
        Binding("l", "toggle_grant", "Lock/Unlock", show=False),
        Binding("r", "restart", "Restart", show=False),
        *[Binding(str(i + 1), f"number('{tab}')", label, show=False)
          for i, (tab, label, _pages) in enumerate(TABS)],
        *[Binding(key, f"pane_key('{key}')", key, show=False) for key in PANE_KEYS],
        Binding("question_mark", "help", "Help", show=False),
        Binding("ctrl+p", "commands", "Commands", show=False),
        Binding("q", "quit", "Quit", show=False),
    ]

    def __init__(self, backend: Backend | None = None,
                 terminal_background: tuple[int, int, int] | None = None) -> None:
        super().__init__(ansi_color=True)
        # The terminal's background (OSC 11), when it answered; the logo's
        # glow blends over it, else over a fixed dark base.
        self.terminal_background = terminal_background
        self.register_theme(THEME)
        self.theme = "pcbridge"
        self.backend = backend or Backend()
        self.cfg: Any = None
        self.cfg_error = ""
        self.grant: Any = None
        self.status_info: dict = {}
        self.grant_busy = False
        self.unlock_minutes: int | None = None   # the duration picked this session
        self.restart_due = 0                     # saved changes waiting for a restart
        self.restart_level: str | None = None
        self.restart_pid: Any = None             # the daemon's pid when they were saved
        self.panes: dict[str, Any] = {}
        self.narrow = False
        self.page = "overview"
        self.last_page = {tab: pages[0][0] for tab, _label, pages in TABS}   # each tab's open page
        # The upgrade (`pcbridge.upgrade`): "none", "available", "installing",
        # "installed", "finishing", "failed" or "done" (just upgraded).
        self.upgrade_phase = "none"
        self.upgrade_release: Any = None
        self.upgrade_text = ""
        self.upgrade_fill = 0.0
        self.upgrade_pct: int | None = None
        self.upgrade_error = ""
        self.upgrade_note: dict | None = None
        self._upgrade_spin: Any = None

    def get_css_variables(self) -> dict[str, str]:
        return {**super().get_css_variables(), **css_variables()}

    # -- layout -----------------------------------------------------------------

    def compose(self) -> ComposeResult:
        from .activity_pane import ActivityPane
        from .agents_pane import AgentsPane
        from .connections_pane import ConnectionsPane
        from .desktop_pane import DesktopPane
        from .jobs_pane import JobsPane
        from .logs_pane import LogsPane
        from .overview_pane import OverviewPane
        from .remote_pane import RemotePane
        from .settings_pane import SettingsPane
        from .tools_pane import ToolsPane

        classes = {"overview": OverviewPane, "desktop": DesktopPane, "jobs": JobsPane,
                   "connections": ConnectionsPane, "remote": RemotePane, "tools": ToolsPane,
                   "activity": ActivityPane, "logs": LogsPane, "advanced": SettingsPane,
                   "agents": AgentsPane}
        yield Header(id="header")
        yield RestartBanner()
        with ContentSwitcher(initial="pane-overview", id="body"):
            for page, pane_class in classes.items():
                pane = pane_class(id=f"pane-{page}")
                self.panes[page] = pane
                yield pane
        yield KeyFooter(id="footer")

    def get_default_screen(self) -> Screen:
        # Nothing starts focused: the first widget is the tabs, which would
        # light up for no reason. Dialogs still focus their first control.
        screen = Screen(id="_default")
        screen.AUTO_FOCUS = ""
        return screen

    def on_mount(self) -> None:
        self.reload_config()
        self.refresh_grant()
        self.set_interval(1.0, self.refresh_grant)
        self.load_status()
        self.set_interval(10.0, self.load_status)
        self.open_page("overview")
        from .. import upgrade as up

        self.upgrade_note = up.take_marker()
        if self.upgrade_note is not None:
            self.upgrade_phase = "done"
            self.set_timer(0.3, self._upgrade_changed)
            self.set_timer(90.0, self._upgrade_note_gone)
        else:
            self.set_timer(0.8, self._upgrade_check)

    def on_resize(self, event: events.Resize) -> None:
        width, height = event.size
        base = self.screen_stack[0]   # a dialog may be on top
        self.narrow = width < NARROW
        base.set_class(self.narrow, "narrow")
        base.set_class(width < TINY, "tiny")
        base.set_class(height < SHORT, "short")
        self.refresh_grant()
        self._render_bar_daemon()
        base.query_one(Header).fit(width)

    @on(Segmented.Changed, "Tabs")
    def _tab_picked(self, event: Segmented.Changed) -> None:
        self.open_page(self.last_page[event.value])

    @on(Segmented.Changed, "Pages")
    def _page_picked(self, event: Segmented.Changed) -> None:
        self.open_page(event.value)

    def open_page(self, page: str) -> None:
        """Show one page (`overview`, `remote`, ...) and mark it in the header."""
        if not isinstance(self.focused, (Tabs, Pages)):
            self.set_focus(None)   # it was on the page that goes away
        self.page = page
        base = self.screen_stack[0]
        tab, pages = next((t, p) for t, _label, p in TABS if page in dict(p))
        self.last_page[tab] = page
        for nav in base.query(Tabs):
            nav.set_options(nav.options, tab)
        base.query_one("#pages", Pages).set_options(pages, page)
        base.query_one("#pages-row").display = len(pages) > 1
        base.query_one("#body", ContentSwitcher).current = f"pane-{page}"
        self._update_footer()
        self._render_bar_daemon()
        self.panes[page].shown()

    def active_pane(self) -> Any:
        return self.panes.get(self.active_tab())

    @while_mounted
    def _update_footer(self) -> None:
        pane = self.active_pane()
        entries = [(k, self.upgrade_label() if a == "app.upgrade" else label, a)
                   for k, label, a in (pane.footer() if pane is not None else [])]
        entries += [("^p", "Commands", "app.commands"), ("1-5", "Tabs", "app.help")]
        self.query_one("#footer", KeyFooter).set_entries(entries)

    def active_tab(self) -> str:
        """The page on screen: `overview`, `jobs`, `remote`, ..."""
        return self.page

    def action_show_tab(self, page: str) -> None:
        self.open_page(page)

    def action_number(self, tab: str) -> None:
        """`5` opens Settings; `5` again goes to its next page."""
        pages = [page for page, _title in next(p for t, _label, p in TABS if t == tab)]
        if self.page in pages:
            self.open_page(pages[(pages.index(self.page) + 1) % len(pages)])
        else:
            self.open_page(self.last_page[tab])

    def action_pane_key(self, key: str) -> None:
        pane = self.active_pane()
        if pane is not None:
            pane.dispatch_key(key.replace("+", "_"))

    def action_commands(self) -> None:
        from .palette import open_palette

        open_palette(self)

    def action_help(self) -> None:
        pane = self.active_pane()
        title = PAGE_LABELS.get(self.active_tab(), "pcbridge")
        keys = [(k, label) for k, label, _a in getattr(pane, "FOOTER", [])]
        keys += [("l", "Lock or unlock desktop control (unlocking asks)"), ("r", "Restart pcbridge"),
                 ("1-5", "Switch tabs; the same number again shows the tab's next page"),
                 ("^p", "Commands"), ("q", "Quit")]
        keys = list(dict(keys).items())   # `l` may be on the page too
        self.push_screen(HelpScreen(f"Keys · {title}", keys, f"pcbridge {__version__}"))

    async def action_quit(self) -> None:
        pane = self.panes.get("advanced")
        pending = pane.pending() if pane is not None else 0
        if not pending:
            self.exit()
            return

        def answer(yes: bool | None) -> None:
            if yes:
                self.exit()

        self.push_screen(Confirm(f"Quit and discard {pending} unsaved setting change(s)?",
                                 yes="Discard and quit", kind="destroys"), answer)

    def post(self, callback, *args, **kwargs) -> None:
        """call_from_thread that does nothing once the app has stopped."""
        try:
            self.call_from_thread(callback, *args, **kwargs)
        except RuntimeError:  # the app is no longer running
            pass

    # -- config -----------------------------------------------------------------

    def reload_config(self) -> None:
        try:
            self.cfg = self.backend.load_config()
            self.cfg_error = ""
        except SystemExit as exc:  # ConfigError is a SystemExit with a message
            self.cfg = None
            self.cfg_error = str(getattr(exc, "message", exc))
            self.notify(self.cfg_error, title="The config does not load", severity="error", timeout=15)
        for pane in self.panes.values():
            pane.config_changed()

    # -- saving from a task tab ----------------------------------------------------------

    def apply_settings(self, changes: dict[str, Any]) -> bool:
        """Save these settings at once (the task tabs: Desktop, Agents, Tools,
        Remote): checked with the real loader and backed up, as Advanced saves.
        A change that needs a restart raises the restart notice."""
        from .. import settings as S

        try:
            ed = self.backend.editor()
            for key, value in changes.items():
                ed.set(key, value)
            result = ed.save()
        except (Exception, SystemExit) as exc:  # noqa: BLE001 - shown; nothing was written
            self.notify(str(getattr(exc, "message", exc)), title="Nothing was saved",
                        severity="error", timeout=12)
            return False
        if result.restart in (S.RESTART_DAEMON, S.RESTART_CLIENTS):
            due = [k for k in result.changed if ed.setting(k).restart != S.RESTART_NONE]
            self.note_restart_due(len(due), result.restart)
        self.notify(f"Saved {', '.join(result.changed)}.", timeout=5)
        self.reload_config()
        self.refresh_grant()
        self.load_status()
        return True

    # -- the restart notice -------------------------------------------------------------

    def note_restart_due(self, count: int, level: str | None) -> None:
        """Saved changes that apply after a restart: every tab's banner shows them."""
        from .. import settings as S

        if not count or not level:
            return
        self.restart_due += count
        if level == S.RESTART_CLIENTS or self.restart_level != S.RESTART_CLIENTS:
            self.restart_level = level
        daemon = self.status_info.get("daemon") or {}
        self.restart_pid = daemon.get("pid")
        self.refresh_banners()

    def clear_restart_due(self) -> None:
        self.restart_due, self.restart_level, self.restart_pid = 0, None, None
        self.refresh_banners()

    @while_mounted
    def refresh_banners(self) -> None:
        for banner in self.query(RestartBanner):
            banner.show(self.restart_due, self.restart_level)

    # -- the grant bar --------------------------------------------------------------

    def grant_choices(self) -> tuple[list[int], int, int]:
        """(durations, the current one, the maximum) for the unlock pickers."""
        d = self.cfg.desktop
        maximum = int(getattr(d, "unlock_max_minutes", 120) or 120)
        default = int(d.unlock_default_minutes)
        choices = durations(default, maximum)
        current = self.unlock_minutes or default
        return choices, current if current in choices else default, maximum

    @while_mounted
    def refresh_grant(self) -> None:
        grant_text = self.query_one("#bar-grant", Static)
        button = self.query_one("#grant-button", Button)
        menu = self.query_one("#grant-menu", Button)
        if self.cfg is None:
            self.grant = None
            grant_text.update(Text("✕ config error", style=PALETTE["error"]))
            grant_text.remove_class("open")
            button.display = menu.display = False
            return
        button.display = True
        self.grant = self.backend.grant_state(self.cfg)
        for pane in self.panes.values():
            grant_changed = getattr(pane, "grant_changed", None)
            if grant_changed is not None:
                grant_changed(self.grant)
        if self.grant_busy:
            return
        g = self.grant
        button.disabled = menu.disabled = False
        # The words give way first: the button, the kill switch, always shows.
        tiny = self.screen_stack[0].has_class("tiny")
        grant_text.set_class(g.open, "open")
        menu.display = g.enabled_in_config
        set_kind(menu, "danger" if g.open else "")
        if not g.enabled_in_config:
            grant_text.update(Text("" if tiny else "Desktop control is off", style=PALETTE["muted"]))
            button.label = "Turn on"
            set_kind(button)
            button.tooltip = "Open Settings › Desktop."
        elif g.open:
            from ..cli.grant import format_duration

            grant_text.update(f"◇ {'' if tiny else 'Unlocked '}{format_duration(g.seconds_left)}")
            button.label = key_label("Lock", "l")
            set_kind(button, "danger")
            button.tooltip = "Agents can use the desktop. Lock it now."
        else:
            _choices, current, _max = self.grant_choices()
            word = "" if tiny else " Paused" if g.blocked_reason else " Locked"
            grant_text.update(Text(f"◆{word}", style=PALETTE["muted"]))
            grant_text.tooltip = g.blocked_reason or None
            button.label = key_label("Unlock" if tiny else f"Unlock {minutes_label(current)}", "l")
            set_kind(button)
            button.tooltip = "Let agents use the desktop for a while."
        self.query_one(Header).fit()

    @on(Button.Pressed, "#grant-button")
    def _grant_button(self) -> None:
        if self.grant is not None and not self.grant.enabled_in_config:
            self.action_show_tab("desktop")
            return
        # A click is deliberate: it locks or unlocks at once.
        self.toggle_grant(ask_to_unlock=False)

    @on(Button.Pressed, "#grant-menu")
    def _grant_menu(self) -> None:
        if self.cfg is None or self.grant is None or self.grant_busy:
            return
        choices, current, maximum = self.grant_choices()

        def picked(minutes: int | None) -> None:
            if minutes:
                self.reclock(minutes)

        self.push_screen(DurationMenu(choices, current, maximum), picked)

    def action_toggle_grant(self) -> None:
        # A key can be hit by accident (typing while the focus is elsewhere
        # did exactly that in the live check), so the key locks at once, the
        # safe direction, but asks before it unlocks.
        self.toggle_grant(ask_to_unlock=True)

    def toggle_grant(self, ask_to_unlock: bool) -> None:
        if self.grant_busy or self.cfg is None or self.grant is None:
            return
        if self.grant.open:
            self.lock_now()
        elif self.grant.enabled_in_config:
            if not ask_to_unlock:
                self._unlock_now()
                return
            choices, current, maximum = self.grant_choices()

            def answer(minutes: int | None) -> None:
                if minutes:
                    self.unlock_with(minutes)

            self.push_screen(UnlockConfirm(current, choices,
                                           int(getattr(self.cfg.desktop, "unlock_idle_seconds", 0) or 0),
                                           maximum), answer)
        else:
            self.notify("Desktop control is off. Turn it on in Settings › Desktop.",
                        severity="warning")

    def lock_now(self) -> None:
        """Locking never asks."""
        if self.grant_busy or self.grant is None or not self.grant.open:
            return
        self._set_busy("Locking…")
        self._grant_worker(lock=True, minutes=None)

    def unlock_with(self, minutes: int) -> None:
        """Unlock for `minutes` at once (a click or a confirmed question)."""
        default = int(self.cfg.desktop.unlock_default_minutes) if self.cfg is not None else None
        self.unlock_minutes = None if minutes == default else minutes
        self._unlock_now()

    def reclock(self, minutes: int) -> None:
        """Open the grant again for `minutes`: the clock starts over (a click)."""
        if self.grant_busy or self.grant is None or not self.grant.enabled_in_config:
            return
        if not self.grant.open:
            self.unlock_with(minutes)
            return
        self._set_busy("Unlocking…")
        self._grant_worker(lock=False, minutes=minutes)

    def _unlock_now(self) -> None:
        if self.grant_busy or self.grant is None or self.grant.open or not self.grant.enabled_in_config:
            return
        self._set_busy("Unlocking…")
        self._grant_worker(lock=False, minutes=self.unlock_minutes)

    def _set_busy(self, label: str) -> None:
        self.grant_busy = True
        button = self.query_one("#grant-button", Button)
        button.label, button.disabled = label, True
        self.query_one("#grant-menu", Button).disabled = True

    @work(thread=True, exclusive=True, group="grant")
    def _grant_worker(self, lock: bool, minutes: int | None) -> None:
        try:
            msg = self.backend.lock(self.cfg) if lock else self.backend.unlock(self.cfg, minutes)
            self.post(self.notify, msg.splitlines()[0] if msg else "Done.")
        except Exception as exc:  # noqa: BLE001 - shown to the user, never raised in the UI
            self.post(self.notify, str(exc), severity="error", timeout=10)
        finally:
            self.post(self._grant_done)

    @while_mounted
    def _grant_done(self) -> None:
        self.grant_busy = False
        self.refresh_grant()
        self.load_status()

    # -- status -------------------------------------------------------------------------

    @work(thread=True, exclusive=True, group="status")
    def load_status(self) -> None:
        try:
            info = self.backend.status()
        except Exception as exc:  # noqa: BLE001
            info = {"error": str(exc)}
        cfg = self.cfg
        if cfg is not None:
            try:
                # Importing the tool table pulls in FastMCP (about 0.5 s), so
                # it happens here in the worker, never on the screen's thread,
                # and one worker at a time (imports.py says why).
                from .imports import ready

                ready()
                from ..tools import TOOL_HINTS, tools_in_profile

                remote = getattr(cfg, "remote_tools_profile", "same")
                remote = cfg.tools_profile if remote in ("same", "", None) else remote
                info["tools_offered"] = (cfg.tools_profile, len(tools_in_profile(cfg.tools_profile)),
                                         len(TOOL_HINTS), remote, len(tools_in_profile(remote)))
            except Exception:  # noqa: BLE001 - the overview must not fail on this
                pass
        self.post(self._show_status, info)

    @while_mounted
    def _show_status(self, info: dict) -> None:
        self.status_info = info
        daemon = info.get("daemon") or {}
        if self.restart_due and self.restart_pid and daemon.get("pid") not in (None, self.restart_pid):
            self.clear_restart_due()  # restarted from somewhere else
        self._render_bar_daemon()
        for pane in self.panes.values():
            pane.status_changed(info)

    def daemon_running(self) -> bool:
        daemon = self.status_info.get("daemon") or {}
        return bool(daemon) and daemon.get("reachable") is not False

    @while_mounted
    def _render_bar_daemon(self) -> None:
        running = not self.status_info or self.daemon_running()
        title = Text("" if running else "✕ ", style=PALETTE["error"])
        title.append("pcbridge", style=f"bold {PALETTE['text']}")
        if not running and self.page != "overview":   # Home says it, with a button
            title.append(" is not running")
        self.query_one("#bar-title", Static).update(title)
        self._render_upgrade_badge()
        tunnel = self.status_info.get("remote_tunnel") == "open"
        remote = self.query_one("#bar-remote", Static)
        remote.update(Text("◉ Remote on", style=PALETTE["warning"]) if tunnel else "")
        # Home has its own row for it.
        remote.display = tunnel and self.page != "overview" and not self.screen_stack[0].has_class("tiny")
        self.query_one(Header).fit()

    # -- restart and update -----------------------------------------------------------------

    def _jobs_note(self) -> str:
        jobs = self.status_info.get("jobs_running") or []
        if not jobs:
            return "No job is running."
        names = ", ".join(f"{j['id'][:4]} ({j.get('agent') or j['kind']})" for j in jobs[:4])
        return f"Jobs {names} are running, so it waits until they end."

    def action_restart(self) -> None:
        if self.cfg is None:
            self.notify("The config does not load, so the daemon would not start. Fix it first.",
                        severity="error")
            return

        def answer(yes: bool | None) -> None:
            if yes:
                self.notify("Restarting the daemon…")
                self._restart_worker(update=False)

        self.push_screen(Confirm(
            "Restart pcbridge?\n\nIt restarts only when no job is running and desktop control is "
            f"locked. {self._jobs_note()}",
            yes="Restart",
        ), answer)

    def action_update(self) -> None:
        if self.cfg is None:
            self.notify("The config does not load, so the daemon would not start. Fix it first.",
                        severity="error")
            return

        def answer(yes: bool | None) -> None:
            if yes:
                self.notify("Loading the installed version…")
                self._restart_worker(update=True)

        self.push_screen(Confirm(
            f"Load pcbridge {__version__} into the daemon?\n\nThe daemon restarts into the "
            "installed code when no job runs and the desktop grant is closed. "
            f"{self._jobs_note()}", yes="Update"), answer)

    # -- upgrade (the logo's arrow, the bar's badge, key u on Home) --------------

    def upgrade_label(self) -> str:
        rel = self.upgrade_release
        return {"available": f"Update to {rel.version}" if rel else "Update",
                "failed": "Try the update again", "installing": "Updating…",
                "installed": "Restart to update", "finishing": "Restarting…"}.get(self.upgrade_phase, "Update")

    @work(thread=True, exclusive=True, group="upgrade-check")
    def _upgrade_check(self, manual: bool = False) -> None:
        from .. import upgrade as up

        status = up.check(timeout=10 if manual else up.CHECK_TIMEOUT, use_cache=not manual)
        self.post(self._upgrade_checked, status, manual)

    def _upgrade_checked(self, status: Any, manual: bool) -> None:
        if self.upgrade_phase not in UPGRADE_QUIET:
            return
        if status.available:
            self.upgrade_release = status.release
            self.upgrade_phase = "available"
            self._upgrade_changed()
        elif manual:
            if status.error:
                self.notify(f"Could not check for a newer release: {status.error}", severity="warning")
            else:
                self.notify(f"pcbridge {__version__} is the latest release.")

    def _upgrade_note_gone(self) -> None:
        if self.upgrade_phase == "done":
            self.upgrade_phase = "none"
            self._upgrade_changed()

    def _upgrade_changed(self) -> None:
        """Tell the bar, the footer and Home what the upgrade does now."""
        busy = self.upgrade_phase in ("installing", "finishing")
        if busy and self._upgrade_spin is None:
            self._upgrade_spin = self.set_interval(0.12, self._upgrade_spin_tick)
        elif not busy and self._upgrade_spin is not None:
            self._upgrade_spin.stop()
            self._upgrade_spin = None
        self._render_upgrade_badge()
        self._update_footer()
        pane = self.panes.get("overview")
        if pane is not None:
            pane.upgrade_changed()

    def _upgrade_spin_tick(self) -> None:
        pane = self.panes.get("overview")
        if pane is not None:
            pane.upgrade_line_changed()

    @while_mounted
    def _render_upgrade_badge(self) -> None:
        badge = self.query_one("#bar-upgrade", UpgradeBadge)
        rel = self.upgrade_release
        phase = self.upgrade_phase
        shown = phase not in UPGRADE_QUIET and rel is not None
        tiny = self.screen_stack[0].has_class("tiny")
        # The text first: a badge shown while it is empty is laid out 0 wide.
        badge.update(("↑ Update" if tiny else f"↑ {self.upgrade_label()}") if shown else "")
        badge.set_class(shown, "shown")
        self.query_one(Header).fit()

    def action_upgrade(self) -> None:
        phase = self.upgrade_phase
        if phase in ("available", "failed"):
            self._start_upgrade()
        elif phase == "installed":
            self._finish_upgrade()
        elif phase in ("installing", "finishing"):
            self.notify("The upgrade is already running.")
        else:
            self.notify("Checking for a newer release…")
            self._upgrade_check(True)

    def _start_upgrade(self) -> None:
        if self.upgrade_release is None:
            return
        self.upgrade_phase = "installing"
        self.upgrade_text = f"downloading pcbridge {self.upgrade_release.version}"
        self.upgrade_fill, self.upgrade_pct, self.upgrade_error = 0.0, 0, ""
        self._upgrade_changed()
        self._upgrade_worker()

    @work(thread=True, exclusive=True, group="upgrade")
    def _upgrade_worker(self) -> None:
        from .. import upgrade as up
        from ..cli import install as inst

        def sink(kind: str, msg: str) -> None:
            msg = msg.strip()
            if msg and kind in ("say", "ok", "warn", "fail", "out"):
                self.post(self._upgrade_line, kind, msg)

        def progress(done: int, total: int) -> None:
            if total:
                self.post(self._upgrade_progress, done / total)

        inst.set_sink(sink)
        inst.sudo_prompt = self._sudo_from_thread
        try:
            up.install(self.upgrade_release, progress=progress)
        except up.UpgradeError as exc:
            self.post(self._upgrade_failed, str(exc))
        except Exception as exc:  # noqa: BLE001 - shown, not lost
            self.post(self._upgrade_failed, f"{type(exc).__name__}: {exc}")
        else:
            self.post(self._upgrade_installed)
        finally:
            inst.set_sink(None)
            inst.sudo_prompt = None

    def _upgrade_progress(self, fraction: float) -> None:
        if self.upgrade_phase != "installing":
            return
        self.upgrade_pct = int(fraction * 100)
        self.upgrade_fill = 0.65 * fraction
        self._upgrade_changed()

    def _upgrade_line(self, kind: str, msg: str) -> None:
        if self.upgrade_phase == "installing":
            self.upgrade_pct = None
            if msg.startswith("downloaded"):
                self.upgrade_fill = max(self.upgrade_fill, 0.7)
                msg = f"installing pcbridge {self.upgrade_release.version}"
            elif msg.startswith("installed"):
                self.upgrade_fill = 0.95
            self.upgrade_text = msg
            self._upgrade_changed()
        elif self.upgrade_phase == "finishing":
            self.upgrade_text = msg
            pane = self.panes.get("overview")
            if pane is not None:
                pane.upgrade_line_changed()

    def _upgrade_installed(self) -> None:
        self.upgrade_phase = "installed"
        self.upgrade_fill, self.upgrade_pct = 1.0, None
        self._upgrade_changed()

    def _upgrade_failed(self, error: str) -> None:
        self.upgrade_phase = "failed"
        self.upgrade_error = error
        self.upgrade_pct = None
        self._upgrade_changed()
        self.notify(f"The upgrade failed: {error}", severity="error", timeout=15)

    def _finish_upgrade(self) -> None:
        self.upgrade_phase = "finishing"
        self.upgrade_text = "starting the new version's setup"
        self._upgrade_changed()
        self._finish_worker()

    @work(thread=True, exclusive=True, group="upgrade")
    def _finish_worker(self) -> None:
        from .. import upgrade as up

        rel = self.upgrade_release
        ok, daemon = up.finish(0, line=lambda text: self.post(self._upgrade_line, "out", text))
        if ok:
            up.write_marker(__version__, rel.version, rel.url)
            self.post(self.exit, "reexec")
        else:
            self.post(self._finish_failed, daemon)

    def _finish_failed(self, error: str) -> None:
        self.upgrade_phase = "installed"
        self._upgrade_changed()
        self.notify(f"Restarting into the new version failed: {error}", severity="error", timeout=15)

    def _sudo_from_thread(self, argv: list[str]) -> bool:
        return bool(self.call_from_thread(self.ask_sudo, argv))

    def ask_sudo(self, argv: list[str]) -> bool:
        """Hand the terminal back for sudo's password; pcbridge never sees it."""
        out = sys.__stdout__
        with self.suspend():
            out.write("\npcbridge upgrade: sudo asks for your password to run\n\n    "
                      + shlex.join(argv) + "\n\npcbridge never sees the password; the terminal UI "
                      "comes back right after.\n\n")
            out.flush()
            return subprocess.run(["sudo", "-v"], check=False).returncode == 0

    @work(thread=True, exclusive=True, group="restart")
    def _restart_worker(self, update: bool) -> None:
        try:
            msg = self.backend.update(self.cfg) if update else self.backend.restart(self.cfg)
            ok = msg.startswith("daemon")
            self.post(self.notify, msg, severity="information" if ok else "warning", timeout=10)
            if ok:
                self.post(self.clear_restart_due)
        except Exception as exc:  # noqa: BLE001
            self.post(self.notify, str(exc), severity="error", timeout=10)
        self.post(self.load_status)
