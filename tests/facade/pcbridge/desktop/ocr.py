import json
from dataclasses import asdict, dataclass

from .. import distro as distrolib
from .._rust import RustError, call

ENGINE, RUN_TIMEOUT = "tesseract", 20.0
FUZZY_MIN, FUZZY_WAIT_MIN, MAX_MATCHES = 0.8, 0.85, 10
PIL_AVAILABLE = True


class OcrError(RuntimeError):
    def __init__(self, message, *, missing=False):
        super().__init__(message)
        self.missing = missing


@dataclass(frozen=True)
class Word:
    text: str
    left: int
    top: int
    width: int
    height: int
    conf: float
    line: tuple[int, int, int]


@dataclass(frozen=True)
class Match:
    text: str
    left: int
    top: int
    width: int
    height: int
    conf: float
    exact: bool
    score: float

    @property
    def center(self):
        return self.left + self.width // 2, self.top + self.height // 2


def _ask(name, *args):
    try:
        return call(f"ocr.{name}", *args)
    except RustError as exc:
        problem = json.loads(str(exc))["ocr"]
        raise OcrError(problem["message"], missing=problem["missing"]) from None


def install_hint():
    return distrolib.install_command("tesseract")


def available(langs):
    problem = _ask("available", langs)
    return problem is None, problem["message"] if problem else ""


def _words(raw):
    return [Word(**{**w, "line": tuple(w["line"])}) for w in raw]


def parse_tsv(tsv, factor=1.0):
    return _words(_ask("parse", tsv, factor))


def read_words(png, langs, timeout=RUN_TIMEOUT):
    return _words(_ask("read", png, langs or "", timeout))


def fold(text):
    return _ask("fold", str(text))


def find(words, query):
    return [Match(**m) for m in _ask("find", [asdict(w) for w in words], query)]


def nearest_lines(words, query, limit=5):
    return [Match(**m) for m in _ask("nearest_lines", [asdict(w) for w in words], query)][:limit]


def seen(matches):
    return _ask("is_seen", [asdict(m) for m in matches])
