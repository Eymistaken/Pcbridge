"""Which shell runs shell_run and shell_run_background, and how.

`bash -lc COMMAND` by default, what pcbridge always ran. `[shell] program`
picks another one, which is run as `PROGRAM -c COMMAND`.
"""

from __future__ import annotations


def argv(command: str, program: str = "") -> list[str]:
    """The argv that runs `command` in the configured shell."""
    choice = (program or "").strip()
    if not choice or choice.lower() == "bash":
        return ["bash", "-lc", command]
    return [choice, "-c", command]
