# Remaining tests

Live checks of the screen recording work (stages V1 to V5,
[docs/dev/screen-recording-plan.md](docs/dev/screen-recording-plan.md))
that have not run on the real GNOME desktop yet. 2.13.0 shipped the code
without them: every non-live suite was green and the VM checks were done,
but these runs need the maintainer's desktop and were postponed on
2026-12-13 to save usage limits.

When an item passes, record its numbers in
[docs/dev/measured-facts.md](docs/dev/measured-facts.md), update the
screen recording status in [ROADMAP.md](ROADMAP.md), and delete the item
here. Delete this file when it is empty.

## Before any of them

- **Ask the maintainer first.** Each run below captures the real screen,
  sends real input or opens the desktop grant ([CLAUDE.md](CLAUDE.md),
  *Testing on this desktop is dangerous*, rule 8). Say what runs, with
  which flags and for how long. One yes covers that run only.
- Rerun the non-live suites first ([CLAUDE.md](CLAUDE.md), *Commands*),
  so a live failure is not an old bug.
- Every check goes to a **throwaway daemon** with its own temporary config
  and state directory (`PCBRIDGE_CONFIG`, `PCBRIDGE_TEST_BASE`,
  `--http-url`), never port 8765. Run `test_e2e.py` only with
  `PCBRIDGE_TEST_NO_AGENT=1`.
- Stop a throwaway daemon **only by its exact PID**. Never run
  `pkill -f "pcbridge serve"`: it stopped the maintainer's daemon on
  2026-12-13.
- Real input goes into a fresh, empty `gnome-text-editor` window. Verify
  the focus first. If the maintainer is using the machine (Mutter
  IdleMonitor), warn and wait.
- Close the grant after each run (`desktop_lock`) and confirm it is
  closed.

## 1. The live suites on GNOME

Commands and flags: [docs/dev/contributing.md](docs/dev/contributing.md),
*Live tests*.

- `tests/test_desktop.py` with `PCBRIDGE_TEST_CAPTURE`, `INPUT`, `ATSPI`
  and `BATCH`.
- `tests/live` with `ATSPI` and `INPUT`.
- The Rust live tests `capture_record_live.rs` and `capture_buffer_live.rs`
  (in `rust/crates/pcbridge-native/tests/`), with `PCBRIDGE_TEST_CAPTURE=1`.
  The glow check in `capture_buffer_live.rs` also needs
  `PCBRIDGE_TEST_GLOW=1` and a grant that is already open.

Done when all of them pass on the committed code.

## 2. A 60-second recording on GNOME (skipped in V5)

V5 checked KDE, Hyprland and X11 in the VMs. The GNOME path on the final
code was not recorded against the real screen, because the desktop was in
use.

- Through a throwaway daemon, open the grant and run
  `screen_record(action="start", duration_s=60)`, with something moving on
  screen (`tests/live/motion_window.py`).
  `tests/live/check_recording.py` does this through a fresh MCP client
  and sends no input, but its docstring says VM only. Running it on this
  desktop is a decision for the maintainer.
- Check the recording's size, frames a second and frame count against the
  plan's numbers (measured facts, *Recordings against the real desktop*).
- Export it to MP4 with `screen_frames(mode="export")` (V4), and check the
  file with `ffprobe`: duration, frame count, codec.

## 3. A recording step around a real click (skipped in V3)

- In an empty `gnome-text-editor` window, run a `computer_batch` whose
  `record` step wraps a real click into the text area.
- Then read it with `screen_frames` and check that the frames show the
  change (the caret, the focus) and that `changes` reports it where the
  click landed.

## 4. A real display layout change during a recording (skipped in V3)

The code ends the history and a running recording on every
`MonitorsChanged` (`DISPLAY_CHANGED`). This has run in tests and in the
VMs, not against this machine's monitors.

- Save the current layout first (`screen_info`, and Mutter's
  `GetCurrentState`).
- Make the change **only in a temporary, self-reverting way**: Mutter
  `ApplyMonitorsConfig` with the temporary method (1), for example moving
  one monitor by 100 px. Never a persistent change.
- Check that the history and the recording ended with `DISPLAY_CHANGED`.
- Restore the saved layout at once and verify it with `screen_info`.
- If no safe, reversible way exists, run it in a nested or headless
  mutter with virtual monitors instead, and say so.

## 5. The two fixed TUI tests in CI

The timing-dependent logo test in `tests/contracts/test_tui_overview.py`
and `test_tui_jobs` (which failed across midnight) were fixed with a
frozen clock in 2.13.0. Locally the logo test passed 100 runs and 30 under
CPU load, and the jobs test passed 10 under load. Watch the next CI runs
(Python 3.13 and the deb ubuntu-24.04 job, where the logo test failed
before). If they stay green, delete this item.

## Optional

- Whether Codex, OpenCode and the other clients pass an embedded
  `video/mp4` resource on to their model was not checked (ROADMAP, *What
  was learned*, *MCP has no video*).

## The frame and the tray icon on KDE Plasma (after 2.13.0)

The frame, its end on a lock and the tray menu passed on one physical
Plasma 6.6.6 machine (measured facts, *KDE Plasma*). Still open:

- The frame with two monitors, with a fractional scale, after moving or
  unplugging a monitor, after locking and unlocking the screen, and on
  expiry; clicks at the screen's edges reach the window below.
- The tray icon after `plasmashell --replace`, its color while a job runs,
  and a real click opening the terminal UI. Hyprland with waybar, and Xfce.
- What the frame costs KWin while a grant is open.
