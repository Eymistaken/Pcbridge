from ._rust import call


class Platform:
    """The facts of Rust's `Platform`."""

    def __init__(self, raw):
        vars(self).update(raw)
        self.family = raw["family"] or ""
        self.glibc = tuple(raw["glibc"] or ())
        self._reason, self._found = raw["unsupported_reason"], raw["found_line"]
        del self.unsupported_reason, self.found_line

    def unsupported_reason(self):
        return self._reason

    def found_line(self):
        return self._found


def detect(env=None, os_release_text=None):
    return Platform(call("platform.detect", None if env is None else dict(env), os_release_text))


def graphical_session(env=None):
    raw = call("platform.graphical_session", None if env is None else dict(env))
    return type("GraphicalSession", (), raw)()


def desktop_name(desktop):
    return call("platform.desktop_name", desktop)


def desktop_version(name):
    return call("platform.desktop_version", name)


def locale_language(*candidates):
    return call("platform.locale_language", next(filter(None, candidates), ""))


def glibc_version():
    return tuple(call("platform.glibc") or ())
