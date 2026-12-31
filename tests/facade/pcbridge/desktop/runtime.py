import threading  # noqa: F401 - patched by tests
from contextlib import contextmanager

from .._rust import call
from . import execution as executionlib
from ._parts import CAPTURE, GATE, INPUT, STATE, TREE, WINDOWS, fake, inside, plain_capability
from .backends.common import SessionStateProvider
from .capabilities import AuthorizationStatus, CapabilitySnapshot, _capabilities
from .safety import SafetyGate


class DesktopRuntime:
    def __init__(self, *, capture_provider, input_provider, accessibility_provider, gate, desktop_state_provider=None,
                 screen_lock_probe=None, user_activity_probe=None, extension_focus_probe=None, execution_lock=None,
                 rate_limit=0, execution_wait_seconds=executionlib.EXECUTION_WAIT_SECONDS, window_provider=None):
        self.capture_provider, self.input_provider = capture_provider, input_provider
        self.accessibility_provider, self.gate = accessibility_provider, gate
        self.window_provider = window_provider if window_provider is not None else accessibility_provider
        self.desktop_state_provider = desktop_state_provider or SessionStateProvider(
            screen_lock_probe=screen_lock_probe, user_activity_probe=user_activity_probe)
        self._extension_focus_probe = extension_focus_probe
        separate = self.window_provider is not accessibility_provider
        self._number = call("runtime.new", {
            "gate": fake(GATE, gate), "capture": fake(CAPTURE, capture_provider),
            "input": fake(INPUT, input_provider), "tree": fake(TREE, accessibility_provider),
            "windows": fake(WINDOWS, window_provider) if separate else None,
            "state": fake(STATE, self.desktop_state_provider),
            "lock": execution_lock and execution_lock.state_dir, "limit": int(rate_limit or 0)})

    def _ask(self, name, *args):
        return call(f"runtime.{name}", self._number, list(args), error=RuntimeError)

    def capabilities(self, *, refresh=False):
        from unittest import mock

        from . import apps

        probe = self._extension_focus_probe
        if probe is None:
            raw = self._ask("capabilities", refresh)
        else:
            def answer():
                try:
                    return bool(probe())
                except Exception:  # noqa: BLE001 - no answer is no
                    return False
            with mock.patch.object(apps, "extension_focus_available", answer):
                raw = self._ask("capabilities", refresh)
        return CapabilitySnapshot(_capabilities(raw["capabilities"]), _capabilities(raw["last_operations"]),
                                  AuthorizationStatus(**raw["authorization"]))

    def record_capability_operation(self, capability):
        self._ask("record", capability.name, plain_capability(capability))

    def invalidate_capabilities(self):
        self._ask("forget_capabilities")

    def start_capture(self, *, cursor=None):
        return self._ask("start_capture", cursor)

    def stop_capture(self):
        self._ask("stop_capture")

    def refresh_capture_deadline(self):
        self._ask("follow_grant")

    def close_capture_if_locked(self):
        self._ask("close_if_ended")

    def touch_grant(self, token=None):
        return self._ask("touch")

    @contextmanager
    def write_sequence(self, tool):
        with inside("runtime.write", self._number, [tool]) as guard:
            yield guard

    def release_resources(self):
        self._ask("release")

    def close(self):
        self._ask("close")


def select_capture_provider(cfg, gate):
    from .backends.rust import RustCaptureProvider

    return RustCaptureProvider(cfg, gate=gate)


def select_input_provider(cfg, gate):
    from .backends.rust import RustInputProvider

    return RustInputProvider(cfg, gate=gate)


def select_accessibility_provider(cfg, gate):
    from .backends.rust import RustAccessibilityProvider

    return RustAccessibilityProvider(cfg, gate=gate)


def create_runtime(cfg, *, gate=None, capture_provider=None, input_provider=None, accessibility_provider=None,
                   desktop_state_provider=None, window_provider=None):
    from . import compositor

    state = desktop_state_provider or SessionStateProvider()
    gate = gate if gate is not None else SafetyGate(cfg, state_provider=state)
    if window_provider is None and compositor.current().kind == "hyprland":
        from .platforms.linux.hyprland_windows import HyprlandWindowProvider

        window_provider = HyprlandWindowProvider()
    return DesktopRuntime(
        capture_provider=capture_provider if capture_provider is not None else select_capture_provider(cfg, gate),
        input_provider=input_provider if input_provider is not None else select_input_provider(cfg, gate),
        accessibility_provider=(accessibility_provider if accessibility_provider is not None
                                else select_accessibility_provider(cfg, gate)),
        gate=gate, desktop_state_provider=state, execution_lock=executionlib.ExecutionLock(cfg.state_dir),
        rate_limit=int(cfg.desktop.max_actions_per_second), window_provider=window_provider)
