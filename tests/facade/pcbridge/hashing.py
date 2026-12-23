from ._rust import call

PASSWORD_PREFIX, TOKEN_PREFIX = "scrypt$", "sha256$"
SECRET_KEYS = ("password", "static_token")


def _function(name):
    def function(*args):
        return call(f"hashing.{name}", *args)
    function.__name__ = name
    return function


for _name in ("hash_password", "is_password_hash", "verify_password", "token_digest", "is_token_digest",
              "hash_token", "is_token_hash", "verify_token", "is_hashed", "hash_secret", "plaintext_keys"):
    globals()[_name] = _function(_name)


def harden_text(text, reuse=None):
    new, keys = call("hashing.harden_text", text, reuse)
    return new, keys


def harden_file(path):
    return call("hashing.harden_file", path, error=OSError)
