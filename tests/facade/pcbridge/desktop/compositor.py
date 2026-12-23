from dataclasses import dataclass

from .._rust import call, seam
from . import session


@dataclass(frozen=True)
class Compositor:
    kind: str
    name: str
    lock_backend: str
    idle_backend: str
    display_backend: str
    focus_backend: str
    search_backend: str
    focus_path: str
    search_path: str


def for_kind(kind):
    raw = call("backends.of", kind)
    return Compositor(kind, raw["name"], raw["lock"], raw["idle"], raw["display"], raw["focus"], raw["search"],
                      raw["focus_path"], raw["search_path"])


GNOME_SHELL, KWIN, HYPRLAND = for_kind(session.GNOME), for_kind(session.KDE), for_kind(session.HYPRLAND)
CINNAMON, XFCE, UNKNOWN = for_kind(session.CINNAMON), for_kind(session.XFCE), for_kind(session.UNKNOWN)


@seam("session.kind", result=lambda compositor: compositor.kind)
def current():
    return for_kind(call("backends.current"))


@seam("session.kind", result=lambda kde: session.KDE if kde else session.GNOME)
def is_kde():
    return current().kind == session.KDE


def is_x11():
    return current().kind in session.X11_KINDS
