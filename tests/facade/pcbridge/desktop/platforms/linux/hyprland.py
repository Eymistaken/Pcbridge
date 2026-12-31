import subprocess  # noqa: F401 - patched by tests

from ... import session  # noqa: F401 - patched by tests
from ...._rust import asked, call, seam


class HyprlandIPCError(RuntimeError):
    pass


@seam("hyprland.query", args=lambda command, as_json: ((command,), {"json_output": as_json}))
def _query(command, *, json_output, env=None):
    return call("hyprland.query", command, error=HyprlandIPCError)


@seam("hyprland.bindings")
def bindings_snapshot(env=None):
    return call("hyprland.bindings")


@seam("hyprland.monitors")
def monitors(env=None):
    return call("hyprland.list", "monitors", error=HyprlandIPCError)


@seam("hyprland.is_locked")
def screen_locked():
    return call("hyprland.is_locked")


@seam("hyprland.focus_context", result=list)
def focus_context():
    return tuple(call("hyprland.focus_context", error=HyprlandIPCError))


@seam("hyprland.focus_exact", args=lambda address, stable: ((address, stable), {"checkpoint": lambda: None}))
def focus_exact(address, stable_id, *, checkpoint):
    call("hyprland.focus_exact", address, stable_id, asked(checkpoint), error=HyprlandIPCError)
