import os

from ._rust import ROOT, call, path as _path, seam

LEGACY_REPO_CONFIG = ROOT / "config.toml"


class RuntimeDirError(OSError):
    pass


def _function(name):
    def function():
        return _path(call(f"paths.{name}", error=RuntimeDirError))
    function.__name__ = name
    return function


for _name in ("config_home", "config_file", "state_home", "cache_home", "data_home", "socket_path"):
    globals()[_name] = _function(_name)


@seam("paths.runtime_base")
def runtime_base():
    return _path(call("paths.runtime_base"))


def runtime_dir(create=False):
    return _path(call("paths.runtime_dir", create, error=RuntimeDirError))


def log_dir(state_dir=None):
    return (state_dir or state_home()) / "log"  # noqa: F821


def legacy_known():
    """Tests put another file in the place of the checkout's config.toml."""
    os.environ["PCBRIDGE_TEST_LEGACY_CONFIG"] = str(LEGACY_REPO_CONFIG)
