import json
import time
from contextlib import contextmanager
from pathlib import Path

from .._rust import asked
from ._parts import allowed, inside
from ._time import clock
from .errors import DesktopError

EXECUTION_LOCK_FILE, EXECUTION_STATE_FILE = "desktop_execution.lock", "desktop_execution.json"
EXECUTION_WAIT_SECONDS = 10.0


class SequenceRefused(DesktopError):
    @classmethod
    def from_error(cls, error):
        return cls(**error.to_dict())


class ExecutionLock:
    def __init__(self, state_dir):
        self.state_dir = Path(state_dir)
        self.lock_path = self.state_dir / EXECUTION_LOCK_FILE
        self.state_path = self.state_dir / EXECUTION_STATE_FILE

    @contextmanager
    def hold(self, tool, *, timeout=EXECUTION_WAIT_SECONDS, verify=None, rate_limit=0):
        """The slot of Rust; its guard is the test's to call."""
        with inside("execution.hold", self.state_dir, tool, timeout,
                    verify and asked(lambda: allowed(verify())), rate_limit) as guard:
            yield guard

    def _read_state(self):
        try:
            return json.loads(self.state_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return {}


clock(__name__)
_ = time
