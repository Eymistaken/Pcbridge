import time
from contextvars import ContextVar
from dataclasses import dataclass
from enum import Enum

from .. import sessionctx
from .._rust import asked, call, seam
from ..config import complete
from .errors import DesktopError, ErrorCategory, ErrorCode
from .lease import LEASE_STATE_FILE, LeaseStore, LeaseToken

STATE_FILE = LEASE_STATE_FILE


@dataclass(frozen=True)
class Decision:
    allowed: bool
    reason: str = ""
    code: ErrorCode | None = None
    permission_scope: str | None = None
    retryable: bool = False
    suggested_action: str = ""
    category: ErrorCategory = ErrorCategory.SAFETY

    def __bool__(self):
        return self.allowed


class ScreenLockState(str, Enum):
    KNOWN_LOCKED = "known_locked"
    KNOWN_UNLOCKED = "known_unlocked"
    UNKNOWN = "unknown"


class ActivityState(str, Enum):
    KNOWN = "known"
    UNKNOWN = "unknown"


@dataclass(frozen=True)
class ScreenLockObservation:
    state: ScreenLockState
    observed_at: float
    backend: str = ""


@dataclass(frozen=True)
class ActivityObservation:
    state: ActivityState
    idle_ms: int | None
    observed_at: float
    backend: str = ""


_LOCKS = {ScreenLockState.KNOWN_LOCKED: "locked", ScreenLockState.KNOWN_UNLOCKED: "unlocked",
          ScreenLockState.UNKNOWN: "unknown"}


@seam("session.busctl", args=lambda *given: (given[1:5], {}), result=lambda value: None if value is None else [value])
def _busctl_json(dest, path, iface, method):
    raise NotImplementedError


@seam("state.is_screen_locked")
def screen_locked():
    return call("safety.is_screen_locked")


@seam("state.idle_ms")
def idle_ms():
    return call("safety.idle_ms")


def observe_screen_lock():
    value = screen_locked()
    state = {True: ScreenLockState.KNOWN_LOCKED, False: ScreenLockState.KNOWN_UNLOCKED}.get(value)
    return ScreenLockObservation(state or ScreenLockState.UNKNOWN, time.time())


def observe_user_activity():
    value = idle_ms()
    return ActivityObservation(ActivityState.UNKNOWN if value is None else ActivityState.KNOWN, value, time.time())


class SafetyGate:
    def __init__(self, cfg, *, state_provider=None):
        self.cfg, self.spec = cfg, cfg.desktop
        self._lease = LeaseStore(cfg.state_dir)
        self._state_provider = state_provider
        self._call_token = ContextVar("pcbridge_gate_token", default=None)
        self.number = call("Gate.new", complete(cfg), state_provider and {
            "lock": asked(lambda: _LOCKS[state_provider.screen_lock().state]),
            "idle": asked(lambda: state_provider.user_activity().idle_ms)})

    def _ask(self, name, *args):
        return call(f"Gate.{name}", self.number, complete(self.cfg), sessionctx.given(), list(args))

    def _decide(self, name, *args):
        try:
            return Decision(True), self._ask(name, *args)
        except DesktopError as exc:
            return Decision(False, exc.message, exc.code, exc.permission_scope, exc.retryable, exc.suggested_action,
                            exc.category), None

    def check(self, tool, write=True, force=False):
        self._call_token.set(None)
        decision, token = self._decide("check", write, force)
        if token:
            self._call_token.set(LeaseToken(**token))
        return decision

    def verify(self, token):
        return self._decide("verify", token)[0]

    def resource_guard(self, token):
        return self._decide("check_resources", token)[0]

    def unlock(self, minutes=None, reason="", granted_by="desktop_unlock"):
        self._call_token.set(None)
        message, token = self._ask("unlock", minutes, reason, granted_by)
        self._call_token.set(LeaseToken(**token))
        return message

    def visible_frame(self, token, *, current_outputs=False):
        return self._ask("has_frame", token, current_outputs)

    def lock(self):
        self._call_token.set(None)
        return self._ask("lock")

    def touch(self, token=None):
        return self._ask("touch", token)

    def grant_info(self, token):
        return self._ask("grant_info", token)

    def close(self):
        self._ask("close")

    def audit(self, event, **fields):
        self._ask("audit", event, fields)

    def status_line(self):
        return self._ask("status_line")

    def last_token(self):
        return self._call_token.get()

    def current_token(self):
        token = self._ask("facts")["current_token"]
        return token and LeaseToken(**token)

    revoke_epoch = property(lambda self: self._ask("facts")["revoke_epoch"])
    requires_frame = property(lambda self: self._ask("facts")["requires_frame"])

    def remaining_seconds(self):
        return self._ask("facts")["remaining_seconds"]

    def hard_remaining_seconds(self):
        return self._ask("facts")["hard_remaining_seconds"]

    def is_unlocked(self):
        return self._ask("facts")["is_unlocked"]

    def unlocked_until(self):
        return self._lease.snapshot().until

    def hard_until(self):
        return self._lease.snapshot().hard_until

    def _read_state(self):
        return self._lease.read()

    def _write_state(self, data):
        self._lease.replace(data)
