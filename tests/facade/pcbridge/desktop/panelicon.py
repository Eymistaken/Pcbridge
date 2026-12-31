from .._rust import call, seam

SCHEMA_ID, KEY = "org.gnome.shell.extensions.pcbridge-gorunur", "indicator-mode"
MODES = ("always", "when-granted")
SUPPORTED_FROM = (2, 2)


class PanelIconError(Exception):
    pass


@seam("panelicon.mode")
def get_mode():
    return call("panelicon.mode", error=PanelIconError)


@seam("panelicon.set_mode")
def set_mode(mode):
    if mode not in MODES:
        raise ValueError(f"unknown mode {mode!r}")
    call("panelicon.set_mode", mode, error=PanelIconError)


@seam("panelicon.running_version")
def running_version():
    return call("panelicon.running_version")


def running_supports_mode(version):
    return call("panelicon.is_supported", version)
