from ._rust import call


class LoginCheckError(Exception):
    pass


def user():
    return call("loginpw.user")


def verify(password):
    return call("loginpw.verify", password, error=LoginCheckError)
