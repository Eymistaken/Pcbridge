import os

from .._rust import call

GNOME, KDE, HYPRLAND, CINNAMON, XFCE, UNKNOWN = "gnome", "kde", "hyprland", "cinnamon", "xfce", "unknown"
DESKTOP_NAMES = {GNOME: "GNOME", KDE: "KDE Plasma", HYPRLAND: "Hyprland", CINNAMON: "Cinnamon", XFCE: "Xfce"}
X11_KINDS = frozenset({CINNAMON, XFCE})
WAYLAND_KINDS = frozenset({GNOME, KDE, HYPRLAND})


def _given(env):
    return None if env is None else dict(env)


def ensure_session_env(env=None):
    fixed, after = call("session.repair", _given(env))
    (os.environ if env is None else env).update({name: after[name] for name in fixed})
    return fixed


def describe(env=None):
    return call("session.describe", _given(env))


def support_note(env=None):
    return call("session.support_note", _given(env))


def desktop_kind(env=None):
    return call("session.kind", _given(env))


def x11_session(env=None):
    return call("session.is_x11_session", _given(env))


def hyprland_instance(env=None):
    return call("session.hyprland_instance", _given(env))
