# Native capture session

How `pcbridge-native` captures the screen through a Mutter ScreenCast
session (`rust/crates/pcbridge-native/src/platform/linux/session.rs`,
`capture.rs`, `pipewire_source.rs`; rules in `pcbridge-core::frame`). It is
the only capture path: the Python counterpart (`screencast.py` with its
GStreamer helper) and gnome-screenshot were removed after 2.8. The shot and
coordinate contract stays in `capture.py`.

The session opens with `capture.session_open` when `desktop_unlock` runs (so
GNOME's sharing indicator appears with the grant), or at the first
`screen_capture` when it could not open then. A window capture is a region
of its monitor's frame: GNOME's extension (`FocusedWindowFrame`, since 2.8),
KWin or Hyprland names the window and its box.

On KDE Plasma there is no session: each `capture.frame` is one call to
KWin's `org.kde.KWin.ScreenShot2.CaptureScreen` (`kwin_screenshot.rs`),
native resolution, the pointer included when asked, the raw `QImage`
written to a pipe the helper hands over. KWin answers only a program that a
`.desktop` file with `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`
names as `Exec`; pcbridge installs one for the helper's full path.
`capture.session_open` answers `not_needed`, and the backend is
`linux.kwin.screenshot2`. KWin's alpha channel is blending residue, so the
formats 4-6 (RGB32, ARGB32, ARGB32 premultiplied) are all read as BGRx.
Measured: 7-12 ms a frame from KWin, 49-80 ms through the helper with the
PNG (debug build).

## Hyprland image-copy capture

The native helper uses `ext_image_copy_capture_v1` with
`ext_output_image_capture_source_manager_v1` in the selected Wayland session
(`image_copy.rs`). Each request creates a fresh source/session and captures
its first frame, with bounded private SHM storage and an absolute deadline.
The exact grant, lock, idle, current output coverage, and cancellation
generation are checked before and after protected work. Output transforms
are normalized before PNG encoding. No external screenshot process is used.

`capture.session_open` checks the protocols and returns `not_needed`.
Read-only capabilities discover registry globals without creating a capture
session, allocating an image buffer, or opening a desktop grant. Missing
protocols report `BACKEND_UNAVAILABLE`; old helpers cannot fall back to a
legacy on-demand path. The backend is `linux.hyprland.image-copy`.

Python uses the shared cropping, scaling, metadata, and coordinate mapping.
Focused-window shots crop the visible region on its center output and
revalidate exact identity and geometry. Publication captures one lease token,
checks it and current outputs before each PNG/metadata link and at completion,
and withdraws newly published artifacts if validation fails. A separate
read-only capability helper cannot bind the later capture helper to a missing
grant. Scoped VM acceptance and GNOME/KDE regression results are in
[measured facts](../dev/measured-facts.md#hyprland-release-scope-and-limits).
Physical connectors and hotplug remain unmeasured.

## Why a session

On GNOME 46 the only silent way to take a screenshot is **screen sharing**:
`gnome-screenshot` and the XDG portal flash and play a sound, and
`org.gnome.Shell.Screenshot` answers "Access denied". Sharing has no flash
because the system treats it as video, not a photo.

Sharing means a session: `CreateSession` -> `RecordMonitor` per connector ->
`Start`, and each connector's PipeWire node id arrives later in a
`PipeWireStreamAdded` signal.

## State machine

```text
Closed ──open()──► Starting ──► Ready ──stop()──► Stopping ──► Closed
                      │                              ▲
                      └────── error ──► Stopping ─────┴──► Failed
```

`Failed` is its own state: like `Closed` it holds nothing in the compositor,
but it remembers **why**. `stop()` clears it to `Closed`. `Starting` and
`Stopping` are real states because a session that fails while starting has
already created compositor resources. The last 16 transitions are kept for
diagnosis (`history()`).

## Start order and what each step guarantees

1. **Gate** (`checkpoint`): is the grant still valid, before touching the bus.
2. `CreateSession`.
3. Per connector: **gate**, then `RecordMonitor`. A revoke before the second
   monitor closes what was created for the first.
4. **Gate**, then `Start`.
5. Wait for the nodes (`STREAM_TIMEOUT`, 10 s), matched by **stream object
   path**, not by arrival order.
6. **Gate**: a revoke that came while waiting must not produce `Ready`.

Any failure stops everything created so far and lands in `Failed`, except
when the connection itself is lost: `Stop` on a dead socket only adds a
second error.

**Why match by stream path.** Measured over 11 runs (2026-09-12): PipeWire
node ids are recycled and their order is not stable (the same request got
`[83, 82]` once and `[69, 72]` another time). "The first signal belongs to
the first monitor I recorded" would silently capture the wrong screen. Each
`RecordMonitor` returns its stream path, and matching uses it.

**Early signals.** The signal subscription is made in `connect()`, before any
session exists, with one match rule for the whole `Stream` interface, so an
announcement between `RecordMonitor` and the first wait is not lost. Other
clients' announcements reach us too; unknown paths are skipped, not errors.

## Five things close a session

| Trigger | Path |
|---|---|
| Revoke | lease watchdog -> `FailClosed` -> `SessionHandle::close_fail_closed` |
| Screen lock (or unknown lock state) | lock watchdog -> the same path |
| No node arrived (timeout) | `MissingStream` -> clean stop -> `Failed` |
| Host EOF / process death | `Drop` -> `Stop` |
| Lost compositor connection | `BusError::Lost` -> local close, no `Stop` |

**Why a flag plus gates.** The watchdog cannot wait for the session lock: the
start it wants to interrupt may hold that lock for the whole stream timeout,
and a fail-closed signal that waits ten seconds is not fail-closed. So the
watchdog raises `FailClosedFlag` first, then *tries* the lock; if it is busy,
the call in flight cancels itself at its next gate. The flag is an
interruption, not an authorization: `open()` clears it on entry and asks the
gate, otherwise a screen lock (which ends when the user returns) would latch
the session closed forever. A poisoned mutex counts as closed: a panic
somewhere is no reason to keep sharing the screen. `try_lock` also avoids
re-entrance: the gate consulted during a start is `Lifecycle`, which on a
revoke tells registered resources to close, possibly from the very thread
that holds the lock.

## Differences from the Python helper

Kept as the record of why the session is built this way; `screencast.py`
was removed after 2.8.

| | `screencast.py` | here |
|---|---|---|
| A different monitor set requested | answers `already: True` and **keeps the old set** | rebuilds |
| Pointer mode change | separate `ensure_cursor` | the same `open()` path, returns `Recreated` |
| Signal subscription | after `RecordMonitor`, by stream path | in `connect()`, by interface |
| Node matching | by stream path | by stream path |
| Authorization gate | none (the helper knows no grant) | `SessionGuard` at every step |

D-Bus timeout for session methods: **10 s** (the value the Python helper,
the only measured implementation of this sequence, uses), not the 200 ms of
`GetActive` / `GetIdletime` / `GetCurrentState`, which only read a value.

Measured (2026-09-12, real Mutter, two monitors, 11 runs, bus connection
excluded): `open` 2.6-4.8 ms (mean 3.6); reuse 0.003-0.007 ms (no bus call);
pointer-mode change (stop + full rebuild) 3.8-6.4 ms; `stop` 0.8-1.4 ms. The
Python helper's pointer-mode change was logged at ~113 ms, including its JSON
round trip. No Session object was left under `org.gnome.Mutter.ScreenCast`.

## Frames and PNG

**Order matters.** A PipeWire frame arrives as memory the producer still
owns; whatever happens before returning the buffer, the compositor waits for.
Encoding 1920x1080 as PNG takes tens of milliseconds of CPU. So the split is
structural: `FrameSource` returns an owned `RgbaFrame` (already converted,
buffer already returned) from the process callback, and the worker detaches
the stream as soon as it has the frame, from the loop and **never inside
the callback**. An early version disconnected in the callback, because a
disconnect asked for through the control channel waited 2001 ms behind
continuous callbacks; that crashed libpipewire 1.6.9 right after the
callback returned (SIGSEGV, measured in the Arch VM with GNOME 50.5). The
screen history follows the same rule: a broken stream asks the loop to stop
it.

**Three traps that give a silently wrong answer:**

1. **`x` is not alpha.** The fourth byte of `BGRx`/`RGBx` is undefined; copying
   it into alpha gives a fully transparent PNG when the producer writes zero:
   valid, and empty.
2. **The stride is not width times four.** Rows are padded; reading the buffer
   as one block shifts each row further right.
3. **Size limits come before allocation.** A header claiming 60000x60000 is
   refused while it is still a number: a 4-byte buffer with a 3.6-gigapixel
   request returns `TooManyPixels`, not `BufferTooSmall`.

**Freshness is not frame identity.** The sequence/timestamp and their source
are reported, but they do not answer "is this frame newer than my request":
comparing the producer's PTS with our clock would be an unmeasured
assumption. Each frame is stamped with a local monotonic `Instant` on arrival;
older ones are dropped and counted (`stale_frames`). The frames of this path
carry no `SPA_META_Header`, and `pw_stream_get_time_n().now` is 0 on this
node, so the identity is a local counter and nanoseconds since the source
started (`source_monotonic_clock`); with the metadata it would be carried as
is (`spa_meta_header`). Corrected on 2026-12-12: the header is missing
because this path does not ask for it, not because Mutter has none. Asked
for it in `SPA_PARAM_Meta`, Mutter on GNOME 46 sends a PTS with every frame,
but a sequence number that is always 0, so the header alone must not become
the identity
([measured facts](../dev/measured-facts.md#continuous-capture-and-the-recording-format-2026-12-12)).

| Limit | Value |
|---|---|
| Frame wait | 8 s (as the Python helper; an MCP call may not exceed 110 s) |
| Largest frame | 32 million pixels, checked before allocating |
| IPC payload | 128 MiB (`MAX_PIXELS * 4 <= MAX_BINARY_BYTES` is checked at compile time) |

**The PipeWire source** keeps `MainLoop`, `Context` and `Core` on one
dedicated thread for its lifetime; only owned RGBA8 frames cross the thread
boundary (a two-slot channel). Format negotiation offers only
BGRx/RGBx/BGRA/RGBA with real SPA enums; unknown formats, DMA-BUF that cannot
be CPU-mapped, negative strides and broken or missing chunks are refused. The
**`Stream` is created per capture** (see the wrong-monitor bug below). Aiming
at a node by its id is deprecated in libpipewire (`target.object` wants the
node's `object.serial`, Mutter reports only the id); a fresh stream + id
picks the right monitor on PipeWire 1.0.5 / WirePlumber 0.4.17, and
`each_connector_gets_its_own_monitors_frame` checks it on every live run. If
an upgrade breaks it, read the node's `object.serial` from the registry.

The encoder is the `png` crate, not `image`: `image` with only its png
feature still pulled in color management and four more crates (15 direct
dependencies against 8). Frames are encoded with fast compression: the
intermediate PNG is decoded by Python immediately, and this took the native
frame call from 525 ms to 98 ms (445 ms -> 17.5 ms encoding).

## The Python side

Where the frame comes from moved into the helper; nothing else did.
Cropping, scaling, the PNG sent to the client, shot ids, both search
directories, the shot record and every coordinate conversion stay in
`capture.py`: a shot id is how a later `mouse(shot=…)` finds the offset and
scale, and keeping that ledger in two languages is how clicks end up on the
wrong screen. `NativeScreenCast` is the handle `capture.py` takes frames
from (`is_open`, `start`, `ensure_cursor`, `capture(connector, path)`,
`close`).

There is one capture provider (`RustCaptureProvider`), built once with the
runtime. Without a helper it is still that provider, and every capture
refuses with the reason and the fix (`NATIVE_NOT_FOUND`, see
[packaging.md](packaging.md#discovery)). `[native] capture` takes `auto` or
`rust`, both the helper; an old `"python"` is read as `auto` with a
warning, and an old `[desktop] capture_backend` line is ignored with a
warning.

- **`taken_at` is each frame's own arrival time**: in an `all` capture the
  monitors are read in turn, hundreds of milliseconds apart, and the stamp
  drives the staleness check. A stamp more than a second in the future is
  ignored; it would silently disable that check.
- **Typed refusals pass through.** The helper's REVOKED, DISPLAY_CHANGED,
  FRAME_TIMEOUT… reach the caller with their code (they used to become
  `BACKEND_UNAVAILABLE`; see [verification-linux.md](verification-linux.md)).

### Publishing: all or nothing

Images and records are produced in a hidden, mode 700 staging directory
inside `out_dir` (raw frames too; not `/tmp`). When every target is ready they
are published with **hard links** (`os.link` fails if the target exists,
unlike `os.replace`): PNGs first, records last, so a record never points at a
missing image. A new id must be free in **every** directory `shot=` searches,
or a new suffix is drawn (at most 16 tries); if another process takes the
name between check and publish, this attempt's links are undone. The
`pcb-shot --out` record copy is part of publishing. Abandoned staging
directories older than 10 minutes are swept. Before, a failure on the second
monitor left the first monitor's picture findable by `shot=`, a suffix
collision could overwrite another capture's record, and a killed capture
could leave a full-resolution image where no sweep looked.

### Delivery: undecodable is not success

`screen_capture` checks every image before sending it: PNG signature, IHDR
and **the scaled size in the record**. A mismatch is `isError=true` with
`IMAGE_DELIVERY_FAILED`; the text names the capture that did not arrive, the
others are still sent, and `structuredContent.shots` lists every id. The size
check matters because the client sends back the pixel it saw with `shot=` and
the server applies the recorded scale. The text block always comes first and
states the image order; `computer_batch` trims only its own report, never the
last step's capture text.

## The wrong monitor: found and fixed (2026-09-13)

Comparing native and old captures of the same monitor (native, old, native),
the left monitor matched (99.993 %, native/native floor 99.989 %) and the
right one only **26.92 %**, while the two native frames of it matched each
other at 99.916 %. The native "right monitor" was the left monitor. An order
experiment on a fresh helper isolated it:

| Order | Before (one stream reconnected) | After (a stream per capture) |
|---|---|---|
| DP-3, DP-4, DP-3, DP-4 | DP-4 requests showed **DP-3** | 4/4 correct |
| DP-4, DP-3, DP-4, DP-3 | DP-3 requests showed **DP-4** | 4/4 correct |

A reconnected stream **stayed on the node it first connected to**; the
connector-to-node mapping was right, the stream did not follow it. No test had
caught it: every live test read only the **first** monitor, and the MCP live
test checked size, PNG and color count of two images without noticing they
showed the same screen. The native path was not the default yet; had it been,
`monitor=2` would have shown the left monitor and a `shot=` click from it
would have landed on the right one.

Now `each_connector_gets_its_own_monitors_frame` reads the second monitor
first, then the first, then both again (same monitor >= 90 %, different < 99 %;
measured 100.00 %, 99.93 %, 26.92 %), and reverting to the single stream turns
it red. The MCP live test compares the monitor images pairwise. Its
precondition: the two monitors must show different content (a panel or one
window is enough).

## Measured end to end

- Single frames (2026-09-12, 10 real 1920x1080 frames in five sessions, every
  PNG decoded, not black, alpha 255, sequence and timestamp increasing): wait
  52-83 ms, encoding 32-53 ms. A second session measured encoding ~50 %
  slower in a narrow band (load average 3.02, governor `powersave`): read a
  single session's band as one sample, not the machine.
- Through the real protocol with a grant in a temporary state dir: a
  421 034-byte PNG, exactly `binary_len`, 1920x1080, a real desktop (5786
  distinct colors); a wrong `grant_id` -> `REVOKED`, clean exit, no Session
  left. `capture_frame_ipc_live.rs` automates this with every refusal type,
  checks that a refusal carries no payload and that the helper still delivers
  afterwards; breaking `matches_token` turned it red.
- MCP over real stdio with `rust` forced, Python GI blocked and
  `gnome-screenshot` unusable (measured while the Python paths still
  existed): two 1536x864 images decoded by the client, the
  two monitors 26.24 % alike (different screens), records matching the
  decoded size; after `desktop_lock` a safety error and no image; nothing
  left afterwards (no helper, no Mutter session, no staging directory).
- A debug helper spent ~1755-1811 ms encoding per monitor; release ~200 ms.
  With Python's `optimize=True` removed and fast helper encoding, two monitors
  through MCP take ~789 ms ([verification-linux.md](verification-linux.md)).

## Tests

- `tests/contracts/test_shot_artifacts.py`: all-or-nothing publishing,
  no overwrite (search dirs, existing PNG, the check/publish race, the record
  copy), sweeping staging dirs, the delivered block byte-identical to the
  published PNG.
- `tests/integration/test_mcp_capture_delivery.py`: a real MCP client decodes
  the base64 and compares fixture pixels over memory, real stdio pipes and
  HTTP (an expired link is 404); an undeliverable image is an error; a long
  batch report keeps the id lines. The live class needs
  `PCBRIDGE_TEST_CAPTURE=1`.
- `rust/crates/pcbridge-native/tests/capture_session.rs` (fake bus): early and
  foreign signals, missing stream, partial start failure, double start/stop,
  revoke during start, lost connection, `Drop`, the watchdog flag, re-entrance
  through the gate, the `Lifecycle` registration. Breaking `abort`'s `Stop`,
  the last gate or `Drop` turned 6 tests red.
- `rust/crates/pcbridge-core/tests/frame_conversion.rs`: padded stride,
  non-zero chunk offset, truncated buffer, channel order, alpha, overflow,
  zero size, PNG round trip; expected bytes written by hand, never recorded
  from the converter.
- `rust/crates/pcbridge-native/tests/capture_worker.rs` (fake source): stale
  frame, timeout, cancel, revoke, broken buffer, failed attach, SPA format
  mapping, identity source, a complete `detach` on every error path.
- `rust/crates/pcbridge-native/tests/ipc_protocol.rs` (test harness): the PNG
  travels without base64 with exact `binary_len`; exact decoded pixels.
- `rust/crates/pcbridge-core/tests/recording.rs`: the tile comparison, the
  change index and its glow rule, whole or difference per tile, the history's
  time and byte limits, every frame decoded back to its exact bytes.
- `rust/crates/pcbridge-native/tests/screen_buffer.rs` (fake bus, fake
  source): open, reuse and rebuild; revoke, expiry and lock through a real
  `Lifecycle`; a revoke while the streams start; a broken stream; a source
  that refuses; `Drop`. The recorder's own tests stall its worker and check
  that the skipped frames lose no change.
- `rust/crates/pcbridge-native/tests/buffer_ipc.rs` (test harness):
  `capture.buffer_*` over the pipe: the index lines, a frame's exact pixels,
  another grant and an expired one reading nothing.
- `capture_frame_live.rs`, `capture_session_live.rs` (skip without
  `PCBRIDGE_TEST_CAPTURE=1`): the real Mutter method names, signatures and
  signals, two frames through one session, the per-connector check. The
  sharing indicator appears while they run.

## The screen history

Stage V1 of [the recording plan](../dev/screen-recording-plan.md): the last
seconds of every monitor, kept in the helper's memory while the grant is
open, with an index of what changed in each frame. The protocol is
`capture.buffer_*` ([protocol](protocol-v1.md#the-screen-history-capturebuffer_)).
GNOME streams its frames; KDE Plasma, Hyprland and X11 poll them
([below](#kde-plasma-hyprland-and-x11-polled-frames)). Code: `pcbridge-core::recording` (the format, the
comparison, the history; no I/O, no threads), `pcbridge-native::recorder`
(threads, the buffer and its requests) and
`platform/linux/continuous.rs` (the PipeWire streams).

```text
PipeWire loop thread         worker thread          request thread
FrameSink::frame  ─job─►  encode, zstd 1  ─►  History  ◄─  index, frame
(compare, copy the        (no lock held)      (short lock)
 changed tiles)
```

- **A session of its own.** A second consumer on a node that already
  streams gets no frame while the screen is still (V0: 0 in 10 s), so
  sharing the session of `capture.frame` would make screenshots time out.
  The history opens a second Mutter session and one PipeWire stream per
  monitor.
- **What a stream asks for**: `SPA_META_Header` (the presentation time;
  Mutter sends none to a consumer that does not name it), 4 buffers (16 by
  default, 8.3 MB each on a full-HD monitor), and a maximum rate. Mutter
  delivers less than it is asked for, so 15 fps is asked as 16
  (`recorder::ask_for`).
- **Time**: each frame carries Mutter's PTS (`CLOCK_MONOTONIC`, read
  through `rustix`), or the arrival where there is none or it is more than
  1 s away; the wall clock is moved back by the same distance. Within a
  monitor, time never stands still or runs back.
- **In the callback only the comparison runs**: 64x64 tiles against the
  previous frame, straight from the mapped buffer, and a copy of the tiles
  that differ (about 1 ms). Compression has a thread of its own: at full
  rate one scrolling monitor needs most of a core (V0).
- **Falling behind loses frames, not changes.** At most 8 updates wait for
  the worker. When it is behind, a frame is skipped *before* the comparison,
  so the next one still carries the change; the index says how many were
  skipped (`lost`).
- **Limits**: a time and a byte limit. A full picture starts a segment
  every 10 s (or at an eighth of the byte limit), and segments leave whole,
  so up to 10 s more than the time limit is held; neither the index nor
  `capture.buffer_frame` shows it. A full picture larger than the byte
  limit is not kept (`unkept` in the status). The byte limit counts the
  compressed frames only: the comparer's copy of each monitor (4 bytes a
  pixel), the encoder's picture (3), the PipeWire buffers and the queued
  updates come on top.
- **Every read names the layout.** The boxes are stored in frame pixels and
  converted to the global canvas with the monitors the history opened with.
  A read under another layout is refused, and a history whose layout is no
  longer the live one ends (`DISPLAY_CHANGED`) instead of answering with
  boxes at the old places. Any layout change ends it at once as well (see
  below), so a layout that changes and changes back between two reads
  cannot leave frames with the wrong boxes behind.
- **The grant's glow is not a change**: steps of up to 2 levels inside its
  strips (the depth the extension draws, in frame pixels) are left out of
  the index there and only there. The frame keeps every pixel.

### Layout changes end the history and a recording

Comparing the topology at each read misses a layout that changes and
changes back between two reads (GNOME's "Keep changes?" revert gives the
same topology id), and a recording is not read while it runs at all: a
monitor that only moves keeps every frame's size. The frames from the
layout in between would keep the original monitors' boxes, and V3's crops
cut by those boxes.

So a thread (`recorder/layout.rs`, started with the first history or
recording) listens to Mutter's `MonitorsChanged` on a connection of its own
and ends both at every signal: the history with `DISPLAY_CHANGED` (the host
opens it again at its next admitted call), a running recording with
`DISPLAY_CHANGED` in its summary, what it wrote kept. A change that lands
while one is being started finds nothing to end yet, so the dispatcher
counts the signals before it checks the layout and after the start, and
ends what it started when the count moved (`capture.buffer_open` then
answers `DISPLAY_CHANGED`). A connection that breaks counts as a change.

The other way, Mutter's config serial in the topology id, was not taken:
the Python host builds the same id from its own table, on every desktop,
with no serial, so the id would have to change on both sides and on every
backend for one GNOME signal. Ending on the signal touches nothing else.

**What ends it, fail-closed.** The buffer is registered with the lifecycle
like the session of `capture.frame`:

| Trigger | What happens |
|---|---|
| Revoke, expiry, screen lock, unknown lock state | the history is freed first, then the streams and the session go |
| The share stopped from outside, a broken stream | the stream tells the recorder, which frees the history; the loop disconnects the stream afterwards |
| A new layout, or any `MonitorsChanged` | the signal ends it at once, a read under another layout too (`DISPLAY_CHANGED`); `capture.buffer_open` opens a new one |
| A new pointer mode or setting | `capture.buffer_open` rebuilds it; the history starts over |
| `capture.buffer_close`, `shutdown`, host EOF, process death | the same as a revoke, or `Drop` |

Freeing the history never waits for the worker: a frame that is being
compressed at that moment finds no history to go into. **A stream is never
disconnected inside its own callback** (that crashed libpipewire 1.6.9 for
the on-demand source): a stream that fails only tells the recorder and posts
a stop for its own start to the loop, which disconnects it after the
callback has returned. Every stop names the start it ends, so a stop that
arrives after a rebuild leaves the new streams running, and the streams do
not reconnect to another node (`node.dont-reconnect`). Like the session of `capture.frame`, the history
does not reopen by itself after a lock: the host asks again.

## Recordings on disk

Stage V2 of [the recording plan](../dev/screen-recording-plan.md):
recordings the agent starts with `screen_record`, and clips of the screen
history. The protocol is `capture.record_*` and `capture.buffer_clip`
([protocol](protocol-v1.md#recordings-capturerecord_-capturebuffer_clip)),
on GNOME and, polled, on KDE Plasma, Hyprland and X11. Code: `recorder/recording.rs` (the service, one
recording at a time), `recorder/store.rs` (the files) and
`recorder/record_requests.rs`.

```text
PipeWire loop thread         worker thread             finisher thread
FrameSink::frame  ─job─►  encode, zstd 1  ─►  FileStore  ──end──►  stop streams,
(compare, crop, copy      (no lock held)      frames.bin           complete the files,
 the changed tiles)                           index.jsonl          stop the session
```

- **The same path as the history, into a file.** `Recorder` is generic
  over where the frames go (`FrameStore`): the history keeps them in memory
  within its limits, `FileStore` appends them to `frames.bin` and their
  index line to `index.jsonl`. The format is the history's: lossless, the
  64x64 tiles that changed, zstd level 1, a full picture every 10 s per
  monitor so that a frame is rebuilt from at most 10 s of blocks.
- **A session of its own.** A recording asks for every frame the
  compositor paints (or a rate), the history for 16 a second; one session
  cannot do both, and a second consumer on a node that already streams gets
  no frame while the screen is still (V0). So a recording opens a third
  Mutter session, besides the one of `capture.frame` and the history's.
- **A region** is a part of one monitor on the global canvas. The sink
  crops each frame to it before the comparison (scaled to the frame's
  pixels, rounded outwards), so only that part is compared, stored and
  indexed, and its boxes are written on the global canvas. The glow rule
  applies only when the region reaches into the glow's strips.
- **Boxes are written as they come**, converted with the layout the
  recording started with, so any layout change ends it with
  `DISPLAY_CHANGED`: Mutter's `MonitorsChanged` (also a monitor that only
  moves, which the stream does not see), or a frame of another size.
- **Time** is the history's: Mutter's PTS, milliseconds since the start.
  The duration is checked against the frames' own time and, while none
  come, every 100 ms, so a recording on a still screen still ends on time.
- **The limits are checked before a frame is written**: the byte limit of
  the recording, the room left under the limit of all recordings (the host
  computes it from what is on disk) and, once a second, the disk's free
  space. A frame that would cross one is not written, and the recording
  ends saying which.
- **Writing**: buffered, handed to the kernel every 100 ms and before
  `capture.record_status` or `capture.record_frame` answer, so the files
  show what the status counts. At the end both files are synced and the
  summary is replaced in one rename. A helper that is killed leaves a
  summary that still says `recording` and an index readable to its last
  whole line.
- **Ending.** From outside (a stop, a revoke), the worker first writes the
  frames already taken (at most 8), then lets go; at a limit it lets go at
  once. Either way the store goes to the finisher thread, which stops the
  streams of this start only, completes the files and stops the Mutter
  session, so the sharing indicator goes with the recording. The PipeWire
  thread, the worker and the lifecycle watchdog all end recordings, and
  none of them waits for a file or a D-Bus call. `capture.record_stop`,
  `shutdown` and the end of the process wait for the files, 5 s at most.
- **A clip** takes the history's frames of the last `seconds`, per
  monitor back to the full picture they build on (`History::clip`; the
  blocks are shared, not copied), and writes them in the same format, the
  ones from before the clip marked `before`. It is written while the
  request waits, and nothing is left behind when it does not fit.

**What ends a recording**:

| Trigger | `end.code` |
|---|---|
| its duration, the ceiling | `DURATION`, `CEILING` |
| its byte limit, the limit of all recordings, the disk's floor | `SIZE_LIMIT`, `TOTAL_LIMIT`, `DISK_FLOOR` |
| revoke, expiry, screen lock, unknown lock state | the lifecycle's code (`REVOKED`, `SCREEN_LOCKED`, ...); what it recorded is kept |
| `capture.record_stop` | `REQUESTED` |
| `shutdown`, host EOF, `Drop` | `HELPER_STOPPED` |
| the share stopped from outside, a broken stream | `STREAM_ENDED` |
| `MonitorsChanged`, a frame of another size | `DISPLAY_CHANGED` |

## Reading frames back (`screen_frames`)

Stage V3 of [the recording plan](../dev/screen-recording-plan.md). The
helper adds no method for it: `screen_frames` reads the history through
`capture.buffer_status`, `capture.buffer_index` and `capture.buffer_frame`,
and a recording through its `index.jsonl` and `capture.record_frame`. What
is picked, cropped and scaled is decided in Python
(`pcbridge/desktop/frames.py`, tested without a screen):

- **A frame stays on the screen until the next one of its monitor** (Mutter
  sends one only when something is painted), so the frame "at" a time is the
  last one painted at or before it.
- **Changes** are frames whose `boxes` touch the scope: the region when one
  is given, else the monitor, else everything. They are grouped into bursts
  (frames less than 250 ms apart). Within the frame budget come, in order of
  need: the frame before the first change, each burst's largest change
  (largest bursts first), then each burst's last frame, and with the room
  left, changed frames spread evenly over the bursts (a long animation is
  one burst); returned in time order.
- **Crops** use the one coordinate space: the region is turned into a global
  box by `capture.to_global()` (through `resolve_region`), then into the
  frame's pixels with the `desktop_rect` and `pixel_size` the helper sends
  with it, rounded outwards. A region must lie inside one monitor that the
  source recorded.
- **The budget**: at most 12 pictures an answer; together at most four
  full screenshots of pixels (`screenshot_max_pixels`, shared out) and
  6 MB of PNG, each picture at most 1.5 MB, scaled down until it fits. The
  byte share is spread over the pictures still to come, so later frames get
  smaller rather than left out. A contact sheet is one picture of up to 24
  frames within 2048 px and 3.1 megapixels, each labeled under it with its
  time and number.
- **Waiting for a change** reads the history's new index lines every
  100 ms and never a picture until it returns. "Stopped" is counted on the
  wall clock from the last change, since a still screen sends no frames.

## Exporting a recording as MP4 (`export-frames`)

Stage V4 of [the recording plan](../dev/screen-recording-plan.md).
`screen_frames(mode="export")` needs an encoder that the helper does not
have and should not carry, so the helper only decodes:
`pcbridge-native export-frames <dir> <track> <fps> <start_ms|-> <end_ms|->`
([protocol](protocol-v1.md#command-line)) reads one track of a recording on
disk and writes raw RGB pictures to its stdout, which is ffmpeg's stdin.
The daemon runs the pair as a job (`pcbridge/desktop/export.py`); the
pictures never pass through Python.

- **A constant rate.** One picture every `1000 / fps` ms from `start_ms`
  to `end_ms`, each the frame on the screen at that moment: the last one at
  or before it, or the first one for a moment before any. A still screen
  repeats one picture, which the encoder makes almost free, and the
  recording's own timing is kept.
- **In order, once.** Decoding starts at the last full picture at or before
  `start_ms` and applies each stored frame once (`Rebuilder` in
  `pcbridge-core`). `capture.record_frame` rebuilds a frame from its full
  picture every time, up to a 10 s segment per frame, and encodes a PNG.
- **No grant, no screen.** It reads files on disk and shows them to no one;
  the daemon asks for the grant before it starts an export. It opens no
  session bus, PipeWire stream or state directory.
- **The reader may stop.** When ffmpeg closes the pipe (its `-fs` size
  limit, or a failure), the helper stops writing and still exits 0; its
  summary on stderr, one JSON line (`width`, `height`, `pictures`,
  `planned`, `decoded`, `stopped_early`), says how far it got.

Cropping, scaling (to 1920 pixels at most, both sides even) and the
conversion to 4:2:0 are ffmpeg's filters. Which encoder runs is decided in
Python, by encoding a test picture with each candidate.

## KDE Plasma, Hyprland and X11: polled frames

Stage V5. GNOME hands the helper a PipeWire stream of what Mutter paints.
The other desktops have none that pcbridge can use without a dialog: KWin's
`zkde_screencast_unstable_v1` is not offered to an unauthorized client,
X11 has no stream at all, and Hyprland's image-copy session is opened per
frame by the code `screen_capture` uses. So there the history and the
recordings **poll**: `platform/linux/polled.rs` runs a thread per start
that takes one frame of every monitor with the call `screen_capture`
already makes, then sleeps until the next one is due.

| Desktop | One frame | Backend name |
|---|---|---|
| KDE Plasma | one `org.kde.KWin.ScreenShot2.CaptureScreen` call (the helper's `.desktop` file authorizes it, as for `screen_capture`) | `linux.kwin.screenshot2` |
| Hyprland | one `ext_image_copy_capture_v1` session, frame and shm buffer, on a Wayland connection of its own | `linux.hyprland.image-copy` |
| X11 (Cinnamon, Xfce) | one `GetImage` of the monitor's rectangle of the root window; the rectangles are read once per start | `linux.x11.getimage` |

```text
polling thread                     worker thread         (as on GNOME)
grab monitor 1, 2, ...  ─job─►  encode, zstd 1  ─►  History / FileStore
FrameSink::frame (compare,
 copy the changed tiles), sleep
```

Everything after the grab is GNOME's path: `FrameSink::frame` compares
the frame with the one before and drops it when nothing changed, the
worker compresses, the history or the file keeps it with its time. Two
pieces stand in for Mutter:

- **`LocalBus`** implements `ScreenCastBus` without a compositor: its
  "session" opens nothing and names a node per monitor at once. So
  `ScreenBuffer`, `ScreenRecorder`, their fail-closed paths and the
  protocol are the same on every desktop.
- **`PolledSource`** implements `ContinuousSource`: it maps each node back
  to its connector and pointer mode, and makes the grabber (the KWin bus
  connection, the X11 connection) on the caller's thread, so a desktop that
  refuses (KWin without the `.desktop` authorization) fails the start, not
  the first frame. One polling thread at a time per source; a new start
  stops the one before, and every stop names its start.

What this gives, against a stream:

- **A fixed rate.** The interval is the one Mutter would deliver for the
  rate the host asks for (`ask_for` adds about 4 ms for Mutter's lag, and
  the poller waits the same), so `screen_buffer_fps = 15` gives about 15
  on every desktop. "Every frame" (`recording_fps = 0`) means
  `POLL_CEILING_FPS`, 30. A frame that is late moves the next one: no
  burst to catch up. A change shorter than the interval can fall between
  two frames.
- **The arrival time.** No presentation time exists, so a frame's time is
  when its call returned (`frame_time` with no PTS).
- **A still screen still costs a call a monitor per interval**, which the
  compositor answers by copying the whole monitor. Nothing is stored for
  it, but the compositor works. What that costs per desktop is in
  [measured facts](../dev/measured-facts.md#kde-plasma-hyprland-and-x11-v5).
- **Grabs are serial.** With two monitors a tick takes two calls; where one
  call is slow (Hyprland in the VM: about 35 ms), the rate falls below the
  one asked for, and the index shows the real times.
- **A revoke** ends the recorder first (the frames are freed or the files
  completed, as on GNOME), then raises the start's stop flag: the thread
  stops at its next look (at most 20 ms while it sleeps; a Hyprland grab
  also checks the flag at its checkpoints, a KWin or X11 call finishes
  first, and its frame goes nowhere).

**Layout changes** have no signal here that the helper listens to, so
`LayoutWatch::polling` reads the layout id (the host's own: `kscreen-doctor`,
`hyprctl monitors`, RANDR) **every second while a polling thread runs**,
and nothing while none does. A change ends the history and a running
recording exactly as `MonitorsChanged` does on GNOME; an unreadable layout
counts as one. A layout that changes and changes back within the second is
missed; a recording still ends on the new frame size such a change brings.

## Deliberately not done

- A RemoteDesktop pointer grant: `cursor-mode` 0 (hidden) and 1 (embedded) are
  used; mode 2 (pointer as metadata) needs a door this helper does not open.
- Portal persistence. Continuous capture exists only for the screen history
  and the recordings above; `capture.frame` still attaches for one frame.
- A persistent Hyprland image-copy session. It could stay open between
  frames and wait for damage, which would make Hyprland's recordings follow
  what it paints, as GNOME's do; V5 polls with the per-frame session
  instead, and measured what that costs.

## No rolling back

Until 2.8, `capture = "python"` under `[native]` switched back to the
GStreamer screen share. That path was removed after 2.8; the previous
release still has it.
