import signal
from dataclasses import dataclass
from pathlib import Path

from .. import oscompat
from .._rust import call

process_start_identity = oscompat.process_start_identity


@dataclass(frozen=True)
class NativeProcessEntry:
    pid: int
    process_start_id: str
    instance_id: str
    path: Path


def _entry(raw):
    return NativeProcessEntry(**{**raw, "path": Path(raw["path"])})


class NativeRegistry:
    def __init__(self, runtime_dir):
        self.runtime_dir = Path(runtime_dir)
        self.directory = Path(self._call("folder"))

    def _call(self, name, *args):
        return call(f"Registry.{name}", self.runtime_dir, list(args), error=OSError)

    def register(self, pid, instance_id):
        return _entry(self._call("register", pid, instance_id))

    def entries(self):
        return [_entry(raw) for raw in self._call("entries")]

    def is_same_process(self, entry):
        return self._call("is_running", entry)

    def unregister(self, entry):
        self._call("unregister", entry)

    def terminate(self, entry, process_signal=signal.SIGTERM):
        return self._call("end", entry, process_signal == signal.SIGKILL)

    def prune_stale(self):
        return self._call("prune")
