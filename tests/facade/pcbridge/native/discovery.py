import os
from unittest import mock

from .._rust import call, path as _path, seam


@seam("native.discover", args=lambda spec: ((spec,), {}))
def discover_native_binary(spec, *, environ=None, package_root=None):
    given = {} if environ is None else dict(environ)
    if package_root is not None:
        given["PCBRIDGE_TEST_NATIVE_FOLDER"] = str(package_root / "_native")
    with mock.patch.dict(os.environ, given, clear=environ is not None):
        return _path(call("native.discover", spec))


def glibc_needed(path):
    return tuple(call("native.glibc_needed", path) or (0, 0))


def glibc_shortfall(path, have=None):
    return call("native.glibc_shortfall", path, have and list(have[:2]))
