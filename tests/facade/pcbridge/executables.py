from ._rust import call, path as _path

WELL_KNOWN_DIRS = tuple(call("executables.well_known"))


def nvm_bin_dirs():
    return [_path(folder) for folder in call("executables.nvm_folders")]


def find_executable(name, path=None):
    return _path(call("executables.find", name, path))


def not_found_message(agent, name, config_path):
    return call("executables.not_found", agent, name, str(config_path))
