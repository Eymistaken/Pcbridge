"""What system_status reports about the machine.

The commands system_status always ran (hostnamectl, uptime, /proc/loadavg,
free, df), through bash.
"""

from __future__ import annotations

import os
import shutil
import subprocess


def _sh(command: str) -> str:
    # LC_ALL=C: under a Turkish locale `free` prints "Bellek:", not "Mem:",
    # and the memory line came back empty (measured 2026-11-15); df's
    # headers would be Turkish too, and a model reads this text.
    try:
        return subprocess.run(["bash", "-lc", command], capture_output=True, text=True,
                              timeout=15, env={**os.environ, "LC_ALL": "C"}).stdout.strip()
    except Exception:  # noqa: BLE001 - a missing fact must not fail the status
        return ""


def facts() -> dict[str, str]:
    """host, uptime, load, memory, disks: each a short text, "" when unknown."""
    return {
        "host": _sh("hostnamectl --static 2>/dev/null || hostname"),
        "uptime": _sh("uptime -p"),
        "load": _sh("cut -d' ' -f1-3 /proc/loadavg"),
        "memory": _sh("free -h | awk '/Mem:/ {print $3 \" / \" $2}'"),
        "disks": _sh("df -h -x tmpfs -x devtmpfs --output=target,size,used,avail,pcent | head -12"),
    }


def gpu() -> str:
    exe = shutil.which("nvidia-smi")
    if not exe:
        return ""
    try:
        return subprocess.run(
            [exe, "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
             "--format=csv,noheader"], capture_output=True, text=True, timeout=15).stdout.strip()
    except Exception:  # noqa: BLE001
        return ""
