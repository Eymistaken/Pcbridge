# Porting pcbridge to a new system

How support for a new operating system, distribution or desktop is added:
the method the KDE/Arch, Hyprland, X11 and Windows work followed, and where
the code for one system lives. The first section applies to any port; the
last one lists what is already known to need work on NixOS.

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
| Shared OS differences (paths, processes, signals) | `pcbridge/oscompat/` |
| Which distribution this is, its package names and install command | `pcbridge/distro.py` |
| What setup installs and checks | `pcbridge/cli/plan.py`, `pcbridge/cli/setupflow.py`, `pcbridge/cli/install.py` |
| Health checks and their fixes | `pcbridge/cli/doctor.py` |
| The uinput permission | `setup_uinput.sh`, and doctor's `--fix` |
| The service units | `systemd/`, looked up by `pcbridge/relay.py` |
| Install and upgrade | `install.sh`, `install.ps1`, `pcbridge/upgrade.py` |
| Finding or fetching the native helper | `pcbridge/native/discovery.py`, `pcbridge/native/fetch.py` |

Code for one system stays apart from the shared code. When a shared module
grows its first system-specific branch, move the system part out in a
commit of its own that only moves code, before the new code lands.

## The method

The Windows port is the worked example: its scope is in
[windows-scope.md](windows-scope.md), its stages in
[windows-port-plan.md](windows-port-plan.md), its numbers in the Windows
sections of [measured-facts.md](measured-facts.md).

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
   runner, the way `ci.yml` runs the Windows suites on a Windows runner and
   a headless KWin in an Arch container.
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

## NixOS: what is known before measuring

None of this is measured yet; it is where pcbridge's assumptions and NixOS
differ, read from the code. Measure each point in stage 0 and record the
result.

- **The distribution family.** NixOS's `/etc/os-release` says `ID=nixos`
  and names no `ID_LIKE`, so `distro.family()` falls back to Debian and
  every hint prints an `apt-get` command. NixOS needs a family of its own
  whose hints are the `configuration.nix` options or `nix-shell` packages
  to add, since there is no imperative install.
- **`/etc` is generated.** `setup_uinput.sh` and doctor's fix write
  `/etc/udev/rules.d/` and `/etc/modules-load.d/`, which NixOS rebuilds
  from its configuration. The same rule
  (`KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"`) has to
  come from `services.udev.extraRules` (or `hardware.uinput.enable`), the
  module from `boot.kernelModules`, the group from
  `users.users.<name>.extraGroups`. Doctor should print that snippet.
- **Prebuilt binaries.** The release's native helper and some wheels are
  linked against `/lib64/ld-linux-x86-64.so.2`, which NixOS does not have
  unless `programs.nix-ld.enable` is set. The helper can instead be built
  from source: `scripts/build-native.sh` needs `pkg-config`,
  `libpipewire-0.3` with `libspa-0.2`, and libclang (the `pipewire` crate
  runs bindgen), all from a `nix-shell` or a flake dev shell. Its libclang
  check looks only in Debian and Arch paths.
- **Fixed paths.** `cli/plan.py` looks for libraries in `/usr/lib*` when
  `ldconfig -p` fails and runs `/usr/bin/python3` for the KDE helper; the
  service units may be looked up in `/usr/lib/systemd/user`. None of these
  exist on NixOS. `~/.config/systemd/user` does.
- **Packaging.** A Nix flake or package (`packaging/nix/`) is the native
  way to install there. Whether to add one, and who maintains it, is the
  maintainer's decision.
- **The desktop backends do not change.** GNOME, KDE Plasma and Hyprland
  on NixOS use the same backends as elsewhere; what differs is how their
  pieces (the GNOME extension, AT-SPI, PipeWire, the portals) are
  installed and found.
