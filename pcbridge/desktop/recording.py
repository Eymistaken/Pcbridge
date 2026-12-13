"""Recordings on disk: the limits, the listing, the sweep and the motion timeline.

Stage V2 of docs/dev/screen-recording-plan.md. The native helper records:
it captures, compares, compresses and writes the files, and it ends a
recording by itself at a limit (`pcbridge-native`, `recorder/recording.rs`).
This module only decides what to ask it for and reads what it wrote. Python
never sees a stream of frames; it sees finished files and an index.

WHERE AND HOW LONG
    `state_dir/recordings/<id>/` (mode 700): `recording.json` (what was
    asked, how it ended), `index.jsonl` (one line per frame: time, monitor,
    the changed boxes on the global canvas) and `frames.bin` (the frames,
    lossless). They go with the screenshots, after `[desktop]
    shot_keep_hours`, in the same sweep. A recording runs for 30 minutes at
    most and the sweep keeps at least an hour, so one that runs is never
    swept.

THE LIMITS
    Each recording: `recording_max_mb` (2 GB) and `recording_max_minutes`
    (30). All of them together: `recording_total_max_mb`. The disk:
    `recording_min_free_mb` stays free. A start is refused when one of the
    last two is already reached; during a recording the helper stops at
    whichever comes first and says which.

FRAMES ARE NOT CLICK TARGETS
    A frame of a recording shows the past. It gets no `shot=` id, so no
    coordinate read off it can reach `mouse` or `ui_click`; acting needs a
    fresh `screen_capture` (the 2026-08-03 accident: a click from a
    69-second-old screenshot).
"""

from __future__ import annotations

import json
import os
import re
import shutil
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

#: A recording longer than this, and one that runs until stopped, asks for
#: about `recording_long_fps` instead of every frame (the maintainer,
#: 2026-12-12): without a limit 2 GB fill in about 18 minutes of ordinary
#: work, so the 30-minute ceiling could not be reached.
SHORT_SECONDS = 120
#: The longest recording `wait=true` waits for: the call blocks until it
#: ends, and no call may block for 110 s.
WAIT_MAX_SECONDS = 95
#: How long `wait=true` waits past the duration for the files to complete.
WAIT_GRACE_SECONDS = 5
#: Key frames `wait=true` returns at most.
WAIT_KEY_FRAMES = 4
#: Lines of a motion timeline at most.
TIMELINE_LINES = 40
#: Frames closer than this belong to one burst of motion in the timeline.
BURST_GAP_MS = 250.0

#: The desktops with a screen history and recordings (stage V5): a PipeWire
#: stream on GNOME; elsewhere the helper polls the call `screen_capture`
#: uses, KWin's ScreenShot2 on KDE Plasma, image copy on Hyprland and
#: GetImage on X11 (Cinnamon, Xfce), at up to 30 frames a second.
RECORDING_DESKTOPS = ("gnome", "kde", "hyprland", "cinnamon", "xfce")
#: Where frames are polled rather than streamed.
POLLED_DESKTOPS = ("kde", "hyprland", "cinnamon", "xfce")
#: What "every frame" means where frames are polled (the helper's
#: `POLL_CEILING_FPS`).
POLL_CEILING_FPS = 30


def desktop_records(kind: str) -> bool:
    """Does this desktop have a screen history and recordings?"""
    return kind in RECORDING_DESKTOPS


_ID = re.compile(r"^(rec|clip)-[0-9]+-[0-9a-f]{4}$")

#: What each end code means, for the agent.
END_REASONS: dict[str, str] = {
    "DURATION": "the duration ran out",
    "CEILING": "it reached the longest a recording may run",
    "SIZE_LIMIT": "it reached the size limit of one recording",
    "TOTAL_LIMIT": "all recordings together reached their size limit",
    "DISK_FLOOR": "the disk's free space fell to the floor",
    "REQUESTED": "it was stopped",
    "REVOKED": "the desktop grant closed",
    "GRANT_REQUIRED": "the desktop grant closed",
    "HELPER_STOPPED": "the desktop grant closed (or the server stopped)",
    "SCREEN_LOCKED": "the screen locked",
    "LOCK_STATE_UNKNOWN": "the screen lock state became unknown",
    "STREAM_ENDED": "the screen share stopped",
    "DISPLAY_CHANGED": "the display layout changed",
    "CLIP": "a clip of the screen history",
    "INTERRUPTED": "the helper ended without completing it",
}


def mb(value: int | float) -> int:
    return int(value) * 1024 * 1024


def recordings_dir(cfg: Any) -> Path:
    return Path(cfg.state_dir) / "recordings"


def valid_id(recording_id: str) -> bool:
    return bool(_ID.match(recording_id or ""))


def default_fps(cfg: Any, duration_s: int | None) -> int:
    """The rate a recording asks for when the agent gives none: 0 (every
    frame the compositor paints, or `recording_fps`) up to `SHORT_SECONDS`,
    `recording_long_fps` beyond that and until stopped."""
    desktop = cfg.desktop
    if duration_s is None or duration_s > SHORT_SECONDS:
        return int(desktop.recording_long_fps)
    return int(desktop.recording_fps)


def read_summary(directory: Path) -> dict[str, Any] | None:
    try:
        data = json.loads((directory / "recording.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def read_index(directory: Path, *, limit: int = 200_000) -> list[dict[str, Any]]:
    """The frames of a recording, in the order written; a last line cut short
    by a crash is left out, and so are a clip's frames from before it."""
    lines: list[dict[str, Any]] = []
    try:
        with open(directory / "index.jsonl", encoding="utf-8") as handle:
            for raw in handle:
                try:
                    line = json.loads(raw)
                except ValueError:
                    break
                if not isinstance(line, dict):
                    break
                if line.get("before"):
                    continue
                lines.append(line)
                if len(lines) >= limit:
                    break
    except OSError:
        return []
    return lines


def dir_bytes(directory: Path) -> int:
    total = 0
    try:
        for entry in os.scandir(directory):
            try:
                if entry.is_file(follow_symlinks=False):
                    total += entry.stat(follow_symlinks=False).st_size
            except OSError:
                continue
    except OSError:
        return 0
    return total


@dataclass(frozen=True)
class Recording:
    id: str
    directory: Path
    summary: dict[str, Any]
    bytes_on_disk: int

    @property
    def kind(self) -> str:
        return str(self.summary.get("kind") or "recording")

    @property
    def state(self) -> str:
        return str(self.summary.get("state") or "unknown")

    @property
    def started_wall_ms(self) -> int:
        try:
            return int(self.summary.get("started_wall_ms") or 0)
        except (TypeError, ValueError):
            return 0

    @property
    def end_code(self) -> str | None:
        end = self.summary.get("end")
        if isinstance(end, dict) and end.get("code"):
            return str(end["code"])
        return None


def list_recordings(cfg: Any) -> list[Recording]:
    """Every recording on disk, newest first. Entries that are not a
    recording this server wrote (another name, a link) are left alone."""
    root = recordings_dir(cfg)
    found: list[Recording] = []
    try:
        entries = list(os.scandir(root))
    except OSError:
        return []
    for entry in entries:
        if not valid_id(entry.name) or not entry.is_dir(follow_symlinks=False):
            continue
        directory = Path(entry.path)
        summary = read_summary(directory) or {}
        found.append(Recording(entry.name, directory, summary, dir_bytes(directory)))
    found.sort(key=lambda item: (item.started_wall_ms, item.id), reverse=True)
    return found


def find(cfg: Any, recording_id: str) -> Recording | None:
    if not valid_id(recording_id):
        return None
    directory = recordings_dir(cfg) / recording_id
    if not directory.is_dir() or directory.is_symlink():
        return None
    return Recording(recording_id, directory, read_summary(directory) or {},
                     dir_bytes(directory))


def total_bytes(cfg: Any) -> int:
    return sum(item.bytes_on_disk for item in list_recordings(cfg))


def free_bytes(cfg: Any) -> int | None:
    """Bytes free for this user where recordings go; None when unknown."""
    path = recordings_dir(cfg)
    while not path.exists() and path != path.parent:
        path = path.parent
    try:
        stat = os.statvfs(path)
    except OSError:
        return None
    return stat.f_bavail * stat.f_frsize


@dataclass(frozen=True)
class Space:
    """What the helper is told, and why a start may be refused."""

    max_bytes: int
    room_bytes: int
    min_free_bytes: int
    used_bytes: int
    free_bytes: int | None
    refusal: str | None

    def params(self) -> dict[str, int]:
        return {
            "max_bytes": self.max_bytes,
            "room_bytes": self.room_bytes,
            "min_free_bytes": self.min_free_bytes,
        }


def space(cfg: Any) -> Space:
    desktop = cfg.desktop
    used = total_bytes(cfg)
    total = mb(desktop.recording_total_max_mb)
    floor = mb(desktop.recording_min_free_mb)
    free = free_bytes(cfg)
    refusal = None
    if used >= total:
        refusal = (
            f"the recordings on disk take {human_bytes(used)}, the limit of "
            f"`recording_total_max_mb` ({human_bytes(total)}): delete old ones or "
            "wait for the sweep (`shot_keep_hours`)"
        )
    elif free is not None and free <= floor:
        refusal = (
            f"the disk has {human_bytes(free)} free, at or below the floor of "
            f"`recording_min_free_mb` ({human_bytes(floor)})"
        )
    return Space(
        max_bytes=mb(desktop.recording_max_mb),
        room_bytes=max(1, total - used),
        min_free_bytes=floor,
        used_bytes=used,
        free_bytes=free,
        refusal=refusal,
    )


def sweep(cfg: Any, *, now: float | None = None) -> int:
    """Delete recordings older than `shot_keep_hours`, with the screenshots.

    Age is the start, from the summary, or the directory's time when the
    summary cannot be read. 0 hours keeps everything, as for screenshots. A
    recording runs for 30 minutes at most and the shortest keep is an hour,
    so this never reaches one that runs. Returns how many went.
    """
    keep = max(0, int(cfg.desktop.shot_keep_hours)) * 3600
    if keep <= 0:
        return 0
    cutoff = (time.time() if now is None else now) - keep
    removed = 0
    for item in list_recordings(cfg):
        started = item.started_wall_ms / 1000.0
        if not started:
            try:
                started = item.directory.stat().st_mtime
            except OSError:
                continue
        if started >= cutoff:
            continue
        try:
            shutil.rmtree(item.directory)
            removed += 1
        except OSError:
            continue
    return removed


def human_bytes(value: int | float) -> str:
    value = float(value)
    for unit in ("B", "KB", "MB", "GB"):
        if value < 1024 or unit == "GB":
            return f"{value:.0f} {unit}" if unit in ("B", "KB") else f"{value:.1f} {unit}"
        value /= 1024
    return f"{value:.1f} GB"


def end_text(end: Any) -> str:
    if not isinstance(end, dict):
        return ""
    code = str(end.get("code") or "")
    return f"{END_REASONS.get(code, str(end.get('message') or code))} (`{code}`)"


def _union(boxes: list[list[int]]) -> list[int] | None:
    boxes = [box for box in boxes if isinstance(box, list) and len(box) == 4]
    if not boxes:
        return None
    x0 = min(box[0] for box in boxes)
    y0 = min(box[1] for box in boxes)
    x1 = max(box[0] + box[2] for box in boxes)
    y1 = max(box[1] + box[3] for box in boxes)
    return [x0, y0, x1 - x0, y1 - y0]


def bursts(index: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Frames that changed something, grouped per monitor into bursts: frames
    less than `BURST_GAP_MS` apart belong together."""
    by_monitor: dict[int, list[dict[str, Any]]] = {}
    for line in index:
        if line.get("first") or not int(line.get("pixels") or 0):
            continue
        if float(line.get("ms") or 0.0) < 0:
            # A clip's frame shown at its start was painted before it: that
            # change happened before the clip, not in it.
            continue
        by_monitor.setdefault(int(line.get("monitor") or 0), []).append(line)
    found: list[dict[str, Any]] = []
    for monitor, lines in by_monitor.items():
        current: dict[str, Any] | None = None
        for line in lines:
            ms = float(line.get("ms") or 0.0)
            if current is None or ms - current["end_ms"] > BURST_GAP_MS:
                current = {"monitor": monitor, "start_ms": ms, "end_ms": ms, "frames": 0,
                           "pixels": 0, "step": 0, "boxes": [], "lost": 0, "peak": line}
                found.append(current)
            current["end_ms"] = ms
            current["frames"] += 1
            current["pixels"] = max(current["pixels"], int(line.get("pixels") or 0))
            current["step"] = max(current["step"], int(line.get("step") or 0))
            current["lost"] += int(line.get("lost") or 0)
            current["boxes"].extend(line.get("boxes") or [])
            if int(line.get("pixels") or 0) > int(current["peak"].get("pixels") or 0):
                current["peak"] = line
    found.sort(key=lambda burst: (burst["start_ms"], burst["monitor"]))
    return found


def timeline(index: list[dict[str, Any]], *, lines: int = TIMELINE_LINES) -> str:
    """The motion of a recording as text: one line per burst of change, the
    cheapest way to see what moved and when."""
    found = bursts(index)
    if not found:
        return "Nothing changed on the screen during the recording."
    out = []
    for burst in found[:lines]:
        area = _union(burst["boxes"])
        span = (f"{burst['start_ms'] / 1000:.3f} s" if burst["frames"] == 1 else
                f"{burst['start_ms'] / 1000:.3f}-{burst['end_ms'] / 1000:.3f} s")
        where = f" in [{', '.join(str(v) for v in area)}]" if area else ""
        lost = f", {burst['lost']} frame(s) skipped" if burst["lost"] else ""
        out.append(
            f"- {span} · monitor {burst['monitor']} · {burst['frames']} frame(s), up to "
            f"{burst['pixels']} px changed{where}{lost}"
        )
    if len(found) > lines:
        out.append(f"- … {len(found) - lines} more burst(s)")
    return "\n".join(out)


def key_frames(index: list[dict[str, Any]], count: int = WAIT_KEY_FRAMES) -> list[int]:
    """A few frames worth looking at: the first, the largest change of the
    largest bursts, and the last. Frame numbers, in time order."""
    if not index:
        return []
    chosen: list[dict[str, Any]] = [index[0]]
    found = sorted(bursts(index), key=lambda burst: burst["pixels"], reverse=True)
    for burst in found:
        if len(chosen) >= count - 1:
            break
        chosen.append(burst["peak"])
    chosen.append(index[-1])
    numbers: list[int] = []
    for line in sorted(chosen, key=lambda line: float(line.get("ms") or 0.0)):
        number = int(line.get("n") or 0)
        if number and number not in numbers:
            numbers.append(number)
    return numbers[:count]


def describe(summary: dict[str, Any], *, bytes_on_disk: int | None = None,
             frames: int | None = None) -> str:
    """One recording in a few lines, from its summary or the helper's status."""
    tracks = summary.get("tracks") or []
    where = ", ".join(
        f"monitor {track.get('monitor')}"
        + (f" region [{', '.join(str(v) for v in track.get('desktop_rect') or [])}]"
           if track.get("region") else "")
        for track in tracks if isinstance(track, dict)
    ) or "?"
    fps = int(summary.get("fps") or 0)
    rate = "every frame" if fps == 0 else f"about {fps} fps"
    duration = summary.get("duration_s")
    asked = (f"{duration} s" if duration else
             f"until stopped (at most {int(summary.get('max_seconds') or 0) // 60} min)")
    elapsed = summary.get("elapsed_ms")
    if elapsed is None and summary.get("ended_wall_ms") and summary.get("started_wall_ms"):
        elapsed = int(summary["ended_wall_ms"]) - int(summary["started_wall_ms"])
    count = frames if frames is not None else summary.get("frames")
    size = bytes_on_disk if bytes_on_disk is not None else summary.get("bytes")
    parts = [
        f"**{summary.get('id', '?')}** ({summary.get('kind', 'recording')}) · "
        f"{summary.get('state', '?')}",
        f"  {where} · {rate} · {asked}",
    ]
    numbers = []
    if elapsed is not None:
        numbers.append(f"{int(elapsed) / 1000:.1f} s recorded")
    if count is not None:
        numbers.append(f"{count} frame(s)")
    if size is not None:
        numbers.append(human_bytes(int(size)))
    if summary.get("lost"):
        numbers.append(f"{summary['lost']} skipped while compressing fell behind")
    if numbers:
        parts.append("  " + " · ".join(numbers))
    if summary.get("end"):
        parts.append(f"  ended: {end_text(summary['end'])}")
    return "\n".join(parts)


def scaled_png(png: bytes, long_edge: int, max_pixels: int | None = None) -> tuple[bytes, tuple[int, int]]:
    """A recording's frame at the size a screenshot would be sent at
    (`screenshot_scale_long_edge`, `screenshot_max_pixels`); the frame on
    disk is never touched. Returns the PNG and its size."""
    import io

    from PIL import Image

    from . import capture as capturelib

    with Image.open(io.BytesIO(png)) as image:
        image.load()
        size = capturelib._scaled_size(image.width, image.height, long_edge, max_pixels)
        if size == (image.width, image.height):
            return png, size
        out = io.BytesIO()
        image.convert("RGB").resize(size, Image.LANCZOS).save(out, format="PNG")
        return out.getvalue(), size
