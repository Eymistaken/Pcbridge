from dataclasses import dataclass
from typing import Protocol

TEXT_MIME = "text/plain;charset=utf-8"
SINGLE_MIME_LIMITATION = "Clipboard restore keeps only the first offered type; other representations are lost."


class ClipboardError(RuntimeError):
    pass


@dataclass(frozen=True)
class Saved:
    mime: str
    data: bytes


class Clipboard(Protocol):
    def save(self): ...
    def put_text(self, text): ...
    def restore(self, saved): ...
