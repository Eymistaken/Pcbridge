"""The terminal UI's own palette, glyphs and shared styles.

The colors are our own, the same in every terminal; the background stays the
terminal's (`ansi_default`), so the grays carry no tint of their own. The tokens are the ones in
docs/dev/tui-design.md, *Palette*. Every widget refers to them as `$pb-NAME` CSS
variables; the few places that build Rich text use `PALETTE` directly.
"""

from __future__ import annotations

import dataclasses

from textual.theme import BUILTIN_THEMES, Theme

# One accent, the blue of the logo's glow. The states are the same lightness
# and strength (OKLCH L 0.74-0.80, C 0.10-0.12), so none shouts over the others,
# and they color only states.
PALETTE: dict[str, str] = {
    "accent": "#8ebaf4",
    "accent-light": "#b1cdf2",
    "primary": "#3763a1",
    "danger": "#923a37",
    "working": "#8ebaf4",
    "ok": "#8bc997",
    "warning": "#dbb970",
    "error": "#eb8d8a",
    "text": "#dedede",
    "muted": "#a8a8a8",
    "dim": "#949494",
    "panel": "#222222",
    "button": "#3d3d3d",
    "button-hover": "#4d4d4d",
    "selection": "#373737",
    "selection-hover": "#303030",
    "rule": "#424242",
    "banner": "#41361f",
    "banner-text": "#e9ce94",
    "input": "#1d1d1d",
    "box": "#1b1b1b",            # behind output, diffs and the journal
    "switch-off": "#949494",
}

# States never rely on hue alone; each has a glyph too.
GLYPH = {
    "ok": "●", "done": "✓", "open": "◇", "warn": "▲", "remote": "◉", "error": "✕",
    "locked": "◆", "off": "○", "cancelled": "⊘", "none": "·",
}
SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


def _theme() -> Theme:
    base = BUILTIN_THEMES["ansi-dark"]
    return dataclasses.replace(
        base,
        name="pcbridge",
        primary=PALETTE["primary"],
        secondary=PALETTE["accent"],
        accent=PALETTE["accent"],
        success=PALETTE["ok"],
        warning=PALETTE["warning"],
        error=PALETTE["error"],
        foreground=PALETTE["text"],
        variables={**base.variables, **{f"pb-{k}": v for k, v in PALETTE.items()},
                   "block-cursor-background": PALETTE["selection"],
                   "block-cursor-foreground": PALETTE["text"],
                   "border-blurred": PALETTE["rule"],
                   "footer-key-foreground": PALETTE["text"]},
    )


THEME = _theme()


def css_variables() -> dict[str, str]:
    """The `$pb-*` variables, for App.get_css_variables (a theme's variables
    reach widgets' DEFAULT_CSS only after the theme is active)."""
    return {f"pb-{k}": v for k, v in PALETTE.items()}


# Styles shared by every tab: sections, buttons, tags, switches, tables.
CSS = """
Screen {
    background: ansi_default;
    color: $pb-text;
}
* {
    scrollbar-color: $pb-rule;
    scrollbar-color-hover: $pb-button-hover;
    scrollbar-color-active: $pb-accent;
    scrollbar-background: ansi_default;
    scrollbar-background-hover: ansi_default;
    scrollbar-background-active: ansi_default;
    scrollbar-corner-color: ansi_default;
}
.hint, .dim {
    color: $pb-dim;
}
.muted {
    color: $pb-muted;
}
.ok { color: $pb-ok; }
.warn { color: $pb-warning; }
.error { color: $pb-error; }
.working { color: $pb-working; }

SectionTitle {
    height: 1;
    margin-top: 1;
    color: $pb-muted;
    text-style: bold;
}
SectionTitle.first {
    margin-top: 0;
}

/* Buttons: one line, compact, the key after the label, quieter. */
Button.-textual-compact {
    background: $pb-button;
    color: $pb-text;
    border: none;
    height: 1;
    min-width: 0;
    padding: 0 1;
    margin-right: 1;
    text-style: none;
}
Button.-textual-compact:hover {
    background: $pb-button-hover;
}
Button.-textual-compact:focus {
    text-style: bold;
    background-tint: $pb-accent 15%;
}
Button.-textual-compact.primary {
    background: $pb-primary;
    color: white;
}
Button.-textual-compact.danger {
    background: $pb-danger;
    color: white;
}
Button.-textual-compact.link {
    background: transparent;
    color: $pb-accent;
    padding: 0;
}
Button.-textual-compact.link:hover {
    text-style: underline;
}
Button.-textual-compact.quiet {
    background: transparent;
    color: $pb-error;
    padding: 0;
}
Button.-textual-compact.quiet:hover {
    text-style: underline;
}
/* The ANSI theme gives a disabled button a border (!important), which
   breaks a one-line compact button; keep compact buttons one line. */
Button.-textual-compact:disabled {
    border: none !important;
    height: 1;
    color: $pb-dim;
    text-style: none;
}

/* Textual's own Switch on one row: on green right, off gray left. */
Switch, Switch:ansi {
    background: $pb-input;
    border: none;
    height: 1;
    padding: 0;
}
Switch:focus, Switch:ansi:focus {
    border: none;
    background-tint: $pb-accent 40%;
}
Switch .switch--slider, Switch:ansi .switch--slider {
    color: $pb-switch-off;
    background: $pb-button;
}
Switch.-on .switch--slider, Switch:ansi.-on .switch--slider {
    color: $pb-ok;
}
Switch:hover > .switch--slider, Switch:ansi:hover > .switch--slider {
    color: $pb-text;
}
Switch.-on:hover > .switch--slider, Switch:ansi.-on:hover > .switch--slider {
    color: $pb-ok;
}

Input, Input:ansi {
    background: $pb-input;
    border: none;
    height: 1;
    padding: 0 1;
    color: $pb-text;
}
Input:focus, Input:ansi:focus {
    border: none;
    text-style: underline;
    background-tint: $pb-accent 8%;
}

DataTable, DataTable:ansi {
    background: ansi_default;
    scrollbar-size-vertical: 1;
    scrollbar-size-horizontal: 0;
}
DataTable > .datatable--header, DataTable:ansi > .datatable--header {
    color: $pb-muted;
    text-style: bold;
    background: ansi_default;
}
DataTable > .datatable--cursor, DataTable:ansi > .datatable--cursor {
    background: $pb-selection;
    color: $pb-text;
    text-style: none;
}
DataTable > .datatable--hover, DataTable:ansi > .datatable--hover {
    background: $pb-selection-hover;
}

.box {
    background: $pb-box;
    padding: 0 1;
}
.row {
    height: auto;
}
.label {
    width: 12;
    color: $pb-muted;
}

/* A page that reads top to bottom: one column, never too wide. */
.page {
    width: 100%;
    max-width: 88;
    height: auto;
}

/* One setting or fact: the words on the left, the control on the right. The
   words wrap; nothing is cut. */
.item {
    height: auto;
    margin-bottom: 1;
}
.item > .item-text {
    width: 1fr;
    height: auto;
    padding-right: 2;
}
.item > .item-name {
    width: 14;
    color: $pb-muted;
}
/* Buttons that do not fit beside each other. */
.tiny #conn-actions, .tiny #job-actions, .tiny #apps-actions {
    layout: vertical;
}
.tiny .item > .item-name {
    width: 10;
}
.item Button {
    margin-right: 0;
}
.short OverviewPane .item {
    margin-bottom: 0;
}

/* A list beside its details; one above the other when there is no room. */
.split {
    height: 1fr;
}
.split > .split-list {
    width: 1fr;
    height: 1fr;
}
.split > .split-detail {
    width: 1fr;
    height: 1fr;
    margin-left: 3;
}
.split-detail SectionTitle {
    margin-top: 0;
}
.narrow .split {
    layout: vertical;
}
.narrow .split > .split-list {
    width: 1fr;
    height: 1fr;
}
.narrow .split > .split-detail {
    width: 1fr;
    height: 1fr;
    margin-left: 0;
    margin-top: 1;
}
"""
