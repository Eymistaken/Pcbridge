from base64 import b64decode, b64encode
from dataclasses import dataclass
from pathlib import Path

from .._rust import call
from .protocol import NativeResponse


@dataclass(frozen=True)
class NativeHandshake:
    instance_id: str
    native_version: str
    platform: str
    features: frozenset[str]
    build_id: str = ""


def helper_environment(overrides=None):
    return {**call("native.helper_environment"), **(overrides or {})}


class NativeClient:
    def __init__(self, binary, *, state_dir, runtime_dir, environment=None, startup_timeout=3.0,
                 default_timeout=2.0, shutdown_timeout=2.0, pending_limit=16):
        self.binary, self.default_timeout = Path(binary).resolve(), default_timeout
        self._number = call("Client.new", self.binary, Path(state_dir).resolve(), Path(runtime_dir).resolve(),
                            dict(environment or {}), [startup_timeout, default_timeout, shutdown_timeout],
                            pending_limit)

    def _call(self, name, *args):
        return call(f"Client.{name}", self._number, list(args))

    def request(self, method, params=None, *, binary=b"", timeout=None):
        result, data = self._call("request", method, dict(params or {}), b64encode(binary).decode(),
                                  self.default_timeout if timeout is None else timeout)
        return NativeResponse("", result, b64decode(data))

    def ensure_started(self):
        self._call("start")

    def close(self):
        self._call("close")

    @property
    def handshake(self):
        raw = self._call("handshake")
        return raw and NativeHandshake(**{**raw, "features": frozenset(raw["features"])})

    @property
    def features(self):
        return self.handshake.features if self.handshake else frozenset()

    instance_id = property(lambda self: self.handshake and self.handshake.instance_id)
    pid = property(lambda self: self._call("pid"))
    is_running = property(lambda self: self._call("is_running"))
    stderr_tail = property(lambda self: self._call("said"))

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
