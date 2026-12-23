"""The pipe to `pcbridge-test`: one JSON object a line, one answer each.

Where a test puts its own clock or program in the place of the real one, Rust
asks back through the same pipe while it works (`asked`)."""

from __future__ import annotations

import atexit
import dataclasses
import itertools
import json
import operator
import os
import queue
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]


_functions: list[Any] = []


def asked(function: Any) -> int:
    """A number under which Rust can call this Python function."""
    _functions.append(function)
    return len(_functions) - 1


@dataclasses.dataclass
class Seam:
    """A function of the facade that a test may replace, and what Rust calls it."""

    name: str
    module: str
    attribute: str
    original: Any
    args: Any
    result: Any
    ask: Any


_seams: list[Seam] = []


def seam(name: str, *, args: Any = None, result: Any = None, ask: Any = None) -> Any:
    """Marks a facade function: while a test has another one in its place, Rust
    asks that one. `args` turns what Rust passes into the function's arguments,
    `result` what it returns into JSON; `ask` does all of it by itself."""
    def mark(function: Any) -> Any:
        _seams.append(Seam(name, function.__module__, function.__qualname__, function, args, result, ask))
        return function
    return mark


def seam_value(name: str, module: str, attribute: str) -> None:
    """The same for a value in a module: Rust gets the one a test put there."""
    original = getattr(sys.modules[module], attribute)
    _seams.append(Seam(name, module, attribute, original, None, None, lambda value: value))


def seamed() -> dict[str, int]:
    """The seams that a test has replaced now, each with the number to ask."""
    out = {}
    for s in _seams:
        now = operator.attrgetter(s.attribute)(sys.modules[s.module])
        if now is s.original:
            continue

        def ask(*given: Any, s: Seam = s, now: Any = now) -> Any:
            if s.ask:
                return s.ask(now, *given)
            positional, named = s.args(*given) if s.args else ((), {})
            value = now(*positional, **named)
            return s.result(value) if s.result else value

        key = (id(s), id(now))
        if key not in _asked_seams:
            _asked_seams[key] = asked(ask)
        out[s.name] = _asked_seams[key]
    return out


_asked_seams: dict[tuple[int, int], int] = {}


def _ran(done: Any) -> list[Any]:
    def text(value: Any) -> str:
        return value.decode(errors="replace") if isinstance(value, bytes) else value if isinstance(value, str) else ""
    code = done.returncode
    return [code if isinstance(code, int) else 0, text(done.stdout), text(done.stderr)]


# A test that patches `subprocess.run` answers for the programs Rust runs.
_seams.append(Seam("command.run", "subprocess", "run", subprocess.run,
                   lambda argv: ((argv,), {"capture_output": True, "text": True}), _ran, None))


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
        self.seams: dict[str, int] = {}
        self.lock = threading.RLock()
        self.numbers = itertools.count(1)
        self.raised: list[Exception] = []
        self.waiting: dict[int, queue.SimpleQueue[Any]] = {}
        threading.Thread(target=self.read, daemon=True).start()

    def read(self) -> None:
        for line in self.process.stdout:
            message = json.loads(line)
            waiting = self.waiting.get(message["id"])
            if waiting is not None:
                waiting.put(message)
            elif "ask" in message:      # a thread that Rust started asks
                threading.Thread(target=self.answer, args=(message,), daemon=True).start()
        for waiting in list(self.waiting.values()):
            waiting.put(None)

    def send(self, message: dict[str, Any]) -> None:
        with self.lock:
            if "call" in message:
                now = (dict(os.environ), os.getcwd())
                if now != self.sent:
                    message["env"], message["cwd"] = now
                    self.sent = now
                seams = seamed()
                if seams != self.seams:
                    message["seams"] = self.seams = seams
            self.process.stdin.write(json.dumps(message, default=plain) + "\n")

    def answer(self, question: dict[str, Any]) -> None:
        reply = {"number": question["number"]}
        try:
            reply["answer"] = _functions[question["ask"]](*question["args"])
            json.dumps(reply["answer"], default=plain)
        except Exception as exc:  # noqa: BLE001 - Rust is told, whatever it is
            reply.pop("answer", None)
            fields = getattr(exc, "to_dict", None)
            reply["raised"] = {"desktop": fields() if fields else None, "text": str(exc)}
            self.raised.append(exc)
        self.send(reply)

    def call(self, name: str, args: tuple[Any, ...]) -> Any:
        number = next(self.numbers)
        answers = self.waiting[number] = queue.SimpleQueue()
        try:
            self.send({"id": number, "call": name, "args": args})
            while (answer := answers.get()) and "ask" in answer:
                self.answer(answer)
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
