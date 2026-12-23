"""pcbridge as the tests see it: every call goes to the Rust program.

pcbridge is written in Rust and its tests in Python. This package has the
names the tests use and passes each call to `pcbridge-test`, a program built
from the same code (`rust/crates/pcbridge/src/bin/pcbridge-test`). Nothing here
decides anything: a rule that is only in this folder is a rule no user gets.
"""

import tomllib as _tomllib
from pathlib import Path as _Path

__version__ = _tomllib.loads((_Path(__file__).resolve().parents[3] / "rust/crates/pcbridge/Cargo.toml")
                             .read_text(encoding="utf-8"))["package"]["version"]
