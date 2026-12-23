# Installing pcbridge

The desktop tools work on GNOME, KDE Plasma 6 and Hyprland on Wayland, and
on Cinnamon and Xfce on X11; [Supported systems](#supported-systems) has the
versions. Elsewhere they refuse and say why, and the shell, file, tmux and
agent tools still work. Python 3.12 or newer is needed; the install script
offers one when the system's is older.

## 1. Install

### The install script (recommended, no root)

```bash
curl -fsSL https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.sh | sh
```

This runs code from the internet, by design. To read it first, download
it, check it against the release's checksums, then run it:

```bash
base=https://github.com/Eymistaken/Pcbridge/releases/latest/download
curl -fsSLO "$base/install.sh" && curl -fsSLO "$base/sha256sums.txt"
sha256sum -c --ignore-missing sha256sums.txt
less install.sh
sh install.sh
```

The checksum only proves the download is the file the release published;
reading the script is what tells you what it does. The script is a release
asset since 2.6.0; for an older release, run `./install.sh` from a git
checkout (below) or use `--wheel` with a downloaded wheel.

What it does, in order:

1. Refuses to run as root: everything is per user, and `pcbridge setup`
   asks for sudo itself when a package is needed.
2. Finds Python 3.12 or newer (`python3`, `python3.14` ... `python3.12`, or
   the one it installed before). With an older Python it asks where
   pcbridge's Python should come from: on a terminal the arrow keys move
   and Enter picks (the number keys work too); without a terminal, with
   `TERM=dumb` or with `--yes` it is a numbered prompt. The choices:
   1. *(the default, and what `--yes` picks)* a Python for pcbridge only,
      downloaded with [uv](https://github.com/astral-sh/uv) (a fixed
      release, checked against its sha256) into
      `~/.local/share/pcbridge/python`; no root, and the system's
      `python3` is not touched;
   2. the distribution's own package, printed before it runs: on Ubuntu
      22.04 and its derivatives the deadsnakes PPA with `python3.12
      python3.12-venv`, on Fedora `python3.13`. Debian 12 and Pardus 23
      have no official package: use 1, or upgrade the distribution;
   3. quit.

   It never repoints the system `python3` (apt and system tools depend on
   it) and never offers the PPA outside Ubuntu. On KDE Plasma the KWin
   window scripts keep running under the system `python3` in their own
   process.
3. Downloads the release wheel (with a progress bar on a terminal) and
   `sha256sums.txt`, checks the wheel's
   sha256 (and `constraints.txt`, the tested dependency versions), and
   installs it into `~/.local/share/pcbridge/venv`. The desktop extra
   (`Pillow`, which crops and scales the frames) is installed too; it comes
   as a wheel, so nothing is compiled.
4. Hands over to `pcbridge setup` (next section), which detects the machine
   and shows the plan.

Options: `--yes` (no questions; takes every default), `--version vX.Y.Z`
(a release other than the latest), `--wheel FILE` (a wheel on disk, for
example one you built; checked against a `sha256sums.txt` next to it when
there is one), `--python PATH`, and `--uninstall [--purge]` (runs
`pcbridge uninstall`, then moves the venv and the downloaded Python to the
trash; `--purge` also the config and state). Any other option goes to
`pcbridge setup`, for example `--optional none` or `--no-packages`. Piped
from curl, give options after `sh -s --`:

```bash
curl -fsSL https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.sh | sh -s -- --yes
```

Run it again to update or repair: it installs the latest release over the
old one, and setup detects the machine again.

`packaging/install-user.sh WHEEL` still installs a wheel the old way (no
Python offer, no checksum, no detection before setup).

### From the .deb

```bash
sudo apt install ./pcbridge_<version>_<distro>_amd64.deb
pcbridge setup
```

There is one package per distribution release (the bundled venv is bound to
that release's Python). Run `pcbridge setup` as **your own user**, not root.

### On Arch Linux

```bash
sudo pacman -S --needed base-devel git rust clang
git clone https://github.com/Eymistaken/Pcbridge.git && cd Pcbridge/packaging/arch
makepkg -si
pcbridge setup
```

`makepkg` builds the package from the checkout, native helper included, with
the same layout as the `.deb`. Its venv is bound to the Python it was built
with, so the package pins that minor version: when Arch moves to a new
Python, pacman reports that the upgrade breaks pcbridge's dependency.
Rebuild the package (`git pull && makepkg -si`) and upgrade both together.
CI builds the same package and attaches it to each release.

### On NixOS

The same command, as your own user. On NixOS (`ID=nixos` in
`/etc/os-release`) the script installs through Nix instead of a venv:

```bash
curl -fsSL https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.sh | sh
```

1. It downloads the release's `pcbridge-vX.Y.Z.nix` and `sha256sums.txt`
   and checks the file's sha256. That file names the release wheel and
   each dependency at the version `constraints.txt` pins, as a wheel from
   PyPI, every one with its sha256.
2. It builds it with `nix-env` into a profile of pcbridge's own,
   `~/.local/share/pcbridge/nix/profile`, and keeps the file as
   `~/.local/share/pcbridge/nix/pcbridge.nix` for later rebuilds. Nothing
   is compiled: `autoPatchelfHook` points the prebuilt native helper and
   the compiled wheels at your nixpkgs' glibc and PipeWire. Nothing goes
   into `/usr`, and nix-ld is not needed. Your nixpkgs is `<nixpkgs>` (the
   channel); on a system with flakes only, run it with
   `NIX_PATH=nixpkgs=flake:nixpkgs`.
3. It hands over to `pcbridge setup`, which detects NixOS. Everything
   pcbridge runs (tmux, notify-send, wl-clipboard, tesseract with English,
   gtk-launch) comes with the package. The one system-level part,
   `/dev/uinput` for the virtual keyboard and pointer, can only come from
   `/etc/nixos/configuration.nix`. Setup shows these lines and offers to add
   them (**Add them for me**); no new login is needed:

   ```nix
   # pcbridge: /dev/uinput for the virtual keyboard and pointer
   boot.kernelModules = [ "uinput" ];
   services.udev.packages = [
     (pkgs.writeTextDir "lib/udev/rules.d/60-pcbridge-uinput.rules"
       ''KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"'')
   ];
   ```

   After your yes it saves the old file in pcbridge's own backup folder
   (`~/.local/state/pcbridge/backup-...`, with the command to go back;
   nothing extra is left in `/etc/nixos`), adds the lines as a module of
   their own in `imports`, and runs `sudo nixos-rebuild switch`. As a module
   they fit a file that already sets one of these options. Any other change
   waiting in that file applies too. If the rebuild fails, the old file
   comes back. `pcbridge doctor --fix` in a terminal, or **Fix** under
   Health in the terminal UI, does the same later.

   It leaves the file to you when the system does not seem to be built from
   it (a flake somewhere else, pinned sources, `NIXOS_CONFIG`), when it is
   a link into the Nix store, or when its shape is unusual, and says which.
   By hand, add the lines inside its `{ ... }`, or their values to lists you
   already have: Nix refuses the same option twice in one file. `--yes`
   prints the lines and changes nothing in `/etc/nixos`.

OCR languages other than English are offered by setup as elsewhere; on
NixOS they rebuild the profile (`--argstr ocrLanguages eng+tur`), and a
later install or upgrade keeps them. `pcbridge upgrade` builds the newer
release's pinned file into the same profile. `sh install.sh --uninstall`
removes the profile with the rest. From a git checkout, use the dev shell:
`nix-shell packaging/nix/shell.nix --run ./install.sh`.

Releases after 2.11.3 publish two Nix files:

- `pcbridge-vX.Y.Z.nix` is one release, pinned. Every file it fetches is
  checked by sha256, so with the same nixpkgs it builds the same store
  path every time. install.sh and `pcbridge upgrade` use this one.
- `pcbridge.nix` always builds the newest release:
  `https://github.com/Eymistaken/Pcbridge/releases/latest/download/pcbridge.nix`.
  Each evaluation downloads the newest `sha256sums.txt`, takes the pinned
  file's sha256 from it and builds that pinned file. In return for
  following releases, it gives up three things:
  - Reproducibility. Which release it builds depends on when it is
    evaluated. `sha256sums.txt` is fetched without a hash, so evaluation
    is impure: flakes and `--pure-eval` refuse it unless you pass
    `--impure`.
  - Freshness. Nix caches that download for `tarball-ttl` (one hour by
    default), so a new release shows up only after that.
  - Trust. As with install.sh, the root of trust is GitHub over HTTPS:
    whoever can publish a release decides what it builds.

  Pin `pcbridge-vX.Y.Z.nix` where those matter.

### From git

```bash
git clone https://github.com/Eymistaken/Pcbridge.git && cd Pcbridge
./install.sh
```

From a checkout, `install.sh` installs pcbridge into the checkout's own
`.venv` (editable, with the pinned dependencies), builds the native helper
when Rust is installed, and runs `pcbridge setup`. Without Rust, or when
that build fails, setup offers the release's prebuilt helper instead (see
the next section). The root check and the Python offer are the same as
above. `pcbridge update` then pulls (fast-forward only) and restarts the
daemon when idle.

## 2. What `pcbridge setup` does

On a terminal, setup is a screen of its own: a bridge across the top gets
a plank per step, from "this pc" to the agents, and every choice is taken
with the arrow keys, space and Enter, or the mouse. Nothing changes before
Install.

![The setup screen's welcome: what setup found on this computer](images/setup-welcome.png)

1. **Welcome** shows what setup found: the distribution, desktop and
   session, the Python, whether desktop control can work here, and the MCP
   clients on the computer.
2. **Components** lists what is always installed and the optional parts;
   OCR is ticked and marked Recommended.
3. **Clients** ticks Claude Code, Codex and Claude Desktop, and any client
   that is already connected; the others are offered on request. Unticked
   clients are left as they are.
4. **Review** says everything setup will do and shows the exact sudo
   command, with Copy, before anything runs.
5. **Install** runs the steps listed below as rows, each with a spinner, a
   bar, its time and the last thing it did; `l` shows the full output.
   When a package needs sudo, the screen hands the terminal back for the
   password (`sudo -v`) and comes back after it, so pcbridge never sees the
   password; the package manager then runs without a terminal.

   ![The install step: one row per step, each with its time and result](images/setup-install.png)

6. **Shell PATH**, only when `~/.local/bin` is not on `PATH` (Arch, for
   example): setup says why and offers to add one line to the file of your
   login shell (`~/.bashrc`, `~/.zshrc`, or a `fish_add_path` file in
   `~/.config/fish/conf.d/`). The file is backed up first and listed in
   `ROLLBACK.md`; "Leave my files alone" changes nothing.
7. **Ready** names the clients it connected and says what to do next:
   `pcbridge` to check and change things, that desktop control is on and
   `pcbridge` turns it off, where remote access is turned on, and anything
   left to do by hand.

   ![The last screen: the connected clients and the next steps](images/setup-ready.png)

`TEXTUAL_ANIMATIONS=none` keeps the screen still. `--plain`, `--yes`, a run
without a terminal and `TERM=dumb` print the steps instead, as described
below.

Printed, it first detects the machine and shows the plan, once:

```
Found: Linux Mint 21.3 (Debian family) · Cinnamon 6.0.4 · X11 · x86_64
✓ Terminal, files, tmux, coding agents
✓ Desktop control: on; agents open a grant each time. To turn it off, type `pcbridge` (Settings › Desktop).
System packages: nothing to install
Optional components:
  [x] 1. OCR for find_text / wait_for_text (eng): installed
Tool profile: "full"
Enter to go ahead, n to stop:
```

That is a second run; the first one in that live session installed `tmux`,
`xclip` (the clipboard program on X11) and `tesseract-ocr`. On Xfce, which
does not pull in `libpipewire-0.3-0`, setup adds it too: the native helper
links it although X11 capture does not use it (measured on Debian 12 and 13).
On an unsupported desktop the second line says why, for example
`✗ Desktop control: Cinnamon on Wayland is not supported; log in to the
Cinnamon X11 session`, and the tool profile becomes `core`.

On a supported desktop (Arch Linux, KDE Plasma, Turkish locale) the same
part reads:

```
Found: Arch Linux · KDE Plasma 6.7.5 · Wayland · x86_64
✓ Terminal, files, tmux, coding agents
✓ Desktop control: on; agents open a grant each time. To turn it off, type `pcbridge` (Settings › Desktop).
System packages: tmux wl-clipboard  (needs sudo)
Optional components:
  [x] 1. OCR for find_text / wait_for_text (eng + tur): tesseract-data-tur
Tool profile: "full"
Runs: sudo pacman -S --needed --noconfirm tmux wl-clipboard tesseract-data-tur
```

- **Detection**: the CPU architecture, the distribution and its family
  (`/etc/os-release` `ID`/`ID_LIKE`, so Pardus counts as Debian), the
  package manager, the session type and the desktop with its version. Over
  SSH, where the shell has none of the session's variables, it reads the
  user's graphical session through `loginctl` and the user manager's
  environment.
- **System packages** only for what will work here: tmux and `script`
  everywhere, `notify-send` where there is a desktop, and, only where
  desktop control is supported, the clipboard programs, the AT-SPI bus
  (`at-spi2-core`, which the native helper reads the accessibility tree
  from) and, on KDE Plasma, the system python's GObject bindings for the
  KWin window scripts. The package names come from one table
  (`pcbridge/distro.py`) for the Debian, Arch and Fedora families
  (Fedora is untested).
- **Optional components**, a checklist shown only where desktop control is
  supported: OCR for `find_text` / `wait_for_text`, tesseract with English
  plus the locale's language (`LANG=tr_TR.UTF-8` ticks Turkish:
  `tesseract-ocr-tur` on Debian, `tesseract-data-tur` on Arch,
  `tesseract-langpack-tur` on Fedora). Type its number to untick it.
  `[desktop] ocr_languages` then becomes `eng+tur` if it was still `eng`.
- **The tool profile**: on an unsupported desktop `[tools] profile` becomes
  `core`, so clients do not carry desktop tools that would only refuse.
  Setup changes the profile only while it is the default or the value setup
  itself wrote last time (remembered in `~/.local/state/pcbridge/setup.json`);
  a profile you chose stays. When the desktop becomes supported, setup
  returns its own `core` to `full`.
- **The native helper** is skipped when the system's glibc is older than
  the packaged helper needs, and the plan says so: desktop control needs
  the helper, so it is not available there until a helper built on that
  machine (`scripts/build-native.sh`) is named in `[native] binary_path`.
  The release helper needs glibc 2.35, so it runs on Ubuntu 22.04 and
  Debian 12 (the bases of Linux Mint 21 and Pardus 23) and newer; a helper
  built on another machine needs that machine's glibc.
- **A missing native helper is downloaded** where desktop control is
  supported and the installation has none (a git checkout without Rust, or
  a venv that lost it): the plan says "Native helper: downloaded from the
  pcbridge release". Setup takes `pcbridge-native-x86_64-unknown-linux-gnu`
  from this version's release, or the latest release when the checkout is
  newer, checks it against that release's `sha256sums.txt`, runs its
  `--build-info` and a handshake, and only then puts it into
  `pcbridge/_native/`. Nothing is installed when a check fails, and
  `pcbridge doctor --fix` offers it again. A checkout with Rust can build
  its own with `scripts/build-native.sh` instead. Only x86_64 is built, so
  another architecture has nothing to download (see
  [Architectures](#architectures)).

One confirmation covers the plan: Enter goes ahead, `n` stops with nothing
changed (on the screen, Install is that confirmation). `--yes` skips it; without a terminal and without `--yes`, nothing
is installed and the command is repeated at the end. Every command that
needs sudo is printed before it runs. `--optional ocr|none` picks the
components, `--no-packages` installs no system packages.

Then:

1. Installs the system packages of the plan; on Debian a failed install
   refreshes the package lists once and tries again. Where desktop control
   is supported and `Pillow` is missing, it pip-installs `Pillow`.
2. Writes `~/.config/pcbridge/config.toml` (0600) with no password and no
   static token (local clients need neither; remote access stays off until
   you create a password), or migrates a 1.x `config.toml` (the old file stays where it
   was; `--from-config PATH` picks one explicitly).
3. Links `~/.local/bin/pcbridge`, `pcb-shot` and `pcb-do`, and, when Claude
   Code's `~/.claude` exists, `~/.claude/skills/computer-use` to the
   installed computer-use skill. A link there that already leads to a skill
   stays as it is; a broken one is replaced.
4. Writes and enables `pcbridge.socket` and `pcbridge.service` for your user,
   then starts the daemon (only when no job is running and no grant is open).
5. On GNOME, copies the extension; it becomes active at your next login.
   On KDE Plasma, writes two entries to `~/.local/share/applications/`:
   `pcbridge-native.desktop`, which lets KWin give screenshots to the native
   helper (and only to it), and `pcbridge-lock.desktop`, the kill switch, to
   which System Settings > Shortcuts can bind a key. A package installs the
   first one under `/usr/share/applications/` already.
   On Cinnamon, copies the pcbridge applet to
   `~/.local/share/cinnamon/applets/pcbridge@eymistaken/` and adds it to the
   panel (`org.cinnamon enabled-applets`), where Cinnamon loads it at once.
   On Cinnamon and Xfce, writes the same `pcbridge-lock.desktop` for a
   keyboard shortcut. The grant frame needs nothing installed there: the
   native helper draws it.
6. Registers Claude Code (user scope), Codex and Claude Desktop, keeping
   other entries and Codex's per-tool approval settings.
7. Writes the shell aliases (`bridgekilit`, `bridgeac`, `bridgekapat`,
   `bridgedurum`) in a marked block of `~/.bashrc`.
8. Checks that a fresh client gets every tool of the profile.

It ends with a summary: what works, what does not and why, and a reminder
that re-running it after a system or desktop update detects everything
again. Re-running is update and repair; `pcbridge doctor --fix` offers the
missing system packages and optional components again.

If `~/.local/bin` is not on your `PATH` (Arch's default profile leaves it
out), setup says so: the MCP clients use full paths and work anyway, but
typing `pcbridge` needs one line in your shell's file. On a terminal setup
offers to add it (backed up, listed in `ROLLBACK.md`) and changes nothing
without a yes; with `--yes` or without a terminal it only prints the line.

Everything it replaces is backed up under
`~/.local/state/pcbridge/backup-<time>/` with a `ROLLBACK.md` of exact
commands. `pcbridge uninstall` undoes it.

## 3. Desktop control (on after setup)

Since 2.10.0 `pcbridge setup` turns desktop control on (`[desktop] enabled =
true`) in the config it creates on a supported desktop. An agent still opens
a time-limited grant with `desktop_unlock` before each use, and `pcbridge
lock` closes it at once. To turn desktop control off, type `pcbridge` and use
Settings › Desktop, or run `pcbridge set desktop.enabled false`. An existing
config keeps its value: an update never turns it on or off. Without the key,
for example in a config written by hand, desktop control is off.

Virtual input needs `/dev/uinput` for your user. The package installs a udev
rule; for a user install:

```bash
pcbridge doctor           # the /dev/uinput line prints the exact sudo commands
```
 OCR (`find_text`, `wait_for_text`) needs tesseract;
`pcbridge setup` offers it in its checklist, and `pcbridge doctor --fix`
offers it again when it is missing.

On GNOME, log out and back in once so the new extension loads; the panel
icon then shows pcbridge's state and the kill switch. On KDE Plasma nothing
waits for a login. Screen capture there needs the native helper (every
package and release wheel has it; a git install builds it when Rust is
installed and downloads the release's otherwise). While a grant is open, pcbridge draws a white
frame around every screen, shows a notification with a "Lock now" button and turns on Qt accessibility, so `ui_dump` sees Qt
applications; the end of the grant closes the one and restores the other.

On Hyprland, the native helper, a session-bound idle watcher, authoritative
screen-lock state, and a freshly presented white frame on every active output
are required for desktop actions. `pcbridge doctor` checks the read-only
prerequisites. No GNOME extension, KWin permission entry, or tray is required.
Unknown lock or idle state and missing frame proof refuse actions, including
when `force=true`.

## 4. Remote access (optional)

Install Tailscale, enable HTTPS certificates for the tailnet, set
`public_url` in the config, then:

```bash
pcbridge remote start       # creates the password the first time, then opens the tunnel
```

Remote clients type a password on the approval page; local clients never use
it, so there is none until you turn remote access on. The first `pcbridge
remote start` asks for it: press Enter for a generated passphrase of six
words (easy to type on a phone), or choose 2 and type your own, at least 12
characters. It asks for your own login password first, since whoever sets
this password gets remote access. The terminal UI's **Remote** page ("Create…"
under Access) and the last step of `pcbridge setup` do the same.

**The password is shown once.** Only its hash is stored, so no file or
command can show it again: save it in a password manager or take a
screenshot before you press Enter. It can be replaced (`pcbridge set
auth.password`, or **Replace password** on the Remote page), never recovered.

Give remote clients `<public_url>/mcp`; they authorize with the password.
The tunnel does not start at login; `pcbridge remote stop` closes it.

## 5. Check

```bash
pcbridge doctor
pcbridge status
```

## Supported systems

The Debian family (Ubuntu 24.04 and 26.04, Zorin OS 18, Debian 12 and 13,
Linux Mint 21), Arch Linux and NixOS. What each was checked with:

| | Status |
|---|---|
| Ubuntu 24.04, Zorin OS 18 (GNOME 46, Wayland) | tested daily |
| Arch Linux, KDE Plasma 6 (Wayland) | tested end to end in a VM; the package builds, installs and passes the suites in CI |
| Arch Linux, Hyprland 0.56.2 (Wayland) | native desktop control and capture tested in a two-output VM, including a 17-case acceptance cohort; physical hardware is untested |
| Arch Linux, GNOME 50 (Wayland) | the extension and screen capture tested in a headless shell |
| NixOS 26.05, KDE Plasma 6.6 (Wayland) | installed through Nix by the install script in a fresh VM; doctor and the MCP desktop checks (capture, input, accessibility, OCR, the grant's Lock now) pass there; the Nix files build in CI on 26.05 and 26.11 |
| Debian 13, Ubuntu 26.04 | the `.deb` builds, installs and passes the suites in CI |
| GNOME 47-49 on Wayland | expected to work, untested; `system_capabilities` reports it |
| Debian 13 and Debian 12 (standing in for Pardus 23), Cinnamon and Xfce on X11 | the desktop checks (capture, input, window focus, lock, idle, grant frame, kill switch) pass through MCP in VMs; X11 is a weaker security model, see [security](security.md) |
| Linux Mint 21.3, Cinnamon 6.0 on X11 (glibc 2.35) | the same checks pass in the live session |
| GNOME or Plasma on X11, Plasma 5, other desktops | desktop tools refuse and say why; everything else works |
| ARM (aarch64) | from a git checkout only; no desktop control, since the native helper is built for x86_64 alone |
| Python | 3.12, 3.13, 3.14 |

`system_capabilities` says so when it sees a version that is expected to
work and untested. X11 is a weaker security model; read
[security.md](security.md) before turning desktop control on there.

## Architectures

Releases are built for x86_64 only: the wheel is tagged `linux_x86_64`,
the packages are `amd64` and `x86_64`, and so is the native helper. On ARM
(aarch64) the install script stops and points to a git checkout, which
installs and runs everything except desktop control. Desktop control needs
the native helper, and none is built for aarch64, so ARM has no desktop
control; the Python paths that drove it there until 2.8 were removed.
Decided with the maintainer (2026-11-13): ARM has no desktop control
until an aarch64 build of the helper exists, which is an item of its own
in [ROADMAP.md](../ROADMAP.md). A helper you build yourself can be named
in `[native] binary_path`, untested.

Restart Claude Desktop and any running Claude Code / Codex session once:
processes started before the install keep their old server until then.

## Upgrading

```bash
pcbridge upgrade            # the latest release, checked and installed
pcbridge upgrade --check    # only say whether one is out (exit code 10 if so)
```

`pcbridge upgrade` (since 2.10.1) asks GitHub for the latest release,
downloads what this installation needs, checks it against the release's
`sha256sums.txt` and installs it the way pcbridge was installed:

- User install: the release wheel, into the same venv. No sudo.
- `.deb` or Arch package: the release's package for this system
  (`pcbridge_<version>_<distribution>_amd64.deb`, chosen from
  `/etc/os-release`, with the Ubuntu base for Zorin, Mint and the like),
  installed with `sudo apt-get install` or `sudo pacman -U`; sudo asks for
  the password itself.
- Git checkout: `git pull --ff-only`.
- NixOS (Nix install): the release's `pcbridge-vX.Y.Z.nix`, built with
  `nix-env` into pcbridge's profile with the OCR languages it has. No sudo.

Then it runs the new version's `pcbridge setup --yes --no-packages
--no-connect --no-aliases`, which refreshes the service, the launchers and
the desktop extension and restarts the daemon once no job runs and the
desktop grant is closed. Settings and client connections are left alone.

The terminal UI checks for a newer release each time it opens (three
seconds at most, answered from a ten-minute cache; nothing is shown without
a network). When one is out, the logo on Home turns into a green arrow
and the bar shows `↑ <version> available` on every tab. A click on the
arrow, or `u`, installs it while the arrow fills; then **Restart to
upgrade** restarts the daemon and the terminal UI into the new version.
`PCBRIDGE_NO_UPGRADE_CHECK=1` turns the check off.

`pcbridge update` is a different, older command: it only loads code that is
already installed into the daemon (for a git checkout it pulls first).
Running the install script again, or installing a downloaded package by
hand, still works too.
