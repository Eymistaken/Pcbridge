import os
import signal
import subprocess
from pathlib import Path

from .. import paths as pathslib
from .._rust import call, seam

STATE_FILE = "grant-notice.json"


def _state_path():
    base = pathslib.runtime_base()
    return base / "pcbridge" / STATE_FILE if base else None


@seam("notice.lock_now")
def _lock_now():
    raise NotImplementedError


@seam("notice.sends_actions")
def _notify_send_has_actions():
    raise NotImplementedError


@seam("notice.stays")
def lasting():
    return call("notice.stays")


def show(title, body):
    call("notice.show", title, body)


@seam("notice.is_shown")
def shown():
    return call("notice.is_shown")


@seam("notice.close")
def close():
    return call("notice.close")
