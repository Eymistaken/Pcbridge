# Contributing

## Set up

```bash
./install.sh                 # editable install into .venv, native helper if Rust is there
scripts/build-native.sh      # rebuild the native helper (release; never measure a debug build)
```

`pcbridge serve --check` validates a config; `pcbridge serve --no-socket`
runs the daemon in the foreground for debugging.

## Tests

The suites are plain scripts or unittest; pytest is optional.

```bash
./.venv/bin/python tests/test_models.py           # agent resolution and output parsers
./.venv/bin/python tests/test_desktop.py          # desktop logic, sends NO input
./.venv/bin/python tests/test_test_safety.py      # the live-test selector's safety
./.venv/bin/python -m unittest discover -s tests/contracts -t .
./.venv/bin/python -m unittest discover -s tests/integration -t .
for t in gnome-extension/tests/*.js; do gjs -m "$t"; done
(cd rust && cargo test --workspace --locked --no-fail-fast)
```

These non-live suites are hermetic: they do not read your GNOME session,
your monitors or your config (CI runs them with no session at all). Two
contract tests keep the project honest: `test_english_only.py` (no Turkish
in anything a user or model reads) and `test_doc_links.py` (every relative
Markdown link resolves).

`tests/readiness/check.py` answers "can a fresh client use pcbridge right
now, with no manual step": it spawns every registered client command with
realistic environments (`--desktop` also opens and closes the grant).

End to end against a running daemon's HTTP port:

```bash
PCBRIDGE_TEST_PASSWORD=... PCBRIDGE_TEST_STATIC=... PCBRIDGE_TEST_NO_AGENT=1 \
  ./.venv/bin/python tests/test_e2e.py
```

**Always set `PCBRIDGE_TEST_NO_AGENT=1`**: without it section 12 runs a real
`claude -p` and spends quota (it once used up a daily limit).

### Live tests

Real devices are opt-in, one flag per risk:

| Flag | Enables |
|---|---|
| `PCBRIDGE_TEST_CAPTURE=1` | real screenshots (writes images, briefly opens screen sharing) |
| `PCBRIDGE_TEST_INPUT=1` | real uinput keyboard and pointer |
| `PCBRIDGE_TEST_ATSPI=1` | real accessibility reads (and, with INPUT, actions on the test's own windows) |
| `PCBRIDGE_TEST_BATCH=1` | a real batch; needs INPUT too |

```bash
PCBRIDGE_TEST_CAPTURE=1 PCBRIDGE_TEST_INPUT=1 PCBRIDGE_TEST_ATSPI=1 PCBRIDGE_TEST_BATCH=1 \
  ./.venv/bin/python tests/test_desktop.py
PCBRIDGE_TEST_ATSPI=1 PCBRIDGE_TEST_INPUT=1 ./.venv/bin/python -m unittest discover -s tests/live -t .
```

### KDE Plasma and Arch Linux: the test VM

Plasma and Arch are tested in a QEMU/KVM VM, never on the desktop you work
on: input sent inside the VM stays in the VM.

```bash
scripts/dev/arch-vm.sh create      # download and verify the Arch cloud image
scripts/dev/arch-vm.sh start       # boot it headless (VNC and SSH on 127.0.0.1)
scripts/dev/arch-vm.sh provision   # Plasma, GNOME, build tools; log in to Plasma
scripts/dev/arch-vm.sh sync        # copy this checkout to ~/pcbridge in the VM
scripts/dev/arch-vm.sh session '.venv/bin/python tests/live/kde/check_mcp.py'
```

`tests/live/kde/` holds the Plasma probes and the MCP end-to-end check; each
exits without doing anything outside a Plasma session.
`tests/live/kde/headless_smoke.sh` needs no VM session: it starts a virtual
KWin under its own `dbus-run-session` (CI runs it in an Arch container).

### NixOS: the test VM

NixOS is tested in a VM built by Nix itself, with the configuration.nix the
graphical installer writes for Plasma 6 (or GNOME), so input stays in the
VM even when the machine you work on runs NixOS:

```bash
scripts/dev/nixos-vm.sh create     # build the image from the host's <nixpkgs> (Nix and KVM, no sudo)
scripts/dev/nixos-vm.sh fresh      # a throwaway disk over it
PCBRIDGE_VM_DISK=... scripts/dev/nixos-vm.sh start
scripts/dev/nixos-vm.sh put install.sh dist/pcbridge-vX.Y.Z.nix dist/sha256sums.txt
scripts/dev/nixos-vm.sh ssh 'sh install.sh --nix pcbridge-vX.Y.Z.nix'
scripts/dev/nixos-vm.sh sync && scripts/dev/nixos-vm.sh session \
  '~/.local/share/pcbridge/nix/profile/libexec/pcbridge/python3 ~/pcbridge/tests/live/kde/check_mcp.py'
```

`PCBRIDGE_VM_DESKTOP=gnome` selects the GNOME image and
`PCBRIDGE_VM_NIXPKGS=channel:nixos-26.11` another nixpkgs. `install.sh --nix
FILE` installs a local `pcbridge-vX.Y.Z.nix` (checked against a
`sha256sums.txt` beside it); its wheel must be in the VM's store
(`nix-store --add-fixed sha256 WHEEL`) when the URL inside does not exist
yet. On a NixOS host, run the suites from `nix-shell
packaging/nix/shell.nix`, which also has what `build-native.sh` needs.

### The install script: a clean machine each time

The install path is measured from a clean machine with one command, on a
supported desktop (the Arch VM, Plasma) and an unsupported one (a Debian 12
VM with Cinnamon on X11, standing in for Pardus 23). `fresh` puts a
throwaway disk over the provisioned one, so every run starts clean and the
provisioned disk never changes:

```bash
scripts/dev/debian-vm.sh create && scripts/dev/debian-vm.sh start && scripts/dev/debian-vm.sh provision
scripts/dev/debian-vm.sh stop && scripts/dev/debian-vm.sh fresh
PCBRIDGE_VM_DISK=~/.local/share/pcbridge-debian-dev/test.qcow2 scripts/dev/debian-vm.sh start
python -m build --wheel --outdir dist . && (cd dist && sha256sum *.whl > sha256sums.txt)
scripts/dev/debian-vm.sh put install.sh dist/pcbridge-*.whl dist/sha256sums.txt
scripts/dev/debian-vm.sh ssh 'sh install.sh --wheel pcbridge-<version>-py3-none-linux_x86_64.whl --yes'
```

`arch-vm.sh` has the same `fresh` and `put`. Provisioning the Debian VM
installs the desktop and nothing pcbridge needs, so `dpkg -l` before and
after shows exactly what the install added. Run the installer over SSH:
that is also the case where setup has to read the session through
`loginctl`.

### Windows 11: the test VM

The Windows port ([windows-scope.md](windows-scope.md)) is tested in a
Windows 11 VM. Download Microsoft's multi-edition x64 ISO by hand; the
script checks it against the SHA-256 the download page publishes.

```bash
scripts/dev/windows-vm.sh create      # check the ISO; disk, TPM, UEFI vars, answer file
scripts/dev/windows-vm.sh install     # unattended install, about 25 minutes, ends when SSH answers
scripts/dev/windows-vm.sh sync        # copy this checkout to %USERPROFILE%\pcbridge
scripts/dev/windows-vm.sh ssh 'cd /d %USERPROFILE%\pcbridge && .venv\Scripts\python -m unittest tests.contracts.test_oscompat'
scripts/dev/windows-vm.sh session '.venv\Scripts\python scripts\dev\windows\probes\session_probe.py'
```

An SSH logon has no desktop: anything that captures the screen, sends
input or asks for the foreground runs through `session`, in the logged-on
user's session, unelevated. `type` and `key` reach the VM through QEMU
before SSH exists. CI's `windows` job runs the modules listed in
`tests/windows_portable.txt`; add a module there once the stage that ports
what it tests is done (`scripts/dev/windows/probes/run_modules.py` runs
every module on its own and says which pass).

## Testing on your own desktop: the rules

You are on the machine pcbridge controls. uinput clicks and keys go wherever
the focus is: a `type` test can type into your terminal and press Enter.

1. Test input in an empty window first (`gnome-text-editor`).
2. Move first, verify with a screenshot, then click.
3. Emergency stop: `pcbridge lock`, or `pcbridge stop`.
4. Do not start long or repeated input runs without telling the person at
   the machine.
5. After a click, assume the focus moved.
6. A screenshot goes stale: act on its coordinates right away.
7. Never lock the real screen, log out or restart GNOME Shell to test
   something; use a nested or headless shell (`gnome-extension/nested.sh`,
   or `gnome-shell --headless --virtual-monitor WxH` under its own
   `dbus-run-session`). Collect the services it leaves behind
   (`nested.sh --clean`).

## Adding a tool

1. Write it in `pcbridge/tools.py` inside `register()`, and add its four
   hints to `TOOL_HINTS` (registration fails without them). A desktop tool
   also joins `DESKTOP_TOOLS`.
2. Its docstring and `Field(description=...)` are English and say **when**
   to use it, not only what it does. Everything it returns is English too.
3. Plain text returns `str`, trimmed with `jobslib.tail_chars(text, 4000)`;
   a result with images returns `list[ContentBlock]`. Desktop tools declare
   `output_schema=None` and return `ToolResult(..., is_error=True)` with the
   readable text in `content` and stable fields in
   `structuredContent.error`. The permission scope is `pcbridge.desktop`
   for the grant, or `os.capture`, `os.pointer`, `os.keyboard`,
   `os.accessibility`, `os.window`, `os.session` for OS permissions.
4. No call may block for more than 110 s; long work goes to `jm.start()`.
5. Paths go through `_resolve_dir` / `_resolve_file`.
6. A desktop tool passes the gate (`_guard()` / `SafetyGate.check()`) and is
   audited with `gate.audit(...)`: what was done, never the content.
7. A new setting goes into `config.py` (and is actually read) **and** into
   `config.example.toml` with its comment.
8. Add checks to the suites and to `tests/test_e2e.py`.

FastMCP is pinned to 3.4.5; verify `ToolResult` and `output_schema=None`
behavior before changing it.

## Adding an agent

Only `config.toml`; see [configuration.md](../configuration.md#adding-an-agent).

## Do not touch

- `MetadataNormalizer` and `BasicAuthFormShim` in `pcbridge/app.py`: Google's
  OAuth client works only because of them. They are no-ops for others.
- The OAuth logic in `auth.py`, unless the task is about it.
- `[desktop] enabled` defaults to `false`.
- Not solutions: switching to X11, removing `--dangerously-skip-permissions`
  from agent commands, logging secrets, enabling desktop control by default.

## Releasing

The maintainer picks the version and publishes; nothing below publishes on
its own.

1. Bump the version, add the `CHANGELOG.md` entry, commit, and push a
   `vX.Y.Z` tag. `release.yml` builds every asset (Linux wheel and
   packages, the Windows wheel, both native helpers, `install.sh`,
   `install.ps1`, `constraints.txt`, `sha256sums.txt`) and opens a
   **draft** whose body is the install block and GitHub's generated notes.
2. Write the release notes in a file (the `changelog` style: prose, no
   version heading), then put them on the release with the script, never
   by pasting them over the draft's body:

   ```bash
   scripts/release_notes.py publish vX.Y.Z notes.md   # install block on top, then the notes
   gh release edit vX.Y.Z --draft=false               # publish
   ```

   `scripts/release_notes.py compose vX.Y.Z notes.md` prints the body
   without touching GitHub.

The install block has one source, `.github/release-install.md`: the Linux
`curl ... install.sh | sh` command, the Windows `irm ... install.ps1 | iex`
command, and how to install that version on either. Its Windows lines
appear only when the release carries a `*-win_amd64.whl`. If a body is
replaced by hand anyway (from v2.10.0 to v2.10.3 the written notes replaced
the whole draft and the block was lost), the `release-notes` workflow puts
the block back on top when the release is published or edited, once a
day for the five newest releases (editing the v2.10.x bodies started no run
from the "edited" event), or by hand with
`gh workflow run release-notes.yml -f tag=vX.Y.Z`.
`scripts/release_notes.py check vX.Y.Z` says whether a release has it, and
`tests/contracts/test_release_notes.py` checks that a composed body starts
with it.

## Before you push

Lessons that each cost a red CI run or a bad push once:

- **Rust:** `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets --locked -- -D warnings` in
  `rust/`, as `native.yml` runs them. The native workflow fails on
  formatting alone (2.11.1 needed a formatting-only fix after its tag).
- **Chain the commit to the guard tests with `&&`, never `;`**, so a
  failing test stops the commit. A Windows stage was pushed once with a
  failing English-only guard.
- **Scan for secrets:** `config.toml` is not tracked, and neither your
  password nor your static token appears in `git diff`.
- **Known flaky jobs:** *headless KWin smoke (experimental)* and, on
  Windows, `test_keep_awake_applies_without_a_restart` fail now and then; a
  rerun has passed each time. Anything else that fails is a real failure.
- **Documents:** a new or moved Markdown file goes into
  [docs/README.md](../README.md), and `test_doc_links.py` must pass.

## Measurements

A design decision that depends on a measurement is written after the
measurement, not before. Record the result with its number and its reason
in [measured-facts.md](measured-facts.md).
