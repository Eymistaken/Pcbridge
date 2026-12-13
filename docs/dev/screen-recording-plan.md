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
- **Frame rates:** 15 fps for the buffer, confirmed by V0 (Mutter has to be
  asked for 16). For explicit recordings V0 replaced "up to 60 fps" with
  **every frame the compositor paints**, with an optional lower limit:
  asked for 60, Mutter gives 45 on a 165 Hz monitor, and a limited rate
  beats against the animation and hides its changes.
- **Long recordings default to 30 fps** (the maintainer, 2026-12-12). With
  no limit, 2 GB fill in about 18 minutes of ordinary work, 2 of constant
  scrolling and 12 seconds of full-screen video, so the 30-minute ceiling
  could not be reached. A recording longer than 2 minutes, and one that
  runs until stopped, therefore asks for about 30 fps from its start.
  Mutter delivers less than it is asked for (V0: 30 gives 26.8), so the
  request is set to whatever delivers 30. The shorter ones keep every
  frame, because they are the ones meant for frame-by-frame animation work.
  An explicit `fps` from the agent wins in both cases.
- **GNOME first.** KDE, Hyprland and X11 reported "not supported yet"
  until V5, which made them work by polling (below).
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
- **Timestamps.** Corrected by V0: Mutter does give a PTS in
  `SPA_META_Header`, once the consumer asks for that metadata, which the
  helper never did. It is right to about one refresh of the display.
- **MCP.** The pinned `mcp` 1.29.0 speaks protocol 2025-11-25. Its tool
  results carry text, images, audio and resources, but have no video type.
  So a video reaches a model only if the client passes on an embedded
  `video/mp4` resource or a link to one. pcbridge can offer both, but it
  cannot make a client use them.
- **This machine.** ffmpeg has libx264, NVENC (RTX 3060) and VAAPI
  (UHD 750). It also lists QSV, but QSV fails on a test picture (corrected
  by V4: listed is not working). The machine has 16 threads and 62 GB of
  RAM. Other machines may have none of these encoders, so the encoder is
  detected, never assumed.
- **Size.** A full-screen 1920x1080 PNG is about 420 KB. At 30 fps that is
  about 12 MB/s, which fills 2 GB in under three minutes.

## Design

### Capture and storage (native helper)

- **Continuous capture lives in the Rust helper.** Python sees indexes and
  finished files, never a raw stream of frames.
- **The rolling buffer is kept in memory**, capped in bytes as well as in
  seconds.
- **Change detection runs on every frame before it is encoded.** It compares
  64x64 tiles with the previous frame at full resolution (about 1 ms, V0)
  and records which boxes changed and by how much.
- **Each recording has an index stored next to it.** Per frame it holds the
  frame number, the time in ms since the recording started, the wall-clock
  time, the changed boxes and the amount of change.
- **The storage format is pcbridge's own, and lossless** (decided by V0,
  with the numbers in
  [measured facts](measured-facts.md#continuous-capture-and-the-recording-format-2026-12-12)):
  the tiles that changed since the previous frame, compressed with zstd, and
  a full picture now and then so a frame in the middle can be found quickly.
  The buffer keeps it in memory, a recording in a file. This plan leaned
  towards a video codec; the measurement went against it. For ordinary work
  the tiles are smaller than every lossless codec tried, at an eighth of the
  CPU of x264. They need no encoder on the user's machine, and a jitter of
  one pixel cannot be lost in them (4:2:0 video does lose it). Scrolling
  text is the exception, 2-3 times a lossless codec's size. The index keeps
  each frame's real timestamp, so the frame rate varies. A codec is needed
  only for the MP4 of V4. The price: full-screen video at 60 fps fills 2 GB
  in about 12 s.
- **The recorder has a Mutter session of its own.** A second consumer on a
  node that already streams gets no frame while the screen is still, so
  sharing the session with `screen_capture` would make screenshots time out.
- **The grant's glow is not a change.** The extension's frame breathes as
  long as the grant is open, so every frame differs along the edges. The
  index must not report that: ignore steps of up to 2 levels within the
  glow's strips, and only there. Elsewhere a slow fade moves by as little.
- **Recordings go into `state_dir/recordings/` (mode 700).** They are swept
  with the shots, but a recording in progress is never swept. Two settings,
  a total cap and a free-space floor, make pcbridge refuse a new recording
  rather than fill the disk.

### Tools (40 to 42)

- **`screen_record`** has these actions:
  - `start`: takes `duration_s` up to 1800, or no duration for "until
    stopped" (with the 30-minute ceiling); a monitor or a region; `fps`
    (default: every frame up to 2 minutes, 30 fps beyond that and until
    stopped); `wait`.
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
  - the fps limit for recordings, and the 30 fps default for recordings
    longer than 2 minutes or until stopped;
  - the buffer's byte limit (256 MB);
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

- ~~**R. Remove Windows.**~~ Done. Every Windows-only file and every
  Windows branch in shared code is gone; what each abstraction became:
  - `localipc`, `supervisor`, `termhost` (with `conpty`, `winservice`,
    `jobrunner` and `winsetup`) existed only for Windows and were removed.
    The relay connects to the Unix socket itself again.
  - `oscompat` stays as one module, `pcbridge/oscompat.py`: file privacy,
    file locks and process checks, with callers all over the package.
  - The helper's device-neutral split (`src/input/`, `src/accessibility/`,
    `src/glow/`) and `platforms/linux/` stay: they were moves only.

  Names that contain "window" in the sense of a desktop window are **not**
  Windows: `hyprland_windows.py`, `test_window_*`, `windowcontrol.js`,
  `window_focus` and the rest.
- ~~**V0. Measure (GNOME, this desktop).**~~ Done: the numbers, the storage
  format and the frame rates are in
  [measured facts](measured-facts.md#continuous-capture-and-the-recording-format-2026-12-12).
- ~~**V1. Continuous capture and the rolling buffer** in the helper (GNOME),
  with the change index: a session of its own, 4 buffers a stream, the
  header metadata requested, and compression off the PipeWire thread. Grant,
  lock and revoke stop it fail-closed, the way they stop the session today.
  Tests use a fake source; live tests run behind `PCBRIDGE_TEST_CAPTURE=1`.~~
  Done: the protocol is `capture.buffer_*`
  ([protocol](../native/protocol-v1.md#the-screen-history-capturebuffer_)),
  the design is in [capture.md](../native/capture.md#the-screen-history),
  the settings are `[desktop] screen_buffer_*`, and the live numbers are in
  [measured facts](measured-facts.md#the-screen-history-against-the-real-desktop-v1).
  The daemon asks for it at `desktop_unlock` and on admitted desktop calls
  (at most every 5 s); `capture.buffer_close` needs no grant. GNOME's grant
  notification now closes with the grant.
- ~~**V2. Explicit recordings and `screen_record`:**
  - start, stop, status, list and clip, plus the wait mode;
  - the caps and the stop reasons;
  - the sweep, the settings, `doctor` and the audit.~~
  Done: the protocol is `capture.record_*` and `capture.buffer_clip`
  ([protocol](../native/protocol-v1.md#recordings-capturerecord_-capturebuffer_clip)),
  the design is in [capture.md](../native/capture.md#recordings-on-disk),
  the settings are `[desktop] recording_*`, and the live numbers are in
  [measured facts](measured-facts.md#recordings-against-the-real-desktop-v2).
  A recording has a Mutter session of its own (a third), one at a time;
  the helper ends it by itself at every limit. Measured against the plan:
  "about 30 fps" (asked for 34) gave 46 frames a second from Mutter,
  repeats included, and 23 that differed on a 60 Hz animation; kept as
  decided, since what is written is what the 30-fps default is for.
- ~~**V3. `screen_frames`:** extraction, cropping, the `changes` mode, the
  contact sheet, the timeline and the wait-for-change mode, plus the
  recording step in `computer_batch`.~~ Done: the picking, cropping and
  budgets are `pcbridge/desktop/frames.py`, the tool is described in
  [capture.md](../native/capture.md#reading-frames-back-screen_frames) and
  `docs/usage.md`, and the live numbers are in
  [measured facts](measured-facts.md#screen_frames-and-the-batch-recording-step-v3).
  Before it, the layout item left open by V1 and V2 was settled: every
  Mutter `MonitorsChanged` ends the history and a running recording
  ([capture.md](../native/capture.md#layout-changes-end-the-history-and-a-recording)).
  Measured against the plan: the `changes` mode as first written gave 2
  frames of a long animation, which is one burst; it now fills its budget
  with frames spread through the change. The `record` step takes `ms` and
  stops the recording at that length (the helper's durations are whole
  seconds).
- ~~**V4. Export, and video for clients:**
  - the MP4 and its link;
  - the embedded resource, behind an argument;
  - documentation that a client has to pass the video on to its model.~~
  Done: `screen_frames(mode="export")`, kept in `screen_frames` as planned
  (it reads the same sources, ranges and regions), which is therefore no
  longer marked read-only. The helper only decodes
  (`pcbridge-native export-frames`,
  [protocol](../native/protocol-v1.md#command-line)) and ffmpeg encodes, as
  a pcbridge job (`pcbridge/desktop/export.py`); the design is in
  [capture.md](../native/capture.md#exporting-a-recording-as-mp4-export-frames)
  and `docs/usage.md`, the settings are `[desktop] export_*`, and the
  numbers are in
  [measured facts](measured-facts.md#mp4-exports-v4). Measured against the
  plan: QSV is listed but does not work here; `auto` tries NVENC first
  (the best picture for its size at half x264's CPU). An MP4 is one monitor
  at a constant rate, 4:2:0; the lossless frames stay the exact record.
  Open for the maintainer: Gemini CLI reads `readOnlyHint`
  (`tests/test_e2e.py` notes that it asks before a tool without it), so with
  the export inside it every `screen_frames` call may now ask there. The
  alternative is a tool of its own (`screen_export`, 43 tools), which keeps
  `screen_frames` read-only.
- ~~**V5. KDE, Hyprland and X11.** Test each in its VM as before
  (`scripts/dev/arch-vm.sh`, `scripts/dev/hyprland-vm.sh`), or give it a
  documented "not supported" in `system_capabilities`.~~ Done: all four
  features work on KDE Plasma, Hyprland and X11 (Cinnamon, Xfce). None of
  them has a stream pcbridge can open without a dialog, so the helper
  polls each monitor with the call `screen_capture` makes there (KWin
  ScreenShot2, image copy, GetImage) at the rate asked for, at most 30 a
  second (`platform/linux/polled.rs`), and the recorder, files and tools
  are GNOME's. The layout is read every second while one runs. The design
  is in [capture.md](../native/capture.md#kde-plasma-hyprland-and-x11-polled-frames),
  the VM numbers in
  [measured facts](measured-facts.md#kde-plasma-hyprland-and-x11-v5).
  Measured against the plan: the plan's "every frame the compositor
  paints" holds only on GNOME. Polled, "every frame" is 30 a second, a
  frame's time is its arrival, and a slow screenshot call lowers the rate:
  Hyprland's per-frame image-copy session gave about 15 on the busy
  monitor of two in the VM. `system_capabilities` states this under
  `capture.history` and `capture.record`.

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
- **The desktop grant: ask the maintainer first** (changed on 2026-12-12,
  after stage R: a test with a grant open pressed a real Escape in whatever
  window had the focus). This applies to:
  - opening the grant (`desktop_unlock`);
  - any live run that captures the real screen or sends real input (the
    `PCBRIDGE_TEST_CAPTURE`, `INPUT`, `ATSPI` and `BATCH` flags, and the
    live tests and checks that open a grant).

  Ask in your own session and wait for a clear yes. Say what will run,
  with which flags, for about how long, and what it will touch. One yes
  covers the run it was given for, not later ones. Work that does not need
  the desktop goes on while you wait. Close the grant afterwards. Never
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
