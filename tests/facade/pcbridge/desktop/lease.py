import json
import time
from dataclasses import dataclass
from pathlib import Path

from .._rust import call

SCHEMA_VERSION = 1
LEASE_STATE_FILE = "desktop_unlock.json"
LEASE_LOCK_FILE = "desktop_unlock.lock"


@dataclass(frozen=True)
class LeaseToken:
    grant_id: str
    revoke_epoch: int


class LeaseSnapshot:
    def __init__(self, raw):
        self.raw = raw
        self._look(0)

    @classmethod
    def from_mapping(cls, raw):
        return cls(dict(raw))

    def _look(self, now):
        seen = call("lease.view", self.raw, time.time() if now is None else now)
        for name in ("schema_version", "grant_id", "revoke_epoch", "until", "hard_until"):
            setattr(self, name, seen["lease"][name])
        return seen

    def is_active(self, now=None):
        return self._look(now)["active"]

    def is_native_eligible(self, now=None):
        return self._look(now)["native"]

    def token(self, now=None):
        token = self._look(now)["token"]
        return token and LeaseToken(**token)


class LeaseStore:
    def __init__(self, state_dir):
        self.state_dir = Path(state_dir)
        self.state_path = self.state_dir / LEASE_STATE_FILE
        self.lock_path = self.state_dir / LEASE_LOCK_FILE

    def _call(self, name, *args):
        return call(f"Store.{name}", self.state_dir, list(args), error=OSError)

    def read(self):
        return self._call("read")

    def snapshot(self):
        return LeaseSnapshot(self.read())

    def replace(self, data):
        try:
            json.dumps(dict(data), allow_nan=False)
        except ValueError:      # no JSON: only another program could have written it
            self.state_path.write_text(json.dumps(dict(data)))
            return
        self._call("replace", dict(data))

    def grant(self, *, until, reason, granted, granted_by):
        return LeaseSnapshot(self._call("grant", until, reason, granted_by))

    def revoke(self):
        raw, left = self._call("revoke")
        return LeaseSnapshot(raw), left

    def revoke_if(self, token):
        return self._call("revoke_if", token)

    def touch(self, token, *, idle_seconds):
        return self._call("touch", token, idle_seconds)
