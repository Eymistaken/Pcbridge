import os

from ._rust import call


def _by_number(fd):
    return f"/proc/{os.getpid()}/fd/{fd}"


_held = {}


def lock_fd(fd, *, exclusive=True, blocking=True):
    # A lock belongs to an open file, so Rust opens the file once more.
    _held[fd] = call("oscompat.lock", _by_number(fd), exclusive, error=BlockingIOError)


def unlock_fd(fd):
    call("oscompat.unlock", _held.pop(fd))


def restrict_path(path, *, directory=False):
    call("oscompat.restrict", path, error=OSError)


def owned_by_me(path):
    return call("oscompat.is_mine", path)


def private_problem(path):
    return call("oscompat.private_problem", path)


def write_private(path, text):
    call("oscompat.write_private", path, text, error=OSError)


def fsync_directory(path):
    call("oscompat.sync_directory", path, error=OSError)


def pid_alive(pid):
    return call("oscompat.pid_alive", pid)


def process_start_identity(pid):
    return str(call("oscompat.process_start_ticks", pid, error=ProcessLookupError))


def process_started_at(pid):
    return call("oscompat.process_started_at", pid)


def process_owned_by_me(pid):
    return call("oscompat.process_is_mine", pid)


def terminate_group(pid, *, force=False, own_group=False):
    call("oscompat.end_group", pid, force, own_group, error=ProcessLookupError)
