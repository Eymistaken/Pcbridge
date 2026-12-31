"""A test's own objects in the place of the runtime's parts: Rust asks for a
method by its name, and these tables say what that is on the Python side."""

import json
import queue
import threading
from base64 import b64decode, b64encode
from contextlib import contextmanager
from pathlib import Path

from .._rust import asked, call
from .errors import DesktopError, ErrorCategory, ErrorCode, error_from_decision
from .lease import LeaseToken


def fake(table, thing):
    """The number under which Rust asks `thing`."""
    return asked(lambda method, *args: table[method](thing, *args))


def token(value):
    if value is None:
        return None
    return {"grant_id": str(getattr(value, "grant_id", value)), "revoke_epoch": getattr(value, "revoke_epoch", 0)}


def lease(raw):
    return raw and LeaseToken(**raw)


def own(thing, name, *args, default=None, **kw):
    method = getattr(thing, name, None)
    return method(*args, **kw) if callable(method) else default


def allowed(decision):
    if decision is not None and not getattr(decision, "allowed", True):
        raise error_from_decision(decision)


def _check(gate, write, force):
    allowed(gate.check(CHECKED.tool, write=write, force=force))
    return token(own(gate, "last_token")) or {"grant_id": "", "revoke_epoch": 0}


class CHECKED:
    """Rust's gate does not ask for the tool's name; some tests look at it."""
    tool = ""


def _unlock(gate, minutes, reason, by):
    message = gate.unlock(minutes, reason, granted_by=by)
    return [message, token(own(gate, "last_token")) or {"grant_id": "", "revoke_epoch": 0}]


def _touch(gate, raw):
    return (gate.touch(lease(raw)) if raw else gate.touch()) is not False


GATE = {
    "is_enabled": lambda g: bool(getattr(getattr(g, "spec", None), "enabled", False)),
    "needs_frame": lambda g: bool(getattr(g, "requires_frame", False)) and not hasattr(g, "assert_called"),
    "check": _check,
    "verify": lambda g, raw: allowed(g.verify(lease(raw))),
    "check_resources": lambda g, raw: allowed(g.resource_guard(lease(raw))),
    "admitted": lambda g: token(own(g, "last_token")),
    "current_token": lambda g: token(own(g, "current_token")),
    "touch": _touch,
    "unlock": _unlock,
    "grant_info": lambda g, raw: own(g, "grant_info", lease(raw), default={}),
    "lock": lambda g: str(g.lock()),
    "revoke_epoch": lambda g: max(0, int(getattr(g, "revoke_epoch", 0) or 0)),
    "remaining_seconds": lambda g: max(0, int(g.remaining_seconds())),
    "hard_remaining_seconds": lambda g: max(0, int(own(g, "hard_remaining_seconds", default=0))),
    "is_unlocked": lambda g: bool(g.is_unlocked()),
    "status_line": lambda g: own(g, "status_line", default=""),
    "audit": lambda g, event, fields: own(g, "audit", event, **fields) and None,
    "close": lambda g: own(g, "close") and None,
    "state_dir": lambda g: getattr(getattr(g, "cfg", None), "state_dir", None),
}


def _request(client, method, params, binary, timeout):
    kw = {"timeout": timeout}
    if binary or method.startswith(("clipboard.", "accessibility.")):
        kw["binary"] = b64decode(binary)
    response = client.request(method, params, **kw)
    error = getattr(response, "error", None)
    if error:
        # As the client of a real helper names it.
        code, category = error.get("code"), error.get("category")
        code = {"UNKNOWN_METHOD": "UNSUPPORTED"}.get(code, code)
        raise DesktopError(
            code=code if code in ErrorCode.__members__ else "BACKEND_UNAVAILABLE",
            message=str(error.get("message") or code),
            category=category if category in set(ErrorCategory) else ErrorCategory.IPC, retryable=error.get("retryable", False),
            suggested_action=error.get("suggested_action", ""), backend="pcbridge-native")
    return [response.result, b64encode(getattr(response, "binary", b"") or b"").decode()]


def _has(client, feature):
    if feature in (getattr(client, "features", None) or ()):
        return True
    return None if getattr(client, "handshake", None) is None else False


HELPER = {
    "request": _request,
    "start": lambda c: own(c, "ensure_started") and None,
    "has": _has,
    "is_running": lambda c: bool(getattr(c, "is_running", True)),
    "close": lambda c: own(c, "close") and None,
}


def maker(client, factory):
    """How Rust gets a helper: the test's own first, then one of its factory."""
    if client is None and factory is None:
        return None
    given = [client] if client is not None else []

    def make():
        made = given.pop() if given else factory()
        made_clients.append(made)
        del made_clients[:-64]
        return fake(HELPER, made)
    return asked(make)


made_clients = []


def capabilities(found):
    return {name: plain_capability(value) for name, value in found.items()}


def plain_capability(value):
    raw = value.as_dict() if callable(getattr(value, "as_dict", None)) else dict(vars(value))
    raw.pop("name", None)
    return json.loads(json.dumps(raw))


def why(answer):
    usable, reason = answer
    return None if usable else reason


def _recorded(answer):
    """(result, bytes) as Rust gets it, whichever of the two a fake returns."""
    if isinstance(answer, tuple):
        result, data = answer
        if isinstance(data, list):      # the lines of an index
            data = "\n".join(json.dumps(line) for line in data).encode()
        return [result, b64encode(data).decode()]
    return [answer, ""]


def _recording(thing, name, *args):
    method = getattr(thing, name, None)
    if not callable(method):
        raise DesktopError(code=ErrorCode.UNSUPPORTED, message="this capture backend does not record",
                           category=ErrorCategory.CAPABILITY, retryable=False,
                           suggested_action="Use screen_capture for single pictures.", permission_scope="os.capture")
    return _recorded(method(*args))


def _spec(what):
    return int(what) if str(what).isdigit() else what


def _capture(provider, what, folder, edge, pointer, copies, reserved, region):
    from . import capture as capturelib

    kw = {"region": capturelib._region_tuple(region)} if region else {}
    if copies:
        kw["copy_meta_to"] = [Path(p) for p in copies]
    if reserved:
        kw["reserved_dirs"] = [Path(p) for p in reserved]
    shots = provider.capture(_spec(what), out_dir=Path(folder), scale_long_edge=edge, include_pointer=pointer, **kw)
    return [capturelib._raw(shot) for shot in shots]


def _place(monitor, shot, folders):
    return {"monitor": monitor if monitor is None else _spec(monitor), "shot": shot, "dirs": [Path(p) for p in folders]}


def _region(provider, area, monitor, shot, folders):
    from . import monitors

    box, home = provider.resolve_region(*area, **_place(monitor, shot, folders))
    return {"area": list(box), "monitor": monitors._sent([home])[0]}


def _monitors(provider):
    from . import monitors

    return monitors._sent(provider.list_monitors())


def _load(provider, shot, folders):
    from . import capture as capturelib

    return capturelib._raw(provider.load_shot(shot, [Path(p) for p in folders]))


CAPTURE = {
    "token": lambda p: json.loads(json.dumps(p.capability_token(), default=str)),
    "probe": lambda p: capabilities(p.probe_capabilities()),
    "start": lambda p, pointer: json.loads(json.dumps(p.start(cursor=pointer), default=str)),
    "close": lambda p: p.close() and None,
    "is_open": lambda p: bool(p.is_open()),
    "available": lambda p: why(p.available()),
    "backend": lambda p: p.backend_name(),
    "capture": _capture,
    "monitors": _monitors,
    "to_global": lambda p, x, y, monitor, shot, folders, guard: list(
        p.to_global(x, y, **_place(monitor, shot, folders), guard_age=guard)),
    "region": _region,
    "load_shot": _load,
    "keep_history": lambda p, wait: own(p, "keep_buffer", force=wait) and None,
    "recording": _recording,
}


def _button(provider, button, down):
    (provider.mouse_down if down else provider.mouse_up)(button)


def _hold_key(provider, combo, down):
    (provider.key_down if down else provider.key_up)(combo)


def _click(provider, button, count, hold_ms):
    if hold_ms is None:
        provider.click(button, count)
    else:
        provider.click(button, count, hold_ms=hold_ms)


def _pair(value):
    return list(value) if isinstance(value, (list, tuple)) else [0, 0]


def _type(provider, text, raw, restore):
    try:
        note = provider.type_text(text, raw=raw, restore_clipboard=restore)
    except TypeError:       # a keyboard that only records
        note = provider.type_text(text, raw=raw)
    return str(note or "")


INPUT = {
    "token": CAPTURE["token"],
    "probe": CAPTURE["probe"],
    "available": CAPTURE["available"],
    "ensure": lambda p, keyboard, pointer, relative: float(
        p.ensure(keyboard=keyboard, pointer=pointer, relative=relative) or 0.0),
    "position": lambda p: p.position,
    "move_to": lambda p, x, y, smooth: _pair(p.move(x, y)),
    "move_by": lambda p, dx, dy: _pair(p.move_by(dx, dy)),
    "click": _click,
    "drag": lambda p, x, y, to_x, to_y, button: p.drag(x, y, to_x, to_y, button=button) and None,
    "scroll": lambda p, amount, horizontal: p.scroll(amount, horizontal=horizontal) and None,
    "button": _button,
    "key": lambda p, combo: p.key(combo) and None,
    "hold_key": _hold_key,
    "type_text": _type,
    "held": lambda p: list(p.held()),
    "release_all": lambda p: list(own(p, "release_all", default=()) or ()),
    "auto_released": lambda p: list(own(p, "take_auto_released", default=()) or ()),
    "close": lambda p: own(p, "close") and None,
}


def window(value):
    raw = {name: getattr(value, name, default) for name, default in (
        ("app", ""), ("role", ""), ("active", False), ("children", 0), ("app_pid", 0), ("ref", ""), ("stable_id", ""))}
    return {**raw, "window": getattr(value, "title", "")}


def _describe(provider, windows):
    from . import uitree

    return provider.describe_windows([uitree._window(raw) for raw in windows])


WINDOWS = {
    "token": lambda p: json.loads(json.dumps(own(p, "capability_token"), default=str)),
    "available": CAPTURE["available"],
    "focused": lambda p: [str(part or "") for part in p.focused_window()],
    "has_identity": lambda p: callable(getattr(p, "focused_identity", None)) and not hasattr(p, "assert_called"),
    "focused_identity": lambda p: p.focused_identity(),
    "list": lambda p: [window(w) for w in p.windows()],
    "describe": _describe,
}


def _dump(provider, target, interactive_only, max_nodes):
    from . import uitree

    return uitree._raw_dump(provider.dump(target, interactive_only=interactive_only, max_nodes=max_nodes))


TREE = {
    **WINDOWS,
    "probe": CAPTURE["probe"],
    "dump": _dump,
    "click": lambda p, node, action: p.click(node) if action == "click" else p.click(node, action),
    "set_text": lambda p, node, text: p.set_text(node, text),
    "close": lambda p: own(p, "close") and None,
}

_LOCKS = {"known_locked": "locked", "known_unlocked": "unlocked"}

STATE = {
    "screen_lock": lambda p: _LOCKS.get(p.screen_lock().state, "unknown"),
    "idle_ms": lambda p: p.user_activity().idle_ms,
}


def _saved(value):
    return value and [value.mime, b64encode(value.data).decode()]


def _restore(clipboard, raw):
    from .clipboard import Saved

    clipboard.restore(raw and Saved(raw[0], b64decode(raw[1])))


CLIPBOARD = {
    "save": lambda c: _saved(c.save()),
    "put": lambda c, text: c.put_text(text) and None,
    "restore": _restore,
}


class Callables:
    """`focused` and `windows` as functions of their own, as `apps` takes them."""

    def __init__(self, focused, windows):
        self.focused_window = focused
        self.windows = windows or self._unknown

    def _unknown(self):
        raise RuntimeError("the test lists no windows")

    def capability_token(self):
        return None

    def available(self):
        return True, ""


class Guard:
    """The guard of a sequence that Rust runs. Rust waits in it while the body
    of the test's `with` runs, and answers what that asks."""

    def __init__(self):
        self._questions, self._answers = queue.SimpleQueue(), queue.SimpleQueue()

    def _ask(self, *question):
        self._questions.put(question)
        error = self._answers.get()["error"]
        if error:
            raise _refused(error)

    def __call__(self, action):
        self._ask("before", getattr(action, "a", action))

    def admit(self):
        self._ask("check")


def _refused(error):
    from .execution import SequenceRefused

    return SequenceRefused(**error)


@contextmanager
def inside(name, *args):
    """`call(name, *args, body)` around the body of a `with`."""
    guard, entered, ended = Guard(), queue.SimpleQueue(), queue.SimpleQueue()
    failed = []

    def body(said):
        if "waited" in said:
            guard.waited = said["waited"]
            entered.put(None)
        else:
            guard._answers.put(said)
        question = guard._questions.get()
        if question is None and failed:
            raise failed[0]
        return question or []

    def work():
        try:
            call(name, *args, asked(body))
            result = None
        except BaseException as exc:  # noqa: BLE001 - given to the test's thread
            result = exc
        entered.put(result)
        ended.put(result)

    context = threading.Thread(target=__import__("contextvars").copy_context().run, args=(work,), daemon=True)
    context.start()
    refused = entered.get()
    if refused is not None:
        raise _refused(refused.to_dict()) if isinstance(refused, DesktopError) else refused
    try:
        yield guard
    except BaseException as exc:
        failed.append(exc if isinstance(exc, Exception) else RuntimeError(repr(exc)))
        guard._questions.put(None)
        ended.get()
        raise
    guard._questions.put(None)
    result = ended.get()
    if result is not None:
        raise result
