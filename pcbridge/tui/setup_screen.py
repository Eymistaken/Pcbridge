"""`pcbridge setup` as a screen, on a terminal.

The screen itself is `pcbridge-ui`, a small Rust program that links nothing
but the C library: it runs before setup has installed anything
(rust/crates/pcbridge-ui). This module is its other half. It says what this
computer is and what the choices lead to, runs `setupflow.execute`, the same
code the printed setup runs, and passes its lines on. They talk over two
pipes, one JSON object a line (rust/crates/pcbridge-ui/src/protocol.rs).

When a package needs sudo the program hands the terminal back for `sudo -v`,
so pcbridge never sees the password.
"""

from __future__ import annotations

import json
import os
import platform as pyplatform
import shlex
import signal
import subprocess
import sys
import threading
from collections.abc import Callable
from pathlib import Path
from typing import Any

from .. import __version__
from .. import distro as distrolib
from .. import nixos as nixoslib
from ..cli import connect as connectlib
from ..cli import install as inst
from ..cli import setupflow

STOPPED, DONE, OPEN = "stopped", "done", "open"
# Tesseract's codes for the languages setup adds most often.
LANGUAGES = {"eng": "English", "tur": "Turkish", "deu": "German", "fra": "French", "spa": "Spanish",
             "ita": "Italian", "por": "Portuguese", "rus": "Russian", "nld": "Dutch", "pol": "Polish"}


def ui_binary() -> Path | None:
    """The screen's program: packaged beside the native helper, or built in this checkout."""
    root = Path(__file__).resolve().parents[1]
    packaged = sorted((root / "_native").glob("*/pcbridge-ui"))
    return next((p for p in packaged if os.access(p, os.X_OK)), None)


def shorten_homes(text: str) -> str:
    """Every /home/<user>/ in a line, as ~/ (the rows are short)."""
    home = os.path.expanduser("~")
    return text.replace(home + "/", "~/") if home not in ("", "/") else text


def short_home(path: object) -> str:
    text = str(path)
    home = os.path.expanduser("~")
    return "~" + text[len(home):] if text.startswith(home + "/") or text == home else text


class SetupScreen:
    """One run of the screen. `executor` and `sudo_runner` exist for the tests."""

    def __init__(self, ctx: setupflow.Context, *, background: tuple[int, int, int] | None = None,
                 executor: Callable[..., setupflow.Outcome] | None = None,
                 sudo_runner: Callable[[list[str]], bool] | None = None, motion: bool | None = None) -> None:
        self.ctx = ctx
        self.background = background
        self.motion = os.environ.get("TEXTUAL_ANIMATIONS", "").lower() != "none" if motion is None else motion
        self.executor = executor or setupflow.execute
        self.sudo_runner = sudo_runner or (lambda _argv: subprocess.run(["sudo", "-v"], check=False).returncode == 0)
        self.outcome: setupflow.Outcome | None = None
        self.error = ""
        self.path_result = ""
        self.result: str | None = None
        args = ctx.args
        self.steps = ["welcome", "parts"] + ([] if args.no_connect else ["clients"]) + ["review", "install"]
        if setupflow.needs_nixos_config(ctx.found):
            self.steps.append("nixos")
        if inst.path_fix() is not None:
            self.steps.append("path")
        self.steps.append("done")
        self.clients, self.missing = self._clients()
        self.chosen = [c["key"] for c in self.clients if c["on"]]
        self._write = threading.Lock()
        self._released = threading.Event()
        self._worker: threading.Thread | None = None

    # -- facts ------------------------------------------------------------------

    def facts(self) -> dict[str, Any]:
        return {"t": "facts", "version": __version__, "base": self.background, "motion": self.motion,
                "steps": self.steps, "probes": self.probes(), "needed": self.needed(),
                "optional": [self._component(c) for c in self.ctx.plan.components],
                "clients": self.clients, "missing": self.missing,
                "configuration": nixoslib.CONFIGURATION, "snippet": nixoslib.UINPUT_SNIPPET}

    def probes(self) -> list[tuple[str, str, bool]]:
        found = self.ctx.found
        names = [c["title"].strip() for c in self.clients]
        if found.desktop_supported:
            desktop = "supported: keyboard, pointer and screen reading" + (" (X11)" if found.x11 else "")
        else:
            desktop = found.unsupported_reason()
        return [
            ("System", found.found_line().removeprefix("Found: "), True),
            ("Python", f"{pyplatform.python_version()} · {short_home(sys.prefix)}", True),
            ("Desktop", desktop, found.desktop_supported),
            ("Clients", f"{len(names)} found" + (": " + ", ".join(names) if names else ""), True),
            ("Setup", "an update: your settings are kept" if self.ctx.xdg.exists() else "a first install", True),
        ]

    def needed(self) -> list[tuple[str, str, str]]:
        plan, found, args = self.ctx.plan, self.ctx.found, self.ctx.args
        rows = [("System packages", ", ".join(plan.packages), "needs sudo") if plan.packages
                else ("System packages", "all present", "")]
        if plan.extras:
            rows.append(("Pillow", "crops and scales screenshots", "no sudo"))
        if plan.native_fetch:
            rows.append(("Native helper", f"from the {__version__} release, sha256-checked", "no sudo"))
        if found.session_type and not args.no_extension:
            title = setupflow.desktop_title(found.desktop_kind)
            what = "panel icon and window frames" if title.startswith("GNOME") else "desktop integration"
            rows.append((title, what, "no sudo"))
        rows.append(("Service", "pcbridge.socket and pcbridge.service, for you only", "no sudo"))
        return rows

    def _component(self, c: Any) -> dict[str, Any]:
        title, desc, langs = c.title, "", ""
        if c.key == "ocr":
            title, desc = "OCR", "lets agents find text on the screen (find_text, wait_for_text)"
            langs = " · " + " + ".join(LANGUAGES.get(code, code) for code in c.languages) if c.languages else ""
        if c.installed:
            return {"key": c.key, "title": title, "desc": desc, "sub": "installed" + langs, "on": True, "locked": True}
        return {"key": c.key, "title": title, "desc": desc, "tag": "Recommended", "on": c.ticked,
                "sub": ", ".join(c.packages) + langs + " · needs sudo"}

    def _clients(self) -> tuple[list[dict[str, Any]], list[str]]:
        items, missing = [], []
        for client in connectlib.ALL_CLIENTS:
            name = connectlib.NAMES[client]
            reg = connectlib.current(client)
            if not connectlib.client_available(client) and not reg.present:
                missing.append(name)
                continue
            connected = reg.present and reg.enabled
            default = client in connectlib.CLIENTS
            items.append({"key": client, "title": name.ljust(18),
                          "desc": short_home(reg.source) if reg.source else "",
                          "tag": "connected" if connected else "" if default else "on request",
                          "on": default or connected})
        return items, missing

    # -- what the choices lead to ---------------------------------------------------

    @property
    def install_now(self) -> bool:
        return bool(self.ctx.plan.chosen_packages()) and not self.ctx.args.no_packages

    def choose(self, optional: list[str], clients: list[str]) -> None:
        for c in self.ctx.plan.components:
            if not c.installed:
                c.ticked = c.key in optional
        self.chosen = [c["key"] for c in self.clients if c["key"] in clients]

    def plan(self) -> dict[str, Any]:
        plan, args = self.ctx.plan, self.ctx.args
        names = plan.chosen_packages()
        n = len(names)
        if args.no_packages and n:
            note = f"--no-packages: the {n} system packages are left for you; setup prints the command."
        elif n:
            note = (f"{n} system package{'s need' if n != 1 else ' needs'} sudo. You see the exact command "
                    "before anything runs.")
        else:
            note = "No system package is missing: nothing here needs sudo."
        argv = plan.install_argv()
        command = shlex.join(argv) if argv else distrolib.install_command(raw=tuple(names), fam=plan.family)
        return {"t": "plan", "note": note, "items": self.review(), "command": command if names else "",
                "notes": self.notes()}

    def review(self) -> list[tuple[str, str]]:
        plan, args, found = self.ctx.plan, self.ctx.args, self.ctx.found
        n = len(plan.chosen_packages())
        some = f"{n} system package{'s' if n != 1 else ''}"
        if n and args.no_packages:
            items = [(f"Leave {some} for you", "--no-packages")]
        elif n:
            items = [(f"Install {some}", "asks for your password")]
        else:
            items = [("No system package to install", "nothing needs sudo")]
        extra = [name for name, on in (("Pillow", plan.extras), ("the native helper", plan.native_fetch)) if on]
        if extra:
            items.append(("Add " + " and ".join(extra),
                          "no sudo" + (" · checked against sha256sums.txt" if plan.native_fetch else "")))
        items.append(("Keep the configuration" if self.ctx.xdg.exists() else "Write the configuration",
                      short_home(self.ctx.xdg)))
        items.append(("Start pcbridge at login", "pcbridge.socket and pcbridge.service, for you only"))
        if found.session_type and not args.no_extension:
            items.append((f"Set up the {setupflow.desktop_title(found.desktop_kind)}", "no sudo"))
        if not args.no_connect:
            chosen = [c["title"].strip() for c in self.clients if c["key"] in self.chosen]
            items.append(("Connect " + ", ".join(chosen) if chosen else "Connect no client",
                          "each file is backed up first" if chosen else "pcbridge connect NAME later"))
        if not args.no_aliases:
            items.append(("Refresh the pcbridge aliases", "in ~/.bashrc, only if they are there"))
        items.append(("Check that a fresh client gets the tools", ""))
        return items

    def notes(self) -> list[str]:
        out = []
        if self.ctx.found.desktop_supported:
            if not self.ctx.xdg.exists():
                out.append("Desktop control will be on; agents open a grant each time. Type pcbridge to turn it off.")
            elif setupflow.desktop_enabled(self.ctx.xdg):
                out.append("Desktop control stays on; agents open a grant each time.")
            else:
                out.append("Desktop control stays off, as your config has it.")
        return [*out, "Every file setup changes is backed up first; ROLLBACK.md in the backup says how to undo it."]

    # -- the work -----------------------------------------------------------------

    def _in_background(self, work: Callable[[], dict[str, Any]]) -> None:
        """Run `work` with its lines and its sudo going through the screen, then say what it returned."""
        def go() -> None:
            inst.set_sink(lambda kind, text: self.say({"t": "line", "kind": kind, "text": shorten_homes(text)}))
            inst.sudo_prompt = self._sudo
            try:
                message = work()
            finally:
                inst.set_sink(None)
                inst.sudo_prompt = None
            self.say(message)

        self._worker = threading.Thread(target=go, daemon=True)
        self._worker.start()

    def _sudo(self, argv: list[str]) -> bool:
        """`sudo -v` on the terminal the screen left for it."""
        self._released.clear()
        self.say({"t": "release", "command": shlex.join(argv)})
        self._released.wait()
        try:
            return self.sudo_runner(argv)
        finally:
            self.say({"t": "resume"})

    def _install(self) -> dict[str, Any]:
        try:
            self.outcome = self.executor(self.ctx, self.install_now,
                                         None if self.ctx.args.no_connect else self.chosen)
        except (Exception, SystemExit) as exc:  # noqa: BLE001 - shown on the screen, not lost
            self.error = str(exc) or exc.__class__.__name__
        out: dict[str, Any] = {"t": "finished", "error": self.error}
        if self.ctx.found.desktop_supported:
            out["desktop"] = setupflow.desktop_enabled(self.ctx.xdg)
        o = self.outcome
        if o is None:
            return out
        out.update(ready=o.ready, notes=o.notes, undo=self._undo(),
                   clients=[(connectlib.NAMES.get(c, c), status) for c, status, _ in o.clients])
        if o.nixos_config and "nixos" in self.steps:
            why_not = setupflow.nixos_config_reason()
            out.update(nixos=True, nixos_adds=not why_not,
                       nixos_how=f"pcbridge cannot add them itself: {why_not}. {setupflow.nixos_by_hand()}"
                       if why_not else setupflow.NIXOS_OFFER.replace("`", ""))
        fix = o.path_fix
        if fix is not None and "path" in self.steps:
            out["path"] = {"system": self.ctx.found.distro_name or "this system", "folder": short_home(inst.LOCAL_BIN),
                           "file": short_home(fix.file), "shell": fix.shell, "line": fix.line, "mark": inst.PATH_MARK}
        return out

    def _undo(self) -> str:
        return short_home(self.outcome.rollback) if self.outcome and self.outcome.rollback else ""

    def _nixos(self, *, add: bool) -> dict[str, Any]:
        assert self.outcome is not None
        by_hand = None
        try:
            ok, text = (setupflow.nixos_config_add if add else setupflow.nixos_config_check)(self.ctx, self.outcome)
        except Exception as exc:  # noqa: BLE001 - shown on the screen, not lost
            ok, text = False, str(exc) or exc.__class__.__name__
        if add and not ok:
            # The same again would end the same way; a person can look at it.
            by_hand = setupflow.nixos_by_hand()
        return {"t": "nixos", "ok": ok, "text": text, "by_hand": by_hand, "notes": self.outcome.notes,
                "undo": self._undo()}

    def _path(self) -> dict[str, Any]:
        assert self.outcome is not None and self.outcome.path_fix is not None
        fix, ok, more = self.outcome.path_fix, True, ""
        try:
            text = self.path_result = setupflow.add_path_line(self.ctx, self.outcome)
        except OSError as exc:
            ok, text = False, f"not changed: {exc}"
        else:
            again = "open a new one" if fix.shell == "fish" else f"open a new one, or run source {short_home(fix.file)}"
            more = f"This terminal still has the old PATH: {again}."
        return {"t": "path", "ok": ok, "text": text + ("." if ok else ""), "more": more, "notes": self.outcome.notes}

    # -- talking to the screen ---------------------------------------------------------

    def say(self, message: dict[str, Any]) -> None:
        with self._write:
            try:
                self._to.write(json.dumps(message).encode() + b"\n")
            except (OSError, ValueError):       # the screen is gone; the work goes on
                self._released.set()

    def hear(self, message: dict[str, Any]) -> None:
        kind = message["t"]
        if kind == "choices":
            self.choose(message["optional"], message["clients"])
            self.say(self.plan())
        elif kind == "install":
            self.say({"t": "steps", "steps": setupflow.steps(self.ctx)})
            self._in_background(self._install)
        elif kind == "nixos_add":
            self._in_background(lambda: self._nixos(add=True))
        elif kind == "nixos_check":
            self.say(self._nixos(add=False))
        elif kind == "path" and message["yes"]:
            self.say(self._path())
        elif kind == "released":
            self._released.set()
        elif kind == "exit":
            self.result = message["how"]

    def open(self, binary: Path, *extra: str) -> subprocess.Popen:
        """Start the program and tell it the facts."""
        read, their_write = os.pipe()
        their_read, write = os.pipe()
        process = subprocess.Popen([str(binary), "setup", str(their_read), str(their_write), *extra],
                                   pass_fds=(their_read, their_write))
        os.close(their_read)
        os.close(their_write)
        self._from = os.fdopen(read, encoding="utf-8")
        # Unbuffered: what a screen that is gone did not take must not come up again on close.
        self._to = os.fdopen(write, "wb", buffering=0)
        self.say(self.facts())
        self.say(self.plan())
        return process

    def run(self, binary: Path) -> str | None:
        # Ctrl+C is a key on the screen, and sudo's own business at its prompt.
        before = signal.signal(signal.SIGINT, signal.SIG_IGN)
        try:
            with self.open(binary) as process:
                for line in self._from:
                    self.hear(json.loads(line))
                self._released.set()
            if self.result is None:
                print(f"The setup screen ended unexpectedly (status {process.returncode}).", file=sys.stderr)
                if self._worker is not None:
                    print("The installation goes on; waiting for it to finish.", file=sys.stderr)
                    self._worker.join()
        finally:
            signal.signal(signal.SIGINT, before)
        return self.result

    # -- after the screen -----------------------------------------------------------------

    def report(self) -> int:
        """What the terminal keeps once the screen is gone; the exit status."""
        outcome = self.outcome
        if outcome is None and not self.error:
            print("Stopped; nothing was changed.")
            return 1
        if self.error or outcome is None:
            print(f"pcbridge setup stopped: {self.error}")
            print("Run `pcbridge setup` again; `pcbridge doctor` shows what is missing.")
            return 1
        names = [connectlib.NAMES.get(c, c) for c, st, _ in outcome.clients if st == "ok"]
        state = "ready" if outcome.ready else "installed, but the readiness check failed"
        print(f"pcbridge {__version__} setup: {state}"
              + (f" ({outcome.tools} tools)" if outcome.ready else f" ({outcome.tools})"))
        if names:
            print("Connected: " + ", ".join(names))
        if self.path_result:
            print(f"PATH: {self.path_result}; open a new terminal for it to apply")
        if outcome.rollback:
            print(f"Backups and undo instructions: {outcome.rollback}")
        if outcome.notes:
            print("Still to do by hand:")
            for n in outcome.notes:
                print(f"  {n}")
        print("Type `pcbridge` to check and change things.")
        return 0 if outcome.ready else 1


def run_screen(args: Any, binary: Path) -> int:
    """`pcbridge setup` on a terminal: the screen, then a short summary."""
    inst.say(f"pcbridge {__version__} setup ({inst.install_kind()} install): detecting this computer…")
    ctx = setupflow.prepare(args)
    try:
        from .logo import query_terminal_background

        background = query_terminal_background()
    except ImportError:         # no Textual: the stars fade into a fixed dark gray
        background = None
    screen = SetupScreen(ctx, background=background)
    result = screen.run(binary)
    code = screen.report()
    if result == OPEN and screen.outcome is not None:
        from . import run as run_ui

        run_ui([])
    return code


__all__ = ["SetupScreen", "run_screen", "ui_binary"]
