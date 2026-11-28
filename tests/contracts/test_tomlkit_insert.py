#!/usr/bin/env python3
"""Config editing must not lean on tomlkit's private `_insert_after`.

tomlkit 0.15.3 dropped it. The Arch package resolves the newest tomlkit,
and on 2026-11-28 `pcbridge set` and `pcbridge connect codex` failed there
with "'Container' object has no attribute '_insert_after'". These tests run
the editor with the method removed, as on 0.15.3, and check that the new
helper writes what the old method wrote.
"""

from __future__ import annotations

import sys
import unittest
from contextlib import contextmanager
from pathlib import Path

import tomlkit
from tomlkit.container import Container

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge import settings as S  # noqa: E402
from pcbridge.cli import connect as connectlib  # noqa: E402
from tests.contracts import test_settings as base  # noqa: E402


@contextmanager
def without_insert_after():
    """Hide `_insert_after` the way tomlkit 0.15.3 does not have it."""
    saved = Container.__dict__.get("_insert_after")
    if saved is None:
        yield
        return
    delattr(Container, "_insert_after")
    try:
        yield
    finally:
        Container._insert_after = saved


class EditTestsWithoutInsertAfter(base.EditTests):
    """Every editing case of test_settings, on a tomlkit without the method."""

    def setUp(self) -> None:
        super().setUp()
        hidden = without_insert_after()
        hidden.__enter__()
        self.addCleanup(hidden.__exit__, None, None, None)


class InsertAfterKeyTests(unittest.TestCase):
    CASES = {
        "a key in a table with a sub-table": (
            "[a]\nx = 1\n\n# about b\n[a.b]\ny = 2\n", ("a",), "x"),
        "the last key of the file, no final line break": ("[a]\nx = 1", ("a",), "x"),
        "a top-level key before the first table": (
            'top = 1 # note\n\n[t]\nk = 2\n', (), "top"),
    }

    @staticmethod
    def container(doc, path):
        target = doc
        for name in path:
            target = target[name]
        return target.value if path else target

    def test_the_helper_writes_what_insert_after_wrote(self) -> None:
        if "_insert_after" not in Container.__dict__:
            self.skipTest("this tomlkit has no _insert_after to compare with")
        for label, (text, path, after) in self.CASES.items():
            with self.subTest(label):
                old = tomlkit.parse(text)
                self.container(old, path)._insert_after(after, "z", tomlkit.item(3))
                new = tomlkit.parse(text)
                S.insert_after_key(self.container(new, path), after, "z", tomlkit.item(3))
                self.assertEqual(tomlkit.dumps(new), tomlkit.dumps(old))

    def test_the_helper_works_without_insert_after(self) -> None:
        for label, (text, path, after) in self.CASES.items():
            with self.subTest(label), without_insert_after():
                doc = tomlkit.parse(text)
                S.insert_after_key(self.container(doc, path), after, "z", tomlkit.item(3))
                parsed = tomlkit.parse(tomlkit.dumps(doc))
                self.assertEqual(self.container(parsed, path)["z"], 3)

    def test_codex_table_gets_a_key_without_insert_after(self) -> None:
        doc = tomlkit.parse('[mcp_servers.pcbridge]\ncommand = "pcbridge"\n\n'
                            '[mcp_servers.pcbridge.env]\nA = "1"\n')
        with without_insert_after():
            connectlib._toml_set(doc["mcp_servers"]["pcbridge"], "enabled", False)
        parsed = tomlkit.parse(tomlkit.dumps(doc))
        self.assertIs(parsed["mcp_servers"]["pcbridge"]["enabled"], False)
        self.assertNotIn("enabled", parsed["mcp_servers"]["pcbridge"]["env"])

    def test_no_code_calls_the_private_method(self) -> None:
        for path in (ROOT / "pcbridge").rglob("*.py"):
            self.assertNotIn("._insert_after(", path.read_text(encoding="utf-8"), str(path))


if __name__ == "__main__":
    unittest.main()
