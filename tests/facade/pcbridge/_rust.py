"""The pipe to `pcbridge-test`: one JSON object a line, one answer each.

Where a test puts its own clock or program in the place of the real one, Rust
asks back through the same pipe while it works (`asked`)."""

from __future__ import annotations

import atexit
import dataclasses
import itertools
import json
import os
import queue
import subprocess
import threading
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]


_functions: list[Any] = []


def asked(function: Any) -> int:
    """A number under which Rust can call this Python function."""
    _functions.append(function)
    return len(_functions) - 1


class RustError(Exception):
    """What the Rust code answered with instead of a value."""


def program() -> Path:
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "rust/target")
    return Path(os.environ.get("PCBRIDGE_TEST_PROGRAM") or target / "debug/pcbridge-test")


def plain(value: Any) -> Any:
    """What JSON has no word for: paths, dataclasses, tuples in keys."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {f.name: getattr(value, f.name) for f in dataclasses.fields(value)}
    if isinstance(value, os.PathLike):
        return os.fspath(value)
    if isinstance(value, (set, frozenset)):
        return sorted(value)
    raise TypeError(f"no JSON for {type(value).__name__}")


class Program:
    """One running `pcbridge-test`. Its environment and its folder follow this
    process's, which the tests change."""

    def __init__(self) -> None:
        self.process = subprocess.Popen([program()], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        text=True, encoding="utf-8", bufsize=1)
        self.pid = os.getpid()
        self.sent: tuple[dict[str, str], str] | None = None
        self.lock = threading.Lock()
        self.numbers = itertools.count(1)
        self.waiting: dict[int, queue.SimpleQueue[Any]] = {}
        threading.Thread(target=self.read, daemon=True).start()

    def read(self) -> None:
        for line in self.process.stdout:
            message = json.loads(line)
            waiting = self.waiting.get(message["id"])
            if waiting is not None:
                waiting.put(message)
        for waiting in list(self.waiting.values()):
            waiting.put(None)

    def send(self, message: dict[str, Any]) -> None:
        with self.lock:
            if "call" in message:
                now = (dict(os.environ), os.getcwd())
                if now != self.sent:
                    message["env"], message["cwd"] = now
                    self.sent = now
            self.process.stdin.write(json.dumps(message, default=plain) + "\n")

    def call(self, name: str, args: tuple[Any, ...]) -> Any:
        number = next(self.numbers)
        answers = self.waiting[number] = queue.SimpleQueue()
        try:
            self.send({"id": number, "call": name, "args": args})
            while (answer := answers.get()) and "ask" in answer:
                self.send({"id": number, "answer": _functions[answer["ask"]](*answer["args"])})
        finally:
            del self.waiting[number]
        if answer is None:
            raise RuntimeError(f"pcbridge-test ended during {name} (exit {self.process.wait(5)})")
        if "error" in answer:
            if answer["error"].startswith('{"desktop":'):
                from .desktop.errors import from_rust

                raise from_rust(json.loads(answer["error"])["desktop"])
            raise RustError(answer["error"])
        return answer["ok"]

    def close(self) -> None:
        if self.pid == os.getpid():
            self.process.stdin.close()
            self.process.wait(5)


_program: Program | None = None


def call(name: str, *args: Any, error: type[BaseException] = RustError) -> Any:
    """Calls a Rust function. What it refuses is raised as `error`."""
    global _program
    if _program is None or _program.pid != os.getpid():
        _program = Program()
        atexit.register(_program.close)
    try:
        return _program.call(name, args)
    except RustError as exc:
        if error is RustError:
            raise
        raise error(str(exc)) from None


def path(value: str | None) -> Path | None:
    return None if value is None else Path(value)
