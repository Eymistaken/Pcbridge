"""Own one exact native frame lease; never authorize input or capture here.

`FrameOwner` serves the desktops where control needs a proven visible frame
(Hyprland, X11). `show_grants` draws the same frame on KDE Plasma, where it
only shows the grant: a frame that cannot be drawn there refuses nothing.
"""

from __future__ import annotations

import contextlib
import logging
from pathlib import Path
import subprocess
import threading
import time
from typing import Callable

from ..native.client import helper_environment
from . import glowstate
from .errors import DesktopError, ErrorCategory, ErrorCode
from .lease import LeaseStore, LeaseToken

log = logging.getLogger("pcbridge.desktop")

# KDE Plasma: how often the lease is read, and the wait after a failed frame.
GRANT_POLL_S = 0.5
FRAME_RETRY_S = 10.0


def _unavailable(code: ErrorCode = ErrorCode.BACKEND_UNAVAILABLE) -> DesktopError:
    return DesktopError(code=code,
        message="The desktop grant could not obtain a visible native frame; control remains closed.",
        category=ErrorCategory.SAFETY, retryable=True,
        suggested_action="Run pcbridge doctor and restore the visible grant frame before granting access again.",
        permission_scope="pcbridge.desktop", backend=_backend())


def _backend() -> str:
    # From the environment alone: an error path must not start processes.
    from . import session

    return "linux.x11.frame" if session.x11_session() else "linux.hyprland.glow"


class FrameOwner:
    """The resident process owns the child and retires only its captured grant.

    Consumers in other processes read the same trusted presentation record.
    They never take ownership of, or restart, an existing grant's frame.
    """

    def __init__(self, state_dir: Path, binary: Path, *, on_exit: Callable[[LeaseToken], None] | None = None) -> None:
        self.directory = state_dir.resolve()
        self.binary = binary.resolve()
        self._lease = LeaseStore(self.directory)
        self._lock = threading.RLock()
        self._process: subprocess.Popen | None = None
        self._token: LeaseToken | None = None
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._closed = False
        self._on_exit = on_exit

    def _valid(self, token: LeaseToken) -> bool:
        snapshot = self._lease.snapshot()
        return snapshot.is_native_eligible() and snapshot.token() == token

    def health(self, token: LeaseToken) -> dict | None:
        return glowstate.read(self.directory, token, binary=self.binary)

    def _retire(self, token: LeaseToken) -> bool:
        try:
            return self._lease.revoke_if(token)
        except OSError:
            log.warning("The frame owner's lease state could not be retired")
            return False

    def _supervise(self, process: subprocess.Popen, token: LeaseToken, stopped: threading.Event) -> None:
        while not stopped.wait(0.1):
            if process.poll() is not None:
                if self._retire(token) and self._on_exit is not None:
                    self._on_exit(token)
                return

    def _stop_process(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=0.5)
            self._thread = None
        process, self._process = self._process, None
        self._token = None
        if process is None:
            return
        # Lease retirement happens first. Give the native owner its fade-out,
        # then bound shutdown even for an unresponsive configured executable.
        try:
            process.wait(timeout=0.8)
        except subprocess.TimeoutExpired:
            process.terminate()
            try:
                process.wait(timeout=0.5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=0.5)

    def open(self, token: LeaseToken, *, timeout: float = 5.0) -> dict:
        if timeout <= 0:
            raise ValueError("frame startup timeout must be positive")
        with self._lock:
            if self._closed:
                raise _unavailable()
            # Check before stopping any previous owner: a delayed request for
            # an obsolete token must not kill a newer owner's visible frame.
            try:
                valid = self._valid(token)
            except OSError:
                raise _unavailable() from None
            if not valid:
                raise _unavailable(ErrorCode.REVOKED)
            if self._token == token and self._process is not None and self._process.poll() is None:
                record = self.health(token)
                if record is not None:
                    return record
                try:
                    self._retire(token)
                finally:
                    self._stop_process()
                raise _unavailable()
            self._stop_process()
            self._stop = threading.Event()
            try:
                self._process = subprocess.Popen(
                    [str(self.binary), "glow-watch", str(self.directory), token.grant_id, str(token.revoke_epoch)],
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    close_fds=True, env=helper_environment(),
                )
                self._token = token
                until = time.monotonic() + timeout
                while time.monotonic() < until:
                    if not self._valid(token):
                        raise _unavailable(ErrorCode.REVOKED)
                    if self._process.poll() is not None:
                        raise _unavailable()
                    record = self.health(token)
                    if record is not None:
                        if not self._valid(token):
                            raise _unavailable(ErrorCode.REVOKED)
                        self._thread = threading.Thread(target=self._supervise,
                            args=(self._process, token, self._stop), name="pcbridge-frame-owner", daemon=True)
                        self._thread.start()
                        return record
                    time.sleep(0.025)
                raise _unavailable()
            except BaseException as error:
                try:
                    self._retire(token)
                finally:
                    self._stop_process()
                if isinstance(error, (OSError, RuntimeError)) and not isinstance(error, DesktopError):
                    raise _unavailable() from None
                raise

    def close(self) -> None:
        with self._lock:
            if self._closed:
                return
            self._closed = True
            try:
                if self._token is not None:
                    self._retire(self._token)
            finally:
                self._stop_process()


async def show_grants(state_dir: Path, binary: Path) -> None:
    """KDE Plasma: draw the frame for every grant, whichever process opened it.

    The daemon runs this for its whole life. The helper ends by itself when
    its grant ends (after the fade-out) or when this process does.
    """
    import anyio

    directory = state_dir.resolve()
    lease = LeaseStore(directory)
    while True:
        try:
            snapshot = await anyio.to_thread.run_sync(lease.snapshot)
            token = snapshot.token() if snapshot.is_native_eligible() else None
        except OSError:
            token = None
        if token is None:
            await anyio.sleep(GRANT_POLL_S)
            continue
        try:
            proc = await anyio.open_process(
                [str(binary), "glow-watch", str(directory), token.grant_id, str(token.revoke_epoch)],
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                env=helper_environment())
        except OSError as exc:
            log.warning("the grant's frame did not start: %s", exc)
            await anyio.sleep(FRAME_RETRY_S)
            continue
        said = b""
        try:
            assert proc.stderr is not None
            async for chunk in proc.stderr:
                said = (said + chunk)[-300:]
            code = await proc.wait()
        except BaseException:
            with contextlib.suppress(ProcessLookupError):   # it just ended by itself
                proc.kill()
            with anyio.CancelScope(shield=True):
                await proc.wait()
            raise
        if code != 0:
            log.warning("the grant's frame ended (%s): %s", code, said.decode(errors="replace").strip())
            await anyio.sleep(FRAME_RETRY_S)
