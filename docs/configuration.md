# Configuration

The reference is [`config.example.toml`](../config.example.toml): every
setting is there with a comment that says what it does and why it has its
default. This page is the map.

## Where the file is

pcbridge looks, in order, at: `-c PATH`, `$PCBRIDGE_CONFIG`,
`~/.config/pcbridge/config.toml`, and (for 1.x checkouts) `<repo>/config.toml`.
The file holds the hashes of the password and the static token, never the
secrets themselves: a plaintext value written there is replaced by its hash
when the daemon starts (or by `pcbridge doctor --fix`). Keep it mode 0600
anyway (`pcbridge doctor` warns otherwise, `--fix` repairs it).

Unknown keys are ignored with a warning that names them. A file that cannot
be used (invalid TOML, an unwritable state directory, an invalid value)
stops pcbridge with one line saying what to fix and exit code 78; the
service does not retry it in a loop. `pcbridge serve --check` validates
without starting.

## Changing settings

The terminal UI (`pcbridge` alone in a terminal: every setting in its
Advanced tab, the everyday ones in Desktop, Agents & Jobs, Tools and Remote)
and these commands change any setting without opening the file:

```bash
pcbridge settings desktop           # every setting whose key or description mentions it
pcbridge get desktop.unlock_idle_seconds
pcbridge set desktop.pointer_speed 3000
pcbridge set desktop.gui_launch_blocklist "Text Editor, Firefox"
pcbridge set agents.claude.model_effort '{ opus = "high", sonnet = "medium" }'
pcbridge reset desktop.pointer_speed
pcbridge set auth.password          # asks your login password, then generate or type; --stdin, --generate
pcbridge set auth.static_token --generate   # shown once; only its hash is stored
pcbridge restart                    # most settings are read when the daemon starts
```

A save never loses anything: the new file is checked with the same loader
the daemon uses (a value it would refuse is not written), the old file is
copied to `config.toml.backup-<timestamp>` next to it, and the new one is
written atomically with mode 0600. Only the changed lines change; comments
and every other block stay as they were. A file edited by hand while the UI
had it open is not overwritten. Secrets are never printed and never taken
from the command line, where they would stay in the shell history.

`config_version` is not offered (the migration owns it), nor is the unused
`[desktop] keyboard_layout`. A new `[agents.<name>]` block is still added
by editing the file; its fields can then be changed like any other.

## Versions and migration

`config_version = 2` marks a 2.0 file. `pcbridge setup` migrates a 1.x file
into `~/.config/pcbridge/` with a timestamped backup and leaves the original
in place. A 1.x file that is loaded as is keeps its old meaning: defaults
that changed in 2.0 (OCR languages `tur+eng`, no pixel-area cap for
screenshots) are filled in with their 1.x values.

## Sections

| Section | What it controls |
|---|---|
| top level | `public_url` (remote address), `host`/`port` (`127.0.0.1:8765`), `mcp_path`, `default_agent` |
| `[server]` | `inline_images`: whether images are sent inside tool results |
| `[auth]` | password, static token, token lifetimes, failed-attempt lockout |
| `[paths]` | `state_dir` (grant, jobs, audit log, OAuth DB, shots), `default_workdir` |
| `[limits]` | output size, the `computer_task` time limit (`shell_run_background` and `agent_run` jobs have none unless the call sets one), `audit_max_bytes` (log rotation) |
| `[files]` | the one-time file links: `link_ttl_seconds` (300; the time to start a transfer), `upload_max_mb` (512), `download_max_mb` (2048) |
| `[power]` | `keep_awake` (**false** by default): hold a sleep inhibitor while a job runs; the running daemon re-reads it, no restart |
| `[native]` | `capture` / `input` / `accessibility`: `auto` (default) or `rust`, both the native helper, the only desktop backend since the Python paths were removed after 2.8 (an old `"python"` is read as `auto` with a warning); `binary_path` |
| `[desktop]` | `enabled` (**false** by default), grant length and sliding window, the idle guard, rate limit, pointer speed, hold limit, screenshot scaling (`screenshot_scale_long_edge = 1536`, `screenshot_max_pixels`), shot lifetimes, the screen history (`screen_buffer_seconds = 60`, 0 = off; `screen_buffer_fps = 15`; `screen_buffer_max_mb = 256`; streamed on GNOME, polled at most 30 frames a second on KDE Plasma, Hyprland and X11), recordings (`recording_max_minutes = 30`, `recording_max_mb = 2048`, `recording_total_max_mb`, `recording_min_free_mb`, `recording_fps = 0` (every frame) up to 2 minutes and `recording_long_fps = 30` beyond; deleted after `shot_keep_hours`; every frame on GNOME, at most 30 a second where polled), MP4 exports (`export_encoder = "auto"` or one of h264_nvenc, libx264, h264_vaapi, h264_qsv, libopenh264; `export_max_mb = 512`; `export_embed_max_mb = 16` for `embed=true`; the file is deleted with its recording; needs ffmpeg), `screen_frames` (it scales its frames by `screenshot_scale_long_edge` and `screenshot_max_pixels` and shares a fixed budget of 12 pictures and about 6 MB between them; its wait mode needs the screen history), batch budget (a `record` step's length counts against `batch_budget_seconds`) and focus checks, OCR languages, `computer_task` agent |
| `[agents.<name>]` | a coding agent: command, resume syntax, output parser, `pty`, models, efforts, aliases |
| `[tools]` | `profile`: `full` (default), `core`, `desktop`, `readonly`; `remote_profile`: the set for HTTP (remote) clients, `same` (default) follows `profile` |

On KDE Plasma no new setting is needed. One existing one matters there:
`[desktop] unlock_notification` is the grant's only visible signal, so it
should stay `true`. On Cinnamon and Xfce (X11) no new setting is needed
either; the same notification carries "Lock now" there, beside the frame
the native helper draws, so it should stay `true` as well.

`[power] keep_awake` picks the inhibitor each desktop honors: GNOME a
gnome-session suspend inhibitor, KDE Plasma PowerDevil through
`kde-inhibit` (a logind `sleep` inhibitor if it is missing), Hyprland and
others a logind `idle` inhibitor. The screen still locks on GNOME and
Plasma. On Hyprland, hypridle skips every timeout rule while an idle
inhibitor is held, its lock rule too, unless that rule sets
`ignore_inhibit = true`. logind gives inhibitors to a user only through
polkit; without it `pcbridge doctor` says so. The inhibitor ends with the
daemon, so `pcbridge stop --keep-jobs` leaves the jobs running unprotected.
Measurements: [measured facts](dev/measured-facts.md#keep-awake-while-jobs-run).

On Hyprland, as everywhere, desktop control needs the native helper for
capture and input, and there it also draws the visible grant frame.

## Adding an agent

Agents live only in the config; no Python changes. Try the CLI by hand
first: `codex exec "hello" | cat`. If nothing comes out through a pipe, the
CLI needs a terminal: set `pty = true`. Ask the CLI for its model ids
(`agy models`) instead of guessing; every guessed id was wrong. When a CLI
takes an effort flag only for some models, say so with `model_efforts` (an
empty list means "never add the flag").

Never set `ANTHROPIC_MODEL` or `CLAUDE_CODE_EFFORT_LEVEL` in the service's
environment: jobs inherit it and it silently overrides `--effort`.
