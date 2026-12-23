from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import config as configlib
from . import paths as pathslib
from ._rust import call, path as _path

RESTART_DAEMON, RESTART_CLIENTS, RESTART_NONE = "daemon", "clients", "live"
KINDS = ("bool", "int", "str", "choice", "list", "table")
NOT_EDITABLE = ("config_version", "desktop.keyboard_layout")
BOUNDS = {key: (b["low"], b["high"], b["zero_is_off"], b["unit"]) for key, b in configlib.FACTS["bounds"]}


class SettingsError(Exception):
    pass


@dataclass(frozen=True)
class Setting:
    key: str
    section: str
    name: str
    kind: str
    default: Any
    choices: tuple[str, ...] = ()
    secret: bool = False
    restart: str = RESTART_DAEMON
    help: str = ""

    @property
    def section_title(self):
        return call("settings.section_title", _sent(self))


def _sent(setting):
    return {**vars(setting), "default": "" if setting.default is None else setting.default}


def _setting(raw):
    return Setting(**{**raw, "choices": tuple(raw["choices"])})


def registry(agent_names=()):
    return [_setting(raw) for raw in call("settings.registry", list(agent_names))]


def example_help():
    return call("settings.example_help")


def unit_of(key):
    return call("settings.unit", key)


def describe_bounds(key):
    return call("settings.describe_bounds", key)


def in_bounds(key, value):
    return call("settings.in_bounds", key, value)


def parse_value(setting, text):
    return call("settings.parse_value", _sent(setting), text, error=SettingsError)


def format_value(setting, value):
    return call("settings.format_value", _sent(setting), value)


def restart_advice(level):
    return call("settings.advice", level or RESTART_NONE)


@dataclass
class SaveResult:
    path: Path
    backup: Path | None
    changed: list[str]
    restart: str | None


class ConfigEditor:
    def __init__(self, path=None):
        pathslib.legacy_known()
        self._number, shown = call("Editor.open", path, error=SettingsError)
        self.path, self.agent_names = Path(shown["path"]), shown["agents"]
        self.settings = [_setting(raw) for raw in shown["settings"]]

    def _call(self, name, *args):
        return call(f"Editor.{name}", self._number, list(args), error=SettingsError)

    changed = property(lambda self: self._call("changed"))

    def setting(self, key):
        return _setting(self._call("setting", key))

    def is_set(self, key):
        return self._call("is_set", key)

    def value(self, key):
        return self._call("value", key)

    def default(self, key):
        return self._call("default", key)

    def env_override(self, key):
        return self._call("override_of", key)

    def set(self, key, value):
        self._call("set", key, value)

    def reset(self, key):
        self._call("reset", key)

    def render(self):
        return self._call("render")

    def validate(self, text=None):
        return configlib.from_rust(self._call("check", self.render() if text is None else text))

    def restart_needed(self):
        return self._call("restart_needed")

    def save(self):
        raw = self._call("save")
        return SaveResult(**{**raw, "path": Path(raw["path"]), "backup": _path(raw["backup"])})
