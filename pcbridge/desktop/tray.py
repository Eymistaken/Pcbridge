"""The system tray icon on KDE Plasma, Hyprland and Xfce.

`pcbridge-native tray` draws the icon and its menu and prints one word per
click; this module runs it for as long as the daemon lives and does what the
word says. GNOME and Cinnamon have pcbridge's own panel item instead.
"""

from __future__ import annotations

import logging
import os
import re
import secrets
import shutil
import subprocess
from pathlib import Path
from typing import Any

from .idlewatch import supervise_helper

log = logging.getLogger("pcbridge")

# (program, the arguments before the command); the first one installed wins.
TERMINALS = (
    ("xdg-terminal-exec", ()), ("konsole", ("-e",)), ("xfce4-terminal", ("-x",)),
    ("kitty", ()), ("foot", ()), ("alacritty", ("-e",)), ("ghostty", ("-e",)),
    ("wezterm", ("start", "--")), ("gnome-terminal", ("--",)), ("xterm", ("-e",)),
)


def terminal_argv(command: list[str]) -> list[str] | None:
    """`command` in the user's terminal: $TERMINAL, else the first one found."""
    own = os.environ.get("TERMINAL", "")
    known = dict(TERMINALS)
    choices = [(own, known.get(os.path.basename(own), ("-e",)))] if own else []
    for program, flags in [*choices, *TERMINALS]:
        found = shutil.which(program)
        if found:
            return [found, *flags, *command]
    return None


def open_ui() -> None:
    from ..cli.install import launcher_path

    argv = terminal_argv([str(launcher_path())])
    if argv is None:
        _notify("No terminal was found. Run `pcbridge` in one.")
        return
    if shutil.which("systemd-run"):
        # Its own scope: restarting the daemon must not close this window.
        name = re.sub(r"[^A-Za-z0-9_.]", "_", os.path.basename(argv[0]))
        argv = ["systemd-run", "--user", "--scope", "--collect", "--quiet",
                f"--unit=app-pcbridge-{name}-{secrets.token_hex(4)}.scope", *argv]
    subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                     stderr=subprocess.DEVNULL, start_new_session=True)


def _notify(text: str) -> None:
    try:
        subprocess.run(["notify-send", "-a", "pcbridge", "pcbridge", text],
                       capture_output=True, timeout=5)
    except (OSError, subprocess.SubprocessError) as exc:
        log.warning("tray: %s (not shown: %s)", text, exc)


def act(word: str, runtime: Any) -> None:
    """One click. `runtime` is the daemon's own, which owns the grant."""
    try:
        if word == "open":
            open_ui()
        elif word == "lock":
            runtime.gate.lock()
        elif word == "unlock":
            runtime.gate.unlock(None, "opened from the tray icon", granted_by="pcbridge tray")
    except Exception as exc:  # noqa: BLE001 - shown to the user; the icon stays
        log.warning("tray: %s failed: %s", word, exc)
        _notify(str(exc))


async def supervise(binary: Path, state_dir: Path, control: bool, runtime: Any) -> None:
    await supervise_helper([str(binary), "tray", str(state_dir), "on" if control else "off"],
                           "tray icon", on_line=lambda line: act(line, runtime))
