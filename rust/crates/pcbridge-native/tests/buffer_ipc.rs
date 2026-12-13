//! The `capture.buffer_*` methods over the real pipe, against `--test-mode`.
//!
//! The helper's test mode keeps its screen history with a compositor and a
//! stream that exist only in that process (`recorder::fixture`): every open
//! delivers three made-up frames of one 128x64 monitor. Nothing is shared or
//! captured.

#![cfg(feature = "test-harness")]

use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

const GRANT: &str = "buffer-grant";

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should follow the Unix epoch")
        .as_secs_f64()
}

fn fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "pcbridge-buffer-ipc-{}-{}",
        std::process::id(),
        NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(root.join("state")).expect("state dir");
    fs::create_dir_all(root.join("runtime")).expect("runtime dir");
    root
}

fn write_grant(state_dir: &Path, epoch: u64, seconds: f64) {
    let moment = now();
    let temporary = state_dir.join("desktop_unlock.json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "grant_id": GRANT,
            "revoke_epoch": epoch,
            "until": moment + seconds,
            "hard_until": moment + seconds,
            "reason": "buffer contract",
            "granted": moment,
            "granted_by": "desktop_unlock"
        }))
        .expect("grant json"),
    )
    .expect("write grant");
    fs::rename(temporary, state_dir.join("desktop_unlock.json")).expect("publish grant");
}

struct Harness {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: u64,
    features: Vec<Value>,
}

impl Harness {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pcbridge-native"))
            .arg("--test-mode")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("native helper should start");
        let input = child.stdin.take().expect("stdin");
        let output = BufReader::new(child.stdout.take().expect("stdout"));
        let mut harness = Self {
            child,
            input,
            output,
            next_id: 1,
            features: Vec::new(),
        };
        let (response, _) = harness.request(
            "initialize",
            json!({
                "client_version": "buffer-contract",
                "supported_minor": [0],
                "state_dir": root.join("state"),
                "runtime_dir": root.join("runtime"),
            }),
        );
        harness.features = response["result"]["features"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(response["result"]["lease_bound"], true, "{response}");
        harness
    }

    fn request(&mut self, method: &str, params: Value) -> (Value, Vec<u8>) {
        let id = format!("buffer:{}", self.next_id);
        self.next_id += 1;
        let header = serde_json::to_vec(&json!({
            "protocol": {"major": 1, "minor": 0},
            "id": id,
            "method": method,
            "params": params,
            "binary_len": 0
        }))
        .expect("header");
        let length = u32::try_from(header.len()).expect("small header");
        self.input
            .write_all(&length.to_be_bytes())
            .expect("write length");
        self.input.write_all(&header).expect("write header");
        self.input.flush().expect("flush");

        let mut prefix = [0_u8; 4];
        self.output.read_exact(&mut prefix).expect("read length");
        let mut response = vec![0_u8; u32::from_be_bytes(prefix) as usize];
        self.output.read_exact(&mut response).expect("read header");
        let response: Value = serde_json::from_slice(&response).expect("json header");
        assert_eq!(response["id"], id);
        let length = response["binary_len"].as_u64().expect("binary_len");
        let mut binary = vec![0_u8; usize::try_from(length).expect("small payload")];
        self.output.read_exact(&mut binary).expect("read payload");
        (response, binary)
    }

    fn call(&mut self, method: &str, extra: Value) -> (Value, Vec<u8>) {
        let mut params = json!({"grant_id": GRANT, "revoke_epoch": 0, "topology_id": "v1|test"});
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            params.extend(extra.clone());
        }
        self.request(method, params)
    }

    fn open(&mut self) -> Value {
        self.call(
            "capture.buffer_open",
            json!({
                "topology_id": "v1|test",
                "include_pointer": true,
                "seconds": 60,
                "fps": 15,
                "max_bytes": 64 << 20,
            }),
        )
        .0
    }

    /// Until the worker has stored `frames` frames.
    fn settle(&mut self, frames: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (status, _) = self.call("capture.buffer_status", json!({}));
            if status["result"]["frames"].as_u64() == Some(frames) {
                return status;
            }
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn shutdown(mut self) {
        let (response, _) = self.request("shutdown", json!({}));
        assert_eq!(response["result"]["shutdown"], true);
        assert!(self.child.wait().expect("exit").success());
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn code(response: &Value) -> &str {
    response["error"]["code"].as_str().unwrap_or("")
}

#[test]
fn a_history_opens_lists_its_frames_returns_one_and_closes() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    assert!(native.features.contains(&json!("capture.buffer")));

    let (status, _) = native.call("capture.buffer_status", json!({}));
    assert_eq!(status["result"], json!({"open": false, "end": null}));

    let opened = native.open();
    assert_eq!(opened["result"]["outcome"], "opened", "{opened}");
    assert_eq!(opened["result"]["asked_fps"], 16);
    assert_eq!(
        opened["result"]["monitors"],
        json!([{"index": 1, "connector": "TEST-1", "desktop_rect": [0, 0, 128, 64]}])
    );
    assert_eq!(native.open()["result"]["outcome"], "reused");

    let status = native.settle(3);
    assert_eq!(status["result"]["open"], true);
    assert_eq!(status["result"]["delivered"], 3);
    assert_eq!(status["result"]["lost"], 0);
    assert_eq!(status["result"]["first"], 1);
    assert_eq!(status["result"]["last"], 3);

    let (index, lines) = native.call("capture.buffer_index", json!({}));
    assert_eq!(index["result"]["frames"], 3, "{index}");
    assert_eq!(index["result"]["mime_type"], "application/x-ndjson");
    let lines: Vec<Value> = String::from_utf8(lines)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["first"], true);
    assert_eq!(lines[0]["boxes"], json!([]));
    assert_eq!(lines[1]["n"], 2);
    assert_eq!(lines[1]["monitor"], 1);
    assert_eq!(lines[1]["boxes"], json!([[0, 0, 128, 64]]));
    assert_eq!(lines[1]["pixels"], 128 * 64);
    assert!(lines[1]["ms"].as_f64().expect("ms") >= lines[0]["ms"].as_f64().expect("ms"));

    let (later, nothing) = native.call("capture.buffer_index", json!({"after": 3}));
    assert_eq!(later["result"]["frames"], 0);
    assert!(nothing.is_empty());

    let (frame, png) = native.call("capture.buffer_frame", json!({"number": 2}));
    assert_eq!(frame["result"]["number"], 2, "{frame}");
    assert_eq!(frame["result"]["pixel_size"], json!([128, 64]));
    assert_eq!(frame["result"]["desktop_rect"], json!([0, 0, 128, 64]));
    assert_eq!(frame["result"]["mime_type"], "image/png");
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().expect("png");
    let mut pixels = vec![0; reader.output_buffer_size().expect("size")];
    let info = reader.next_frame(&mut pixels).expect("frame");
    assert_eq!((info.width, info.height), (128, 64));
    assert_eq!(&pixels[..4], &[80, 80, 80, 255]);

    let (gone, _) = native.call("capture.buffer_frame", json!({"number": 999}));
    assert_eq!(code(&gone), "FRAME_GONE");

    let (closed, _) = native.request("capture.buffer_close", json!({}));
    assert_eq!(closed["result"]["closed"], true);
    let (status, _) = native.call("capture.buffer_status", json!({}));
    assert_eq!(status["result"]["open"], false);
    assert_eq!(status["result"]["end"]["code"], "REQUESTED");
    assert_eq!(status["result"]["bytes"], 0);
    let (index, _) = native.call("capture.buffer_index", json!({}));
    assert_eq!(code(&index), "BUFFER_NOT_OPEN");
    let (closed, _) = native.request("capture.buffer_close", json!({}));
    assert_eq!(closed["result"]["closed"], false);

    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn another_grant_reads_nothing_but_may_close() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    assert_eq!(native.open()["result"]["outcome"], "opened");
    native.settle(3);

    for (method, extra) in [
        ("capture.buffer_status", json!({})),
        ("capture.buffer_index", json!({})),
        ("capture.buffer_frame", json!({"number": 1})),
        (
            "capture.buffer_open",
            json!({"topology_id": "v1|test", "seconds": 60, "fps": 15, "max_bytes": 64 << 20}),
        ),
    ] {
        let mut params = json!({"grant_id": GRANT, "revoke_epoch": 7, "topology_id": "v1|test"});
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            params.extend(extra.clone());
        }
        let (response, binary) = native.request(method, params);
        assert_eq!(code(&response), "REVOKED", "{method}: {response}");
        assert!(binary.is_empty());
    }
    let (closed, _) = native.request("capture.buffer_close", json!({}));
    assert_eq!(closed["result"]["closed"], true);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_expired_grant_gives_nothing_away() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 1.0);
    let mut native = Harness::start(&root);
    assert_eq!(native.open()["result"]["outcome"], "opened");
    native.settle(3);

    thread::sleep(Duration::from_millis(1300));
    for (method, extra) in [
        ("capture.buffer_index", json!({})),
        ("capture.buffer_frame", json!({"number": 1})),
    ] {
        let (response, binary) = native.call(method, extra);
        assert_eq!(code(&response), "REVOKED", "{method}: {response}");
        assert!(binary.is_empty());
    }
    // The expiry already ended it: there is nothing left to close.
    let (closed, _) = native.request("capture.buffer_close", json!({}));
    assert_eq!(closed["result"]["closed"], false);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn nonsense_is_refused_before_anything_opens() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    for extra in [
        json!({"topology_id": "v1|test", "seconds": 0, "fps": 15, "max_bytes": 64 << 20}),
        json!({"topology_id": "v1|test", "seconds": 60, "fps": 0, "max_bytes": 64 << 20}),
        json!({"topology_id": "v1|test", "seconds": 60, "fps": 15, "max_bytes": 10}),
        json!({"topology_id": "", "seconds": 60, "fps": 15, "max_bytes": 64 << 20}),
    ] {
        let (response, _) = native.call("capture.buffer_open", extra);
        assert_eq!(code(&response), "INVALID_PARAMS", "{response}");
    }
    // Without a layout, neither an open nor a read is answered.
    for (method, extra) in [
        (
            "capture.buffer_open",
            json!({"seconds": 60, "fps": 15, "max_bytes": 64 << 20}),
        ),
        ("capture.buffer_status", json!({})),
        ("capture.buffer_index", json!({})),
        ("capture.buffer_frame", json!({"number": 1})),
    ] {
        let mut params = json!({"grant_id": GRANT, "revoke_epoch": 0});
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            params.extend(extra.clone());
        }
        let (response, _) = native.request(method, params);
        assert_eq!(code(&response), "INVALID_PARAMS", "{method}: {response}");
    }
    let (status, _) = native.call("capture.buffer_status", json!({}));
    assert_eq!(status["result"]["open"], false);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_layout_change_ends_the_history_and_a_stale_reader_is_refused() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    assert_eq!(native.open()["result"]["outcome"], "opened");
    native.settle(3);

    let (moved, _) = native.request("test.buffer_layout", json!({"topology_id": "v1|moved"}));
    assert_eq!(moved["result"]["topology_id"], "v1|moved");

    // A reader that still knows the old layout gets nothing.
    for (method, extra) in [
        ("capture.buffer_index", json!({})),
        ("capture.buffer_frame", json!({"number": 2})),
        ("capture.buffer_status", json!({})),
    ] {
        let (response, binary) = native.call(method, extra);
        assert_eq!(code(&response), "DISPLAY_CHANGED", "{method}: {response}");
        assert!(binary.is_empty());
    }
    // The history itself ended: its boxes would be at the old places.
    let (status, _) = native.call("capture.buffer_status", json!({"topology_id": "v1|moved"}));
    assert_eq!(status["result"]["open"], false, "{status}");
    assert_eq!(status["result"]["end"]["code"], "DISPLAY_CHANGED");
    assert_eq!(status["result"]["bytes"], 0);
    let (index, _) = native.call("capture.buffer_index", json!({"topology_id": "v1|moved"}));
    assert_eq!(code(&index), "BUFFER_NOT_OPEN");

    // Opening under the old layout is refused, under the new one it works.
    assert_eq!(code(&native.open()), "DISPLAY_CHANGED");
    let (opened, _) = native.call(
        "capture.buffer_open",
        json!({"topology_id": "v1|moved", "seconds": 60, "fps": 15, "max_bytes": 64 << 20}),
    );
    assert_eq!(opened["result"]["outcome"], "opened", "{opened}");
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_layout_that_changes_and_changes_back_still_ends_the_history() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    assert_eq!(native.open()["result"]["outcome"], "opened");
    native.settle(3);

    // GNOME's "Keep changes?" revert: the topology id is the same before and
    // after, so only the signal tells.
    let (changed, _) = native.request("test.layout_changed", json!({}));
    assert_eq!(changed["result"]["changes"], 1, "{changed}");
    let (status, _) = native.call("capture.buffer_status", json!({}));
    assert_eq!(status["result"]["open"], false, "{status}");
    assert_eq!(status["result"]["end"]["code"], "DISPLAY_CHANGED");
    let (index, _) = native.call("capture.buffer_index", json!({}));
    assert_eq!(code(&index), "BUFFER_NOT_OPEN");

    // The same layout opens a new one, which starts over.
    assert_eq!(native.open()["result"]["outcome"], "opened");
    let (status, _) = native.call("capture.buffer_status", json!({}));
    assert_eq!(status["result"]["open"], true, "{status}");
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_long_index_comes_in_parts() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    assert_eq!(native.open()["result"]["outcome"], "opened");
    native.settle(3);

    let (first, lines) = native.call("capture.buffer_index", json!({"limit": 2}));
    assert_eq!(first["result"]["frames"], 2, "{first}");
    assert_eq!(first["result"]["truncated"], true);
    assert_eq!(first["result"]["next_after"], 2);
    assert_eq!(first["result"]["last"], 3);
    assert_eq!(String::from_utf8(lines).expect("utf-8").lines().count(), 2);

    let (rest, lines) = native.call("capture.buffer_index", json!({"after": 2, "limit": 2}));
    assert_eq!(rest["result"]["frames"], 1);
    assert_eq!(rest["result"]["truncated"], false);
    assert_eq!(rest["result"]["next_after"], 3);
    let line: Value = serde_json::from_slice(lines.trim_ascii()).expect("one line");
    assert_eq!(line["n"], 3);

    let (refused, _) = native.call("capture.buffer_index", json!({"limit": 0}));
    assert_eq!(code(&refused), "INVALID_PARAMS");
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}
