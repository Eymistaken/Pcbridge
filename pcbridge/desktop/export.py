"""An MP4 of a recording: the encoder, the plan, and the pipeline that runs it.

Stage V4 of docs/dev/screen-recording-plan.md (`screen_frames(mode='export')`).
Recordings are stored lossless in pcbridge's own format, which no player
reads; this turns one track of one into an H.264 MP4 that a person can watch
and a client can pass on to a model that takes video.

THE PIPELINE
    `pcbridge-native export-frames <dir> <track> <fps> <start> <end>` decodes
    the track in order and writes raw RGB at a constant rate to its stdout,
    which is ffmpeg's stdin. The pictures never pass through Python. The pair
    runs as a pcbridge job (`jm.start`), so a long export does not block a
    tool call (110 s rule) and survives a daemon restart; the tool waits for
    it up to `WAIT_SECONDS` and a repeat of the same call finds the result.

THE ENCODER IS DETECTED, NEVER ASSUMED
    ffmpeg may be missing, or built without x264 (Fedora's `ffmpeg-free`), and
    a hardware encoder listed by `ffmpeg -encoders` may not work (QSV on the
    reference machine). Each candidate encodes a short test picture once;
    those that work are kept for `DETECT_TTL` seconds. `[desktop]
    export_encoder` names one, or `auto` takes the first that works in
    `ORDER`.

WHERE IT GOES
    `export-<key>.mp4` in the recording's own directory (mode 600): it counts
    towards `recording_total_max_mb` and is swept with the recording after
    `shot_keep_hours`. `<key>` is a hash of what was asked, so the same call
    gives the same file. An export never exceeds `export_max_mb`, the room
    left under the total, or the free space above `recording_min_free_mb`;
    at that size ffmpeg stops and the MP4 is shorter, and says so.

COLOR
    4:2:0, the only H.264 every player and model API reads. V0 measured that
    4:2:0 can misplace a one-pixel move of a red box on green; the lossless
    frames (`screen_frames`) stay the source of truth for such details.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

#: Encoders in the order `auto` tries them (measured-facts.md, "MP4 exports
#: (V4)"): NVENC gave 10 dB more luma PSNR than x264 for a fifth more bytes
#: and half the CPU, at the same speed; VAAPI twice x264's bytes for 2 dB.
ORDER = ("h264_nvenc", "libx264", "h264_vaapi", "h264_qsv", "libopenh264")
ENCODERS = frozenset(ORDER)
#: How long a detection is kept, in seconds.
DETECT_TTL = 3600
#: How long one probe may take.
PROBE_TIMEOUT = 20
#: How long the tool waits for an export before it answers with the job.
WAIT_SECONDS = 85
#: The default rate of an MP4, and the highest.
DEFAULT_FPS = 30
MAX_FPS = 60
#: A larger picture is scaled down to this long edge (a 4K monitor to 1080p).
LONG_EDGE = 1920
#: The smallest export worth starting, in bytes.
MIN_BYTES = 1 << 20
#: What ffmpeg's quality settings aim for: about crf 23 for x264.
QUALITY = 23


class ExportError(Exception):
    """An export that cannot be made, with a reason the agent can act on."""


# ------------------------------------------------------------------ encoders
@dataclass
class Detection:
    """Which encoders work on this machine, and which one an export uses."""

    ffmpeg: str | None
    listed: list[str] = field(default_factory=list)
    working: dict[str, str] = field(default_factory=dict)  # name -> device ("" if none)
    failed: dict[str, str] = field(default_factory=dict)   # name -> why
    chosen: str | None = None
    setting: str = "auto"
    at: float = 0.0

    @property
    def device(self) -> str:
        return self.working.get(self.chosen or "", "")

    def problem(self) -> str | None:
        """Why no export can be made, or None."""
        if self.ffmpeg is None:
            return "ffmpeg is not installed"
        if self.chosen is None:
            if self.setting != "auto":
                why = self.failed.get(self.setting) or "it is not in this ffmpeg"
                return (f"the encoder `{self.setting}` set in `export_encoder` does not work "
                        f"here ({why})")
            return ("this ffmpeg has no working H.264 encoder (tried "
                    + ", ".join(ORDER) + ")")
        return None

    def summary(self) -> str:
        if self.ffmpeg is None:
            return "ffmpeg not found"
        works = ", ".join(self.working) or "none"
        return f"{self.chosen or 'no encoder'} (working: {works})"


_cache: dict[tuple[str | None, str], Detection] = {}


def _render_nodes() -> list[str]:
    try:
        return sorted(str(p) for p in Path("/dev/dri").glob("renderD*"))
    except OSError:
        return []


def _run(argv: list[str], timeout: float) -> tuple[int, str]:
    try:
        proc = subprocess.run(argv, capture_output=True, text=True, timeout=timeout,
                              stdin=subprocess.DEVNULL, errors="replace")
    except subprocess.TimeoutExpired:
        return 124, "timed out"
    except OSError as exc:
        return 127, str(exc)
    return proc.returncode, (proc.stderr or proc.stdout or "").strip()


def listed_encoders(ffmpeg: str) -> list[str]:
    """The candidate encoders this ffmpeg was built with."""
    try:
        out = subprocess.run([ffmpeg, "-hide_banner", "-encoders"], capture_output=True,
                             text=True, timeout=PROBE_TIMEOUT, stdin=subprocess.DEVNULL,
                             errors="replace").stdout
    except (OSError, subprocess.SubprocessError):
        return []
    found = []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[0].startswith("V") and parts[1] in ENCODERS:
            found.append(parts[1])
    return found


def encoder_args(name: str, device: str) -> tuple[list[str], list[str], list[str]]:
    """(arguments before the input, filters after scaling, codec arguments)."""
    if name == "libx264":
        return [], ["format=yuv420p"], ["-c:v", "libx264", "-preset", "veryfast",
                                        "-crf", str(QUALITY), "-pix_fmt", "yuv420p"]
    if name == "h264_nvenc":
        return [], ["format=yuv420p"], ["-c:v", "h264_nvenc", "-preset", "p4",
                                        "-rc", "vbr", "-cq", str(QUALITY), "-b:v", "0",
                                        "-pix_fmt", "yuv420p"]
    if name == "h264_vaapi":
        return (["-vaapi_device", device], ["format=nv12", "hwupload"],
                ["-c:v", "h264_vaapi", "-qp", str(QUALITY)])
    if name == "h264_qsv":
        return [], ["format=nv12"], ["-c:v", "h264_qsv", "-global_quality", str(QUALITY),
                                     "-pix_fmt", "nv12"]
    if name == "libopenh264":
        return [], ["format=yuv420p"], ["-c:v", "libopenh264", "-b:v", "6M",
                                        "-pix_fmt", "yuv420p"]
    raise ValueError(f"unknown encoder {name!r}")


def probe(ffmpeg: str, name: str) -> tuple[bool, str, str]:
    """Encode two small test pictures; (works, device, why not)."""
    devices = _render_nodes() if name == "h264_vaapi" else [""]
    if not devices:
        return False, "", "no /dev/dri render node"
    why = ""
    for device in devices:
        pre, filters, codec = encoder_args(name, device)
        argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin", *pre,
                "-f", "lavfi", "-i", "testsrc2=s=320x240:r=10:d=0.2",
                "-vf", ",".join(filters), *codec, "-f", "null", "-"]
        code, err = _run(argv, PROBE_TIMEOUT)
        if code == 0:
            return True, device, ""
        lines = err.splitlines() or ["failed"]
        # ffmpeg's own line about the encoder says more than its last one.
        why = next((line for line in lines if f"[{name}" in line), lines[-1])
        why = re.sub(r"^\[[^\]]*\]\s*", "", why)[:160]  # "[h264_qsv @ 0x5d…] "
    return False, "", why


def detect(setting: str = "auto", *, refresh: bool = False,
           ffmpeg: str | None = None) -> Detection:
    """Which encoders work, cached for `DETECT_TTL` seconds."""
    path = ffmpeg if ffmpeg is not None else shutil.which("ffmpeg")
    key = (path, setting)
    cached = _cache.get(key)
    if cached is not None and not refresh and time.time() - cached.at < DETECT_TTL:
        return cached
    found = Detection(ffmpeg=path, setting=setting, at=time.time())
    if path is not None:
        found.listed = listed_encoders(path)
        wanted = [setting] if setting != "auto" else list(ORDER)
        for name in wanted:
            if name not in found.listed:
                found.failed[name] = "not in this ffmpeg"
                continue
            ok, device, why = probe(path, name)
            if ok:
                found.working[name] = device
                if found.chosen is None:
                    found.chosen = name
                if setting == "auto":
                    # The first that works is enough for an export; `doctor`
                    # asks for every one with `every=True`.
                    break
            else:
                found.failed[name] = why
    _cache[key] = found
    return found


def detect_every(ffmpeg: str | None = None) -> Detection:
    """Every candidate probed, for `doctor`; not cached."""
    path = ffmpeg if ffmpeg is not None else shutil.which("ffmpeg")
    found = Detection(ffmpeg=path, setting="auto", at=time.time())
    if path is None:
        return found
    found.listed = listed_encoders(path)
    for name in ORDER:
        if name not in found.listed:
            found.failed[name] = "not in this ffmpeg"
            continue
        ok, device, why = probe(path, name)
        if ok:
            found.working[name] = device
            found.chosen = found.chosen or name
        else:
            found.failed[name] = why
    return found


def install_hint() -> str:
    from .. import distro

    return distro.install_command("ffmpeg")


# ---------------------------------------------------------------------- plan
@dataclass
class Plan:
    """One export, everything it needs; written to the job as JSON."""

    recording: str
    directory: str
    track: int
    monitor: int
    start_ms: float
    end_ms: float
    fps: int
    source_size: tuple[int, int]
    crop: tuple[int, int, int, int] | None  # left, top, right, bottom in frame pixels
    size: tuple[int, int]
    encoder: str
    device: str
    max_bytes: int
    helper: str
    ffmpeg: str

    @property
    def key(self) -> str:
        asked = [self.recording, self.track, round(self.start_ms, 1), round(self.end_ms, 1),
                 self.fps, self.crop, self.size, self.encoder]
        return hashlib.sha256(json.dumps(asked).encode()).hexdigest()[:12]

    @property
    def seconds(self) -> float:
        return max(0.0, self.end_ms - self.start_ms) / 1000.0

    @property
    def pictures(self) -> int:
        return int(max(0.0, self.end_ms - self.start_ms) * self.fps // 1000) + 1

    def path(self, suffix: str) -> Path:
        return Path(self.directory) / f"export-{self.key}{suffix}"

    @property
    def output(self) -> Path:
        return self.path(".mp4")

    def to_json(self) -> str:
        return json.dumps(asdict(self))

    @classmethod
    def from_json(cls, text: str) -> "Plan":
        data = json.loads(text)
        data["source_size"] = tuple(data["source_size"])
        data["size"] = tuple(data["size"])
        if data.get("crop") is not None:
            data["crop"] = tuple(data["crop"])
        return cls(**data)


def even(value: int) -> int:
    return max(2, value - value % 2)


def out_size(width: int, height: int, long_edge: int = LONG_EDGE) -> tuple[int, int]:
    """Scaled down (never up) to `long_edge`, both sides even (4:2:0 needs it)."""
    if max(width, height) > long_edge:
        ratio = long_edge / max(width, height)
        width, height = round(width * ratio), round(height * ratio)
    return even(width), even(height)


def choose_track(tracks: list[dict[str, Any]], index: list[dict[str, Any]],
                 monitor: int | None) -> tuple[int, int, str]:
    """(track, monitor, why). A named monitor, the only track, or the track
    with the most changed frames."""
    by_track = {int(t.get("track", at)): int(t.get("monitor") or 0)
                for at, t in enumerate(tracks) if isinstance(t, dict)}
    if not by_track:
        raise ExportError("the recording names no track")
    if monitor is not None:
        for track, mon in by_track.items():
            if mon == monitor:
                return track, mon, f"monitor {mon}"
        raise ExportError(f"monitor {monitor} is not in this recording (it has "
                          + ", ".join(f"monitor {m}" for m in by_track.values()) + ")")
    if len(by_track) == 1:
        track, mon = next(iter(by_track.items()))
        return track, mon, f"monitor {mon}, the only one recorded"
    counts = {track: 0 for track in by_track}
    for line in index:
        if line.get("first") or not int(line.get("pixels") or 0):
            continue
        track = int(line.get("track") or 0)
        if track in counts:
            counts[track] += 1
    track = max(counts, key=lambda t: (counts[t], -t))
    others = ", ".join(f"monitor {by_track[t]}" for t in by_track if t != track)
    return track, by_track[track], (
        f"monitor {by_track[track]}, where most changed ({counts[track]} frames); "
        f"also recorded: {others} (pass `monitor` for another)")


def default_end_ms(summary: dict[str, Any], index: list[dict[str, Any]], track: int) -> float:
    """Where a recording ends: its whole length, or its last frame."""
    last = max((float(line.get("ms") or 0.0) for line in index
                if int(line.get("track") or 0) == track), default=0.0)
    length = None
    if summary.get("ended_wall_ms") and summary.get("started_wall_ms"):
        length = float(int(summary["ended_wall_ms"]) - int(summary["started_wall_ms"]))
    if summary.get("kind") == "clip":
        length = None  # a clip's clock starts `seconds` before it was taken
    return max(last, length or 0.0)


def room_bytes(cfg: Any, used: int, free: int | None) -> int:
    """The most an export may take: its own cap, the room under the total of
    the recordings, and the free space above the floor."""
    mb = 1024 * 1024
    desktop = cfg.desktop
    room = int(desktop.export_max_mb) * mb
    room = min(room, int(desktop.recording_total_max_mb) * mb - used)
    if free is not None:
        room = min(room, free - int(desktop.recording_min_free_mb) * mb)
    return max(0, room)


# ------------------------------------------------------------------ commands
def helper_argv(plan: Plan) -> list[str]:
    return [plan.helper, "export-frames", plan.directory, str(plan.track), str(plan.fps),
            f"{plan.start_ms:.3f}", f"{plan.end_ms:.3f}"]


def ffmpeg_argv(plan: Plan, output: Path) -> list[str]:
    """ffmpeg reads the helper's whole pictures; the crop and the scale are
    its filters."""
    pre, codec_filters, codec = encoder_args(plan.encoder, plan.device)
    width, height = source = plan.source_size
    filters: list[str] = []
    if plan.crop is not None:
        left, top, right, bottom = plan.crop
        filters.append(f"crop={right - left}:{bottom - top}:{left}:{top}")
        width, height = right - left, bottom - top
    if (width, height) != plan.size:
        filters.append(f"scale={plan.size[0]}:{plan.size[1]}:flags=lanczos")
    filters.extend(codec_filters)
    return [plan.ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin", "-y", *pre,
            "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{source[0]}x{source[1]}",
            "-framerate", str(plan.fps), "-i", "-",
            "-vf", ",".join(filters), *codec,
            "-fs", str(plan.max_bytes), "-movflags", "+faststart", "-an",
            "-f", "mp4", str(output)]


# ------------------------------------------------------------------ the job
def run(plan: Plan) -> dict[str, Any]:
    """Run the pipeline; write `export-<key>.json` with the result and put the
    MP4 in place only when it is complete. Runs in the job's own process."""
    os.umask(0o077)
    part = plan.path(".part.mp4")
    result_path = plan.path(".json")
    began = time.monotonic()
    cpu0 = os.times()
    result: dict[str, Any] = {"state": "failed", "key": plan.key, "encoder": plan.encoder,
                              "planned": plan.pictures}
    helper = ffmpeg = None
    try:
        helper = subprocess.Popen(helper_argv(plan), stdin=subprocess.DEVNULL,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        ffmpeg = subprocess.Popen(ffmpeg_argv(plan, part), stdin=helper.stdout,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        assert helper.stdout is not None
        helper.stdout.close()  # ffmpeg holds it; a closed reader reaches the helper
        ffmpeg_err = ffmpeg.communicate()[1].decode("utf-8", "replace").strip()
        helper_err = helper.communicate()[1].decode("utf-8", "replace").strip()
        written: dict[str, Any] = {}
        for line in reversed(helper_err.splitlines()):
            try:
                written = json.loads(line)
                break
            except ValueError:
                continue
        if helper.returncode != 0:
            result["error"] = (helper_err.splitlines() or ["the helper failed"])[-1][:300]
        elif ffmpeg.returncode != 0:
            result["error"] = (ffmpeg_err.splitlines() or ["ffmpeg failed"])[-1][:300]
        elif not part.exists() or part.stat().st_size == 0:
            result["error"] = "ffmpeg wrote nothing"
        else:
            os.chmod(part, 0o600)
            os.replace(part, plan.output)
            result.update(
                state="done",
                bytes=plan.output.stat().st_size,
                pictures=int(written.get("pictures") or 0),
                decoded=int(written.get("decoded") or 0),
                truncated=bool(written.get("stopped_early")),
            )
    except OSError as exc:
        result["error"] = str(exc)[:300]
    finally:
        for proc in (helper, ffmpeg):
            if proc is not None and proc.poll() is None:
                proc.kill()
        if part.exists() and result["state"] != "done":
            try:
                part.unlink()
            except OSError:
                pass
    cpu1 = os.times()
    result["seconds"] = round(time.monotonic() - began, 2)
    result["cpu_seconds"] = round((cpu1.children_user - cpu0.children_user)
                                  + (cpu1.children_system - cpu0.children_system), 2)
    tmp = plan.path(".json.tmp")
    write_private(tmp, json.dumps(result))
    os.replace(tmp, result_path)
    return result


def write_private(path: Path, text: str) -> None:
    """A small file of the export, mode 600 like the recording's own."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as handle:
        handle.write(text)
    os.chmod(path, 0o600)


def read_result(plan: Plan) -> dict[str, Any] | None:
    try:
        data = json.loads(plan.path(".json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def finished(plan: Plan) -> dict[str, Any] | None:
    """The result of a finished export whose MP4 is still there."""
    result = read_result(plan)
    if result and result.get("state") == "done" and plan.output.is_file():
        return result
    return result if result and result.get("state") == "failed" else None


def forget(plan: Plan) -> None:
    """Remove a failed export's leftovers, so the next call tries again."""
    for suffix in (".json", ".job", ".plan.json", ".part.mp4"):
        try:
            plan.path(suffix).unlink()
        except OSError:
            pass


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[0] != "run":
        print("usage: python -m pcbridge.desktop.export run <plan.json>", file=sys.stderr)
        return 2
    plan = Plan.from_json(Path(argv[1]).read_text(encoding="utf-8"))
    result = run(plan)
    print(json.dumps(result))
    return 0 if result.get("state") == "done" else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
