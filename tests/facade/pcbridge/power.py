import shutil
import subprocess
import time
from dataclasses import dataclass
from unittest import mock

from ._rust import asked, call

_FACTS = call("power.facts")
RETRY_S, CONFIRM_AFTER_S = _FACTS["retry_s"], _FACTS["confirm_after_s"]


@dataclass(frozen=True)
class Method:
    name: str
    what: str
    argv: tuple[str, ...]
    unconfirmed: bool = False


def _method(raw):
    return Method(**{**raw, "argv": tuple(raw["argv"])})


def method_for(desktop, which=None, skip=()):
    installed = None if which is None else asked(lambda name: bool(which(name)))
    return _method(call("power.method_for", desktop, installed, sorted(skip)))


def probe(desktop):
    return tuple(call("power.probe", desktop))


class KeepAwake:
    """Rust starts and holds the process. A test's `popen` only says which one."""

    def __init__(self, *, desktop, which=shutil.which, popen=subprocess.Popen, clock=time.monotonic,
                 settle_s=0.5, confirm=lambda method: True):
        def argv(words):
            with mock.patch.object(subprocess, "Popen", lambda real, **_: list(real)):
                return words if popen is subprocess.Popen else popen(words)

        self._number = call("KeepAwake.new", {
            "desktop": asked(desktop), "installed": asked(lambda name: bool(which(name))), "argv": asked(argv),
            "now": asked(clock), "confirmed": asked(lambda raw: confirm(_method(raw)))})

    def update(self, enabled, jobs_running):
        call("KeepAwake.update", self._number, [enabled, jobs_running])

    def held(self):
        return call("KeepAwake.held", self._number, [])

    def status(self):
        return call("KeepAwake.status", self._number, [])

    def close(self):
        call("KeepAwake.close", self._number)
