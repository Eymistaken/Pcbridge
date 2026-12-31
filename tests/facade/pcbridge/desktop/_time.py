"""`module.time` of a test, as Rust's clock."""

import sys

from .._rust import Seam, _seams


def clock(module):
    original = sys.modules[module].time
    _seams.append(Seam("clock.monotonic", module, "time", original, None, None, lambda now: now.monotonic()))
    _seams.append(Seam("clock.sleep", module, "time", original, None, None, lambda now, seconds: now.sleep(seconds) and None))
    _seams.append(Seam("clock.sleep", module, "time.sleep", original.sleep, None, None,
                       lambda now, seconds: now(seconds) and None))
