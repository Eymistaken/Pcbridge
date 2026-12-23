"""`pcbridge doctor [--fix] [--json]`: is this machine ready, and if not, why.

Each check has a status (ok, warn, fail, info), a one-line detail, and, when
something is wrong, what to do about it. `--fix` repairs only what is safe to
repair unattended: file modes, the user units, a stale socket file, client
registrations. Anything that needs root is printed as the exact command.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import stat
import subprocess
import sys
import time
from dataclasses import asdict, dataclass
from pathlib import Path

from .. import oscompat
from .. import __version__
from .. import paths as pathslib
from .. import distro as distrolib
from . import connect as connectlib
from . import install as inst


@dataclass
class Check:
    group: str
    name: str
    status: str  # ok | warn | fail | info
    detail: str
    fix: str = ""
    fixed: bool = False
    fixable: bool = False   # `--fix` (or `fix_only`) repairs it unattended


# Job records are never deleted by pcbridge; doctor warns above this size.
JOBS_WARN_BYTES = 1_000_000_000


def _plaintext_leftovers(cfg) -> list[Path]:
    """Backups and older copies that still hold a plaintext secret or token.

    Config backups next to the file (`config.toml.backup-*`, and the
    `config.toml.yedek-*` of 1.x) made before secrets were hashed, the legacy
    repository config once another file is in use and its own backups, and
    copies of oauth.db in the state directory.
    """
    from .. import hashing
    from ..auth import plaintext_token_rows

    found: list[Path] = []
    candidates: list[Path] = []
    if cfg.source_path:
        src = Path(cfg.source_path)
        candidates += [p for p in sorted(src.parent.glob(src.name + ".*"))
                       if not p.name.endswith(".tmp")]
        legacy = pathslib.LEGACY_REPO_CONFIG
        if legacy.exists() and legacy.resolve() != src.resolve():
            candidates.append(legacy)
            candidates += sorted(legacy.parent.glob(legacy.name + ".*"))
    for p in dict.fromkeys(candidates):
        if not p.is_file():
            continue
        try:
            if hashing.plaintext_keys(p.read_text(encoding="utf-8")):
                found.append(p)
        except OSError:
            pass
    db = Path(cfg.db_path)
    for p in sorted(db.parent.glob(db.name + "*")):
        if p == db or p.name.endswith(("-wal", "-shm", "-journal")) or not p.is_file():
            continue
        if plaintext_token_rows(p):
            found.append(p)
    return found


class Doctor:
    def __init__(self, fix: bool = False, only: set[tuple[str, str]] | None = None) -> None:
        """`only` limits `fix` to these (group, name) checks: the terminal UI's
        "Fix this check" repairs one and checks everything again."""
        self.fix = fix
        self.only = only
        self.checks: list[Check] = []
        self.backup = inst.Backup()
        self.cfg = None

    def fixing(self, c: Check) -> bool:
        """Marks `c` as one --fix can repair; True when this run repairs it."""
        c.fixable = True
        return self.fix and (self.only is None or (c.group, c.name) in self.only)

    def add(self, group: str, name: str, status: str, detail: str, fix: str = "") -> Check:
        c = Check(group, name, status, detail, fix)
        self.checks.append(c)
        return c

    # -- groups -------------------------------------------------------------
    def install(self) -> None:
        g = "install"
        kind = inst.install_kind()
        self.add(g, "version", "info", f"pcbridge {__version__} ({kind} install, Python {sys.version.split()[0]}, {sys.prefix})")
        launcher = inst.launcher_path()
        if launcher.exists():
            self.add(g, "launcher", "ok", str(launcher))
        else:
            c = self.add(g, "launcher", "fail", f"{launcher} is missing", "pcbridge setup")
            if self.fixing(c):
                inst.install_launchers(self.backup)
                c.fixed = launcher.exists()
        on_path = shutil.which("pcbridge")
        if on_path and Path(on_path).resolve() != launcher.resolve():
            self.add(g, "PATH", "warn", f"`pcbridge` on PATH is {on_path}, not {launcher}",
                     "remove the other pcbridge from PATH or put ~/.local/bin first")

    def config(self) -> None:
        g = "config"
        from ..config import load_config

        try:
            self.cfg = load_config()
        except SystemExit as exc:
            self.add(g, "config file", "fail", str(exc), "pcbridge setup")
            return
        cfg = self.cfg
        kind = {"xdg": "ok", "env": "ok", "explicit": "ok", "legacy": "warn"}.get(cfg.source_kind, "info")
        self.add(g, "config file", kind, f"{cfg.source_path} ({cfg.source_kind}, config_version {cfg.config_version})",
                 "pcbridge setup  (moves it to ~/.config/pcbridge)" if kind == "warn" else "")
        for w in cfg.warnings:
            if "readable by other users" in w or "in plaintext" in w:
                continue
            self.add(g, "config warning", "warn", w)
        self.stored_secrets(g, cfg)
        for path in (cfg.source_path, cfg.db_path):
            if path is None or not Path(path).exists():
                continue
            problem = oscompat.private_problem(path)
            if problem is not None:
                c = self.add(g, f"mode of {Path(path).name}", "fail", f"{path} is {problem}; it holds secrets",
                             f"chmod 600 {path}")
                if self.fixing(c):
                    oscompat.restrict_path(path)
                    c.fixed = True
            else:
                self.add(g, f"mode of {Path(path).name}", "ok", f"{stat.S_IMODE(Path(path).stat().st_mode):o}")
        if "DEGISTIR" in cfg.public_url or "CHANGE" in cfg.public_url:
            self.add(g, "public_url", "warn", "public_url is still the example value; remote access will not work",
                     f"edit {cfg.source_path}")
        self.add(g, "desktop control", "info",
                 "enabled" if cfg.desktop.enabled else "disabled ([desktop] enabled = false): desktop tools refuse")

    def stored_secrets(self, g: str, cfg) -> None:
        """The password and tokens are stored as hashes; say which files still hold one."""
        from .. import hashing
        from ..auth import plaintext_token_rows

        path = Path(cfg.source_path) if cfg.source_path else None
        plain = hashing.plaintext_keys(path.read_text(encoding="utf-8")) if path and path.exists() else []
        if plain:
            c = self.add(g, "stored secrets", "fail",
                         f"{path} holds {' and '.join('auth.' + k for k in plain)} in plaintext",
                         "pcbridge doctor --fix  (the daemon also does it when it starts)")
            if self.fixing(c):
                c.fixed = bool(hashing.harden_file(path))
        else:
            self.add(g, "stored secrets", "ok", "the password and static token are stored as hashes")
        rows = plaintext_token_rows(cfg.db_path)
        if rows:
            self.add(g, "stored tokens", "warn",
                     f"{cfg.db_path} holds {rows} token(s) in plaintext from an older pcbridge",
                     "pcbridge update  (the new daemon hashes them when it starts)")
        leftovers = _plaintext_leftovers(cfg)
        if leftovers:
            self.add(g, "old copies", "warn",
                     "these files still hold a plaintext password or token: "
                     + ", ".join(str(p) for p in leftovers),
                     "read them, then: gio trash " + " ".join(shlex.quote(str(p)) for p in leftovers))

    def daemon(self) -> None:
        g = "daemon"
        if inst.units_managed_by_package():
            self.add(g, "units", "info", "provided by the package in /usr/lib/systemd/user")
        else:
            for name in inst.UNIT_NAMES:
                path = inst.USER_UNIT_DIR / name
                want = inst.render_unit(name)
                if not path.exists():
                    c = self.add(g, name, "fail", "not installed", "pcbridge setup")
                elif path.read_text(encoding="utf-8") != want:
                    c = self.add(g, name, "warn", f"{path} differs from this version's unit", "pcbridge doctor --fix")
                else:
                    c = self.add(g, name, "ok", str(path))
                    continue
                if self.fixing(c):
                    inst.install_units(self.backup)
                    c.fixed = path.exists() and path.read_text(encoding="utf-8") == want
        for name in inst.UNIT_NAMES:
            enabled = inst.systemctl("is-enabled", name).stdout.strip()
            active = inst.systemctl("is-active", name).stdout.strip()
            status = "ok" if enabled == "enabled" else "warn"
            c = self.add(g, f"{name} state", status, f"{enabled}, {active}",
                         "" if status == "ok" else f"systemctl --user enable --now {name}")
        env = inst.systemctl("show", "-p", "Environment", "pcbridge.service").stdout
        if "ANTHROPIC_MODEL" in env or "CLAUDE_CODE_EFFORT_LEVEL" in env:
            self.add(g, "unit environment", "fail",
                     "pcbridge.service sets ANTHROPIC_MODEL or CLAUDE_CODE_EFFORT_LEVEL; jobs inherit it and --effort stops working",
                     "remove those Environment= lines, then systemctl --user daemon-reload")
        try:
            sock = pathslib.socket_path()
        except pathslib.RuntimeDirError as exc:
            self.add(g, "socket", "fail", str(exc), "log in to a normal desktop session")
            return
        reply = handshake(sock)
        if isinstance(reply, dict):
            v = reply.get("version", "?")
            status = "ok" if v == __version__ else "warn"
            self.add(g, "socket", status, f"{sock}: daemon {v}, pid {reply.get('pid')}",
                     "" if status == "ok" else "the daemon restarts itself when idle; or: pcbridge update")
        elif sock.exists() and not inst.socket_active():
            c = self.add(g, "socket", "fail", f"{sock} exists but nothing listens (stale)", "pcbridge doctor --fix")
            if self.fixing(c):
                sock.unlink(missing_ok=True)  # a dead socket inode, not user data
                c.fixed = not sock.exists()
        else:
            self.add(g, "socket", "warn", f"no daemon answers on {sock} ({reply}); clients fall back to in-process",
                     "systemctl --user start pcbridge.socket")
        if self.cfg is not None:
            url = f"http://{self.cfg.host}:{self.cfg.port}/healthz"
            try:
                import urllib.request

                with urllib.request.urlopen(url, timeout=3) as r:
                    ok = json.loads(r.read()).get("ok")
                self.add(g, "http", "ok" if ok else "warn", url)
            except OSError as exc:
                self.add(g, "http", "warn", f"{url}: {exc}", "systemctl --user start pcbridge.service")

    def power(self) -> None:
        g = "power"
        if self.cfg is None:
            return
        if not self.cfg.keep_awake:
            self.add(g, "keep awake", "info",
                     "off ([power] keep_awake = false): the machine may suspend on idle during jobs")
            return
        from .. import power as powerlib
        from .ops import describe_keep_awake, keep_awake_state

        works, detail = powerlib.probe()
        self.add(g, "keep awake", "ok" if works else "fail",
                 f"on; this desktop takes a {detail}" if works else f"on, but {detail}",
                 "" if works else "install polkit (logind) or the desktop's session tools, "
                                  "or turn it off: pcbridge keep-awake off")
        fine, text = describe_keep_awake(keep_awake_state(self.cfg))
        if not fine:
            self.add(g, "keep awake now", "warn", text)

    def clients(self) -> None:
        g = "clients"
        want = inst.client_command()
        for client in connectlib.CLIENTS:
            reg = connectlib.current(client)
            if not reg.present:
                if connectlib.client_available(client):
                    c = self.add(g, client, "warn", "not registered", f"pcbridge connect --client {client}")
                else:
                    self.add(g, client, "info", "client not installed")
                    continue
            elif reg.command == want:
                self.add(g, client, "ok", shlex.join(reg.command) + (f" ({reg.note})" if reg.note else ""))
                continue
            elif reg.command[1:] == ["-m", "pcbridge.server", "--stdio"]:
                c = self.add(g, client, "warn", f"pre-2.0 command {shlex.join(reg.command)} (still works through the relay)",
                             f"pcbridge connect --client {client}")
            else:
                c = self.add(g, client, "warn", f"runs {shlex.join(reg.command)}", f"pcbridge connect --client {client}")
            if self.fixing(c):
                res = connectlib.connect([client], self.backup)
                c.fixed = res[0][1] == "ok"
        # The optional clients: connected only on request, so "not connected"
        # is information, but an enabled entry running an old command is not.
        for client in connectlib.ALL_CLIENTS:
            if client in connectlib.CLIENTS:
                continue
            st, reg = connectlib.state(client, want)
            if st == connectlib.CONNECTED:
                self.add(g, client, "ok", shlex.join(reg.command) + (f" ({reg.note})" if reg.note else ""))
            elif st == connectlib.OUTDATED:
                c = self.add(g, client, "warn", f"runs {shlex.join(reg.command)}", f"pcbridge connect {client}")
                if self.fixing(c):
                    c.fixed = connectlib.connect([client], self.backup)[0][1] == "ok"
            elif st == connectlib.SWITCHED_OFF:
                self.add(g, client, "info", "switched off; `pcbridge connect " + client + "` turns it on")
            elif st == connectlib.NOT_CONNECTED:
                self.add(g, client, "info", f"not connected (optional): pcbridge connect {client}")

    def readiness(self) -> None:
        g = "readiness"
        t0 = time.monotonic()
        res = probe(inst.client_command())
        ms = (time.monotonic() - t0) * 1000
        if isinstance(res, int):
            from .ops import expected_tools

            want = expected_tools(self.cfg.tools_profile if self.cfg is not None else "full")
            self.add(g, "fresh client", "ok" if res >= want else "fail",
                     f"`{shlex.join(inst.client_command())}` answered tools/list with {res} tools in {ms:.0f} ms")
        else:
            self.add(g, "fresh client", "fail", str(res), "pcbridge logs")

    def agents(self) -> None:
        g = "agents"
        from .. import executables as exelib

        if self.cfg is None:
            return
        for name, spec in self.cfg.agents.items():
            if not spec.enabled:
                self.add(g, name, "info", "disabled")
                continue
            exe = spec.command[0] if spec.command else ""
            found = exelib.find_executable(exe)
            self.add(g, name, "ok" if found else "warn", str(found) if found else f"`{exe}` not found",
                     "" if found else f"install it, or set its full path in [agents.{name}] command")
        for tool, pkg, why in (
            ("tmux", "tmux", "tmux tools"),
            ("script", "script", "agents with pty = true"),
            ("notify-send", "notify-send", "notifications"),
        ):
            have = shutil.which(tool)
            self.add(g, tool, "ok" if have else "warn", have or f"missing ({why})",
                     "" if have else distrolib.install_command(pkg))

    def desktop(self) -> None:
        from ..desktop.session import GNOME, KDE, HYPRLAND, UNKNOWN, X11_KINDS, desktop_kind
        from ..platforminfo import detect

        g = "desktop"
        found = detect()
        self.add(g, "platform", "info", found.found_line().removeprefix("Found: "))
        if not found.desktop_supported:
            # Its packages would be installed for tools that refuse here anyway.
            self.add(g, "desktop control", "info",
                     f"not available: {found.unsupported_reason()}; the desktop checks are skipped")
            return
        kind = desktop_kind()
        if kind == UNKNOWN:
            kind = found.desktop_kind  # over SSH: the session logind reports
        where = "this process" if found.session_source == "environment" else "logind (this shell is not in the session)"
        self.add(g, "session", "ok", f"{found.session_type} session of {found.desktop}, read from {where}")
        if kind in (KDE, GNOME, *X11_KINDS):
            name = ("KDE Plasma" if kind == KDE else "GNOME Shell" if kind == GNOME
                    else found.desktop)
            self.add(g, name, "ok" if found.desktop_version else "warn",
                     found.desktop_version or "did not report its version")
        if kind in X11_KINDS:
            self.add(g, "security model", "info",
                     "X11: every program of this session can read the screen and send input; "
                     "pcbridge's grant, frame and kill switch are the only protection "
                     "(docs/security.md)")
        dev = Path("/dev/uinput")
        if not dev.exists():
            self.add(g, "/dev/uinput", "fail", "missing (uinput module not loaded)", udev_hint())
        elif os.access(dev, os.R_OK | os.W_OK):
            self.add(g, "/dev/uinput", "ok", "writable by this user")
        else:
            self.add(g, "/dev/uinput", "fail", "not writable by this user", udev_hint())
        try:
            __import__("PIL")
            self.add(g, "python Pillow", "ok", "importable")
        except ImportError:
            self.add(g, "python Pillow", "fail", "missing", "pcbridge setup  (reinstalls the [desktop] extra)")
        clipboard = ("xclip", "xclip", "fail") if kind in X11_KINDS else ("wl-copy", "wl-clipboard", "fail")
        for tool, pkg, level in (clipboard, ("tesseract", "tesseract", "warn")):
            have = shutil.which(tool)
            self.add(g, tool, "ok" if have else level, have or "missing",
                     "" if have else distrolib.install_command(pkg))
        from .plan import _has_a11y_bus

        bus = _has_a11y_bus()
        self.add(g, "AT-SPI bus", "ok" if bus else "fail",
                 "org.a11y.Bus is installed (ui_dump reads the tree from it)" if bus
                 else "org.a11y.Bus is not installed: ui_dump, ui_click and window_list cannot work",
                 "" if bus else distrolib.install_command("atspi-bus"))
        if kind == KDE:
            self.plasma(g)
        elif kind == GNOME:
            self.gnome_extension(g)
        elif kind == HYPRLAND:
            from .hyprland import doctor

            doctor(self, g)
        elif kind in X11_KINDS:
            self.x11(g, kind)
        if self.cfg is not None:
            try:
                from ..desktop import monitors

                mons = monitors.list_monitors(use_cache=False)
                w, h = monitors.canvas_size(mons)
                self.add(g, "monitors", "ok" if mons else "warn", f"{len(mons)} monitor(s), canvas {w}x{h}")
            except Exception as exc:  # noqa: BLE001
                self.add(g, "monitors", "warn", f"monitor table unreadable: {exc}"[:200])

    def x11(self, g: str, kind: str) -> None:
        """Cinnamon and Xfce: the helper's libraries, the idle watcher, the kill switch."""
        from ..desktop import idlewatch
        from ..desktop.session import CINNAMON
        from .plan import _has_library

        lib = _has_library("libpipewire-0.3.so.0")
        self.add(g, "libpipewire", "ok" if lib else "fail",
                 "installed (the native helper links it, though X11 capture does not use it)"
                 if lib else "missing: the native helper does not start without it",
                 "" if lib else distrolib.install_command("libpipewire"))
        idle = idlewatch.read_idle_ms()
        self.add(g, "idle time", "ok" if idle is not None else "warn",
                 f"the idle watcher answers ({idle} ms since the last input)" if idle is not None
                 else "no idle watcher: desktop writes need force=true",
                 "" if idle is not None
                 else "the daemon starts it when [desktop] enabled = true; see pcbridge logs")
        if kind == CINNAMON:
            target = inst.applet_target()
            system = inst.SYSTEM_APPLETS_DIR / inst.assetslib.CINNAMON_APPLET_UUID
            panel = inst.assetslib.CINNAMON_APPLET_UUID in inst.run(
                ["gsettings", "get", "org.cinnamon", "enabled-applets"]).stdout
            present = target.exists() or system.exists()
            self.add(g, "panel applet", "ok" if present and panel else "warn",
                     ("in the panel" if panel else "installed, not in the panel") if present
                     else "not installed (the frame still shows the grant)",
                     "" if present and panel else "pcbridge setup")
        lock = inst.applications_dir() / inst.LOCK_ENTRY
        self.add(g, "lock entry", "ok" if lock.exists() else "info",
                 str(lock) if lock.exists() else "not installed", "" if lock.exists() else "pcbridge setup")

    def plasma(self, g: str) -> None:
        """KDE Plasma's pieces: KWin screenshots, scripting, idle time, a11y."""
        from ..desktop import a11y, idlewatch
        from ..desktop.platforms.linux import kwin

        binary = None
        if self.cfg is not None:
            try:
                from ..native import discover_native_binary

                binary = discover_native_binary(self.cfg.native)
            except Exception:  # noqa: BLE001 — the native group reports it
                binary = None
        entry = kwin.helper_authorized(binary) if binary else None
        self.add(g, "KWin screenshots", "ok" if entry else "fail",
                 f"the native helper is authorized by {entry}" if entry
                 else "the native helper is not authorized (KWin refuses its screenshots)",
                 "" if entry else "pcbridge setup")
        owned = inst.run(["busctl", "--user", "status", "org.kde.KWin"], timeout=5).returncode == 0
        self.add(g, "KWin scripting", "ok" if owned else "fail",
                 "org.kde.KWin answers (window focus and the focused window)" if owned
                 else "org.kde.KWin has no owner: this is not a KWin session")
        # kwin_helper.py loads those scripts from the system python3 with
        # PyGObject, the one Python helper left (ROADMAP: "Move KWin scripting
        # into the native helper").
        from ..desktop.apps import kwin_python

        sysgi = inst.run([kwin_python(), "-c", "import gi; gi.require_version('Gio', '2.0'); "
                          "from gi.repository import Gio"])
        self.add(g, "KWin scripts (system python3-gi)", "ok" if sysgi.returncode == 0 else "fail",
                 "available" if sysgi.returncode == 0 else sysgi.stderr.strip()[-160:],
                 "" if sysgi.returncode == 0 else distrolib.install_command("python3-gi"))
        idle = idlewatch.read_idle_ms()
        self.add(g, "idle time", "ok" if idle is not None else "warn",
                 f"the idle watcher answers ({idle} ms since the last input)" if idle is not None
                 else "no idle watcher: desktop writes need force=true",
                 "" if idle is not None
                 else "the daemon starts it when [desktop] enabled = true; see pcbridge logs")
        state = a11y.is_enabled()
        self.add(g, "Qt accessibility", "info",
                 "on" if state else "off (desktop_unlock turns it on for the grant)"
                 if state is False else "unknown (org.a11y.Bus did not answer)")
        lock = inst.applications_dir() / inst.LOCK_ENTRY
        self.add(g, "lock entry", "ok" if lock.exists() else "info",
                 str(lock) if lock.exists() else "not installed", "" if lock.exists() else "pcbridge setup")

    def gnome_extension(self, g: str) -> None:
        ext = inst.extension_target()
        sys_ext = inst.SYSTEM_EXTENSIONS_DIR / inst.assetslib.EXTENSION_UUID
        where = ext if (ext.exists() or ext.is_symlink()) else (sys_ext if sys_ext.exists() else None)
        enabled = inst.assetslib.EXTENSION_UUID in inst.run(
            ["gsettings", "get", "org.gnome.shell", "enabled-extensions"]).stdout
        if where is None:
            self.add(g, "GNOME extension", "warn", "not installed (window focus falls back to GNOME search)", "pcbridge setup")
        else:
            kind = "symlink to " + str(where.resolve()) if where.is_symlink() else str(where)
            self.add(g, "GNOME extension", "ok" if enabled else "warn", f"{kind}; {'enabled' if enabled else 'not enabled'}",
                     "" if enabled else f"gnome-extensions enable {inst.assetslib.EXTENSION_UUID}")
            # What the RUNNING shell loaded: new files only load at the next
            # login. A 1.x extension has no Version property; both work.
            running = inst.run([
                "gdbus", "call", "--session", "--dest", "io.github.eymistaken.Pcbridge.WindowFocus",
                "--object-path", "/io/github/eymistaken/Pcbridge/WindowFocus",
                "--method", "org.freedesktop.DBus.Properties.Get",
                "io.github.eymistaken.Pcbridge.WindowFocus", "Version"], timeout=5)
            m = re.search(r"'([^']*)'", running.stdout) if running.returncode == 0 else None
            if m:
                self.add(g, "extension in this session", "ok", f"version {m.group(1)} (panel indicator on)")
            elif "UnknownProperty" in running.stderr or "No such property" in running.stderr \
                    or "InvalidArgs" in running.stderr:
                self.add(g, "extension in this session", "info",
                         "the 1.x extension is loaded (no panel indicator yet)",
                         "log out and back in to load the new one")
            else:
                self.add(g, "extension in this session", "info", "not running in this session")

    def native(self) -> None:
        g = "native helper"
        if self.cfg is None:
            return
        try:
            from ..native.diagnostics import diagnose

            for f in diagnose(self.cfg):
                line = f.line() if hasattr(f, "line") else str(f)
                level, _, msg = line.partition("\t")
                status = {"ok": "ok", "pass": "ok", "warn": "warn", "fail": "fail"}.get(level, "info")
                self.add(g, "native", status, msg or line)
        except Exception as exc:  # noqa: BLE001
            self.add(g, "native", "warn", f"diagnostics failed: {exc}"[:200])

    def remote(self) -> None:
        g = "remote"
        has_password = bool(self.cfg and self.cfg.has_password)
        if self.cfg:
            from ..hashing import is_password_hash

            stored = "stored as a hash" if is_password_hash(self.cfg.password) else \
                "not hashed yet; see config > stored secrets"
            self.add(g, "password", "ok" if has_password else "info",
                     f"set ({stored})" if has_password
                     else "not set: remote access is off (local clients do not need it)",
                     "" if has_password else "pcbridge set auth.password")
        if not shutil.which("tailscale"):
            self.add(g, "tailscale", "info", "not installed (only needed for remote access)")
            return
        port = self.cfg.port if self.cfg else 8765
        st = inst.run(["tailscale", "funnel", "status"], timeout=10).stdout
        is_open = f":{port}" in st
        self.add(g, "funnel", "info", f"open on port {port}" if is_open else "closed (`pcbridge remote start` opens it)")
        if is_open and self.cfg and not has_password:
            self.add(g, "funnel without password", "warn",
                     "the tunnel is open but no password is set: no remote app can be approved",
                     "pcbridge set auth.password, or pcbridge remote stop")

    def logs(self) -> None:
        g = "logs"
        res = inst.run(["journalctl", "--user", "-u", "pcbridge.service", "--since", "-15min", "-p", "err", "--no-pager", "-q"])
        n = len([l for l in res.stdout.splitlines() if l.strip()])
        self.add(g, "errors (15 min)", "ok" if n == 0 else "warn", f"{n} error line(s) in the journal",
                 "" if n == 0 else "pcbridge logs")
        # The daemon logs to the journal (journald rotates it) and audit.log
        # rotates itself at [limits] audit_max_bytes. Job records are agent
        # transcripts, so pcbridge never deletes them; it says when they grow.
        cfg = getattr(self, "cfg", None)
        if cfg is not None:
            jobs = Path(cfg.state_dir) / "jobs"
            total = count = 0
            for root, _dirs, files in os.walk(jobs):
                for name in files:
                    try:
                        total += (Path(root) / name).stat().st_size
                    except OSError:
                        pass
            count = sum(1 for p in jobs.iterdir() if p.is_dir()) if jobs.is_dir() else 0
            big = total > JOBS_WARN_BYTES
            self.add(g, "job records", "warn" if big else "ok",
                     f"{count} job(s), {total / 1_000_000:.1f} MB in {jobs}",
                     f"move finished jobs you no longer need to the trash: gio trash {jobs}/<job-id>" if big else "")

    def recordings(self) -> None:
        """Where `screen_record` writes: private, within its limits, room on the disk."""
        g = "recordings"
        cfg = getattr(self, "cfg", None)
        if cfg is None:
            return
        from ..desktop import recording as recordinglib

        root = recordinglib.recordings_dir(cfg)
        if not root.exists():
            self.add(g, "recordings", "info", f"none yet ({root} is made by the first one)")
        else:
            mode = root.stat().st_mode & 0o777
            if mode & 0o077:
                c = self.add(g, "privacy", "fail",
                             f"{root} is mode {mode:o}: others can read the recordings",
                             f"chmod 700 {root}")
                if self.fixing(c):
                    root.chmod(0o700)
                    c.fixed = (root.stat().st_mode & 0o077) == 0
            items = recordinglib.list_recordings(cfg)
            used = sum(item.bytes_on_disk for item in items)
            total = recordinglib.mb(cfg.desktop.recording_total_max_mb)
            full = used >= total
            self.add(g, "recordings", "warn" if full else "ok",
                     f"{len(items)} in {root}, {recordinglib.human_bytes(used)} of "
                     f"{recordinglib.human_bytes(total)} (`recording_total_max_mb`); "
                     f"deleted after {cfg.desktop.shot_keep_hours} h",
                     "screen_record refuses new ones: move old recordings to the trash "
                     f"(gio trash {root}/<id>) or raise recording_total_max_mb" if full else "")
        free = recordinglib.free_bytes(cfg)
        floor = recordinglib.mb(cfg.desktop.recording_min_free_mb)
        if free is None:
            self.add(g, "free space", "info", "unknown")
        else:
            low = free <= floor
            self.add(g, "free space", "warn" if low else "ok",
                     f"{recordinglib.human_bytes(free)} free, the floor is "
                     f"{recordinglib.human_bytes(floor)} (`recording_min_free_mb`)",
                     "screen_record refuses new recordings until there is more" if low else "")
        self.export_encoder(g, cfg)

    def export_encoder(self, g: str, cfg: object) -> None:
        """Which H.264 encoder `screen_frames(mode='export')` would use; each is
        tried on a test picture, because a listed one may not work."""
        from ..desktop import export as exportlib

        found = exportlib.detect_every()
        setting = str(getattr(cfg.desktop, "export_encoder", "auto"))
        if found.ffmpeg is None:
            self.add(g, "MP4 export", "warn", "ffmpeg is not installed: recordings cannot be "
                     "exported as MP4 (their frames can still be read)",
                     f"install it: {exportlib.install_hint()}")
            return
        failed = "; ".join(f"{name}: {why}" for name, why in found.failed.items()
                           if why != "not in this ffmpeg")
        works = ", ".join(found.working) or "none"
        if setting != "auto" and setting not in found.working:
            self.add(g, "MP4 export", "warn",
                     f"`export_encoder = \"{setting}\"` does not work here (working: {works})",
                     "set export_encoder to \"auto\" or one that works")
        elif not found.working:
            self.add(g, "MP4 export", "warn",
                     f"{found.ffmpeg} has no working H.264 encoder" + (f" ({failed})" if failed else ""),
                     "install an ffmpeg with libx264: " + exportlib.install_hint())
        else:
            chosen = setting if setting != "auto" else found.chosen
            self.add(g, "MP4 export", "ok",
                     f"{chosen} (working: {works})" + (f"; not working: {failed}" if failed else ""))

    def run_all(self) -> list[Check]:
        for step in (self.install, self.config, self.daemon, self.power, self.clients, self.readiness,
                     self.agents, self.desktop, self.recordings, self.native, self.remote,
                     self.logs):
            try:
                step()
            except Exception as exc:  # noqa: BLE001 - one broken check must not hide the rest
                self.add(step.__name__, "check crashed", "fail", f"{type(exc).__name__}: {exc}"[:200])
        if self.backup.entries:
            self.backup.write_rollback()
        return self.checks


def udev_hint() -> str:
    if distrolib.family() == distrolib.NIXOS:
        from .. import nixos

        return nixos.uinput_hint()
    try:
        rule = inst.assetslib.asset_path("udev/60-pcbridge-uinput.rules")
        mod = inst.assetslib.asset_path("modules-load/pcbridge-uinput.conf")
    except FileNotFoundError:
        return "install the pcbridge udev rule for /dev/uinput"
    return (
        f"sudo install -m 644 {rule} /etc/udev/rules.d/ && sudo install -m 644 {mod} /etc/modules-load.d/ "
        "&& sudo modprobe uinput && sudo udevadm control --reload-rules && sudo udevadm trigger --name-match=uinput"
    )


def handshake(sock: Path, timeout: float = 3.0) -> dict | str:
    from ..relay import connect_socket

    try:
        s = connect_socket(sock, timeout=timeout)
    except (OSError, ValueError) as exc:
        return str(exc) or type(exc).__name__
    s.settimeout(timeout)
    try:
        s.sendall(json.dumps({"pcbridge_relay": {"version": __version__, "protocol": 1, "pid": os.getpid(), "env": {}}}).encode() + b"\n")
        data = b""
        while not data.endswith(b"\n"):
            chunk = s.recv(4096)
            if not chunk:
                break
            data += chunk
        return json.loads(data)["pcbridge_daemon"]
    except (OSError, ValueError, KeyError) as exc:
        return str(exc) or type(exc).__name__
    finally:
        s.close()


def probe(cmd: list[str], timeout: float = 30.0) -> int | str:
    """Spawn a fresh client command; initialize + tools/list. Returns the tool count."""
    try:
        p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    except OSError as exc:
        return f"cannot start {cmd[0]}: {exc}"
    msgs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                                                        "clientInfo": {"name": "pcbridge-doctor", "version": __version__}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
    ]
    # Keep stdin open until the answer arrives: EOF ends the MCP session, and
    # a server may end it before answering what is still queued.
    import threading

    result: list = []

    def read() -> None:
        assert p.stdout is not None
        for line in p.stdout:
            try:
                m = json.loads(line)
            except ValueError:
                continue
            if m.get("id") == 2:
                result.append(len(m.get("result", {}).get("tools", [])))
                return

    reader = threading.Thread(target=read, daemon=True)
    reader.start()
    try:
        assert p.stdin is not None
        p.stdin.write("".join(json.dumps(m) + "\n" for m in msgs).encode())
        p.stdin.flush()
        reader.join(timeout)
    finally:
        try:
            p.stdin.close()
            p.wait(timeout=10)
        except Exception:  # noqa: BLE001
            p.kill()
    if result:
        return result[0]
    return f"no tools/list answer within {timeout:.0f} s"


def main(argv: list[str]) -> int:
    import argparse

    p = argparse.ArgumentParser(prog="pcbridge doctor", description="Check that pcbridge is installed and ready.")
    p.add_argument("--fix", action="store_true",
                   help="Repair what is safe to repair unattended, then offer the missing "
                        "system packages and optional components (asks first; prints every sudo command).")
    p.add_argument("--json", action="store_true", help="Machine-readable output.")
    args = p.parse_args(argv)
    doc = Doctor(fix=args.fix)
    checks = doc.run_all()
    counts = {s: sum(1 for c in checks if c.status == s and not c.fixed) for s in ("ok", "warn", "fail", "info")}
    if args.json:
        print(json.dumps({"version": __version__, "summary": counts, "backup": str(doc.backup.root) if doc.backup.entries else None,
                          "checks": [asdict(c) for c in checks]}, indent=2))
    else:
        group = None
        for c in checks:
            if c.group != group:
                group = c.group
                inst.say(f"\n{group}")
            fn = {"ok": inst.ok, "warn": inst.warn, "fail": inst.fail, "info": inst.ok}[c.status]
            text = f"{c.name}: {c.detail}"
            if c.fixed:
                text += "  [fixed]"
            elif c.fix and c.status in ("warn", "fail"):
                text += f"\n          fix: {c.fix}"
            fn(text)
        inst.say(f"\n{counts['ok']} ok, {counts['warn']} warning(s), {counts['fail']} failure(s)")
        if args.fix:
            offer_missing()
            if any(c.name == "/dev/uinput" and c.status == "fail" for c in checks):
                offer_uinput()
    return 1 if counts["fail"] else 0


def offer_uinput() -> None:
    """On NixOS: add /dev/uinput to configuration.nix, after a yes on a terminal."""
    from .. import nixos
    from . import plan as planlib
    from . import setupflow

    if distrolib.family() != distrolib.NIXOS:
        return
    why_not = setupflow.nixos_config_reason()
    if why_not:
        inst.say(f"\n/dev/uinput: pcbridge cannot set it up itself: {why_not}.")
        return
    inst.say(f"\nThe virtual keyboard and pointer need lines in {nixos.CONFIGURATION}.\n{setupflow.NIXOS_OFFER}")
    if not planlib.interactive():
        inst.say("Not a terminal, so nothing was asked.")
        return
    try:
        answer = planlib._read_tty("Add them now? [Y/n] ").strip().lower()
    except EOFError:
        answer = "n"
    if answer not in ("", "y", "yes"):
        return
    backup = inst.Backup()
    ok, why = nixos.add_uinput(backup)
    (inst.ok if ok else inst.warn)(why)
    if backup.entries:
        inst.say(f"The old file, and how to go back: {backup.write_rollback()}")


def offer_missing() -> bool:
    """What `pcbridge setup` would install and is still missing, offered again.

    Asks only on a terminal; otherwise prints the command. True when nothing
    is left missing.
    """
    from .. import platforminfo
    from . import plan as planlib

    try:
        from .. import settings as settingslib

        profile = settingslib.ConfigEditor(pathslib.config_file()).value("tools.profile")
    except Exception:  # noqa: BLE001 - the config group reports it
        profile = "full"
    plan = planlib.build(platforminfo.detect(), profile_now=profile,
                         recorded_profile=planlib.read_state().get("profile"))
    from . import setupflow

    plan.desktop_on = setupflow.desktop_enabled(pathslib.config_file())
    fetched = not plan.native_fetch
    if plan.native_fetch:
        inst.say("\nThe native helper is missing; the pcbridge release has a prebuilt one "
                 "(checked against its sha256sums.txt, no sudo).")
        if not planlib.interactive():
            inst.say("Not a terminal, so nothing was downloaded; run `pcbridge doctor --fix` "
                     "in a terminal, or `pcbridge setup --yes`.")
        else:
            try:
                answer = planlib._read_tty("Download it now? [Y/n] ").strip().lower()
            except EOFError:
                answer = "n"
            if answer in ("", "y", "yes"):
                fetched, line = planlib.fetch_native()
                (inst.ok if fetched else inst.warn)(line)
    if not plan.chosen_packages():
        return fetched
    inst.say("\nMissing parts (pcbridge setup would install them):")
    planlib.show(plan)
    if not planlib.interactive():
        argv = plan.install_argv()
        inst.say("Not a terminal, so nothing was asked; install them with: "
                 + (shlex.join(argv) if argv else " ".join(plan.chosen_packages())))
        return False
    if not planlib.ask(plan) or not plan.chosen_packages():
        return False
    done, left = planlib.install_packages(plan)
    (inst.ok if done else inst.warn)("installed" if done else f"not installed; run: {left}")
    return done and fetched
