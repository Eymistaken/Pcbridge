import math

from ._rust import call

DEFAULT_WORDS = 6


def words():
    return tuple(call("passphrase.words"))


def generate(count=DEFAULT_WORDS):
    return call("passphrase.generate", count)


def bits(count=DEFAULT_WORDS):
    return count * math.log2(len(words()))
