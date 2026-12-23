from base64 import b64decode, b64encode
from dataclasses import dataclass, field
from pathlib import Path

from ._rust import call, path as _path

_FACTS = call("files.facts")
PAGE_MIN, PAGE_MAX, B64_PAGE_MAX = _FACTS["page_min"], _FACTS["page_max"], _FACTS["b64_page_max"]
IMAGE_LONG_EDGE = 1568


class FileToolError(Exception):
    pass


def _ask(name, *args):
    return call(f"files.{name}", *args, error=FileToolError)


def _b64(data):
    return None if data is None else b64encode(data).decode()


@dataclass(frozen=True)
class Snapshot:
    path: Path
    size: int
    sha256: str
    lines: int


def snapshot(path):
    raw = _ask("snapshot", path)
    return Snapshot(**{**raw, "path": Path(raw["path"])})


@dataclass(frozen=True)
class Page:
    snap: Snapshot
    text: str
    first_line: int
    last_line: int
    start: int
    end: int
    starts_mid_line: bool
    ends_mid_line: bool
    next_cursor: str | None
    shown: tuple[str, str] = field(default=("", ""), compare=False, repr=False)

    @property
    def eof(self):
        return self.end >= self.snap.size


def read_page(path, *, start_line=None, cursor=None, max_chars=8000, max_lines=None, snap=None):
    raw = _ask("read_page", path, {"start_line": start_line, "cursor": cursor, "max_chars": max_chars,
                                   "max_lines": max_lines})
    snap = Snapshot(**{**raw["page"]["snap"], "path": Path(raw["page"]["snap"]["path"])})
    return Page(**{**raw["page"], "snap": snap}, shown=tuple(raw["shown"]))


def format_page(page, *, line_numbers=False):
    return page.shown[line_numbers]


def fence_for(text):
    return _ask("fence_for", text)


def number_lines(text, first_line, continues):
    return _ask("number_lines", text, first_line, continues)


def chunk_bytes(max_chars):
    return _ask("chunk_bytes", max_chars)


@dataclass(frozen=True)
class Chunk:
    data: bytes
    start: int
    next_cursor: str | None
    shown: str


def read_chunk(path, *, cursor=None, max_chars=8000, snap=None):
    raw = _ask("read_chunk", path, cursor, max_chars)
    return Chunk(**{**raw, "data": b64decode(raw["data"])})


def format_chunk(chunk):
    return chunk.shown


def atomic_write(path, data, *, expected=None, before=None):
    _ask("write", path, _b64(data), expected, _b64(before))


@dataclass(frozen=True)
class Edit:
    old_text: str
    new_text: str
    replace_all: bool = False


@dataclass(frozen=True)
class EditResult:
    before: bytes
    after: bytes
    replacements: int
    lines: list[tuple[int, int]]
    diff: str


def apply_edits(path, edits):
    raw = _ask("apply_edits", path, edits)
    return EditResult(b64decode(raw["before"]), b64decode(raw["after"]), raw["replacements"],
                      [tuple(pair) for pair in raw["lines"]], raw["diff"])


def trim_diff(diff, limit=4000):
    return _ask("trim_diff", diff, limit)


def image_preview(path, snap=None):
    data, mime, note = _ask("image_preview", path)
    return b64decode(data), mime, note


def staging_path(path):
    return _path(_ask("staging_path", path))


def decode_base64(text):
    return b64decode(_ask("decode_base64", text))


@dataclass(frozen=True)
class Upload:
    path: Path
    staged: int
    done: bool
    sha256: str | None


def upload_chunk(path, data, offset, *, chunk_sha256, final_sha256=None, expected=None, create_only=False):
    raw = _ask("upload_chunk", path, _b64(data), {
        "offset": offset, "chunk_sha256": chunk_sha256, "final_sha256": final_sha256, "expected": expected,
        "create_only": create_only})
    return Upload(**{**raw, "path": Path(raw["path"])})


def search_text(root, query, max_results):
    return _ask("search", root, query, max_results)
