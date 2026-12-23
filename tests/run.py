#!/usr/bin/env python3
"""Run the test suites on every core.

    tests/run.py                  unit and contract suites (seconds, not minutes)
    tests/run.py tui settings     only the modules whose name contains a word
    tests/run.py --integration    the integration suite as well
    tests/run.py -j 4             at most 4 processes

Every module runs in processes of its own, with a throwaway home and runtime
directory, so a test cannot reach your real pcbridge. Only failures are
printed. Nothing here drives a desktop: the live tests stay opt-in
(docs/dev/contributing.md).
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ("test_models", "test_desktop", "test_test_safety")
#: These read the git checkout, which a package's copy of the tests is not.
CHECKOUT_ONLY = ("test_english_only", "test_doc_links")
#: These still run on the Python code. Every other one runs on the Rust program,
#: through tests/facade. The list only gets shorter (v3).
PYTHON_ONLY = Path(__file__).with_name("python_only.txt").read_text(encoding="utf-8").split()
CHUNK = 8           # tests in one process, so one long module cannot hold up the rest
TIMEOUT = 600


def flat(suite: unittest.TestSuite) -> Iterator[unittest.TestCase]:
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from flat(item)
        else:
            yield item


def run_part(module: str, part: int, parts: int) -> int:
    sys.path.insert(0, str(ROOT))
    if module.rsplit(".", 1)[-1] not in PYTHON_ONLY:
        sys.path.insert(0, str(ROOT / "tests/facade"))
        import pcbridge  # noqa: F401  before a module puts the Python code first
    tests = list(flat(unittest.defaultTestLoader.loadTestsFromName(module)))[part::parts]
    result = unittest.TextTestRunner(buffer=False).run(unittest.TestSuite(tests))
    return 0 if result.wasSuccessful() else 1


def commands(words: list[str], integration: bool) -> list[tuple[str, list[str]]]:
    out = []
    checkout = (ROOT / ".git").exists()
    for name in SCRIPTS:
        out.append((name, [str(ROOT / "tests" / f"{name}.py")]))
    # Backwards, because the slow ones (test_tui*) have to start first.
    for path in sorted((ROOT / "tests/contracts").glob("test_*.py"), reverse=True):
        if path.stem in CHECKOUT_ONLY and not checkout:
            continue
        count = len(re.findall(r"^\s+(?:async )?def test_", path.read_text(encoding="utf-8"), re.M))
        parts = max(1, -(-count // CHUNK))
        for part in range(parts):
            label = path.stem + (f" {part + 1}/{parts}" if parts > 1 else "")
            out.append((label, [__file__, "--part", f"tests.contracts.{path.stem}", str(part), str(parts)]))
    if integration:
        for path in sorted((ROOT / "tests/integration").glob("test_*.py")):
            out.append((f"integration {path.stem}",
                        [__file__, "--part", f"tests.integration.{path.stem}", "0", "1"]))
    return [c for c in out if not words or any(w in c[0] for w in words)]


def build_once(names: list[str]) -> None:
    """Build what these modules would each build with cargo, before they start.

    They run side by side, and where the toolchain is missing (a CI runner)
    each would have rustup install it: those installs break one another. A
    failure is left to the modules, which say what is wrong.
    """
    if not (ROOT / "rust").is_dir() or not shutil.which("cargo"):
        return
    build = ["cargo", "build", "--quiet", "--locked"]
    modules = {name.split()[-2] if "/" in name else name.split()[-1] for name in names}
    programs = []
    if modules - set(PYTHON_ONLY) - set(SCRIPTS):
        programs.append([*build, "-p", "pcbridge", "--features", "test-harness"])
    if any(name.startswith(("test_setup_screen", "test_nixos", "integration")) for name in names):
        programs.append([*build, "-p", "pcbridge-ui"])
    for argv in programs:
        subprocess.run(argv, cwd=ROOT / "rust", stdin=subprocess.DEVNULL, capture_output=True, check=False)


def environment(home: str) -> dict[str, str]:
    """This environment with a home and a runtime directory of its own, and
    no way to the desktop: no session bus, no display, no live-test flag."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("PCBRIDGE_") and k not in (
        "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME",
        "DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY", "DISPLAY", "TMUX",
        "INVOCATION_ID")}      # the daemon would take itself for a systemd service
    for name, folder in (("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")):
        if name not in env and (Path.home() / folder).is_dir():
            env[name] = str(Path.home() / folder)
    os.mkdir(f"{home}/run", 0o700)
    return {**env, "HOME": home, "XDG_RUNTIME_DIR": f"{home}/run", "PYTHONDONTWRITEBYTECODE": "1"}


def run_one(name: str, argv: list[str]) -> tuple[str, int, float, str]:
    began = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="pcb-", ignore_cleanup_errors=True) as home:
        try:
            done = subprocess.run([sys.executable, *argv], cwd=ROOT, env=environment(home), text=True,
                                  errors="replace", stdin=subprocess.DEVNULL, timeout=TIMEOUT,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            code, text = done.returncode, done.stdout
        except subprocess.TimeoutExpired as exc:
            seen = exc.stdout or b""
            code, text = 1, (seen if isinstance(seen, str) else seen.decode(errors="replace")) + "\ntimed out"
    return name, code, time.monotonic() - began, text


def main() -> int:
    if sys.argv[1:2] == ["--part"]:
        return run_part(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("words", nargs="*", help="run only the modules whose name contains one of these")
    ap.add_argument("--integration", action="store_true", help="the integration suite as well")
    ap.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 2)
    ap.add_argument("--slowest", type=int, default=0, metavar="N", help="list the N slowest parts")
    args = ap.parse_args()
    todo = commands(args.words, args.integration)
    if not todo:
        ap.error("no test module has such a name")
    began, tests, failed, times = time.monotonic(), 0, [], []
    build_once([name for name, _ in todo])
    with ThreadPoolExecutor(max(1, args.jobs)) as pool:
        for future in as_completed([pool.submit(run_one, *c) for c in todo]):
            name, code, took, text = future.result()
            tests += sum(int(n) for n in re.findall(r"^Ran (\d+) tests? in", text, re.M))
            times.append((took, name))
            if code:
                failed.append(name)
                print(f"\n===== FAILED {name} ({took:.1f} s)\n{text}", flush=True)
    for took, name in sorted(times, reverse=True)[:args.slowest]:
        print(f"{took:6.1f} s  {name}")
    print(f"{tests} tests in {len(todo)} parts, {time.monotonic() - began:.0f} s: "
          + (f"FAILED: {', '.join(sorted(failed))}" if failed else "all passed"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
