"""`pcbridge attach SESSION`: open a tmux_* session in this terminal."""

from __future__ import annotations

import argparse
import os


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(prog="pcbridge attach",
                                description="Open a live terminal session (tmux_start) in this terminal.")
    p.add_argument("session")
    args = p.parse_args(argv)
    os.execvp("tmux", ["tmux", "attach", "-t", args.session])
    return 1  # pragma: no cover - exec does not return
