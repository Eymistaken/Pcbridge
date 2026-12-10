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

## Windows 11 baseline for the port (W0, 2026-11-15)

Measured in the Windows 11 test VM (`scripts/dev/windows-vm.sh`): Windows 11
Pro build 26300.9457 (English, x64, from Microsoft's ISO checked against the
published SHA-256), OVMF Secure Boot, swtpm TPM 2.0, one 1280x800 output on
QEMU's standard VGA (Microsoft Basic Display Adapter), local administrator
`tester` running unelevated (Medium integrity). The probes are
`scripts/dev/windows/probes/` and run in the logged-on desktop session
through `windows-vm.sh session`; "hardware" input is QEMU's USB tablet and
keyboard, driven from the host. No input went to the reference desktop.
What each fact means for the port is in [windows-scope.md](windows-scope.md).

- **The test VM.** The unattended install took about 25 minutes: 8 from
  the boot to the first logon, then 15 for `setup.ps1`, most of them
  OpenSSH's download from Windows Update. OpenSSH's firewall rule allows only the Private
  profile and QEMU's user network comes up Public, so SSH timed out in the
  banner exchange until the rule was set to every profile (now in
  `setup.ps1`). OOBE's ComputerName plugin replaced the answer file's
  `PCBRIDGE-WIN` with `W-`. An SSH logon gets a session of its own with no
  desktop: everything below that touches the screen ran in the console
  session (session 2) through an interactive scheduled task.
- **Python cannot import pcbridge.** CPython 3.12.10 for Windows has no
  `socket.AF_UNIX`. `pcbridge.tools` fails on `fcntl` (through
  `desktop.lease`), `pcbridge.loginpw` on `pwd`, `paths.runtime_dir()` on
  `os.getuid`; `relay`, `daemon` and the CLI import, because their Linux
  calls happen at run time.
- **Named pipe.** `CreateNamedPipeW` with a protected DACL that grants only
  the user's SID (`D:P(A;;GA;;;<SID>)`), `FILE_FLAG_FIRST_PIPE_INSTANCE`
  and `PIPE_REJECT_REMOTE_CLIENTS` works for an unelevated user; a second
  "first instance" of the same name is refused with error 5, which is the
  protection against another process taking the name first. A 200-byte
  round trip through a thread server took 16.3 us on average (2000 rounds).
  On 64-bit Windows every ctypes handle parameter needs its `argtypes`:
  without them the token calls failed quietly and returned no SID.
- **Injected input and idle time.** `SendInput` resets `GetLastInputInfo`
  (idle 998 s before, 0.3 s after a 1-pixel move), as uinput does on Linux.
  A `WH_MOUSE_LL` hook sees pcbridge's own events with `LLMHF_INJECTED` set
  and the `dwExtraInfo` value pcbridge put there, and saw all 20 of QEMU's
  hardware events in a 10-second window with the flag clear. So on Windows
  the user-active guard can count only input that is not pcbridge's own,
  which uinput cannot offer.
- **Foreground rules.** A process started by the foreground process comes
  to the front (Notepad, then Paint). After a hardware click on the taskbar
  moved the foreground away, `SetForegroundWindow` from the probe returned
  false and nothing changed; after the probe injected one `VK_F24` (bound to
  nothing) the same call succeeded, and so it did after an injected Alt.
  `SendInput` counts as "the calling process received the last input
  event". With the Start menu open, the foreground stayed "Search" and the
  call failed even after the injected key. A Run box opened with Win+R took
  no keyboard focus until it was clicked.
- **Lock state.** `WTSQuerySessionInformationW(WTSSessionInfoEx)`:
  `SessionFlags` read 1 unlocked and 0 locked after `LockWorkStation`, as
  documented, once the structure put the level-1 data at offset 8 (its
  union holds `LARGE_INTEGER`s; at offset 4 it read 0 in both states).
  Independently, `OpenInputDesktop` returns the `Default` desktop unlocked
  and fails with error 5 locked. QEMU's keys reach the lock screen and the
  UAC secure desktop; an unelevated `SendInput` does not (below).
- **Capture.** DXGI Desktop Duplication (`dxcam`, BGRA) works on the Basic
  Display Adapter: first frame 4.9 ms, 800x1280x4. It returns no new frame
  while nothing on screen changes, so "fresh after the request" needs the
  last frame kept. A GDI `BitBlt` of the whole 1280x800 screen took 28-33
  ms. Windows.Graphics.Capture is not measured yet.
- **UI Automation.** Notepad's text area is a Document element ("Text
  editor", class `RichEditD2DPT`) with Value, Text and Invoke patterns.
  `ValuePattern.SetValue("pcbridge uia ğüşiöç")` read back exactly, and
  the element's `RuntimeId` was the same after the edit, so it can serve as
  the element identity the way AT-SPI's object path does.
- **UIPI.** Against a Notepad started elevated (UAC confirmed through
  QEMU), the unelevated probe found no UIA element, `SendInput` of 46 events
  returned 46 with no error while Notepad showed 0 characters, and a
  `WM_CLOSE` posted to it was dropped. The failure is silent: pcbridge must
  check the target's integrity level and refuse with a reason.
- **ConPTY.** `pywinpty` 3.1.2 with `pyte` 0.8.2 as the screen: `cmd.exe`
  in a 100x30 ConPTY, an `echo` and a three-line loop all read back from
  the emulated screen, and `exit` ended the process within a second.
- **Login password check.** `LogonUserW` (interactive logon, local
  account): the right password succeeded in 27 ms, a wrong one failed in
  1.1 ms with 1326 (`ERROR_LOGON_FAILURE`). A Microsoft account and Windows
  Hello are not measured (the VM has neither).
- **Text encoding.** A probe's stdout redirected to a file used cp1252 and
  failed on "ğ": every child process pcbridge reads on Windows needs an
  explicit UTF-8 setting.
- **Display and DPI.** Per-Monitor-V2 awareness set; one monitor
  `\\.\DISPLAY1` at 0,0 1280x800, 96 DPI. More than one monitor, 150 %
  scaling and mixed scaling are not measured yet: the Basic Display Adapter
  offers one output, so they need a display driver with several heads or a
  physical machine.
- **Not measured yet.** Windows.Graphics.Capture and its border; the
  coding agents' Windows installs (`claude.exe`, `codex`, npm `.cmd`
  shims); multi-monitor and DPI scaling; a Microsoft account and Windows
  Hello for the login check.

## Windows: the daemon and its supervisor (W2, 2026-11-15)

Measured in the Windows 11 test VM with the W2 code.

- **The channel.** The daemon listens on 127.0.0.1 at a system-picked port
  and publishes it with a secret in `endpoint.json` (see `localipc`). A
  fresh `pcbridge.exe stdio` relay authenticated and passed the readiness
  check: initialize 125 ms, tools/list 141 ms; the daemon's log shows the
  `ListToolsRequest`, so the session did not fall back in-process.
  `pcbridge_control: stop` over the channel answered `stopping`, the daemon
  exited with 0 and removed `endpoint.json`. Shutting down logs uvicorn's
  lifespan `CancelledError` at ERROR; the exit is clean.
- **The supervisor.** Started from an SSH session with
  `CREATE_BREAKAWAY_FROM_JOB`, it outlived the session. A daemon killed
  with `taskkill /f` exited with 1 and was running again 1 s later under a
  new pid; `winservice.stop()` ended both with 0 and no `pythonw` stayed.
  A venv's `python.exe` is a launcher, so every interpreter shows as two
  processes.
- **Ownership and places.** An administrator logged in over SSH runs
  elevated, and an elevated process creates directories owned by the
  Administrators group, so `restrict_path` sets the owner as well as the
  DACL. An unelevated process cannot create files in `C:\`. A directory
  named `pcbridge` in the working directory shadows the package for
  `python -m pcbridge` (the reason the service runs `python -P`); the
  console script `pcbridge.exe` is not affected.
- **Moving a running checkout.** Windows refuses to delete or move a
  directory a running process uses, so `windows-vm.sh sync` mirrors the
  checkout in place with robocopy instead of swapping directories.
- **TOML and paths.** A Windows path in a TOML basic string (`"C:\Users"`)
  is invalid TOML (`\U` starts an escape), and in a `re.sub` replacement
  string it is a bad escape. pcbridge writes config values with tomlkit,
  which escapes them; the test fixtures now write paths as TOML literal
  strings and pass replacements as functions. tomlkit keeps a value's
  quoting style when it updates it, so a fixture's quote style shows in
  what pcbridge writes back.

## Windows: jobs, shell and the system tools (W3, 2026-11-15)

Measured in the Windows 11 test VM through a real MCP client (the relay,
`scripts/dev/windows/probes/tools_mcp.py`), with the daemon under its
supervisor in the desktop session.

- **shell_run** ran Windows PowerShell 5.1 (no pwsh installed) without a
  profile; `ğüş` came back intact once PowerShell's output encoding is set
  to UTF-8 and the output is read as UTF-8.
- **Jobs.** `shell_run_background` through `pcbridge.jobrunner`: three
  lines of output and exit 0 after 2.0 s; `job_cancel` on a 120-second job
  ended it (`taskkill /T`) and recorded 130.
- **fs_list** hides what Windows marks hidden (AppData, NTUSER.DAT) as well
  as dot files; **fs_search** used ripgrep (winget's GNU build) with no
  shell, and finds `ğüş`.
- **system_status** reads the uptime, memory and every drive (the VM's ISO
  and seed show as full read-only drives); Windows has no load average. On
  Linux under a Turkish locale `free` prints "Bellek:", so the memory line
  had always come back empty there; the commands now run with `LC_ALL=C`.
- **notify** raised a toast under PowerShell's app id; with Do Not Disturb
  on (the VM's default after setup) it went straight to the notification
  history (read back: title and text as sent) instead of showing a banner.

## Windows: live terminal sessions (W4, 2026-11-15)

Measured in the Windows 11 test VM through a real MCP client
(`scripts/dev/windows/probes/term_mcp.py`).

- **The session.** `tmux_start` started a `pcbridge.termhost` holding a
  ConPTY with Windows PowerShell; `tmux_send` typed a command and
  `tmux_capture` read `hello-42-ğüş` back from the pyte screen; `C-c`
  reached PowerShell as `^C`.
- **It outlives the daemon.** After a daemon restart (2.3 s, stop and start
  through the supervisor) `tmux_list` still showed the session.
- **pcbridge attach.** Run in a ConPTY the way a terminal would, it drew
  the screen, a command typed into it ran in the session (its output
  `attached-5` came back in the stream and in a later capture), and Ctrl+]
  left with the session still running. PowerShell's syntax colors arrive as
  escape codes between the typed words, so a check reads the output, not
  the echo.
- **pywinpty** looks the first word of a string argv up on PATH with its
  quotes still on, so `"C:\...\powershell.exe"` was not found; the argv
  is always a list with a full path.
- **Closing.** Ending the program first reset the connection before the
  answer went out (`WinError 10054`); the host now answers, then ends it.

## Windows: remote access and the login check (W5, 2026-11-15)

Measured in the Windows 11 test VM.

- **Login check.** `loginpw.verify` through `LogonUserW` for the local
  account `tester`: the right password True, a wrong one False, an empty
  one False before Windows is asked. The remote-password paths that take
  it (`pcbridge set auth.password`, revocation on change) pass the
  integration suite on Windows, OAuth flow included.
- **Clipboard.** The remote password and the address go to the Win32
  clipboard as CF_UNICODETEXT; `Get-Clipboard` read `abc-ğüş` back
  exactly. (A non-ASCII argument does not survive `windows-vm.sh session`,
  which writes its batch file in ASCII.)
- **Text in pipes.** A Windows console takes Unicode through WriteConsoleW,
  but a redirected stdout is written in the ANSI code page (cp1252 here),
  so `pcbridge settings > file` raised UnicodeEncodeError; the CLI now
  writes pipes and files in UTF-8. Files pcbridge reads (the clients'
  `.claude.json`, Codex's config) are read as UTF-8, not the code page.
- **Not measured.** Tailscale Funnel on Windows (the VM has no Tailscale
  account); the commands are the same, without sudo.

## Windows: the native helper, display and capture (W6a-b, 2026-11-15)

Measured in the Windows 11 test VM with the helper built by the GNU
toolchain, through pcbridge's own NativeClient
(`scripts/dev/windows/probes/native_probe.py`).

- **Building.** The `windows` crate 0.59 and later link through raw-dylib;
  the GNU toolchain then needs MinGW's dlltool and assembler, and Rust's own
  self-contained dlltool failed without `as`. 0.58 links through
  windows-targets' import libraries and built in 38 s with nothing else
  installed; MSVC builds it too (CI).
- **Handshake and layout.** `platform: windows`; display.snapshot read the
  1280x800 monitor at 96 DPI with the topology id
  `v1|0,0,1280,800,1.0000,0,1`, the same string format Linux produces.
- **Capture.** DXGI Desktop Duplication opened per request: 1280x800 in a
  448 KB PNG, 36.9 ms to the frame, 3.8 ms to encode, 89.8 ms for the whole
  round trip; the picture matched the screen, colors included. Without a
  grant it answered GRANT_REQUIRED, after the grant's revoke REVOKED, with no
  payload either time. Duplication does not draw the pointer; the answer
  says `include_pointer: false` and what was asked.

## Windows: input and the clipboard (W6c, 2026-11-16)

Measured in the Windows 11 test VM with the helper's release build,
through NativeClient in the desktop session
(`scripts/dev/windows/probes/input_probe.py`, `unicode_pace.py`). Low-level
keyboard and mouse hooks in the probe recorded what Windows delivered; no
input went to the host desktop.

- **Text by Unicode packets is unreliable; by keys it is not.**
  `KEYEVENTF_UNICODE` characters sent in one `SendInput` call, or one per
  call with 5 ms or less between them, came into Windows 11 Notepad as
  repeats of an earlier character after the first space (`abc
  yyyyyyyyyyyyyyyy` for `abc typed xyz qwerty`); one every 6, 8 and 10 ms
  read back exactly at first, but later, with Notepad holding more tabs,
  10 ms apart garbled again (`pcbridge eeeed iiii...`). The same line by
  scan codes in one call read back exactly every time. A packet is one
  global "last character" the receiver reads when it gets to the message,
  so a busy receiver reads a later one. So the helper types each character
  with the keys of the foreground window's layout (`VkKeyScanExW`, Shift and
  AltGr, Caps Lock undone, dead keys excluded), one every 10 ms, and only a
  character the layout lacks as a packet. With a 30 ms pause after each
  packet the first packet after a space was still lost once in three runs;
  with 40 ms before and after, five runs of 46 characters (13 of them
  packets on the VM's US layout: Turkish letters and an emoji) read back
  exactly, 1.5 s each.
- **Read back.** Turkish letters in both cases, digits, an emoji (a
  surrogate pair) and a line break typed into Notepad, then `return`,
  `shift+a`, `b`, `space`, `backspace`, `c` by scan code: WM_GETTEXT on the
  `RichEditD2DPT` control and the file after `ctrl+s` matched exactly.
- **The mark.** All 108 key events and every mouse event the hooks saw had
  the injected flag set and pcbridge's `dwExtraInfo` (`0x50434252`).
- **Pointer.** `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` with the
  normalized coordinate rounded up (`ceil(x * 65536 / width)`) put the
  cursor on the exact pixel at 0,0, 1,1, 1279,799 and three more points
  (`GetCursorPos`). A double click arrived as two down/up pairs held 61.2
  and 61.6 ms (the 60 ms click hold); scroll -3 as three wheel events of
  -120; a drag as one down, 11 moves, one up; a relative move of 40,-20
  moved the cursor by 50,-25 (pointer acceleration applies to relative
  motion on Windows, as it does to a mouse).
- **Held keys.** Shift held with `hold_max_seconds` 5 was released by the
  timer after 5 s (one key-up seen, `take_auto_released` named it).
- **Revoke.** With Ctrl and the right button held, the grant revoked: the
  key-up and the button-up arrived 51.0 and 51.5 ms later (the 100 ms
  watchdog; Linux's target is the same), and the next key was refused with
  `REVOKED`.
- **Clipboard.** `CF_UNICODETEXT` written with no owner window:
  `clipboard.read` and PowerShell's `Get-Clipboard` both read
  `abc-ğüş-clipboard` back; after `clipboard.clear` the read was empty.

## Windows: UI Automation and windows (W6d, 2026-11-16)

Measured in the Windows 11 test VM with the helper's release build, through
NativeClient in the desktop session
(`scripts/dev/windows/probes/uia_native_probe.py`).

- **The walk over UIA.** The focused dump of Notepad listed 30 nodes in
  151-208 ms (first UIA use in a fresh helper included): the text area as
  `text` "Text editor" (editable, focused), tabs as `page tab` with
  `select`, buttons with `click` or `toggle`, menus with `click` and
  `expand or collapse`. A dump by application name ("notepad") listed the
  same 30 in 150 ms. `accessibility.windows` took 99 ms the first time
  and 31 ms after (one cold run took 9.8 s, the first UIA use on that
  boot); `focused` 31 ms; `window.focused` under 1 ms.
- **set_text.** `ValuePattern.SetValue` with Turkish letters in both cases
  and a line break: answered `verified: true`, 34 characters, and Notepad's
  own control (WM_GETTEXT) held exactly that text, the line break as CRLF.
  RichEdit stores `\r`; the tree reads line breaks back as `\n`.
- **act.** Invoke on "Add New Tab" by its dumped ref (`resolved_by:
  path`) opened a new tab (the window title became "Untitled - Notepad");
  on "Close Tab" it closed one (8 tabs, then 7). An unknown snapshot was
  `ELEMENT_STALE`.
- **window.activate.** With Paint in front, `notepad` brought Notepad to
  the front in 5.8 and 28.1 ms (`VK_F24`, then `SetForegroundWindow`,
  confirmed by the foreground read back); an unknown target activated
  nothing.
- **Elevated windows.** A Notepad started as administrator (UAC confirmed
  through QEMU): a key with it in front and a click on it were refused
  with `TARGET_ELEVATED`; its window is listed by `accessibility.windows`
  (the title is the top-level window's) though UIA shows nothing inside
  it. The Python client did not know the code yet and reported it as
  `INVALID_FRAME` (W7 adds it).

## Windows: lock, idle and the frame (W6e, 2026-11-16)

Measured in the Windows 11 test VM with the helper's release build
(`scripts/dev/windows/probes/w6e_probe.py`), in the desktop session; the
"hardware" is QEMU's keyboard driven from the host.

- **Capture on a still screen.** A new DXGI duplication's first frame
  carried no image when nothing on screen had changed: the PNG came back
  black (21 KB instead of about 430 KB), with or without the frame up. W6b
  had measured a changing screen. The helper now skips frames without an
  image (`LastPresentTime` 0), waits 250 ms for one, and otherwise copies
  the monitor with GDI (`BitBlt` with `CAPTUREBLT`); the capture then
  matched the screen again (424 KB, 52 ms round trip).
- **Lock state.** With a capture every 0.5 s: locking (Win+L) turned the
  answer to `SCREEN_LOCKED` within one poll, once with a
  `LOCK_STATE_UNKNOWN` in between (the session flag and
  `OpenInputDesktop` disagreed for a moment: fail-closed), and a Shift the
  helper held was released by then. After unlocking the next capture
  succeeded. The QEMU keyboard drops keys on the lock screen at 50 ms per
  key; `PCBRIDGE_WIN_TYPE_DELAY=0.25` types the password reliably.
- **idle-watch.** The record (`idle.json`, version 3, heartbeat every
  250 ms) stayed idle (7399 s) through 10 of pcbridge's own pointer moves
  over 2 s; one `SendInput` move without the mark reset it (394 ms later
  it read active, 1.9 s later idle again); a key pressed on QEMU's keyboard
  reset it too.
- **The frame.** `glow-watch` drew its first ready record 49-70 ms after
  starting (4 strips on the one monitor). On QEMU's own screenshot the
  edges brightened (left edge pixel 96,111,138 to 153,162,180, mean
  difference 30 at the edge, 0 in the middle); a capture through the
  helper at the same time showed the screen without it
  (`WDA_EXCLUDEFROMCAPTURE`). After the grant was revoked the process
  ended in 536-578 ms (the 500 ms fade-out) and removed `glow.json`.
- **Tray.** The tray icon's menu, opened by its window message and
  answered with Down and Enter, ran the lock program with `lock`.

## Windows: the desktop tools through MCP (W7, 2026-11-16)

Measured in the Windows 11 test VM through a real MCP client (`pcbridge.exe
stdio`, the relay to the daemon under its supervisor in the desktop
session; `tests/live/windows/check_mcp.py` and `check_guards.py`).

- **Capabilities.** Every desktop capability reports supported with a
  Windows backend (`windows.dxgi.duplication`, `windows.uia`,
  `windows.sendinput`, `windows.clipboard`, `windows.wts+input-desktop`,
  `windows.input-hooks`, `windows.user32`); `window.list` is degraded as on
  Linux (only windows UI Automation lists), `window.move_resize` unsupported
  as everywhere.
- **The grant.** `desktop_unlock` 567-740 ms (the frame is up and proven
  before it answers); `desktop_lock` 567 ms. A key after the lock was
  refused at once.
- **Reading.** `screen_info` 133 ms, `window_list` 225 ms (4 windows),
  `ui_dump` of Notepad 366-386 ms (30 nodes, 29 clickable, 1 editable),
  `screen_capture` scaled to 640 px 326 ms.
- **Writing.** `window_focus("notepad")` raised the open Notepad by
  `SetForegroundWindow` (624-666 ms); `window_focus("Paint")` with Paint
  closed started it from the Start menu's list (`Get-StartApps`,
  `shell:AppsFolder\<AppID>`) and saw its window focused in 5.4 s.
  `ui_set_text` wrote "set through ui_set_text: ğüş" (28 characters, read
  back by WM_GETTEXT); `keyboard type` through the clipboard wrote Turkish
  letters exactly; `raw: true` typed "abc XYZ 123 ğ" with the layout's
  keys; a click, and a two-action `computer_batch`, landed.
- **Guards.** A key pressed on QEMU's keyboard made the next `keyboard`
  call answer `USER_ACTIVE` 2 and 5 s later (pcbridge's own input before it
  did not count); `pcbridge lock` (the kill switch, its own process)
  closed the grant, the frame process ended and removed `glow.json`, and the
  next key was refused.
- **Two Windows-only failures found and fixed on the way.** The grant
  state's atomic replace failed with access denied while another handle
  read the file (Windows refuses to replace an open file without delete
  sharing): it is retried for up to a second (`oscompat.replace_file`). A
  screenshot's file name took the monitor's device name `\\.\DISPLAY1`
  as is: it is now made safe for a file name. And the helper's own thread
  read Caps Lock as on (its key state is stale; it receives no input):
  "XYZ" typed as "xyz" until the state was read with the input attached to
  the foreground window's thread.

## Windows: install and setup (W8, 2026-11-16)

Measured in the Windows 11 test VM with a wheel built there
(`pip wheel`, the GNU-built helper in `pcbridge/_native/x86_64-pc-windows-msvc/`).

- **The wheel.** `pcbridge-2.10.3-py3-none-win_amd64.whl`, 2.0 MB, carries
  `pcbridge-native.exe` and all 19 asset files (`packaging/check-wheel.py`).
- **install.ps1 -Wheel ... -Yes.** Found Python 3.12.10 through the `py`
  launcher, checked the wheel against the `sha256sums.txt` beside it,
  installed into `%LOCALAPPDATA%\pcbridge\data\venv` and ran `pcbridge setup`:
  Windows found, nothing to install, the config kept, the launcher the
  venv's `Scripts\pcbridge.exe`, the Run key, the daemon restarted from the
  new venv, the readiness check got 40 tools in 125-140 ms, and the Scripts
  folder was added to the user's PATH (`HKCU\Environment`, listed in
  ROLLBACK.md with the PowerShell line that takes it off again).
- **What the first run found.** Linux setup steps failed on Windows: a
  symlink in `~/.local/bin` needs a privilege an ordinary user does not
  have (WinError 1314), the plan offered apt packages, and the summary
  asked for tmux. Windows now has its own plan (winget for tesseract, no
  system packages), commands stay in the venv's Scripts folder, and the
  computer-use skill is linked with a directory junction. A backup path
  `C:\...` joined to the backup directory would have named the original
  place again; backup names drop the drive colon and backslashes.

## Windows: end to end in a fresh VM (W10, 2026-11-16)

Measured in the Windows 11 test VM on a throwaway overlay disk
(`windows-vm.sh fresh`), with a wheel built there from `main` (no Windows
release exists yet, so "from the release" is `install.ps1 -Wheel` with a
`sha256sums.txt` beside the wheel). Every client was a fresh process: the
installed `pcbridge.exe stdio`, or HTTP with a throwaway static token.

- **Uninstall, then install.** After `install.ps1 -Uninstall -Purge -Yes`
  the Run key and the PATH entry were gone, but `cache\`, `run\`,
  `idle.json` and two files in `data\` were left (the running venv kept
  `data\` from moving); `-Purge` now recycles all of `%LOCALAPPDATA%\pcbridge`
  after the venv, and a second purge left nothing there or in
  `%APPDATA%\pcbridge` (all in the Recycle Bin, no pcbridge process).
  A fresh install over the purged profile took 81 s (pip fetching every
  dependency) and its readiness check got 40 tools in 109 ms.
- **The state directory was in the wrong place.** The grant frame's
  `glow-watch` ran with `C:\Users\<user>\.local\state\pcbridge`: the
  config setup writes from `config.example.toml` spelled out the Linux
  `state_dir`, so the daemon kept the grant, jobs, the audit log and
  `oauth.db` there while setup, upgrade and uninstall work in
  `%LOCALAPPDATA%\pcbridge\state`. Setup on Windows now leaves the key
  commented out and the loader reads that Linux path as unset there; after
  the fix `glow.json` was in `%LOCALAPPDATA%\pcbridge\state` during the
  grant and gone after the lock.
- **Reinstall over a running install** (the stand-in for an upgrade until a
  Windows release exists): 24 s; the daemon came back under a new process
  with the new helper (its hash checked) and 40 tools in 109-140 ms.
- **Readiness** (`tests/readiness/check.py --desktop`): initialize
  110-125 ms, `tools/list` 109-125 ms, `system_status` 15 ms,
  `system_capabilities` 46-47 ms, `desktop_unlock` 547-625 ms,
  `desktop_lock` 547-579 ms; over HTTP with the static token the full tool
  set and `system_status` in 15 ms.
- **The desktop tools** (`tests/live/windows/check_mcp.py`, six runs):
  `desktop_unlock` 545-557 ms, `screen_info` 132-143 ms, `window_list`
  210-220 ms, `window_focus("notepad")` 609-625 ms, `ui_dump` 394-416 ms
  (29 nodes), `ui_set_text` 522-528 ms, `keyboard type` through the
  clipboard 938-942 ms, `screen_capture` at 640 px 276-867 ms,
  `computer_batch` (two actions) 1.8 s, `desktop_lock` 554-565 ms, and a
  key after the lock refused in 6-9 ms.
- **`find_text` through MCP** with tesseract (winget
  `UB-Mannheim.TesseractOCR`): "raw keys" found once, confidence 95-96 %,
  in 0.6-1.3 s.
- **Raw typing lost the first key after a space.** Into Notepad, `raw:
  true` typed "abc xYZ" (the Shift lost), "abc YZ" or "XYZ 56" in 15 of 26
  runs, one 11-word line failing the same way every time. Sending Shift in
  a `SendInput` call of its own did not help (the whole character went
  instead). A 40 ms pause after a space or punctuation did: 0 of 25 runs
  lost a key (10 and 12 runs of the line, three of `check_mcp.py`); the
  line takes about 0.5 s longer. One further run came back after 327 ms
  with nothing typed and no readable answer; it did not recur in the 15
  runs after it, and its cause is not known.
- **Guards** (`tests/live/windows/check_guards.py`): `window_focus("Paint")`
  started Paint and focused it in 3.8-5.0 s; a Shift on QEMU's keyboard
  made the next two keys answer `USER_ACTIVE` ("used 2 seconds ago", then
  5); `pcbridge lock` closed the grant, the frame record went away, and the
  next key was refused.
- **`tests/test_e2e.py`** with `PCBRIDGE_TEST_NO_AGENT=1` against the
  installed daemon: 264 passed, 0 failed, 9 skipped (the agent section,
  and the grant refusal because desktop control is on). It needed two test
  fixes: the stdio section used the checkout's `.venv/bin/python`, and a
  fresh state directory rightly answers `job_list` with "No jobs recorded."
- **CI on Windows and in containers** (the failures W10 began with). A
  `sqlite3.Connection` used as a context manager is only committed, not
  closed, and since Python 3.11 it sits in a reference cycle with its
  statement cache, so it closes only when the cyclic GC runs: on the 3.13
  and 3.14 runners the open handle kept `state\oauth.db` locked (WinError
  32). Windows releases a killed process's `LockFileEx` range itself, but
  not at once: right after `wait()` the 3.12 runner still saw it held.
  And in the package test containers PID 1 does not reap, so a killed
  job's grandchild stayed a zombie, which `kill(pid, 0)` reports as alive.
  The headless KWin smoke job has failed the same way since at least
  2026-11-07, before the Windows work (`CaptureWorkspace`: "Message
  recipient disconnected from message bus without replying"); it is
  experimental and allowed to fail.

Not measured: Tailscale Funnel on Windows, more than one monitor or a DPI
other than 100 %, `pcbridge upgrade` from a published Windows release, the
Windows login check behind `pcbridge set auth.password` (the test set the
VM's remote password through the settings editor), and claude.ai through
the tunnel.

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
