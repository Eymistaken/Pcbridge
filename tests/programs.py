"""Programs of a test's own on PATH, in the place of the system's.

    calls = fake_programs(self, {"notify-send": "echo 7; echo lock"})
    ...
    calls()    # [["notify-send", "-a", ...], ...]

Each is a shell script that notes the words it was called with; what comes
after is up to the test. They are real processes, so what is tested is what
happens on a real desktop."""

from __future__ import annotations

import os
import shlex
import shutil
import tempfile
import time
import unittest
from collections.abc import Callable
from pathlib import Path
from unittest import mock


def write_program(path: Path, body: str, log: Path) -> Path:
    log.mkdir(exist_ok=True)
    # A file for each call: two programs may run at the same time.
    path.write_text(f"#!/bin/sh\nprintf '%s\\0' {shlex.quote(path.name)} \"$@\" "
                    f"> {shlex.quote(str(log))}/$(date +%s%N)-$$\n{body}\n", encoding="utf-8")
    path.chmod(0o755)
    return path


def read_calls(log: Path) -> list[list[str]]:
    """Each call's words, in the order they were made."""
    calls = [file.read_text(encoding="utf-8") for file in sorted(log.iterdir())]
    return [call.split("\0")[:-1] for call in calls if call]


def fake_programs(case: unittest.TestCase, bodies: dict[str, str]) -> Callable[[], list[list[str]]]:
    folder = Path(tempfile.mkdtemp(prefix="pcb-programs-"))
    case.addCleanup(shutil.rmtree, folder, ignore_errors=True)
    log = folder / "calls"
    for name, body in bodies.items():
        write_program(folder / name, body, log)
    patch = mock.patch.dict(os.environ, {"PATH": f"{folder}:{os.environ.get('PATH', '')}"})
    patch.start()
    case.addCleanup(patch.stop)
    return lambda: read_calls(log)


def until(what: Callable[[], object], seconds: float = 5.0) -> bool:
    """Waits until `what` is true; False when it does not become so."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(0.01)
    return bool(what())
