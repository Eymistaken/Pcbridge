import operator
import os
import time  # noqa: F401 - a test may put its own clock here
from pathlib import Path

from .._rust import Seam, _seams, asked, call, seam_value
from ..desktop.errors import DesktopError
from ._parts import CLIPBOARD, fake
from ._time import clock

UINPUT_NODE = "/dev/uinput"
DEFAULT_CLICK_HOLD_MS, MAX_CLICK_HOLD_MS = 60, 1000


class InputError(RuntimeError):
    pass


def click_hold_ms_checked(value):
    try:
        ms = int(value)
    except (TypeError, ValueError):
        raise InputError(f"hold_ms must be a number ({value!r} given)") from None
    try:
        return call("typing.click_hold", ms)
    except DesktopError as exc:
        raise InputError(exc.message) from exc


class InputBackend:
    """The typing, over a keyboard and a clipboard of the test's."""

    def __init__(self, clipboard):
        self.clipboard = clipboard

    def key(self, combo):
        raise NotImplementedError

    def type_text(self, text, raw=False, restore_clipboard=True):
        try:
            return call("typing.type_text", text, raw, restore_clipboard, asked(lambda combo: self.key(combo) and None),
                        fake(CLIPBOARD, self.clipboard))
        except DesktopError as exc:
            if exc.code == "EXECUTION_UNKNOWN" and exc.backend is None:
                raise InputError(exc.message) from exc
            raise


seam_value("input.device", __name__, "UINPUT_NODE")
for _name, _attribute, _ask in (("input.exists", "path.exists", lambda now: bool(now(UINPUT_NODE))),
                                ("input.is_writable", "access", lambda now: bool(now(UINPUT_NODE, os.W_OK)))):
    _seams.append(Seam(_name, "os", _attribute, operator.attrgetter(_attribute)(os), None, None, _ask))
clock(__name__)
_ = Path
