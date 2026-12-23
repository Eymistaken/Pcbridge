from .._rust import asked, call


class ResourceWatch:
    def __init__(self, gate, cleanup):
        self._number = gate._ask("watch", asked(lambda: cleanup() and None))

    def track(self, token):
        call("Watch.track", self._number, token, error=RuntimeError)

    def stop(self):
        call("Watch.stop", self._number)
