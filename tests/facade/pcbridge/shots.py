from pathlib import Path

from ._rust import call, path as _path
from .config import complete


class ShotStore:
    def __init__(self, cfg):
        self.cfg = cfg
        self._number = call("shots.new", complete(cfg), error=OSError)
        self.dir = Path(self._ask("folder"))

    def _ask(self, name, *args):
        return call(f"shots.{name}", self._number, list(args), error=FileNotFoundError)

    def publish(self, path):
        return tuple(self._ask("publish", path))

    def resolve(self, token):
        return _path(self._ask("find", token))

    def sweep(self):
        return self._ask("sweep")

    def stats(self):
        return tuple(self._ask("counts"))
