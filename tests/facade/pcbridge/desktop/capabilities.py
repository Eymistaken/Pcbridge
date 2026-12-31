import threading
from dataclasses import dataclass, replace
from enum import Enum

from .errors import ErrorCode


class CapabilityState(str, Enum):
    SUPPORTED = "supported"
    UNSUPPORTED = "unsupported"
    UNAVAILABLE = "unavailable"
    PERMISSION_REQUIRED = "permission_required"
    DEGRADED = "degraded"


class CapabilityEvidence(str, Enum):
    PROBE = "probe"
    OPERATION = "operation"


@dataclass(frozen=True)
class Capability:
    name: str
    state: CapabilityState
    backend: str
    scope: str
    reason_code: ErrorCode | None
    limitations: tuple[str, ...]
    observed_at: float
    evidence: CapabilityEvidence
    usable_now: bool

    def as_dict(self):
        return {"state": self.state.value, "backend": self.backend, "scope": self.scope,
                "reason_code": self.reason_code.value if self.reason_code else None,
                "limitations": list(self.limitations), "observed_at": self.observed_at,
                "evidence": self.evidence.value, "usable_now": self.usable_now}


def _capability(name, raw):
    return Capability(name, CapabilityState(raw["state"]), raw["backend"], raw["scope"],
                      raw["reason_code"] and ErrorCode(raw["reason_code"]), tuple(raw["limitations"]),
                      raw["observed_at"], CapabilityEvidence(raw["evidence"]), raw["usable_now"])


def _capabilities(raw):
    return {name: _capability(name, value) for name, value in raw.items()}


@dataclass(frozen=True)
class AuthorizationStatus:
    desktop_enabled: bool
    grant_remaining_seconds: int
    hard_remaining_seconds: int
    screen_lock_state: str
    revoke_epoch: int

    def as_dict(self):
        return dict(vars(self))


@dataclass(frozen=True)
class CapabilitySnapshot:
    capabilities: dict[str, Capability]
    last_operations: dict[str, Capability]
    authorization: AuthorizationStatus

    def as_dict(self):
        return {"capabilities": {name: v.as_dict() for name, v in sorted(self.capabilities.items())},
                "last_operations": {name: v.as_dict() for name, v in sorted(self.last_operations.items())},
                "authorization": self.authorization.as_dict()}


_ = threading, replace
