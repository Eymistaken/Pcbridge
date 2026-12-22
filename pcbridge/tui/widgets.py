"""Small widgets every tab uses: section titles, the segmented picker, the
table that fits its width, the number input and the restart notice.
"""

from __future__ import annotations

from typing import Any, Iterable

from rich.cells import cell_len
from rich.text import Text
from textual import events, on
from textual.app import ComposeResult
from textual.binding import Binding
from textual.containers import Horizontal
from textual.content import Content
from textual.message import Message
from textual.reactive import reactive
from textual.widget import Widget
from textual.widgets import Button as TextualButton
from textual.widgets import DataTable, Input, Static

from .. import settings as S
from .theme import PALETTE

# Part of the app's stylesheet (app.py), so it ranks with the theme's rules
# and a tab's own rules can override both by specificity.
CSS = """
CheckLine {
    width: auto;
    height: 1;
}
Segmented {
    width: auto;
    max-width: 100%;
    height: 1;
}
FitTable {
    height: auto;
}
Segmented:focus {
    text-style: bold;
}
Segmented:disabled {
    opacity: 60%;
}

NumberInput {
    width: auto;
    height: 1;
}
NumberInput Input {
    width: 7;
    text-align: right;
    padding: 0 1;
}
NumberInput .num-step {
    margin: 0;
    min-width: 3;
    background: $pb-button;
}
NumberInput .num-unit {
    width: auto;
    color: $pb-muted;
    padding: 0 1;
}

RestartBanner {
    height: auto;
    background: $pb-banner;
    display: none;
    padding: 0 2;
}
RestartBanner.shown {
    display: block;
}
RestartBanner .banner-text {
    width: 1fr;
    height: auto;
    color: $pb-banner-text;
}
RestartBanner Button {
    margin-right: 0;
}
"""


class Button(TextualButton):
    """Textual's button, which keeps its old width when its label changes."""

    def watch_label(self) -> None:
        self.refresh(layout=True)


def key_label(label: str, key: str = "") -> Content:
    """A button label with its key after it, quieter: `Restart r`."""
    out = Content(label)
    if key:
        out = out + Content(" ") + Content.styled(key, PALETTE["muted"])
    return out


def set_kind(button: Button, kind: str = "") -> None:
    """Make a button primary, danger, link, quiet or default, keeping its other classes."""
    for k in ("primary", "danger", "link", "quiet"):
        button.set_class(k == kind, k)


def styled(text: str, token: str, bold: bool = False) -> Text:
    return Text(text, style=f"{'bold ' if bold else ''}{PALETTE[token]}")


class SectionTitle(Static):
    """A bold title with an optional dim note after it."""

    def __init__(self, title: str, extra: str = "", **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.title_text = title
        self.extra = extra

    def set(self, title: str | None = None, extra: str | None = None) -> None:
        if title is not None:
            self.title_text = title
        if extra is not None:
            self.extra = extra
        self.refresh()

    def render(self) -> Text:
        out = Text(self.title_text, style=f"bold {PALETTE['text']}", no_wrap=True, overflow="ellipsis")
        if self.extra:
            out.append(f"  {self.extra}", style=f"not bold {PALETTE['dim']}")
        return out


class Segmented(Widget, can_focus=True):
    """A picker on one row: every choice, or `‹ choice ›` when they do not fit.

    The chosen segment is bold in accent on the selection color. `←` `→`
    move, a click picks. Changing the value posts `Segmented.Changed`;
    `set_options` changes it without a message.
    """

    CHOSEN = f"bold {PALETTE['accent']} on {PALETTE['selection']}"

    BINDINGS = [
        Binding("left", "move(-1)", "Previous", show=False),
        Binding("right", "move(1)", "Next", show=False),
    ]

    value: reactive[str] = reactive("", init=False)

    class Changed(Message):
        def __init__(self, segmented: "Segmented", value: str) -> None:
            super().__init__()
            self.segmented = segmented
            self.value = value

        @property
        def control(self) -> "Segmented":
            return self.segmented

    def __init__(self, options: Iterable[tuple[str, str]], value: str = "", **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.options: list[tuple[str, str]] = list(options)
        values = [v for v, _ in self.options]
        self.set_reactive(Segmented.value, value if value in values else (values[0] if values else ""))
        # (start, end, a value to pick, or a step of -1 or 1)
        self._spans: list[tuple[int, int, str | int]] = []

    def set_options(self, options: Iterable[tuple[str, str]], value: str | None = None) -> None:
        self.options = list(options)
        values = [v for v, _ in self.options]
        target = self.value if value is None else value
        self.set_reactive(Segmented.value, target if target in values else (values[0] if values else ""))
        self.refresh(layout=True)

    def full_width(self) -> int:
        return sum(cell_len(label) + 2 for _, label in self.options)

    def get_content_width(self, container, viewport) -> int:
        return self.full_width()

    def render(self) -> Text:
        out = Text(no_wrap=True)
        self._spans = []
        width = self.size.width
        if width < self.full_width():
            label = Text(dict(self.options).get(self.value, ""))
            label.truncate(max(1, width - 6), overflow="ellipsis")
            for text, style, target in (("‹ ", PALETTE["accent"], -1),
                                        (f" {label.plain} ", self.CHOSEN, 1),
                                        (" ›", PALETTE["accent"], 1)):
                start = out.cell_len
                out.append(text, style=style)
                self._spans.append((start, out.cell_len, target))
            return out
        for value, label in self.options:
            start = out.cell_len
            if value == self.value:
                out.append(f" {label} ", style=self.CHOSEN)
            else:
                out.append(f" {label} ", style=PALETTE["text"] if self.has_focus else PALETTE["muted"])
            self._spans.append((start, out.cell_len, value))
        return out

    def watch_value(self, value: str) -> None:
        self.refresh()
        self.post_message(self.Changed(self, value))

    def action_move(self, step: int) -> None:
        values = [v for v, _ in self.options]
        if not values:
            return
        i = values.index(self.value) if self.value in values else 0
        self.value = values[(i + step) % len(values)]

    def on_click(self, event: events.Click) -> None:
        for start, end, target in self._spans:
            if start <= event.x < end:
                if isinstance(target, int):
                    self.action_move(target)
                else:
                    self.value = target
                return


class Tabs(Segmented):
    """The header's tabs: words only, the open one in accent."""

    CHOSEN = f"bold {PALETTE['accent']}"


class Pages(Segmented):
    """The pages of the open tab, quieter than the tabs above them."""

    CHOSEN = f"bold {PALETTE['text']} on {PALETTE['button']}"


class FitTable(DataTable):
    """A table of rows that always fits its width.

    The `flex` column takes what the others leave and shortens its text with
    an ellipsis. While that is under `least` cells, the `drop` columns shrink
    to nothing, the first named first. Call `fit()` after changing the rows.
    """

    def __init__(self, *, flex: str, drop: Iterable[str] = (), least: int = 20, **kwargs: Any) -> None:
        super().__init__(cursor_type="row", cursor_foreground_priority="renderable", **kwargs)
        self.flex = flex
        self.drop = list(drop)
        self.least = least

    def on_resize(self) -> None:
        self.fit()

    def add_row(self, *cells: Any, **kwargs: Any) -> Any:
        return super().add_row(*map(self._one_line, cells), **kwargs)

    def update_cell(self, row_key: Any, column_key: Any, value: Any, **kwargs: Any) -> None:
        super().update_cell(row_key, column_key, self._one_line(value), **kwargs)

    @staticmethod
    def _one_line(cell: Any) -> Text:
        text = cell if isinstance(cell, Text) else Text(str(cell))
        text.no_wrap, text.overflow = True, "ellipsis"
        return text

    def fit(self) -> None:
        width = self.scrollable_content_region.width
        if not width or not self.columns:
            return
        names = {key: str(column.label) for key, column in self.columns.items()}
        want = {}
        for key, name in names.items():
            cells = [c.cell_len for c in self.get_column(key)]
            want[name] = max([cell_len(name) if self.show_header else 0, *cells])
        padding = 2 * self.cell_padding * len(names)

        def left() -> int:
            return width - padding - sum(w for name, w in want.items() if name != self.flex)

        for name in self.drop:
            if left() >= self.least:
                break
            want[name] = 0
        want[self.flex] = max(1, left())
        if all(not c.auto_width and c.width == want[names[k]] for k, c in self.columns.items()):
            return
        for key, column in self.columns.items():
            column.auto_width, column.width = False, want[names[key]]
        # DataTable has no public way to resize a column it already has.
        self._clear_caches()
        self._update_count += 1
        self._require_update_dimensions = True
        self.refresh(layout=True)


class CheckLine(Widget, can_focus=True):
    """`[x] label` / `[ ] label`: a checkbox whose state is in the glyph, not
    only in a color (Textual's Checkbox shows the same X either way in an
    ANSI theme). Space, Enter or a click toggles it."""

    BINDINGS = [Binding("space,enter", "toggle", "Toggle", show=False)]

    value: reactive[bool] = reactive(False, init=False)

    class Changed(Message):
        def __init__(self, check: "CheckLine", value: bool) -> None:
            super().__init__()
            self.check = check
            self.value = value

        @property
        def control(self) -> "CheckLine":
            return self.check

    def __init__(self, label: str, value: bool = False, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.label = label
        self.set_reactive(CheckLine.value, value)

    def get_content_width(self, container, viewport) -> int:
        return len(self.label) + 4

    def get_content_height(self, container, viewport, width) -> int:
        return 1

    def render(self) -> Text:
        out = Text()
        box_style = f"bold {PALETTE['accent']}" if self.has_focus else PALETTE["muted"]
        out.append("[x]" if self.value else "[ ]", style=box_style)
        out.append(f" {self.label}", style=PALETTE["text"] if self.value else PALETTE["muted"])
        return out

    def watch_value(self, value: bool) -> None:
        self.refresh()
        self.post_message(self.Changed(self, value))

    def on_focus(self) -> None:
        self.refresh()

    def on_blur(self) -> None:
        self.refresh()

    def action_toggle(self) -> None:
        self.value = not self.value

    def toggle(self) -> None:
        self.value = not self.value

    def on_click(self, event: events.Click) -> None:
        event.stop()
        self.value = not self.value


class NumberInput(Horizontal):
    """`− 90 s +`: the value right-aligned in an input cell, with its unit.

    `+` `−` step, digits type; the value stays inside [low, high] where the
    schema knows them. Posts `NumberInput.Changed` with the parsed number.
    """

    class Changed(Message):
        def __init__(self, number: "NumberInput", value: int) -> None:
            super().__init__()
            self.number = number
            self.value = value

        @property
        def control(self) -> "NumberInput":
            return self.number

    def __init__(self, value: int, unit: str = "", low: int | None = None, high: int | None = None,
                 step: int = 1, **kwargs: Any) -> None:
        super().__init__(**kwargs)
        self.value = int(value)
        self.unit = unit
        self.low = low
        self.high = high
        self.step = step

    def compose(self) -> ComposeResult:
        yield Button("−", classes="num-step num-down", compact=True)
        yield Input(str(self.value), restrict=r"-?[0-9]*", classes="num-value")
        if self.unit:
            yield Static(self.unit, classes="num-unit")
        yield Button("+", classes="num-step num-up", compact=True)

    def clamp(self, value: int) -> int:
        if self.low is not None:
            value = max(self.low, value)
        if self.high is not None:
            value = min(self.high, value)
        return value

    def set_value(self, value: int, notify: bool = True) -> None:
        value = self.clamp(int(value))
        changed = value != self.value
        self.value = value
        field = self.query_one(Input)
        if field.value != str(value):
            field.value = str(value)
        if changed and notify:
            self.post_message(self.Changed(self, value))

    @on(Button.Pressed, ".num-down")
    def _down(self, event: Button.Pressed) -> None:
        event.stop()
        self.set_value(self.value - self.step)

    @on(Button.Pressed, ".num-up")
    def _up(self, event: Button.Pressed) -> None:
        event.stop()
        self.set_value(self.value + self.step)

    @on(Input.Submitted, ".num-value")
    def _typed(self, event: Input.Submitted) -> None:
        event.stop()
        self._commit()

    def on_descendant_blur(self) -> None:
        self._commit()

    def _commit(self) -> None:
        text = self.query_one(Input).value.strip()
        try:
            number = int(text)
        except ValueError:
            self.query_one(Input).value = str(self.value)
            return
        self.set_value(number)

    def on_key(self, event: events.Key) -> None:
        if event.character in ("+", "="):
            event.stop()
            event.prevent_default()
            self.set_value(self.value + self.step)
        elif event.character in ("-", "−") and self.query_one(Input).value.strip() not in ("", "-"):
            event.stop()
            event.prevent_default()
            self.set_value(self.value - self.step)


RESTART_NOTES = {
    S.RESTART_NONE: "applies now",
    S.RESTART_DAEMON: "applies after a restart",
    S.RESTART_CLIENTS: "applies after pcbridge and your apps restart",
}


def _tint(color: str, amount: float = 0.18, base: str = PALETTE["box"]) -> str:
    """`color` mixed `amount` over a dark base: a tag's background."""
    a = [int(color[i:i + 2], 16) for i in (1, 3, 5)]
    b = [int(base[i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(y + (x - y) * amount):02x}" for x, y in zip(a, b))


def tag(text: str, token: str) -> Text:
    color = PALETTE[token]
    return Text(f" {text} ", style=f"{color} on {_tint(color)}")


class RestartBanner(Horizontal):
    """`▲ Restart to apply 2 changes`, under the bar until the daemon restarted.

    The app keeps the count (`app.restart_due`).
    """

    def compose(self) -> ComposeResult:
        yield Static("", classes="banner-text")
        yield Button(key_label("Restart", "r"), classes="banner-restart primary", compact=True)

    def show(self, count: int, level: str | None) -> None:
        self.set_class(count > 0, "shown")
        if count:
            what = "your change" if count == 1 else f"{count} changes"
            also = ", then restart your apps" if level == S.RESTART_CLIENTS else ""
            self.query_one(".banner-text", Static).update(f"▲ Restart pcbridge to apply {what}{also}")

    @on(Button.Pressed, ".banner-restart")
    def _restart(self, event: Button.Pressed) -> None:
        event.stop()
        self.app.action_restart()
