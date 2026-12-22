# Terminal UI design

The reference for the terminal UI (`pcbridge/tui/`): its rules, grid,
frame, palette, controls, logo, tabs and dialogs. Change a screen against
this file, and change this file when a screen changes on purpose.

The first design (nine tabs, 2.9.1) showed everything at once and was drawn
for 120 columns; it was replaced after 2.13.0 by the one below. Its text is
in the git history of this file. The screens are checked by the
`tests/contracts/test_tui*.py` suites (Textual's `run_test` with a size,
text assertions on the screen).

## Rules

The design has to be buildable in the terminal UI as it is:

- It is a Textual application drawn on a monospace character grid: no
  images, no custom fonts, no free positioning.
- **It follows the terminal's size.** Nothing that matters is cut: text
  wraps, a table gives its space to one column (`widgets.FitTable`), and a
  picker that does not fit becomes `‹ choice ›` (`widgets.Segmented`). Check
  a changed screen at 120 x 38, 80 x 24 and 50 x 20.
- **Show what a person acts on.** One place per fact: desktop control is in
  the bar, so no page repeats it. A detail opens when it is asked for. A
  number nobody acts on (a pid, a count, a path) stays in `pcbridge status`
  or `pcbridge doctor`.
- **Plain words.** "Remote access", not "tunnel"; a setting's name says what
  it does, its key is only in All settings.
- Mouse and keyboard both work everywhere; every action has a key.
- Slow work (lock, unlock, restart, status, doctor) stays in worker
  threads, so the screen never freezes.
- The grant and daemon safety behavior do not change: unlocking still
  asks when it comes from the keyboard, locking never asks.
- **Decided (design, 2026-11-14):** colors. The terminal UI uses its own
  palette for accents and states, the same in every terminal; the
  background stays the terminal's (the green in the screenshots is the
  maintainer's desktop theme, not a wish). The palette is under *Palette*
  below.

## The design

### The frame (on every tab)

1. **The header**, on the terminal's own background: a filled strip looked
   like another program's. Left: `pcbridge`, or `✕ pcbridge is not running`
   (error), then the tabs. Right: `↑ Update to X` while a release is
   offered, `◉ Remote on` (warning) while the tunnel is open, and `◆ Locked`
   with `Unlock 15 min` (a default button) and `▾`, or `◇ Unlocked 14:52` with `Lock l`
   (danger) and `▾`. The `▾` opens the durations (5 min, 15 min, 30 min,
   1 h, 2 h (max), stopping at `unlock_max_minutes`); a pick acts at once,
   and while it is unlocked starts the clock over. With desktop control off
   the button is `Turn on` and opens Settings › Desktop.
2. **The restart notice**, only while a saved change waits for a restart:
   `▲ Restart pcbridge to apply 2 changes` and `Restart r`.
3. **The tabs:** `Home  Jobs  Connections  Activity  Settings`, words only,
   the open one bold in accent; no line under them. They share the header's
   row, and take the next one when it is too short for everything
   (`Header.fit`, the `stacked` class). Under a tab with more than one page,
   its pages. `1` to `5` open a tab; the same number again goes to its next
   page.
4. **The footer**, also without a strip: the page's main keys, as many as
   fit, then `? Help` and `q Quit`. `?` lists every key.

### Sizes

The app puts classes on the screen (`app.py`), and every page's rules use
them: `narrow` below 100 columns (side-by-side parts stack), `tiny` below
64 (labels shorten, the section list moves above the settings) and `short`
below 28 rows (the logo and the empty lines go). A page that reads top to
bottom is one column of at most 88 cells (`.page`); one setting or fact is
an `.item`, words left and control right; a list with details is a
`.split`.

### Palette

Our own colors for accents and states; the background is
`ansi_default`, so the terminal's own background shows through.

| Token | Hex | Used for |
|---|---|---|
| accent | `#8ebaf4` | the open tab, links, the chosen segment, focus; the blue of the logo's glow |
| working | `#8ebaf4` | a running job: the same blue |
| ok | `#8bc997` | healthy, connected, done, a switch that is on |
| warning | `#dbb970` | unlocked, tunnel open, restart due, doctor warnings |
| error | `#eb8d8a` | failed, refused, errors |
| primary | `#3763a1` | the main button of a page or dialog (white text) |
| danger | `#923a37` | Lock, Stop, Revoke confirm (white text) |
| text | `#dedede` | values, the keys in the footer |
| muted | `#a8a8a8` | labels, descriptions, the key in a button |
| dim | `#949494` | hints, paths, times (4.8:1 on `#292929`) |
| button | `#3d3d3d` | a default button, the open page (hover `#4d4d4d`) |
| selection | `#373737` | the cursor row, a chosen segment (hover `#303030`) |
| rule | `#424242` | borders |
| panel | `#222222` | dialogs and menus |
| input, box | `#1d1d1d`, `#1b1b1b` | inputs; output, diffs and the journal |
| banner | `#41361f` with `#e9ce94` text | the restart notice |

The grays have no tint: over a neutral or colored terminal background a
bluish chip looked like another program's. There is one accent, and the
states share its lightness and strength (OKLCH L 0.74 to 0.80, C 0.10 to
0.12) so none shouts. Color means a state or something to click; a kind, a
key or a tag is gray.

States never rely on hue alone; each has a glyph too: `● ✓` ok,
`◇ ▲ ◉` attention, `✕` error, `⠹` (a spinner) working, `◆ ○ ⊘ ·` off,
locked or cancelled.

Buttons are one line high, compact, with the key after the label in a
quieter gray (`Restart r`). Kinds: default, primary, danger, a link
style (accent text, no background, ends in `›`) and a quiet danger style
for a row action (`Revoke`, red text, no background).

### Controls, one per setting kind

`pcbridge/settings.py` already knows each setting's kind; the screen uses
it.

- **bool:** Textual's own `Switch` on one row. On: the slider sits right, in
  ok green. Off: left, in gray. Space toggles.
- **choice:** a segmented picker on one row, the chosen segment bold in
  accent on the selection color; `‹ choice ›` where the row is too narrow. `←` `→`
  move.
- **int:** `− 90 s +`, the value right-aligned in an input-colored cell,
  with the unit; `+` `−` step, digits type. The allowed range is printed
  under it (`default 90 s · 10 s to 600 s`). The bounds come from the
  settings schema; where the schema has none, none is
  shown.
- **str:** a one-row input with an accent underline when focused.
- **secret:** `✓ set · hashed` and a `Replace…` button that opens the
  password dialog. A secret is never shown.

In All settings the key in use also shows its default, its range and when a
change applies (`RESTART_NONE`, `RESTART_DAEMON`, `RESTART_CLIENTS`).

### The logo

**The wordmark**, on Home, when the terminal has at least 64 columns and 28
rows; in a smaller one the space goes to the content. It is drawn
with half blocks (`▀` `▄` `█`): one cell holds two pixels stacked,
the upper half in the cell's foreground color and the lower half in its
background color, so a pixel is close to square. The letters are a bold
pixel font, strokes two pixels wide:

```
p        c        b        r       i   d        g        e
......   ......   ##....   .....   ##  ....##   ......   ......
......   ......   ##....   .....   ..  ....##   ......   ......
#####.   .#####   #####.   ##.##   ##  .#####   .#####   .####.
##..##   ##....   ##..##   ####.   ##  ##..##   ##..##   ##..##
##..##   ##....   ##..##   ##...   ##  ##..##   ##..##   ######
##..##   ##....   ##..##   ##...   ##  ##..##   ##..##   ##....
#####.   .#####   #####.   ##...   ##  .#####   .#####   .#####
##....   ......   ......   .....   ..  ......   ....##   ......
##....   ......   ......   .....   ..  ......   #####.   ......
```

Rows 0-1 are the ascender, 2-6 the x-height, 7-8 the descender. Letters
are joined with one empty pixel column: 50 pixels wide, 9 high. With the
glow margin (3 pixels on every side) the logo takes
**56 columns × 8 rows**, centered at the top of Home.

**Color.** The word is one piece, not split into "pc" and "bridge": a
soft horizontal gray gradient, light at the left to darker at the right,
with a slight darkening toward the bottom (mix 16 % toward
`rgb(78,78,78)` at the last pixel row). The state tints the gray and
adds a glow:

| State | Letters, left → right | Glow color | Ring alphas (distance 1, 2, 3) |
|---|---|---|---|
| idle | `rgb(222,222,222)` → `rgb(128,128,128)` | none | 0, 0, 0 |
| active | `rgb(232,238,247)` → `rgb(142,160,188)` | `rgb(92,142,214)` | 0.46, 0.24, 0.09 |
| error | `rgb(247,230,229)` → `rgb(186,140,138)` | `rgb(214,92,90)` | 0.44, 0.22, 0.08 |

The glow is cell backgrounds: every empty pixel within 3 pixels of a
letter pixel (Chebyshev distance) takes the glow color at the ring's
alpha.

- Idle: nothing running. Active: a tool call or a job is running. Error:
  the last call failed; it clears 60 s after the last error.
- Under the logo, one line: `Ready` (muted), `● claude is working · 2m 14s`
  or `● Codex is using screen_capture` (working), `✕ ui_click refused ·
  12 s ago` (error), or the update's progress.
- Hover brightens the whole logo a little.

**Click reactions.** Each click plays one reaction, picked at
random from five, never the same one twice in a row. **While one runs,
further clicks are ignored**, so a reaction always finishes. It runs at
about 30 frames per second only while it lasts; an idle logo uses no
timer. With progress `p` from 0 to 1 and `env = sin(π·p)`:

| Reaction | Length | What changes |
|---|---|---|
| pulse | 1.2 s | ring alphas × (1 + 1.3·env) plus (0.30, 0.16, 0.08)·env, so even idle glows briefly; letters mix 15 %·env toward white |
| sweep | 1.0 s | a light band crosses the letters left to right: center at `-6 + p·(width+12)` pixels, letters within 4 pixels mix up to 75 % toward white |
| flow | 1.6 s | the gradient travels: position `t` becomes `tri(t + 2p)`, where `tri` is a triangle wave of period 2, so it ends where it started |
| wave | 1.3 s | each pixel column moves up or down by `round(sin(x·0.45 − p·3π)·1.4·env)` pixels, a half cell at a time |
| sparkle | 1.4 s | empty pixels within the glow margin light up at random (about 12 %·env of them each 90 ms), in a light version of the state color |

### Home

The logo and its line, then rows with a name, a value and one action:

- **pcbridge**, only when something is wrong: not running (`Start`), a newer
  version installed than running (`Load it`), a config that does not load.
- **Apps** (their names, `Manage ›`), **Remote** (`Off` or `◉ On`, and how
  many apps are signed in, `Manage ›`).
- **Health**: `✓ Everything works`, or `▲ 2 warnings` with `Show`, which
  opens the findings in full with `Fix f` or what to run.
- **Running**, only while a job runs: up to five, each opens Jobs.
- **Recent**: the last five actions, each opens Activity.

### Jobs

`Recent | Running | All`, a table (state, prompt, agent, time, id), and the
selected job: prompt, a dim line (when, by whom, model, folder), the output
following while it runs, `Cancel c`, `Full output o`, `Copy session id`.
Cancel asks inline. Which agents may run is a setting, so it is in Settings.

### Connections

- **This computer:** a table (switch, app, state), the ones that are not
  installed last. The selected app shows what a change would write, from
  `connect --dry-run`, then `Connect` or `Disconnect space`, `Update u` for
  an old entry, and after a change the reminder to restart the app.
- **Remote:** the switch with what it means, the address with `Copy y`, the
  password with `Replace… p`, the tools remote apps get, and the signed-in
  apps, each with `Sign out` that asks inline. How to connect an app shows
  while none is signed in. `Clean up` shows only when there is something to
  clean up.

### Activity

- **Actions:** pickers for the kind and the app, a table (time, app, kind,
  what, result) by day, a page at a time. Enter opens the entry as written.
- **Logs:** `● Live f` or `❚❚ Paused f`, the level, `Find`, and the journal
  in a dark box, wrapped. New lines collect behind a button while paused.

### Settings

- **Desktop** and **Agents:** `.item` rows that save at once. The panel icon
  row shows only on GNOME, which has that setting.
- **Tools:** the tool set, search, `All | On | Off`, the list and the
  selected tool's hints, description and parameters.
- **All settings:** the sections, their keys with a typed control each,
  `Search`, `Only changed`, and `Discard` and `Save ^s` while something is
  unsaved. `●` marks an unsaved key, `◦` one that differs from its default.

### The command palette (`Ctrl+P`)

Our own screen, 84 columns wide or as wide as the terminal, over the dimmed
page. A search line with `N of 30` at the right, then four groups, each row
with a glyph, the name bold, a muted description and the key at the right:

- **Go to:** every page.
- **Run now** (read-only, shows the output; glyph `▶`): status, doctor,
  clients, keep-awake, lock; tools, logs and remote status open their page.
- **Asks first** (changes state; glyph `?`): restart, update, stop, unlock,
  remote start, remote revoke --all, connect, report. Choosing one replaces
  the list with the question, its consequence and `Cancel esc` / the action
  `enter` (danger for stop and revoke).
- **Opens a dialog** (glyph `…`): set auth.password, setup, uninstall.

`serve`, `stdio`, `ui` and `list` are not offered. **lock is in Run now,
not Asks first**: the Commands bullet above lists it as asking, but the
safety rule says locking never asks, and the rule wins.

**The output view:** `$ pcbridge doctor` and `✓ exit 0 · 1.8 s` at the
top, the output in a dark box with the command's own colors (ok lines
green, warnings amber, fix lines dim), then `‹ Commands esc`, `Copy
output y`, `Run again enter`. It runs in a worker.

### Dialogs

All four share one frame: 66 columns wide, a rounded border (warning tint
for a question that unlocks, danger tint for one that destroys), a white
bold title, muted text, buttons right-aligned with their keys.

- **Confirm** (from the `l` key, unlocking asks): "Unlock desktop control?",
  `For` with the duration picker, the consequence ("It locks after 90 s
  without agent input, at the latest in 2 h. l or Lock now closes it
  again."), `Cancel esc` and `Unlock for 15 min enter`.
- **Shown once:** "The new remote password", "Type it on the approval page
  when a remote app connects.", the secret large and bold in an accent
  frame, `Copy y` with `✓ Copied with wl-copy` (or the OSC 52 note), the
  dim "This is the only time it is shown: only its hash is stored, so it
  cannot be read back, only replaced.", a checkbox `[ ] I saved it in a
  password manager`, and `Done enter`, disabled until the box is ticked.
  No Escape, no timer.
- **Login password:** "First, your login password", "Whoever sets the
  remote password gets remote access, so it must be you: the login
  password of USER.", a labeled password input, the error line
  (`wrong_login()`), `Cancel esc` / `Continue enter`. Checked through PAM
  in a worker, as today.
- **Remote password:** "Replace the remote password", `Generate a
  passphrase, six words g` (primary), a rule `or type your own`, `New`
  and `Again` inputs with live checks at the right (`9 of 12` warning or
  `✓ 14 chars`; `✓ same` or `✕ differs`), the checkbox `[x] Also sign out
  the 3 apps that hold tokens; a new password does not end their
  sessions` (ticked by default, replacing the second dialog), `Show`/
  `Hide`, `Cancel esc`, `Set the password enter` (disabled until both
  checks pass).

### Building it in Textual

- One `ContentSwitcher` holds every page; the tabs and the pages of a tab
  are `Segmented` pickers in the header. `app.panes` holds the pages by id,
  and `app.open_page` takes a page's id.
- The footer is our own widget: Textual's `Footer` cannot right-align
  `? Help` and `q Quit`, nor leave out the keys that do not fit.
- The logo renders a `Strip` per row: for each cell, `▀` with the upper
  pixel as foreground and the lower as background. A `set_interval(1/30)`
  runs only during a reaction.
- The glow's alpha needs a background to blend against, and the screen's
  background is `ansi_default`, which Textual cannot read. Blend against a
  fixed dark base (`#1b1b1b`) and accept slightly visible cells on a
  light or colored terminal background, or blend against the terminal's
  background when it can be queried (OSC 11). Decide by trying both on
  the maintainer's green theme.
- Slow work stays in workers: status, doctor (and each fix), restart,
  update, lock, unlock, the clients' states, the audit pages, the
  journal.

## Facts behind it

- The glow's base: the UI asks the terminal for its background (OSC 11)
  before Textual starts and blends over the answer, falling back to
  `#1b1b1b` when there is none. Over a fixed `#1b1b1b` every glow cell
  showed as a dark halo on a colored terminal background.
- The int bounds are `settings.BOUNDS`, only what `config.py` enforces,
  each checked against the loader by `test_settings_bounds.py`.
- The panel icon is the GNOME extension's own GSettings key
  (`desktop/panelicon.py`), not a `config.toml` key, so it is in
  Settings › Desktop and not in All settings.
