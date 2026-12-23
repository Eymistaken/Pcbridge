#!/usr/bin/env bash
# Build pcbridge-native (the desktop helper) and pcbridge-ui (setup's screen)
# as RELEASE and put them where the Python package finds them.
#
#   scripts/build-native.sh           build, verify, install under pcbridge/_native/<target>/
#   scripts/build-native.sh --check   only check the build requirements
#
# Why release: in a debug build PNG encoding is ~9 times slower
# (measured 2026-09-13: ~1755 ms against ~200 ms per monitor).
#
# PCBRIDGE_MAX_GLIBC=2.35 refuses a binary that needs a newer glibc. CI sets
# it: the release helper is built on Debian 12 and has to run on Ubuntu 22.04
# too (docs/native/packaging.md).
#
# Does NOT restart the running service. Running processes keep using the old
# binary (replacing a running file is safe on Linux); the new binary is picked
# up on the next start.
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# The only target: pcbridge runs on x86_64 Linux desktops.
TARGET="x86_64-unknown-linux-gnu"
DEST="$DIR/pcbridge/_native/$TARGET"

missing=()
command -v cargo >/dev/null || missing+=("the Rust toolchain: https://rustup.rs (rust/rust-toolchain.toml selects 1.95.0 by itself)")
command -v pkg-config >/dev/null || missing+=("pkg-config")
pkg-config --exists libpipewire-0.3 2>/dev/null || missing+=("the libpipewire-0.3 headers (with libspa-0.2)")
# Debian keeps libclang under /usr/lib/llvm-*/lib; Arch in /usr/lib; NixOS's
# dev shell (packaging/nix/shell.nix) names it in LIBCLANG_PATH.
if ! ldconfig -p 2>/dev/null | grep -q 'libclang' \
   && ! compgen -G '/usr/lib/llvm-*/lib/libclang*.so*' >/dev/null \
   && ! compgen -G '/usr/lib/libclang.so*' >/dev/null \
   && ! compgen -G "${LIBCLANG_PATH:-/nonexistent}/libclang*.so*" >/dev/null; then
  missing+=("libclang (for the bindgen of the pipewire crate)")
fi
if [ ${#missing[@]} -gt 0 ]; then
  echo "Build requirements are missing:" >&2
  for item in "${missing[@]}"; do echo "  - $item" >&2; done
  echo "System packages (sudo, once):" >&2
  if grep -qsE '^ID=nixos' /etc/os-release; then
    echo "  none on NixOS: run this in the dev shell, nix-shell packaging/nix/shell.nix" >&2
  elif grep -qsE '^ID(_LIKE)?=.*\barch\b' /etc/os-release; then
    echo "  sudo pacman -S --needed libpipewire clang pkgconf" >&2
  else
    echo "  sudo apt install libpipewire-0.3-dev libspa-0.2-dev libclang-dev pkg-config" >&2
  fi
  exit 3
fi
if [ "${1:-}" = "--check" ]; then
  echo "Build requirements are present."
  exit 0
fi
if [ $# -gt 0 ]; then
  echo "usage: scripts/build-native.sh [--check]" >&2
  exit 2
fi

# Build id: the commit, plus -dirty when rust/ has uncommitted changes.
# NO timestamp: two builds from the same source carry the same id.
BUILD_ID="$(git -C "$DIR" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)"
if ! git -C "$DIR" diff --quiet HEAD -- rust 2>/dev/null; then
  BUILD_ID="$BUILD_ID-dirty"
fi
export PCBRIDGE_BUILD_ID="$BUILD_ID"

# From inside `rust/`: rust-toolchain.toml is picked by the working directory,
# so cargo called from the repo root with `--manifest-path` does NOT see it.
(cd "$DIR/rust" && cargo build --release --locked -p pcbridge-native -p pcbridge-ui --target "$TARGET")
BUILT="$DIR/rust/target/$TARGET/release/pcbridge-native"
UI="$DIR/rust/target/$TARGET/release/pcbridge-ui"

# Check the binary before installing it: no debug, test-harness or
# wrong-target build gets in here, and with PCBRIDGE_MAX_GLIBC no build that
# needs a newer glibc. The glibc need is read the way setup reads it
# (pcbridge/native/discovery.py), so the two agree on the number.
INFO="$("$BUILT" --build-info)"
python3 - "$INFO" "$TARGET" "$BUILD_ID" "$BUILT" "$UI" "${PCBRIDGE_MAX_GLIBC:-}" <<'PY'
import json, re, sys
info, target, build_id = json.loads(sys.argv[1]), sys.argv[2], sys.argv[3]
built, max_glibc = sys.argv[4:6], sys.argv[6]
problems, found = [], []
for path in built:
    with open(path, "rb") as binary:
        found += [int(m) for m in re.findall(rb"GLIBC_2\.(\d+)", binary.read())]
need = max(found, default=0)
if found:
    print(f"Needs glibc 2.{need}")
if max_glibc:
    limit = re.fullmatch(r"2\.(\d+)", max_glibc)
    if limit is None:
        problems.append(f"PCBRIDGE_MAX_GLIBC={max_glibc!r} is not a 2.N version")
    elif need > int(limit[1]):
        problems.append(f"needs glibc 2.{need}, newer than PCBRIDGE_MAX_GLIBC={max_glibc}")
if info.get("profile") != "release":
    problems.append(f"profile {info.get('profile')!r}, expected release")
if info.get("test_harness") is not False:
    problems.append("test-harness build: fake backend")
if info.get("target") != target:
    problems.append(f"target {info.get('target')!r}, expected {target!r}")
if info.get("build_id") != build_id:
    problems.append(f"build id {info.get('build_id')!r}, expected {build_id!r}")
if problems:
    sys.exit("built binary rejected: " + "; ".join(problems))
PY

mkdir -p "$DEST"
for BINARY in "$BUILT" "$UI"; do
  TMP="$(mktemp "$DEST/.new.XXXXXX")"
  install -m 0755 "$BINARY" "$TMP"
  mv -f "$TMP" "$DEST/$(basename "$BINARY")"
done
printf '%s\n' "$INFO" > "$DEST/build-info.json"

echo "Installed: $DEST/pcbridge-native"
echo "  $("$DEST/pcbridge-native" --version)"
echo "A running pcbridge keeps the old binary until it restarts; this script"
echo "restarts nothing (\`pcbridge update\` does, once no job is running)."
