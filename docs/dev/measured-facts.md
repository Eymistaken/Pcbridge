# Measured facts

This is pcbridge's hard-won knowledge: things that were **measured** on the
reference machine, not assumed. Each entry keeps the number and the reason,
because in this project "it did not raise an error" is not evidence. When a
design decision below looks odd, the measurement next to it is why.

Reference machine: Zorin OS 18.1 (Ubuntu 24.04, GNOME Shell 46, Wayland),
two 1920x1080 monitors at scale 1.0, keyboard layout `tr+intl`. KDE Plasma
and Arch Linux were measured in the test VM (`scripts/dev/arch-vm.sh`): Arch
with Plasma 6.7.5 (KWin 6.7.5) and GNOME 50.5, Python 3.14, two virtio-gpu
outputs of 1280x800; see [KDE Plasma](#kde-plasma).

The completed development journals were folded into canonical documents;
git history keeps their chronology. Entries below retain the evidence known
at each stage. Later measurements supersede earlier pending-work statements.

## Installation from a clean machine (2026-10-14)

Measured with unreleased code: a wheel built from the checkout (native
helper included, built on the reference machine against glibc 2.39),
installed with `install.sh --wheel FILE` over SSH into throwaway disks
(`fresh`) of the two test VMs. No input went to the reference desktop.

- **Detection.** `platforminfo.detect()` took 35 ms on the reference
  machine; the logind path 8 ms. Under GDM the session's logind `Desktop`
  property is empty, so the desktop name comes from the user manager's
  environment (`systemctl --user show-environment`:
  `XDG_CURRENT_DESKTOP=zorin:GNOME`). That needs `XDG_RUNTIME_DIR`; with
  `env -i` it is missing and `systemctl --user` finds no manager until it
  is set to `/run/user/<uid>`. Over SSH, `XDG_SESSION_TYPE` is `tty` and
  `XDG_CURRENT_DESKTOP` empty (both VMs).
- **The native helper's glibc requirement can be read from the binary.**
  The newest `GLIBC_2.N` string in the 7.4 MB release-built helper is 2.39,
  the same as `objdump -T`; the scan takes 5 ms. A helper built on an older
  system needs less, so the check is per binary and not a fixed number.
- **`plasmashell --version` crashes without a display**: SIGABRT (exit 134)
  over SSH, SIGSEGV (139) with `QT_QPA_PLATFORM=offscreen` (Plasma 6.7.5).
  `/usr/share/wayland-sessions/plasma.desktop` has
  `X-KDE-PluginInfo-Version=6.7.5`, which is where the version is read now.
- **`evdev` has no wheels on PyPI** (2.0.0 has only an sdist; the
  constraints pin 1.9.3), so `pip install pcbridge[desktop]` needs a C
  compiler and the kernel headers. On the clean Debian VM (no gcc) the
  extra failed and the base install went on; on Arch without gcc
  (`pacman -Rdd gcc` on the throwaway disk) setup planned `gcc`, installed
  it and built evdev.
- **Arch does not put `~/.local/bin` on `PATH`**, not even in a login shell
  (`/etc/profile` adds only `/usr/local/{sbin,bin}`). Debian's `~/.profile`
  adds it at login once the directory exists. MCP clients use full paths,
  so only typing `pcbridge` is affected; setup says which case applies.

**Supported desktop: Arch VM, KDE Plasma 6.7.5, Wayland** (Python 3.14.7,
glibc 2.44). Before the run the old pcbridge package and config were
removed and `tmux` and `wl-clipboard` uninstalled. `tesseract` and
`tesseract-data-eng` stayed because `spectacle` depends on them, so on
Plasma OCR needs only a language package. The session language was set to
`tr_TR.UTF-8` with `systemctl --user set-environment` to exercise the
locale (the VM's own is `en_US.UTF-8`). One command,
`sh install.sh --wheel … --yes`, took 34 s: "Found: Arch Linux · KDE Plasma
· Wayland · x86_64" (the version was empty then, see above), installed
exactly `tmux wl-clipboard tesseract-data-tur` (`pacman -Q` before and
after), set `ocr_languages = "eng+tur"`, kept the `full` profile, started
the daemon, installed the KWin entries, and a fresh client got 37 tools in
46 ms. A second run took 3 s and installed nothing. `pcbridge doctor --fix`
after `pacman -R tmux` printed the command without a terminal, and with a
terminal one Enter installed `tmux`. The earlier OCR checklist, the
`--optional` flag, and an interactive sudo password prompt were not run
(the VM user has NOPASSWD sudo).

**Unsupported desktop: Debian 12 VM, Cinnamon 5.6.8 on X11.** Pardus has
no cloud image; Pardus 23 is based on Debian 12, so this stands in for it.
The "generic" image was used, not "genericcloud", on the assumption that the
cloud kernel lacks display drivers (not measured). Provisioning installed
`cinnamon-core lightdm lightdm-gtk-greeter xserver-xorg locales` (1253
packages in all, none of tmux, libnotify-bin, tesseract, gcc or
python3-venv) and `LANG=tr_TR.UTF-8`. Python 3.11.2 without `ensurepip`,
glibc 2.36. logind reported the session as `Type=x11 Desktop=cinnamon`, the
user manager `XDG_CURRENT_DESKTOP=X-Cinnamon`. One command with `--yes`
took 108 s: the script offered the three Python choices and took 1. uv
0.12.21 fetched CPython 3.12.14 (32.7 MiB, 13-14 s) into
`~/.local/share/pcbridge/python`, and the system `python3` stayed 3.11.
The plan said "Found: Debian GNU/Linux 12 · Cinnamon 5.6.8 · X11 · x86_64",
"✗ Desktop control: Cinnamon on X11 is not supported yet", and that the
helper was skipped because it needs glibc 2.39 and the system has 2.36. It
installed `tmux libnotify-bin`, and `dpkg-query` before and after shows
only those plus their dependency `libevent-core-2.1-7`. It set
`profile = "core"`, and a fresh client got 21 tools in 37 ms. `pcbridge
doctor` skipped the desktop checks with one line (16 ok, 3 warnings, 0
failures). The interactive run on a fresh disk (pseudo-terminal, Enter at
the Python choice and at the plan) took 145 s including the scripted
pauses. `install.sh --uninstall --yes` disabled the units and moved the
venv, the Python and uv to the trash with `gio`; the config stayed.

**The release download path** (`cat install.sh | sh -s -- --yes`, v2.5.0
from GitHub) fetched `sha256sums.txt` and the wheel, and the checksum
matched. v2.5.0 has no `constraints.txt`, which the script reported. The
2.5.0 `pcbridge setup` it then ran shows both bugs fixed here: it failed
its readiness check on the `core` config (21 tools against a fixed 37), and
it advised `wl-clipboard python3-gi gir1.2-atspi-2.0 tesseract-ocr` and the
uinput rule on X11.

Not measured: Pardus itself, the Ubuntu 22.04 deadsnakes path, Fedora
(names from the distributions' package lists only), GNOME through the
script, aarch64 (there is no release wheel for it), and the
`releases/latest/download/install.sh` URL, which exists only from the next
release.

## The native helper below glibc 2.39 (2026-11-12)

Measured with the helper at 49fd301 and Rust 1.95.0, in rootless podman
containers (`ubuntu:22.04`, `debian:12`) and the Debian 12 VM. Nothing ran
on the reference desktop.

- **Why the release helper needed 2.39.** Only two imports carry
  `GLIBC_2.39`: `pidfd_spawnp` and `pidfd_getpid`, both weak references
  from Rust std's process spawning. The linker (`.comment`: LLD 22.1.2 from
  Rust's own build) writes their version need without the weak flag
  (`readelf -V`: `GLIBC_2.39 Flags: none`), so the dynamic linker refuses
  the whole binary: on the Debian 12 VM (glibc 2.36) it exited 1 with
  ``version `GLIBC_2.39' not found``. The next newest import is
  `hypot@GLIBC_2.35` (libm, the pointer path).
- **Ubuntu 22.04 cannot build it.** Against PipeWire 0.3.48's headers,
  `libspa` 0.10.1 does not compile (7 errors, none in pcbridge's code). It
  wraps `spa_meta_first` and `spa_meta_region_is_valid` as inline
  functions, which 0.3.48 defines as macros, and it expects
  `spa_video_info_raw` to have `flags` and a `uint64_t modifier` (0.3.48:
  no `flags`, `int64_t modifier`). The headers of 0.3.65 (Debian 12) and
  1.0.5 (Ubuntu 24.04) have all four.
- **Debian 12 builds it, and the result needs only glibc 2.35.** In
  `debian:12` (glibc 2.36, PipeWire 0.3.65, clang 14, gcc 12), `cargo fmt`,
  clippy and the tests in both feature sets (66 test binaries, none failed)
  and `scripts/build-native.sh` passed. The newest symbol version is
  `GLIBC_2.35` (`hypot`); `pidfd_spawnp` and `pidfd_getpid` are weak
  references without a version, because glibc 2.36 has neither. It links
  the same five libraries.
- **That binary runs on Ubuntu 22.04.** In `ubuntu:22.04` (glibc 2.35,
  `libpipewire-0.3-0` 0.3.48), `--version` and `--build-info` exited 0 and
  `ldd` resolved every library. pcbridge's native diagnostics, run with
  CPython 3.12.14 fetched by uv 0.12.21 as `install.sh` does, completed
  the handshake and `capabilities`; every capability was unavailable,
  because a container has no desktop, uinput or session bus. The 20 `pw_*`
  functions the helper imports all exist in libpipewire 0.3.48.
  `glibc_shortfall()` passes it on 2.35 and on 2.36.
- **libpipewire on these systems.** The Debian 12 VM with `cinnamon-core`
  has `libpipewire-0.3-0` 0.3.65 installed (pulled in by
  `xdg-desktop-portal`, `libmutter-11-0` and `wireplumber`), and
  `pipewire.service` runs in its session. On Ubuntu 22.04,
  `xdg-desktop-portal` depends on `libpipewire-0.3-0`. Linux Mint 21 itself
  was not measured.
- **Setup no longer skips it on Debian 12.** A wheel carrying the Debian 12
  build, installed with `install.sh --wheel … --yes` over SSH on a fresh
  disk of the Debian 12 VM (158 s): the plan has no glibc line, and
  `pcbridge doctor` completed the handshake with the installed helper
  (accessibility read and action supported; capture unavailable, X11).
  That desktop has no `readelf` (binutils is not installed), so doctor's
  library line says the list "could not be read"; the handshake shows the
  libraries loaded.
- **The supported desktops still pass with it.** GNOME 46 on the reference
  machine, only in a headless shell on its own session bus with two
  1920x1080 virtual monitors, nothing sent to the real session:
  `capture.monitor` was supported (`linux.mutter.pipewire`, libpipewire
  1.0.5), and `test_capture_parity` (11 tests), `test_capture_region` (2),
  `test_capture_default` (3), the packaging test (5) and the accessibility
  reads (5) passed. `test_mcp_capture_delivery` failed on its own pattern,
  which still expects the Turkish `(birincil)` after the primary monitor;
  the images were delivered. With one 1280x800 virtual monitor the region
  and default tests fail for both backends, as they assume bigger and more
  monitors. KDE Plasma 6.7.5 (Arch VM, glibc 2.44, libpipewire 1.6.9):
  after the old package was replaced by the wheel through `install.sh`
  (72 s), doctor reported `capture.monitor` supported
  (`linux.kwin.screenshot2`), and `tests/live/kde/check_mcp.py` passed with
  0 failures (capture, a click and typing into Kate, OCR, lock); the audit
  log shows the captures went through the helper. Hyprland 0.56.2 (its
  VM): `capture.monitor` supported (`linux.hyprland.image-copy`), and
  `check_native_capture.py` with this binary passed on two outputs,
  including a rotated fractional one, with no input sent.
- **`PCBRIDGE_MAX_GLIBC` in `build-native.sh`.** On the Debian 12 build it
  printed `Needs glibc 2.35`, accepted `2.35`, refused `2.34` and refused
  the malformed `2`; without the variable the script behaves as before.
- **The first CI run of the container jobs** (commit 1c6a284): both
  `debian:12` jobs printed `Needs glibc 2.35` and build `1c6a284419ce`, so
  git read the commit inside the container. The packaging test passed on
  Ubuntu 24.04 against the artifact with only `libpipewire-0.3-0t64`
  installed (the handshake skipped: no session bus), and the three `.deb`
  builds (Ubuntu 24.04, Ubuntu 26.04, Debian 13) installed and passed their
  suites with that helper. The experimental headless KWin smoke failed, as
  it did on the five `main` commits before it.

## The release helper for installations without one (2026-11-13)

Measured on the reference machine with the release build of 1291338
(`pcbridge/_native/x86_64-unknown-linux-gnu/`, 7.4 MB). Nothing touched
the desktop session: the handshake runs in a throwaway state directory.

- **The whole path with the real helper.** A local HTTP server laid out
  like a release (`download/<tag>/sha256sums.txt` and
  `download/<tag>/pcbridge-native-x86_64-unknown-linux-gnu`), then
  `fetch.fetch()` as setup calls it: the checksum, the real `--build-info`,
  the glibc check and a real handshake passed, the file landed in
  `pcbridge/_native/<target>/` with a `build-info.json`, and discovery found
  it (`tests/integration/test_native_fetch_live.py`, 4 tests, 2.1 s). A
  copy with one flipped byte failed the checksum and left nothing behind;
  a shell script posing as the helper failed `--build-info` and left
  nothing behind.
- **The real GitHub release, before any release has the asset.**
  `fetch.fetch(version="2.7.2")` read `v2.7.2`'s `sha256sums.txt`, found no
  `pcbridge-native-*` line, asked the API for the latest release
  (`v2.7.2`, so no second try) and refused in 1.1 s with "no pcbridge
  release (v2.7.2) publishes pcbridge-native-x86_64-unknown-linux-gnu yet;
  install Rust and run scripts/build-native.sh instead". Nothing was
  written. So until a release publishes the asset, setup on a checkout
  without Rust warns and leaves the Python paths in use (2.8.0); after
  their removal such a checkout has no desktop control until it gets a
  helper.

## GNOME window capture from the native frame (2026-11-13)

Measured in a headless GNOME 46 shell on its own session bus with two
1920x1080 virtual monitors, with this checkout's extension loaded from a
private `XDG_DATA_HOME`, enabled in a private dconf, and reading a scratch
grant through `PCBRIDGE_GORUNUR_STATE`. Nothing reached the real session,
and no input was sent.

- **The extension answers with the frame.** `FocusedWindowFrame` returned
  `[true, "io.pcbridge.Probecolor", "io.pcbridge.Probecolor", "probe color",
  750, 476, 420, 160]` for a 420x160 GTK4 window; `busctl introspect` lists
  the method (`bsssiiii`), which is how pcbridge tells a new extension from
  the 2.7.2 one still loaded in the real session.
- **The window shot is exactly that box.** `tests/live/test_window_capture.py`:
  frame (750, 476, 420, 160) became shot `m1-…` with offset (750, 476) and
  size 420x160 on the native helper and on the Python screencast, the
  window's color at its center, `to_global` mapping its center back to the
  window's center, and gnome-screenshot never ran (27 s, most of it the
  shell starting). `test_capture_region` and `test_capture_default` still
  pass in the same shell (5 tests).
- **Two things a test window needs there.** A GTK4 window started before
  `xdg-desktop-portal` is up waited about 25 s for it before mapping
  (`GDK_DEBUG=no-portals` skips that), and a window started without an
  activation token never gets the focus on its own (`focus_window` stayed
  null); `ActivateWindow` through the extension, as `window_focus` does,
  gave it the focus at once.

## Cinnamon and Xfce on X11 (2026-11-13)

Measured with the X11 backend of the native helper (built on Debian 12,
needs glibc 2.35) and wheels from this checkout installed with
`install.sh --wheel`, in VMs only: Debian 12 (glibc 2.36, Cinnamon 5.6.8,
Xfce 4.18 with light-locker 1.8.0) and Debian 13 (glibc 2.41, Cinnamon
6.4.10, Xfce 4.20.1 with xfce4-screensaver 4.18.4) from
`scripts/dev/debian-vm.sh`, and a Linux Mint 21.3 Cinnamon live session
(glibc 2.35, Cinnamon 6.0.4, libnotify 0.7.9, systemd 249) from
`scripts/dev/mint-live-vm.sh`. Every VM had one 1280x800 virtio output. No
input went to the reference desktop.

- **The checks pass.** `tests/live/x11/check_mcp.py` (capture of the
  screen and of a window, `ui_dump`, a click into an editor, typing Turkish
  text through the clipboard and saving it, idle time, the screen lock and
  its refusal, the grant frame on every monitor, the lasting notification,
  the kill switch) ended with 0 failures on all five: Debian 13 Cinnamon
  and Xfce, Debian 12 Cinnamon and Xfce, Mint 21.3 Cinnamon. The kill
  switch was also clicked inside the VMs: the Cinnamon applet's menu item
  (Debian 12), Xfce's "Lock now" (Debian 12, notify-send) and Cinnamon's
  "Lock now" (Mint 21.3, the `busctl` path below). Each closed the grant,
  removed the frame windows and closed the notification.
- **libpipewire.** `cinnamon-core` pulls `libpipewire-0.3-0` in on Debian
  12 (0.3.65) and 13 (1.4.2, `t64`); `xfce4` alone, or with light-locker or
  xfce4-screensaver, does not (apt simulations in `debian:12` and
  `debian:13`: 539 and 676 packages, none of them libpipewire). The Mint
  21.3 Cinnamon ISO's `casper/filesystem.manifest` has `libpipewire-0.3-0`
  0.3.48. Mint 21 Xfce was not measured (no ISO was downloaded for it).
  Setup installs the library where it is missing.
- **The session's variables.** LightDM sessions import `DISPLAY`,
  `XAUTHORITY` and `XDG_CURRENT_DESKTOP` into the user manager, Cinnamon
  also `XDG_SESSION_TYPE`; Xfce on Debian 12 did not. The daemon, started
  by the user manager in the same second as the session, had none of them,
  so the desktop showed as unknown; it now takes them from logind
  (`Display`, `Type`, `Desktop`) and the user manager, again at most every
  2 s while it has no display.
- **The X server.** Both desktops have Composite, MIT-SCREEN-SAVER,
  MIT-SHM, RANDR (1.5 monitors), SHAPE, XFIXES and XTEST, with a 24-bit
  root; Muffin and xfwm4 composite by default, so the frame is the ARGB
  glow. The connector was `Virtual-1` on one boot and `Virtual-2` on the
  next with nothing changed, as on Mutter.
- **The lock.** `org.cinnamon.ScreenSaver.GetActive` says true while
  Cinnamon is locked; logind's `LockedHint` stays false and the session
  stays active. light-locker locks by switching to the greeter: its
  `GetActive` stays false and `LockedHint` false, and only logind's
  `Active=no` for the session shows it; `loginctl unlock-session` followed a
  second later by `loginctl activate` brings the session back (activated at
  once, it was locked again). xfce4-screensaver answers on
  `org.xfce.ScreenSaver`. After a session switch without a reboot the
  previous desktop's services kept their bus names (`org.cinnamon.ScreenSaver`
  in an Xfce session), so the desktop is never guessed from bus names.
- **Idle time** from MIT-SCREEN-SAVER grew by 2.5 s in 2.5 s without input
  on all five, and uinput input resets it.
- **Timings through MCP** (one monitor): a screen capture 200-250 ms; a
  window capture about 430 ms (two one-shot helper calls for the frame and
  its check); `window_focus` 550-610 ms; the first click and the first
  typing about 2 s each (the uinput devices are created on first use).
- **The frame after an unlock** proved itself again 0.27 s after logind
  reported the session unlocked (Xfce 4.20); an action in between is
  refused as retryable.
- **AT-SPI's ACTIVE state can be stale.** On Xfce 4.20 xfwm4 kept a window
  marked ACTIVE while Mousepad had the focus, and `ui_dump` of the focused
  window read xfwm4. `_NET_ACTIVE_WINDOW` (xfwm4 lists two values; the
  first is the window) and its `_NET_WM_PID` named Mousepad, so the helper
  prefers that process's application.
- **Notifications.** libnotify 0.8.1 (Debian 12) keeps the id that
  `notify-send -p` prints in its stdout buffer until it exits when stdout
  is a pipe: no line within 3 s, with `stdbuf -oL` 10 ms. libnotify 0.7.9
  (Mint 21) has no `--action`, `--wait` or `--print-id`; there pcbridge
  sends the notification with `busctl` and reads `ActionInvoked` from
  `busctl --user monitor --json=short`, which needs no privilege on the
  user's own bus. Cinnamon keeps a critical notification until it is
  closed. xfce4-notifyd and Cinnamon ignored a synthetic click on "Lock
  now" that came with no pointer motion over the button first; a press
  after moving onto it worked.
- **The applet** loads as soon as `org.cinnamon enabled-applets` names it;
  no new login was needed.

## The Python desktop paths removed (2026-11-13)

Measured after the removal (`87b3d64`), with the native helper as the only
desktop backend. The real desktop got no input: GNOME ran in a headless
shell on its own session bus, Plasma and Hyprland in their VMs.

- **The suites.** Contracts 982 (2 skipped), integration 60 (1 live test
  skipped), desktop 522, models 104, extension JS 115, `cargo test` 201,
  and `test_e2e` against a throwaway daemon 264 with 8 skipped and the one
  failure 2.8.0 had as well (`job_list` finds no job in a fresh state with
  `PCBRIDGE_TEST_NO_AGENT=1`).
- **GNOME 46, headless, two 1920x1080 virtual monitors**, this checkout's
  extension, the release helper (`053cb3650344`): the window capture (1
  test), the native capture gate (11), regions (2), the shipped default (3,
  one of them a process without a helper: `system_capabilities` says
  unavailable with the path, `desktop_unlock` says capture is not ready and
  `screen_capture` refuses with the reason) and accessibility reads and
  actions on the test's own window (13) all passed. Warm capture of one
  monitor at 1536: p50 133.2 ms, p95 139.9 ms (30 calls); a raw frame p50
  62.9 ms, p95 71.8 ms; a new session plus its first frame p50 82.9 ms, p95
  85.4 ms (5); the same static screen gave 100 % identical pixels twice at
  full size and at 1536; 12 of 12 frames followed their request; a revoked
  and an expired grant got `GRANT_REQUIRED` (safety) and no PNG. A region
  matched the whole-monitor frame 100 %. Accessibility: a dump of the test
  window 11-30 ms (321 ms for the first, the helper starting), a click
  9.6 ms, a text write 3.5 ms, the window list 2.1 ms.
- **KDE Plasma 6.7.5, Arch VM, two 1280x800 outputs**, a throwaway daemon
  from this checkout with its own config, state and socket, and a release
  helper built in the VM: `tests/live/kde/check_mcp.py` passed all 19 steps
  (capture through `linux.kwin.screenshot2`, the window as a region,
  `ui_dump` of Kate, a click, typing through the native clipboard, OCR of
  the typed text, the lock and Qt accessibility restored), as did
  `check_input.py` (the pointer at exactly (1946, 416), the text in Kate)
  and the headless KWin smoke. `pcbridge doctor` found the AT-SPI bus, the
  system python's GObject for the KWin scripts, and the helper with every
  capability. Three things the run itself needed, none of them from the
  removal: a helper in a checkout needs its own KWin `.desktop` entry
  (`kwin.install_helper_entry`), or KWin refuses its screenshots; two
  daemons of one user collide on `idle.json.tmp`, so the VM's installed one
  was stopped for the run; and a daemon that has just started refuses the
  first write for `idle_guard_seconds` (`USER_ACTIVE`, "used N seconds
  ago", N the time since it started), because its idle watcher counts the
  user active until the first idle notification.
- **Hyprland 0.56.2 VM (two outputs).** The scoped acceptance cohort
  (`tests/live/hyprland/run_acceptance.sh` with
  `PCBRIDGE_TEST_HYPRLAND_MATRIX=1`), run from this checkout synced into
  the VM, passed all 17 cases: the pointer lock, touch, the accessibility
  policy, the lock and activity stops, cancellation, expiry, revocation,
  replacement and failure of a sequence, the six topologies (rotated,
  negative, swapped, vertical, hotplug, mirror) and capture performance
  (median 220.5 ms, p95 237.4 ms). Every case closed its grant and
  runtime and left the screen unlocked.

## NixOS (2026-12-10)

Measured on a NixOS 26.05 host (Plasma 6.6.6, Wayland, Nix 2.34.9) and in
`scripts/dev/nixos-vm.sh` VMs built from the same nixpkgs, with the
configuration.nix the graphical installer writes for Plasma 6. All input
was sent inside the VM.

- **What a fresh NixOS lacks.** No python3, tmux, notify-send, wl-copy,
  tesseract, gtk-launch, gio, git, `/usr/share` or `/usr/bin/python3`.
  `/dev/uinput` is `crw------- root root` and the module (`=m`) is not
  loaded. `org.a11y.Bus` is activatable from
  `/run/current-system/sw/share/dbus-1/services`. There is no
  `wayland-sessions` directory under `/run/current-system/sw/share`: Plasma's
  session files are only on the session's `XDG_DATA_DIRS`, so the Plasma
  version read from `/usr/share` was missing. `~/.local/bin` is not on PATH
  in bash.
- **The 2.11.3 install script fails there,** at uv: "Could not start
  dynamically linked executable" (NixOS's stub loader). The release's
  native helper asks for `/lib64/ld-linux-x86-64.so.2` and
  `libpipewire-0.3.so.0`; without nix-ld neither exists.
- **The Nix package.** `packaging/nix/package.nix` installs the release
  wheel and the exact PyPI wheels of `packaging/constraints.txt`, each by
  sha256, and `autoPatchelfHook` rewrites the native helper and the compiled
  wheels for that nixpkgs: 0 unsatisfied dependencies, `pip check` clean.
  PyPI had wheels for every pin on Python 3.12, 3.13 and 3.14 (64 shared,
  8 per Python). nixpkgs' own fastmcp is 3.2.3, below the 3.4.5 pin, which
  is why the package does not use nixpkgs' Python libraries. The closure is
  1.0 GiB, 706 MiB of it PipeWire, which a desktop on the same nixpkgs
  already has. In the fresh VM the first build fetched 85 store paths
  (125.2 MiB download, 407.2 MiB unpacked) plus the wheels; the whole
  `install.sh --nix` took 38 s. The VM built the same `.drv` hashes as the
  host.
- **One wrapper, not two.** `buildPythonPackage` wraps the console scripts
  and puts the package's own store path first on PATH; the env's wrapper
  then calls that one, so `pcbridge` on PATH was the store path and doctor
  warned "not ~/.local/bin/pcbridge". `dontWrapPythonPrograms` leaves the
  env's wrapper alone, which adds only the bundled tools, at the end of PATH.
- **The profile path is the stable name.** The user units run
  `~/.local/share/pcbridge/nix/profile/libexec/pcbridge/python3`, a link to
  the env's interpreter, so a rebuild changes nothing in the unit. KWin
  authorizes the native helper by its exact path, which does change with
  every build: setup rewrites `pcbridge-native.desktop`, and a daemon that
  kept running on the old build had every screenshot refused ("The process
  is not authorized"). The build fingerprint therefore includes the store
  path, so setup restarts it.
- **/dev/uinput from configuration.nix.** `boot.kernelModules = [ "uinput" ]`
  plus the same udev rule as the `.deb` through `services.udev.packages`:
  `nixos-rebuild switch` took 16-19 s, after which `/dev/uinput` was
  `crw-rw----+ root input` with `user:tester:rw-`, the module loaded and the
  device writable at once, without a new login (`uaccess`). A separate
  `users.users.<name>.extraGroups` line was refused (the installer's file
  already defines `users.users.<name>`), so the snippet uses no group.
- **pcbridge adds the lines itself** (2026-12-23, the 2.60.0 package in a
  fresh NixOS 26.05 VM whose configuration.nix is root's and read-only).
  `pcbridge doctor --fix`: 16 s from the yes to `/dev/uinput` writable by the
  user, one file in `/etc/nixos` as before, the old one in the backup folder
  (0700). With an assertion that fails on purpose the rebuild stopped and the
  file was back byte for byte. The setup screen's button did the same.
  With the module loaded before, the new rule did not reach the device until
  `udevadm trigger`, so the script runs it. `check_mcp.py` then passed with 0
  failures on two monitors. A module in
  `imports` merges with a file that sets `boot.kernelModules` and
  `services.udev.packages` itself (evaluated with a real 1,600-line
  configuration); the plain lines would be refused there.
- **How to tell what a system is built from:** `nixos-version` is
  `26.05.<commits>.<rev>` from a channel, `26.05.<date>.<rev>` from a flake
  and `26.05pre-git` from sources without a version file.
- **The setup screen.** On NixOS it adds a configuration.nix step: the
  first check said "The udev rule is not active yet"; after the rebuild the
  same button said "/dev/uinput is writable by this user".
- **Doctor in the VM:** 37 ok, 2 warnings (claude and antigravity are not
  installed there), 0 failures: Plasma 6.6.6, `/dev/uinput` writable,
  AT-SPI, KWin screenshots and scripting, the native helper. A new bash
  finds `pcbridge` at `~/.local/bin/pcbridge`.
- **MCP desktop checks.** `tests/readiness/check.py --desktop` against the
  installed launcher passed (initialize 24 ms, unlock 112 ms, lock 267 ms).
  `tests/live/kde/check_mcp.py` passed with 0 failures: capture of a window
  and of all monitors, `window_focus`, `ui_dump`, a click into Kate and
  typed text, OCR finding it, lock and the refusal after it, Qt
  accessibility restored, the notification closed. Its first run hit the
  idle guard, because the previous test's input was 6 s old; the rerun
  waited 75 s.
- **The grant's signal.** During a grant `notify-send ... -A lock=Lock now`
  ran. `find_text` found "Lock now" on the screen, and a click on it,
  sent through pcbridge's pointer, closed the grant, so the next capture
  was refused. notify-send was gone afterwards, and `pcbridge-lock.desktop`
  starts `~/.local/bin/pcbridge lock`.
- **OCR languages.** Rebuilding the profile with `--argstr ocrLanguages
  eng+tur` took 5.6 s with the package already in the store. A later
  install keeps the languages the profile has.
- **A checkout without nix-ld.** In the VM (no nix-ld),
  `nix-shell packaging/nix/shell.nix --run "./install.sh --yes"` built the
  native helper (61 s; libclang from the shell) and ended with 40 tools in
  2 min 4 s. The daemon then ran from the checkout's `.venv` under systemd,
  outside the shell and without `LD_LIBRARY_PATH`, and served the readiness
  probe.
- **GNOME was not tested.** The one thing seen: NixOS 26.11 ships GNOME
  Shell 51.1, and after a login it lists the extension as `OUT OF DATE`
  (it declares 46 and 50). nixpkgs 26.05 has GNOME 50.6.

## Remote clients, revocation and the password (2026-10-14)

Measured with unreleased code against a throwaway daemon (temp config, state
directory, socket and HTTP port; `tests/integration/test_remote_access.py`),
not the installed one.

- **A new password does not end existing sessions.** Two clients authorized
  with the old password; `pcbridge set auth.password` and a daemon restart
  later, both refresh tokens still returned 200 with a new access token.
  Refresh tokens are rows in `oauth.db` and never consult the password.
  So `pcbridge set auth.password` (and the terminal UI's Save) now offers to
  revoke every remote client.
- **Revocation takes effect on the next call, with no restart.** After
  `pcbridge remote revoke NAME --yes` the client's next `/mcp` request got
  401 `invalid_token`, and its refresh got 401 `invalid_client` (the
  registration is gone too). The daemon reads `oauth.db` on every request
  (`load_access_token`), and the CLI changes the file directly, so it works
  with the daemon stopped as well.
- **Hiding a tool is not enough.** With `remote_profile = "readonly"` and
  only the `tools/list` filter (the call check disabled), `shell_run` was
  still callable by name over HTTP and ran `echo leaked`. The profile
  filter therefore refuses calls as well; the refusal is an `isError`
  result and an audit record `tool_refused` with the tool name only.
- **What the live database held.** On 2026-10-14 the maintainer's
  `oauth.db` had 298 registrations: 200 named "Google", 97 "Gemini Spark
  (test)" and 1 "ChatGPT", 190 of them with an unexpired token (refresh
  tokens live 90 days). Nearly all came from `tests/test_e2e.py`, which
  registered clients on the live daemon and never revoked them (it now
  revokes its own when it ends). That is
  why `pcbridge remote clients` groups by app name and hides names whose
  every token has expired.

## Stored secrets (2026-10-17)

Measured with unreleased code on this desktop (Zorin OS 18, Python 3.12,
SQLite 3.45.1) and against a throwaway daemon
(`tests/integration/test_remote_access.py`), not the installed one.

- **scrypt cost.** `hashlib.scrypt` with n=2^15, r=8, p=1 (32 MiB) takes a
  median of 61.5 ms per check (10 runs, max 62.2 ms). That is the price of
  one consent-page submission, which is already limited to 8 tries per IP.
  argon2 was not chosen: it needs a new dependency (argon2-cffi), and
  scrypt comes with the standard library.
- **Tokens issued before the change keep working.** An `oauth.db` written
  the old way held a plaintext access token and a plaintext refresh token.
  After a daemon start on the new code, the access token still opened an
  MCP session and the refresh token still returned 200. Neither token, nor
  the tokens issued afterwards, appeared anywhere in the bytes of
  `oauth.db*`. A second start changed nothing, in the config or the
  database.
- **Deleted rows and secure_delete.** This Ubuntu build of SQLite is
  compiled with `SECURE_DELETE` (`PRAGMA secure_delete` is 1 by default).
  300 deleted or rewritten token rows left no plaintext in the file, with
  or without the pragma. Builds without that compile option keep deleted
  content in free pages, so pcbridge sets `PRAGMA secure_delete=ON` on
  every connection and vacuums once after converting an older database.
  Not measured on Arch's or Fedora's SQLite.
- **The passphrase.** The bundled EFF Large Wordlist (sha256
  `addd3553...903e`) has 7776 words, four of them hyphenated. Without
  those, 7772 words remain, so six words give 77.5 bits. A daemon that
  started with no password approved an app with a password created
  afterwards by `pcbridge set auth.password --generate`, on the same PID,
  because the consent page re-reads the password when the file changes.
- **The login-password check.** On this machine, PAM's `login` service
  (pam_faildelay, pam_nologin, common-auth with pam_unix and pam_sss) took
  2.0 s to refuse a wrong password through ctypes, as user `eymistaken` with
  no root. An empty password is refused before PAM, since pam_unix's
  `nullok` would accept it for an account that has no password. There is
  no pam_faillock here, so a wrong answer locks nothing. On Arch it is in
  `system-login` and counts wrong answers. The success path was run on
  2026-10-17 by the maintainer, who typed their own login password into
  `loginpw.verify` in a terminal: it returned True. The agent never sees
  that password.

## File tools through remote MCP (2026-10-04)

PcBridge 2.5.0 was probed through the remote MCP tools with a closed desktop
grant (`grant_remaining_seconds = 0`); no desktop unlock or OS input was
used. A disposable ASCII fixture contained 163,859 characters/bytes over
1,403 lines, with unique beginning, middle and end markers. Live `fs_read`
responses retained only the tail: 8,000 content characters by default, 200
when requested, and 60,000 at the accepted maximum. Each response contained
`…(kirpildi)…` (now `…(truncated)…`) and the end marker, but neither earlier marker. Requesting `max_chars=60001` returned a
validation error. This is a character limit, not a measured token cutoff.
The schema/source has no line range, offset or continuation cursor.

Live `fs_write` create, append and overwrite calls preserved Turkish text,
quotes, dollar/backtick characters, newlines and an emoji in read-back. The
initial file was 102 UTF-8 bytes, append produced 123 bytes, and overwrite
left exactly the new 45-byte content. The exposed file tools are `fs_list`,
`fs_read`, `fs_search` and `fs_write`; there is no targeted edit/patch tool.
Source inspection confirms direct UTF-8 append/overwrite with no atomic
replacement or expected-content/hash check. This establishes working basic
writes and the missing editing facilities, not a failed write operation.

Binary refusal (2026-10-10, unreleased code through an in-process FastMCP
client, not the installed daemon): a 2,637-byte PNG icon, a 295,259-byte PDF
manual and `/usr/bin/ls` (142,312 bytes) were each refused with the format
named (PNG image, PDF document, ELF executable) and no U+FFFD in the reply;
`README.md` (9,222 bytes) still read normally. Before the change, with
`max_chars=200`, the PNG and `ls` came back as text containing U+FFFD with
no error, and the PDF came back as plausible-looking text with no U+FFFD at
all, because only its ASCII trailer fit in the tail: a replacement-character
check alone would not have caught it.

Paged reads (2026-10-17, unreleased code, a throwaway daemon over HTTP with
an OAuth token, `tests/integration/test_file_tools_http.py`): a
163,000-character fixture of 1,401 lines, with Turkish letters, emoji,
backtick runs and lines of 16,000 multibyte characters, came back exactly
when the pages' bodies were joined in cursor order at a 60,000-character
budget; `start_line=701, max_lines=1` returned the middle marker alone and
`start_line=-1` the last line with "End of file.". The contract tests repeat
the byte-exact rebuild at budgets of 200, 997, 8,000 and 60,000. Not yet
measured: the same through a real remote client.

Targeted edits (2026-10-17, same harness): a 6 MB file of 80,000
lines got a multiline edit with Turkish letters, quotes, `$HOME`, backticks
and an emoji in the middle, sent as a plain JSON string with the SHA-256
from `fs_read`. Every byte before and after the edited region was
unchanged and the reply stayed under 6,000 characters. After another writer
appended a line, `fs_edit` and `fs_write` with the old hash both answered
"Conflict" and the other writer's line survived. Not yet measured: the
same through a real remote client.

Binary transfer (2026-10-17, same harness): a 2,253,121-byte PDF written by
Pillow and the 2,921,482-byte `/usr/share/backgrounds/Zorin.jpg` were read
with `encoding="base64"` at `max_chars=60000` (45,000 bytes a call) and
written back with `content_base64` chunks and `final_sha256`. Both came
back byte for byte with matching SHA-256, in 51 and 65 calls each way. In
the default mode the 6144x3340 JPEG came back as one image block scaled to
1568x852, under 3.5 MB. The contract tests add a 3,000,000-byte PDF-like
file and a 2400x1600 PNG over 2 MB. Not measured: how many 60,000-character
chunks a real remote client can carry in one conversation; measured next.

Through claude.ai (2026-10-17, the installed daemon over the tunnel, a new
conversation per check; results checked on disk and in the audit log):

- The tool list showed `fs_edit` and the new parameters at once in a new
  conversation; the connector, added three days earlier and whose tokens
  had since been hashed, needed no reconnect.
- Paged reads: a 337,626-byte, 1,401-line file came back in 4 pages of
  60,000 characters (lines 1-422, 423-795, 796-1167, 1168-1401) with no gap
  or repeat, then `start_line=-1` gave the last line. claude.ai put pages 2
  and 3, which hold lines of 16,000 multibyte characters with emoji, into a
  file in its own sandbox instead of the model's context: they went over
  its limit for one tool result, which it reported as 25,000 tokens.
  Mostly ASCII pages of the same length were shown directly.
- `fs_edit` with `expected_sha256` changed three lines in the middle of a
  6 MB file; the file then matched the expected bytes exactly. After
  `shell_run` appended a line, the old hash was refused with "Conflict".
- `fs_read` returned a 120x100 PNG as it is and a 6144x3340 JPEG scaled to
  1568x852; the model described both correctly.
- Base64: a 36,173-byte PNG went down and back up in one chunk each way
  with matching hashes. A 60,000-character chunk (about 56,000 tokens by
  claude.ai's count) was put into its sandbox file and the model declined
  to copy it back into `fs_write`. At 20,000 characters it copied five
  chunks of a 280,504-byte PDF, but one character of the fifth was wrong
  (`3` became `7` at character 12,422, byte 69,316), and the client's
  safety filter cut off the sixth `fs_write`, which still reached the
  server with 3,948 bytes of valid base64. Only the final hash was checked
  then, so the slip would have surfaced 14 chunks later. `chunk_sha256` and
  the 20,000-character cap came out of this. A 2.25 MB PDF was not
  attempted past its first chunk.

Download and upload links (2026-10-17, `fs_download_link` /
`fs_upload_link`):

- Against a throwaway daemon over HTTP (`tests/integration/
  test_file_links_http.py`): 50 MB of random bytes each way with matching
  SHA-256; a second use, an expired link (TTL 10 s) and an unknown token
  all got the same 404 with the same headers; a download and an upload
  cut off mid-transfer left the link usable and no temp file behind; an
  upload past `upload_max_mb` got 413 with or without `Content-Length`.
- Through the real tunnel, installed daemon (pid 147289): a fresh `pcbridge
  stdio` client made the links, and curl from this machine was forced
  through Funnel's public relay (`--resolve` to the address public DNS
  gives, 185.40.234.37; MagicDNS would have gone direct). 50 MB down in
  192 s (page 2.9 s), 50 MB up in 340 s, both with matching SHA-256; the
  second download and the second upload got 404. Both directions cross this
  machine's uplink in that loop, so a phone should see at least this
  speed; not measured from a phone yet. The upload ran past the 300 s TTL
  and still completed: the TTL is the window to start, as designed.
- The audit log had `fs_link_created`, `fs_link_used` (bytes, SHA-256,
  seconds, the relay-forwarded client address) and one `fs_link_refused`
  per replayed link; no token. The journal's access log showed
  `GET /dl/<link>/fifty.bin` and `PUT /ul/<link>`, no token.
- In the app's built-in browser the upload page's script ran under its
  hash-only CSP, but the pane itself refused the PUT
  (`net::ERR_BLOCKED_BY_CLIENT`; nothing reached the daemon), so the page's
  upload path is proved by curl and the HTTP tests, not by a browser yet.
  Each browser step there took minutes, so two 5-minute links expired
  before they were opened and answered 404 (`reason: expired` audited).
- A real Google Chrome 155, headless and driven over the DevTools
  protocol, posing as an Android phone (Pixel 8 user agent, 412x915 at
  2.625x, touch) and forced through Funnel's public relay with
  `--host-resolver-rules` (the daemon logged the relay-forwarded public
  address, not a tailnet one). The download page showed name, size and
  SHA-256; tapping Download saved 50 MB in 104 s (95 s on the daemon's
  side) with matching SHA-256, and the page then answered `not found`. The
  upload page took the 50 MB file through its file input (a real file
  from disk, `DOM.setFileInputFiles`): stored in 144 s, and the page itself
  reported "It matches the file on this device" from the SHA-256 the
  browser computed; the page then answered `not found`. An earlier run
  whose test driver died mid-download (its own DevTools socket timed out)
  left `fs_link_failed reason=disconnected` and a usable link, as designed.
  Not done: a physical phone on a mobile network, and claude.ai handing out
  a link in a conversation (the Chrome extension was not connected).

## Hyprland release scope and limits

PcBridge 2.5.0 supports Hyprland 0.56.2 on Wayland with the native helper.
The measured environment was a disposable Arch VM with two 1280x800 virtio
outputs, not a physical Hyprland desktop. A 17-case normal-MCP acceptance
cohort passed after the keyboard focus guard, with cleanup checked after each
case. A later cohort also observed MCP and `pcb-do` desktop actions in order.
The [individual measurements](#hyprland-baseline) cover selected-session
detection and UNKNOWN refusal, registered bindings and submaps, monitor and
window identity, image-copy capture and shot delivery, exact window focus,
mouse, keyboard, pointer lock, touch through the white breathing grant frame,
native accessibility, and grant, lock, activity, revoke, expiry, replacement,
and cancellation safety.

Two-output tests covered fractional rotation, negative origins, vertical
placement, swapped identical outputs, compositor-rule removal and return,
and mirroring. Old shots were refused after output changes; a fresh source
shot moved the pointer to the measured compositor position during mirroring.
QMP checks saw the grant frame on both mirrored virtual GPU displays. The
mirror follower is absent from the active-monitor query, so normal capture
returns the source output. These measurements do not establish behavior on
a physical mirrored connector or physical hotplug.

Unloaded two-output capture measured 218.595 ms median and 228.795 ms p95
over 20 timed in-process MCP calls in the post-focus-guard cohort. Three
saturated VM CPU workers caused one `BACKEND_UNAVAILABLE` frame-proof refusal;
four follow-up loaded runs passed, with medians of 320.055–324.338 ms and
p95s of 358.487–365.604 ms. The refusal's cause is unknown and the native
fail-closed rule remains. Nested parent/child IPC routing passed, but the
child could not allocate a graphical output in this QEMU setup. The current
checkout passed the full Plasma MCP test in the separate VM; private GNOME
50.5 headless extension and capture checks passed. No input was sent to the
host GNOME session for these regressions. See [ROADMAP](../../ROADMAP.md)
for optional physical-hardware and engineering follow-ups.

## Platform and session

- **X11 only for Cinnamon and Xfce.** GNOME, KDE Plasma and Hyprland are
  driven on Wayland through their compositor interfaces plus AT-SPI;
  Cinnamon and Xfce on X11 through the native helper's X11 backend (see
  [Cinnamon and Xfce on X11](#cinnamon-and-xfce-on-x11-2026-11-13)).
  Switching the reference machine to X11 is still not a solution.
- **Mutter runs the PHYSICAL layout mode by default** (`GetCurrentState`
  property `layout-mode` = 2, measured 2026-09-23; the logical mode needs the
  `scale-monitor-framebuffer` experimental feature). In that mode positions
  and sizes are framebuffer pixels and the scale only enlarges the UI. A 4K
  panel at scale 2 spans 3840x2160 canvas units. Measured in a headless
  shell: Mutter accepted a 1080p neighbor at x=3840 and refused x=1920 as
  "Logical monitors not adjacent". pcbridge 1.x divided by the scale anyway.
- **A stdio process's live environment can differ from `/proc/<pid>/environ`.**
  Measured 2026-09-20: in a process Claude Desktop started, `XDG_SESSION_TYPE`,
  `XDG_CURRENT_DESKTOP`, `GDK_BACKEND`, `DISPLAY` and `XAUTHORITY` were empty
  at run time while `/proc` showed them set. Chromium-based apps then picked
  X11, found no `DISPLAY` and segfaulted, while `gtk-launch` returned 0 (the
  only symptom: "the window never appeared"). Brave: 0 processes; with only
  `XDG_SESSION_TYPE=wayland` added: 9. `ensure_session_env()` derives these
  from the Wayland socket and the running Xwayland's command line.
- **Codex passed `DBUS_SESSION_BUS_ADDRESS` as the literal text
  `$DBUS_SESSION_BUS_ADDRESS`**, which broke every desktop tool.
  `ensure_session_env()` repairs it from `/run/user/<uid>/bus`. Since 2.0 the
  daemon runs in systemd's environment and the relay forwards only an
  allow-list (tested: the literal never reaches a tool).
- **`Shell.Introspect` is closed on GNOME 46** ("Access denied"). Window list
  and focus come from AT-SPI, or from pcbridge's own extension.
- **`org.gnome.Shell.Screenshot` is closed too**, and `gnome-screenshot` and
  the XDG portal both flash the screen white and play a sound
  (`gnome-screenshot` draws the flash itself: `cheese_flash_fire`). The
  screen-sharing path (Mutter ScreenCast over PipeWire) has no flash:
  833 ms (gnome-screenshot) vs 497 ms (portal) vs 240 ms (screencast); the
  same region was 99.8 % identical.

## Coordinates and monitors

- **One coordinate space.** Every internal API uses global canvas
  coordinates (here 0..3839 x 0..1079); `capture.to_global()` is the only
  place that converts `monitor=` or `shot=` input. Converting in two places
  once meant clicks landed 1920 px to the left, silently.
- **Monitors are numbered by position, left to right then top to bottom.**
  Here DP-2 (x=0) is `monitor=1` and DP-1 (x=1920, primary) is `monitor=2`.
- **Connector names are not stable.** Measured 2026-09-12: DP-1/DP-2 became
  DP-3/DP-4 with the geometry untouched (Mutter and `xrandr` agreed), so
  `topology_id` leaves the connector out and `serial` is the stable identity.
- **Canvas and compositor coordinates are separate spaces.** The canvas
  always starts at (0,0); a negative compositor origin is translated once
  while the table is read, and `Monitor.platform` keeps the original.
- **Logical sizes round half away from zero** (960.5 -> 961). Python's
  `round()` is banker's rounding; the rule is written out in Python and Rust.
  Mutter chooses fractional scales that keep logical sizes integral
  (2880x1800 at "1.75" is 2880/1648 = 1.7476 -> 1648x1030).
- **A shot record carries raw pixels and desktop units separately**
  (`source_pixel_size`, `desktop_size`, `scale_xy`), per axis, and the
  `topology_id` it was taken under. A changed layout refuses the coordinate
  (`DISPLAY_CHANGED`); a coordinate in a gap or outside the picture is
  refused. The id is filtered (`SHOT_ID_RE`) because it becomes a file name.
- **A forgotten `shot=` is refused, not guessed**, when a recent downscaled
  shot exists and the coordinate falls inside its box (a 1536-wide
  picture's (640, 360) is the middle of the LEFT screen as a global point).
  Switch: `[desktop] ambiguous_coord_guard`.
- **Headless verification** (2026-09-23, gnome-shell --headless with
  virtual monitors, private bus): 4K@2 + 1080p, ultrawide 3440x1440,
  super-ultrawide 5120x1440, two portrait panels (90/270). Every table,
  `topology_id` and frame size matched the fixtures; frames took 240-590 ms.
  The native helper read the same `topology_id` over live D-Bus.

## Input

- **Keyboard layout `tr+intl`: uinput sends raw keycodes, so ASCII breaks.**
  Text goes through the clipboard (`wl-copy` + Ctrl+V). Key combinations
  (Return, ctrl+v, arrows) are layout independent.
- **`wl-copy` hangs with `capture_output=True`**: it stays alive as the
  clipboard owner and the pipes never reach EOF. Use `DEVNULL`.
- **After a restore `wl-copy` puts text aliases FIRST**
  (`UTF8_STRING, STRING, TEXT, ...`) and `wl-paste` adds a newline unless
  `--no-newline` (measured 2026-09-19); every read uses `--no-newline`.
- **The udev rule's number matters.** `uaccess` is applied in
  `73-seat-late.rules`; a rule must sort before it: `60-pcbridge-uinput.rules`.
- **Never add `BTN_TOUCH`/`BTN_TOOL_PEN` to the absolute pointer**: it turns
  into a touchscreen mapped to one output and cannot reach the second
  monitor. `ABS_X + ABS_Y + BTN_LEFT` spans the whole canvas (error <= 1 px).
- **The pointer travels through intermediate points.** All 48 ABS_X and 48
  ABS_Y events of a 48-step move were read back from the device node, no
  `SYN_DROPPED`; `time.sleep(0.008)` measured 8.07 ms. 960 px -> 186 ms,
  diagonal -> 498 ms (ceiling), 80 px -> 61 ms (floor). Pitfall: read the
  events in parallel while moving, or the evdev client queue overflows and
  only 11 of 96 show up.
- **The last pointer position is on disk** (`state_dir/pointer.json`)
  because every `pcb-do` is a new process; without it every move teleported
  (the user noticed). The first move after a real mouse movement can still
  jump once: Wayland cannot tell anyone where the pointer is.
- **A held key is released after `hold_max_seconds` on its own.** A forgotten
  `release` makes the machine unusable and the agent has no way to see it.
  Whether the kernel releases keys when the device is destroyed could not be
  measured, so `close()` releases explicitly.
- **Two pointer devices: absolute and relative.** Never add `REL_X`/`REL_Y`
  to the absolute device. The relative device NEEDS its buttons (without
  `EV_KEY` udev gives no `ID_INPUT_MOUSE`: dx=50 moved 0 px, with buttons
  23 px). Relative deltas are device units scaled by the user's mouse speed
  (`k = 1 + speed` = 0.46 here: 200 units -> 92 px). After a relative move an
  absolute move to the SAME point did nothing (the kernel drops a repeated
  ABS value), so `move_by` marks the absolute state stale.
- **Relative motion works for native Wayland clients, not for XWayland**:
  Minecraft 26.3 (SDL3) on native Wayland: dx=400 -> 60.0°, XWayland 0°;
  0.15° per unit at sensitivity 0.5, 2400 units per turn; the game drops
  the first motion event after each grab. `SDL_VIDEO_DRIVER=wayland` selects
  the native path. Pointer lock cannot be queried from outside on Wayland.
- **A uinput event resets `Mutter.IdleMonitor`** (104227 ms -> 151 ms), so
  "is the user here" is checked at the start of a sequence, never inside it.
- **Clicks hold 60 ms.** With a 50 ms game tick, 30 ms presses were missed
  30-40 % of the time; 60 ms: 40/40.
- **Native input, measured with the user present** (2026-09-19): 8 targets
  on two monitors, 0 px error; Turkish text byte for byte, clipboard
  restored; on revoke a held key is released within 67 ms, a button within
  33 ms, on expiry within 95 ms.

## Screen capture

- **`optimize=True` cost 84 % of a capture** (Pillow PNG save: 3106 ms vs
  259 ms default, for 5 % of file size). One monitor end to end:
  3698 ms -> 850 ms. A contract test keeps it off.
- **The helper's intermediate PNG uses fast compression**: 445 ms ->
  17.5 ms; native frame call 525 ms -> 98 ms; single monitor ~430 ms total.
- **A single PipeWire stream does NOT reconnect to another node**: asking for
  DP-4 after DP-3 returned DP-3's image, valid in every way. One stream per
  capture fixed it (8/8 correct). Node ids are recycled and their order is
  not stable: streams are matched by the `RecordMonitor` object path.
- **Rust capture = legacy capture**: 100.000 % identical pixels (full size
  and 1536), freshness 12/12 (2026-09-13).
- **Do not measure native capture with a debug build**: 1915 ms vs 271-294 ms
  release (PNG encoding unoptimized).
- **Locking the screen closes native sharing** within 3 s; no PNG while
  locked; it does not reopen by itself.
- **Screen sharing is opened by `desktop_unlock`** and shows GNOME's sharing
  indicator the whole time; it is visible in captures too. Closing it needs
  the process that opened it: the Python share's helpers were found by
  their full path (`screencast.kill_helpers()`, the `bridgekilit` case,
  2026-09-06); the native helper ends its own session within 250 ms of a
  revoke (`native_revoke.rs`), so `pcbridge lock` needs no search since the
  Python share was removed after 2.8.
- **`screenshot_scale_long_edge = 1536`**: at 1280 small Turkish diacritics
  blur and words get guessed. The Anthropic API scales images above 1568 on
  its own, which would put a 1.22x error into `shot=` coordinates, so
  captures above 1568 print a warning. 2.0 adds an area cap (default
  1536x864) so 16:10 and 4:3 pictures cost no more than 16:9, and a note
  when small text drops below half its size (ultrawide 3440 -> 45 %,
  5120 -> 30 %).
- **A screenshot costs ~1200-1900 input tokens on Claude**, ~40k on `agy`.
  `ui_dump` is ~0.1 s and a few hundred tokens and cannot miss: prefer it.
- **Claude Code really reads images in tool results** (a hidden value in a
  known PNG came back exactly).

## Continuous capture and the recording format (2026-12-12)

Stage V0 of [the screen recording plan](screen-recording-plan.md): what a
PipeWire stream that stays open delivers and costs, and how to store it.
Measured on the reference machine (GNOME Shell 46.0, PipeWire 1.0.5, two
1920x1080 monitors at **165 Hz**, governor `powersave`) with a throwaway Rust
probe that used the helper's own session code, and GTK 4 test windows that
need no input. CPU is in percent of **one** core.

### What Mutter sends

- **Frames come only when something is painted.** A still desktop gave 1 or
  2 frames in 10 s per monitor. The helper used 0.4-0.8 %, GNOME Shell
  0.3-0.6 % (0.2 % without a stream).
- **Not every frame is a change.** While one monitor was busy, the still one
  also got up to 68 frames a second, all identical. Only a comparison of the
  pixels tells them apart.
- **Mutter does give a timestamp and the damage, if asked.** The helper
  never asked for `SPA_META_Header` (metadata is negotiated: the consumer
  has to name it in `SPA_PARAM_Meta`), and its absence was recorded as
  "Mutter provides none". Asked, every frame had one. `seq` is always 0, so
  it is no identity.
- **The damage is useless on GNOME 46**: one rectangle, the whole monitor,
  on all 1012 frames of a small moving box and on every typed character.
- **Comparing 64x64 tiles with the previous frame costs 0.8-1.3 ms** at full
  resolution, straight from the shared buffer, so no downscaled copy is
  needed and a change of one pixel is never missed.
- **A cap (`maxFramerate`) is honored, but the rate is lower than asked**:
  the next frame comes about 5 ms after the interval ends.

  | asked | 10 | 15 | 16 | 20 | 30 | 45 | 60 | 90 | 120 | none |
  |---|---|---|---|---|---|---|---|---|---|---|
  | fps | 9.8 | 13.8 | 15.0 | 18.5 | 26.8 | 37 | 45-47 | 61-67 | 82 | 95 |

- **A cap hides motion.** A box that changed color 60 times a second: with
  no cap 589 of 599 changes were seen, asked for 90 only 146 of 596, asked
  for 60 only 82 of 358, because the capture and the animation beat against
  each other. Up to 30 changes a second, a cap of 60 or 90 lost at most 2 of
  300. Without a cap the stream holds what Mutter painted and no more, so a
  60 Hz animation gives 60 frames a second, not 165.
- **Each stream holds 16 buffers of 8.3 MB (130 MB shared) unless asked for
  fewer.** Asked for 4: 32 MB, no frame lost (2 and 3 worked too).
- **A second consumer on a node that already streams gets nothing while the
  screen is still**: 0 frames in 10 s, on both monitors. An on-demand
  `screen_capture` on a recording's node would time out. A second Mutter
  session on the same monitor got its frame at once, and the two can have
  different caps.

### What capturing costs

A box moving over a full-screen page as fast as GTK draws it; the comparison
is included. Without a capture GNOME Shell used 46.7 % and the GPU 15 %.

| Monitors | Asked | fps | Helper | GNOME Shell | GPU |
|---|---|---|---|---|---|
| one | 15 | 13.8 | 2.2 % | 49.1 % | 18 % |
| one | 60 | 46.9 | 6.1 % | 50.7 % | 22 % |
| one | none | 94.9 | 9.6 % | 51.2 % | 24 % |
| two | 15 | 13.4 + 13.4 | 4.1 % | 49.2 % | 19 % |
| two | 60 | 45 + 45 | 10.8 % | 54.5 % | 24 % |
| two | none | 95 + 68 | 13.8 % | 49.1 % | 29 % |

### Timestamps

A window that changed color at a fixed rate, against the presentation time
GTK reports for each of its frames (about 1900 changes at 10, 30 and 60 a
second; medians of eight runs):

| | median | 5-95 % | standard deviation |
|---|---|---|---|
| Mutter's PTS - on the display | -3.7 to -2.9 ms | -6.3 to +1.2 ms | 1.7-2.3 ms |
| arrival in the helper - on the display | +0.9 to +1.8 ms | -1.6 to +5.2 ms | 1.8-2.3 ms |
| error of the time between two changes, by PTS | -0.4 to +0.8 ms | -5.8 to +7.2 ms | 1.9-3.3 ms |

Both clocks are `CLOCK_MONOTONIC`. A refresh takes 6.1 ms here, so a
timestamp is right to about one refresh, and a stutter of one dropped frame
at 60 Hz (17 ms) stands out. Arrival is usually 1.5-5 ms after the PTS but
was up to 11 ms late under load. The PTS does not depend on the helper's
load: **use it, and the arrival time only where there is none**.

### The grant's own glow never stands still

The GNOME extension's frame breathes as long as the grant is open, which is
exactly when the buffer runs. Measured in a nested shell (one 1920x1080
monitor at 60 Hz, a fake state file): a still desktop with the glow gave 47
frames a second (12.8 with a cap of 15), more than half of them really
different, in 90-118 tiles along the edges, so the box around the changes
was the whole monitor. Between two frames at a cap of 15 no pixel moved by
more than **2 levels** of 255 (in 157 of 161 frames; the other 4 held one
large change each that was not looked into), but over two seconds the glow
added up to 6-8.
Stored as differences this is 8 KB a frame. The glow itself cost that
nested shell 17.6 % CPU and 32 % GPU with no capture at all.

### Storage

Clips recorded from the real desktop (45 s of scripted work: an editor
opening, typing, scrolling in bursts, a build log in a terminal; a
full-screen page scrolling all the time) and made ones (a page where things
move by one pixel; a photo panned and zoomed over the whole screen, standing
in for full-screen video). KB per stored frame and CPU per frame:

| | CPU | 1 px page | work | scrolling | photo |
|---|---|---|---|---|---|
| **changed tiles, zstd 1** (lossless) | 0.6-1.5 ms, 5 scrolling, 16 photo | 0.5 | 55-58 | 155 | 2900 |
| x264 RGB `-qp 0` ultrafast (lossless) | 11-13 ms, 41 photo | 20 | 101 | 68 | 2455 |
| NVENC H.264 lossless RGB | 10-15 ms | 18 | 72 | 64 | 2010 |
| x264 veryfast crf 18 4:4:4 | 28-44 ms | 2.9 | 8.6 | 7.2 | 32 |
| NVENC H.264 cq 19 4:4:4 | 3.4-5.7 ms | 4.8 | 12 | 14 | 84 |
| VAAPI H.264 qp 18 4:2:0 | 14 ms | 4.5 | 12 | 16 | - |
| FFV1 / Ut Video (every frame whole) | 49 / 30 ms | 393 / 1078 | - | - | - |

- **4:2:0 color loses a one-pixel move.** A red box on green of equal
  brightness that moved by one pixel was placed right in 52 % of the frames
  with x264 veryfast, NVENC and VAAPI in 4:2:0, which is guessing (x264
  ultrafast, which spends more bits, kept it). In 4:4:4 at crf 18 or cq 19
  every target was placed right in every frame, a line only 6 levels off
  its ground included. VAAPI was measured in 4:2:0 only.
- **The changed-tile format**: the 64x64 tiles that differ from the
  previous frame, three bytes a pixel, whole or as the difference from the
  previous frame, whichever suits the tile; one zstd level 1 block a frame.
  Decoding gave every byte back on all seven clips, at 0.1-0.6 ms a frame
  for work and 3-8 ms for the full-screen clips. zstd's faster levels save
  almost no time and grow the data; deflate takes 1.2-2.2 times as long and
  half as much space again for work, 2.4 times for scrolling.
- **Where a codec wins**: scrolling. It follows the moving text and the
  tiles do not, so they are 2-3 times as large as a lossless codec there.
- **Choosing whole or difference per tile matters**: the glow takes 8 KB a
  frame as differences and 54 KB when the rule picks wrongly; scrolling
  text 155 KB whole and 200 KB as differences.
- **No lossless format holds full-screen video**: 2-3 MB a frame with
  every one tried.

The whole path in real time (capture, comparison, compression), on both
monitors for the work and on one for the scrolling:

| | fps | Helper | GNOME Shell | Stored |
|---|---|---|---|---|
| work, asked for 16 | 10 + 7 | 5.0 % | 15.9 % (6.7 % without) | 37 MB/min |
| work, no cap | 32 + 5 | 10.1 % | 17.8 % | 112 MB/min |
| scrolling, asked for 16 | 14.8 | 11.7 % | 14.7 % | 144 MB/min |
| scrolling, no cap | 95 | 72 % | 27.0 % | 909 MB/min |

The helper held 33 MB of its own for two monitors plus the shared buffers;
its slowest frame (a whole new picture) took 24 ms.

### What this decides

- **Format: changed tiles with zstd, lossless, in memory for the buffer and
  in a file for recordings.** It is the cheapest for ordinary desktop
  content, needs no encoder on any machine, and what an agent measures in a
  frame is what was on the screen. A video encoder is needed only to export
  an MP4. The price is full-screen video and photo animations: at 60 frames
  a second 2 GB are full after about 12 s (about 45 s at 15). The recording
  says so, and a region or a lower rate stretches it.
- **Buffer: 15 fps, by asking Mutter for 16.** 60 s of the work above take
  about 40 MB, 60 s of constant full-screen scrolling 144 MB a monitor. A
  byte limit of 256 MB decides only for full-screen video, where the buffer
  then reaches back about 6 s.
- **Recordings: no cap by default**, every frame Mutter paints. "Up to 60
  fps" would have been 45 here, and would have hidden the very stutter it is
  meant to show. A rate can still be given to save space.
- **Compression on a thread of its own**, not in the PipeWire callback: at
  full rate one scrolling monitor needs most of a core.

Not measured: GNOME with the real grant glow at 165 Hz, a fractional scale,
a 60 Hz monitor, DMA-BUF buffers, and any other desktop (V5 measured those in its VMs,
below).

### The screen history against the real desktop (V1)

The helper's own history (`capture_buffer_live.rs`, `PCBRIDGE_TEST_CAPTURE=1`),
run on 2026-12-12, each time with the maintainer's yes: the same machine,
two 1920x1080 monitors at 165 Hz. The first run was a **debug** build with
no grant; the second a release build under a real 2-minute grant, so with
the extension's breathing glow (92 px strips), and with
`PCBRIDGE_TEST_GLOW=1`. Both were repeated on the reviewed code (4b5fbfa:
reads checked against the layout, streams that do not reconnect), the
debug run again without a grant and the release run under a grant.

- **What it stores is what was on the screen.** The newest stored frame of
  DP-4, decoded, matched an on-demand `capture.frame` of DP-4 taken right
  after it in **100.00 %** of the pixels (1920x1080). The format is lossless
  end to end, not only on the clips of V0. Under the grant it was 99.21 %
  and 98.65 %, most likely because the two frames are moments apart while
  the glow breathes (not looked into further); without a grant, 100.00 %
  again on the reviewed code.
- **A share stopped from outside ends the history.** With the Mutter
  session stopped under a running stream, the stream went to its error state
  ("no more input formats") after **145 ms** (144 ms the second time), and
  the history ended as `STREAM_ENDED`. No paused state has to be watched
  for. With `node.dont-reconnect` on the streams (the only change to them
  between the runs), the stream fails at once instead, with "target not
  found": **4.3 ms and 4.0 ms**.
- **A revoke frees the history in 2.8 ms** (2.7, 3.9 and 2.9 ms in the
  later runs), and the streams and the session go after that.
- **Rates, first run.** Asked for 16 fps, the busy monitor (DP-4) gave 73 frames in
  5 s; the still one (DP-3) gave 1. Opening the second session and its two
  streams took 5.4 ms.
- **The glow is not a change.** Under the grant, the still monitor (DP-3)
  gave 234 frames in 20 s and **none** of them had a change in the index.
  Identical frames are not kept, so each of the 234 differed from the one
  before: without the glow rule all of them would have been changes. The
  other monitor (DP-4) had 77 frames with a change out of 241, the largest
  ones in the middle of the screen (220 pixels in two small boxes, step
  131): real activity, most likely the agent session's own interface on
  that monitor. That run counted every change and so failed its
  own check; the test now counts only changes that lie wholly in the strips.
  Whether any of DP-4's 77 did was not looked at. The corrected test
  passed on the reviewed code: DP-4 0 changed frames of 229, DP-3 2 of 232,
  both a 16x13 box at the top right of the primary monitor with a step of
  96, inside the strip by position only: most likely the top bar's status
  area, not the glow (whose steps of up to 2 are left out).
- **The glow sets the rate while the grant is open.** Asked for 16 fps,
  the glow alone gave 11.7 and 12.1 frames a second (V0's busy monitor gave
  15.0), on both monitors all the time.
- **Cost, release build, both monitors changing every frame through the
  glow**: 13.0 % of one core for capture, comparison and compression, no
  frame lost (599 delivered in 20 s), 8.0 MB kept in 20 s (about 24 MB a
  minute, so a 60 s history with its 10 s surplus takes about 28 MB). The
  run on the reviewed code: 12.6 %, none lost of 599, 10.8 MB in 20 s
  (about 32 MB a minute), RSS 153 MB; opening took 3.1 ms. RSS was
  150 MB, the 4 mapped buffers of each stream and the run before it in the
  same process included; the helper's own share was not separated.
- The debug runs used 14.4 % and 35.2 % of a core and skipped 2 of 76 and
  7 of 90 frames to a slow worker (their changes were kept, see `lost`): a
  debug build says nothing about the cost.

### Recordings against the real desktop (V2)

Stage V2, run on 2026-12-12 at night under the maintainer's standing yes
for that night: the same machine, two 1920x1080 monitors at 165 Hz, a
**release** build. `capture_record_live.rs` (`PCBRIDGE_TEST_CAPTURE=1`, no
grant, no input) recorded while `tests/live/motion_window.py` changed a
320x240 box's color 60 times a second on DP-3; three runs. Then the whole
path through MCP: a throwaway daemon from the checkout (own config, state,
socket and port 18932, the checkout's release helper), its own
`desktop_unlock` for 2 minutes, `screen_record` called over HTTP, and
`desktop_lock` (the grant was open about 15 s; no input was sent).

- **A frame read back from the file is what was on the screen**: the last
  stored frame of DP-4, rebuilt from `frames.bin` through the index,
  matched an on-demand `capture.frame` taken right after in **100.00 %** of
  the pixels (1920x1080). The file path is as lossless as the history.
- **The duration ends it on time**: a 5 s recording ended 5.008-5.041 s
  after the start (the worker checks every 100 ms while no frame comes),
  and its files were complete 40-41 ms after that. Opening its own Mutter
  session and two streams took 17-20 ms.
- **Every frame of an animation, nearly**: with no cap, Mutter delivered
  300-301 frames in 5 s for the 301-303 colors the window showed; 267, 273
  and 281 of them differed from the frame before (89-93 %). The others
  repeated the previous frame, and the frame after them held two of the
  window's steps. V0's probe saw 589 of 599 (98 %) with a window of its own;
  this test counts the window's own steps, not what it presented, so the
  gap is not looked into further here. Nothing was lost to the worker
  (`lost` 0).
- **"About 30 fps" on a 60 Hz animation**: asked for 34 (`ask_for(30)`),
  Mutter delivered 230 frames in 5 s (46 a second, repeats included), of
  which 114-119 differed (23-24 a second). The cap and the animation beat
  against each other, as V0 found; for the storage goal of the 30-fps
  default (2 GB lasting the 30 minutes) what counts is what is written,
  23 frames a second here.
- **Cost**: 12.6-21.3 % of one core for capture, comparison, compression
  and writing, both monitors, the box changing every frame; 15.3-16.0 MB
  in 5 s (about 3.1 MB/s, 190 MB a minute: 2 GB in about 11 minutes for
  this one small box at every frame).
- **A revoke** (`close_fail_closed`) returned in 8.1 ms (it ends the
  recording without waiting and stops the session), and the files were
  complete 48 ms later with the 88 frames recorded before it.
- **Through MCP**: `screen_record(action="start", duration_s=5,
  wait=true)` returned after 6.25 s with the timeline (one burst on
  monitor 2, 221 frames, the window's box at [2720, 472, 320, 204]) and
  three key frames scaled to 1536x864, without shot ids. In that run the
  history (16 fps) and the share of `capture.frame` were open as well, and
  the recording kept 221 changed frames in 5 s (44 a second, against 53-56
  without them). A 3 s recording ended by itself; `stop` on one that ran
  until stopped (about 30 fps, 1.6 s, 37 frames) answered in 0.12 s with
  its files complete; `clip` of 5 s wrote 158 frames (11.1 MB) in 0.06 s;
  `list` showed all four; `desktop_lock` closed the grant and the shares.

### screen_frames and the batch recording step (V3)

Stage V3, run on 2026-12-13 at night under the maintainer's no-ask rule for
that night: the same machine, two 1920x1080 monitors, a **release** helper.
`capture_buffer_live.rs` (`PCBRIDGE_TEST_CAPTURE=1`, no grant, no input),
then the whole path through MCP twice: a throwaway daemon from the checkout
(own config, state, socket and port 18933), its own `desktop_unlock` for
3 minutes, `screen_frames`, `screen_record` and `computer_batch` called
over HTTP, then `desktop_lock` (the grant was open about 25 s each time).
`tests/live/motion_window.py` changed a 320x240 box's color 60 times a
second on monitor 2. The only input was one pointer move per run, no click
and no key.

- **Opening a share is not a layout change**: no `MonitorsChanged` came
  while a history opened, ran 5 s and closed, so ending the history and a
  recording on every signal costs nothing in normal use. Through MCP the
  history kept its start time across 20 s of `screen_frames` calls, a
  recording and a batch recording.
- **The text views are cheap**: the history's timeline of the last 3 s
  answered in 0.06-0.08 s, a recording's in 0.02-0.04 s.
- **A 60 Hz animation is one burst.** Before the fill rule, `changes`
  returned 2 frames of it (the peak and where it settled), whatever the
  budget; now the room left is filled with changed frames spread over the
  burst: 6 frames of a 300x184 region in 0.41 s, 8 of a recording in
  0.10 s.
- **The budget holds**: 12 frames of the whole screen came back at 886x498
  each (four screenshots' pixels shared out), 4.37 MB together, in 1.88 s.
  A contact sheet of 24 frames of the region was one 2045x1355 picture,
  in 1.49 s from the history and 0.27 s from a recording.
- **Frames at three times**: 0.22 s.
- **Waiting**: for a start in the animating region it returned after
  0.11 s; for a stop there it gave up at its 3 s timeout (3.14-3.17 s, 38
  changing frames seen); for a stop in a still region with `quiet_ms=800`
  it returned after 0.88 s. Counting stillness on the wall clock works,
  although a still screen sends no frames.
- **A recording of a region**: 3 s, 149 frames, 41 KB, with `wait=true`
  in 3.39 s.
- **The batch `record` step**: starting it took 15 ms and 34 ms (the
  estimate had been 1500 ms; it is 500 now, with room for a first
  recording that connects to Mutter and PipeWire). The pointer move right
  after it showed in the recording 0.122 s after it started; the call
  returned in 3.4 s for a 2 s recording, a move and a 300 ms wait, with the
  files complete (stopped at the step's length, 93-98 frames).

### MP4 exports (V4)

Stage V4, run on 2026-12-13 at night under the maintainer's no-ask rule for
that night: the same machine (RTX 3060, UHD 750, 16 threads), a **release**
helper, ffmpeg 6.1.1 from Ubuntu 24.04. A throwaway daemon from the checkout
(own config, state, socket and port 18934) recorded 30 s of monitor 2
through MCP while a window of monospace text scrolled by itself at 240 px a
second (`scroll_window.py`, a scratch script) and `motion_window.py` changed
a box's color 60 times a second; then `screen_frames(mode="export")` in
every form, and `desktop_lock` (the grant was open about 70 s; no input was
sent). The encoders were then compared on that recording's file without a
grant (`desktop/export.py`'s own `run`). CPU is in seconds of one core, the
helper's decoding and ffmpeg's conversion included.

- **Which encoders work is not what ffmpeg lists.** It lists libx264,
  h264_nvenc, h264_qsv, h264_vaapi (no libopenh264); QSV fails on a test
  picture ("Selected ratecontrol mode is unsupported"), the plan's "QSV"
  was wrong for this machine. VAAPI works on `/dev/dri/renderD128` (the
  UHD 750) and not on renderD129. Probing all five took 0.69 s; `auto`
  stops at the first that works (0.06 s).
- **The recording**: 3308 frames in 30 s, 385 MB, every frame Mutter
  painted (about 110 a second on the busy monitor). Decoding it in order
  (`export-frames` at 30 fps, 901 pictures, to `/dev/null`) took 2.7 s of
  one core.
- **The encoders on it** (1920x1080, 30 s; PSNR of the MP4 against the
  lossless frames, both converted to 4:2:0, so it is the codec's own loss):

  | encoder (settings) | fps | wall | CPU | size | luma PSNR |
  |---|---|---|---|---|---|
  | h264_nvenc (p4, VBR, cq 23) | 30 | 5.8 s | 15.6 s | 6.0 MB | 51.3 dB |
  | h264_nvenc | 60 | 8.1 s | 27.6 s | 12.2 MB | 52.6 dB |
  | libx264 (veryfast, crf 23) | 30 | 6.3 s | 29.4 s | 4.9 MB | 41.5 dB |
  | libx264 | 60 | 9.7 s | 56.1 s | 7.6 MB | 38.7 dB |
  | libx264 crf 20 / crf 18 | 30 | 6.3 s | 24.8 s | 6.3 / 7.0 MB | 44.5 / 46.4 dB |
  | h264_vaapi (qp 23) | 30 | 5.6 s | 17.2 s | 10.2 MB | 43.4 dB |
  | h264_vaapi | 60 | 8.4 s | 32.0 s | 16.7 MB | 44.2 dB |

  In RGB, so with the color subsampling counted, the average PSNR was
  37.8 (NVENC), 36.4 (VAAPI) and 35.6 dB (x264). The monospace text stayed
  readable with all three in a crop at full size.
- **What this decides**: `auto` tries **NVENC first**, then x264, VAAPI,
  QSV and OpenH264. NVENC gave 10 dB more luma PSNR than x264 for a fifth
  more bytes and half the CPU, at the same speed; VAAPI took twice x264's
  bytes for 2 dB more. The speed is set by the pipe and the conversion to
  4:2:0, not the encoder: all three took 5.6-6.3 s for 30 s (about five
  times real time) on the heaviest content measured. A 30-minute recording
  at 30 fps is about 54000 pictures, minutes of work: hence the job.
- **Ordinary content costs little**: the history's last 10 s (179 frames on
  the busy monitor, the scroll window gone) became 1.6 MB with x264 in
  1.2 s (2.1 MB with NVENC in 1.6 s).
- **Through MCP**: the whole recording at 30 fps answered in 6.9 s with the
  file and a link (x264 was the encoder then; the order was decided after
  this run); the link, fetched from 127.0.0.1, gave 5172637 bytes whose
  SHA-256 matched the file's, in 0.02 s. The same call again answered in
  0.07 s with the same file and no new job. A crop of 1482x998 at 60 fps,
  embedded: 10.2 s, 8.3 MB, an embedded `video/mp4` resource of 8716623
  bytes. The history's last 10 s: 1.6 s, as `clip-...`. Every file of an
  export is mode 600 in the recording's directory.
- **Again on the committed code** (d8aa4f8, `auto` now NVENC, a second
  30 s recording of the same windows: 3227 frames, 394 MB, grant open
  about 70 s): the whole recording answered in 7.0 s, encoded in 6.1 s by
  h264_nvenc to 6.0 MB, the link's 6271671 bytes matched the file's
  SHA-256; the same call again 0.07 s; a 1482x914 crop at 60 fps,
  embedded, 9.4 s and 12.5 MB; the history's last 10 s 1.8 s and 2.0 MB.
  The audit lines held the id, the length, the rate, the encoder, the size
  and the link's id, nothing of the picture.
- **Clients**: Gemini CLI 0.43.0 turns an embedded resource with a blob
  into `inlineData` with its MIME type (`transformResourceBlock` in its
  bundle), so a Gemini model receives the MP4. Claude's models take no
  video, so Claude Code and Claude Desktop cannot pass it on. Codex,
  OpenCode and the others were not checked. Gemini CLI also reads each MCP
  tool's `readOnlyHint` into its own `isReadOnly`; `screen_frames` lost
  that hint with this mode.

Not measured: a machine without NVIDIA (x264 would be chosen), a 4K monitor
(scaled to 1920), GPU load during NVENC, and exports longer than 30 s of
recording (only estimated above).

### KDE Plasma, Hyprland and X11 (V5)

Stage V5, run on 2026-12-13 under the maintainer's no-ask rule for that
night, in the test VMs only; the reference desktop got no input and no
capture. Each run was `tests/live/check_recording.py` through a throwaway
daemon inside the VM (its own config, state, socket and port; the VM's
installed pcbridge stopped for the run), the checkout's release helper
(1bcf1ac's code), and `motion_window.py` changing a 320x240 box's color 60
times a second (10 in the first runs). No input was sent. The VMs render in
software (virtio-gpu without GL), so the compositors' CPU is far above what
a GPU would cost; the numbers compare the desktops with themselves, before
and during capture. CPU is in percent of one core, over 5 s.

- **The VMs**: Arch with Plasma 6 (KWin, two 1280x800 outputs), Arch with
  Hyprland 0.56.2 (two 1280x800 outputs on two virtio GPUs), and Debian 13
  with Cinnamon 6.4.10 and Xfce 4.20.1 on X11 (one 1280x800 output), the
  latter on a `fresh` overlay with the checkout's wheel installed by
  `install.sh --wheel` (42 tools). The motion window needed `python-cairo`
  (Arch) and `gir1.2-gtk-4.0` with `python3-gi-cairo` (Debian), installed in
  the VMs; Debian also got ffmpeg. The Hyprland VM has no ffmpeg, so its
  export was refused with the install line, as designed.
- **Everything works on all four**: `system_capabilities` names
  `capture.history` and `capture.record` as supported with the desktop's
  backend; the history opens with `desktop_unlock`; recordings at "every
  frame" and at 15 fps, `screen_frames` (changes, contact sheet), a clip of
  the history, an MP4 export (KDE and X11: libx264, 0.33-0.41 s for 3 s),
  and a recording that runs until stopped ends with the grant (its files
  complete, `HELPER_STOPPED` or `REVOKED`). Afterwards `screen_frames` on
  the history is refused. 0 failures in the last run on each desktop.
- **Rates delivered** (the busy monitor, 5 s recordings; "every frame" is
  the poll ceiling, 30):

  | | every frame | asked for 15 | one grab |
  |---|---|---|---|
  | KDE Plasma (two monitors) | 150 frames, 30/s | 75, 15/s | under 16 ms (both monitors in one 33 ms tick) |
  | Hyprland (two monitors) | 72 frames, 14.7/s (median gap 68 ms) | 68 | about 35 ms |
  | Cinnamon (one monitor) | 150, 30.0/s (33.3 ms) | 75 (66.8 ms) | well under 33 ms |
  | Xfce (one monitor) | 150, 30.0/s (33.2 ms) | 75 (66.9 ms) | well under 33 ms |

  Hyprland is held back by its grab: a fresh Wayland connection, an
  image-copy session and a shm buffer per frame, two monitors per tick.
  With the box changing 10 times a second, 49 of its 55 changes were in
  the recording. On KDE, when the motion window could not draw (no
  `python-cairo` yet), a 5 s recording kept 2 frames: identical frames are
  dropped, so a still screen stores nothing.
- **What capture costs** (no grant / the history at 15 fps / the history
  and a recording at every frame):

  | | compositor | helper | X server |
  |---|---|---|---|
  | KDE Plasma | KWin 60 / 84 / 116 % | 0 / 11 / 28 % | - |
  | Hyprland | 108-142 / 200 / 215 % | 0 / 21 / 37-39 % | - |
  | Cinnamon | 180 / 154 / 145 % (not measurable against the motion window's load) | 0 / 10 / 21 % | 13 / 13 / 16 % |
  | Xfce | xfwm4 2.4 / 2.4 / 1.9 % | 0 / 35 / 54 % | 7 / 13 / 17 % |

  On X11 the helper also draws the grant's frame windows, which the
  history's share cannot be told apart from; Xfce's 35 % include it. The
  history and a recording poll separately, each a grab per monitor and
  frame, as GNOME's have a share each.
- **A layout change ends a recording, and the history.** A recording
  running until stopped, then the layout changed from the VM:
  - KDE, `kscreen-doctor` moved one output by 100 px (the frame size
    stays): `DISPLAY_CHANGED`, the last frame 1.91 s after the start, the
    move at about 1.5 s; the history reopened on the next calls.
  - Hyprland, `hyprctl eval 'hl.monitor(...)'` moved Virtual-2 by 100 px:
    `DISPLAY_CHANGED` 0.42 s after the command. In an earlier run the
    grant's frame proof failed first and the lifecycle ended it
    (`BACKEND_UNAVAILABLE`); both are fail-closed. Restoring Virtual-2
    alone made Hyprland push Virtual-1 to x=2560 to avoid an overlap, so
    the check restores both.
  - X11, `xrandr --mode 1680x1050` and back: `HELPER_STOPPED` after 0.21,
    0.42 and 0.63 s, because the resource guard closes the helper when the
    grant's frame no longer covers the monitor. The history then stays
    closed until a tool starts a new helper for the grant (after a
    `screen_capture` it was back, and the clip and export passed). That is
    the V1 design (the history is asked for only through the grant's live
    helper), not new in V5.
- **A screen lock ends a recording**: Xfce's own locker locked the VM
  during one run, and the recording that was running ended as
  `SCREEN_LOCKED` after 0.9 s, its 25 frames kept.
- **What this decides**: the poll ceiling stays at **30 frames a second**:
  KWin and X11 deliver it in the VM with room to spare, and a higher one
  would only multiply the compositor's copying. Hyprland is documented as
  slower (about 15 on the busy one of two monitors here) rather than
  rebuilt; a persistent image-copy session that waits for damage is the
  way to every painted frame there, and is not done
  ([capture.md](../native/capture.md#deliberately-not-done)).

On the reference desktop (GNOME, unchanged code path) a throwaway daemon
from the checkout passed `test_e2e.py` (268 passed, 9 skipped, no agent)
and `tests/readiness/check.py --desktop` (legacy and HTTP): its 1-minute
grant opened the screen history on both monitors 49 ms after
`desktop_unlock`, and `desktop_lock` closed it 39 ms later. No recording
of the real screen was made: the maintainer's session was active.

Not measured: physical KDE, Hyprland or X11 machines (GPU compositing
makes the copies far cheaper), monitors larger than 1280x800, a 4K X11
root, and Wayland fractional scaling with recording.

**The KDE layout poll's own cost** (measured afterwards, 2026-12-13, the
same Arch VM with Plasma 6 and two 1280x800 outputs, the 1bcf1ac helper).
While a history or a recording runs, the helper reads the layout once a
second by running `kscreen-doctor -j`. A logging wrapper put first in the
throwaway daemon's `PATH` timed every call; the grant opened the history
on a still screen and stayed open 30 s; no input was sent.

- **Rate**: 29 calls in 30 s (0.97 a second). The 2 s KScreen table cache
  does not apply to the poll. No call came in the 5 s after
  `desktop_lock`.
- **One call**: 20.5 ms of wall time and 17.0 ms of CPU (median, max 45.6
  ms). Run alone 30 times it took 18.9 ms and 16.4 ms (17.2-43.8 ms).
- **What it costs**: 1.9 % of one core in the `kscreen-doctor` processes,
  and 0.17 % in KWin, which answers them (KWin was at 0.0 % idle; one call
  a second without pcbridge). The history itself cost KWin 46 % and the
  helper 9 % in the same window. The poll is about 4 % of what the history
  costs. A KScreen D-Bus signal could replace it; at this cost the poll
  stays as it is.

## Accessibility (AT-SPI)

- **Password fields have role `password text` and nothing else** (no state
  bit; `SENSITIVE` means enabled). The gate must look at the role.
- **`get_extents` coordinates are wrong.** Clicks use `Action.do_action`;
  without an `Action` there is an error, never a coordinate fallback.
- **Element identity is the app's bus name + object path** (`:1.44` +
  `node.path`). When a node was inserted, 20 of 33 index paths shifted and
  0 of 33 object paths did. Search by role + label was removed: one window
  had three "Close" buttons and the third closed the window.
- **Raw AT-SPI D-Bus is not libatspi**: GTK4's `GetRoleName` says
  "application"/"generic"/"button" where libatspi says
  "frame"/"panel"/"push button"; `GetActions` is localized, `GetName(i)` is
  not. The native reader maps role numbers with libatspi's table. Native
  dump 14-18 ms vs Python 100-112 ms; window list 6.6 vs 102 ms.
- **An application's answer proves nothing**: `DoAction` on a disabled
  button returns false; `SetTextContents` returns true on a 5-character
  field that kept 5 characters, so written text is read back
  (`TEXT_MISMATCH`). `InsertText`'s length argument is ignored. PyGObject
  pitfall: `get_text_iface()` is the node itself; call
  `Atspi.Text.get_text(node, 0, n)`.
- **AT-SPI may mark no window ACTIVE** (after login, or with a native
  Wayland game in front); focus then comes from the extension's
  `FocusedWindow`. Electron apps show their window but not its contents
  (Vesktop: 0 nodes).
- **GNOME's overview blocks the Wayland clipboard**: `type` after `super`
  switches to raw keys.
- **ACTIVE is missing or stale for some windows (2026-11-15).** Helium
  (Chromium) and the GNOME file chooser (`xdg-desktop-portal-gnome`) had
  the focus with no window marked ACTIVE, so `ui_dump(target="focused")`
  and `window_list` found no focused window; Free Download Manager kept
  ACTIVE after Helium and Claude (Electron, never ACTIVE) took the focus.
  Since 2.10.3 the host passes the extension's `FocusedWindow` title,
  `wm_class` and app id to the helper (`accessibility.focus_hint`), and a
  window of that title, narrowed by application name, wins over ACTIVE.
  Checked live: with a second Helium (own profile, "about:blank - Helium")
  in front, the 2.10.2 helper found no focused window and the 2.10.3 one
  named it by pid, while the user's own Helium stayed apart.
- **The EDITABLE state does not mean EditableText (2026-11-15).** Free
  Download Manager's Qt Quick text fields carry `editable` with `Text` and
  `Action` but no `EditableText`, so `SetTextContents` is impossible. Since
  2.10.3 `ui_dump` marks `editable` only with the interface and lists such a
  field as "editable by keyboard only"; it is typed into with `keyboard`.
- **A mouse click on a Chromium `<select>` picks the option under the
  pointer on release (2026-11-15).** In Helium the press opened the popup
  and the release chose "French" instead of leaving the list open.
  Keyboard type-ahead on the focused select (`keyboard` raw "Engl") chose
  the right option. Focus a Chromium select and use the keyboard.

## Windows and applications

- **Raising a window through the extension: 4.4 ms average** (3-6 ms,
  2026-09-12) against 6701 ms through GNOME search (~1500x).
- **`gtk-launch` puts the app in the caller's cgroup**; from the service a
  restart would kill it. `systemd-run --user --scope` costs +60 ms and gives
  the app its own scope.
- **GNOME search finds more than applications** (chats, files, settings);
  with no match Enter opens a web search in the browser. Only installed
  application names are typed, and the result is verified against the
  `.desktop` entry.
- **The extension's `ActivateWindow` rereads the grant on every call** and
  checks `until` (revoke zeroes it); it refuses `skip-taskbar` windows and
  ambiguous names.

## Safety and grant

- **The grant slides**: `until` moves to `now + 90 s` on every action,
  `hard_until` is the ceiling. In a real task with thinking in between it had
  to be reopened four times (2026-09-20).
- **Every `desktop_unlock` writes a new `grant_id`**, and a native helper is
  bound to one grant: a second unlock closed the share and every later
  capture said `REVOKED` until fixed by rebinding helpers per grant.
- **`[desktop] enabled = false` turns off only the desktop tools.** Shell,
  agent, file and tmux tools keep working and are audited instead.
- **Measured gate costs**: screen lock query p50 2.9 ms, lease touch p50
  0.03 ms (12 ms when written).

## The resident daemon (2.0)

- **Cold start to `tools/list`**: 1.x per-client server 692.8 ms; 2.0 relay
  to a running daemon 22-47 ms; with the daemon stopped, socket activation
  693-711 ms; with no daemon at all, the in-process fallback 700 ms.
- **Relay overhead ~0.1 ms per call** (40 calls; budget 5 ms). Relay RSS
  14 MB; daemon RSS 117 MB (1.x per-client process 92 MB each).
- **Faults**: `kill -9` of the daemon -> the in-flight call gets a retryable
  error after 9.8 ms, the next call succeeds after 1981.6 ms; stopped daemon
  743.5 ms; stale socket 719.6 ms; no runtime dir 700.3 ms; three clients at
  once 55.3 ms.
- **Jobs run in their own `pcbridge-job-<id>.scope`** and survived `kill -9`
  of the daemon (scope cost ~12 ms). `pcbridge stop` still ends them.
- **A job's time limit also closed the GUI app it started** (2026-11-28,
  2.11.1): Helium opened through `shell_run_background` moved its main
  process into its own `app-org.chromium.Chromium-<pid>.scope`, but its GPU
  and renderer processes stayed in the job's scope (1 h 5 min of the CPU
  time there, 1 min 37 s in Helium's own). When the 1800 s default ran out,
  the job was stopped (`exit_code` 130, 5.0 s after the deadline) and the
  browser closed with it, with no crash report and no coredump. Since 2.11.2
  `shell_run_background` and `agent_run` jobs have no time limit unless the
  call sets one.
- **The daemon restarts itself for a new install only when idle** (no job,
  no grant, no call in flight; exit 75, systemd restarts it). An install
  must write its version stamp BEFORE restarting the daemon, or the new
  daemon restarts once more five seconds later (seen in the journal).
- **A late answer to a cancelled request killed the MCP SDK's stdio server**
  (an assertion in `RequestResponder.respond`); `app.py` drops such answers.
- **`free` prints "Bellek:" under a Turkish locale** (2026-11-15), so the
  memory line of `system_status`, which looked for "Mem:", had always been
  empty here. The commands behind `system_status` run with `LC_ALL=C`.
- **A `sqlite3.Connection` used as a context manager is committed, not
  closed** (2026-11-16). Since Python 3.11 it sits in a reference cycle
  with its statement cache, so the handle to `oauth.db` stayed open until
  the cyclic GC ran. The code closes it itself now.
- **`systemctl --user restart pcbridge` does not update running stdio
  clients**: before 2.0 each client ran its own server process that lived as
  long as the client (five were seen, one a day old). With 2.0 clients talk
  to the daemon through the relay; a client started before the install keeps
  its old process until it restarts.

## Keep awake while jobs run

Measured 2026-10-11 for `[power] keep_awake`. Method: in the two Arch test
VMs (systemd 261), an idle-suspend timeout of 60 s, one QMP `send-key` to
start the idle clock, then QMP `query-status` every 5 s; "suspended" is a
real guest S3. Each desktop slept at 60-65 s with no inhibitor. The checkout's
daemon ran as a `systemd-run --user` service, like `pcbridge.service`, and a
job came from `shell_run_background` through `pcbridge stdio`.

- **Each desktop honors a different inhibitor**, so one kind does not cover
  them all:
  - **GNOME 50**: `gnome-session-inhibit --inhibit suspend` kept it awake
    for 150 s (InhibitedActions = 4). gsd-power reads gnome-session's
    InhibitedActions, not logind. A logind `sleep:idle` block also kept it
    awake, but only because systemd 261 refused gsd-power's own suspend
    (`BlockedByInhibitorLock` in the journal). systemd 255 skips block
    inhibitors that the caller's own user holds (`ignore_uid` in
    `manager_is_inhibited`), so on Debian and Ubuntu logind would not stop
    GNOME.
  - **gsd-power never suspends a VM on idle** (`gsd_power_is_hardware_a_vm`).
    The GNOME numbers needed `gnome.is_vm=0` on the kernel command line.
    `CHASSIS=desktop` in `/etc/machine-info` did not help. After a suspend,
    gsd-power does not set its timer again until there is input, so every
    round started with a key press.
  - **KDE Plasma 6.7.5**: a logind `idle` block kept it awake but also
    stopped the screen lock. With a 1-minute autolock, LockedHint stayed `no`
    for 110 s; without the block it was `yes` at 110 s. PowerDevil's
    PolicyAgent maps `idle` to ChangeScreenSettings and `sleep` to
    InterruptSession. A logind `sleep` block kept it awake and the screen
    locked. On systemd 261 that block also refused Sleep chosen on purpose
    (PowerDevil `suspendToRam`): the screen locked and the machine stayed
    up. `kde-inhibit --power` kept it awake for 150 s, the screen locked,
    and `suspendToRam` suspended in 5 s, so pcbridge uses kde-inhibit there.
  - **kde-inhibit exits 0 and runs its command even when PowerDevil is not
    there**, with no session bus or under a bare `dbus-run-session`.
    PowerDevil lists the inhibition as `["Running Script", "cat"]`, but only
    about 5 s after it is asked (empty at 2 s). pcbridge confirms it after
    6 s and otherwise falls back to the logind `sleep` block.
  - **Hyprland 0.56.2 with hypridle 0.1.8**: hypridle reads only logind's
    `idle` block (`BlockInhibited`). While one is held it skips every timeout
    rule: the suspend rule, and a stand-in lock rule too. Only a rule with
    `ignore_inhibit = true` still fired. hypridle picked up an inhibitor taken
    after it started. Stock Hyprland starts hypridle with no config, so it
    does nothing until the user configures it.
- **Without polkit, logind grants no inhibitor to a user**:
  `Failed to inhibit: Access denied`, measured on the Hyprland VM before
  polkit was installed. A `systemd-run --user` service outside any session
  is granted one when polkit is present (polkit uses the user's display
  session).
- **End to end, through the daemon**, on GNOME (gnome-session), Plasma
  (kde-inhibit, confirmed) and Hyprland (logind idle): the machine stayed
  awake 150 s while the job ran; once the job was cancelled the inhibitor was
  released within a 2 s poll and the machine slept at 60-65 s. The
  reference machine (Zorin, GNOME 46, systemd 255) registered the inhibitor
  as app id `pcbridge` with flags 4 and removed it afterwards. Suspend is
  turned off there, so it was not let sleep.
- **The inhibitor dies with the daemon**: it is a child running `cat` on a
  pipe from the daemon. A SIGKILLed daemon closes the pipe and the holder
  exits (contract and integration tests).
- **Not measured**: GNOME's lock while the gnome-session inhibitor is held.
  The VM's GNOME runs under SDDM and never locks without GDM; the source
  ties the lock to the IDLE flag, which pcbridge does not set. Also not
  measured: Sleep chosen on purpose on GNOME with the inhibitor held, lid
  close (a VM has no lid), and physical hardware for Plasma and Hyprland.
- **A virtio-gpu hang is not pcbridge**: after many suspend cycles,
  `kwin_wayland` stuck in D state in `virtio_gpu_queue_fenced_ctrl_buffer`
  made every suspend fail with "1 tasks refusing to freeze". That held with
  the daemon stopped too. A VM reset cleared it.

## Browser tools (removed in 2.7.0)

pcbridge 2.6.0 drove a browser of its own: seven `browser_*` tools on a
dedicated Chrome, Brave or Chromium profile over CDP, a keeper process
holding the pipe, the window hidden on GNOME, Plasma and Hyprland, and a
take-over page for a phone. 2.7.0 removed them (ROADMAP, *Decided
against*). The measurements behind them, from attaching to the everyday
profile to hiding the window on each desktop, are in this file at tag
`v2.6.0`.

## GNOME Shell extension

- **GNOME 45+ caches extension ESM modules.** `disable/enable` does not
  reload the code; only a new login does. Develop in a nested or headless
  shell.
- **Deleting the extension directory does not stop the running extension**;
  `gnome-extensions disable <uuid>` does, immediately. Once this was said
  wrong and the machine had to be restarted.
- **Every nested shell run leaves ~13 session services** (gvfsd,
  tracker-miner, dconf, at-spi...). After ~20 runs 298 orphans filled
  `fs.inotify.max_user_instances` (128) and `Gio.FileMonitor` silently stopped
  (`test_state.js` 23/23 -> 11/23). `nested.sh` collects them: nested
  sessions use `/tmp/dbus-*`, the real one `/run/user/<uid>/bus`.
- **`Meta.CursorTracker.set_pointer_visible(false)` hides the real pointer.**
  The cursor overlay once broke clicking with a physical mouse; the fix
  applies the position once per frame (`Meta.Laters`): 263 of 1992 events
  drawn (58/s = frame rate) instead of 1992. Not yet verified with a
  physical mouse in a real session, so it is off by default. A physical
  mouse reports at ~1000 Hz.
- **`Clutter.Canvas` does not exist in this Mutter**; drawing uses
  `St.DrawingArea` + Cairo, and the context must be released with
  `cr.$dispose()`.
- **GNOME's monitor order is not pcbridge's** (`#0` is the primary); the
  extension works with geometry, not indices.
- **`Gio.FileMonitor` rate-limits to 800 ms**; fast changes merge.
- **A static frame costs nothing measurable** (CPU 0.45-0.55 %, +0.08 MB); a
  continuous animation cost 19-24 % CPU in the nested shell, from blending
  large translucent strips at 60 fps, whatever property was animated.
- **Never `set_from`/`set_to` on a `Clutter.PropertyTransition` before it is
  attached**: the property drops to 0. `actor.ease()` chains work.
- **The panel indicator and status file** (2.0) were run in a headless
  shell with only the new extension: icon, " 10m" label, four status lines,
  `Version` "2.0.0" over D-Bus, the kill switch ran `pcbridge lock`; the main
  loop had 0 late ticks. The same headless smoke passes on a GitHub runner.
- **Hiding the panel icon** (2.2, `indicator-mode = when-granted`) was run
  in headless GNOME Shell 46.0 and 50.5, each under its own
  `dbus-run-session`: started hidden with the mode preset, shown within a
  second of a grant file appearing, hidden again when it closed, and shown
  at once when pcbridge wrote `always`. The icon's visibility is reapplied on
  every update, because the panel shows an indicator's container when it
  adds it.
- **The terminal UI's Panel icon control** (2.4.1, 2026-09-24) was checked
  with a headless Textual screenshot and on the reference GNOME 46 session.
  The UI buttons changed `when-granted` to `always` and restored it; GSettings
  readback matched both clicks, and GNOME Shell logged the indicator shown
  and hidden while desktop control was closed. In the Arch Plasma 6 VM the
  backend reported that there is no pcbridge panel icon and refused a write.
  The focused UI and tool tests passed in the VM under Python 3.14; the
  extension's GJS logic tests also passed there with GNOME Shell 50.5
  installed. No keyboard or pointer input was sent on the reference desktop.
- **GNOME 50 dropped `addTopChrome`'s `affectsInputRegion` parameter**
  ("Unrecognized parameter", and the extension disabled itself at enable;
  measured in a headless GNOME Shell 50.5 in the Arch VM). Without it the
  strips follow their `reactive` flag, which is off.
- **With animations off, `actor.ease()` completes at once** and calls
  `onComplete` synchronously, so a chain that starts the next step from
  `onComplete` recursed without end ("too much recursion"). A headless shell
  has animations off; so does Reduce Animation in Settings.
- **GNOME 50.5 regression on September 30, 2026:** the current extension ran
  in a private headless Arch VM session with a fake grant file. Its D-Bus
  `Version` replied `2.4.2`, a direct ScreenCast frame decoded at 1280x720,
  and the extension logged active then inactive grant transitions. Its four
  edge checks and click-through summary passed. Across four 50-tick watchdog
  reports, no main-loop tick exceeded the 60 ms lateness threshold. Headless
  GNOME disabled animations: all 15 breathing samples stayed at 1.000, which
  is the intended stationary frame. The self-test now checks that state
  instead of requiring motion; its first run had falsely marked it failed,
  and the rerun reported no self-test failures. The four shell-independent
  GJS test files also passed 104 checks on GNOME 46's host libraries. No
  input or grant was sent to the host session.

## KDE Plasma

Measured 2026-09-23 in the Arch VM, Plasma 6.7.5 on Wayland, with the
probes in `tests/live/kde/`.

- **The frame and the tray icon in a virtual KWin** (2026-12-23, NixOS, KWin
  6.6.6 with `--virtual` under its own D-Bus and runtime directory, no system
  bus; no input sent, only the virtual screen captured).
  - **KWin takes a layer surface with an unknown namespace for a normal
    window**, so effects draw on it: `kde-rounded-corners` gave each of the
    four strips round corners and a white outline. With the namespace
    `on-screen-display` it draws nothing, and the strips stay on the overlay
    layer, above a full-screen window.
  - Two 1280x720 monitors: 8 strips, ready in 0.6 s. New strips after the
    second went to scale 1.5 (0.85 s), moved below the first (1.9 s), was
    disabled (0.75 s, 4 strips) and enabled again (0.75 s), and after a
    rotation (2.0 to 2.3 s; the layout is read every 2 s). One process all
    along.
  - Locked: not ready after 0.25 s and nothing of it in the picture of the
    lock screen; back 0.6 s after the unlock. Revoked: gone in 0.55 s. A 3 s
    grant: gone 3.5 s after it opened.
  - KWin's own hit test (`workspace.windowAt`) finds the full-screen window
    under the strips at all four edges, so clicks pass through.
  - Frame times: 16.8 ms (median) while it fades, 50 ms while it breathes;
    before, 50 and 250. At 2560x1440 the breathing costs KWin 2.1 % and the
    helper 4.5 % of one core (KWin: 0.0 % without the frame).
  - Tray, with a real `kded6` and `plasmashell`: registered in 1.1 s; other
    colors for a running job and an unlock within 0.9 s; still there after
    `plasmashell --replace`; registered again 1.1 s after `kded6` restarted;
    `Activate` opened the terminal UI in Konsole. The panel itself was not
    drawn in that session, so the colors were read over D-Bus.
- **The grant's frame and the tray icon on a physical Plasma machine**
  (2026-12-22, NixOS, Plasma 6.6.6 on Wayland, one 2560x1440 output at scale
  1; a throwaway daemon, no input sent, no screen captured). KWin accepts the
  layer-shell strips without a `.desktop` entry. Its presentation feedback
  came for all four strips, 28 to 232 ms old at three reads 5 s apart (the
  frame draws every 250 ms). The helper used 0.8 % of one core over 17 s,
  most of it the first second. The frame was gone within 2 s of the lock.
  Plasma's tray took the icon, and its menu's Unlock and Lock, called over
  D-Bus, opened and closed the grant.
- **September 30, 2026 regression:** the headless KWin smoke under a private
  session saw one 1280x720 virtual output, a successful KWin script reply,
  and a ScreenShot2 frame (4 ms call, 6 ms total). The full normal MCP check
  on the two-output Plasma VM passed with both the installed baseline and
  current checkout: window focus, a window shot, two full-monitor shots,
  Kate click and typed-text readback, OCR, grant close, post-lock capture
  refusal, accessibility restoration, and notification cleanup all passed.
  The current checkout used its freshly built release helper and source
  daemon. The first checkout attempts failed because the temporary service
  ran from the wrong working directory, then because KWin refused the new
  helper path until the disposable VM session restarted with its desktop
  entry already present. Pairing current Python with the installed older
  helper captured successfully but gave `ACTIVITY_UNKNOWN` because its idle
  record did not match the current format. After the passing run, the VM's
  installed entry and service were restored; the grant was closed and no
  jobs or test shell remained. This is VM evidence, not a physical Plasma
  machine or a full MCP run on GNOME.

- **Screen lock: `org.freedesktop.ScreenSaver` at `/ScreenSaver`**, owned by
  `kwin_wayland` itself (Plasma 6 runs the locker inside KWin). `GetActive`
  answers `b`; `ActiveChanged` is the signal. The name `org.gnome.ScreenSaver`
  is listed on Plasma too, but only as an activatable name from the
  installed GNOME packages; pcbridge does not ask it there.
- **Idle time is not on D-Bus.** `GetSessionIdleTime` fails with "not
  supported on this platform". KWin offers the Wayland protocol
  `ext_idle_notifier_v1` (version 2, with `get_input_idle_notification`),
  which a Wayland client has to hold open.
- **Screenshots: KWin's `org.kde.KWin.ScreenShot2`, 7-12 ms a frame** for
  `CaptureWorkspace` (2560x800) and `CaptureScreen` (1280x800), raw
  `QImage` format 6 (ARGB32 premultiplied) written to a pipe. No dialog, no
  flash, no sound. KWin allows it only for a program whose `.desktop` file
  lists `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2` with that
  program as `Exec`; others get `NoAuthorized`. The check follows the file
  within seconds (removing it revoked access after about 8 s). Authorizing
  the system python would let every python script take screenshots, so
  only the native helper is authorized.
- **KWin's alpha channel is blending residue.** In an ARGB32_Premultiplied
  frame of 1280x800, 2 pixels had alpha below 255; a monitor shows no
  transparency, so the helper drops the alpha byte instead of leaving holes
  in the PNG. Through the helper (debug build, conversion and PNG included)
  a monitor took 49-80 ms.
- **`zkde_screencast_unstable_v1` is not advertised** to an unauthorized
  client, so it was not measured; ScreenShot2 is enough.
- **The absolute uinput pointer maps to the whole canvas, exactly as on
  Mutter.** ABS range 0..canvas-1 from the logical layout: every target
  landed on the same pixel (5 of 5). With the right output at scale 1.5 the
  canvas is the bounding box (2133x800); a point below the smaller output
  is clamped onto it, as on Mutter.
- **The monitor table: `kscreen-doctor -j`.** `pos` is logical, `size` is
  the mode in physical pixels (logical size = size / scale), `rotation` is
  1/2/4/8 (none/left/inverted/right), and `priority` 1 is the primary.
- **A KWin script round trip takes 1-5 ms**: `loadScript` on `/Scripting`,
  `run` on `/Scripting/Script<id>`, and the script answers with `callDBus`
  to a name the caller owns. It lists windows (caption, resource class,
  desktop file, pid, frame geometry), reads the cursor, and
  `workspace.activeWindow = w` brings a window forward with no focus
  stealing prevention in the way. No authorization is needed. Through
  `kwin_helper.py` (a system-python process per call) `activate` and
  `focused` take 83-95 ms; with several Kate windows open, "kate" was
  ambiguous and nothing was activated, as the GNOME extension does.
- **Qt applications join AT-SPI only when `org.a11y.Status.IsEnabled` is
  true.** With it false the tree held no kate, konsole or plasmashell;
  setting it true made the already running ones appear within 2 s, and new
  ones join as they start. The switch is persistent: it is stored as
  `toolkit-accessibility=true` in dconf, so pcbridge restores the previous
  value when the grant ends.
- **A critical notification is the grant's signal on Plasma.** It stays
  until closed; `notify-send -p -w -A lock="Lock now"` prints its id, and a
  click on the button (sent through pcbridge's own pointer) printed `lock`
  and ended notify-send. `CloseNotification` from another process removed
  it from the screen.
- **wl-clipboard works without focus** (KWin offers `ext_data_control_v1`).
- **`gtk-launch`, `gio` and `kstart` are all present** with Plasma plus GTK.
- **A headless KWin in a CI container** (`kwin_wayland --virtual`, no GPU
  render node) composites with QPainter, and ScreenShot2 then answers every
  capture with "Screenshot got cancelled"; in the VM, where KWin uses
  OpenGL, the same call returns the frame in 4-6 ms. Arch's `kwin_wayland`
  also carries the file capability `cap_sys_nice=ep`, so a container needs
  `--cap-add=SYS_NICE` or exec fails with EPERM.

## Hyprland baseline

Measured 2026-09-27 in the separate Arch VM created by
`scripts/dev/hyprland-vm.sh`. This is an implementation baseline, not a
support claim. The VM has Hyprland 0.56.2, hyprlock 0.9.6, hypridle 0.1.8,
and xdg-desktop-portal-hyprland 1.4.1.

- **Actual uinput works through every visible glow edge.** On September 28,
  the isolated VM installed the existing package udev rule: `/dev/uinput`
  was mode 660, root:input, with tester's user ACL and no other-user access.
  The shared native input/gate/execution probe delivered click, drag, and
  scroll at all eight edges to two fullscreen GTK observers within one
  pixel. Two native screenshot centers mapped to (640,400) and (1920,400)
  and received actual clicks. Relative delta (100,0) produced 168 x pixels
  with the VM's acceleration, unchanged y, unknown cached absolute position,
  and accurate subsequent absolute recovery. Clipboard typing delivered
  exact Turkish text and restored the prior sentinel. Shift+A arrived with
  its modifier; revoke released held Shift in 43 ms at the final revision
  (8–43 ms across passing runs) without a next request.
  Keyboard focus remained on observer clients, geometry stayed unchanged,
  and grant/frame/input cleanup completed. Touch, pointer lock, and the rest
  of the acceptance matrix still require their own evidence.
- **The stock config warning affects reserved-area tests.** Its screenshot
  showed the autogenerated-config banner; without glow, monitor focus changes
  moved a 52-pixel reservation between outputs. Comparing the same exact
  observer focus before, during, and after the grant showed no reserved-area
  change from PcBridge. The tagged
  [error-overlay source](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/errorOverlay/Overlay.cpp)
  updates its reservation on focus changes. Keep this stock warning in the
  VM and control focus in layout assertions; do not alter production glow to
  compensate for a compositor overlay.

- **The session exists without an SSH desktop environment.** SDDM started
  Hyprland on `wayland-1`; the systemd user environment has
  `XDG_CURRENT_DESKTOP=Hyprland` and `HYPRLAND_INSTANCE_SIGNATURE`. Commands
  run from SSH need that session environment imported explicitly.
- **Runtime IPC is richer than a parsed config.** `hyprctl -j binds` returned
  48 bindings. Reported fields include `modmask`, `key`, `keycode`,
  `dispatcher`, `arg`, `submap`, `submap_universal`, `description`, `locked`,
  `mouse`, `release`, `repeat`, `longPress`, `non_consuming`,
  `auto_consuming`, `catch_all`, and `allow_input_capture`. Some default
  bindings report dispatcher `__lua` and an opaque numeric `arg`; the IPC
  result alone does not expose the body of that Lua action.
- **Selected-instance bind queries work.** With `-i` set to the VM's
  signature, `hyprctl -j binds` returned the same 48 entries and
  `hyprctl submap` returned `default`. An attempted switch to an undefined
  test submap was rejected by the compositor and left `default` active; a
  non-default submap transition still needs a registered VM test binding.
  The current [Hyprland IPC reference](https://wiki.hypr.land/configuring/core/advanced-configuration/using-hyprctl/)
  documents `binds`, `submap`, and the `-i` selector. The
  [current bind reference](https://wiki.hypr.land/Configuring/Basics/Binds/)
  describes flags including universal submap and input capture. Raw IPC
  values are retained because the VM reports `submap_universal` as a string,
  and future fields may differ.
- **A registered non-default submap is exposed without running its binds.**
  The later isolated fixture added four collision-checked runtime bindings:
  48 became 52, default changed to the registered custom submap and back,
  and cleanup restored the exact original table. Both production context
  functions preserved every raw IPC field and type; the spy recorded twenty
  queries, exclusively binds/submap. Repeat, locked, non-consuming, release,
  descriptions, and input-capture flags were observed. Universal was the
  string `true`. Device restrictions were accepted by Lua but omitted from
  binds JSON; no restriction meaning was invented. A `mouse:275` key reported
  mouse=false: the tagged [Lua binding implementation](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/config/lua/bindings/LuaBindingsToplevel.cpp)
  never sets that field. This fixture does not cover mouse=true. Callbacks
  remain opaque `__lua` references and were never executed. The tagged
  [handle removal implementation](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/config/lua/objects/LuaKeybind.cpp)
  removes matching key/modifier entries broadly even for :unbind on a handle;
  distinct fixture keys and conservative baseline collision checks protect
  existing bindings. The product context remains read-only.
- **Hyprland 0.56 uses Lua-form dispatcher arguments.** The legacy
  `hyprctl dispatch exec foot` failed with a Lua syntax error; the measured
  working form was `hyprctl dispatch 'hl.dsp.exec_cmd("foot")'`. This was a
  diagnostic VM launch, not a proposed pcbridge input backend.
- **The Wayland registry advertises** `ext_idle_notifier_v1` version 2,
  `hyprland_lock_notifier_v1` version 1,
  `ext_session_lock_manager_v1` version 1, `zwlr_layer_shell_v1` version 5,
  `zwlr_screencopy_manager_v1` version 3, and
  `ext_image_copy_capture_manager_v1` version 1. Advertisement does not
  prove a grant-bound screenshot succeeds.
- **Two virtio outputs were active** at logical `(0,0)` and `(1280,0)`, each
  1280x800 at scale 1; `hyprctl locked` answered `false`. A diagnostic
  `grim` call timed out after 8 seconds and produced no file. QEMU's
  `screendump` was black even while `hyprctl clients` listed a running foot
  window; neither is valid evidence of successful native capture.
- **Hyprland monitor JSON keeps mode pixels in `width`/`height`.** A runtime
  `hyprctl eval` change of Virtual-2 to scale 1.25 and transform 1 left its
  JSON `width=1280,height=800`, while its logical span became 640x1024
  starting at `(1280,0)`. The neutral resolver divided by scale and swapped
  axes once; the resulting canvas was 1920x1024. Reverting Virtual-2 and
  explicitly restoring Virtual-1 returned the two outputs to `(0,0)` and
  `(1280,0)`, both scale 1 and transform 0. A first scale-only change caused
  Hyprland to reposition Virtual-1 automatically to avoid overlap, so
  topology tests must query fresh compositor positions instead of assuming
  neighboring outputs stay fixed. `wlr-randr` listed both outputs but its
  attempt to change scale hung; `hyprctl keyword monitor` was rejected under
  the Lua parser. `hyprctl eval 'hl.monitor(...)'` was the measured working
  runtime control in this disposable VM.
- **The first plain `pcbridge` invocation raised a traceback because no
  config file existed.** The path was `PcbridgeApp.on_mount` ->
  `SettingsPane.load` -> `ConfigEditor` -> `locate_config`, ending in
  `SystemExit: No pcbridge config file found`. The VM was newly provisioned;
  this does not establish the cause of the separate user's reported error.
  After installing the example config at mode 0600, `pcbridge` remained open
  in a PTY for the full eight-second observation and rendered Overview,
  Settings, and Tools. The TUI itself is not inherently GNOME-bound. The
  later targeted fix catches SystemExit in SettingsPane.load, whose existing
  Exception handler did not catch it. A fresh empty-XDG VM invocation then
  remained open for eight seconds, rendered all five normal tabs and setup
  guidance, disabled grants, and created no config file. A configured plain
  `pcbridge` invocation also rendered all five tabs without a traceback.
  Actual Textual tests reproduced the locator failure across GNOME, KDE,
  Hyprland, and UNKNOWN, then verified unchanged tabs and inactive writes.
  Hyprland's panel-icon note now explains that no panel/tray is required;
  the native glow remains the visible grant signal.
- **Pre-Hyprland doctor misidentifies this session as GNOME.** With
  `XDG_SESSION_TYPE=wayland` and valid Hyprland IPC, it reported GNOME Shell
  missing, GNOME extension missing, and a Mutter monitor-table failure.
  `/dev/uinput` was present but not writable by the test user; that is a
  separate VM setup issue, not evidence that the input path works.
- **Doctor now inspects Hyprland without opening control or capture.** On
  September 28, the explicit desktop dispatch removed GNOME/KWin checks from
  this VM. Default discovery selected the packaged release helper, whose
  grantless handshake reported the image-copy/output-source protocols. The
  release build has no test harness; its build ID is `unknown-dirty` because
  the VM sync intentionally omits `.git`. Doctor observed authoritative
  unlocked state, missing/fresh/dead native idle records, and inactive/active/
  closed frame state. A dead idle watcher produced ACTIVITY_UNKNOWN even
  with force. An active grant had trusted presentation on all eight strips;
  cleanup removed them. Doctor itself created no grant, state lockfile, input
  device, or capture. At this stage, version 0.56.2 was reported as untested;
  the release adds it to the tested-version list. Overall CLI doctor exit 1 remains truthful for outstanding
  installation/configuration checks; desktop diagnostics passing does not
  imply the entire installation is ready.
- **Detailed real input was verified with the default packaged release helper.**
  On September 29, GTK received right/middle buttons 3/2, recognized double/
  triple click counts 2/3, horizontal scroll dx +2/-2 with dy 0, and nine
  intermediate drag updates with button 1 held. Manual releases emptied held
  state. Without another native request, the five-second watchdog released
  Shift after 5.0013 seconds and left after 5.0002 seconds; notifications were
  retrieved once. The eight-edge/typing/shot/relative probe also passed with
  default release discovery; explicit revoke released Shift in 31 ms. The
  helper reported test_harness=false and build unknown-dirty (VM sync has no
  .git). Independent cleanup found no native helper, input observer, glow, or
  idle record left behind.
- **Cursor dispatch is a diagnostic observation, not equivalent input proof.**
  Actual selected Lua hl.dsp.cursor.move acknowledgments positioned the cursor
  at (640,600) and (1920,600), as reported by IPC. GTK reported no corresponding
  motion within one second; the first probe also saw none within three seconds
  on output 1. Distinct native recovery and target moves then delivered GTK
  motion on both outputs. Tagged source calls simulateMouseMovement without
  an explicit pointer-frame call there; framing explains a possible difference,
  but no protocol trace establishes the cause. The production uinput path is
  unchanged. See [the tagged action](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/config/shared/actions/ConfigActions.cpp#L1181)
  and [input handling](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/managers/input/InputManager.cpp#L186).
- **Remaining GNOME reporting assumptions were reproduced through real MCP.**
  On September 29, the VM panel_icon status returned a missing GNOME-extension
  error, and the monitor description mentioned GNOME panel menus and Super.
  The scoped fix dispatches all desktop kinds explicitly. Actual MCP status,
  show, and hide now return the Hyprland non-applicability note, with no panel
  or tray requirement and the native glow as the required grant signal.
  Monitor rows identify focused outputs, and the summary names Hyprland's
  focused default without assuming a bar or keybind. Unit spies also prove
  Hyprland and UNKNOWN never read/write GNOME settings or query the extension
  version. GNOME/KDE configured-primary labels and panel behavior are retained.
  The VM proof used desktop-disabled public example settings and opened no
  grant or capture. Review also reproduced an all-false focus table incorrectly
  labeled focused: Python and Rust had inferred focus on the first runtime row.
  A shared reversed-order fixture now preserves absent focus in both adapters;
  Python selects the first output by position and explicitly labels it as a
  fallback. This fixture case is not claimed as a real VM focus transition.
- **Portal services and native capture are separate observations.** The VM
  had xdg-desktop-portal 1.22.1-2, the Hyprland backend 1.4.1-2, GTK backend
  1.15.3-1, PipeWire 1.6.9-1, and WirePlumber 0.5.17-2. All five user services
  were active/running. Portal units were static; PipeWire's service was
  disabled while its socket activation was enabled. WirePlumber was enabled.
  The user manager carried Hyprland, `wayland-1`, and the instance signature,
  but no XDG_SESSION_TYPE or XDG_SESSION_DESKTOP; the VM session wrapper
  supplies the measured Wayland type. Public packaged portal preferences were
  `default=hyprland;gtk`, and the frontend and both implementations owned their
  D-Bus names. These observations do not prove effective request routing or
  browser screen sharing; private higher-precedence portal config was not read.
  See the [Hyprland portal documentation](https://wiki.hypr.land/Hypr-Ecosystem/xdg-desktop-portal-hyprland/)
  and [portal selection rules](https://flatpak.github.io/xdg-desktop-portal/docs/portals.conf.html).
  Setup only prints independent package guidance and does not change services,
  permissions, environment, or config. No tray or panel is required.
- **Compositor window identity includes more than a title.** On September 28,
  `clients` and `activewindow` returned a real foot client with address,
  `stableId`, PID, class, and title. The separate runtime window provider
  listed that client as active even without relying on AT-SPI. The current
  [naming reference](https://wiki.hypr.land/configuring/naming-conventions/)
  documents exact address/stable-ID selectors; dispatch still requires a
  separate acting test through PcBridge's shared gate.
- **The input idle protocol works on Hyprland 0.56.2.** The native watcher
  bound `ext_idle_notifier_v1` v2. A no-input observation advanced from
  2021 to 3022 ms in one second; QMP Shift press/release reset it to 0.
  The original PID-only record remained trusted after `SIGSTOP` (17066 ms),
  so version 2 now binds display, instance, process start ticks, and a
  compositor-confirmed heartbeat. Heartbeats use Wayland sync callbacks every
  500 ms, not timer writes. Stopping the watcher or compositor for four seconds
  returned UNKNOWN; resuming restored a fresh observation. Watcher death and
  a mismatched instance also returned UNKNOWN. The record age limit is 3000 ms.
  This validates observation transport; grant/mid-batch input acceptance remains.
- **Lock state comes from the compositor, not the locker process.** On
  September 28, Hyprland 0.56.2's `hyprctl -j locked` returned an actual
  boolean. The [tagged IPC implementation](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/debug/HyprCtl.cpp)
  reads `SessionLockManager::isSessionLocked`. Python and native readers
  measured unlocked -> locked -> unlocked with real hyprlock, then remained
  locked after SIGKILL of the locker. The VM's stock
  `misc.allow_session_lock_restore` was false; a replacement locker could not
  reclaim that dead lock. The test preserves the setting and requires a VM
  session reset afterward. Tests wait for hyprlock's `onLockLocked` callback
  before sending its documented test cleanup signal; an earlier signal
  was ignored while surfaces were still being presented. Native lock IPC
  has a 200 ms absolute operation deadline and a 4096-byte reply limit.
  Missing, malformed, oversized, or timed-out replies are UNKNOWN.
  At this measurement stage, production control was still closed pending a
  healthy visible frame.
- **The VM needs two actual virtio GPUs, with implicit VGA disabled.** On
  September 28, `/sys/class/drm` showed the original first output belonged
  to QEMU's implicit standard VGA, while only the second belonged to virtio.
  Mapped foot clients still produced all-black QMP frames; diagnostic grim
  timed out after sending its image-copy request. Adding `-vga none` resolved
  both symptoms. `max_outputs=2` alone left the second virtio connector
  disconnected under VNC. Two `virtio-gpu-pci,max_outputs=1` devices restored
  two real 1280x800 outputs with successful capture on each. The GTK pattern
  needed `python-cairo`, now included in VM provisioning. The repeatable
  diagnostic probe verified distinct magenta/cyan output markers and counters
  521 -> 522 on both outputs. It waits for displayed pixels because GTK's
  draw acknowledgment precedes Hyprland's fullscreen fade. This is independent
  graphics evidence, not acceptance of PcBridge's grant-bound capture path.
- **Native layer-shell strips match the reference pixels.** On September 28,
  eight `pcbridge-glow` layers covered the four outer edges of the two outputs,
  with depth 68 at 1280x800. All received `wp_presentation.presented` after
  about 700 ms. Empty surface input regions and keyboard interactivity NONE
  are explicit. The [layer-shell protocol](https://gitlab.freedesktop.org/wlroots/wlr-protocols/-/blob/master/unstable/wlr-layer-shell-unstable-v1.xml)
  specifies that exclusive zone -1 reserves no space and ignores panel
  reservations; zero would move the strip inward around a panel. With the
  existing fullscreen input fixture, every outer-edge sample changed RGB
  `(30,30,40)` -> `(124,124,130)`, matching white alpha 0.42 with 8-bit
  rounding. Inward samples matched the reference falloff within five channel
  values. Focus and fullscreen geometry stayed unchanged; all layers vanished
  after the native probe's breathing cycle/fade-out. This is renderer evidence,
  not grant, input-transparency, or crash-recovery acceptance. Production control
  remains closed until lease-bound frame health is implemented.
- **Lease-bound drawing health survives only fresh real presentation.** On
  September 28, the drawing-only native owner published eight-strip evidence
  bound to exact grant/epoch, session, writer and parent process identities,
  executable, and command arguments. The final first record was 76 ms old.
  Stopping the writer for 1300 ms made health unavailable. Python's LeaseStore
  flock blocked Rust health publication; after a 1300 ms hold, native validation
  refused the stale write and exited. Replacement/revoke/expiry and helper or
  owner death removed all layers. Fractional-scale rotation rebuilt surfaces
  under the same observer identity. The scratch leases used by this probe
  authorized no production input or capture; shared gate integration was
  still pending at this stage.
- **Monitor focus is transient, not a configured primary output.** A measured
  `hyprctl dispatch 'hl.dsp.focus({ monitor = "Virtual-1" })'` changed focused
  output Virtual-2 -> Virtual-1 while both positions, sizes, scales, and
  transforms stayed unchanged. Treating `focused` as a permanent primary bit
  in topology causes needless shot invalidation and frame reconstruction.
  The neutral table now marks `primary_is_focus`; default selection still
  follows the actual focused output, while its canonical configured-primary
  topology bit is zero. A VM owner probe switched focus to both outputs and
  checked fresh health every 50 ms for 1.2 seconds each: topology stayed
  `v1|0,0,1280,800,1.0000,0,0|1280,0,1280,800,1.0000,0,0` and visibility
  remained healthy throughout. Physical rotation/scale changes still rebuild.
- **Native visibility loss closes grant-bound resources independently of lock
  IPC.** The real selected-session provider refused a test resource without
  frame health, opened it after presentation, closed it 1079 ms after SIGSTOP
  of the writer and 51 ms after helper death, then refused another opening.
  Fresh presentation allowed resumption; a replacement grant never rebound
  the old native session. A recording-keyboard contract also measured Shift
  down followed by Shift up on frame loss while the lock observer slept for
  500 ms. The VM opened only the harness test flag, no input or capture.
  Python grant opening remained prohibited at this measurement stage.
  This probe also exposed a renderer/reader age mismatch (1200 vs. 1000 ms);
  both now use the common 1000 ms limit. `NativeClient` must pass the selected
  instance signature alongside Wayland display; its earlier allowlist dropped
  it and could not connect the helper to authoritative Hyprland state.
- **Python native frame ownership is exact and observable.** The drawing-only
  VM manager probe reopened the same child PID, preserved a replacement's
  lease and presentation when closing the old parent owner, and retired a
  killed child's own lease in 101 ms. An unavailable executable returned no
  grant success and left no layers. The production shared gate was still closed
  at this measurement stage, before resident CLI/TUI integration.
- **Resident shared-gate lifecycle now works in the disposable VM.** The
  actual `pcbridge unlock` process exited while the daemon kept eight strips
  presented. Replacement changed both grant and frame PID; closing a read-only
  consumer did not retire daemon ownership. SIGSTOP made CLI status paused and
  `window_list` returned typed `BACKEND_UNAVAILABLE`. SIGKILL retired that
  frame's lease in 102 ms. A real 10-second sliding expiry, both CLI and MCP
  lock, and daemon parent death all removed layers and closed control. No input
  or screenshot was requested by this probe. The configured minimum sliding
  timeout is 10 seconds; an initial 3-second test config was refused before
  starting a daemon. This is lifecycle evidence, not complete platform acceptance.
- **Unknown Hyprland idle cannot be forced.** Shared-gate contracts refuse
  UNKNOWN idle even with force and before each admitted action. Native recording
  keyboard evidence releases Shift on idle observer loss within 250 ms, without
  another call; late resources are immediately closed. The native VM visibility
  probe now runs its own real idle watcher and measured stale-frame closure at
  1029 ms and helper-death closure at 103 ms. Existing GNOME/KDE force semantics
  and the 615-check non-live desktop suite still pass.

### Hyprland output coverage during grant presentation

The dedicated VM frame was stopped while its presentation record was still
fresh; monitor 2 was changed to scale 1.25 and transform 1. Native and shared
gate operations both refused the old output proof before its 1000 ms age
limit, measured at 53 ms for the change and two checks. Resuming the frame
rebuilt valid presentation on the changed geometry; restoring both original
outputs rebuilt it again. The guard uses ordered output identities as well
as geometric topology, so renamed/swapped outputs cannot reuse old proof.
No input or capture was opened by this test resource probe.

### Grant-bound native Hyprland capture transport

The production helper captured both 1280x800 VM outputs with exact magenta/cyan
test-pattern markers and changing 631/632 counters. Output 2 at scale 1.25 and
transform 1 yielded correctly oriented 800x1280 pixels with counter 633, also
visually inspected. Frame-ready waits measured 18–28 ms; shared admission,
request, metadata verification, decoding, and test image saving totaled
218–247 ms. Explicit `desktop_lock` then refused capture with `REVOKED`.
No input was sent. These are native transport measurements, not complete
platform acceptance.

### Hyprland Python shots and MCP delivery

The actual Python/native provider captured both outputs at long edge 640:
normal output 1 was 640x400, rotated/fractional output 2 was 400x640.
Shot centers mapped to canvas (640,400) and (1600,512). Focused-window
region capture retained counter 633. Calling `desktop_lock` after the first
publication link withdrew every new PNG and metadata file. A resident daemon
returned two decoded 640x400 MCP images with exact counter 871 and the
different output markers. The same probe passed replacement, expiry,
stale/dead presentation, CLI/MCP lock, and parent death; dead-frame lease
retirement measured 101 ms. No input was requested.

The combined probe initially failed at `window_list`: actual stable IDs
`1800001e`/`1800001f` contain hexadecimal letters. The tagged compositor
[formats stableId as hexadecimal](https://github.com/hyprwm/Hyprland/blob/v0.56.2/src/debug/HyprCtl.cpp).
Decimal-only validation had passed earlier IDs accidentally. Regression
tests now cover the actual IDs, retain bounded identity validation, and
reject malformed IDs. This combined probe preceded the later input and
existing-platform regression checks.

### Hyprland activation by compositor identity

`hyprctl -j status` on the installed 0.56.2 session reported
`configProvider: lua`. The tagged implementation dispatches differently for
Lua and hyprlang providers, so version alone cannot choose the syntax.
The adapter queries that runtime field and sends only a generated exact
identity selector. Actual resident MCP `window_focus` changed focus between
the two test outputs/workspaces in 149–177 ms in the first combined run.
Equal test-window titles returned `ELEMENT_AMBIGUOUS` with unchanged focus.
The ordinary `computer_batch` focus path also passed without opening input
devices. A test foot client moved to `special:pcbridge-focus` was focused
from another window, and a real xterm client had `xwayland: true` and gained
the exact requested focus. Existing provider contracts cover the hyprlang
argument vector; that config provider has not yet been exercised in this VM.
One probe initially assumed a focused baseline window and failed because a
previous test had closed it; the probe now selects a known mapped VM window.
This activation probe preceded the later input and platform acceptance runs.

## Terminal UI (settings CLI)

Measured 2026-09-24 on the reference machine, gnome-terminal 130x40, the UI
started from the checkout, driven with pcbridge's own pointer and keyboard.

- **Mouse clicks work in gnome-terminal.** Tabs, the section list, table
  rows, buttons and the search box all took virtual-pointer clicks; Textual
  reads the terminal's mouse reports, nothing else is needed. Tooltips show
  on hover.
- **The first screen is ready in 0.27 s; the status and the tool list fill
  in by 1.0 s.** `import pcbridge.tools` alone costs 0.55 s (it pulls in
  FastMCP), so the tool count and the catalog are built in worker threads,
  never on the screen's thread. `pcbridge --version` stays at 27 ms: nothing
  of the UI is imported unless the UI runs.
- **Building the tool catalog takes 0.65 s** (0.58 s imports, 0.07 s for the
  registration), so it is not cached.
- **Idle cost: 6.2 s of CPU over an 8 min 23 s session** (about 1.2 %), with
  the grant refreshed every second and the status every 10 s.
- **Quitting restores the terminal**: after `q` the shell prompt came back
  clean, with no leftover mouse reporting.
- **A one-key unlock is a hazard.** Typing `click` after clicking a tab sent
  `l` to the tab bar, not to the search box, and the `l` binding locked the
  grant. Locking by accident is the safe direction; unlocking by accident is
  not, so `l` asks before it unlocks (the button, a deliberate click, does
  not).
- **Raw typing on the `tr` layout turns `i` into `ı`**, so a raw-typed
  search for "click" matched nothing. Not a UI bug; the clipboard path
  (unavailable during this check) or words without `i` avoid it.
- **In the ANSI theme a disabled button gets `border: tall ... !important`**,
  which cuts a one-line compact button to its top border; the app's CSS
  resets it. A checkbox shows the same glyph either way and differs only by
  color, so the Tools filter is a button that names its state.
- **A sliding grant has two ends.** The bar showed `1:29 left` while the
  overview said `19:46`: `until` slides to the last action plus
  `unlock_idle_seconds`, `hard_until` is the ceiling. Both are shown now.

## MCP clients (connections)

Measured 2026-09-24 on the reference machine, first in a throwaway HOME,
then on the real clients (each switched off and on again, and checked with
the client's own listing).

- **Claude Code 2.1.276**: `claude mcp add/remove -s user`; `claude mcp get
  pcbridge` reports "Connected" after a reconnect.
- **Codex 0.155.1** honors `enabled = false` in `[mcp_servers.pcbridge]`:
  `codex mcp get pcbridge` prints "pcbridge (disabled)". Switching it off and
  on again left `config.toml` byte-identical, per-tool approval tables
  included.
- **Antigravity CLI (agy) 1.2.7** writes `~/.gemini/config/mcp_config.json`
  (not `~/.gemini/antigravity/mcp_config.json`, which is older) with a
  `disabled` flag; `agy mcp add NAME -- CMD ARGS` updates an entry in place,
  `agy mcp disable/enable` flip the flag.
- **Hermes Agent 0.20.6**: `hermes mcp add` connects to the server, lists its
  tools and asks "Enable all 37 tools? [Y/n/select]"; over an existing entry
  it first asks "Overwrite? [y/N]". An unanswered question prints
  "Cancelled." **with exit 0** and changes nothing, which is how a first
  version kept the old command; pcbridge now answers both and re-reads the
  file. Hermes rewrites `config.yaml` itself and appends its commented
  default blocks; nothing else changed. `hermes config path` names the
  active profile's file in 0.23 s.
- **OpenCode 1.18.29** reads `mcp.pcbridge = {type: "local", command: [...],
  enabled}` from `~/.config/opencode/opencode.json` (the shape of the SDK's
  `McpLocalConfig`): `opencode mcp list` showed "✓ pcbridge connected", and
  "○ pcbridge disabled" after `enabled: false`. `opencode mcp add` is
  interactive and there is no `remove`, so the file is edited.
- **Pi 0.85.0** has no MCP; the `pi-mcp-adapter` 2.32.1 extension reads
  `~/.pi/agent/mcp.json` (or `$PI_CODING_AGENT_DIR`) and skips an entry with
  `disabled: true`.
- **Pi 0.87.1 and pi-mcp-adapter 3.0.0 (2026-09-27)**: the installed adapter
  reads `~/.pi/agent/mcp-adapter.json` (or `$PI_CODING_AGENT_DIR`) and no longer
  loads `~/.pi/agent/mcp.json`. Its 3.0.0 changelog dates this config cutover
  to 2026-09-26. The real Pi config had a disabled pcbridge entry in
  `mcp-adapter.json` and no `mcp.json`; the old pcbridge connect created
  `mcp.json` while leaving the adapter entry disabled. The files were restored
  byte for byte after that reproduction. With the fix, `pcbridge connect pi`
  enabled the adapter entry, Pi opened in RPC mode without an extension error,
  and `/mcp-adapter reconnect pcbridge` reported 37 tools and 0 resources.
  The same files were restored byte for byte after the live test.
- **oh-my-pi 18.3.0** (`bun install -g @oh-my-pi/pi-coding-agent`, no model
  signed in) reads `~/.omp/agent/mcp.json`: `/mcp list` showed "pcbridge ●
  connected", `/mcp test pcbridge` "Tools: 37", and "◌ inactive" after
  `enabled: false`. Its own `/mcp enable`/`disable` write `enabled`
  true/false on that entry (and add `$schema`), which `pcbridge clients`
  reads back. The directory follows `PI_CODING_AGENT_DIR` (the variable Pi
  uses too) and `PI_CONFIG_DIR`. With the Claude Code source switched on
  (`enabledProviders: [claude]` in `config.yml`; the claude, codex and
  opencode sources are off by default), omp also starts the pcbridge entry
  of `~/.claude.json`: an entry of its own with `enabled: false` wins over
  it, and without one only `disabledServers` keeps it off ("Disabled
  (discovered servers)"). `disabledServers` always wins; `enabledServers`
  overrides `enabled: false`.
- **Three clients still ran the pre-2.0 command** (`.venv/bin/python -m
  pcbridge.server --stdio` from the checkout): agy, Hermes and Pi. `pcbridge
  clients` marks such an entry `outdated`; it still works through the
  relay's fallback, and `connect` updates it.

## Build and test

- **`cargo test` stops after the first failing target**; later test
  binaries do not run and do not show up. Use `--no-fail-fast`.
- **PipeWire build headers**: `libpipewire-0.3-dev` 1.0.5 and `libclang-dev`
  (bindgen); `libspa` 0.10.1 needs 0.3.65 or newer (0.3.48 fails, see
  [the native helper below glibc 2.39](#the-native-helper-below-glibc-239-2026-11-12)).
  Runtime: `libpipewire-0.3-0t64`, `libc6` >= 2.35 for the release helper
  built on Debian 12 (a build on Ubuntu 24.04 needs 2.39), `libgcc-s1`.
- **In a GTK4 test window do not use `Gtk.EventControllerLegacy`**: PyGObject
  passes `None` as its event and GTK swallows the exception.
- **The non-live suites used to read the machine they ran on** (screen lock,
  idle time, monitor table, the real config); the first CI run showed it.
  They are hermetic now; live checks need the `PCBRIDGE_TEST_*` flags.
- **Arch (2026-09-23)**: Python 3.14, libpipewire 1.6.9, libclang in
  `/usr/lib`. A stream that disconnected itself inside its own process
  callback crashed libpipewire 1.6.9 right after the callback returned
  (SIGSEGV, every run); libpipewire 1.0.5 tolerated it. Python 3.14's venv
  has a `𝜋thon` alias that tar cannot store in a C locale, so packaging
  drops it. The package's venv is bound to the Python minor it was built
  with; `depends` pins it.
- **A checkout named `~/pcbridge` shadows the installed package** when a
  process starts in the home directory (the service does): `python -m`
  puts the working directory first. `-P` turns that off.
- **The contract suites read the desktop they ran on**: inside a Plasma
  session every GNOME expectation became a KDE one (16 failures). They pin
  `XDG_CURRENT_DESKTOP=GNOME`; the Plasma tests patch the detection.
- **A container's PID 1 may not reap** (2026-11-16): in the package test
  containers a killed job's grandchild stayed a zombie, which
  `kill(pid, 0)` reports as alive. `oscompat.pid_alive` reads the state
  from `/proc` as well.
- **The headless KWin smoke job fails now and then** with "Message
  recipient disconnected from message bus without replying" from
  `CaptureWorkspace`, since at least 2026-11-07. It is experimental and
  allowed to fail.
- **`test_e2e.py` section 12 runs a real `claude -p` and spends quota**; it
  used up a daily limit once (2026-08-03). Run with `PCBRIDGE_TEST_NO_AGENT=1`.

## Past accidents

Both came from acting on an unverified assumption, and both now have a
guard in the code (the guards limit damage, they do not make it impossible):

- **2026-08-02**: a click on an assumed editor window landed on the desktop;
  the `ctrl+a` + `Delete` that followed moved 23 desktop items to the trash.
  Now a click that moves focus stops the sequence (`batch_check_focus`).
- **2026-08-03**: a click based on a 69-second-old screenshot landed in
  another application. Now stale shots are refused
  (`agent_shot_max_age_seconds`, default 60 s).

### Shared desktop request cancellation on Hyprland

- The pinned FastMCP Client.call_tool wait can be canceled locally without
  sending notifications/cancelled. A VM diagnostic doing only task.cancel()
  left Shift held and delivered the later Shift+A sentinel. Source inspection
  confirmed that Client.cancel(request_id) is the explicit notification API;
  a canceled local wait is not a server cancellation signal.
- A corrected probe observes the actual request ID through read-only public
  FastMCP middleware, sends Client.cancel for that ID, and keeps client/server
  alive through the original batch deadline. Before the shared execution fix,
  the packaged release helper still held Shift throughout 4.501 seconds and
  sent the later sentinel. After the fix, the same actual request ID 3 was
  canceled, Shift released in 50 ms, no sentinel event appeared during 4.504
  seconds, and system_capabilities still responded. Normal desktop_lock and
  runtime cleanup left no helper, idle watcher, glow layer, or input observer.
- Shared cancellation checkpoints cover admission, action boundaries,
  successful sequence exit, batch/rate waits, and move-to-click settling.
  They do not touch the grant during a wait. Cleanup occurs while the sequence
  still owns its execution flock. Contracts verify that cancellation while
  waiting for ownership preserves the current owner's held input, replacement
  holds survive old cleanup, normal completed holds remain, and cancellation
  of a general shell tool does not release desktop input. Native operations
  are bounded atomic calls; this does not establish forced interruption or
  rollback of already dispatched input. These measurements use the isolated
  Arch/Hyprland VM, not the maintainer's GNOME session.

### Normal MCP sequence lifecycle on Hyprland

- With public sliding timeout 10 seconds and hold timeout 20 seconds, the
  normal MCP batch held Shift, waited 11.5 seconds, and attempted a sentinel.
  The native key release occurred 30.93 ms after the read-only actual lease
  deadline; the next action was refused, done=2/3, with no sentinel and no
  active grant/frame. Automatic owner cleanup retires the expired identity,
  so the observed structured code was REVOKED rather than GRANT_EXPIRED.
- Explicit desktop_lock during the wait released Shift in 57.89 ms and
  stopped the next action. Normal replacement desktop_unlock released the
  old Shift in 50.79 ms, produced a distinct grant identity, and stopped the
  old batch with REVOKED. A Ctrl hold request queued while the old batch
  remained pending started after old cleanup, remained held for the bounded
  observation, and released only on its own normal keyboard release call. The replacement
  grant stayed active and visible; no old sentinel arrived.
- A real native unknown-key validation failure after hold plus a short
  100 ms wait released Shift in 319 ms from observed key down. The MCP error
  result arrived at 327 ms; these observations do not identify the exact
  internal exception timestamp. The batch completed 2/4 actions, sent no
  sentinel, and the same grant then sent an observed lowercase b press and
  release with Shift false. The current native error mapping reports
  INVALID_FRAME with the actual unknown-key message.
- The expanded probe reran genuine MCP cancellation (observed request ID 4):
  release in 51.39 ms, no later sentinel, and a responsive server. All acting
  tests used normal MCP calls, fresh native idle and a presented grant frame,
  current fullscreen observer identity, and default packaged release helper
  discovery. system_capabilities reported linux.uinput.native for keyboard.
- Shared revoked-sequence text now reports generic closure. Automatic expiry
  cleanup and explicit manual revoke can both retire an identity; the cause
  must not be attributed to a particular manual call without evidence. Error
  codes, retryability, and safety semantics are unchanged.

### Grant cleanup reporting on Hyprland

- Normal MCP initialization now tells agents to inspect actual registered
  runtime bindings and the active submap before compositor shortcuts. A
  packaged release VM run verified those instructions without input.
- In that run, normal unlock presented eight glow strips and opened capture;
  normal desktop_lock changed capture open true to false and removed all
  strips. The response was `Desktop control closed.` without a GNOME sharing
  indicator claim. ResourceWatch had already closed capture during frame
  shutdown, before the tool sampled capture.is_open; the additional capture
  note is conditional. Registered-tool contracts cover local-open, other-
  helper, and already-closed states separately for all four desktop kinds.
- Independent final VM state was known unlocked, zero native helpers/glow,
  and no idle writer. This reporting measurement does not establish the
  remaining platform acceptance or existing-desktop regression.

### Real MCP screen-lock and activity transitions on Hyprland

- On September 29, normal MCP held Shift during a three-second wait while
  actual hyprlock presented both output lock surfaces. A separate read-only
  kernel event observer saw KEY_LEFTSHIFT up 94.90 ms after locker launch
  and the device disappear at 107.99 ms. The configured held-input timeout
  was 20 seconds. No A sentinel reached the kernel or fullscreen GTK app.
  Locked keyboard and desktop_unlock returned SCREEN_LOCKED; the batch
  finished 2/3, stopped=safety, SCREEN_LOCKED.
- OS screen lock pauses the existing grant, rather than automatically
  revoking it. Its exact identity stayed active; eight layer surfaces
  remained, but native frame ready was false, presentation time zero, and
  trusted current-output frame health unavailable. Native input and capture
  resources were closed. After normal VM-only SIGUSR1 locker cleanup, a
  presentation timestamp newer than the authoritative unlock observation
  restored health for the same frame owner and grant. A new input helper
  delivered b press/release with Shift false; a subsequent normal replacement
  grant delivered c with Shift false. Old sequence actions never resumed.
- With a two-second test idle guard, injected b reset actual native idle to
  0 ms. A subsequent unforced c returned USER_ACTIVE without any event;
  force=true delivered c. After actual idle reached 2045 ms, an unforced
  d/wait/e batch was admitted. During its one-second wait the native observer
  reported 0 ms while the batch was pending; d and e both reached GTK without
  reapplying the user-activity admission guard to its own input.
- Terminating only the probe's native idle writer made idle UNKNOWN. Both
  forced keyboard f and desktop_unlock returned ACTIVITY_UNKNOWN and sent
  no f. A freshly started watcher published known state; a distinct normal
  grant then delivered f with Shift false. Both cases used default packaged
  release discovery, test_harness=false, and public MCP/SafetyGate paths.
  Normal desktop_lock plus independent process/layer checks left the VM
  known unlocked with no frame, native helper, idle writer, or observer.
  These scoped measurements do not complete platform acceptance.

### Real Wayland pointer lock on Hyprland

- On September 29, two fresh disposable VM runs used a test-only Wayland
  client and the normal MCP mouse tools with the packaged release helper.
  Both received an actual pointer-constraint `locked` callback. Requested
  unaccelerated deltas `(3,0)`, `(40,0)`, `(80,0)`, `(-40,0)`, `(0,50)`, and
  `(0,-50)` all arrived exactly; the five non-warmup ratios were 1.0.
  Across each complete 24-event locked interval, the client received no
  absolute pointer motion, leave, or unlocked callback. It did receive left
  button down/up and vertical scroll `-15`. After it destroyed the constraint,
  a requested absolute target `(754,484)` yielded client motion `(753,484)`.
- Both fresh runs kept read-only `hyprctl cursorpos` at `(671,423)` during the
  lock. Native pointer-included screenshots in the first run showed unchanged
  cursor bounds `(666,413)-(674,432)`. An earlier uncommitted rollback draft
  reported intermittent `cursorpos` Y drift; these runs did not reproduce it.
  The protocol checks above rely on actual client callbacks and do not imply
  that compositor IPC cursor coordinates must stay fixed.
- The receiver compiled without warnings using Wayland client 1.26.0 and
  protocol package 1.49-1. Its process exited 0 and reader stopped in both
  runs. Normal grant closure and independent VM checks left known unlocked
  state with no grant layer, idle proof, native helper, or observer.

### Real touch through the Hyprland glow

- On September 29, a temporary VM-only direct uinput touchscreen created a
  real `wl_touch` capability. A fullscreen Wayland client on the first
  1280x800 output received `(640,400)` before the grant. With all eight glow
  layers visible, touch down/up reached that same client at the exact top
  `(640,5)`, bottom `(640,794)`, left `(5,400)`, and right `(1274,400)`
  points. Every sequence had matching IDs and no cancellation. After normal
  grant closure, `(640,400)` reached the client again. The first run and the
  strengthened final run both exited 0; the final native screenshot showed
  the actual client and white glow.
- The final fixture's receiver exited 0; its reader stopped, temporary touch
  device closed, and native idle writer stopped. An independent VM query found
  known unlocked state and no grant layer, idle proof, native helper,
  observer, or remaining `pcbridge-vm-touch-*` device. This proves first-output
  touch transparency, not second-output mapping or full platform acceptance.

### Clipboard change during native typing on Hyprland

- On September 29, a controlled VM probe confirmed the old sequence could
  overwrite a separate clipboard owner's different value: the new value was
  visible before `restore`, then the saved value replaced it. The shared
  typing path now re-reads the current first MIME and bytes after paste and
  restores only when recognized temporary text is still present.
- A real guarded Hyprland input fixture used the packaged native helper and
  the temporary GTK observer. It first verified ordinary exact typing and
  restoration of a controlled sentinel. In a second paste, another VM
  `wl-copy` wrote a different value after GTK received the text and before
  PcBridge's restore step. The helper left that value in place, and fixture
  cleanup restored the pre-test clipboard bytes. Two VM runs passed, with
  independent final checks finding no grant layer, native helper, idle
  writer, or observer.
- This is a content check, not atomic ownership proof. An identical text
  replacement or a clipboard change after the re-read can still race the
  restore. The first-MIME-only restore limit also remains.

### Touch mapped to Hyprland's second output

- On September 29, two fresh VM runs bound a temporary direct touchscreen to
  Virtual-2 with `hl.device`, selected the matching `wl_output` in the
  Wayland fullscreen request, and observed client geometry `(1280,0)
  1280x800`. Before the grant, during all four native glow edges, and after
  the grant, six touches reached that client at the requested local
  coordinates, each with a matching down/up ID and no cancellation. The
  screenshot showed the client beneath the visible glow; the receiver
  compiled without warnings, exited 0, and stopped its reader. The mapped
  device was reset to `[[Auto]]` before it was closed.
- The first-output touch fixture and pointer-lock fixture passed after the
  Wayland receiver change. Independent cleanup found no temporary touchscreen
  or idle proof; the global touch output option remained unset. The failed
  early cursor-selection and seat-listener revisions were test-only. The
  measurement is limited to two scale-1 1280x800 VM outputs and does not
  establish arbitrary touchscreen mappings or general Hyprland support.

### Hyprland AT-SPI parity and target policy

- On September 29, the disposable VM's libatspi named numeric role 43
  `button`, while the native reader's stable role table named it `push button`.
  The two readers otherwise reported the same object paths, tree paths,
  actions, and states for the controlled GTK window. Normalizing the Python
  name to `push button` made short IDs and full node records match. The VM's
  GTK window exposed two body close buttons without a header close button;
  the earlier live fixture required three and failed before this correction.
- The guarded VM parity suite passed 20 tests with one GNOME-only timing
  skip. Python and native reads matched repeatedly, including after the
  tree shifted. Both action paths verified moved/stale identity, disabled
  controls, ordinary and truncated text, and password refusal. The native
  helper's action case found no uinput descriptor.
- A separate normal MCP run with the packaged release helper reported
  `GRANT_REQUIRED` before unlock, then `linux.atspi.native` under eight
  visible glow layers. A forced password write returned `PASSWORD_FIELD`
  without a password event. Ordinary text reached the intended field;
  unconfirmed `alt+F4` returned `CONFIRMATION_REQUIRED` and left the window
  open. Normal lock and independent cleanup found no frame, idle proof, or
  test helper process. This is scoped policy/accessibility evidence, not
  full Hyprland acceptance.

### Normal MCP capture through a fractional rotated output change

- On September 29, two guarded VM runs used the packaged release helper and
  normal `desktop_unlock`/`screen_capture` tools while a controlled pattern
  filled Virtual-1 and Virtual-2. Both initial image blocks were 1280x800
  with the correct output markers and fresh counter 741. After changing
  Virtual-2 to scale 1.25 and transform 1, its reported logical span was
  `(1280,0) 640x1024` and the delivered image was 800x1280. Both outputs
  showed counter 742. The rotated image was visually inspected.
- An MCP mouse move using a shot ID from before the change returned a
  screen-layout-changed error. Compositor cursor coordinates were unchanged
  before and after that refusal. The grant frame withdrew resource health
  while the output changed, then new presentation proof allowed fresh
  capture. Both runs restored the exact original monitor table, closed the
  grant and test processes, and left no frame or idle proof. Other layouts
  and full platform acceptance remain open.

### Hyprland native accessibility batch policy

- On September 30, two guarded normal MCP VM passes used a controlled GTK
  window and the packaged release helper. A `computer_batch` containing
  `ui_click` followed by unconfirmed `alt+F4` returned
  `CONFIRMATION_REQUIRED` before the button received any click. A separate
  unconfirmed keyboard call also returned `CONFIRMATION_REQUIRED` without
  closing the window.
- A five-action batch clicked the same button twice with 500 ms waits and
  requested a third click. It reported four actions done and stopped before
  the third; the GTK window emitted exactly two `ok` signals. At 100 ms
  spacing in an earlier diagnostic, two successful AT-SPI replies produced
  one GTK signal, while a separate direct click produced another. The
  fixture uses 500 ms waits to observe both allowed activations. Normal
  grant teardown and an independent VM check found no frame, idle proof,
  native helper, or test window left behind. Other batch policies and full
  Hyprland acceptance remain open.

### Negative Hyprland compositor origin through normal MCP

- On September 30, two guarded VM runs moved Virtual-1 to `(-1280,0)` and
  Virtual-2 to `(0,0)` while retaining their left-to-right order. The shared
  monitor table mapped them to canvas offsets `(0,0)` and `(1280,0)` and
  retained the negative compositor coordinate separately. The normal MCP
  capture returned two 1280x800 images with the correct magenta/cyan output
  markers and a fresh counter change from 741 to 742.
- Normal MCP `mouse` moved to pixel `(300,300)` in the fresh Virtual-1 shot;
  `hyprctl cursorpos` independently reported `(-980,300)`. Both runs restored
  the exact original monitor rules and closed the grant and test processes.
  The prior fractional rotated case passed again with the expanded fixture.
  This measures a translated horizontal layout, not output swaps, vertical
  placement, hotplug, or mirrors.

### Identical Hyprland outputs swapped after a screenshot

- On September 30, an isolated contract reproduced a stale-shot gap. Two
  same-size outputs with Hyprland's focus-based primary selection had the
  same geometry topology ID before and after swapping positions. The old
  shot coordinate was accepted because output identity was not checked.
- Shot metadata now saves the monitor serial. Coordinate and region
  conversion compare the captured output with the output currently at that
  image position. A unique serial survives connector renames; a missing or
  duplicate serial falls back to connector identity. The geometry topology
  ID and native protocol are unchanged.
- Two guarded VM runs swapped Virtual-1 and Virtual-2 under a visible grant.
  An old Virtual-2 shot was refused with the compositor cursor unchanged.
  Fresh 1280x800 captures placed cyan Virtual-2 at canvas `(0,0)` and magenta
  Virtual-1 at `(1280,0)`, each with counter 742 after counter 741 before the
  swap. Both runs restored monitor rules and closed the grant and test
  processes. The rotated and negative-origin layouts passed again with the
  new shot check. Vertical, hotplug, and mirror layouts remain unmeasured.

### Vertically stacked Hyprland outputs through normal MCP

- On September 30, two guarded VM runs moved Virtual-2 below Virtual-1.
  Normal MCP capture returned the correct 1280x800 images at canvas `(0,0)`
  and `(0,800)`, with the magenta/cyan output markers and counter 742 after
  counter 741 before the change. The old Virtual-2 shot was refused without
  compositor cursor movement.
- A normal MCP move from pixel `(300,300)` in the fresh Virtual-2 shot put
  the pointer at `(300,1100)` according to `hyprctl cursorpos`. Both runs
  restored output rules and closed the grant and test processes. The swapped
  output case passed again. Hotplug and mirror behavior remain open.

### Simulated Hyprland output removal and return

- On September 30, a guarded VM fixture disabled Virtual-2 with a temporary
  compositor rule. The packaged release helper and normal MCP capture
  returned one decoded 1280x800 Virtual-1 image while it was disabled and
  two images after it was restored. An old Virtual-2 shot was refused with
  no compositor cursor movement. The frame resource withdrew during each
  layout change and recovered with current output proof.
- The first diagnostic run exposed a VM fixture cleanup mistake: a monitor
  rule with mode and position did not clear the disabled flag. Explicit
  `disabled = false` restored the VM; the test helper now sends that field.
  Three subsequent runs and an independent cleanup check found both outputs
  enabled at their original positions and no frame, idle proof, native
  helper, or pattern window. This is compositor-rule removal, not a physical
  connector unplug. The image content during removal and return was decoded
  and size-checked; pattern markers and counter were checked only before
  the change because GTK can move fullscreen windows when an output leaves.

### Hyprland mirror visibility differs between output queries

- On September 30, two guarded VM probes temporarily mirrored Virtual-2 to
  Virtual-1 without a grant or input. `hyprctl -j monitors all` included
  Virtual-2 with `mirrorOf: "0"`, while the active-monitor query used by
  PcBridge included only Virtual-1. The Python canvas likewise exposed only
  Virtual-1. The isolated contract that rejects an explicit mirror row does
  not describe this live transport path.
- Both probes restored the empty mirror rule and original monitor positions.
  Normal MCP capture, grant frame presentation, and input in mirror mode
  remain unmeasured, so this does not establish mirror support.

### Normal MCP capture under a mirrored VM output

- On September 30, three guarded VM runs opened the normal desktop grant
  before mirroring Virtual-2 to Virtual-1. The active monitor table then
  contained only Virtual-1; frame proof rebuilt for that output. An old
  Virtual-2 shot was refused with no compositor cursor movement. Normal
  MCP capture returned one decoded 1280x800 Virtual-1 image.
- Clearing the mirror rule restored two active outputs, current frame proof,
  and two decoded 1280x800 images with the expected connector labels. All
  runs restored the original monitor rules and closed the grant and test
  processes. The physical visibility of the grant frame on the mirrored
  follower and a successful source-shot input effect remain unmeasured.

### Native Hyprland grant frame pixels on two outputs

- On September 30, the guarded Rust renderer fixture presented the white
  glow on both 1280x800 VM outputs. At four outer edges of each output, a
  `(30,30,40)` background became `(124,124,130)`. Seven depths through the
  68-pixel edge matched the expected falloff within five channel values.
  The saved Virtual-1 image was visually inspected. Focus and fullscreen
  window geometry were unchanged; eight glow layers appeared during the
  fixture and none remained after shutdown.
- The fixture observed breathing and fade-out and exited 0 despite two Mesa
  EGL DRI2 warnings. An independent check found the original monitor layout,
  unlocked screen, and no frame, idle proof, native helper, or test window.
  This is a debug renderer fixture measured with `grim`, not normal MCP
  capture performance or physical mirrored-output visibility.

### Hyprland two-output MCP capture latency

- On September 30, two guarded VM runs used the packaged release helper
  through the normal FastMCP `screen_capture` tool with a visible grant,
  two 1280x800 outputs, `monitor=all`, `scale=0`, and no pointer. After two
  warmups, each timed 20 in-process tool-call round trips. Run one had a
  217.562 ms median, 249.115 ms nearest-rank 95th percentile, and
  205.790–264.001 ms range. Run two had a 219.349 ms median, 245.674 ms
  95th percentile, and 206.077–263.115 ms range.
- Both runs decoded the two image blocks from every response, verified
  output markers and a counter change midway, and saw 44 unique shot IDs
  across 22 calls. Both closed the grant and test processes. Independent
  inspection found the original layout and no frame, idle proof, helper, or
  pattern window. Timing excludes client image decoding and any external
  stdio relay or network. It is a static VM baseline without concurrent
  load or an established product latency target.

### Source-shot pointer input while a VM output mirrors it

- On September 30, two guarded VM runs captured Virtual-1 while Virtual-2
  mirrored it. Normal MCP `mouse` used the fresh Virtual-1 shot to move the
  pointer to `(300,300)`; independent `hyprctl cursorpos` agreed in both
  runs. An old Virtual-2 shot was refused without pointer movement, and
  two-output capture recovered after mirroring ended. The hotplug regression
  and independent cleanup check passed.
- The source canvas accepts screenshot-relative pointer movement in this
  configuration. At this stage, visibility on the follower's separate
  virtual display and a physical mirrored connector were unmeasured; the
  subsequent QMP check below covers the virtual display.

### Grant frame pixels on both mirrored VM displays

- On September 30, two paired QMP runs captured the two distinct 1280x800
  virtual GPU heads while Virtual-2 mirrored Virtual-1. The bottom-center
  pixel on each head was `(245,130,48)` after `desktop_lock` and
  `(249,182,135)` while the grant was active. At 4 and 19 pixels inward,
  the active values were `(248,167,109)` and `(246,143,70)`; at 99 pixels
  inward, the pixel was unchanged. At the left edge 70% down, the closed
  `(230,25,75)` became `(240,122,151)`; the falloff continued to
  `(230,26,76)` at 53 pixels inward. Both devices had identical samples.
  The granted images were visually inspected and showed the border on both.
- A long first diagnostic exposed a test restore assumption: the monitor
  table briefly reported the returned outputs at reversed positions. The
  fixture now reapplies both original rules and waits for exact geometry.
  The strengthened paired run, default mirror and hotplug regressions, and
  independent cleanup check passed. This is direct virtual GPU display
  evidence, not a physical connector measurement.

### Consolidated Hyprland VM cohort

- On September 30, a VM-only runner passed 17 cases in one session: pointer
  lock, two-output touch, accessibility policy, lock and activity, five
  sequence lifecycle cases, six output layouts, and two-output capture
  latency. A cleanup check after each case required the original layout,
  unlocked screen, no frame or idle proof, and no native helper or test
  window. A separate check after the cohort found the VM clean as well.
- The cohort's capture case measured a 215.059 ms median, 255.831 ms
  nearest-rank 95th percentile, and 195.252–267.354 ms range over 20
  timed in-process MCP calls. It saw 44 distinct shot IDs across 22 calls.
  This run did not exercise nested compositor isolation, physical hotplug
  or mirrors, QMP frame pixels, performance under load, or GNOME/KDE.

### Nested Hyprland IPC routing in the VM

- On September 30, a second live Hyprland process registered a distinct
  instance and `wayland-2` socket inside the VM parent on `wayland-1`.
  PcBridge selected parent and child from their matching signature/socket
  pairs and refused mixed or ambiguous pairs. Three scoped runs passed;
  after child exit, only the parent instance and original two outputs
  remained. Independent cleanup found no frame, idle watcher, or helper.
- The child initialized a `WAYLAND-1` backend but presented no output.
  Aquamarine logged GBM buffer allocation and swapchain acquisition failures
  in this QEMU setup. Child-only `AQ_NO_MODIFIERS=1` did not change that
  result. This measures IPC isolation, not nested graphical presentation or
  desktop capture/input in the child compositor.

### Expanded Hyprland batch policy through normal MCP

- On September 30, two guarded VM runs used the packaged release helper,
  visible grant, and a controlled GTK accessibility window. A password
  `ui_set_text` as the first batch action returned `PASSWORD_FIELD` with
  `done=0` and sent neither text nor the next button click. Each of
  `alt+F4`, `ctrl+q`, `ctrl+w`, `ctrl+shift+q`, and `super+q` rejected an
  entire two-action batch during preflight with `CONFIRMATION_REQUIRED`;
  a held `ctrl+q` did the same. No preceding sentinel click reached GTK.
- A batch beginning with a sentinel click and two 30-second waits exceeded
  the configured 50-second budget and reported zero of three actions done;
  no click reached GTK. The repeated-click case still sent exactly two
  button events and stopped before the third, despite waits between them.
  After an unconfirmed standalone `alt+F4` was refused, a one-action batch
  with `confirm_close=true` delivered `alt+F4` to the focused GTK window;
  the window's narrow key-event probe observed it. This VM has no automatic
  window close on that shortcut, so delivery is the measured outcome.
- A first positive-case attempt wrongly expected the GTK process to exit
  when the shortcut was sent. It did not, despite the batch reporting one
  completed action. The controlled window now emits an event only for that
  shortcut, allowing independent delivery verification without logging
  arbitrary keys. Both final runs cleaned the grant, frame, native helper,
  idle watcher, and window, and restored the original two-output layout.
  These are scoped content-policy and budget checks; cross-process rate and
  focus-change behavior still need live Hyprland evidence.

### Hyprland two-output capture under VM CPU load

- On September 30, the normal in-process MCP capture fixture decoded and
  checked two 1280x800 images, their output markers and counter, and 44
  unique shot IDs across 22 calls in every successful run. Two calls were
  warmups and 20 were timed. An unloaded run measured a 218.842 ms median
  and 252.932 ms nearest-rank 95th percentile.
- With one `/usr/bin/yes` worker using 1.00 VM CPU core, the median was
  219.289 ms and p95 227.069 ms. With two workers using 1.99 cores, the
  median was 242.300 ms and p95 249.050 ms. A three-worker repeat using
  2.92 cores measured 327.188 ms median and 368.130 ms p95. All three
  successful loaded runs had 20 valid timed calls and clean grant, pattern,
  idle-watcher, and native-helper teardown.
- The first three-worker run failed a capture with `BACKEND_UNAVAILABLE`
  while the grant was active; its fixture still closed the grant and exited
  cleanly. In the native lifecycle that code means current visible-frame
  proof was unavailable. The test did not record whether presentation age,
  output querying, or another part of the proof caused the refusal. The
  repeat passed, so a three-worker workload has intermittent availability
  in this VM. The workers were terminated and an independent check found
  the original layout, unlocked screen, and no frame, idle watcher, native
  helper, or CPU worker. This is a fail-closed observation, not a reason to
  weaken the frame requirement; physical workload remains unmeasured.

### Shared Hyprland execution state across processes

- On September 30, a separate process held `ExecutionLock` for 1.5 seconds
  in the guarded Hyprland VM policy fixture. A normal MCP `ui_click` remained
  pending with no GTK button event after 0.35 seconds, then completed with
  one observed GTK click after the child released the lock. Two final runs
  passed this check.
- The child then seeded ten entries in `ExecutionSlot.pace(10)` under the
  same temporary state directory, without sending desktop input. After a
  1.2-second pause to clear earlier fixture actions, the normal MCP click
  waited 1.010 and 1.011 seconds in the two final runs and reached GTK.
  Before the clearing pause, a rate attempt took only 0.294 seconds because
  the child's pacing overlapped earlier window entries and left fewer than
  ten fresh entries. That attempt did not establish the intended condition.
- Both final runs closed the grant and restored the original two-output VM
  layout, with no frame, idle watcher, native helper, or test window.
  Independent VM cleanup passed. These checks establish shared lock and
  rate state, but do not test two processes both writing desktop input or
  a focus change during a sequence.

### Hyprland batch focus shift during a wait

- On September 30, device-free batch tests first showed that a focus change
  or unreadable focus during `wait` allowed a later `F8` key action to run.
  The engine now reads focus after the shared execution guard and before
  each keyboard dispatch when focus tracking has a known baseline. A
  device-free test also changes focus in the guard itself to cover a shared
  rate pause. GNOME overview raw typing remains exempt and passed its
  contract.
- Five passing guarded VM runs used two controlled GTK windows with distinct
  application IDs. The first received the batch's button click, then an
  external Hyprland dispatch focused the second during a 1.5-second wait.
  Normal MCP reported two of three actions done and a focus stop. Neither
  window reported the pending `F8` key. In the last run, a separate
  one-key batch sent `F8` while focus stayed on the second window, and
  that window reported it. This positive control validates the key probe.
  The last run also verified both window processes exited normally.
  Each run closed the grant, frame,
  helper, and idle watcher; an independent check found the original layout
  and an unlocked screen.
- The keyboard focus check adds a 120 ms allowance per action to the batch
  budget estimate. The live test establishes the stop and event absence,
  not a new latency distribution or atomic focus ownership. A focus change
  between the final read and device dispatch remains possible.

### Post-focus-guard Hyprland acceptance cohort

- On September 30, the 17-case disposable VM cohort passed again after the
  keyboard focus guard changed. The accessibility case recorded the focus
  stop before `F8`, then observed a separate positive `F8` delivery while
  focus stayed on its target. Cleanup passed after every case, including a
  new check for surviving accessibility GTK processes. Independent final
  inspection found the original two-output layout, unlocked screen, and no
  frame, idle watcher, native helper, or test window.
- The cohort's two-output capture case returned 44 unique shot IDs across
  22 calls and measured a 218.595 ms median and 228.795 ms nearest-rank
  95th percentile over 20 timed calls. This unloaded VM measurement does
  not resolve the intermittent frame-proof loss seen under saturated CPU.

### Two VM desktop writers

- On September 30, a normal MCP batch clicked a controlled GTK button,
  waited 1.8 seconds, and clicked again while a separate `pcb-do` process
  ran with the same scratch grant state. During the batch, the CLI was
  active and GTK had received no `F8` from it. The batch reported all three
  actions done; the CLI then reported its one `F8` action done. GTK's event
  order was click, click, `F8` in two corrected VM runs. Both closed the
  grant and writers. The second run was part of a 17-case cohort that
  passed with cleanup after each case. An independent final check found
  the original two-output layout, unlocked screen, and no frame, idle
  watcher, native helper, CLI writer, or test window. This observes
  serialized desktop delivery for one MCP and CLI pairing in the VM.
- An earlier attempt passed an MCP accessibility node ID to the CLI, which
  returned `ELEMENT_STALE` because IDs are local to a process's `ui_dump`
  snapshot. The test now uses a benign key action with an independent GTK
  key event, not a borrowed accessibility ID.
- The second cohort's unloaded two-output capture returned 44 unique shot
  IDs across 22 calls, with a 221.538 ms median and 239.280 ms nearest-rank
  95th percentile over 20 timed calls. It does not resolve the intermittent
  frame-proof refusal under saturated CPU.

### Three-worker frame diagnostic follow-up

- On September 30, four further three-worker VM runs completed every one
  of 22 normal MCP two-output captures, checking both 1280x800 images and
  44 unique shot IDs each. The 20 timed-call median/p95 pairs in
  milliseconds were 320.591/358.722, 323.823/360.423,
  320.055/358.487, and 324.338/365.604. The earlier single
  `BACKEND_UNAVAILABLE` did not recur in this bounded set; its cause is
  still unknown.
- The capture fixture now records derived frame-health data immediately
  after any refusal, without grant identity or configuration secrets. A
  baseline in the final loaded run verified the diagnostic on a valid
  active grant: ready frame, 127 ms presentation age, mode 0600, matching
  owner, two covered outputs, eight strips, live owner and writer, active
  lease, and a valid later local record read. This baseline does not
  explain the earlier refusal. A future failure snapshot might miss a
  transient state because it is read after the rejected call.
- Each run closed the grant, frame, pattern window, helper, and idle
  watcher; load workers were stopped. Independent final inspection found
  the original two-output layout, unlocked screen, and no helper or
  worker. The native fail-closed rule was not changed.

### FastMCP imported from two threads at once (2026-11-14)

- Measured with the installed 2.9.1 (user install venv, FastMCP 3.4.5): two
  threads importing `pcbridge.tools` and `pcbridge.auth` at the same moment
  in a fresh interpreter both failed, 5 runs out of 5, with
  `ImportError: FastMCP server support is not installed`. FastMCP resolves
  `from fastmcp import FastMCP` through a module `__getattr__` that imports
  `fastmcp.server.server`; the second thread sees it half imported, and
  FastMCP reports any ImportError there as a missing install.
- The terminal UI started exactly that: the status worker imports the tool
  table while the doctor worker reaches the OAuth provider. doctor's config
  group then "crashed" on every fresh start. The tests did not see it
  because their process had imported FastMCP on one thread before.
- `pcbridge/tui/imports.py` imports FastMCP once under a lock; every worker
  that may reach it calls `ready()` first. With it, 3 of 3 fresh runs were
  clean (`tests/contracts/test_tui_imports.py`). The daemon and the CLI
  import on one thread and are not affected.

## The test suites

Measured 2026-12-23, 1,335 unit and contract tests.

- One after another they take 292 s of CPU time; on GitHub's four-core
  runners that was 315 to 386 s a job, and 285 to 437 s inside each package.
  With `tests/run.py`: 23 to 31 s on 24 cores, 107 s on four.
- Most of it is waiting for terminal screens to settle, about 0.3 s of work
  a screen, so more processes help more than faster tests.
- Every push ran them in up to 10 jobs, and a release about 40 times (branch,
  `main`, tag and package workflows). The 313 Rust tests ran twice a push:
  the `test-harness` build's 354 include all of them.
- `tomlkit` takes 80 ms to parse the commented example config. It did so at
  every settings load and twice per save; the help texts are cached now and
  secrets are looked for with `tomllib`.
- A daemon takes itself for a systemd service when `INVOCATION_ID` is set,
  and starts jobs in scopes; a runner started by systemd passes it on, so
  `tests/run.py` removes it.
