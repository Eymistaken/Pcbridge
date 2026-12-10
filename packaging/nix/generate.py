#!/usr/bin/env python3
"""Write a release's two Nix files: the pinned one and the self-updating one.

    packaging/nix/generate.py --tag v2.12.0 --dist dist/ [--repo OWNER/NAME]

writes into --dist:

    pcbridge-v2.12.0.nix   the release, every file it uses pinned by sha256:
                           the release's Linux wheel (with the native helper)
                           and, for each Python in PYTHONS, one PyPI wheel of
                           every dependency at the version
                           packaging/constraints.txt pins
    pcbridge.nix           the same name in every release: builds the newest
                           release's pinned file (packaging/nix/latest.nix
                           says how and what that trades)

The wheel's sha256 is computed here; the dependencies' come from PyPI's JSON
API over HTTPS. A dependency without a usable wheel for a Python version
leaves that version out of the file; with none for any version it fails.
Standard library only, so it runs on a bare release runner.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PYTHONS = ("3.12", "3.13", "3.14")
PYPI = "https://pypi.org/pypi/{name}/{version}/json"
USER_AGENT = "pcbridge-release"
# glibc version of each legacy manylinux name.
LEGACY_MANYLINUX = {"manylinux1": (2, 5), "manylinux2010": (2, 12), "manylinux2014": (2, 17)}
SAFE = re.compile(r"^[A-Za-z0-9._~:/%+=-]+$")


def read_constraints(path: Path) -> list[tuple[str, str]]:
    """(name, version) of every `name==version` line."""
    pins = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        m = re.fullmatch(r"([A-Za-z0-9._-]+)==([A-Za-z0-9.+!-]+)", line)
        if not m:
            raise SystemExit(f"{path}: not an exact pin: {line!r}")
        pins.append((m.group(1), m.group(2)))
    return pins


def _glibc(plat: str) -> tuple[int, int] | None:
    """The glibc a manylinux x86_64 platform tag needs; None for any other tag."""
    if not plat.endswith("_x86_64"):
        return None
    base = plat[: -len("_x86_64")]
    if base in LEGACY_MANYLINUX:
        return LEGACY_MANYLINUX[base]
    m = re.fullmatch(r"manylinux_(\d+)_(\d+)", base)
    return (int(m.group(1)), int(m.group(2))) if m else None


def rank(filename: str, python: str) -> tuple | None:
    """How well a wheel fits CPython `python` ("3.13") on x86_64 glibc Linux.

    Lower is better, the order pip picks in: the version's own ABI, then the
    stable ABI (the newest one it supports), then a pure wheel. Among equals
    the newest manylinux glibc wins, as with pip. None: it does not fit.
    """
    if not filename.endswith(".whl"):
        return None
    parts = filename[:-4].split("-")
    if len(parts) not in (5, 6):
        return None
    pys, abis, plats = (set(p.split(".")) for p in parts[-3:])
    minor = int(python.split(".")[1])
    glibcs = [g for g in map(_glibc, plats) if g]
    if "any" in plats:
        platform_rank, glibc = 1, (0, 0)
    elif glibcs:
        platform_rank, glibc = 0, max(glibcs)
    else:
        return None
    cp = f"cp3{minor}"
    if cp in pys and cp in abis:
        kind = (0, 0)
    elif "abi3" in abis and (stable := [int(p[3:]) for p in pys if re.fullmatch(r"cp3\d+", p)]) \
            and min(stable) <= minor:
        kind = (1, -max(v for v in stable if v <= minor))
    elif "none" in abis and (pys & {"py3", f"py3{minor}", cp}):
        kind = (2 + platform_rank, 0)
    else:
        return None
    return (*kind, -glibc[0], -glibc[1], filename)


def pick(files: list[dict], python: str) -> dict | None:
    """The PyPI file entry (filename, url, digests) pip would install, or None."""
    ranked = [(r, f) for f in files if f.get("packagetype") == "bdist_wheel"
              and (r := rank(f["filename"], python)) is not None]
    return min(ranked, key=lambda rf: rf[0])[1] if ranked else None


def pypi_files(name: str, version: str) -> list[dict]:
    req = urllib.request.Request(PYPI.format(name=name, version=version), headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.load(resp)["urls"]


def resolve(pins: list[tuple[str, str]], pythons=PYTHONS, files_of=None) -> tuple[list[dict], dict]:
    """(wheels every Python shares, {python: its own wheels}) as {url, sha256}.

    A Python for which some pin has no wheel is left out, with a warning.
    """
    files_of = files_of or pypi_files
    chosen: dict[str, list[dict]] = {p: [] for p in pythons}
    for name, version in pins:
        files = files_of(name, version)
        for py in list(chosen):
            f = pick(files, py)
            if f is None:
                print(f"warning: {name}=={version} has no wheel for Python {py}; "
                      f"the Nix file leaves Python {py} out", file=sys.stderr)
                del chosen[py]
                continue
            chosen[py].append({"url": f["url"], "sha256": f["digests"]["sha256"]})
    if not chosen:
        raise SystemExit("no Python version has a wheel for every pinned dependency")
    lists = list(chosen.values())
    common = [w for w in lists[0] if all(w in other for other in lists[1:])]
    own = {py: [w for w in ws if w not in common] for py, ws in chosen.items()}
    return common, own


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def _entry(w: dict) -> str:
    for value in w.values():
        if not SAFE.match(value):
            raise SystemExit(f"refusing to write an unexpected character into Nix: {value!r}")
    if not re.fullmatch(r"[0-9a-f]{64}", w["sha256"]):
        raise SystemExit(f"not a sha256: {w['sha256']!r}")
    return f'{{ url = "{w["url"]}"; sha256 = "{w["sha256"]}"; }}'


def release_attrs(version: str, wheel: dict, common: list[dict], own: dict) -> str:
    """The `release` attribute set package.nix is filled with."""
    lines = ["{", f'    version = "{version}";', f"    wheel = {_entry(wheel)};",
             "    # The same dependency wheel for every Python.", "    common = ["]
    lines += [f"      {_entry(w)}" for w in common]
    lines += ["    ];", "    # Each Python's own dependency wheels (compiled for its ABI).", "    python = {"]
    for py, ws in own.items():
        lines.append(f'      "{py}" = [')
        lines += [f"        {_entry(w)}" for w in ws]
        lines.append("      ];")
    lines += ["    };", "  }"]
    return "\n".join(lines)


def render(template: str, *, repo: str, tag: str, version: str, release: str = "") -> str:
    for key, value in (("@REPO@", repo), ("@TAG@", tag), ("@VERSION@", version)):
        if not SAFE.match(value):
            raise SystemExit(f"refusing to write {value!r} into Nix")
        template = template.replace(key, value)
    return template.replace("@RELEASE@", release)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tag", required=True, help="the release tag, vX.Y.Z")
    ap.add_argument("--dist", required=True, type=Path, help="the release's files; the .nix files go here too")
    ap.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "Eymistaken/Pcbridge"))
    ap.add_argument("--constraints", type=Path, default=ROOT / "packaging" / "constraints.txt")
    args = ap.parse_args(argv)

    found = sorted(args.dist.glob("pcbridge-*-py3-none-linux_x86_64.whl"))
    if len(found) != 1:
        raise SystemExit(f"expected one Linux wheel in {args.dist}, found {len(found)}")
    wheel_path = found[0]
    version = wheel_path.name.split("-")[1]
    wheel = {"url": f"https://github.com/{args.repo}/releases/download/{args.tag}/{wheel_path.name}",
             "sha256": sha256_of(wheel_path)}
    common, own = resolve(read_constraints(args.constraints))
    attrs = release_attrs(version, wheel, common, own)
    pinned = args.dist / f"pcbridge-{args.tag}.nix"
    pinned.write_text(render((HERE / "package.nix").read_text(encoding="utf-8"), repo=args.repo,
                             tag=args.tag, version=version, release=attrs), encoding="utf-8")
    latest = args.dist / "pcbridge.nix"
    latest.write_text(render((HERE / "latest.nix").read_text(encoding="utf-8"), repo=args.repo,
                             tag=args.tag, version=version), encoding="utf-8")
    print(f"{pinned}: {len(common)} shared wheels; Python " + ", ".join(
        f"{py} ({len(ws)} own)" for py, ws in own.items()))
    print(latest)
    return 0


if __name__ == "__main__":
    sys.exit(main())
