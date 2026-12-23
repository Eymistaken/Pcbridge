import os

from .._rust import call, seam

GNOME, KDE, HYPRLAND, CINNAMON, XFCE, UNKNOWN = "gnome", "kde", "hyprland", "cinnamon", "xfce", "unknown"
DESKTOP_NAMES = {GNOME: "GNOME", KDE: "KDE Plasma", HYPRLAND: "Hyprland", CINNAMON: "Cinnamon", XFCE: "Xfce"}
X11_KINDS = frozenset({CINNAMON, XFCE})
WAYLAND_KINDS = frozenset({GNOME, KDE, HYPRLAND})


def _given(env):
    return None if env is None else dict(env)


def ensure_session_env(env=None):
    fixed, after = call("desk.repair", _given(env))
    (os.environ if env is None else env).update({name: after[name] for name in fixed})
    return fixed


def describe(env=None):
    return call("desk.describe", _given(env))


@seam("session.support_note")
def support_note(env=None):
    return call("desk.support_note", _given(env))


@seam("session.kind")
def desktop_kind(env=None):
    return call("desk.kind", _given(env))


def x11_session(env=None):
    return call("desk.is_x11_session", _given(env))


@seam("session.hyprland_instance")
def hyprland_instance(env=None):
    return call("desk.hyprland_instance", _given(env))


@seam("session.bus_names", result=list)
def _bus_names():
    raise NotImplementedError


@seam("session.hyprctl_instances", args=lambda: (({},), {}))
def _hyprctl_instances(env):
    raise NotImplementedError


@seam("session.xwayland")
def _xwayland():
    raise NotImplementedError


@seam("session.version_of", args=lambda kind: (({},), {}))
def _hyprland_version(env):
    raise NotImplementedError


@seam("session.summary")
def platform_summary(env=None):
    return call("desk.summary", _given(env))
