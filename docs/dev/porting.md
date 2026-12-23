# Porting pcbridge to a new system

How support for a new operating system, distribution or desktop is added:
the method the KDE/Arch, Hyprland, X11 and NixOS work followed, and where
the code for one system lives. The first section applies to any port; the
last one lists what the NixOS port changed.

Read [CLAUDE.md](../../CLAUDE.md) first, then the parts of
[measured-facts.md](measured-facts.md) that touch what you change.

## Not the maintainer's machine

`CLAUDE.md` is written for the maintainer's desktop. On any other machine:

- **You are still on the machine pcbridge controls.** Everything in
  *Testing on this desktop is dangerous* applies to your desktop too: a
  uinput key goes wherever the focus is. Test input in a VM, or in an empty
  window with the person at the machine watching.
- **Commit as yourself**, not as the maintainer. Work on a branch in your
  fork and open a pull request against `Eymistaken/Pcbridge`; do not push
  to `main`, tag or publish a release. The version number and the release
  are the maintainer's.
- **Your `config.toml` holds your own password and token.** The rules
  about it are the same: never print, log or commit it.
- Facts in `measured-facts.md` were measured on the maintainer's hardware
  and VMs. Where your system measures differently, record your number
  next to theirs with the system it came from; do not overwrite theirs.

## Where the code for one system lives

| Concern | Where |
|---|---|
| Desktop backends (compositor, windows, input routing) | `pcbridge/desktop/platforms/<os>/` |
| The native helper (capture, input, accessibility) | `rust/crates/pcbridge-native/src/platform/<os>/`, shared logic beside it |
| File privacy, file locks, process checks | `pcbridge/oscompat.py` |
| Which distribution this is, its package names and install command | `pcbridge/distro.py` |
| What setup installs and checks | `pcbridge/cli/plan.py`, `pcbridge/cli/setupflow.py`, `pcbridge/cli/install.py` |
| Health checks and their fixes | `pcbridge/cli/doctor.py` |
| The uinput permission | `setup_uinput.sh`, and doctor's `--fix` |
| The service units | `systemd/`, looked up by `pcbridge/relay.py` |
| Install and upgrade | `install.sh`, `pcbridge/upgrade.py` |
| Finding or fetching the native helper | `pcbridge/native/discovery.py`, `pcbridge/native/fetch.py` |
| The screen history and recordings | a stream as GNOME has (`continuous.rs`), or a grabber in `rust/crates/pcbridge-native/src/platform/linux/polled.rs` that takes one frame with the desktop's screenshot call; the layout watch in `recorder/layout.rs`; the desktop's name in `RECORDING_DESKTOPS` (`pcbridge/desktop/recording.py`) |

Code for one system stays apart from the shared code. When a shared module
grows its first system-specific branch, move the system part out in a
commit of its own that only moves code, before the new code lands.

## The method

The NixOS port is the worked example: what it changed is in the last
section, its numbers in
[measured-facts.md](measured-facts.md#nixos-2026-12-10).

1. **A test machine you can throw away.** A VM script under `scripts/dev/`
   (`arch-vm.sh` is the pattern: `create`, `start`, `provision`, `sync`,
   `ssh`, `session`, `fresh`). Input tests run there, never on the desktop
   you work on. `fresh` gives every install test a clean disk.
2. **Measure before deciding (stage 0).** In the VM, before changing code:
   run every suite from *Commands* in `CLAUDE.md`, `./install.sh`,
   `pcbridge setup`, `pcbridge doctor --json`, and the desktop probes
   under `tests/live/`. Write what works, what fails and why, with the
   numbers, into `measured-facts.md` under a dated heading for the system.
3. **A scope document** (`docs/dev/<system>-scope.md`): for each of the 40
   tools, whether it works, works differently or cannot work, and why;
   the security model where it differs. Decisions in it are made after
   the measurement they depend on.
4. **A working plan** (`docs/dev/<system>-port-plan.md`): numbered stages,
   each small enough to finish, test and commit on its own. Strike a stage
   through when its commit lands; keep the plan's numbers out of it (they
   belong in `measured-facts.md`).
5. **Every stage:** the change, the tests that prove it (a new contract
   test for new logic, a live check in the VM for anything that touches
   the desktop), all suites green on the systems that already work, then
   a commit. "It raised no error" is not evidence; a screenshot, a window
   title, `pcbridge doctor` or a fresh process is.
6. **CI.** Add a job for the system when it can run in a container or a
   runner, the way `ci.yml` runs a headless KWin in an Arch container and
   `package.yml` builds against each NixOS release.
7. **Documents.** The support table in the README, the install steps in
   [install.md](../install.md), the limits in [usage.md](../usage.md), and
   a `CHANGELOG.md` entry under *Unreleased*.

Rules that hold for every stage:

- Behavior on the systems that already work does not change.
- Everything a user or a model reads is English
  (`tests/contracts/test_english_only.py`).
- No guessing. When a measurement contradicts the plan, say so, change the
  plan with the reason, then continue.
- Setup steps that need root are printed for the person to run, not run.

## NixOS: what the port changed

The predictions this section held were measured in stage 0 (the numbers:
[measured-facts.md](measured-facts.md#nixos-2026-12-10)). Where they ended up:

- **The family.** `distro.NIXOS` (`ID=nixos`): its package names are
  nixpkgs attributes, and its hints are `configuration.nix` lines
  (`nixos.system_packages_hint`) or, for an OCR language, a rebuild of
  pcbridge's own profile. There is no `apt-get` fallback.
- **Installation is a Nix package.** `packaging/nix/generate.py` writes
  `pcbridge-vX.Y.Z.nix` (the release wheel and PyPI's wheels for the
  pins, by sha256, patched with `autoPatchelfHook`) and the self-updating
  `pcbridge.nix` into every release. install.sh builds the pinned file
  into `~/.local/share/pcbridge/nix/profile`; `install_kind()` is `"nix"`
  for code in `/nix/store`. Neither nix-ld nor a copy into `/usr` is used.
- **`/etc` is generated.** `/dev/uinput` comes from `configuration.nix`
  (`nixos.UINPUT_SNIPPET`): setup offers to add it (`nixos.add_uinput`: a
  backup, a module in `imports`, `nixos-rebuild switch`) and checks the
  device (`nixos.uinput_state`).
  `users.users.<name>.extraGroups` is not used; `uaccess` is enough.
- **Fixed paths.** The KWin helper runs in the interpreter that has
  PyGObject (`apps.kwin_python()`), the Plasma version is read from the
  session's `XDG_DATA_DIRS`, D-Bus services are also looked up in
  `/run/current-system/sw/share`, and `build-native.sh` takes libclang
  from `LIBCLANG_PATH` (set by `packaging/nix/shell.nix`).
- **The desktop backends did not change.** Plasma on NixOS passed the same
  MCP checks as on Arch. GNOME on NixOS was not tested.
