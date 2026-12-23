from pathlib import Path

from .._rust import call, path as _path, seam

STATE_FILE = "idle.json"
RECORD_VERSION = 3
WATCH_ARGUMENT = "idle-watch"


def _writer_start_ticks(pid):
    return call("frame.writer_start_ticks", pid)


def state_path():
    return _path(call("idle.file"))


@seam("state.read_idle_ms")
def read_idle_ms(path=None, now_ms=None):
    return call("idle.read", path, now_ms)
