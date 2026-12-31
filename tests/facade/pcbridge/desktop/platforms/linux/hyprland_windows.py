import time
from unittest import mock

from ...._rust import asked, call
from ... import uitree
from ..._parts import window
from ..._time import clock
from ...errors import DesktopError
from . import hyprland

BACKEND = "linux.hyprland-ipc"


def Window(address, stable_id, app, title, app_pid, active=False):  # noqa: N802
    return uitree.Window(app, title, active=active, app_pid=app_pid, ref=f"hyprland:{address}", stable_id=stable_id)


class HyprlandWindowProvider:
    def windows(self):
        return [uitree._window(raw) for raw in call("windows.list")]

    def focused_window(self):
        return tuple(call("windows.focused"))

    def focused_identity(self):
        return call("windows.identity")

    def available(self):
        why = call("windows.available")
        return why is None, why or ""

    capability_token = available

    def describe_windows(self, windows):
        return call("windows.describe", [window(w) for w in windows])

    def activate(self, target, *, checkpoint, deadline=None, application=None):
        from ... import apps

        def ask():
            found = call("windows.activate", target, apps._raw_app(application), asked(lambda: checkpoint() and None),
                         deadline)
            return found and uitree._window(found)
        try:
            if not {"windows", "_focused"} & set(vars(self)):
                return ask()
            with mock.patch.object(hyprland, "_query", self._pretended()):
                return ask()
        except DesktopError as exc:
            if exc.backend == "desktop.budget":
                raise apps.NoTimeLeft(exc.message) from exc
            raise

    def _focused(self):
        raise NotImplementedError

    def _pretended(self):
        """What Hyprland says when a test replaced this provider's own reading."""
        listed = []

        def raw(w):
            return {"address": w.ref.removeprefix("hyprland:"), "stableId": w.stable_id, "pid": w.app_pid,
                    "mapped": True, "class": w.app, "title": w.title}

        def query(command, **_):
            if command == "clients":
                listed.append(1)
                return [raw(w) for w in self.windows()]
            if listed:      # the list asks which of them has the focus
                listed.clear()
                return {}
            focused = self._focused()
            return raw(focused) if focused else {}
        return query


clock(__name__)
_ = time


def capture_region(table):
    """The region, and the check that it is still true."""
    from ... import capture

    region = capture._region_tuple(call("focused.region", None))
    checks = []

    def verify():
        call("focused.region", asked(lambda: checks.append(1)))
    return region, verify
