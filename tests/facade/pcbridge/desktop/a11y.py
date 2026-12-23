from .._rust import call

MARKER = "a11y-enabled-by-pcbridge"


def is_enabled():
    return call("a11y.is_enabled")


def enable_for_grant(state_dir):
    return call("a11y.enable_for_grant", state_dir)


def restore(state_dir):
    return call("a11y.restore", state_dir)
