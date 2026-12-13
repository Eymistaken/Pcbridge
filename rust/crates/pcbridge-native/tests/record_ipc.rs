//! The `capture.record_*` methods and `capture.buffer_clip` over the real
//! pipe, against `--test-mode`.
//!
//! The helper's test mode records with a compositor and a stream that exist
//! only in that process (`recorder::fixture`): every start delivers three
//! made-up frames of one 128x64 monitor. Nothing is shared or captured; the
//! files go into a temporary state directory.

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

const GRANT: &str = "record-grant";

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should follow the Unix epoch")
        .as_secs_f64()
}

fn fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "pcbridge-record-ipc-{}-{}",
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
            "reason": "record contract",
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
                "client_version": "record-contract",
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
        let id = format!("record:{}", self.next_id);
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

/// Recording limits a host would send: 1 GiB, room for 2, no floor.
fn space() -> Value {
    json!({"max_bytes": 1_u64 << 30, "room_bytes": 2_u64 << 30, "min_free_bytes": 0})
}

fn start_params(extra: Value) -> Value {
    let mut params = json!({"topology_id": "v1|test", "max_seconds": 60, "duration": true});
    let object = params.as_object_mut().expect("object");
    object.extend(space().as_object().expect("object").clone());
    object.extend(extra.as_object().expect("object").clone());
    params
}

impl Harness {
    /// Until the recording has written `frames` frames.
    fn settle_recording(&mut self, frames: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (status, _) = self.request("capture.record_status", json!({}));
            if status["result"]["recording"]["frames"].as_u64() == Some(frames) {
                return status;
            }
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn summary(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("recording.json")).expect("summary")).expect("json")
}

fn png_size(png: &[u8]) -> (u32, u32) {
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let reader = decoder.read_info().expect("a png");
    let info = reader.info();
    (info.width, info.height)
}

#[test]
fn a_recording_starts_writes_returns_a_frame_and_stops() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    assert!(native.features.contains(&json!("capture.record")));

    let (status, _) = native.request("capture.record_status", json!({}));
    assert_eq!(
        status["result"],
        json!({"active": false, "recording": null})
    );

    let (started, _) = native.call("capture.record_start", start_params(json!({})));
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("rec-"), "{started}");
    assert_eq!(started["result"]["fps"], 0);
    assert_eq!(started["result"]["asked_fps"], 0);
    assert_eq!(started["result"]["duration_s"], 60);
    assert_eq!(
        started["result"]["tracks"][0]["desktop_rect"],
        json!([0, 0, 128, 64])
    );
    let dir = state.join("recordings").join(&id);
    assert_eq!(
        PathBuf::from(started["result"]["dir"].as_str().expect("dir")),
        dir
    );

    let running = native.settle_recording(3);
    assert_eq!(running["result"]["active"], true);
    assert_eq!(running["result"]["recording"]["state"], "recording");

    // A second one waits for this one.
    let (again, _) = native.call("capture.record_start", start_params(json!({})));
    assert_eq!(code(&again), "RECORDING_ACTIVE", "{again}");

    let (frame, png) = native.call("capture.record_frame", json!({"id": id, "number": 2}));
    assert_eq!(frame["result"]["number"], 2, "{frame}");
    assert_eq!(frame["result"]["mime_type"], "image/png");
    assert_eq!(frame["result"]["desktop_rect"], json!([0, 0, 128, 64]));
    assert_eq!(png_size(&png), (128, 64));

    let (stopped, _) = native.request("capture.record_stop", json!({}));
    assert_eq!(stopped["result"]["stopped"], true, "{stopped}");
    assert_eq!(stopped["result"]["active"], false);
    assert_eq!(stopped["result"]["recording"]["state"], "finished");
    assert_eq!(stopped["result"]["recording"]["end"]["code"], "REQUESTED");
    assert_eq!(stopped["result"]["recording"]["frames"], 3);
    let summary = summary(&dir);
    assert_eq!(summary["state"], "finished");
    assert_eq!(summary["frames"], 3);

    // The files outlive the recording, and a frame still comes back.
    let (frame, png) = native.call("capture.record_frame", json!({"id": id, "number": 3}));
    assert_eq!(frame["result"]["number"], 3, "{frame}");
    assert!(!png.is_empty());
    let (gone, _) = native.call("capture.record_frame", json!({"id": id, "number": 99}));
    assert_eq!(code(&gone), "RECORDING_NOT_FOUND");
    let (stopped, _) = native.request("capture.record_stop", json!({}));
    assert_eq!(stopped["result"]["stopped"], false);

    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_duration_ends_it_and_shutdown_completes_a_running_one() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    let (started, _) = native.call(
        "capture.record_start",
        start_params(json!({"max_seconds": 1})),
    );
    assert!(started["result"]["id"].is_string(), "{started}");
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        let (status, _) = native.request("capture.record_status", json!({}));
        if status["result"]["recording"]["state"] == "finished" {
            break status;
        }
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status["result"]["recording"]["end"]["code"], "DURATION");

    let (started, _) = native.call("capture.record_start", start_params(json!({})));
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    native.settle_recording(3);
    native.shutdown();
    let summary = summary(&state.join("recordings").join(id));
    assert_eq!(summary["state"], "finished");
    assert_eq!(summary["end"]["code"], "HELPER_STOPPED");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn another_grant_starts_and_reads_nothing_but_may_stop() {
    let root = fixture_root();
    write_grant(&root.join("state"), 0, 60.0);
    let mut native = Harness::start(&root);
    let (started, _) = native.call("capture.record_start", start_params(json!({})));
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    native.settle_recording(3);

    let mut params = start_params(json!({}));
    params["grant_id"] = json!(GRANT);
    params["revoke_epoch"] = json!(7);
    let (refused, _) = native.request("capture.record_start", params);
    assert_eq!(code(&refused), "REVOKED", "{refused}");
    let (refused, png) = native.request(
        "capture.record_frame",
        json!({"grant_id": GRANT, "revoke_epoch": 7, "id": id, "number": 1}),
    );
    assert_eq!(code(&refused), "REVOKED", "{refused}");
    assert!(png.is_empty());

    let (status, _) = native.request("capture.record_status", json!({}));
    assert_eq!(status["result"]["active"], true);
    let (stopped, _) = native.request("capture.record_stop", json!({}));
    assert_eq!(stopped["result"]["stopped"], true);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_revoke_ends_a_running_recording() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    let (started, _) = native.call("capture.record_start", start_params(json!({})));
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    native.settle_recording(3);
    write_grant(&state, 1, 60.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _) = native.request("capture.record_status", json!({}));
        if status["result"]["recording"]["state"] == "finished" {
            assert_eq!(status["result"]["recording"]["end"]["code"], "REVOKED");
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(summary(&state.join("recordings").join(id))["frames"], 3);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_layout_change_ends_a_running_recording() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    let (started, _) = native.call("capture.record_start", start_params(json!({})));
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    native.settle_recording(3);
    // A monitor that only moves keeps every frame's size: only the signal
    // tells, and nobody reads a recording while it runs.
    let (changed, _) = native.request("test.layout_changed", json!({}));
    assert!(
        changed["result"]["changes"].as_u64() >= Some(1),
        "{changed}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _) = native.request("capture.record_status", json!({}));
        if status["result"]["recording"]["state"] == "finished" {
            assert_eq!(
                status["result"]["recording"]["end"]["code"],
                "DISPLAY_CHANGED"
            );
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(20));
    }
    let summary = summary(&state.join("recordings").join(id));
    assert_eq!(summary["end"]["code"], "DISPLAY_CHANGED");
    assert_eq!(summary["frames"], 3);
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_clip_freezes_the_history_into_a_recording() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    let (clip, _) = native.call("capture.buffer_clip", {
        let mut params = json!({"seconds": 10});
        params
            .as_object_mut()
            .expect("object")
            .extend(space().as_object().expect("object").clone());
        params
    });
    assert_eq!(code(&clip), "BUFFER_NOT_OPEN", "{clip}");

    let (opened, _) = native.call(
        "capture.buffer_open",
        json!({"topology_id": "v1|test", "seconds": 60, "fps": 15, "max_bytes": 64 << 20}),
    );
    assert_eq!(opened["result"]["outcome"], "opened");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _) = native.call("capture.buffer_status", json!({}));
        if status["result"]["frames"].as_u64() == Some(3) {
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(10));
    }
    let mut params = json!({"seconds": 10});
    params
        .as_object_mut()
        .expect("object")
        .extend(space().as_object().expect("object").clone());
    let (clip, _) = native.call("capture.buffer_clip", params);
    let id = clip["result"]["id"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("clip-"), "{clip}");
    assert_eq!(clip["result"]["frames"], 3);
    let summary = summary(&state.join("recordings").join(&id));
    assert_eq!(summary["kind"], "clip");
    assert_eq!(summary["end"]["code"], "CLIP");
    let (frame, png) = native.call("capture.record_frame", json!({"id": id, "number": 3}));
    assert_eq!(frame["result"]["number"], 3, "{frame}");
    assert_eq!(png_size(&png), (128, 64));
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn nonsense_is_refused_before_anything_starts() {
    let root = fixture_root();
    let state = root.join("state");
    write_grant(&state, 0, 60.0);
    let mut native = Harness::start(&root);
    for extra in [
        json!({"fps": 61}),
        json!({"max_seconds": 0}),
        json!({"max_seconds": 1801}),
        json!({"max_bytes": 10}),
        json!({"room_bytes": 0}),
        json!({"monitors": []}),
        json!({"monitors": [5]}),
        json!({"region": [100, 0, 64, 64]}),
        json!({"region": [0, 0, 0, 10]}),
        json!({"monitors": [1], "region": [0, 0, 10, 10]}),
    ] {
        let (response, _) = native.call("capture.record_start", start_params(extra.clone()));
        assert_eq!(code(&response), "INVALID_PARAMS", "{extra}: {response}");
    }
    for id in ["../state", "a/b", "-x", ""] {
        let (response, _) = native.call("capture.record_frame", json!({"id": id, "number": 1}));
        assert_eq!(code(&response), "INVALID_PARAMS", "{id}: {response}");
    }
    let (status, _) = native.request("capture.record_status", json!({}));
    assert_eq!(status["result"]["active"], false);
    assert!(
        !state.join("recordings").exists()
            || fs::read_dir(state.join("recordings")).expect("dir").count() == 0
    );
    // A region inside the monitor is accepted and crops.
    let (started, _) = native.call(
        "capture.record_start",
        start_params(json!({"region": [64, 0, 32, 32]})),
    );
    assert_eq!(started["result"]["tracks"][0]["region"], true, "{started}");
    assert_eq!(
        started["result"]["tracks"][0]["desktop_rect"],
        json!([64, 0, 32, 32])
    );
    native.settle_recording(3);
    let id = started["result"]["id"].as_str().expect("an id").to_owned();
    let (_, png) = native.call("capture.record_frame", json!({"id": id, "number": 1}));
    assert_eq!(png_size(&png), (32, 32));
    native.shutdown();
    let _ = fs::remove_dir_all(root);
}
