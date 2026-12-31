# Handoff: pcbridge in Rust (version 3)

This branch (`rust-port`) moves everything except the tests from Python to
Rust. It is **paused, about half written, and not usable as a product**:
`pcbridge` is still the Python program, and `rust/crates/pcbridge/src/main.rs`
is an empty `main`. State of 2026-12-31, with `main` merged up to 2.61.3.

This file is the one place for the state of the port. Update it here, and
delete it in the change that finishes the port.

## Rules that were decided

- `main` stays Python until the maintainer decides to merge
  ([ROADMAP.md](ROADMAP.md), *Version 3*). No merge, tag or release from this
  branch before that.
- **The tests stay Python and none is deleted.** They are connected to the
  Rust code instead (see *How the tests reach Rust*).
- Behavior stays the same as in 2.x: same config, `oauth.db`, jobs, tool
  names, schemas and error texts. The rules in [CLAUDE.md](CLAUDE.md) hold,
  among them `MetadataNormalizer` and `BasicAuthFormShim`, which are ported
  as they are.
- One addition was asked for: the screen history (`desktop.screen_buffer_*`)
  is set in the terminal UI under Settings, Desktop: on or off, fps 1 to 30,
  seconds 5 to 300 (0 is off).
- The GNOME extension and the Cinnamon applet stay JavaScript, and
  `install.sh` stays shell.

## Where it stands

| Step | State |
|---|---|
| 1. Config, settings, hashes, jobs, tmux, files, audit, power, NixOS, distributions, the helper's client, the grant and the safety gate | done, its tests run on Rust |
| 2. Capture, input, windows, accessibility, OCR, recording, tray, runtime | written and compiles; tests partly green, see below |
| 3. The 42 tools and batches: `tools.py`, `desktop/{batch,ops,presentation}.py`, `toolcatalog.py` (6,900 lines) | only `src/tools/catalog.toml` exists; no Rust code reads it yet |
| 4. Daemon, relay, MCP server: `daemon.py`, `relay.py`, `server.py`, `app.py` (1,900) | not started |
| 5. OAuth, file links, remote access: `auth.py`, `filelinks.py`, `remoteclients.py`, `remotepassword.py` (1,800) | not started |
| 6. Commands: `cli/`, `upgrade.py`, `build.py`, `native/{fetch,diagnostics}.py` (7,600) | not started |
| 7. Terminal UI: `tui/` (8,000), on top of `pcbridge-ui` | only the setup screen, which 2.61 already ships |
| 8. The remaining tests onto Rust, then remove the Python package | 22 modules on Rust, 97 names left in `tests/python_only.txt` |
| 9. Packages (wheel, .deb, Arch, Nix, workflows) and the upgrade from 2.x | not started |
| 10. VM trials, documents, version 3.0.0 | not started |

About 21,200 lines of Rust in the new crate (without the test harness) stand
for 22,000 of the 48,300 Python lines. The Python files are all still there.

**Never tried on a real or virtual desktop:** the new screen share, input and
window code, and `pcbridge-native kwin` (KWin scripting, moved out of the
Python helper into the native one).

### Test results on this branch

- `cargo test --workspace` passes, doc tests included.
- `tests/run.py --integration`, 1,412 tests: fails in `test_window_focus` and
  `test_hyprland_focus`. They were edited for Rust (step 2) and are still in
  `python_only.txt`, so today they fail on the Python code as well. Finish
  them on Rust; do not edit them back.

Step 2 modules that do not pass on Rust yet:

| Module | What is wrong |
|---|---|
| `test_native_grant_rebind` | `test_a_failed_cleanup_still_stops_the_old_helper_and_serves_the_new_grant` fails, then the module **hangs**. Look at this first: it may be a real deadlock |
| `test_hyprland_capture` | the harness exits on `number out of range` while it reads the test's JSON (a huge or infinite float), so all 9 tests fail with a broken pipe. `dumps()` in `_rust.py` already turns NaN into null; do the same for infinity |
| `test_coordinate_v2` (2 of 18) | the shot is looked for in the wrong directory, so its id is not found |
| `test_hyprland_focus` (4 of 11) | the facade cannot send a `Mock` to Rust; a seam for the Hyprland instance is missing; `runtime.write` panics in one test |
| `test_window_focus` (3 of 16) | two need the `batch` and `ops` facades (step 3); one expects no `run` call outside GNOME |
| `test_clipboard_contract` (1 of 6) | a failed `wl-copy` comes back as `ClipboardError`, the test expects what the typing code makes of it |
| `test_native_accessibility` (1 of 27) | the test reads `dump.app_bus`, which Rust no longer has; take only that field out of the comparison |
| `test_hyprland_windows`, `test_kde_windows` | do not import: they need the `ops` facade, and `kwin_helper.SCRIPT`, which is now `kwin_script.js` in `pcbridge-native` |

These wait for steps 3 to 6 (facades for `batch`, `ops`, `presentation`,
`app`, `cli`): `test_capture_contract`, `test_capture_region`,
`test_shot_artifacts`, `test_input_contract`, `test_window_operations`,
`test_panel_icon`, `test_hyprland_gate`, `test_native_client`.

## How the code is laid out

- `rust/crates/pcbridge`: the program, a library plus `main.rs`. Module names
  follow the Python ones. `pcbridge-core` holds what is shared with the
  helper; `pcbridge-native` stays a process of its own, because it links
  PipeWire; `pcbridge-ui` is the setup screen (ratatui).
- `src/desktop/provider.rs`: the parts the runtime needs, as traits
  (`Grants`, `Helper`, `Capture`, `Input`, `Windows`, `Tree`). A test puts its
  own object behind any of them.
- `src/desktop/errors.rs`: `Error` with a code, a category and the builder
  `.retry().action().scope().backend().state()`. "Nothing was sent" is
  `execution_state == "not_started"`.
- `src/desktop/safety.rs`: the grant a call was let in with is kept per
  thread (`Grants::admitted()`), so a new grant does not reach an old call.
- `src/clock.rs`, `src/cancel.rs`: time and waiting that end when the client
  cancels. New code waits with `clock::sleep`, not `thread::sleep`.
- `src/command.rs`: every outside program runs through it, with a timeout.

## How the tests reach Rust

`tests/facade/pcbridge/` is a thin Python package with the names the tests
import. Each call goes over a pipe, one JSON object a line, to
`pcbridge-test` (`rust/crates/pcbridge/src/bin/pcbridge-test`, built only with
the feature `test-harness`). `tests/run.py` uses the facade for every module
that is **not** in `tests/python_only.txt`. That list only gets shorter.

- **A function a test replaces** is a seam. In Rust,
  `seam::replaced("name", args)` returns `None` without the feature. In the
  facade, `@seam(...)`, `seam_value(...)` and `also(...)` in `_rust.py` name it.
- **An object a test passes in** (a fake gate, helper or window list) is
  wrapped by `desktop/_parts.py`, and `parts.rs` asks it by method name.
- An exception the test itself raised comes back as the same object, and Rust
  log lines arrive in Python's `logging`.

To move a module: take its name out of `python_only.txt`, run
`tests/run.py <name>`, and add what the facade lacks. Keep the assertions; change a
test only where it checks a Python detail that no longer exists.

## Commands

```bash
python3 -m venv .venv && .venv/bin/pip install -c packaging/constraints.txt -e '.[desktop]'
.venv/bin/python tests/run.py --integration        # about 85 s; it builds pcbridge-test itself
.venv/bin/python tests/run.py kwin coordinate      # single modules
(cd rust && cargo fmt --all --check)
(cd rust && cargo clippy --workspace --all-targets --locked --features pcbridge/test-harness,pcbridge-native/test-harness -- -D warnings)
(cd rust && cargo test --workspace --locked --no-fail-fast --features pcbridge-native/test-harness)
```

On NixOS, run them inside `nix-shell packaging/nix/shell.nix`. The workflows
run on `main` and on pull requests only, so a push to this branch starts no CI.

## What to do next

1. Finish step 2: the table above, from the top. Then try capture, input and
   windows in a VM (`scripts/dev/`), never on your own session
   ([CLAUDE.md](CLAUDE.md), *Testing on this desktop is dangerous*).
2. Step 3. Check the schemas first: `asyncio.run(mcp.list_tools())` in
   `pcbridge/toolcatalog.py` gives what Python offers, and the Rust list built
   from `catalog.toml` has to be equal to it, field by field. Pass the guard to
   the operations as their checkpoint, as `runtime.write` does.
3. Step 4: JSON-RPC over the Unix socket and streamable HTTP, a small server
   of its own on axum and tokio. Every call gets a cancellation flag
   (`cancel::enter`), and none blocks for more than 110 s.
4. Step 5 keeps the schema and the digests of `oauth.db`, so that nobody has
   to sign in again after the upgrade.
