import io
from base64 import b64encode
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .._rust import call
from ..config import complete

SHORT_SECONDS, WAIT_MAX_SECONDS, WAIT_GRACE_SECONDS, WAIT_KEY_FRAMES = 120, 95, 5, 4
TIMELINE_LINES, BURST_GAP_MS, POLL_CEILING_FPS = 40, 250.0, 30
RECORDING_DESKTOPS = ("gnome", "kde", "hyprland", "cinnamon", "xfce")
POLLED_DESKTOPS = RECORDING_DESKTOPS[1:]


def desktop_records(kind):
    return call("recording.is_possible", kind)


def mb(value):
    return int(value) * 1024 * 1024


def recordings_dir(cfg):
    return Path(call("recording.folder", complete(cfg)))


def valid_id(recording_id):
    return call("recording.is_id", recording_id or "")


def default_fps(cfg, duration_s):
    return call("recording.default_fps", complete(cfg), duration_s)


def read_index(directory, *, limit=200_000):
    return call("recording.read_index", directory)


@dataclass(frozen=True)
class Recording:
    id: str
    directory: Path
    summary: dict[str, Any]
    bytes_on_disk: int

    kind = property(lambda self: str(self.summary.get("kind") or "recording"))
    state = property(lambda self: str(self.summary.get("state") or "unknown"))
    started_wall_ms = property(lambda self: int(self.summary.get("started_wall_ms") or 0))
    end_code = property(lambda self: (self.summary.get("end") or {}).get("code"))


def _recording(raw):
    return raw and Recording(raw["id"], Path(raw["folder"]), raw["summary"], raw["bytes"])


def read_summary(directory):
    import json

    try:
        return json.loads((Path(directory) / "recording.json").read_text())
    except (OSError, ValueError):
        return None


def list_recordings(cfg):
    return [_recording(raw) for raw in call("recording.list", complete(cfg))]


def find(cfg, recording_id):
    return _recording(call("recording.find", complete(cfg), recording_id))


def total_bytes(cfg):
    return sum(item.bytes_on_disk for item in list_recordings(cfg))


def free_bytes(cfg):
    return call("recording.free_bytes", complete(cfg))


@dataclass(frozen=True)
class Space:
    _params: dict[str, int]
    used_bytes: int
    free_bytes: int | None
    refusal: str | None

    def params(self):
        return self._params

    max_bytes = property(lambda self: self._params["max_bytes"])
    room_bytes = property(lambda self: self._params["room_bytes"])
    min_free_bytes = property(lambda self: self._params["min_free_bytes"])


def space(cfg):
    return Space(*call("recording.space", complete(cfg)).values())


def sweep(cfg, *, now=None):
    return call("recording.sweep", complete(cfg), now)


def human_bytes(value):
    return call("recording.bytes_text", int(value))


def end_text(end):
    return call("recording.end_text", end)


def timeline(index, *, lines=TIMELINE_LINES):
    return call("recording.timeline", index)


def bursts(index):
    from . import frames

    return frames.change_bursts(index, frames.Scope())


def key_frames(index, count=WAIT_KEY_FRAMES):
    return call("recording.key_frames", index, count)


def describe(summary, *, bytes_on_disk=None, frames=None):
    return call("recording.describe", summary, bytes_on_disk, frames)


def scaled_png(png, long_edge, max_pixels=None):
    from . import capture, frames

    with __import__("PIL.Image", fromlist=["Image"]).open(io.BytesIO(png)) as image:
        size = capture._scaled_size(image.width, image.height, long_edge, max_pixels)
        if size == image.size:
            return png, size
        return frames.encode(image.convert("RGB"), long_edge=max(size), max_pixels=0, max_bytes=1 << 30)


_ = b64encode
