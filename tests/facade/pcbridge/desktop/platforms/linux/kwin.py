import os
from contextlib import nullcontext
from pathlib import Path
from unittest import mock

from ...._rust import call, path as _path

SCREENSHOT_SERVICE = "org.kde.KWin.ScreenShot2"
RESTRICTED_KEY = "X-KDE-DBUS-Restricted-Interfaces"
HELPER_ENTRY = "pcbridge-native.desktop"


def _in(folders):
    """KWin's folders are the data folders; here they are the test's."""
    if folders is None:
        return nullcontext()
    return mock.patch.dict(os.environ, XDG_DATA_HOME=str(folders[0]),
                           XDG_DATA_DIRS=":".join(map(str, folders[1:])) or "/nowhere")


def helper_entry(binary):
    return call("kwin.entry", binary)


def data_dirs():
    return [Path(folder).parent for folder in call("kwin.folders")]


def helper_authorized(binary, dirs=None):
    with _in(dirs):
        return _path(call("kwin.allowing_file", binary))


def install_helper_entry(binary, dest_dir=None):
    with _in(dest_dir and [dest_dir.parent]):
        path, changed = call("kwin.allow", binary)
    return Path(path), changed
