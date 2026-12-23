from ._rust import call, seam

DEBIAN, ARCH, FEDORA, NIXOS = "debian", "arch", "fedora", "nixos"
FAMILY_NAMES = {DEBIAN: "Debian", ARCH: "Arch", FEDORA: "Fedora", NIXOS: "NixOS"}
PACKAGES = {need: tuple(" ".join(names) for names in families) for need, families in call("distro.facts")}


def os_release(text=None):
    return call("distro.release", text or "")


def detected_family(text=None):
    return call("distro.detect", text or "") or ""


@seam("distro.family")
def family(os_release=None):
    return call("distro.family") if os_release is None else detected_family(os_release) or DEBIAN


def package_manager(fam=None):
    return call("distro.package_manager", fam or family()) or ""


def packages(*needs, fam=None):
    return call("distro.packages", list(needs), fam or family())


def tesseract_language_package(lang, fam=None):
    return call("distro.tesseract_package", lang, fam or family())


def tesseract_language(locale_language):
    return call("distro.tesseract_language", locale_language) or ""


def install_argv(names, fam=None):
    return call("distro.install_argv", list(names), fam or family())


def install_command(*needs, fam=None, raw=()):
    return call("distro.install_command", list(needs), list(raw), fam or family())
