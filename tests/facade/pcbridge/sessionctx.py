"""The session a test is in. Rust gets it with each question."""

from contextvars import ContextVar
from dataclasses import dataclass, field

from ._rust import call


@dataclass
class SessionInfo:
    key: str
    transport: str = "stdio"
    client: str = ""
    pid: int | None = None
    cwd: str | None = None
    env: dict[str, str] = field(default_factory=dict)
    relay_version: str = ""


_current = ContextVar("pcbridge_session", default=None)
current, bind, reset = _current.get, _current.set, _current.reset


def given():
    """The session as Rust gets it."""
    info = current()
    return info and {"key": info.key, "transport": info.transport, "client": info.client, "env": info.env}


def _seen(what, default=""):
    return call("session.seen", given(), default)[what]


def key():
    return _seen("key")


def transport(default):
    return _seen("transport", default)


def client_name():
    return _seen("client_name")


def job_env():
    return _seen("job_env")


def filter_env(env):
    return {name: value for name, value in env.items() if call("session.allowed_variable", name)}


def session_ended(session):
    call("session.ended", session)


class PerSession:
    def __init__(self, limit=64):
        self._number = call("PerSession.new", limit)

    def set(self, value, *, session=None):
        call("PerSession.set", self._number, session or key(), value)

    def get(self, *, session=None):
        return call("PerSession.get", self._number, session or key(), None)

    def __len__(self):
        return call("PerSession.len", self._number, "", None)
