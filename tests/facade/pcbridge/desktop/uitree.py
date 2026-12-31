from dataclasses import dataclass, field

from .._rust import call
from .errors import DesktopError

MIN_ID, BACKEND = 4, "linux.atspi"
NO_ACTION, KEYBOARD_ONLY = "no action", "editable by keyboard only"


class UiTreeError(RuntimeError):
    def __init__(self, message, code=None):
        super().__init__(message)
        self.code = code


@dataclass(frozen=True)
class Node:
    node_id: str
    path: list[int]
    role: str
    name: str
    states: list[str]
    actions: list[str]
    editable: bool
    depth: int
    ref: str = ""
    digest: str = ""

    @property
    def clickable(self):
        return bool(self.actions)

    @property
    def keyboard_only(self):
        return not self.editable and "editable" in self.states

    def describe(self):
        return describe(Dump("", "", [self])).splitlines()[2].strip()


@dataclass
class Dump:
    app: str
    window: str
    nodes: list[Node]
    truncated: bool = False
    by_id: dict[str, Node] = field(default_factory=dict)
    backend: str = BACKEND
    snapshot: str = ""
    app_bus: str = ""
    app_pid: int = 0
    scope: str = "window"
    window_ref: str = ""
    same_name: int = 1


@dataclass(frozen=True)
class Window:
    app: str
    title: str
    role: str = ""
    active: bool = False
    children: int = 0
    app_bus: str = ""
    app_pid: int = 0
    ref: str = ""
    stable_id: str = ""

    address = property(lambda self: self.ref.removeprefix("hyprland:"))
    identity = property(lambda self: (self.ref, self.stable_id, self.app_pid, self.app))

    @property
    def label(self):
        return f"{self.app} — {self.title}" if self.title else self.app


class UiTree:
    """The last list and the ids in it; the provider does the rest."""

    def __init__(self):
        self._last = None

    def resolve(self, node_id):
        if self._last is None:
            raise UiTreeError("ui_dump has not been called yet; the ids come from its list.", "ELEMENT_STALE")
        return self._last.by_id[_asked("find", _raw_dump(self._last), str(node_id))["id"]]


def _asked(name, *args):
    try:
        return call(f"tree.{name}", *args)
    except DesktopError as exc:
        raise UiTreeError(exc.message, exc.code) from exc


def _node(raw):
    return Node(raw["id"], [], *(raw[key] for key in ("role", "name", "states", "actions", "editable", "depth", "ref",
                                                      "digest")))


def _dump(raw, backend=BACKEND):
    nodes = [_node(n) for n in raw["nodes"]]
    return Dump(raw["app"], raw["window"], nodes, raw["truncated"], {n.node_id: n for n in nodes}, backend,
                raw["snapshot"], app_pid=raw["app_pid"], same_name=raw["same_name"])


def _raw_dump(dump):
    return {"app": dump.app, "window": dump.window, "truncated": dump.truncated, "snapshot": dump.snapshot,
            "app_pid": dump.app_pid, "same_name": dump.same_name,
            "nodes": [{"id": n.node_id, "role": n.role, "name": n.name, "states": list(n.states),
                       "actions": list(n.actions), "editable": n.editable, "depth": n.depth, "ref": n.ref,
                       "digest": n.digest} for n in dump.nodes]}


def _window(raw):
    raw = dict(raw)
    return Window(title=raw.pop("window"), **raw)


def dump_from_response(resp, backend=BACKEND):
    return _dump(_asked("read_dump", resp), backend)


def windows_from_response(resp):
    return [_window(raw) for raw in _asked("read_windows", resp)]


def describe(dump):
    return call("tree.describe", _raw_dump(dump))


def describe_windows(windows):
    from ._parts import window

    return call("tree.describe_windows", [window(w) for w in windows])


def _to_nodes(raw):
    return dump_from_response({"nodes": raw}).nodes
