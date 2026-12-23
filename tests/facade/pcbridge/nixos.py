import os
from pathlib import Path

from ._rust import call, path as _path, seam, seam_value

_FACTS = call("nixos.facts")
UINPUT_SNIPPET, MERGE_NOTE = _FACTS["snippet"], _FACTS["merge_note"]
CONFIGURATION = "/etc/nixos/configuration.nix"
UINPUT_RULE = Path("/etc/udev/rules.d/60-pcbridge-uinput.rules")
UINPUT_MODULE = Path("/sys/module/uinput")


class ConfigError(Exception):
    pass


@seam("nixos.profile")
def profile():
    return _path(call("nixos.profile"))


@seam("nixos.nix_file")
def nix_file():
    return _path(call("nixos.nix_file"))


def profile_argv(path, ocr_languages):
    return call("nixos.profile_argv", path, ocr_languages)


@seam("nixos.installed_languages")
def installed_ocr_languages():
    return call("nixos.installed_languages")


def ocr_languages(extra=()):
    return call("nixos.languages", list(extra))


def install_argv(names):
    return call("nixos.install_argv", list(names))


def system_packages_hint(attrs):
    return call("nixos.system_packages_hint", list(attrs))


def with_uinput(text):
    return call("nixos.with_uinput", text, error=ConfigError)


def built_from():
    return _path(call("nixos.built_from", error=ConfigError))


def planned_uinput():
    path, old, new = call("nixos.planned_uinput", error=ConfigError)
    return Path(path), old, new


@seam("nixos.uinput_state", result=list)
def uinput_state():
    return tuple(call("nixos.uinput_state"))


def uinput_hint():
    return call("nixos.uinput_hint")


for _name, _attribute in (("configuration", "CONFIGURATION"), ("rule", "UINPUT_RULE"), ("module", "UINPUT_MODULE")):
    seam_value(f"nixos.{_name}", __name__, _attribute)
