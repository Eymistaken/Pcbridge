"""`[shell] program`: which shell shell_run and shell_run_background use."""

from __future__ import annotations

import unittest

from pcbridge import shell


class ShellProgramTests(unittest.TestCase):
    def test_the_default_is_a_login_bash(self) -> None:
        for program in ("", "  ", "bash", "Bash"):
            with self.subTest(program=program):
                self.assertEqual(shell.argv("echo hi", program), ["bash", "-lc", "echo hi"])

    def test_another_program_is_called_with_c(self) -> None:
        self.assertEqual(shell.argv("echo hi", "zsh"), ["zsh", "-c", "echo hi"])
        self.assertEqual(shell.argv("a 'b c'", "/usr/bin/fish"), ["/usr/bin/fish", "-c", "a 'b c'"])


if __name__ == "__main__":
    unittest.main()
