from types import SimpleNamespace

from .._rust import call, seam
from ._parts import GATE, fake


def terminal_argv(command):
    return call("tray.in_terminal", command)


@seam("tray.tell")
def _notify(text):
    raise NotImplementedError


@seam("tray.open")
def open_ui():
    raise NotImplementedError


def act(word, runtime):
    call("tray.act", word, fake(GATE, getattr(runtime, "gate", SimpleNamespace())))
