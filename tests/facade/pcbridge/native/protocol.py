from base64 import b64decode, b64encode
from dataclasses import dataclass
from typing import Any

from .._rust import asked, call

PROTOCOL_MAJOR, PROTOCOL_MINOR = 1, 0
MAX_HEADER_BYTES = 64 * 1024
MAX_BINARY_BYTES = 128 * 1024 * 1024


class NativeFrameError(ValueError):
    pass


@dataclass(frozen=True)
class NativeFrame:
    header: dict[str, Any]
    binary: bytes


@dataclass(frozen=True)
class NativeResponse:
    request_id: str
    result: Any
    binary: bytes
    error: dict[str, Any] | None = None


def read_frame(stream):
    frame = call("native.read_frame", asked(lambda size: b64encode(stream.read(size)).decode()),
                 error=NativeFrameError)
    return frame and NativeFrame(frame[0], b64decode(frame[1]))


def write_frame(stream, header, binary=b""):
    def write(data):
        return stream.flush() if data is None else stream.write(b64decode(data))
    call("native.write_frame", asked(write), header, b64encode(binary).decode(), error=NativeFrameError)
