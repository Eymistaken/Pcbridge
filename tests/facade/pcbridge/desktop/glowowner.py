from pathlib import Path

from .._rust import asked, call, seam
from .lease import LeaseToken


@seam("frame.close", ask=lambda owner: owner(Path("/"), Path("/")).close() and None)
@seam("frame.open", ask=lambda owner, token: owner(Path("/"), Path("/")).open(LeaseToken(**token)) and None)
class FrameOwner:
    def __init__(self, state_dir, binary, *, on_exit=None):
        exit_ = on_exit and asked(lambda token: on_exit(LeaseToken(**token)))
        self._number = call("Owner.new", Path(state_dir), Path(binary), exit_)

    @seam("frame.health", ask=lambda health, token: health(LeaseToken(**token)))
    def health(self, token):
        raise NotImplementedError

    def open(self, token, *, timeout=5.0):
        call("Owner.open", self._number, [token, timeout])
        return self.health(token)

    def close(self):
        call("Owner.close", self._number, [])
