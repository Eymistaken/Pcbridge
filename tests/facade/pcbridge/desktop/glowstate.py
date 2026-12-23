from pathlib import Path

from .._rust import call, seam
from .lease import LeaseToken

STATE_FILE = "glow.json"
MAX_AGE_MS = 1000


def _for_seam(state, token):
    return (Path(state), LeaseToken(**token)), {"binary": Path("/")}


def matches(record, token, *, display, signature, now_ms, x11_display=""):
    try:
        return call("frame.matches", record, token, display, signature, x11_display, now_ms)
    except Exception as exc:  # what is no record at all
        if "bad arguments" in str(exc):
            return False
        raise


def _writer_start_ticks(pid):
    return call("frame.writer_start_ticks", pid)


def covers_outputs(record, table):
    from .monitors import _sent

    whole = {"version": 2, "ready": True, "pid": 1, "writer_start_ticks": 1, "owner_pid": 1, "owner_start_ticks": 1,
             "grant_id": "", "revoke_epoch": 0, "wayland_display": "", "hyprland_instance": "",
             "presented_unix_ms": 0}
    return call("frame.covers_outputs", {**whole, **record}, _sent(table))


@seam("frame.is_visible", args=_for_seam, result=bool)
def read(directory, token, *, binary, now_ms=None):
    return call("frame.read", directory, token, binary, now_ms)


@seam("frame.is_visible.everywhere", args=_for_seam, result=bool)
def read_on_current_outputs(directory, token, *, binary):
    if not call("frame.is_visible", directory, token, binary, True):
        return None
    return read(directory, token, binary=binary)
