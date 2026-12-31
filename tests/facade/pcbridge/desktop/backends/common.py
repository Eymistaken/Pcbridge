import shutil  # noqa: F401 - patched by tests
import time

from ..._rust import seam
from .. import monitors as monitorslib  # noqa: F401 - patched by tests
from .. import safety as safetylib


@seam("input.wayland_socket")
def _wayland_socket():
    raise NotImplementedError


class SessionStateProvider:
    def __init__(self, *, screen_lock_probe=None, user_activity_probe=None):
        self._lock, self._activity = screen_lock_probe, user_activity_probe

    def screen_lock(self):
        if self._lock is None:
            return safetylib.observe_screen_lock()
        state = {True: safetylib.ScreenLockState.KNOWN_LOCKED, False: safetylib.ScreenLockState.KNOWN_UNLOCKED}
        return safetylib.ScreenLockObservation(state.get(self._lock(), safetylib.ScreenLockState.UNKNOWN), time.time())

    def user_activity(self):
        if self._activity is None:
            return safetylib.observe_user_activity()
        value = self._activity()
        known = isinstance(value, int) and not isinstance(value, bool) and value >= 0
        state = safetylib.ActivityState.KNOWN if known else safetylib.ActivityState.UNKNOWN
        return safetylib.ActivityObservation(state, value if known else None, time.time())
