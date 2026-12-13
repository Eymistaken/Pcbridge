#!/usr/bin/env python3
"""The screen history and recordings through a fresh MCP client (stage V5).

Run with pcbridge's venv python inside the graphical session of a TEST VM
ONLY (scripts/dev/arch-vm.sh for KDE Plasma, hyprland-vm.sh, debian-vm.sh
for X11), against a throwaway daemon with `[desktop] enabled = true`. It
opens desktop control for a few minutes, captures the VM's screen and sends
NO input: a window of its own (`motion_window.py`, run with the system
python3, which has GTK) changes a box's color at a fixed rate, and the
recordings watch it.

    PCBRIDGE_LAUNCHER=/path/to/launcher .venv/bin/python tests/live/check_recording.py

Each step prints one line, ok or FAIL; the numbers for
docs/dev/measured-facts.md come last, as one JSON line.
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

from fastmcp import Client  # noqa: E402
from fastmcp.client.transports import StdioTransport  # noqa: E402

HERE = Path(__file__).resolve().parent
RATE = float(os.environ.get("PCBRIDGE_TEST_MOTION_RATE", "10"))
COMPOSITORS = ("kwin_wayland", "Hyprland", "Xorg", "cinnamon", "xfwm4", "gnome-shell")
failures = 0
numbers: dict[str, object] = {}


def check(name: str, ok: bool, detail: str = "") -> None:
    global failures
    failures += 0 if ok else 1
    print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail[:400]}", flush=True)


def text_of(result) -> str:
    return "\n".join(getattr(block, "text", "") for block in result.content
                     if getattr(block, "type", "") == "text")


def images_of(result) -> int:
    return sum(1 for block in result.content if getattr(block, "type", "") == "image")


def ticks() -> dict[str, int]:
    """CPU ticks of the helpers and the compositor, by process name."""
    found: dict[str, int] = {}
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            raw = stat.read_text()
        except OSError:
            continue
        name = raw[raw.find("(") + 1:raw.rfind(")")]
        fields = raw[raw.rfind(")") + 2:].split()
        key = "helper" if name.startswith("pcbridge-nativ") else name
        if key == "helper" or key in COMPOSITORS:
            found[key] = found.get(key, 0) + int(fields[11]) + int(fields[12])
    return found


def cpu_percent(before: dict[str, int], after: dict[str, int], seconds: float) -> dict:
    hertz = os.sysconf("SC_CLK_TCK")
    return {key: round(100.0 * (after.get(key, 0) - before.get(key, 0)) / hertz / seconds, 1)
            for key in after}


def recording_dir(body: str) -> Path | None:
    match = re.search(r"(/\S+/recordings/(?:rec|clip)-[0-9]+-[0-9a-f]{4})", body)
    return Path(match.group(1)) if match else None


def index_numbers(directory: Path, box: tuple[int, int, int, int] | None) -> dict:
    lines = [json.loads(line) for line in
             (directory / "index.jsonl").read_text().splitlines() if line.strip()]
    times = [float(line.get("ms", 0.0)) for line in lines]
    per_monitor: dict[int, list[float]] = {}
    for line in lines:
        per_monitor.setdefault(int(line.get("monitor", 0)), []).append(float(line.get("ms", 0.0)))
    monitor_gaps = {}
    for monitor, stamps in per_monitor.items():
        steps = sorted(b - a for a, b in zip(stamps, stamps[1:]))
        monitor_gaps[monitor] = {"frames": len(stamps),
                                 "median_gap_ms": round(steps[len(steps) // 2], 1) if steps else None}
    span = (max(times) - min(times)) / 1000.0 if len(times) > 1 else 0.0
    gaps = sorted(b - a for a, b in zip(times, times[1:]))
    in_box = 0
    if box:
        x, y, w, h = box
        for line in lines:
            for bx, by, bw, bh in line.get("boxes", []):
                if bx < x + w and x < bx + bw and by < y + h and y < by + bh:
                    in_box += 1
                    break
    return {
        "frames": len(lines),
        "span_s": round(span, 2),
        "median_gap_ms": round(gaps[len(gaps) // 2], 1) if gaps else None,
        "changed_in_box": in_box,
        "monitors": monitor_gaps,
        "bytes": (directory / "frames.bin").stat().st_size,
    }


class Motion:
    """`motion_window.py` under the system python3, which has GTK."""

    def __init__(self, rate: float) -> None:
        self.process = subprocess.Popen(
            ["/usr/bin/python3", str(HERE / "motion_window.py"), "--rate", str(rate),
             "--timeout", "240"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        line = self.process.stdout.readline().split()
        if not line or line[0] != "ready":
            raise RuntimeError(f"the motion window did not start: {line}")

    def count(self) -> int:
        self.process.stdin.write("count\n")
        self.process.stdin.flush()
        return int(self.process.stdout.readline().split()[1])

    def close(self) -> None:
        try:
            self.process.stdin.write("quit\n")
            self.process.stdin.flush()
        except OSError:
            pass
        try:
            self.process.wait(5)
        except subprocess.TimeoutExpired:
            self.process.kill()


async def main() -> int:
    launcher = os.environ.get("PCBRIDGE_LAUNCHER") or str(Path.home() / ".local/bin/pcbridge")
    motion = Motion(RATE)
    time.sleep(1.5)
    try:
        async with Client(StdioTransport(command=launcher, args=["stdio"])) as client:
            async def call(name: str, **args):
                return await client.call_tool(name, args, raise_on_error=False)

            caps = text_of(await call("system_capabilities"))
            for name in ("capture.history", "capture.record"):
                line = next((ln for ln in caps.splitlines() if f"`{name}`" in ln), "")
                check(f"{name} reported", bool(line) and "unavailable" not in line
                      and "unsupported" not in line, line)
            numbers["capabilities"] = [ln for ln in caps.splitlines() if "capture." in ln]

            # What the compositor and the motion window cost without a grant,
            # so without the history: the baseline for the numbers below.
            before, began = ticks(), time.monotonic()
            time.sleep(5)
            numbers["baseline_cpu"] = cpu_percent(before, ticks(), time.monotonic() - began)

            unlock = text_of(await call("desktop_unlock", minutes=5, reason="V5 recording check"))
            check("desktop_unlock", "⛔" not in unlock, unlock)
            # The history opens with the grant; give it a few seconds of frames.
            time.sleep(4)
            before, began = ticks(), time.monotonic()
            time.sleep(5)
            numbers["history_cpu"] = cpu_percent(before, ticks(), time.monotonic() - began)
            history = text_of(await call("screen_frames", source="history", mode="timeline",
                                         last_s=3))
            check("history timeline", "⛔" not in history and "frame" in history, history)

            box = None
            for name, fps in (("every", None), ("fps15", 15)):
                args = {"action": "start", "duration_s": 5, "wait": True}
                if fps:
                    args["fps"] = fps
                before_count, before = motion.count(), ticks()
                started = time.monotonic()
                result = await call("screen_record", **args)
                elapsed = time.monotonic() - started
                after, after_count = ticks(), motion.count()
                body = text_of(result)
                directory = recording_dir(body)
                check(f"record {name}", "⛔" not in body and directory is not None,
                      body[:300])
                if directory is None:
                    continue
                if box is None:
                    match = re.search(r"\[(\d+), (\d+), (\d+), (\d+)\]", body)
                    box = tuple(int(v) for v in match.groups()) if match else None
                stats = index_numbers(directory, box)
                stats.update(call_s=round(elapsed, 2), key_frames=images_of(result),
                             window_changes=after_count - before_count,
                             cpu=cpu_percent(before, after, elapsed))
                numbers[f"record_{name}"] = stats
                check(f"record {name} frames", stats["frames"] > 5, json.dumps(stats))
                if name == "every":
                    rid = directory.name
                    frames = await call("screen_frames", source=rid, mode="changes",
                                        max_frames=6)
                    check("screen_frames changes", images_of(frames) >= 2,
                          text_of(frames)[:200])
                    sheet = await call("screen_frames", source=rid, mode="sheet",
                                       max_frames=12)
                    check("contact sheet", images_of(sheet) == 1, text_of(sheet)[:200])

            # A monitor that only moves keeps every frame's size: only the
            # layout watch can end a recording for it. The VM runner passes
            # the commands (PCBRIDGE_TEST_LAYOUT_CHANGE / _RESTORE).
            change = os.environ.get("PCBRIDGE_TEST_LAYOUT_CHANGE")
            if change:
                begun = text_of(await call("screen_record", action="start"))
                check("start before a layout change", "⛔" not in begun, begun[:200])
                time.sleep(1.5)
                subprocess.run(change, shell=True, check=False, timeout=10)
                moved, ended_after, code = time.monotonic(), None, None
                status = ""
                while time.monotonic() - moved < 6:
                    status = text_of(await call("screen_record", action="status"))
                    if "finished" in status.splitlines()[0]:
                        ended_after = round(time.monotonic() - moved, 2)
                        found = re.search(r"\(`([A-Z_]+)`\)", status)
                        code = found.group(1) if found else None
                        break
                    time.sleep(0.2)
                numbers["layout_change"] = {"ended_after_s": ended_after, "code": code}
                # The layout watch ends it with DISPLAY_CHANGED. Where the
                # grant's frame must cover every monitor (Hyprland, X11), its
                # proof may fail first: the lifecycle ends it
                # (BACKEND_UNAVAILABLE), or the resource guard closes the
                # helper (HELPER_STOPPED).
                check("a layout change ends the recording",
                      code in ("DISPLAY_CHANGED", "BACKEND_UNAVAILABLE", "HELPER_STOPPED"),
                      status[:400])
                subprocess.run(os.environ.get("PCBRIDGE_TEST_LAYOUT_RESTORE", "true"),
                               shell=True, check=False, timeout=10)
                time.sleep(2)
                if ended_after is None:
                    await call("screen_record", action="stop")
                # The history ended too; an admitted call reopens it, asked
                # at most every 5 s. A screenshot makes a new helper where
                # the old one was closed.
                shot = await call("screen_capture", monitor="1")
                check("a screenshot after the layout change", images_of(shot) == 1,
                      text_of(shot)[:200])
                for _ in range(3):
                    time.sleep(3)
                    await call("screen_frames", source="history", mode="timeline", last_s=1)
                time.sleep(3)

            clip = text_of(await call("screen_record", action="clip", seconds=3))
            check("clip of the history", "⛔" not in clip and recording_dir(clip) is not None,
                  clip[:300])

            export = text_of(await call("screen_frames", source="history", mode="export",
                                        last_s=3))
            numbers["export"] = export[:300]
            check("export (needs ffmpeg in the VM)", "⛔" not in export or "ffmpeg" in export,
                  export[:300])

            # A running recording ends with the grant, its files complete.
            started = text_of(await call("screen_record", action="start"))
            check("start until stopped", "⛔" not in started, started[:200])
            time.sleep(1.5)
            locked = text_of(await call("desktop_lock"))
            check("desktop_lock", "⛔" not in locked, locked[:200])
            time.sleep(1.0)
            status = text_of(await call("screen_record", action="status"))
            # A screen lock that comes first (a VM's own locker) ends it too.
            check("the grant ended it", any(code in status for code in (
                "REVOKED", "HELPER_STOPPED", "SCREEN_LOCKED")), status[:300])
            after_lock = await call("screen_frames", source="history", mode="timeline",
                                    last_s=2)
            check("no history without the grant", "⛔" in text_of(after_lock),
                  text_of(after_lock)[:200])
    finally:
        motion.close()
    print(json.dumps({"failures": failures, "rate": RATE, **numbers}), flush=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(asyncio.run(main()))
