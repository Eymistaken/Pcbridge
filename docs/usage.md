# Using pcbridge

pcbridge offers 42 MCP tools. This page lists them, says which ones need the
desktop grant, and shows the usual ways to use them. Every tool's own
description (what a client sees) says when to use it; this is the overview.

## Which client, which path

| Client | How it connects | Authentication |
|---|---|---|
| Claude Code, Codex, Claude Desktop, Antigravity CLI, Hermes Agent, OpenCode, Pi, oh-my-pi | `pcbridge stdio`: a small relay to the resident daemon over a user-only Unix socket | none; the process boundary is the authorization |
| A phone, another machine, a web client | HTTPS on the daemon's HTTP port through Tailscale Funnel (`pcbridge remote start`) | OAuth 2.1 (password consent page) or the static token |

`pcbridge setup` registers Claude Code, Codex and Claude Desktop; nothing
needs to be started by hand. If the daemon is not running, the first client
starts it through systemd socket activation (~0.7 s); after that a new client
is connected in tens of milliseconds.

### Connecting and disconnecting clients

`pcbridge clients` lists every client pcbridge can connect and its state:
`connected`, `outdated` (it runs an older command, often a pre-2.0 one; it
still works, and connecting it again updates it), `switched off`, `not
connected` or `not installed`. `pcbridge connect NAME...` and `pcbridge
disconnect NAME...` switch them, and so do the switches on the terminal UI's
Connections tab, which shows what a change would write first. Every file a change touches is backed up first under
`~/.local/state/pcbridge/backup-<time>/`, with a `ROLLBACK.md`. A client that
is running picks the change up when it restarts.

| Client | Name | Where pcbridge is registered | Disconnecting |
|---|---|---|---|
| Claude Code | `claude-code` | `~/.claude.json`, user scope, through `claude mcp` | removes the entry |
| Codex | `codex` | `$CODEX_HOME/config.toml` (`~/.codex`) | `enabled = false`; per-tool settings stay |
| Claude Desktop | `claude-desktop` | `~/.config/Claude/claude_desktop_config.json` | removes the entry |
| Antigravity CLI | `antigravity` | `~/.gemini/config/mcp_config.json`, through `agy mcp` | `agy mcp disable` |
| Hermes Agent | `hermes` | the active profile's `config.yaml`, through `hermes mcp` | removes the entry |
| OpenCode | `opencode` | `~/.config/opencode/opencode.json` (`type: "local"`) | `enabled: false` |
| Pi | `pi` | `~/.pi/agent/mcp-adapter.json` with `pi-mcp-adapter` 3.x; `mcp.json` with 2.x | `disabled: true` |
| oh-my-pi | `oh-my-pi` | `~/.omp/agent/mcp.json` (the default profile; `$PI_CODING_AGENT_DIR` when set) | `enabled: false`, or its `disabledServers` list |

Install Pi's MCP adapter with `pi install npm:pi-mcp-adapter`; `pcbridge
clients` says so when it is missing. An existing pcbridge entry in Pi's
older `mcp.json` is moved to `mcp-adapter.json` when connecting with adapter
3.x; other entries in the old file are left alone. The Pi agent directory
follows `$PI_CODING_AGENT_DIR`. An OpenCode config that exists only as
`opencode.jsonc` with comments is not rewritten; add the entry by hand there.

oh-my-pi can also start servers from other clients' configs once their
source is switched on in its settings (`enabledProviders`: `claude`,
`codex`, `opencode`). `pcbridge clients` then shows oh-my-pi as connected
through that client, and `pcbridge disconnect oh-my-pi` puts pcbridge on
oh-my-pi's `disabledServers` list, which leaves the other client connected.

## Tool catalog

`ro` = read-only. **Grant** = needs `desktop_unlock` first (and `[desktop]
enabled = true`). Every call is written to `audit.log` without its content.

### Coding agents and jobs

| Tool | Kind | What it is for |
|---|---|---|
| `list_agents` | ro | The configured agents, whether their CLI is found, their models and effort levels |
| `agent_run` | destructive | Start Claude Code / Antigravity CLI / another configured agent with a prompt; returns a job id at once |
| `job_status` | ro | Status, parsed steps and the final answer of a job (can wait a little) |
| `job_output` | ro | The raw terminal output of a job |
| `job_list` | ro | Recent jobs, newest first |
| `job_cancel` | destructive | Stop a job (SIGTERM, then SIGKILL) |

Agent calls are never synchronous: an agent can work for ten minutes and no
MCP call may block for more than 110 s. Continue a conversation with the
same agent by passing its `session_id` as `resume_session`.

### Shell, files, live terminals

| Tool | Kind | What it is for |
|---|---|---|
| `shell_run` | destructive | A short command; output returned |
| `shell_run_background` | destructive | A long command (build, install) as a job |
| `fs_list`, `fs_search` | ro | Directory listing, text search (ripgrep if present) |
| `fs_read` | ro | A text file one page at a time: from the beginning, from `start_line` (negative counts from the end) or from the previous page's `cursor`; several files with `paths`. Images come back as pictures; `encoding="base64"` gives any file's exact bytes in chunks of up to 20,000 characters, each with its sha256. Bytes pass through the model, so this suits files of a few tens of kilobytes |
| `fs_write` | destructive | Create, overwrite (atomically) or append to a text file; `expected_sha256` refuses to overwrite a file that changed since it was read. `content_base64` writes bytes, in chunks with `offset`, each chunk's `chunk_sha256` and a `final_sha256` check |
| `fs_edit` | destructive | Replace exact text in a file without resending it: one match, every match, or several edits written together; keeps line endings, shows a diff, `dry_run` |
| `fs_download_link` | ro | A one-time link that lets the user download one file to their phone or browser; the bytes never pass through the model. For anything larger than a few tens of kilobytes |
| `fs_upload_link` | destructive | A one-time link to an upload page for one file, stored at the given path; `overwrite` (off by default), `expected_sha256` |
| `tmux_start` | write | Open a persistent terminal session, optionally with an interactive CLI in it |
| `tmux_send`, `tmux_keys` | destructive | Type into it, or press raw keys (answer an agent's y/n prompt) |
| `tmux_capture`, `tmux_list` | ro | Read a session's screen; list sessions |
| `tmux_kill` | destructive | Close a session |
| `system_status` | ro | Uptime, load, memory, disk, GPU, jobs, terminal sessions, the daemon |
| `notify` | write | A desktop notification |
| `panel_icon` | write | Show or hide pcbridge's GNOME panel icon when the user asks; hidden, it still appears whenever desktop control is granted |

These do not go through the desktop grant: `[desktop] enabled = false` does
not turn them off. That is deliberate (see [security.md](security.md)).

### Large files: download and upload links

Bytes that pass through the model (base64 with `fs_read` / `fs_write`) stop
being reliable after a few tens of kilobytes. For a PDF, a photo or a video,
ask for a link instead:

- **Taking a file off the machine.** "Send me ~/Documents/report.pdf" ->
  `fs_download_link` returns a link. On the phone it opens a page with the
  file's name, size and SHA-256 and a **Download** button.
- **Putting a file on the machine.** "I want to upload a photo to
  ~/Pictures/beach.jpg" -> `fs_upload_link` returns a link to an upload page:
  pick the file, tap **Upload**, and the page shows the SHA-256 the computer
  stored, compared with the file on the phone when the browser can compute
  it (up to 200 MB). The phone's file name does not matter; the file goes
  exactly where the link says, and appears there only once it arrived whole.
  An existing file is replaced only when the link was made with
  `overwrite=true`. From a computer, `curl -T FILE LINK` uploads too.

Each link works for **one complete transfer**, which must start within
`[files] link_ttl_seconds` (5 minutes). A transfer that breaks off can be
retried while the link is still valid; afterwards the link returns nothing.
Opening the page itself, refreshing it or a chat app's link preview does
not use it up. Uploads are limited to `[files] upload_max_mb` (512 MB) and
downloads to `download_max_mb` (2048 MB). The links go through the tunnel,
so they open only while remote access is open (`pcbridge remote start`);
the tool says so when it is closed. `remote_profile = "readonly"` offers
download links but never upload links. Security details:
[security.md](security.md#file-links).

### Desktop

| Tool | Kind | Grant | What it is for |
|---|---|---|---|
| `system_capabilities` | ro | no | What works on this machine now: capture, input, accessibility, clipboard, windows, the platform and the grant |
| `screen_info` | ro | no | Monitors, their sizes and positions in the shared coordinate space, the primary one |
| `desktop_unlock` | destructive | - | Open the time-limited grant (the agent's own call; no person is asked) |
| `desktop_lock` | write | - | Close the grant now, release held keys, stop screen sharing |
| `ui_dump` | ro | yes | The screen as text: buttons, menus, text boxes, each with a short id |
| `ui_click`, `ui_set_text` | destructive | yes | Act on an element by that id: no coordinates, cannot miss |
| `window_list` | ro | yes | Open windows and which one has focus |
| `window_focus` | destructive | yes | Bring an app to the front, launching it if needed |
| `screen_capture` | ro | yes | A screenshot per monitor, a region, or the focused window |
| `screen_record` | write | yes (start, clip) | Record the screen for a while, or keep the last seconds of the screen history; the motion timeline and key frames; stop, status and list need no grant (GNOME, KDE Plasma, Hyprland, X11) |
| `screen_frames` | write | yes | Frames of a recording or of the screen history, each with its time in ms: the motion timeline, the frames that changed, frames at chosen times, a contact sheet, crops to a region, a wait until a region starts or stops changing, and an MP4 export with a download link (writes the file; GNOME, KDE Plasma, Hyprland, X11) |
| `find_text`, `wait_for_text` | ro | yes | OCR as plain text: where a word is, or wait for it (needs `tesseract-ocr`) |
| `mouse` | destructive | yes | Move, click, drag, scroll, relative motion (`move_by`) |
| `keyboard` | destructive | yes | Type text (through the clipboard) or press keys |
| `computer_batch` | destructive | yes | A whole list of actions in one call, with the result; a `record` step records the screen while the steps after it run |
| `computer_task` | destructive | yes | Hand a long graphical task to a local agent that looks at the screen itself |

The computer-use skill, the instructions that agent follows, comes with the
server: every client can list and read it as the MCP resource
`skill://computer-use/SKILL.md`, and `pcbridge setup` links it into Claude
Code's `~/.claude/skills/`. It drives the screen through `pcb-shot` and
`pcb-do` in a shell on this machine.

## Reading and driving the screen

1. `system_capabilities` once, to see which paths work.
2. `desktop_unlock` (default 15 minutes; it closes by itself 90 s after the
   last desktop action).
3. **Prefer `ui_dump` + `ui_click` / `ui_set_text`.** It is ~0.1 s, a few
   hundred tokens, and it acts on widgets rather than pixels. Electron apps,
   canvases and games publish no tree (Vesktop: 0 nodes); use a screenshot
   there.
4. With a screenshot, give the pixel **exactly as you see it** plus the
   picture's id: `mouse(action="click", x=…, y=…, shot="m2-a1b2c3")`.
   pcbridge applies the monitor offset and the scale. A screenshot older than
   60 s is refused for coordinates: take a new one.
5. Group actions: `computer_batch` runs a list with one grant check per
   action, stops when a click moves the focus somewhere unexpected, and
   returns what happened.
6. `desktop_lock` when done (or let it lapse).

`find_text` / `wait_for_text` return coordinates without an image and are
the cheapest way to find a known label in an app with no accessibility tree.

To see motion rather than a moment (an animation that stutters, a
transition, a hover state), record: `screen_record(action="start",
duration_s=10)`, act, then `screen_record(action="status")` shows when and
where the screen changed, to the millisecond. With `wait=true` (up to 95 s)
the call itself returns the timeline and a few key frames, for things that
happen by themselves. `action="clip"` keeps the last seconds the server
already held, for something just missed. Frames from a recording show the
past: take a fresh `screen_capture` before clicking.

On GNOME a recording keeps every frame Mutter paints, timed by Mutter's own
presentation time. On KDE Plasma, Hyprland and X11 the frames are polled
with the screenshot call those desktops have (KWin's ScreenShot2, image
copy, GetImage), at most 30 a second and timed by when each arrived, so a
change shorter than the interval can fall between two frames. A slow call
lowers the rate: in the Hyprland VM, about 15 frames a second on the busy
monitor of two. `system_capabilities` says which applies
(`capture.history`, `capture.record`).

To look closer, `screen_frames` reads a recording (`source="rec-..."`) or
the screen history (`source="history"`, the default):

- `mode="timeline"` (the default): text only, the cheapest. One line per
  burst of change: when (in seconds on the source's clock and on the wall
  clock), where (a global box) and which frames.
- `mode="changes"`: the frames where something changed, within
  `max_frames` (6 by default, 12 at most): the frame before the first
  change, each burst's largest change, where each burst settled, and with
  the room left, changed frames spread over the bursts.
- `mode="frames"`: the frames shown at `at_ms` times, or frames spread
  evenly over the range.
- `mode="sheet"`: up to 24 frames in one picture, each labeled with its
  time and number. The cheapest way to see a whole animation at once.
- `mode="wait"` (the history only): returns when `region` starts changing
  (`until="start"`) or has been still for `quiet_ms` (`until="stop"`), at
  most 95 s, with the frame of that moment. For a spinner that should stop,
  a toast that should appear.

- `mode="export"`: an MP4 (H.264) of a recording, of a range of it
  (`start_ms`/`end_ms` or `last_s`) or of a crop (`region`), at `fps` (30 by
  default, at most 60), with a one-time download link. From the history it
  keeps the last `last_s` seconds as a clip first. See *Video for people and
  models* below.

`region` crops every frame and counts only the changes that touch it, in
`screen_capture`'s coordinate spaces (`shot=`, a monitor number, or
global). `start_ms`/`end_ms` or `last_s` narrow the range. Every frame
names its time to the millisecond. An answer carries at most 12 pictures
and about 6 MB, so more frames come back smaller. The frames carry no
`shot=` id: they show the past, so never click from them.

### Video for people and models

`screen_frames(source="rec-...", mode="export")` turns a recording into an
MP4 that a person can watch on a phone or in a browser:

- **One monitor at a time.** With `region` it is that region's monitor,
  cropped; with `monitor`, that one; otherwise the only one recorded or the
  one where most changed (the answer names the others).
- **A constant rate.** Each picture is the frame that was on the screen at
  that moment, so a still screen costs almost nothing and the timing is the
  recording's own. A picture larger than 1920 pixels is scaled down to it.
- **The encoder is found, not assumed:** `[desktop] export_encoder = "auto"`
  takes the first of NVENC, libx264, VAAPI, QSV and OpenH264 that encodes a
  test picture on this machine. Without ffmpeg, or with no encoder that
  works, the export is refused with what to install, and `pcbridge doctor`
  says the same.
- **A long export is a job.** The call waits up to 85 s; if it is not done
  by then, it answers with the job's id, and the same call again returns
  the finished file (the file's name comes from what was asked).
- **The file** is `export-<key>.mp4` in the recording's directory, at most
  `export_max_mb` (512 MB), and goes with the recording after
  `shot_keep_hours`. The link works once, for a few minutes, through the
  HTTP server (`fs_download_link`'s machinery); over a stdio-only server
  there is none, and the answer names the file instead.
- **4:2:0 color**, the only kind every player and model takes: a one-pixel
  detail can blur. The lossless frames stay the exact record.

**A client has to pass the video on to its model.** MCP has no video
type: the MP4 travels as a link, or with `embed=true` (up to
`export_embed_max_mb`, 16 MB) as an embedded `video/mp4` resource, and
what reaches the model is up to the client. Checked on 2026-12-13:

- **Gemini CLI** 0.43.0 turns an embedded resource into inline data with
  its MIME type, so a Gemini model receives the video.
- **Claude Code and Claude Desktop** cannot: Claude's models take text,
  images and PDFs, not video. Give the user the link, or read the frames
  with `mode="sheet"` or `"changes"`.
- Other clients were not checked; the link works with all of them.

"Click, then watch" in one call: `computer_batch` with a `record` step,
for example `[{"a": "record", "ms": 2000}, {"a": "click", "x": 640, "y":
360, "shot": "m2-a1b2c3"}]`. The recording starts where the step stands
and goes on while the next steps run, so no model turn sits between the
click and the recording; the call returns once it ended, with the
recording's id and timeline for `screen_frames`. One per list, at most
60 s, and its length counts against the batch's time budget.

## Profiles

`[tools] profile` in the config offers a smaller set to save the client's
context: `full` (default, all 42), `core` (24, no desktop tools), `desktop`
(25: the desktop tools plus job and status tools) or `readonly` (13: only
tools that change nothing, such as job status and output, file reads and
download links, tmux capture and system status). It is read at startup; restart pcbridge and the
client after changing it.

`[tools] remote_profile` sets the profile for remote clients, which is every
client that comes over HTTP. Local clients on the socket keep `profile`.
`same` (the default) follows `profile`. A remote client does not see the
other tools, and a call to one of them by name is refused. For example,
`remote_profile = "readonly"` lets a phone follow jobs and read files but
not run commands or drive the desktop.

## From a terminal

`pcbridge` alone in a terminal opens the terminal UI (below); every command
also works without it. `pcbridge list` prints them all by group.

| Command | Does |
|---|---|
| `pcbridge` (or `pcbridge ui`) | The terminal UI: overview, desktop, jobs, clients, remote, tools, activity, logs and every setting |
| `pcbridge list` | Every command, by group |
| `pcbridge settings [FILTER] [--changed]` | Every setting with its value; FILTER searches keys and descriptions |
| `pcbridge get KEY` | One setting: value, default, what it does |
| `pcbridge set KEY VALUE` / `pcbridge reset KEY` | Change a setting or put it back to its default (checked, backed up) |
| `pcbridge tools [QUERY] [--active]` | The MCP tools and which ones the profile offers; search, or one tool's parameters |
| `pcbridge clients` | Every MCP client and whether it is connected |
| `pcbridge connect NAME...` / `pcbridge disconnect NAME...` | Let a client use pcbridge, or stop it (backed up; `--dry-run`) |
| `pcbridge restart [--wait S]` | Restart the daemon to apply settings, only when no job is running and the grant is closed |
| `pcbridge status` | Daemon, grant, jobs, remote tunnel, keep awake |
| `pcbridge keep-awake [on\|off]` | Stop idle suspend while jobs run (`[power] keep_awake`, off by default); alone, what is held now |
| `pcbridge doctor [--json] [--fix]` | Checks everything, with the fix for each problem; `--fix` also offers the system packages and optional components setup would install (asks first) |
| `pcbridge setup [--yes] [--optional ocr\|none] [--no-packages]` | Detect the machine, show the plan, ask once, install or repair; run it again after a system or desktop update |
| `pcbridge lock` (`bridgekilit`) | The kill switch: close the grant and stop screen sharing, whichever process opened it |
| `pcbridge unlock --minutes N` | Open the grant from a terminal |
| `pcbridge remote start/stop/status` (`bridgeac`/`bridgekapat`/`bridgedurum`) | The Tailscale Funnel tunnel |
| `pcbridge remote clients [--all] [--ids] [--json]` | The remote apps that hold tokens, by name |
| `pcbridge remote revoke NAME` / `--all` | Cut off a remote app (or every one): its registration and tokens are deleted; `--yes` skips the question |
| `pcbridge logs [-f]` | The daemon's journal |
| `pcbridge attach SESSION` | Open a live terminal session an agent started (`tmux_start`) in this terminal |
| `pcbridge stop [--keep-jobs]` | Stop the daemon (and, unless told otherwise, running jobs) |
| `pcb-shot`, `pcb-do` | Screenshot and action shells for a local agent's Bash (see `skills/computer-use/SKILL.md`) |

### The terminal UI

The UI has its own palette for accents and states over the terminal's own
background, and takes mouse clicks in terminals that report them: measured
in GNOME Terminal; Konsole, kitty and tmux (with `mouse on`) use the same
xterm mouse protocol. To select text while it runs, hold Shift. Piped or run
from a script, `pcbridge` alone prints the help as before. It is laid out for
120 columns and stays usable at 80: the tabs then use short names and a
`+N ›` marker shows the ones off to the right.

- **The bar at the top**, on every tab: the daemon, `◉ remote open` while
  the tunnel is open, and the desktop grant (`◆ Desktop locked`, or
  `◇ Desktop OPEN` with the time left) with its button. **Unlock 15 min**
  unlocks at once; its `▾` picks another duration (5 min to the
  `unlock_max_minutes` ceiling). `l` locks at once but asks before it
  unlocks, with the same duration picker.
- **1 Overview**: the live logo (a blue glow that opens and fades smoothly:
  it breathes while a job runs and glows lighter for a few seconds after a
  tool call,
  red for a minute after a call failed or was refused; a click shows the
  reason; when a newer release is out it turns into a green arrow that
  upgrades on a click or `u`, then offers **Restart to upgrade**), then the
  service (Restart, and Load now when the installed version differs from
  the running one), the grant, the tunnel, keep awake, tools,
  clients and the config; health from `pcbridge doctor`, where a selected
  warning shows its explanation and, when doctor can repair it, **Fix this
  check**; the running jobs and the last three audit entries.
- **2 Desktop**: the grant with a duration picker; desktop control, the
  unlock notification and the GUI-launch block as switches; the idle lock
  and the input guard as numbers; the GNOME panel icon (the extension's own
  setting, so it changes at once); keep awake; the native helper and the
  operating system's permissions. Changes save at once; turning desktop
  control on asks first.
- **3 Agents & Jobs**: running, recent or all jobs; the selected job's
  prompt, folder, start, session and live output; **Cancel** asks and keeps
  the output so far. The default agent and each agent's "Offered to
  agent_run" switch save at once.
- **4 Connections**: a switch per client, grouped into the ones on this
  computer and the ones not found; for the selected client, what a change
  would write (from `connect --dry-run`) before it writes anything,
  **Update the entry** for an old command, and a reminder to restart the
  client afterwards.
- **5 Remote**: the tunnel's switch (opening asks: it exposes the machine),
  the public address with **Copy**, the password and the remote tool
  profile, and the remote apps that hold tokens with **Revoke**, **Revoke
  every app** and **Clean up** for registrations that hold no token and are
  30 days old or more. **Replace…** asks for your login password first,
  then generates a six-word passphrase or takes one typed twice, with live
  checks; a box, ticked by default, also signs out the apps that hold
  tokens. A generated password is shown once and stays on screen until "I
  saved it in a password manager" is ticked.
- **6 Tools**: all 42 tools, a search box (`/`), the profile as a picker
  that saves `tools.profile`, All / Offered / Hidden, and the selected
  tool's hints as tags, whether the profile offers it, its description and
  parameters.
- **7 Activity**: the audit log newest first, a page at a time from the end
  of the file, grouped by day and filtered by kind and client, with the
  selected entry as written. Nothing new is stored; the log never held
  contents.
- **8 Logs**: the daemon's journal of this boot, followed live; pause, a
  level filter, Find and older lines.
- **9 Advanced**: every setting of `config.toml` by section, each with the
  control its type calls for (a switch, a picker, a bounded number with its
  range, text, or **Replace…** for a secret), when it applies, its default,
  and a filter. Changes are staged and written together by **Save**
  (`Ctrl+S`), after the same checks as `pcbridge set`; `desktop.enabled`,
  `[auth]`, `host`, `port` and `public_url` ask first.

A saved change that needs a restart raises one notice, on every tab that
saves settings, with **Restart now**; it stays until the daemon restarted.

`Ctrl+P` opens the commands: the read-only ones run at once and show their
output (`lock` among them: locking never asks), the ones that change state
show their consequence and ask first, `setup` and `uninstall` say to run
them in a terminal, and every tab is there too.

Keys: `1`-`9` switch tabs, `l` lock/unlock, `r` restart the daemon, `?` this
tab's keys, `q` quits (and asks if settings are unsaved). The footer lists
each tab's own keys; each can be clicked.

The GNOME extension's panel icon shows the same state and has "Lock desktop
control now" in its menu. Use **Settings > Panel icon**, ask an agent to hide
it (`panel_icon`), or set it yourself:

```bash
gsettings --schemadir ~/.local/share/gnome-shell/extensions/pcbridge-gorunur@eymistaken.local/schemas \
  set org.gnome.shell.extensions.pcbridge-gorunur indicator-mode when-granted   # or: always
```

Hidden, it still appears whenever desktop control is granted: the icon is
one of the signals that an agent has the desktop, so neither setting can
hide it then. (A package install keeps the schema under
`/usr/share/gnome-shell/extensions/`.) On KDE Plasma the grant shows as a notification
with a "Lock now" button, and `pcbridge-lock.desktop` can carry a shortcut
(System Settings > Shortcuts).

## On KDE Plasma

The tools and their arguments are the same; a few answers differ:

- `window_focus` raises windows through a KWin script (~90 ms) and falls
  back to KRunner (`alt+space`) instead of GNOME search.
- `screen_capture(monitor="window")` crops the focused window out of its
  monitor's frame, and needs the native helper, as all capture does.
  GNOME does the same since 2.8, with the window's frame from the
  extension; an extension loaded before 2.8 (until the next login) cannot
  report frames, and the call says so instead of capturing.
- `desktop_unlock` turns on Qt accessibility for the grant, so `ui_dump`
  reads Qt applications (Kate, Konsole, Dolphin, System Settings); an
  application that was already running appears within about 2 s.
- `system_capabilities` names the KWin backends (`linux.kwin.screenshot2`,
  `linux.kwin-script`, `linux.freedesktop-screen-saver`).

## On Cinnamon and Xfce (X11)

Cinnamon and Xfce are driven through X11 by the native helper; read the
X11 part of [security.md](security.md) first: on X11 every program of the
session can read the screen and send input, so pcbridge's gate is the only
protection. While the grant is open the helper draws the frame around the
screens, a lasting notification offers "Lock now", and on Cinnamon the
pcbridge applet in the panel shows the minutes left and "Lock desktop
control now". Capture is silent (no flash, no sharing indicator: X11 has
none). Text is typed through the clipboard with `xclip`, which setup
installs. `window_focus` raises open windows through EWMH and checks that
the window manager really made them active. `system_capabilities` names the
X11 backends (`linux.x11.getimage`, `linux.x11.ewmh`, `linux.xclip.native`,
`linux.x11-screensaver`).

## On Hyprland

Hyprland 0.56.2 has two-output VM acceptance evidence. The native helper
captures through image-copy and draws a white, slowly breathing grant frame;
there is no panel icon. `desktop_unlock` needs current presentation on every
active output, known user activity, and authoritative unlocked state. If any
proof becomes unknown, desktop actions refuse until it recovers. Use
`pcbridge doctor` to inspect the selected compositor session and helper.

`screen_info` reports the current output layout. `screen_capture` returns a
shot ID for pixel coordinates; keep using that ID with `mouse` after scaling
or moving outputs. A shot from a removed or swapped output is refused. Window
focus uses the compositor's exact window identity, and registered runtime
bindings and the active submap can be read before attempting shortcuts.

The VM evidence includes native input, AT-SPI, rotated and negative-origin
layouts, a mirrored source shot, and lock/revoke safety. Physical monitor
mirroring and hotplug have not been tested; see
[measured facts](dev/measured-facts.md#hyprland-release-scope-and-limits).
