"""NixOS: pcbridge installed through Nix, and what only configuration.nix can do.

On NixOS install.sh builds the release's pcbridge-vX.Y.Z.nix into a Nix
profile of its own (`profile()`) and keeps that file as `nix_file()` for a
later rebuild (another OCR language, `pcbridge upgrade`). The launchers and
the user units point into the profile, whose path stays the same across
upgrades. Nothing goes into /usr, and nix-ld is not needed: the package
patches the prebuilt code for this nixpkgs (packaging/nix/package.nix).

/dev/uinput, the one system-level part, can only come from
configuration.nix: setup and doctor show `UINPUT_SNIPPET`, and
`uinput_state()` checks it after `nixos-rebuild switch`.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

from . import paths as pathslib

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


def uinput_hint() -> str:
    """The snippet as one line, for doctor's `fix:`."""
    body = " ".join(line.strip() for line in UINPUT_SNIPPET.splitlines() if not line.startswith("#"))
    return f"add to {CONFIGURATION}: {body} then run: sudo nixos-rebuild switch"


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


__all__ = ["CONFIGURATION", "MERGE_NOTE", "UINPUT_SNIPPET", "install_argv", "installed_ocr_languages",
           "nix_file", "ocr_languages", "profile", "profile_argv", "system_packages_hint",
           "uinput_hint", "uinput_state"]
