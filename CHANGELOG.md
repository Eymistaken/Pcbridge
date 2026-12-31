# Changelog

## 2.61.3 - 2026-12-23

### Fixed

- **The Jobs filter stays where you put it.** Picking a finished job switched
  the list to every job while the filter still said Recent, and a click on
  Recent did nothing. The filter now changes only when it hides the job that
  is opened, and it says so.
- **"Lock desktop control" in the tray menu always locks** (KDE Plasma,
  Hyprland and Xfce). When desktop control ran out while the menu was open, a
  click on it could unlock desktop control again.

## 2.61.1 - 2026-12-23

### Fixed

- **The logo is sharp.** Its letters had gray, half-lit edges and a blotchy
  glow behind them, so it looked blurred and broken. They are now drawn with
  whole pixels, on Home and in setup, and their color says what pcbridge is
  doing: gray when idle, blue while something runs, red after an error.

## 2.61.0 - 2026-12-23

### Changed

- **Setup's screen is a small Rust program** (`pcbridge-ui`, 1.4 MB, in the
  wheel and every package). It looks and works as before, draws at 30 frames a
  second, and scrolls when the terminal is too small for a page. Where the
  program is missing (ARM, a checkout that did not build it) setup prints its
  steps instead.

### Fixed

- A job whose process ended at the very moment pcbridge looked could still
  count as running until the next look.

## 2.60.0 - 2026-12-23

### Added

- **On NixOS pcbridge sets up the virtual keyboard and pointer itself.**
  Setup, `pcbridge doctor --fix` and the Fix button under Health offer to add
  `/dev/uinput` to `/etc/nixos/configuration.nix` and rebuild. The old file is
  saved in pcbridge's own folder first and comes back if the rebuild fails.
  Where the system is not built from that file, the lines are shown as before.

### Changed

- **The frame around the screen is smooth.** Its light falls off without
  bands, the corners have no seams, and it fades at the screen's rate instead
  of in visible steps (KDE Plasma, Hyprland, Cinnamon and Xfce).
- **The terminal UI has a new logo and new controls.** Switches, pickers,
  numbers and check boxes look like what they are, a click on a setting's
  words turns its switch, and animations run at 30 frames a second.
- **Nothing is said twice.** Home no longer says that an agent works above
  the job that shows it; Jobs, Connections and Activity lost columns and
  buttons that repeated what stood beside them; the footer leaves out keys
  that are on a visible button. Actions read as words: `Run make test`.
- The README starts with what pcbridge does and how to install it; what
  only developers need moved into the documents.
- `tests/run.py` runs the test suites on every core: under a minute instead
  of five to six.

### Fixed

- **On KDE Plasma, window effects drew corners and an outline on each part of
  the frame** (seen with kde-rounded-corners).
- A click on an app's switch in Connections and on `Sign out` in Remote did
  nothing.
- Opening a settings page was slow: the commented example config was parsed
  again each time.
- A native helper that crashed could stay in the list `pcbridge doctor`
  reads until the next request.

## 2.50.0 - 2026-12-22

The number jumps from 2.13 because this release is halfway to a new
generation: the whole terminal UI changed. It comes after 2.13.0 and has
nothing to do with 2.5.0 of September.

### Added

- **A system tray icon on KDE Plasma, Hyprland and Xfce**: gray when idle,
  blue while a job runs, amber while desktop control is unlocked. A click
  opens the terminal UI; its menu locks or unlocks desktop control.

### Changed

- **The terminal UI is simpler and follows the terminal's size.** Five tabs
  instead of nine: Home, Jobs, Connections, Activity and Settings, some with
  pages. Desktop control is in the bar only, health opens when there is
  something to see, and details that nobody acts on (process ids, tool
  counts, raw audit lines, diagnostics that `pcbridge doctor` prints) are
  gone. Text wraps, tables fit their width, and it works down to about
  50 x 20; before, long lines were cut off below 120 columns. The
  tabs share one header with the lock button, and the colors are neutral
  grays with one blue accent; green, amber and red mean a state.

### Fixed

- **KDE Plasma showed no white frame around the screens while an agent had
  desktop control.** Only GNOME, Hyprland and X11 had one. The daemon now
  draws it on Plasma for every grant, whichever process opened it. A frame
  that cannot be drawn does not close the grant there; the log says why.

## 2.13.0 - 2026-12-13

### Added

- **A screen history while the grant is open (GNOME).** The native helper
  keeps the last 60 seconds of every monitor in memory, at 15 frames a
  second, with an index of what changed in each frame and where: the first
  stage of screen recording. It opens with `desktop_unlock` under a Mutter
  screen share of its own, and a revoke, an expiry or a screen lock frees it
  at once; pcbridge writes it to no file (a crash dump of the helper could
  hold it, where the system keeps them). Any display layout change ends it
  rather than leave its change boxes at the old places, also one that
  changes back before anything reads it (GNOME's "Keep changes?" revert),
  and asking
  for it never holds up a tool. Storage is pcbridge's own lossless
  format (the 64x64 tiles that changed, compressed with zstd), so a frame
  comes back exactly as it was on the screen, and the grant's breathing
  frame is not counted as a change. Settings: `[desktop]
  screen_buffer_seconds` (0 turns it off), `screen_buffer_fps` and
  `screen_buffer_max_mb`. `screen_record` can clip it (below);
  `screen_frames` comes next. KDE Plasma, Hyprland and X11 have it too
  (below).
- **`screen_record`: recordings of the screen (GNOME).** An agent can now
  record the screen over time and see motion a single screenshot misses:
  an animation that stutters, a transition that flashes for a few frames, a
  hover state that comes and goes. `start` records for `duration_s` (up to
  30 minutes) or until `stop`, every monitor, one monitor or a region of
  one, and returns at once, so the agent can act while it records; with
  `wait=true` (up to 95 s) the call returns when the recording ended, with a
  motion timeline (when and where the screen changed, to the millisecond)
  and a few key frames. `clip` keeps the last seconds of the screen history
  as a recording, for something the agent just missed. `status` and `list`
  show what was recorded and how each recording ended. Recordings use the
  history's lossless format and go to `state_dir/recordings/` (mode 700),
  written by the native helper under a Mutter screen share of their own;
  they are deleted with the screenshots after `shot_keep_hours`. A recording
  takes every frame the compositor paints up to 2 minutes and about 30
  frames a second beyond that (an explicit `fps` wins), and stops by itself
  at its duration, at 30 minutes, at 2 GB, at the limit of all recordings
  together, at the disk's free-space floor, when the grant closes, the
  screen locks or the display layout changes, and says which. Frames from a recording show the past and
  get no `shot=` id, so they cannot be clicked from. The audit log records
  what was recorded, for how long and how big, never what it shows. New
  `[desktop]` settings: `recording_max_minutes`, `recording_max_mb`,
  `recording_total_max_mb`, `recording_min_free_mb`, `recording_fps` and
  `recording_long_fps`; `pcbridge doctor` checks the recordings' room. KDE
  Plasma, Hyprland and X11 record too (below).
- **`screen_frames`: recorded frames for every model (GNOME).** An agent
  can now look at a recording, or at the screen history, frame by frame,
  each frame with its time to the millisecond. `timeline` is the cheapest
  view, text only: when and where the screen changed. `changes` returns
  the frames where something changed, within a frame budget: the one
  before, each burst's largest change, where it settled, and frames spread
  through the change with the room left. `frames` gives
  the frames shown at chosen times, or frames spread over a range, and
  `sheet` puts up to 24 of them in one picture with their times drawn
  under each. A `region` crops every frame and counts only the changes
  that touch it. `wait` blocks, up to 95 s, until a region starts or stops
  changing, so an agent can wait for a spinner to stop without taking
  screenshots in a loop. An answer carries at most 12 pictures and about
  6 MB, scaled down rather than cut. The frames show the past and carry no
  `shot=` id, so they cannot be clicked from. 42 tools.
- **A `record` step in `computer_batch`.** `{"a": "record", "ms": 2000}`
  starts a recording where it stands in the list and goes on at once, so
  the clicks after it are recorded with no model turn in between; the call
  returns when the recording ended, with its id and motion timeline. One
  per list, up to 60 s, counted against the batch's time budget.
- **MP4 export of a recording (GNOME).** `screen_frames(mode="export")`
  turns a recording, a range of it or a cropped region into an H.264 MP4
  that a person can watch on a phone or in a browser, with a one-time
  download link (the `fs_download_link` machinery), and from the screen
  history it keeps the last seconds as a clip first. Each picture is the
  frame that was on the screen at that moment, at a constant rate (`fps`,
  30 by default, at most 60). The native helper decodes the recording in
  order (`pcbridge-native export-frames`) straight into ffmpeg, as a
  pcbridge job: the call waits up to 85 s, and the same call again returns
  the finished file. The encoder is detected, not assumed: NVENC, libx264,
  VAAPI, QSV or OpenH264, the first that encodes a test picture on the
  machine (`[desktop] export_encoder`). Without ffmpeg the export is refused with
  what to install, and `pcbridge doctor` reports the encoders. With
  `embed=true` the MP4 also comes inside the answer as a `video/mp4`
  resource, up to `export_embed_max_mb`; MCP has no video type, so only a
  client that passes it on lets its model see it (Gemini CLI does; Claude's
  models take no video). The file goes into the recording's directory,
  counts towards `recording_total_max_mb`, stops at `export_max_mb`, and is
  deleted with the recording. `screen_frames` is no longer marked
  read-only, since this mode writes a file.
- **The screen history, `screen_record` and `screen_frames` on KDE
  Plasma, Hyprland and X11.** These desktops have no screen stream
  pcbridge can open without a dialog, so the native helper polls their
  frames with the call `screen_capture` already makes there (KWin's
  ScreenShot2, Hyprland's image copy, X11's GetImage), at the rate asked
  for and at most 30 frames a second, and keeps them exactly as on GNOME:
  the same lossless format, change index, limits, files, sweep, audit,
  clips and MP4 export. Two differences, which `system_capabilities` now
  states under `capture.history` and `capture.record`: a change shorter
  than the interval can fall between two frames, and a frame's time is
  when it arrived. A slow screenshot call lowers the rate (about 15 frames
  a second on the busy monitor of two in the Hyprland test VM). The
  display layout is read every second while a history or recording runs,
  and a change ends them, as on GNOME. An unknown desktop answers
  `UNSUPPORTED`.

### Fixed

- **GNOME's "Desktop control granted" notification closes with the grant.**
  It is critical, so GNOME kept it on screen after the grant had ended, and
  in captures. pcbridge now keeps its id and closes it at `desktop_lock`, at
  the expiry (also when the screen share failed to open) and at
  `pcbridge lock`, and a second `desktop_unlock` replaces
  the first one instead of stacking another.

### Removed

- **Windows support.** 2.12.0 was the last release with Windows support:
  the maintainer canceled it on 2026-12-12. The Windows installer, wheel
  and native helper are gone from the repository and from later releases,
  and so are the Windows branches of the shared code. An installed 2.12.0
  keeps working on Windows but gets no further updates: `pcbridge upgrade`
  there finds no Windows wheel in newer releases. Nothing changes on
  Linux, with one exception: `[shell] program` runs `pwsh` like any other
  program (`pwsh -c COMMAND`), where 2.11.0 to 2.12.0 called it without a
  profile.

## 2.12.0 - 2026-12-10

### Added

- **NixOS.** The install script detects NixOS and installs pcbridge
  through Nix: it builds the release's pinned `pcbridge-vX.Y.Z.nix` into a
  profile of pcbridge's own (`~/.local/share/pcbridge/nix/profile`), with
  no nix-ld and nothing copied into `/usr`. The release wheel and each
  pinned dependency come from PyPI by sha256, and `autoPatchelfHook`
  points the prebuilt code at the system's nixpkgs. `pcbridge setup`
  shows the `configuration.nix` lines for `/dev/uinput`, waits for
  `nixos-rebuild switch` and checks that the device became writable.
  Doctor, the hints and `pcbridge upgrade` know NixOS, and OCR languages
  rebuild the profile. Every release now carries `pcbridge-vX.Y.Z.nix`
  (pinned) and `pcbridge.nix` (always the newest release; impure, see
  [install](docs/install.md#on-nixos)). Tested end to end on NixOS 26.05
  with KDE Plasma 6.6 in a VM.

### Fixed

- **The setup screen counted clients that were not connected.** "MCP
  clients: N connected" counted every line of the step, so a client that
  was not installed, or "none chosen", showed as a connection.
- **The KWin scripts and the Plasma version no longer assume
  `/usr`.** The KWin helper ran only under `/usr/bin/python3`, and the
  Plasma version was read only from `/usr/share`; both now also work where
  those paths do not exist.
- **Tests that assumed `/usr/bin`.** A fixture's `#!/usr/bin/python3`, a
  PATH of `/usr/bin:/bin` in the install-script tests, a `bin` mirror of
  `/usr/bin` alone, the KDE live check's `/usr/bin/python3`, and a race in
  the idle-watcher tests that read `/proc/PID/cmdline` before the process
  had exec'd. They failed on systems without `/usr/bin` (22 failures and
  errors on NixOS).

## 2.11.3 - 2026-11-28

### Fixed

- **Doctor no longer warns about a healthy desktop.** Every working GNOME
  desktop ended `pcbridge doctor` with four warnings from the native helper:
  `input.keyboard`, `input.pointer` and `input.pointer_relative` "degraded",
  and `window.list` "degraded". They describe how the helper works, not a
  fault: it opens `/dev/uinput` only on the first real keyboard or pointer
  request, so a status check cannot know yet whether access works, and the
  window list holds only applications that publish an accessibility tree.
  Doctor and the Desktop page of the terminal UI now show these as
  information. The `/dev/uinput` check in the desktop section still fails
  when the device is not writable, and a degraded entry for any other
  reason is still a warning.

## 2.11.2 - 2026-11-28

### Changed

- **Background jobs and agent runs have no time limit.** `shell_run_background`
  and `agent_run` gave every job the `[limits] default_job_timeout` deadline
  (1800 s unless changed), so a long agent run was cut off after 30 minutes,
  and an application opened with `shell_run_background` closed with its job:
  a browser playing a video shut down with no error, crash report or
  coredump. Both now run until they end or `job_cancel` stops them; a call
  that wants a limit still sets `timeout`. `computer_task` keeps
  `default_job_timeout`, because it drives the screen. An existing config
  needs no change: its value now applies only to `computer_task`. The
  Antigravity CLI still ends its print mode at its own `--print-timeout`
  (30 minutes in the example config).

### Fixed

- **Changing a setting or connecting Codex works with tomlkit 0.15.3.**
  Adding a key that a config file did not have yet used a private tomlkit
  method that 0.15.3 removed, so `pcbridge set`, the settings screen and
  `pcbridge connect codex` failed with "'Container' object has no attribute
  '_insert_after'" wherever the newest tomlkit is installed, such as the
  Arch package. pcbridge now inserts the key itself; the file it writes is
  the same as before.

## 2.11.1 - 2026-11-17

### Added

- **The right Shift key.** The virtual keyboard only had the left Shift,
  so a combination could not name the right one. `rightshift` (also
  `rshift`, `shift_r` or `right_shift`) now presses the right Shift on
  Linux and Windows, in `key`, `hold` and `release` alike; `shift` stays
  the left one. On Linux the virtual keyboard now also declares
  `KEY_RIGHTSHIFT`.

### Fixed

- **Another spelling no longer skips the close-shortcut check.** The check
  that asks for `confirm_close` compared the keys as written, so
  `ctrl+rshift+q`, `control+w` or `win+q` went through without it although
  they close a window just like `ctrl+shift+q`, `ctrl+w` and `super+q`.
  The check now reads every alias the keyboard takes as the key it names.

## 2.11.0 - 2026-11-16

This release adds Windows 11 (x64) with the same tools as Linux. Every
tool keeps its name and its answers; what is under it is Windows' own. It
was tested through a real MCP client in a Windows 11 VM with one monitor at
96 DPI; more monitors, display scaling, a Microsoft account and Windows
Hello are not measured yet. The scope, the limits and the security model
are in `docs/dev/windows-scope.md`.

### Added

- **Install on Windows without administrator rights.** In PowerShell,
  `irm https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.ps1 | iex`
  finds Python 3.12 or newer (or downloads one for pcbridge only with uv),
  checks the `win_amd64` wheel against the release's `sha256sums.txt`,
  installs it into `%LOCALAPPDATA%\pcbridge\data\venv` and runs
  `pcbridge setup`. Setup puts the commands on the user's PATH, starts the
  daemon at logon from the Run key, connects the MCP clients, offers
  tesseract through winget for `find_text`, and writes a `ROLLBACK.md` with
  the PowerShell lines that undo it. `install.ps1 -Uninstall` reverses it
  through the Recycle Bin, and `-Purge` also moves the config and
  everything under `%LOCALAPPDATA%\pcbridge` there. The state (the grant,
  jobs, the audit log, the OAuth database) lives in
  `%LOCALAPPDATA%\pcbridge\state`; a config whose `[paths] state_dir`
  still holds the Linux default is read as if the key were unset. The daemon is not a Windows service on purpose:
  services run in session 0, which cannot see the desktop.
- **The daemon, jobs, shell and files on Windows.** Local clients reach the
  daemon through 127.0.0.1 with a per-start secret that both sides prove
  before any MCP byte, since a Unix socket is not available. Jobs run in
  their own Job Objects and survive a daemon restart; `shell_run` runs
  PowerShell with UTF-8 set explicitly, because a redirected child process
  otherwise wrote the ANSI code page and lost letters such as "ğ".
- **Live terminal sessions without tmux.** The `tmux_*` tools keep their
  names and drive a ConPTY session held by its own process, which outlives
  a daemon restart. `pcbridge attach NAME` opens the same session in your
  terminal, as `tmux attach` does, and Ctrl+] leaves it running.
- **Desktop control on Windows.** Screenshots come from DXGI desktop
  duplication, the accessibility tree from UI Automation (with the same
  roles, actions and `ui_set_text` read-back as AT-SPI on Linux), input
  from `SendInput`, window activation from `SetForegroundWindow`. While a
  grant is open a soft frame shows around every monitor and a tray icon
  offers **Lock now**; the frame is left out of screenshots. `window_focus`
  starts an application that is not open from the Start menu's own list,
  Store apps included. `keyboard` with `raw: true` types with the keyboard
  layout's own keys, so it is not limited to ASCII there, and waits 40 ms
  after a space or punctuation: Notepad, busy with the word just ended,
  otherwise lost the next key in more than half of the test runs.
- **The activity guard ignores pcbridge's own input on Windows.** Each of
  pcbridge's input events carries a mark, and the input hook that measures
  idle time leaves marked events out, so `USER_ACTIVE` answers only to a
  person at the keyboard or mouse. On Linux uinput's events cannot be told
  apart, and they still count.
- **Elevated windows are refused, not silently missed.** Windows drops an
  unelevated program's input to a window that runs as administrator and
  reports success. pcbridge checks where a key, click, scroll, drag or
  focused `ui_dump` would land and refuses with the new `TARGET_ELEVATED`
  error, saying why, instead of sending input that would vanish.
- **Remote access on Windows.** `pcbridge remote` drives Tailscale with
  the same commands as on Linux, without sudo (Funnel itself is not yet
  measured on Windows), and the remote password is created or replaced
  only after the Windows account password is checked.

### Fixed

- **A job could stay "running" after it had ended.** A process that has
  exited but was never reaped (a zombie, as in a container whose first
  process does not reap) counted as alive, so `job_status` kept a finished
  job running and `job_cancel` waited on it. A zombie no longer counts.
- **`system_status` showed no memory line under a Turkish locale.** `free`
  prints "Bellek:" there, and the line was looked for in English; the
  system commands now run with `LC_ALL=C`.
- **`pcbridge settings` and the other commands wrote broken text to a pipe
  or file on Windows.** A redirected stdout used the ANSI code page and
  failed on non-English letters; output to pipes and files is UTF-8 now.
- **On Windows, the tool texts described Linux.** The server instructions
  said "the user's Linux desktop", `window_focus` named GNOME's Shell
  extension, `panel_icon` the GNOME top bar, `shell_run` bash and the
  `tmux_*` tools tmux. Each text now says what is true where pcbridge runs:
  on Windows the live terminals are ConPTY sessions (`pcbridge attach
  NAME`), the shell is PowerShell and the icon is the tray icon. A
  contract test builds the tool surface for each system and fails on the
  other system's words.
- **The install scripts ran on the wrong system.** `install.sh` under Git
  Bash, MSYS2 or Cygwin went on to install the Linux build; it now prints
  the PowerShell command and stops. `install.ps1` under PowerShell 7 on
  Linux or macOS failed on a missing `LOCALAPPDATA`; it now names the
  `curl` command. Both stop before anything changes; macOS is refused.
- **Release notes lost the install commands.** From v2.10.0 to v2.10.3 the
  written notes replaced the whole draft body, install block included.
  `scripts/release_notes.py publish` now writes notes with the block on
  top, a workflow puts the block back when a release is published or
  edited and once a day for the newest releases, and those four releases
  have it again.

## 2.10.3 - 2026-11-15

### Fixed

- **`ui_dump` finds the focused window in Chromium browsers and the GNOME
  file chooser.** `ui_dump(target="focused")` answered that no window had
  the focus while Helium visibly had it, and `window_list` marked no window
  as focused; the GNOME file chooser behaved the same way. AT-SPI marks no
  window of theirs ACTIVE, and elsewhere it kept ACTIVE on a window that
  had lost the focus (measured with Free Download Manager). On GNOME,
  pcbridge now asks its shell extension which window has the focus, by
  title and application name, and the native helper prefers the window of
  that title in the accessibility tree; AT-SPI's ACTIVE state is used only
  when nothing matches. `window_list` marks that same window. When no
  window can be named, the error says to pass the application's name as
  `target`, and names the window the compositor reported.
- **`editable` in `ui_dump` now means what `ui_set_text` needs.** A Qt
  Quick text field in Free Download Manager was listed as `editable`, and
  `ui_set_text` on it then failed with "no EditableText interface". Such a
  field carries the EDITABLE state without the interface, so nothing can
  write its text directly. `ui_dump` now marks a node `editable` only when
  it has the interface, lists the others as "editable by keyboard only",
  and says to focus them and type with `keyboard`; `ui_set_text` refuses
  them with the same advice before sending anything.
- **English everywhere a model reads.** `ui_dump` flagged a node without
  actions with a Turkish word; it now says "no action", the same words
  `ui_click` uses when it refuses one. Five error messages of the native
  client, screen capture delivery and OCR were also still Turkish. The
  English-only check now renders `ui_dump`'s and `window_list`'s text and
  recognizes Turkish word endings, so this kind of slip fails the tests.
- **An empty tree names Chromium-based browsers.** The message for a window
  that publishes no accessibility tree mentioned only Electron
  applications; Helium, Chrome and Brave need
  `--force-renderer-accessibility` the same way.

### Documentation

- **Chromium drop-down lists take the keyboard.** A mouse click on a
  `<select>` in Helium opened the list on the press and picked the option
  under the pointer on the release. The computer-use skill now says to
  focus such a select and type the start of the option instead.

## 2.10.2 - 2026-11-15

### Changed

- **The logo's glow opens, breathes and fades.** The Overview's logo used
  to switch its glow on and off at once, so a job made it flash. Now the
  glow opens in about 0.8 s, inner ring first, and fades in about 1.2 s,
  outer ring first. While a job runs it breathes on a 3.2 s cycle, between
  full strength and a little over half, and the letters brighten slightly
  with it. A tool call without a job gives a lighter, still glow that stays
  lit until 4 s after the last call, so calls a few seconds apart no longer
  make it flicker. An error comes in red within half a second, stays
  steady, and fades a minute later. `TEXTUAL_ANIMATIONS=none` keeps the old
  instant changes.

### Fixed

- **The logo no longer jumps sideways.** When running jobs made the
  Overview taller than the terminal, a scrollbar appeared and the centered
  logo moved one column to the left, then back when the jobs ended
  (measured: column 32 to 31). The scrollbar's column is now always kept.
  Below 96 columns, the line beside the icon has a fixed width, so the
  icon stays put while the line changes.

## 2.10.1 - 2026-11-15

### Added

- **`pcbridge upgrade`.** Upgrading used to mean running the install script
  again or downloading a package by hand. `pcbridge upgrade` asks GitHub
  for the latest release, downloads what this installation needs, checks
  it against the release's `sha256sums.txt`, and installs it the way
  pcbridge was installed: the wheel into the user install's venv, the
  `.deb` or Arch package for this system through sudo, or `git pull` for a
  checkout. Then it runs the new version's setup, which refreshes the
  service, launchers and desktop extension and restarts the daemon once no
  job runs and the desktop grant is closed. Settings and client
  connections are left alone. `--check` only asks (exit code 10 when a
  newer release is out), and `pcbridge status` adds one line about it.
- **The logo becomes the upgrade.** The terminal UI checks for a newer
  release each time it opens, in the background and for three seconds at
  most; without a network nothing is shown. When one is out, the
  Overview's logo flows letter by letter into a green arrow with a black
  edge, so it stays visible on a green or light terminal, and the bar
  shows `↑ <version> available` on every tab. A click on the arrow, or
  `u`, installs the release while the arrow fills from the bottom. The
  arrow then shoots away and **Restart to upgrade** takes its place; it
  restarts the daemon and opens the terminal UI again in the new version,
  which says what it was upgraded to. On a package install the terminal is
  handed back for sudo's password, as setup does. Below 96 columns the
  icon turns into a smaller arrow. `TEXTUAL_ANIMATIONS=none` skips the
  motion, and `PCBRIDGE_NO_UPGRADE_CHECK=1` turns the check off.

### Changed

- **Upgrade, not update.** `pcbridge update` keeps its old meaning, loading
  code that is already installed into the daemon, so everything about
  getting a new release says "upgrade" instead. Key `u` on the Overview
  now upgrades, and the Overview's button for loading installed code is
  called Load now.

## 2.10.0 - 2026-11-15

### Changed

- **Setup turns desktop control on.** A new install no longer needs a
  trip to the settings before an agent can use the desktop: `pcbridge
  setup` writes `[desktop] enabled = true` into the config it creates on a
  supported desktop. Agents still open the time-limited grant with
  `desktop_unlock` before each use, and `pcbridge lock` closes it at once.
  An existing config keeps its value, so an update never turns desktop
  control on or off, and a config without the key still means off.
- **Setup says how to turn it off.** The review step says desktop control
  will be on, and the last screen says "Desktop control is on. To turn it
  off, type pcbridge → Desktop." The printed setup, its plan and its
  summary say the same; before, the summary said desktop control was off
  even when the config had it on.

## 2.9.4 - 2026-11-14

### Added

- **`pcbridge setup` has its own screen.** On a terminal, setup no longer
  reads like a log. It is a screen with seven steps: welcome, components,
  clients, review, install, the shell PATH when needed, and ready. A
  bridge across the top grows a plank per step, from "this pc" to the
  agents, and the steps already done can be clicked to go back until the
  install starts. Choices are taken with the arrow keys, space and Enter,
  or with the mouse, instead of typed numbers. OCR is ticked and marked
  Recommended. The clients step ticks Claude Code, Codex and Claude
  Desktop and any client already connected, and leaves unticked ones
  alone. Nothing changes before Install, and the review step shows the
  exact sudo command, with Copy, first.
- **The install shows its progress.** Each step is a row with a spinner, a
  bar, its time and the last thing it did, and `l` shows the full output,
  so a long package install or download no longer looks frozen. When a
  package needs sudo, the screen hands the terminal back for the password
  (`sudo -v`) and returns right after, so pcbridge never sees the password.
  The package manager then runs without a terminal and its output goes to
  the screen.
- **The last screen says what to do next.** It names the clients that were
  connected, says to type `pcbridge` to check and change things, says
  where desktop control and remote access are turned on, and lists
  anything left to do by hand and where the backup is. The empty parts of
  the screen fill with softly twinkling stars as the bridge grows;
  `TEXTUAL_ANIMATIONS=none` keeps them still.
- **Setup offers to put `~/.local/bin` on PATH.** Where typing `pcbridge`
  would find nothing (Arch's default profile, for example), setup says why
  and offers to add one line to the login shell's file: `~/.bashrc`,
  `~/.zshrc`, or a `fish_add_path` file for fish. The file is backed up
  first and listed in `ROLLBACK.md`. A no changes nothing, and `--yes` or a
  run without a terminal only prints the line, as before.
- **install.sh asks its Python question with the arrow keys.** On a
  terminal, the one question install.sh asks before pcbridge has a Python
  is a menu: the arrow keys move, Enter picks, and the number keys still
  work. Without a terminal, with `TERM=dumb` or with `--yes` it is the
  numbered prompt. The wheel and uv downloads show curl's progress bar.

### Changed

- `pcbridge setup --plain` prints the steps and asks in the terminal, as
  `--yes` and a run without a terminal always do. The printed output is
  unchanged, except for one line: while setup waits for a running job or an
  open desktop grant before it restarts the daemon, it now says which.

## 2.9.3 - 2026-11-14

### Fixed

- **The logo stays in the middle of the Overview.** The logo, its state
  line and the reason box were centered as one block, so the logo sat at
  the left edge of the widest of them and moved left when a click opened
  the reason. Each is now centered on its own row.

## 2.9.2 - 2026-11-14

### Fixed

- **The terminal UI no longer closes a few seconds after it opens.** When
  `pcbridge doctor` reported several findings under the same name (the
  native helper's), the Overview's health list gave them the same row id
  and the UI stopped with `DuplicateID`. The rows are now numbered.
- **doctor's config checks no longer "crash" inside the terminal UI.** Two
  workers imported FastMCP at the same moment, which FastMCP reports as
  "server support is not installed"; it is now imported once, on one
  thread, before any worker uses it.

## 2.9.1 - 2026-11-14

### Changed

- **The terminal UI is rebuilt around tasks.** `pcbridge` opens nine tabs
  on keys 1 to 9 instead of six that mirrored the sections of
  `config.toml`. The UI now has its own palette for accents and states,
  the same in every terminal, over the terminal's own background, and is
  laid out for 120 columns while staying usable at 80.
  - **Overview** opens on a live logo: gray when idle, a blue glow while a
    tool call or a job runs, red for a minute after a call failed or was
    refused. A click shows the reason. Below it are the service with
    Restart and, when the installed code differs from the running daemon,
    Update; `pcbridge doctor`'s health, with each warning's explanation and
    a fix for that one check; the running jobs; and the latest activity.
  - **Desktop** gathers the grant with a duration picker, desktop control's
    switches and numbers, the GNOME panel icon, keep awake, and the native
    helper with the operating system's permissions.
  - **Agents & Jobs** shows the running and recent jobs with their output,
    and Cancel, which asks first and keeps the output. The default agent
    is a choice between the configured agents, here and in `pcbridge set`.
  - **Connections** shows what a change would write before it writes it.
  - **Remote** has a switch for the tunnel and the public address with
    Copy. It lists the remote apps with an inline Revoke, and can clean up
    registrations that hold no token and are 30 days old or more.
  - **Tools** changes the profile and shows each tool's four hints.
  - **Activity** reads the audit log page by page from its end, by kind and
    client.
  - **Logs** follows the daemon's journal.
  - **Advanced** is the former Settings tab, with a switch, a picker, a
    bounded number input or a Replace action for each setting.
  - `Ctrl+P` lists every command: read-only ones run at once and show their
    output, the ones that change state ask first, and `lock` never asks.
  - The bar's Unlock button gains a duration menu. A saved change that
    needs a restart raises one notice that stays until the daemon
    restarted.
  - The password dialog checks the length and the repeat as you type, and
    can sign out the remote apps in the same step. The shown-once secret
    keeps Done disabled until "I saved it" is ticked.
- **`pcbridge doctor --json` marks the checks `--fix` can repair** with a
  `fixable` field; the terminal UI uses it to offer a fix for one check.

### Fixed

- **Every audit log line now honors `[limits] audit_max_bytes`.** The OAuth
  provider and remote revocation appended to `audit.log` without the
  rotation check the desktop gate does; all three now write through one
  function. A new audit log is created readable by its owner only.

## 2.9.0 - 2026-11-14

### Added

- **Cinnamon and Xfce on X11.** Desktop control now works on these two
  desktops in their X11 sessions, the default on Linux Mint and Pardus,
  including systems below glibc 2.39 such as Linux Mint 21 and Debian 12.
  The native helper does all of the X11 work over one connection of its
  own, linking no X11 library: the monitor table from RandR, screenshots
  with the pointer drawn in, idle time from the X server, and window focus
  through EWMH, confirmed by reading the active window back. Input stays on
  uinput and accessibility on AT-SPI, and text is typed through the
  clipboard with `xclip`. The screen lock is the desktop's locker or
  logind: light-locker locks by switching to the greeter and still reports
  itself inactive, so a session logind no longer counts as active is
  treated as locked. Checked in VMs on Debian 13 (Cinnamon 6.4, Xfce 4.20),
  Debian 12 (Cinnamon 5.6, Xfce 4.18) and a Linux Mint 21.3 live session
  (Cinnamon 6.0).
- **The grant on screen on X11.** The helper draws the same soft frame
  around every monitor as on GNOME and Hyprland, as windows that take no
  input, and control is open only while it reads them back as shown. A
  lasting notification offers "Lock now" on both desktops, and Cinnamon gets
  a panel applet (`cinnamon-applet/`) with the minutes left and "Lock
  desktop control now"; setup adds it to the panel, where Cinnamon loads it
  at once. Setup also installs the kill switch's launcher entry for a
  keyboard shortcut.
- **X11's weaker security model is stated.** On X11 every program of the
  session can read the screen and send input; pcbridge's grant, frame and
  kill switch only limit pcbridge. `docs/security.md` explains it, and
  setup, `pcbridge doctor` and `system_capabilities` say it in one line.
- **`tests/live/x11/check_mcp.py`** runs the desktop checks through MCP in
  a Cinnamon or Xfce test VM; `scripts/dev/debian-vm.sh` provisions Debian
  12 or 13 with both desktops, and `scripts/dev/mint-live-vm.sh` boots a
  Linux Mint 21.3 live session.

### Fixed

- **The grant notification closes again on Debian 12.** libnotify 0.8.1
  held back the notification's id until `notify-send` exited, so the
  notification could not be closed when the grant ended; it now runs
  line-buffered. Where `notify-send` has no buttons at all (libnotify 0.7.9,
  Ubuntu 22.04), pcbridge sends the notification over D-Bus itself.

### Removed

- **The Python desktop paths.** The native helper is now the only backend
  for screen capture, input and accessibility, as 2.8 announced. Gone: the
  GStreamer screen share (`screencast.py` and its system-python helper),
  the python-evdev keyboard and pointer, the Python runner of the
  clipboard programs, the system-python AT-SPI helper, and gnome-screenshot
  (the monitor fallback when the native share was not open, and the window
  picture of an extension from before 2.8). What stays in Python is
  everything after the operating system: shots and `to_global`, the typing
  orchestration, the short ids and text of `ui_dump`, the password rule
  and the safety gate. The `[desktop]` extra is Pillow alone, so setup no
  longer compiles evdev, and the packages drop the GStreamer and AT-SPI
  introspection packages. The accessibility bus the helper reads
  (`at-spi2-core`) is now a dependency of the `.deb` and part of the setup
  plan, and on KDE Plasma setup also plans the system python's GObject
  bindings the KWin window scripts need.
- **`[native] capture/input/accessibility = "python"` and `[desktop]
  capture_backend`.** An old config still loads: `"python"` is read as
  `"auto"` with a warning in `pcbridge doctor`, and `capture_backend` is
  ignored with a hint.
- **The `degraded` field of `pcb-shot --json`**, which named the Python
  fallback.

### Changed

- **Without a helper, the desktop tools say how to get one.** The refusal,
  "The pcbridge native helper was not found. Desktop control needs it.",
  ends with the fix for this installation: `pcbridge doctor --fix`
  downloads the release's helper, a git checkout with Rust can run
  `scripts/build-native.sh` instead, and a distribution package is
  reinstalled. `pcbridge doctor` reports a missing helper as a failure
  while desktop control is on. ARM keeps no desktop control until an
  aarch64 helper exists (decided 2026-11-13).
- **`screen_info` lists no windows before `desktop_unlock`.** The list came
  from the Python AT-SPI helper while no grant was open; the native reader
  reads nothing without a grant.
- **`find_text` and `wait_for_text` accept `monitor="window"`.** A window
  capture is a region of its monitor's frame with a shot id, so the text
  found in it converts to coordinates like any other.
- **`pcbridge lock` no longer looks for screen-share processes.** Each
  native helper ends its own share within 250 ms of the revoke, whichever
  process opened it.

## 2.8.0 - 2026-11-13

### Added

- **A git checkout without Rust gets the native helper from the release.**
  The wheel, the `.deb` and the Arch package carry the helper, and a
  checkout builds it with `scripts/build-native.sh`, but a checkout on a
  machine without a Rust toolchain had none and fell back to the Python
  paths. Each release now publishes the helper as an asset of its own,
  `pcbridge-native-x86_64-unknown-linux-gnu`, listed in `sha256sums.txt`.
  `pcbridge setup` puts it into the plan it asks about, and `pcbridge
  doctor --fix` offers it again; both download it from the release of
  this version, or the latest release for a checkout newer than every
  release, and install it only after its SHA-256, its `--build-info`
  (target and release build), the glibc it needs and a real handshake
  check out. A checkout with Rust can still build its own instead. The
  daemon itself still never downloads a helper.

### Changed

- **A window capture on GNOME is a region of the native frame.**
  `screen_capture(monitor="window")` on GNOME ran `gnome-screenshot -w`
  even with the native helper: a white flash and a sound on every capture,
  and a picture with no place on the screen, so its pixels could not be
  turned into coordinates. The extension now names the focused window with
  its frame (`FocusedWindowFrame`), and pcbridge cuts that box out of the
  monitor's frame, as on KDE Plasma and Hyprland: silent, and the shot has
  a global offset, so `shot=` clicks on it land where they should. A window
  that moves, changes or loses the focus while it is captured withdraws the
  picture (`TARGET_MISMATCH`). The real session loads the new extension at
  the next login; until then window capture uses gnome-screenshot as
  before, and `system_capabilities` shows `capture.window` as degraded with
  that reason. The next release removes the gnome-screenshot path.
- **A `USER_ACTIVE` refusal now tells the agent what to do next.** The
  activity guard refuses desktop input until nobody has used the keyboard
  or pointer for `[desktop] idle_guard_seconds` (60 s by default). Right
  after the user types a request on this machine, the keystroke that sent
  it trips the guard, and pcbridge's own input does too, so a second
  separate call is refused for the first one. The old text said only "pass
  force=true", and agents read it as a locked desktop and stopped. The
  refusal now explains this: if the user asked for the desktop work, call
  the same tool again with `force=true` (a parameter of the write tool, not
  of `desktop_unlock`; `pcb-do --force`) and keep passing it for that work;
  if nobody asked, wait the time it names or ask the user. The same
  guidance is now in the `force` description of all seven write tools (one
  shared text), the `pcb-do --force` help, the computer-use skill, the
  server instructions and `docs/security.md`. The guard itself is
  unchanged.
- **The native helper now runs on Ubuntu 22.04 and Debian 12.** The
  release helper was built on Ubuntu 24.04 and needed glibc 2.39, only
  because two process functions that Rust's standard library looks for
  are new there. Setup skipped it below 2.39, so Ubuntu 22.04 (Linux Mint
  21) and Debian 12 (Pardus 23) used the Python paths. CI now builds it on
  Debian 12, where it needs glibc 2.35, and refuses a build that needs
  more (`PCBRIDGE_MAX_GLIBC` in `scripts/build-native.sh`). Ubuntu 22.04
  could not be the build base: its PipeWire 0.3.48 headers are too old
  for the `libspa` crate. The same binary starts on Ubuntu 22.04 with its
  libpipewire 0.3.48, setup no longer skips it on Debian 12, and it passed
  the capture checks on GNOME 46, KDE Plasma 6.7.5 and Hyprland 0.56.2.
  Desktop control on those older systems still waits for X11 support. The
  `.deb` now declares `libc6 (>= 2.35)`.

### Deprecated

- **The Python desktop paths go in the next release.** Since 2.0 the native
  helper captures the screen, drives the keyboard and pointer and reads the
  accessibility tree wherever it is installed, and the Python paths (the
  GStreamer screen share, python-evdev, the system-python AT-SPI helper and
  gnome-screenshot) only filled in where it was not. With this release
  every supported install path brings the helper, so the next one removes
  them, with `[native] capture / input / accessibility = "python"` and
  `[desktop] capture_backend`. A config that still sets one of them now
  gets a warning in `pcbridge doctor` and the daemon's log that says to set
  it to `"auto"`; the settings still work in this release. ARM (aarch64)
  has no native helper, so desktop control there ends with that release
  (see `docs/install.md`, Architectures).

## 2.7.2 - 2026-11-07

### Added

- **The computer-use skill comes with the server.** Every MCP client can
  list and read it as the resource `skill://computer-use/SKILL.md`, with a
  manifest at `skill://computer-use/_manifest`. Until now the server
  advertised resources but listed none, so a client that looked for
  pcbridge's skill found an empty list. The tools are unchanged: still 40.

### Fixed

- **`pcbridge setup` links the skill into Claude Code again.** Before 2.0,
  `install.sh` linked `~/.claude/skills/computer-use` to the skill; the 2.0
  setup dropped that step, so a fresh install gave Claude Code no
  computer-use skill. Setup now makes the link when `~/.claude` exists,
  leaves a link that already leads to a skill as it is, and replaces a
  broken one; `pcbridge uninstall` removes only a link into its own
  installation.

## 2.7.1 - 2026-11-07

### Fixed

- **`computer_task` failed on every install from a release wheel.** The
  2.6.0 and 2.7.0 wheels carried no `skills/`, so `computer_task` stopped at
  once with "The computer-use instructions are missing". `python -m build`
  builds the wheel from the sdist, `MANIFEST.in` did not list `skills/`, and
  the build skipped the missing source without a word. `MANIFEST.in` now
  lists it, a build with any asset missing fails and names it, and CI
  checks every built wheel against the assets in the checkout
  (`packaging/check-wheel.py`). The `.deb` and Arch packages were not
  affected: they build the wheel from the source tree.

## 2.7.0 - 2026-11-07

### Removed

- **The browser tools.** `browser_tabs`, `browser_read`,
  `browser_screenshot`, `browser_navigate`, `browser_act`,
  `browser_visibility` and `browser_handoff` are gone, together with the
  `pcbridge browser` command, the terminal UI's browser button, the GNOME
  panel menu's take-over items, the extension's three browser D-Bus
  methods, the KWin helper's `browser` command, the phone take-over page
  (`/browser/<token>`) and the `USER_HAS_CONTROL` error code. The clients
  pcbridge serves already have a browser of their own or can add one in a
  line, and with several browsers that do the same job in front of it an
  agent picked among them badly; the reasoning is in ROADMAP's *Decided
  against*. The code is at tag `v2.6.0`.
- **Upgrading from 2.6.0.** The daemon closes a pcbridge browser that 2.6.0
  left running once, when it starts. Its profile, with every sign-in made
  in it, stays in `~/.local/state/pcbridge/browser/`; move that directory
  to the trash to sign out of everything. A config file that still has a
  `[browser]` section loads as before, with a warning that the section can
  go. The GNOME extension drops its browser methods after the next log-in.

### API

- **Tools**: 40, down from 47: the seven `browser_*` tools are removed.
  The `core` profile offers 24, `readonly` 13, and `desktop` stays at 23.
- **Errors**: `USER_HAS_CONTROL` is no longer an error code.
- **Config**: `[browser]` (`executable`, `profile_dir`, `extra_args`,
  `allow_password_fields`) is no longer read.

## 2.6.0 - 2026-10-17

### Added

- **Handing the browser to the user.** `browser_handoff` gives the pcbridge
  browser to the user for what an agent should not or cannot do, such as a
  captcha, a two-factor code or a first sign-in: its window is shown
  without taking focus, and a notification gives the reason with a "Give it
  back to the agent" action. Until the user gives it back, opening pages,
  acting and hiding the window are refused with `USER_HAS_CONTROL`, in the
  same structured form as the desktop's `SCREEN_LOCKED`, while reading
  still works so the agent can wait; an agent cannot take it back itself.
  The user gives it back, or takes it over unasked, from the notification,
  the GNOME panel menu, the terminal UI's browser button or `pcbridge
  browser pause|resume`. Away from the machine, the hand-over also returns
  a link to a page behind the tunnel that shows the browser's tab live
  (CDP screencast) and sends taps, typed text and keys to it; the link is
  bound to that one hand-over and ends with it, after 30 minutes or with a
  daemon restart. The notification closes when the browser is given back,
  from wherever that happens, and when its daemon stops. Proved with a
  two-factor sign-in over HTTP against a throwaway daemon and through a
  real browser at phone size; not yet from a real phone through Funnel.
- **Showing and hiding the browser window.** The pcbridge browser starts
  hidden and keeps working hidden: pages load, actions land and browser
  screenshots are taken. `browser_visibility`, `pcbridge browser show|hide`
  and a button in the terminal UI's top bar put it on screen without taking
  the keyboard focus unless asked. The window is found by the process id of
  the browser pcbridge started, never by name, and nothing is sent as
  input, so no desktop grant is needed. On GNOME the extension minimizes it
  (GNOME offers no way to take another program's window off the task list,
  so it stays there as "pcbridge-browser"; this needs the new extension,
  which loads after the next log-in), on KDE Plasma a KWin script also takes
  it off the task bar and the window switcher, and on Hyprland it waits on
  the special workspace `special:pcbridge`. Measured on all three: a
  starting browser was never seen or focused and the user's window kept
  the focus.
- **Browser tools.** `browser_tabs`, `browser_read`, `browser_screenshot`,
  `browser_navigate` and `browser_act` drive a Chrome, Brave or Chromium
  that pcbridge starts on its own profile (`[browser] executable`, `auto`
  by default: Chrome, then Brave, then Chromium). A page is read as an
  outline of headings, text, links, form fields with their values, tables
  and same-origin frames, in which every element an agent can act on has a
  ref; an action names the ref and its answer is the page as it is
  afterwards, so the result is checked against fresh state, and a ref from
  a page that has since changed is refused. The user signs in to a site or
  a router panel once in that browser and the sign-in stays. The everyday
  profile is never attached to: Chrome 155 ignores the debugging flags on
  it, and its `chrome://inspect` switch asks in a dialog for every
  connection (measured). The browser speaks CDP over a pipe held by a
  small keeper process, so it opens no network port and outlives a daemon
  restart. The tools are not desktop tools: they need no `desktop_unlock`,
  work with `[desktop] enabled = false`, after `desktop_lock` and after the
  grant expires, and cannot type into another window. Password values are
  never shown, typing into a password field is refused unless `[browser]
  allow_password_fields = true`, only http and https pages open, and the
  audit log records the action, tab, ref and host, never typed text, page
  content or the rest of the address. `remote_profile = "readonly"` offers
  the three reading tools only. `pcbridge browser status|stop` shows and
  closes it; `pcbridge stop` closes it too unless `--keep-jobs`. Proved
  against a throwaway daemon over HTTP
  with OAuth on a fake router panel (sign-in, a status table inside an
  iframe, a settings form saved and confirmed by the server) and by reading
  the real router's sign-in page; a signed-in third-party site is not yet
  checked.

- **Download and upload links for large files.** `fs_download_link` and
  `fs_upload_link` return a one-time link through the tunnel that the user
  opens on the phone, so a PDF, a photo or a video goes between the phone's
  browser and this machine without passing through the model. The download
  page shows the file's name, size and SHA-256 and a Download button; the
  upload page takes one file, stores it exactly at the path the link names
  (atomically, never replacing an existing file unless the link says
  `overwrite`, optionally only with an expected SHA-256), and shows the
  stored SHA-256 next to the one the phone's browser computed. A link works
  for one complete transfer, which must start within `[files]
  link_ttl_seconds` (5 minutes); a transfer cut off by the network can be
  retried, the page and link previews do not use it up, and a used,
  expired or unknown link gets the same 404. Uploads are limited to
  `[files] upload_max_mb` (512) and downloads to `download_max_mb` (2048).
  The token is the authorization (256 bits, in memory only); OAuth and its
  shims are unchanged. A link can be made only when `[tools]
  remote_profile` offers the tool, so `readonly` gets download links and
  never upload links. Every link is audited with what was done (path,
  bytes, SHA-256) and never the token or the content, and the access log
  in the journal no longer shows the token. Measured against a throwaway daemon over HTTP and through
  Funnel's public relay, with curl and with a real Chrome posing as an
  Android phone: 50 MB each way with matching SHA-256 (in Chrome 104 s
  down, 144 s up, the upload page confirming the hash itself), and a second
  use and an expired link answered 404. Not yet from a physical phone. See [security.md](docs/security.md#file-links).
- **Binary files both ways: base64 chunks checked by SHA-256, images as
  pictures.** `fs_read` with `encoding="base64"` returns the exact bytes of
  any file (a PDF, a picture, an archive, a non-UTF-8 text) in chunks of up
  to 15,000 bytes (20,000 base64 characters, also the default), each with
  its own SHA-256 next to the whole file's and a cursor for the next; a
  file that changes mid-download refuses the old cursor. `fs_write` takes
  `content_base64`, for one call or for chunks with `offset`. Every chunk
  carries `chunk_sha256` and is refused, with nothing staged, when it does
  not match. Chunks collect in a staging file next to the target, and the
  file is replaced, keeping its mode, only when the `final_sha256` sent
  with the last chunk matches; a chunk out of order changes nothing. Each
  staged chunk is audited. An image (PNG, JPEG, GIF, WebP) read in the
  default mode comes back as MCP image content, as it is when it is at most
  1568 px on its longer edge and 3.5 MB, otherwise scaled to 1568 px (the
  file is unchanged, and the reply says so). Other binary files refused in
  the default mode say how many base64 calls their bytes take. Measured
  through claude.ai (2026-10-17): a 36 KB PNG went down and back up in one
  chunk each way with matching hashes, and pictures arrived as images. A
  60,000-character chunk went over claude.ai's limit for one tool result;
  at 20,000 characters the model copied five chunks but changed one
  character in the fifth, and the client cut the sixth upload off mid-chunk
  after part of it had arrived. The per-chunk hash and the 20,000-character
  cap were added for those two failures. Passing bytes through the model
  suits files of a few tens of kilobytes; larger ones go through the
  download and upload links above.
- **`fs_edit`: change part of a file without resending it.** An exact text
  replacement: `old_text` must match once, or every match is changed with
  `replace_all`. `edits` applies up to 50 replacements in order and writes
  them together, or not at all. A missing match changes nothing and, when
  the text is there with other indentation, says near which line; an
  ambiguous one names the lines it matches. The file's line endings (LF or
  CRLF) and its BOM are kept, so a model that sends `\n` neither misses a
  CRLF file's text nor mixes its endings. `expected_sha256` (from
  `fs_read`) makes a change someone else made since the read a conflict;
  `dry_run` shows the diff and writes nothing. The reply is a unified diff,
  trimmed to 4,000 characters, and the new SHA-256. Measured over HTTP with
  OAuth against a throwaway daemon: a multiline Turkish/emoji edit in the
  middle of a 6 MB file left every byte before and after it unchanged, and
  a stale hash was refused by both `fs_edit` and `fs_write`.
- **One install script that finds everything itself.** `install.sh` is now
  the recommended way to install, and from this release on it is a
  release asset: `curl -fsSL .../releases/latest/download/install.sh | sh`.
  The install docs also give the path that downloads it, checks it against
  the release's `sha256sums.txt` and runs it. Run from a release, the
  script refuses root, downloads the wheel, checks its sha256 (and that of
  `constraints.txt`, which the release now ships), and installs it into
  `~/.local/share/pcbridge/venv`. It then hands over to `pcbridge setup`.
  `--wheel FILE` installs a wheel from disk instead, `--version` picks a
  release, and `--uninstall` removes pcbridge and its venv. From a git
  checkout it keeps doing what it did before. The detection lives in
  Python, in one place. It finds the CPU architecture, the distribution and
  its family (so Pardus counts as Debian), the package manager, the
  session type, and the desktop with its version. Over SSH it reads the
  user's graphical session through `loginctl`. `pcbridge setup` now starts
  with a plan: a "Found:" line, what will work and what will not, the
  system packages, and the tool profile. A single confirmation covers the
  whole plan (`--yes` skips it), and every sudo command is printed before
  it runs. System packages are installed only for the capabilities that
  will work, so an unsupported desktop gets no clipboard, AT-SPI or OCR
  packages. On such a desktop `[tools] profile` becomes `core`, unless the
  user chose a profile; setup only changes a value it set itself. The run
  ends with a summary of what works, what does not and why. Running it
  again updates and repairs. The packaged native helper is skipped when
  the system's glibc is older than the newest glibc symbol the binary
  links against (2.39 for the release helper), and the Python paths are
  used instead. When `~/.local/bin` is not on `PATH`, setup says so.
  Measured from a clean VM with one command: Arch Linux with Plasma 6.7.5
  installed three packages and kept the `full` profile; Debian 12 with
  Cinnamon on X11 got the `core` profile, a uv-managed Python and only the
  packages its tools use.
- **Python: offer the fix, do not just fail.** With a system Python older
  than 3.12, the install script offers three choices. The default, which
  `--yes` also picks, is a Python for pcbridge only, downloaded with a
  pinned, checksummed uv into `~/.local/share/pcbridge/`, with no root
  needed. The second is the distribution's own command: the deadsnakes PPA
  on Ubuntu 22.04 and its derivatives, `python3.13` on Fedora; Debian 12
  and Pardus 23 have no official package, and the script says so. The
  third is to quit. The script never repoints the system `python3`.
- **Optional components as a checklist.** Where desktop control is
  supported, setup offers optional parts in one list. The first is OCR for
  `find_text` / `wait_for_text`: tesseract with English and the locale's
  language, so `LANG=tr_TR.UTF-8` ticks Turkish. The package names for
  Debian, Arch and Fedora are in `distro.py`. With a non-English language,
  `[desktop] ocr_languages` becomes `eng+tur` if it was still the default.
  `pcbridge doctor --fix` offers missing packages and components again.
  It asks on a terminal and prints the command otherwise. Where desktop
  control is supported and `evdev` is missing, setup also installs the
  desktop extras. `evdev` has no wheels and is built from source, so the
  plan includes the compiler packages it needs.

- **List and revoke remote clients.** Until now there was no way to see
  which remote apps held tokens or to cut one off, short of deleting the
  OAuth database. `pcbridge remote clients` lists the apps that connected
  through the tunnel by name (ChatGPT, Gemini and so on), how many of their
  registrations still hold a token and when the tokens expire. `--all`
  adds names whose tokens have all expired, `--ids` shows each
  registration, and `--json` is for scripts. `pcbridge remote revoke NAME`
  deletes every registration of that app together with its access tokens,
  refresh tokens and pending authorizations, and `--all` does the same for
  every app. The next call from a revoked app fails with 401, its refresh
  token stops working, and it has to connect again with the password. No
  restart is needed, and it works while the daemon is stopped. The terminal
  UI has a new **Remote** tab with a Revoke button per app and Revoke all;
  Commands moved from key `5` to `6`. A new password does not end the
  sessions remote apps already have, because refresh tokens do not depend
  on it (measured). So `pcbridge set auth.password` now offers to revoke
  every remote client, or does it at once with `--revoke-remote`, and
  saving a password in the terminal UI asks the same question. Revocations
  are written to the audit log, never with a token.
- **A separate tool profile for remote clients.** `[tools] profile` was
  global, so a phone connected through Funnel saw `shell_run` and the
  desktop tools exactly like a local Claude Code. The new
  `[tools] remote_profile` sets the profile for every client that comes
  over HTTP, the static token included, while local clients on the socket
  keep `profile`. The default, `same`, follows `profile`, so nothing
  changes until it is set. A tool outside the remote profile is left out
  of `tools/list`, and a call to it by name is refused with a plain error
  and an audit record. Hiding alone was measured not to be enough. A new
  `readonly` profile, valid for both settings, offers only the tools that
  change nothing: job status and output, file reads, tmux capture, system
  status, `system_capabilities` and `screen_info` (16 with this release's
  browser reads and download links). `pcbridge tools`
  shows what remote clients get when the two profiles differ.
- **Keep the machine awake while jobs run.** With `[power] keep_awake`
  on, the daemon holds a sleep inhibitor while at least one job is running
  and releases it when the last job ends. This stops idle suspend from
  freezing a long `agent_run` or `shell_run_background` job and cutting off
  the remote endpoint. The setting is off by default. The terminal UI
  settings, `pcbridge keep-awake on|off` and `pcbridge set` change it, and
  the running daemon applies the change within seconds without a restart.
  The inhibitor is the one each desktop honors: a gnome-session suspend
  inhibitor on GNOME, PowerDevil through `kde-inhibit` on Plasma, and a
  logind idle inhibitor on Hyprland and other sessions. The screen still
  locks on GNOME and Plasma, and a suspend chosen on purpose still works.
  On Hyprland, hypridle skips its lock rule while the inhibitor is held,
  unless that rule sets `ignore_inhibit`. The inhibitor ends with the
  daemon, even when the daemon is killed. `pcbridge status`, `pcbridge
  doctor` and the Overview show what is held and why. They also show when
  logind refuses the inhibitor, which happens when polkit is missing. This
  was measured in the Arch VMs on GNOME 50, Plasma 6.7.5 and Hyprland
  0.56.2 with real suspends. It was not tested on physical Plasma or
  Hyprland hardware.

### Changed

- **`fs_write` writes atomically and can refuse a stale overwrite.** An
  overwrite goes to a temporary file next to the target and replaces it in
  one step, keeping the file's mode, so a reader never sees half a file.
  `expected_sha256` writes only if the file still has the hash that was
  read, checked again just before the replace; `create_only` writes only a
  file that does not exist yet. The reply now gives the file's SHA-256.
- **`fs_read` reads in pages, from the beginning.** It used to return only
  the last `max_chars` characters, so the start and middle of a large file
  could be reached only through `shell_run`. A page now starts at the
  beginning, at `start_line` (negative counts from the end, so
  `start_line=-200` is the last 200 lines of a log) or at the `cursor` the
  previous page returned. It ends on a line boundary, unless a single line
  is longer than the page, and says which lines it covers out of how many,
  the file's size and SHA-256, and either "End of file." or the cursor for
  the next page. A cursor is refused when the file changed in between, so
  pages never skip or repeat content. `max_lines` stops a page early,
  `line_numbers` prefixes each line with its number, and `paths` reads up
  to 20 files in one call with `max_chars` split evenly between them. The
  Markdown fence around a page grows longer than any run of backticks in
  it. Measured over HTTP with OAuth against a throwaway daemon: a
  163,000-character file with long multibyte lines came back exactly, in
  order, from the cursors of 60,000-character pages.
- **The remote password and the tokens are stored only as hashes.** A
  leaked `config.toml`, backup or `oauth.db` no longer gives anything away.
  `[auth] password` is stored as an scrypt hash and `[auth] static_token` as
  SHA-256. Every access token, refresh token and authorization code in
  `oauth.db` is keyed by its SHA-256 digest. When the daemon starts it
  hashes a plaintext password or token in the config file, and converts an
  older database in place, then vacuums it. Apps that are already connected
  keep working. `pcbridge set` and the terminal UI write only hashes, and
  config backups get the same hashes. `pcbridge set auth.static_token
  --generate` and the Settings tab show a new token once, since it can no
  longer be read back. `pcbridge doctor` reports a file that still holds a
  plaintext secret (`--fix` hashes it) and names older copies that do, such
  as backups made before this change. PCBRIDGE_PASSWORD and
  PCBRIDGE_STATIC_TOKEN in the environment are used as they are and never
  written. To run `tests/test_e2e.py` against the installed daemon, take the
  password and token from a password manager: they cannot be read from the
  file any more.
- **No password until remote access is wanted.** Setup no longer generates
  a password or a static token that nobody saw: local clients on the socket
  use neither. Without a password, remote access is off. The consent page
  refuses every app and says how to turn remote access on, and `pcbridge
  remote start` does not open the tunnel. `pcbridge doctor` and the Remote
  tab say so too. An existing password keeps working.
- **Choose or generate the remote password, shown once.** The first
  `pcbridge remote start`, the Remote tab's **Turn on remote access**, the
  last step of `pcbridge setup` and `pcbridge set auth.password` all ask
  the same question. Press Enter for a generated passphrase, six words from
  the EFF Large Wordlist (about 77 bits, bundled under CC BY 3.0 US), or
  type your own twice. A generated one is shown once, next to the remote
  address, and stays until the user confirms it is saved; it can be copied
  to the clipboard. `pcbridge set auth.password --generate` makes a
  passphrase as well. The consent page reads the password from the file
  when it changes, so a new password works at once, without a daemon
  restart.
- **Creating or replacing the remote password needs the login password.**
  Every path asks for the user's own login password first and checks it
  through PAM's `login` service, not sudo: the Remote tab, `pcbridge remote
  start`, setup, and `pcbridge set auth.password` with `--generate`. A user
  without sudo rights can manage their own remote access, and neither
  `NOPASSWD` nor sudo's cached ticket skips the question. Without a
  terminal, the login password is the first line of stdin, and with
  `--stdin` the new password is the second. The Settings tab sends
  `auth.password` to the Remote tab, so that check has no way around it.

### Fixed

- **Setup restarts a daemon that runs older code with the same version.**
  Setup compared only version strings, and unreleased builds keep the last
  release's, so installing a wheel built from a newer commit printed
  "daemon already running this version", skipped the restart, and its
  readiness check then failed against the old process ("37 (expected
  38)"). The daemon now takes a fingerprint of its package's files at
  startup (contents, not modification times, so reinstalling identical
  code still needs no restart) and reports it in the socket handshake;
  setup restarts the daemon, when idle, unless both the version and the
  fingerprint match. The version stamp an install writes now carries the
  same fingerprint instead of a timestamp, so the daemon no longer restarts
  itself a few seconds after a reinstall of the code it already runs.
- **The consent page's refusals answered 500.** The page for an expired or
  unknown request, and the lockout after too many wrong passwords, were
  built from a template whose CSS braces broke `str.format`. They came back
  as an empty 500 response. The lockout still held, but nobody could read
  why. They now show their message, with 400, 403 or 429.
- **The Remote tab said "the config does not load" until Refresh.** It
  mounted and read the remote clients before the terminal UI had loaded
  the config. It now reads again whenever the config is loaded.

- **`fs_read` refuses binary files.** It used to decode with
  `errors="replace"`, so a PDF, an image or an executable came back as
  corrupted text full of replacement characters, with no error. A file that
  contains NUL bytes, starts with a known binary signature (PDF, PNG, JPEG,
  GIF, WebP, ZIP, gzip, ELF, SQLite) or is not valid UTF-8 is now refused
  with a plain message that names the format and the size. The size in the
  reply now reads "bytes" instead of the Turkish "bayt". Binary transfer
  itself is under Added.
- **Setup and doctor over SSH and on unsupported desktops.** Setup used to
  read the desktop from its own environment, so over SSH it saw no desktop
  and skipped the GNOME extension and the Plasma entries. It now uses the
  detected session. `pcbridge doctor` no longer suggests clipboard, AT-SPI
  or OCR packages on a desktop where desktop control cannot work; it says
  why in one line. It also no longer runs `plasmashell --version`, which
  crashes without a display; Plasma's version comes from its session file.
  The readiness checks of setup and doctor expect the tool count of the
  configured profile instead of a fixed 37, so a `core` install no longer
  fails them.
- **English truncation marker.** Trimmed tool output (`fs_read`, job logs,
  shell output and the other tools that keep the tail) now starts with
  `…(truncated)…` instead of the Turkish `…(kirpildi)…`.

### API

- **Tools**: 47, up from 37. New: `fs_edit`, `fs_download_link`,
  `fs_upload_link`, and seven browser tools (`browser_tabs`,
  `browser_read`, `browser_screenshot`, `browser_navigate`, `browser_act`,
  `browser_visibility`, `browser_handoff`). The `core` profile offers 31,
  `readonly` 16 (it gains `browser_tabs`, `browser_read`,
  `browser_screenshot` and `fs_download_link`), and `desktop` stays at 23.
  `fs_read` reads from the beginning instead of the end and gains
  `start_line`, `cursor`, `max_lines`, `line_numbers`, `paths` and
  `encoding`; `path` is optional when `paths` is given. It refuses binary
  and non-UTF-8 files in its default mode, returns images as pictures, and
  with `encoding="base64"` returns any file's bytes; it declares no output
  schema, since it can return image content. Its `max_chars` defaults to
  8,000 for text and 20,000 for base64, which is also base64's maximum.
  `fs_write` gains `expected_sha256`, `create_only`, `content_base64`,
  `offset`, `chunk_sha256` (required with `offset`) and `final_sha256`,
  `content` becomes optional, and the reply gives the SHA-256 it wrote.
- **Config file**: new `[power] keep_awake`, `[tools] remote_profile`,
  `[files] link_ttl_seconds`, `upload_max_mb` and `download_max_mb`, and
  `[browser] executable`, `profile_dir`, `extra_args`,
  `allow_password_fields` and `remote_profile`; a file without them keeps
  the old behavior. `[auth] password` is empty by default. On its first
  start this version replaces a plaintext `[auth] password` and
  `static_token`, and the tokens in `oauth.db`, with hashes. An older
  pcbridge cannot use the hashes, so going back to 2.5.0 needs a new
  password and static token and makes every remote client connect again.
- **CLI**: new `pcbridge keep-awake [on|off]`, `pcbridge remote clients`
  and `revoke`, and `pcbridge browser status|show|hide|pause|resume|stop`.
  `status.json` and `pcbridge status --json` gain a `keep_awake` object.

## 2.5.0 - 2026-09-30

### Added

- **Hyprland 0.56.2 on Wayland.** Desktop tools now use a selected
  compositor session for runtime bindings, monitors, windows, native input,
  accessibility and image-copy screenshots. Relative pointer input under
  Wayland pointer lock and touch through the native frame were checked in
  the VM. The white grant frame requires fresh presentation on current
  outputs. Missing lock, idle, or frame evidence refuses desktop actions.
  Two-output Arch VM acceptance passed; physical Hyprland hardware remains
  untested.
- **Hyprland capture and input across changing layouts.** Normal MCP shots
  and coordinates were checked with fractional rotation, negative origins,
  vertical placement, swapped identical outputs, simulated output removal,
  and mirroring. Old shots from changed outputs are refused. A fresh source
  shot works while a VM output mirrors it; physical connectors are untested.

### Fixed

- **Desktop batch focus safety.** Keyboard actions now recheck focus after
  waits and shared rate limits, so a batch stops when another window takes
  focus before the next key. Canceled sequences release held input before
  another writer takes the execution lock.
- **Clipboard restoration.** Native paste no longer overwrites a different
  clipboard value that another application set during typing. The check is
  content-based; identical replacements and changes after the re-read can
  still race restoration.
- **Accessibility and reporting.** GTK button roles now match between Python
  and native AT-SPI readers. Hyprland reports compositor context and grant
  closure without suggesting GNOME-only panel or sharing controls.

### API

- **Tools**: unchanged, 37.
- **Config file**: unchanged.

## 2.4.2 - 2026-09-27

### Fixed

- **Pi connection with pi-mcp-adapter 3.x.** Pi's adapter now reads
  `mcp-adapter.json`, while pcbridge still wrote `mcp.json`, leaving the
  connection unavailable and causing Pi's legacy-config warning. Connections
  now uses the installed adapter's config path, migrates only pcbridge's old
  entry when needed, and keeps support for adapter 2.x.

### API

- **Tools**: unchanged, 37.
- **Config file**: unchanged.

## 2.4.1 - 2026-09-24

### Added

- **Control the GNOME panel icon from the terminal UI.** Settings now has a
  Panel icon section with choices to show it all the time or hide it while
  desktop control is closed. The choice takes effect immediately and persists
  across logins; it uses the extension's existing setting, so it stays in sync
  with the MCP tool and adds nothing to `config.toml`. An open grant still shows the
  icon in either mode. On KDE Plasma, Settings explains that there is no
  pcbridge panel icon to change.

### Fixed

- **oh-my-pi, tried on a real installation (18.3.0).** Connecting,
  switching off and switching on work as released. What did not: oh-my-pi
  can also start the pcbridge entry of Claude Code's, Codex's or OpenCode's
  config once that source is switched on in its settings, and then
  `pcbridge clients` said "not connected" and `pcbridge disconnect
  oh-my-pi` changed nothing. It now shows oh-my-pi as connected through
  that client and switches it off with oh-my-pi's `disabledServers` list.
  Its `enabledServers` list, which overrides `enabled: false`, is read and
  cleared on disconnect, and `PI_CODING_AGENT_DIR` / `PI_CONFIG_DIR` move
  the file as they move oh-my-pi's own directory.

### API

- **Tools**: unchanged, 37.
- **Config file**: unchanged; the icon choice belongs to the GNOME extension.

## 2.4.0 - 2026-09-24

### Added

- **Connect and disconnect every local MCP client.** pcbridge can register
  itself with eight agents and apps on the machine, and take itself out
  again: Claude Code, Codex and Claude Desktop as before, and now
  Antigravity CLI, Hermes Agent, OpenCode, Pi (through the
  `pi-mcp-adapter` extension) and oh-my-pi. `pcbridge clients` lists each
  with its state (connected, outdated, switched off, not connected, not
  installed); `pcbridge connect NAME...` and `pcbridge disconnect NAME...`
  switch them; the terminal UI has a **Connections** tab with a switch per
  client and **Update** for an entry that runs an older command.
- Where a client has its own command for this (`claude mcp`, `agy mcp`,
  `hermes mcp`), it is used; otherwise only pcbridge's entry in the
  client's config file is edited. Every file a change touches is backed up
  first, with a `ROLLBACK.md`.
- Disconnecting switches the entry off where the client supports that
  (Codex, Antigravity, OpenCode, Pi, oh-my-pi), so settings kept with it,
  such as Codex's per-tool approvals, survive; Claude Code, Claude Desktop
  and Hermes have no such switch, and there the entry is removed.

### Changed

- `pcbridge setup` and a bare `pcbridge connect` still register only
  Claude Code, Codex and Claude Desktop; the other clients are connected
  on request. `pcbridge doctor` now reports them too, and warns about an
  enabled entry that runs an old command. `pcbridge uninstall` removes
  pcbridge from all eight.
- PyYAML is a declared dependency (it was a transitive one), to read
  Hermes Agent's `config.yaml`.

### Fixed

- `pcbridge ... | head` no longer prints a BrokenPipeError traceback; the
  command ends quietly with exit 141.

### API

- **Tools**: unchanged, 37.
- **Command line**: `clients` and `disconnect` are new; `connect` takes
  client names (`--client` still works) and knows the five new clients.
- **Config file**: unchanged.

## 2.3.0 - 2026-09-24

### Added

- **A terminal UI.** `pcbridge` alone in a terminal (or `pcbridge ui`)
  opens it, in the terminal's own colors and with mouse support. A bar on
  every tab shows the daemon and the desktop grant with its countdown, and
  one button (or `l`) locks or unlocks it. Settings edits every setting
  with the widget its type needs; Tools lists all 37 tools, marks what the
  profile offers and searches them by name or description as you type.
  Piped or scripted, `pcbridge` alone still prints the help.
- **Every setting from the command line**: `pcbridge settings`, `get`,
  `set`, `reset`. A save is checked with the daemon's own loader, backs up
  the old file and writes atomically; comments and untouched lines stay.
  The password and the static token are never printed and never taken
  from argv (`set` prompts, reads `--stdin` or `--generate`s them).
- **`pcbridge tools`** lists and searches the MCP tools, and shows one
  tool's parameters. **`pcbridge restart`** restarts the daemon to apply
  settings, only when no job is running and the grant is closed.
  **`pcbridge list`** prints every command by group.

### Changed

- New dependencies, both pure Python and inside the shipped venv: Textual
  (the UI) and tomlkit (editing TOML without losing comments).

### API

- **Tools**: unchanged, 37 (`core` offers 21, `desktop` 23).
- **Command line**: `list`, `settings`, `get`, `set`, `reset`, `tools`,
  `restart` and `ui` are new; `pcbridge` alone in a terminal opens the UI,
  and without a terminal it prints the help as before.
- **Config file**: no new setting; the format and `config_version = 2`
  are unchanged.

## 2.2.0 - 2026-09-23

### Added

- **`panel_icon`: hide the GNOME panel icon on request.** An agent can
  show or hide pcbridge's icon in the top bar when the user asks
  (`show`, `hide`, `status`). Hidden means hidden while desktop control is
  closed: the extension shows the icon for as long as a grant is open,
  whatever the setting, so hiding it cannot hide an agent's access. The
  setting is the extension's new `indicator-mode` key (`always`, the
  default, or `when-granted`), applies at once, and persists across logins.
  On KDE Plasma there is no panel icon, and the tool says so.

### API

- **Tools**: 37 (`panel_icon` is new; `core` offers 21, `desktop` 23).
- **GNOME extension**: the setting `indicator-mode` is new; the D-Bus
  interface is unchanged. An older extension ignores the setting, and the
  tool says it applies after the next login.

## 2.1.0 - 2026-09-23

pcbridge 2.1 runs on KDE Plasma 6 as well as GNOME, and on Arch Linux as
well as the Debian family. Everything was tested end to end in an Arch VM
with Plasma 6.7.5 and in headless GNOME 50.5 and 46.0 shells.

### Added

- **KDE Plasma 6 on Wayland.** The desktop tools work on Plasma with the
  same names, arguments and safety gate:
  - screen lock from `org.freedesktop.ScreenSaver`, which KWin owns;
  - idle time from `pcbridge-native idle-watch`, a Wayland
    `ext_idle_notifier_v1` watcher the daemon runs, because KWin keeps idle
    time off D-Bus;
  - the monitor table from `kscreen-doctor -j`, through the same resolver as
    Mutter's, pinned by a shared fixture in Python and Rust;
  - silent screenshots from KWin's `ScreenShot2` (7-12 ms a frame), granted
    by a `.desktop` entry to the native helper alone, and
    `monitor="window"` as a crop of the focused window;
  - windows raised and named by a one-shot KWin script (~90 ms), with
    KRunner as the search fallback;
  - Qt accessibility switched on for the grant, so `ui_dump` reads Kate,
    Konsole, Dolphin and System Settings, and restored when it ends;
  - the grant shown as a lasting notification with a "Lock now" button that
    runs the kill switch, and a `pcbridge-lock.desktop` entry a shortcut can
    be bound to.
- **Arch Linux package.** `packaging/arch/PKGBUILD` builds pcbridge from a
  checkout with the `.deb`'s layout (shared `packaging/stage.sh`), native
  helper included; CI builds, installs and tests it, and releases attach it.
- **Package hints per distribution.** `setup`, `doctor` and error messages
  name `pacman` packages on Arch and `apt` packages on the Debian family.
- **GNOME 50.** The extension declares 46 and 50, both verified.
- **Desktop detection.** `system_capabilities` reports the environment and
  the Plasma version next to GNOME Shell's; setup and doctor act per
  desktop.
- **CI**: an Arch package job, and a headless KWin smoke test.
- **`scripts/dev/arch-vm.sh`**: the Arch test VM (QEMU/KVM, cloud image,
  Plasma and GNOME) that this release was tested in.

### Fixed

- **A checkout named `~/pcbridge` stopped the daemon from starting** ("cannot
  import name '__version__'"): the service runs in the home directory, and
  Python put the checkout ahead of the installed package. The unit, the
  relay and the kill switch now run Python with `-P`.
- **`pcbridge setup` could start the old daemon** after moving leftover user
  units aside, because systemd was not reloaded; the `.deb` was affected too.
- **The native capture crashed with PipeWire 1.6** (SIGSEGV after the first
  frame): the stream disconnected itself inside its own callback. It now
  detaches outside any callback.
- **The extension's frame recursed without end with animations off** (a
  headless shell, or Reduce Animation), because `ease()` then completes at
  once. The frame now stands still instead. GNOME 46 was affected too.
- **`scripts/build-native.sh` did not find libclang on Arch.**

### Changed

- An unknown desktop is treated as GNOME: every check fails closed with
  GNOME's messages, as before.
- `ROADMAP.md` keeps only open, optional work.

### API

- **Tools**: the same 36 tools and schemas. `system_capabilities` adds
  `platform.environment` (`gnome`, `kde` or null) and `platform.plasma`, and
  names the KWin backends (`linux.kwin.screenshot2`, `linux.kwin-script`,
  `linux.freedesktop-screen-saver`).
- **Configuration**: no new keys.
- **Native helper protocol**: 1.0, additive only. `display_id` may carry the
  `kwin:` scheme; an id whose scheme is not the running compositor's is
  refused. `capture.session_open` may answer `not_needed`. The binary gains
  an `idle-watch` mode outside the protocol.
- **Install kind**: a package install is `deb` or `pacman`; existing stamps
  keep `deb`.

## 2.0.0 - 2026-09-23

pcbridge 2.0 turns a personal setup into an installable product: one
resident daemon that every client reaches without manual steps, English
messages throughout, any monitor layout, and packaging with CI.

### Fixed

- **Monitor tables under Mutter's physical layout mode.** GNOME uses the
  physical layout mode unless fractional scaling is enabled; positions and
  sizes are then framebuffer pixels. The resolver divided them by the scale
  regardless, so a 4K monitor at scale 2 was reported as 1920x1080 next to a
  neighbor at x=3840, with a phantom gap between them, a wrong pointer axis
  and misplaced clicks. Python and Rust now read `layout-mode`.
- **The xrandr fallback** did not normalize the canvas origin like the
  Mutter path, so the two paths described different canvases.
- **Configuration errors and an unwritable state directory** ended in a
  Python traceback, and the service restarted every second until systemd's
  start limit. They now print one line saying what to fix and exit with
  code 78, which the unit does not restart.
- **A job could start without a record.** The process started before its
  record was written, so a full disk left a job that no tool could list or
  stop. The record is now proven writable first, and a failed write stops the
  process.
- **A crashed native helper stayed in the process registry** until the next
  call, so diagnostics could show a helper that no longer existed.
- **The daemon died on SIGTERM without cleanup**: held input was not
  released by the daemon, the socket file stayed and the status file kept
  saying "running". SIGTERM now shuts down cleanly (bounded by
  `TimeoutStopSec=15`).
- **An install restarted the daemon twice.** `setup` wrote the version stamp
  after restarting the daemon, which then saw a newer install and restarted
  again.
- **A late answer to a cancelled request terminated the stdio server**
  (an assertion in the MCP SDK's `RequestResponder.respond`); such answers
  are now dropped.
- **The client's broken environment reached tools**: Claude Code's
  `CLAUDE_*` variables leaked into agent jobs, and Codex's literal
  `$DBUS_SESSION_BUS_ADDRESS` broke the desktop tools. Tools now run in the
  daemon's environment plus an allow-list from the client.
- **Five tools carried no MCP hints**, so clients assumed the spec defaults
  (destructive, open world); several read-only tools were not marked
  read-only.
- **`[tools] profile` was accepted but never read.**
- **`pcb-do --dry-run` required a config file** although it only parses.
- **Missing dependencies were reported as a bare error code**; the
  capability report now names the package to install.
- **An unsupported session (X11, a non-GNOME desktop) was reported as an
  unreadable screen lock**; it is now named.
- **The non-live test suites depended on the machine they ran on** (the
  GNOME session, the monitors and the real config, including its grant), so
  they could not run in CI and a grant opened during a run could let a test
  act for real.

### Added

- **A resident daemon** (`pcbridge serve`) behind a systemd user socket
  (`$XDG_RUNTIME_DIR/pcbridge/mcp.sock`, mode 0600), serving local sessions
  and HTTP from one process. A new client reaches the tool list in 22-47 ms
  instead of ~700 ms; with the daemon stopped, socket activation starts it
  in ~0.7 s.
- **`pcbridge stdio`**, a standard-library relay for local clients. On a
  daemon failure it returns retryable errors for requests in flight,
  reconnects and replays `initialize`; without a daemon it runs the server
  in-process and reports the degraded mode.
- **Jobs in their own systemd scopes**, so a daemon crash or an update
  restart does not kill them; `pcbridge stop` still ends them.
- **Updates without interruption**: the daemon restarts into a new install
  only when no job, grant or call is active.
- **The `pcbridge` command**: `setup`, `connect`, `doctor` (`--json`,
  `--fix`), `status`, `lock`, `unlock`, `stop`, `remote`, `logs`, `report`
  (redacted), `update`, `uninstall`. Every change `setup` makes is backed up
  with a `ROLLBACK.md`.
- **Packaging**: a wheel that carries the native helper, a user-level
  installer, and a `.deb` per distribution release built with `dpkg-deb`.
- **CI**: Python 3.12, 3.13 and 3.14 suites, the extension's gjs tests, a
  headless GNOME Shell smoke test, container installs on Ubuntu 24.04,
  Debian 13 and Ubuntu 26.04, and draft releases from tags.
- **A panel indicator** in the GNOME extension: daemon up or down, the grant
  and its time left, running jobs, remote access, and "Lock desktop control
  now". It reads `state_dir/status.json`, which the daemon writes on change.
  An optional kill-switch shortcut, off by default.
- **A D-Bus `Version` property** on the extension's interface, reported by
  `pcbridge doctor` for the running session.
- **Any monitor layout**: a 14-layout fixture matrix (single, 4K at scale 2
  in both layout modes, fractional scales, ultrawide, portrait 90/270,
  vertical stack, three mixed monitors, negative origin, gaps) resolved
  identically by Python and Rust, and verified in a headless GNOME Shell.
- **A pixel-area cap for scaled screenshots** (default 1536x864), so a
  16:10 or 4:3 monitor costs no more than 16:9, and a note when small text
  shrinks below half its size.
- **A platform report** in `system_capabilities`: GNOME Shell version,
  session type, and whether Mutter's ScreenCast and RemoteDesktop are
  present; an untested GNOME version is reported, not refused.
- **`[tools] profile`**: `full` (default), `core` or `desktop`.
- **Agent CLI discovery** beyond PATH (`~/.local/bin`, npm, bun, cargo,
  nvm), because a systemd daemon does not see a login shell's PATH.

### Changed

- **Every message a user or a model reads is English**: tool results,
  errors, suggested actions, the CLI, the installer, the extension, the
  shell scripts, `config.example.toml` and the computer-use skill. A contract
  test guards it. Error codes, categories, scopes, field names and
  configuration keys are unchanged.
- **Configuration moved to XDG locations** (`~/.config/pcbridge/config.toml`)
  with `config_version = 2`, migrated with a backup. A 1.x file loaded as is
  keeps its meaning.
- **The computer-use skill no longer hard-codes this machine's monitors.**
- **`MCP` tool hints are decided for every tool in one table** and a tool
  cannot be registered without them.
- **The systemd unit** no longer sets `PATH` or `DISPLAY` (both are derived)
  and does not restart on configuration errors.
- **Documentation** was rewritten as a small English set; the project's
  measurements live in `docs/dev/measured-facts.md`.

### Removed

- The per-client stdio server as the default path (still available as the
  fallback and through `PCBRIDGE_IN_PROCESS=1`).
- `add_client.py` and `capture.sh`, which served Gemini Spark only; Gemini
  Spark is no longer a target.
- The development journals (`WALKTHROUGH.md`, `PLAN.md`, `UYGULAMA.md`,
  `ADIMLAR.md`, `GOREV-kurallar.md`, `GELISTIRME.md`, `KURULUM.md`,
  `KULLANIM.md`, `KURALLAR.md`, `JARVIS.md`); their valid content moved to
  `docs/`, and git history keeps them.

### API

- **Entry points.** Clients register `pcbridge stdio`. The 1.x command
  `python -m pcbridge.server --stdio` still works and now relays to the
  daemon. `pcbridge serve` runs the daemon; `pcbridge-native` is unchanged
  as a binary name.
- **Tools.** The same 36 tools with the same names and input schemas. Their
  annotations now always carry all four hints. Output text is English;
  clients that matched Turkish text must match the stable
  `structuredContent.error` fields instead.
- **Error codes** (`ErrorCode`), categories and permission scopes are
  unchanged. Configuration errors exit with 78 (EX_CONFIG).
- **Configuration.** 1.x files load unchanged; `pcbridge setup` migrates
  them to version 2. New keys: `[desktop] screenshot_max_pixels`,
  `[tools] profile` (now read). Unknown keys warn instead of failing.
- **State files** keep their formats: the grant file (`desktop_unlock.json`),
  job records, the shot records and `pointer.json` are readable by 1.x and
  2.0 processes at the same time. `topology_id` gains a `,p` suffix only for
  a monitor whose pixel ratio differs from its scale, so ids at scale 1 are
  identical to 1.x.
- **Native helper protocol**: version 1.0, unchanged. `display.snapshot`
  adds a `pixel_ratio` field per monitor; older hosts ignore it.
- **GNOME extension**: the UUID is unchanged. `ActivateWindow` and
  `FocusedWindow` are byte-compatible; `Version` is new. A 1.x extension
  works with a 2.0 server and the reverse.

## 1.x (2026-07 to 2026-09)

pcbridge 1.x grew from an MCP server for Gemini Spark into a desktop
automation server for local coding agents on one machine: OAuth 2.1 for
remote access, background agent jobs, tmux, and desktop control through
uinput, silent Mutter ScreenCast capture and AT-SPI, with a safety gate
(grant, screen lock, idle guard, rate limit, audit log). Its last months
moved capture, input and accessibility into a Rust helper (`pcbridge-native`)
with parity gates against the Python paths, added relative pointer motion,
region capture, OCR and the GNOME extension's window activation. Each
client started its own server process.
