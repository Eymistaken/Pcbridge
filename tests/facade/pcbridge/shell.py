from ._rust import call


def argv(command, program=""):
    return call("shell.argv", command, program)
