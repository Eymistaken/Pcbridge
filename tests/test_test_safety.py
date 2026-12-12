#!/usr/bin/env python3
"""Regression tests for live desktop-test opt-in boundaries."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
LIVE_FLAGS = (
    "PCBRIDGE_TEST_CAPTURE",
    "PCBRIDGE_TEST_INPUT",
    "PCBRIDGE_TEST_ATSPI",
    "PCBRIDGE_TEST_BATCH",
)


class LiveTestSelectionSafetyTests(unittest.TestCase):
    def test_capture_only_never_selects_uinput_or_batch(self) -> None:
        probe = textwrap.dedent(
            """
            import importlib.util
            import os
            import sys
            from pathlib import Path

            root = Path(sys.argv[1])
            spec = importlib.util.spec_from_file_location(
                "pcbridge_test_desktop_probe", root / "tests" / "test_desktop.py"
            )
            module = importlib.util.module_from_spec(spec)
            assert spec.loader is not None
            spec.loader.exec_module(module)

            def forbidden_device(*args, **kwargs):
                raise AssertionError("capture-only selection built the native input provider")

            # Input goes through the native helper only: building its
            # provider is the first step towards a uinput device.
            from pcbridge.desktop.backends import rust as rustlib

            rustlib.RustInputProvider.__init__ = forbidden_device

            class Selected(RuntimeError):
                pass

            def mark_selected(title):
                raise Selected(title)

            module.section = mark_selected

            def selected(function, **flags):
                for name in (
                    "PCBRIDGE_TEST_CAPTURE",
                    "PCBRIDGE_TEST_INPUT",
                    "PCBRIDGE_TEST_ATSPI",
                    "PCBRIDGE_TEST_BATCH",
                ):
                    os.environ.pop(name, None)
                os.environ.update({name: "1" for name, enabled in flags.items() if enabled})
                try:
                    function()
                except Selected:
                    return True
                return False

            capture_only = {"PCBRIDGE_TEST_CAPTURE": True}
            assert selected(module.test_real_capture, **capture_only)
            assert not selected(module.test_real_atspi, **capture_only)
            assert not selected(module.test_real_batch, **capture_only)

            assert selected(module.test_real_atspi, PCBRIDGE_TEST_ATSPI=True)
            assert not selected(module.test_real_batch, PCBRIDGE_TEST_BATCH=True)
            assert not selected(module.test_real_batch, PCBRIDGE_TEST_INPUT=True)
            assert selected(
                module.test_real_batch,
                PCBRIDGE_TEST_INPUT=True,
                PCBRIDGE_TEST_BATCH=True,
            )
            print("capture-only-safe")
            """
        )
        env = os.environ.copy()
        for name in LIVE_FLAGS:
            env.pop(name, None)
        env["PCBRIDGE_TEST_CAPTURE"] = "1"

        result = subprocess.run(
            [sys.executable, "-c", probe, str(ROOT)],
            cwd=ROOT,
            env=env,
            text=True,
            capture_output=True,
            timeout=30,
            check=False,
        )

        self.assertEqual(
            result.returncode,
            0,
            f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}",
        )
        self.assertIn("capture-only-safe", result.stdout)

    def test_cli_checks_never_see_an_open_grant(self) -> None:
        """With every live flag on and a grant open, the CLI tests stay denied.

        They send real keys and clicks and expect the missing grant to stop
        them. This one starts no CLI process: it records what each would have
        been started with, and reads the grant that process would have read.
        """
        probe = textwrap.dedent(
            """
            import importlib.util
            import subprocess
            import sys
            from pathlib import Path

            from pcbridge.config import load_config
            from pcbridge.desktop.safety import SafetyGate

            live = SafetyGate(load_config())
            live._lease.grant(until=4e9, reason="test", granted=0.0, granted_by="test")
            assert live.current_token() is not None, "the probe's own grant is not open"

            spec = importlib.util.spec_from_file_location(
                "pcbridge_test_desktop_probe", Path(sys.argv[1]) / "tests" / "test_desktop.py"
            )
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)

            started = []

            def record(argv, *args, env=None, **kwargs):
                started.append((argv, env))
                return subprocess.CompletedProcess(argv, 3, "", "")

            subprocess.run = record
            # The answers are empty, so the checks fail; only the calls count.
            module.check = lambda *args, **kwargs: None
            module.test_cli_gate()
            module.test_cli_stale_shot()
            module._run_cli("pcbridge.cli.do", ["[]"], env={"PCBRIDGE_CONFIG": "/live.toml"})

            sent = [argv for argv, _ in started if "pcbridge.cli.do" in argv]
            assert len(sent) >= 6, f"only {len(sent)} pcb-do calls were recorded"
            for argv, env in started:
                gate = SafetyGate(load_config(env["PCBRIDGE_CONFIG"]))
                assert gate.current_token() is None, f"{argv} would run under a grant"
            print("cli-checks-denied")
            """
        )
        with tempfile.TemporaryDirectory(prefix="pcb-test-safety-") as tmp:
            config = Path(tmp) / "config.toml"
            config.write_text(
                'config_version = 2\npublic_url = "http://localhost:1"\n'
                'default_agent = "claude"\n[auth]\npassword = "test-safety-password"\n'
                f"[paths]\nstate_dir = '{tmp}/state'\n"
                '[desktop]\nenabled = true\n[agents.claude]\ncommand = ["true"]\n'
            )
            config.chmod(0o600)
            env = os.environ.copy()
            env.update({name: "1" for name in LIVE_FLAGS})
            env["PCBRIDGE_CONFIG"] = str(config)
            result = subprocess.run(
                [sys.executable, "-c", probe, str(ROOT)],
                cwd=ROOT, env=env, text=True, capture_output=True, timeout=60, check=False,
            )
        self.assertEqual(
            result.returncode, 0, f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
        )
        self.assertIn("cli-checks-denied", result.stdout)


if __name__ == "__main__":
    unittest.main()
