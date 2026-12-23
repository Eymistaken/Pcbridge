from .._rust import call

CLICK_ACTIONS = frozenset(call("policy.clicks"))


def check_text_target(*, role, name=None):
    call("policy.check_text_target", role or "", name or "")


def click_target_key(action, args):
    return call("policy.click_target", action, args)


def is_close_combo(keys):
    return call("policy.is_close_combo", keys or "")


def check_key_combo(keys, *, confirm_close=False):
    call("policy.check_key_combo", keys or "", confirm_close)
