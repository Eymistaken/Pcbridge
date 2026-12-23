from ._rust import call


def facts():
    return call("sysinfo.facts")


def gpu():
    return call("sysinfo.gpu")
