"""NixOS: pcbridge installed through Nix, and what only configuration.nix can do.

On NixOS install.sh builds the release's pcbridge-vX.Y.Z.nix into a Nix
profile of its own (`profile()`) and keeps that file as `nix_file()` for a
later rebuild (another OCR language, `pcbridge upgrade`). The launchers and
the user units point into the profile, whose path stays the same across
upgrades. Nothing goes into /usr, and nix-ld is not needed: the package
patches the prebuilt code for this nixpkgs (packaging/nix/package.nix).

/dev/uinput, the one system-level part, can only come from
configuration.nix. `add_uinput()` puts it there after a yes (setup, `doctor
--fix`): a backup in pcbridge's own folder, one module in `imports`, then
`nixos-rebuild switch`. Where it cannot, `UINPUT_SNIPPET` is shown for a
person to add. `uinput_state()` checks the result either way.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING

from . import paths as pathslib

if TYPE_CHECKING:
    from .cli.install import Backup

CONFIGURATION = "/etc/nixos/configuration.nix"
UINPUT = Path("/dev/uinput")
# NixOS links every rule of services.udev.packages here on a switch.
UINPUT_RULE = Path("/etc/udev/rules.d/60-pcbridge-uinput.rules")
UINPUT_MODULE = Path("/sys/module/uinput")

# The same rule as the .deb and the Arch package: `uaccess` gives the user at
# the seat access at once, without a group or a new login (measured in the
# NixOS VM; docs/dev/measured-facts.md).
UINPUT_SNIPPET = """\
# pcbridge: /dev/uinput for the virtual keyboard and pointer
boot.kernelModules = [ "uinput" ];
services.udev.packages = [
  (pkgs.writeTextDir "lib/udev/rules.d/60-pcbridge-uinput.rules"
    ''KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"'')
];"""
# Nix refuses one attribute defined twice in the same set (measured with
# users.users.<name>.extraGroups in the installer's configuration.nix).
MERGE_NOTE = ("If configuration.nix already sets boot.kernelModules or services.udev.packages, "
              "add these values to that list instead: Nix refuses the same option twice in one file.")

# The same as a module of its own in `imports`: Nix merges the lists of two
# modules, so it fits a file that already sets either option.
UINPUT_MODULE_LINES = """\
# Added by pcbridge: /dev/uinput for its virtual keyboard and pointer
({ pkgs, ... }: {
  boot.kernelModules = [ "uinput" ];
  services.udev.packages = [
    (pkgs.writeTextDir "lib/udev/rules.d/60-pcbridge-uinput.rules"
      ''KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"'')
  ];
})""".splitlines()
# As root, in one go: a rebuild can outlast sudo's memory of the password, and
# the old file must come back when the rule did not arrive. A switch that did
# activate (some unit failed to start) keeps the new one. A module that was
# loaded before gets the rule from the trigger. Ctrl+C ends the rebuild, not this.
# Nothing happens when the file changed while sudo waited for the password.
REBUILD = ('trap : INT TERM HUP; cmp -s -- "$2" "$3" || exit 1; '
           'cp -- "$1" "$2" && nixos-rebuild switch; code=$?; '
           'if [ -e "$4" ]; then udevadm trigger --settle --name-match=uinput; else cp -- "$3" "$2"; fi; '
           'exit $code')


class ConfigError(Exception):
    """configuration.nix is left to the person; the text says why."""


def profile() -> Path:
    return pathslib.data_home() / "nix" / "profile"


def nix_file() -> Path:
    """The pinned pcbridge-vX.Y.Z.nix the profile was built from."""
    return pathslib.data_home() / "nix" / "pcbridge.nix"


def profile_argv(path: Path, ocr_languages: str) -> list[str]:
    """Build `path` into pcbridge's profile, replacing what is there."""
    return ["nix-env", "-p", str(profile()), "-f", str(path), "-i",
            "--argstr", "ocrLanguages", ocr_languages]


def installed_ocr_languages() -> list[str]:
    """The languages of the tesseract on PATH (the package's own one), without osd."""
    if not shutil.which("tesseract"):
        return []
    try:
        res = subprocess.run(["tesseract", "--list-langs"], capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return []
    # The first line is "List of available languages in ...".
    return [w.strip() for w in res.stdout.splitlines()[1:] if w.strip() and w.strip() != "osd"]


def ocr_languages(extra: list[str] | tuple[str, ...] = ()) -> str:
    """The languages a rebuild keeps, plus `extra`: "eng+tur", English first."""
    return "+".join(dict.fromkeys(["eng", *installed_ocr_languages(), *extra]))


def install_argv(names: list[str]) -> list[str] | None:
    """The rebuild that adds these tesseract languages ("tesseract-tur"), or None.

    Only the Nix install has a profile to rebuild, and only OCR languages are
    left to add there: everything else comes with the package.
    """
    from .cli import install as inst

    if (not names or any(not n.startswith("tesseract-") for n in names)
            or inst.install_kind() != "nix" or not nix_file().is_file()):
        return None
    return profile_argv(nix_file(), ocr_languages([n.removeprefix("tesseract-") for n in names]))


def system_packages_hint(attrs: list[str]) -> str:
    """configuration.nix lines for nixpkgs attributes, for a pcbridge not built by Nix."""
    langs = [a.removeprefix("tesseract-") for a in attrs if a.startswith("tesseract-")]
    items = [a for a in attrs if not a.startswith("tesseract-")]
    if langs:
        items.append("(tesseract.override { enableLanguages = [ "
                     + " ".join(f'"{lang}"' for lang in dict.fromkeys(["eng", *langs])) + " ]; })")
    return (f"add to {CONFIGURATION}: environment.systemPackages = with pkgs; [ "
            + " ".join(items) + " ]; then run: sudo nixos-rebuild switch")


_IDENT = re.compile(r"[A-Za-z_][\w'-]*")
_OPEN, _CLOSE = "([{", ")]}"


def _tokens(text: str) -> list[tuple[str, int, int]]:
    """(token, where, how deep in brackets), without comments; a string is
    one `"` token. Raises ConfigError when a bracket or a string stays open."""
    out: list[tuple[str, int, int]] = []

    def string(i: int) -> int:
        """Past the string that starts at `i`."""
        quote = "''" if text.startswith("''", i) else '"'
        i += len(quote)
        while i < len(text):
            if quote == '"' and text[i] == "\\":
                i += 2
            elif quote == "''" and text.startswith(("'''", "''$"), i):
                i += 3
            elif quote == "''" and text.startswith("''\\", i):
                i += 4
            elif text.startswith(quote, i):
                return i + len(quote)
            elif text.startswith("${", i):
                i = code(i + 2, None)
            elif text.startswith("$$", i):
                i += 2
            else:
                i += 1
        raise ConfigError("a string in it never ends")

    def code(i: int, found: list[tuple[str, int, int]] | None) -> int:
        """Reads Nix code; inside `${` (found is None) up to its `}`."""
        depth = 0
        while i < len(text):
            c = text[i]
            if c.isspace():
                i += 1
            elif c == "#":
                end = text.find("\n", i)
                i = len(text) if end < 0 else end
            elif text.startswith("/*", i):
                end = text.find("*/", i + 2)
                if end < 0:
                    raise ConfigError("a comment in it never ends")
                i = end + 2
            elif c == '"' or text.startswith("''", i):
                if found is not None:
                    found.append(('"', i, depth))
                i = string(i)
            elif m := _IDENT.match(text, i):
                if found is not None:
                    found.append((m[0], i, depth))
                i = m.end()
            else:
                if c in _CLOSE:
                    depth -= 1
                    if depth < 0:
                        if found is None:
                            return i + 1
                        raise ConfigError("its brackets do not match")
                if found is not None:
                    found.append((c, i, depth))
                depth += c in _OPEN
                i += 1
        if depth or found is None:
            raise ConfigError("its brackets do not match")
        return i

    code(0, out)
    return out


def with_uinput(text: str) -> str:
    """This configuration.nix with pcbridge's module in its `imports`.

    The same text when the rule is in it already. Raises ConfigError when it
    is not a file of the usual shape: one `{ ... }` of settings at the end,
    whose `imports`, if there is one, is a plain list.
    """
    tokens = _tokens(text)
    for token, at, _ in tokens:
        if token == '"' and text.startswith("lib/udev/rules.d/60-pcbridge-uinput.rules", at + 1):
            return text
    opened = [i for i, (token, _, depth) in enumerate(tokens) if token == "{" and depth == 0]
    if not opened or tokens[-1][0] != "}":
        raise ConfigError("it does not end with a { ... } of settings")
    body = opened[-1]
    before = [t for t, _, _ in tokens[:body]]
    if before and before[-1] == "rec":
        before.pop()
    if before and before[-1] not in (":", "in", ";"):
        raise ConfigError("its settings are part of a larger expression")
    newline = "\r\n" if "\r\n" in text else "\n"

    def line_indent(at: int) -> str:
        start = text.rfind("\n", 0, at) + 1
        return text[start:at][:len(text[start:at]) - len(text[start:at].lstrip())]

    def block(indent: str) -> str:
        return "".join(indent + line + newline for line in UINPUT_MODULE_LINES)

    for i in range(body + 1, len(tokens)):
        token, _, depth = tokens[i]
        if token != "imports" or depth != 1 or tokens[i - 1][0] not in ("{", ";"):
            continue
        if [t for t, _, _ in tokens[i + 1:i + 3]] != ["=", "["]:
            raise ConfigError("its imports is not a plain list")
        end = next(at for t, at, d in tokens[i + 3:] if t == "]" and d == 1)
        head = text[:end].rstrip(" \t")
        indent = line_indent(end)
        if head.endswith("\n"):            # the ] stands on a line of its own
            return head + block(indent + "  ") + text[len(head):]
        return head + newline + block(indent + "  ") + indent + text[end:]
    at = tokens[body][1] + 1
    return (text[:at] + newline + "  imports = [" + newline + block("    ") + "  ];" + newline
            + text[at:].removeprefix(newline))


def built_from() -> Path:
    """The file `nixos-rebuild switch` builds this system from.

    Raises ConfigError where that is not the usual file. A system built from
    a flake somewhere else often still has the installer's configuration.nix:
    a switch would replace the whole system with it.
    """
    path = Path(CONFIGURATION)
    if not path.is_file():
        raise ConfigError(f"there is no {CONFIGURATION}")
    version = _output(["nixos-version"])
    # A channel's version is 26.05.<commits>.<rev> (26.11pre<commits>.<rev>). A
    # flake has the date there, and pinned sources say `pre-git`.
    channel = re.match(r"\d\d\.\d\d(\.|pre|beta)\d{1,7}\.[0-9a-f]+\b", version)
    if not channel and not (path.parent / "flake.nix").is_file():
        raise ConfigError(f"this system does not seem to be built from {CONFIGURATION} "
                          f"(its version is {version.split()[0] if version else 'unknown'})")
    used = os.environ.get("NIXOS_CONFIG") or _output(["nix-instantiate", "--find-file", "nixos-config"])
    if used and Path(used).resolve() != path.resolve():
        raise ConfigError(f"this system is built from {used}")
    if str(path.resolve()).startswith("/nix/store/"):
        raise ConfigError("it is a link into the Nix store")
    return path.resolve()


def _output(argv: list[str]) -> str:
    try:
        return subprocess.run(argv, capture_output=True, text=True, timeout=30).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return ""


def planned_uinput() -> tuple[Path, str, str]:
    """(configuration.nix, its text, the text with pcbridge's module).

    Raises ConfigError, with the reason, where a person has to do it.
    """
    if UINPUT_RULE.exists():
        raise ConfigError(uinput_state()[1])
    path = built_from()
    try:
        with open(path, encoding="utf-8", newline="") as fh:
            old = fh.read()
    except (OSError, UnicodeDecodeError) as exc:
        raise ConfigError(f"it cannot be read: {exc}") from None
    return path, old, with_uinput(old)


def add_uinput(backup: Backup) -> tuple[bool, str]:
    """Add the module to configuration.nix and rebuild: (it works now, the result).

    The old file is saved in `backup` first, in pcbridge's own folder and
    never in /etc/nixos, and it comes back when the rebuild fails.
    """
    from .cli import plan as planlib

    try:
        path, old, new = planned_uinput()
    except ConfigError as exc:
        return False, f"{CONFIGURATION} was not changed: {exc}"
    with tempfile.TemporaryDirectory(prefix="pcbridge-nixos-") as tmp:      # 0700
        changed = Path(tmp) / "configuration.nix"
        with open(changed, "w", encoding="utf-8", newline="") as fh:
            fh.write(new)
        try:
            parsed = subprocess.run(["nix-instantiate", "--parse", str(changed)], capture_output=True,
                                    text=True, timeout=60)
        except (OSError, subprocess.SubprocessError) as exc:
            return False, f"{CONFIGURATION} was not changed: {exc}"
        if parsed.returncode:
            why = next((ln.strip() for ln in parsed.stderr.splitlines() if ln.strip()), "")
            return False, f"{CONFIGURATION} was not changed: Nix cannot read the result. {why}".rstrip()
        saved = backup.save(path)
        done = planlib.run_sudo(["sudo", "sh", "-c", REBUILD, "sh", str(changed), str(path), str(saved),
                                 str(UINPUT_RULE)])
    with open(path, encoding="utf-8", newline="") as fh:
        now = fh.read()
    if new != old and now == new:
        backup.entries[-1] = ("nixos", *backup.entries[-1][1:])
    else:                           # nothing to undo
        backup.entries.pop()
        if now == old != new:
            return False, f"the change did not take effect; {CONFIGURATION} is as it was"
        if now != old:
            return False, f"{CONFIGURATION} changed in the meantime, so pcbridge left it alone; try again"
    ok, why = uinput_state()
    return ok, why if ok or done else f"the rebuild reported a problem: {why}"


def uinput_hint() -> str:
    """How to get /dev/uinput here, as one line for doctor's `fix:`."""
    body = " ".join(line.strip() for line in UINPUT_SNIPPET.splitlines() if not line.startswith("#"))
    return (f"pcbridge doctor --fix  (adds it to {CONFIGURATION} after a backup, and rebuilds); by hand: "
            f"add {body} then run: sudo nixos-rebuild switch")


def uinput_state() -> tuple[bool, str]:
    """(/dev/uinput is usable, what is still missing) after `nixos-rebuild switch`."""
    if os.access(UINPUT, os.R_OK | os.W_OK):
        return True, "/dev/uinput is writable by this user"
    if not UINPUT_RULE.exists():
        return False, (f"the udev rule is not active yet: add the lines to {CONFIGURATION}, "
                       "then run sudo nixos-rebuild switch")
    if not UINPUT_MODULE.exists():
        return False, "the rule is active but the uinput module is not loaded: run sudo modprobe uinput, or reboot"
    return False, ("the rule is active but /dev/uinput is still not writable: "
                   "log out and in again, so the seat gives this session access")


__all__ = ["CONFIGURATION", "MERGE_NOTE", "UINPUT_SNIPPET", "ConfigError", "add_uinput", "install_argv",
           "installed_ocr_languages",
           "nix_file", "ocr_languages", "planned_uinput", "profile", "profile_argv", "system_packages_hint",
           "uinput_hint", "uinput_state", "with_uinput"]
