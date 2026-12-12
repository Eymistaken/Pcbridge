# Screen recording: the working plan

This plan lets an agent see recent screen history and recordings. It has
four parts: a rolling buffer, recordings the agent starts, frames with
timestamps for every model, and a video export for clients that pass video
on to a model. Removing Windows comes first. Decided with the maintainer on
2026-12-12.

When a step's commit lands, strike the step through here. Measurements go
into [measured-facts.md](measured-facts.md), not into this file.

## Why

Today an agent sees the screen one PNG at a time (`screen_capture`), so it
cannot see motion. It misses an animation that stutters, a transition that
flashes for 80 ms, and a hover state that appears and goes.

Models that take video natively are arriving, but pcbridge should not
depend on them. Frames with exact timestamps serve every model. A video
file serves the clients that pass video on to a model.

## Decisions (the maintainer, 2026-12-12)

- **Windows support is removed first, entirely.** Then the full-parity
  rule no longer applies, and recording needs no Windows path. Past
  CHANGELOG entries and the published releases stay as history.
- **A rolling buffer of the last 60 seconds.** It runs all the time while
  the desktop grant is open.
- **Explicit recordings that the agent starts.** A recording either runs
  for a fixed duration (`duration_s`) or runs until the agent stops it. In
  both cases it never lasts more than **30 minutes**. This is one tool with
  a duration parameter, not one tool per duration.
- **At most 2 GB per recording.** At the limit the recording stops by
  itself and says why.
- **Recordings are deleted with the screenshots.** They use the same
  `[desktop] shot_keep_hours` setting (24 hours by default) and the same
  sweep.
- **Frames for every model.** The agent can crop, take frames at chosen
  times or ranges, and get the frames where something changed. Every frame
  carries a timestamp in milliseconds.
- **No live streaming to a model (Gemini Live and the like).** MCP is
  pull-based: pcbridge cannot push a stream into Claude Code or Codex. The
  only way would be for pcbridge itself to stream the screen to a
  third-party API. That needs an API key, sends the screen off the machine
  without pause, and costs money. It also handles about one frame a
  second, too slow for animation. The local answer is the wait-for-change
  mode below.

The maintainer did not change the defaults proposed the same day. If the
maintainer changes one, update it here.

- **The buffer runs only while the grant is open.** A screen lock or a
  revoke stops it and drops what it held. Otherwise pcbridge would record
  the screen all day.
- **An explicit recording stops when the grant closes.** What it already
  recorded is kept.
- **Frame rates:** about 15 fps for the buffer, and up to 60 fps for
  explicit recordings. V0 confirms both or replaces them.
- **GNOME first.** KDE, Hyprland and X11 report "not supported yet" until
  V5.
- **No audio in the first version, and never the microphone.** System
  audio is a later, separate decision; MCP does have an audio content type.

## Facts this plan rests on

- **GNOME.** The Mutter ScreenCast session is open while the grant is.
  However, each `screen_capture` creates a PipeWire stream, takes one frame
  and disconnects ([capture.md](../native/capture.md#frames-and-png)).
  Continuous capture is listed there under "Deliberately not done". So the
  recording work is a continuous stream in the native helper.
- **Other desktops:**
  - KDE has no session: each frame is one KWin `ScreenShot2` call, 7-12 ms
    inside KWin.
  - Hyprland uses `ext_image_copy_capture_v1` with a fresh session per
    request. That session could stay open, and it reports damage.
  - X11 captures through `x11.rs`.
- **Timestamps.** Mutter gives no `SPA_META_Header` PTS, so the helper
  stamps each frame with a local monotonic clock when it arrives. That
  gives millisecond resolution; V0 measures how accurate it is.
- **MCP.** The pinned `mcp` 1.29.0 speaks protocol 2025-11-25. Its tool
  results carry text, images, audio and resources, but have no video type.
  So a video reaches a model only if the client passes on an embedded
  `video/mp4` resource or a link to one. pcbridge can offer both, but it
  cannot make a client use them.
- **This machine.** ffmpeg has libx264, NVENC (RTX 3060), QSV and VAAPI
  (UHD 750). The machine has 16 threads and 62 GB of RAM. Other machines
  may have none of these encoders, so the encoder is detected, never
  assumed.
- **Size.** A full-screen 1920x1080 PNG is about 420 KB. At 30 fps that is
  about 12 MB/s, which fills 2 GB in under three minutes.

## Design

### Capture and storage (native helper)

- **Continuous capture lives in the Rust helper.** Python sees indexes and
  finished files, never a raw stream of frames.
- **The rolling buffer is kept in memory**, capped in bytes as well as in
  seconds.
- **Change detection runs on every frame before it is encoded.** It compares
  blocks of a downscaled copy with the previous frame and records which
  boxes changed and by how much.
- **Each recording has an index stored next to it.** Per frame it holds the
  frame number, the time in ms since the recording started, the wall-clock
  time, the changed boxes and the amount of change.
- **V0 measurements decide the storage format.** The leaning is a video
  codec at high quality: a hardware encoder where one exists, x264
  otherwise. The index keeps each frame's real timestamp, so the frame rate
  can vary. Frames on disk would reach 2 GB within minutes, which is why a
  codec is preferred. The risk is that lossy compression can hide a jitter
  of one pixel, so V0 measures the quality settings on a test pattern.
- **Recordings go into `state_dir/recordings/` (mode 700).** They are swept
  with the shots, but a recording in progress is never swept. Two settings,
  a total cap and a free-space floor, make pcbridge refuse a new recording
  rather than fill the disk.

### Tools (40 to 42)

- **`screen_record`** has these actions:
  - `start`: takes `duration_s` up to 1800, or no duration for "until
    stopped" (with the 30-minute ceiling); a monitor or a region; fps;
    `wait`.
  - `stop`, `status` and `list`.
  - `clip`: freezes the last N seconds of the buffer into a recording.

  Every recording says why it stopped: the duration ran out, it reached
  2 GB, it hit the 30-minute ceiling, the grant closed or the screen locked,
  or the agent stopped it.

  The tool can be used in three ways:
  - **Start, then act** (the default; the call returns at once). The agent
    starts a 15-second recording, clicks or hovers, and the recording stops
    by itself. This is the main path for finding animation bugs.
  - **`wait=true`.** The call blocks until the recording ends, so for at
    most about 100 s because of the 110 s rule. It returns the motion
    timeline and a few key frames in the same call. This suits things that
    happen by themselves, such as a loading animation or a transition.
  - **A recording step in `computer_batch`**, as in "click, then record
    2 s". No model latency sits between the action and the recording. The
    rule that `batch.py` knows no devices still holds: the step goes in
    `ops`, and `batch` only orders it.
- **`screen_frames`** works on a recording or on the buffer. It offers:
  - frames at given times or within a range;
  - cropping;
  - a `changes` mode: the frames where something changed, within a frame
    budget;
  - a contact sheet: many frames in one image, with timestamps drawn on it;
  - a text-only motion timeline, the cheapest option;
  - a wait-for-change mode: return when a region starts or stops changing,
    within the 110 s rule;
  - `export`: an MP4 with a download link, built on the `fs_download_link`
    machinery. Behind an argument, it can also return the MP4 as an
    embedded `video/mp4` resource for clients that pass video on.
- **Frames from a recording are not click targets, because they show the
  past.** They get no `shot=` id that `mouse` or `ui_click` accepts; acting
  needs a fresh `screen_capture`. The reason is the 2026-08-03 accident, a
  click from a 69-second-old screenshot.
- **Regions and crops use the one coordinate space:** global canvas
  coordinates, with `monitor=` and `shot=` read only in
  `capture.to_global()`.
- **CLAUDE.md's desktop-tool rules apply in full:**
  - `output_schema=None`;
  - errors as `ToolResult(is_error=True)` with `structuredContent.error`;
  - `_guard()`;
  - `gate.audit(...)`, recording what was recorded, how long and how big,
    never the content;
  - all four `TOOL_HINTS`;
  - English docstrings that say when to use the tool.
- **New settings** go into `config.example.toml` with their comments, and
  `config.py` actually reads them:
  - the buffer's length and fps;
  - the fps limit for recordings;
  - the cap per recording (2 GB);
  - the duration ceiling (30 minutes);
  - the total cap and the free-space floor.

  Retention reuses `shot_keep_hours`.

## Stages

Every stage ends the same way:
- its commits are on `main`;
- every suite passes;
- `CHANGELOG.md` has its entries under `## Unreleased`;
- measured facts are updated.

Then the implementing session reports and waits (see the rules below).

- **R. Remove Windows.** Remove every Windows-only file and every Windows
  branch in shared code. That covers:
  - code: `install.ps1`, `pcbridge/cli/winsetup.py`, `conpty.py`,
    `winservice.py`, `oscompat/_windows.py`, `desktop/platforms/windows/`,
    `dispatch_windows.rs`, `platform/windows/`;
  - scripts and tests: `scripts/dev/windows*`, `tests/windows_portable.txt`
    and its test, `tests/live/windows/`;
  - CI and release: the Windows jobs, and the Windows lines of the release
    workflow, `scripts/release_notes.py` and `.github/release-install.md`;
  - documents: `docs/dev/windows-*.md` and the Windows parts of measured
    facts, ROADMAP, README, CLAUDE.md, AGENTS.md, `docs/`, the
    contributing guide and the porting guide.

  Linux behavior does not change. Decide each abstraction that existed
  only for Windows (`oscompat`, `localipc`, `supervisor`, `termhost`) by
  risk. Collapse it where that is simple, keep a thin Linux-only facade
  where collapsing would churn many callers, and say which choice was made
  in the report.

  Names that contain "window" in the sense of a desktop window are **not**
  Windows and stay: `hyprland_windows.py`, `test_window_*`,
  `windowcontrol.js`, `window_focus` and the rest.

  Add a CHANGELOG entry under `## Unreleased`, *Removed*, saying that
  2.12.0 was the last release with Windows support.

  Done when:
  - a `git grep` for Windows (`win32`, `msvc`, `conpty`, `install.ps1`,
    `winservice`, `windows-vm`, `Windows 11`) finds only past CHANGELOG
    entries and this plan;
  - no workflow has a Windows job;
  - every suite passes.
- **V0. Measure (GNOME, this desktop).** Measure a continuous PipeWire
  stream from the existing session:
  - frames per second on a static screen and on a busy one (does Mutter
    send frames only on damage?);
  - CPU and memory use, with one and with two monitors;
  - the cost and quality of each encoder (NVENC, VAAPI, x264, lossless
    against high quality), on a test pattern that moves by one pixel;
  - timestamp jitter, against a test window that changes color at a fixed
    interval;
  - bytes per minute during ordinary desktop work.

  Done when the numbers are in measured facts and the storage format and
  default frame rates are chosen there, with the reason.
- **V1. Continuous capture and the rolling buffer** in the helper (GNOME),
  with the change index. Grant, lock and revoke stop it fail-closed, the
  way they stop the session today. Tests use a fake source; live tests run
  behind `PCBRIDGE_TEST_CAPTURE=1`.
- **V2. Explicit recordings and `screen_record`:**
  - start, stop, status, list and clip, plus the wait mode;
  - the caps and the stop reasons;
  - the sweep, the settings, `doctor` and the audit.
- **V3. `screen_frames`:** extraction, cropping, the `changes` mode, the
  contact sheet, the timeline and the wait-for-change mode, plus the
  recording step in `computer_batch`.
- **V4. Export, and video for clients:**
  - the MP4 and its link;
  - the embedded resource, behind an argument;
  - documentation that a client has to pass the video on to its model.
- **V5. KDE, Hyprland and X11.** Test each in its VM as before
  (`scripts/dev/arch-vm.sh`, `scripts/dev/hyprland-vm.sh`), or give it a
  documented "not supported" in `system_capabilities`.

At each stage that changes them, update `docs/usage.md` (the tool catalog),
`docs/configuration.md`, `docs/security.md` (what a recording holds, where,
and for how long), [capture.md](../native/capture.md), and
`docs/architecture.md` if the helper's shape changes.

## Rules for the implementing session

- **Commit, but do not push, tag, bump the version or publish.** The
  managing session reviews each stage and pushes, and the maintainer
  decides releases. CHANGELOG entries go under `## Unreleased`.
- **Run every suite after every step, not only at the end of a stage.**
  Chain each commit to the suites with `&&`, never `;`.

  ```bash
  ./.venv/bin/python tests/test_models.py
  ./.venv/bin/python tests/test_desktop.py
  ./.venv/bin/python tests/test_test_safety.py
  ./.venv/bin/python -m unittest discover -s tests/contracts -t .
  ./.venv/bin/python -m unittest discover -s tests/integration -t .
  for t in gnome-extension/tests/*.js; do gjs -m "$t"; done
  (cd rust && cargo fmt --all --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked --no-fail-fast)
  ```

  Also run:
  - **the live tests** that touch what the stage changed
    ([contributing.md](contributing.md#live-tests); capture work needs
    `PCBRIDGE_TEST_CAPTURE=1`);
  - **`tests/readiness/check.py`**, with `--desktop` once desktop tools
    change;
  - **`tests/test_e2e.py`, always with `PCBRIDGE_TEST_NO_AGENT=1`.** Run it
    against a throwaway daemon from the checkout: a temporary config and
    state directory with test credentials on its own port, selected with
    `PCBRIDGE_TEST_BASE`. Never use the maintainer's daemon or its secrets,
    which you neither have nor may ask for. If a suite cannot run, say so
    and give the reason; "it raised no error" is not evidence.
- **Subagents:** use them as you see fit, but never more than two at once.
- **The desktop grant:** you may open it (`desktop_unlock`) without asking
  whenever a test or a measurement needs it, and close it afterwards. Never
  change `[desktop] enabled`. Follow CLAUDE.md, *Testing on this desktop is
  dangerous*, in full:
  - input goes only into an empty `gnome-text-editor`;
  - move, verify with a screenshot, then click;
  - never lock the screen, log out or restart GNOME Shell;
  - the emergency stop is `pcbridge lock`.

  Before restarting the installed daemon, check `job_list`. Better, test
  with a daemon of your own.
- **Verify through a fresh process, never through your own MCP tools.**
  A client started before the change still runs the old code.
- **A decision that depends on a measurement is made after the
  measurement.** When a fact contradicts this plan, say so, fix the plan
  with the reason, and continue.
- **Language:** American English everywhere, and no Turkish in anything a
  user or a model reads (`test_english_only.py`).
- **At the end of each stage, stop and report.** The report lists:
  - the commits;
  - every suite, with its command and its pass, fail and skip counts;
  - the live checks run;
  - anything skipped, and why;
  - the decisions made.

  Then wait for the managing session's "continue". Between steps inside a
  stage, do not stop to ask.
