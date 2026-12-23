//! Starts the native helper and talks to it: many requests at once, each
//! answered by its number.
//!
//! A request is never sent a second time by itself. Whether a click whose
//! answer did not come was made is not known, and it is said so.

use std::collections::{BTreeSet, HashMap};
use std::env;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use pcbridge_core::protocol::{
    Frame, MAX_BINARY_BYTES, MAX_HEADER_BYTES, PROTOCOL_MAJOR, PROTOCOL_MINOR, read_frame,
    write_frame,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::registry::{Entry, Registry};
use crate::command;
use crate::desktop::errors::{Category, Code, Error, Result};
use crate::text::hex;

const STDERR_LIMIT: usize = 64 * 1024;

/// The session's variables for a native child, and nothing that looks like a
/// secret.
#[must_use]
pub fn helper_environment() -> Vec<(String, String)> {
    const ALLOWED: [&str; 17] = [
        "DBUS_SESSION_BUS_ADDRESS",
        "DISPLAY",
        "HOME",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "LANG",
        "LOGNAME",
        "PATH",
        "PIPEWIRE_REMOTE",
        "USER",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "XDG_CONFIG_DIRS",
        "XDG_CURRENT_DESKTOP",
        "XDG_DATA_DIRS",
        "XDG_RUNTIME_DIR",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
    ];
    env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| ALLOWED.contains(&name.as_str()) || name.starts_with("LC_"))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Handshake {
    pub instance_id: String,
    pub native_version: String,
    pub platform: String,
    pub features: BTreeSet<String>,
    /// The commit it was built from; empty for an old one.
    pub build_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub result: Json,
    pub binary: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Settings {
    pub binary: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
    /// Variables only this helper gets.
    #[serde(default)]
    pub environment: Vec<(String, String)>,
    pub startup: Duration,
    pub timeout: Duration,
    pub shutdown: Duration,
    /// How many requests may wait for an answer.
    pub pending: usize,
}

impl Settings {
    #[must_use]
    pub fn new(binary: PathBuf, state_dir: PathBuf, runtime_dir: PathBuf) -> Self {
        Self {
            binary,
            state_dir,
            runtime_dir,
            environment: Vec::new(),
            startup: Duration::from_secs(3),
            timeout: Duration::from_secs(2),
            shutdown: Duration::from_secs(2),
            pending: 16,
        }
    }
}

fn error(code: Code, message: &str, action: &str) -> Box<Error> {
    let work = matches!(code, Code::Timeout | Code::Cancelled | Code::Busy);
    let category = if work {
        Category::Execution
    } else {
        Category::Ipc
    };
    Error::new(code, category, message)
        .action(action)
        .backend("pcbridge-native")
}

fn header(id: &str, method: &str, params: Json, binary: usize) -> Json {
    json!({
        "protocol": { "major": PROTOCOL_MAJOR, "minor": PROTOCOL_MINOR },
        "id": id,
        "method": method,
        "params": params,
        "binary_len": binary,
    })
}

fn crashed(message: &str) -> Box<Error> {
    error(
        Code::NativeCrashed,
        message,
        "retry_read_only_native_request",
    )
}

type Waiting = HashMap<String, SyncSender<Result<Reply>>>;

/// What the threads of one helper process share.
#[derive(Default)]
struct Line {
    waiting: Mutex<Waiting>,
    said: Mutex<Vec<u8>>,
    /// Its place in the registry, until it is gone.
    entry: Mutex<Option<Entry>>,
    /// No answer comes any more.
    ended: AtomicBool,
}

struct Running {
    child: Child,
    line: Arc<Line>,
    /// Dropped, it ends the writer, which closes the helper's input.
    out: Option<SyncSender<(Frame, Option<String>)>>,
    handshake: Option<Handshake>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    closed: bool,
}

pub struct Client {
    settings: Settings,
    registry: Registry,
    name: String,
    numbers: AtomicU64,
    state: Mutex<State>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Client {
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let mut random = [0; 16];
        let _ = getrandom::fill(&mut random);
        Self {
            registry: Registry::new(&settings.runtime_dir),
            settings,
            name: format!("pcbridge-{}", hex(&random)),
            numbers: AtomicU64::new(1),
            state: Mutex::default(),
        }
    }

    /// Sends one request and waits for its answer.
    pub fn request(&self, method: &str, params: Json) -> Result<Reply> {
        self.request_with(method, params, Vec::new(), self.settings.timeout)
    }

    pub fn request_with(
        &self,
        method: &str,
        params: Json,
        binary: Vec<u8>,
        timeout: Duration,
    ) -> Result<Reply> {
        let sent = {
            let mut state = self.started()?;
            let Some(running) = state.running.as_mut() else {
                return Err(crashed("The native helper is not usable.").state("not_started"));
            };
            self.send(running, method, params, binary)?
        };
        // Not held here: other requests go on meanwhile.
        self.answer(sent, timeout)
    }

    /// Starts the helper when it does not run, so that its features are known.
    pub fn start(&self) -> Result<Handshake> {
        let state = self.started()?;
        let running = state
            .running
            .as_ref()
            .and_then(|running| running.handshake.clone());
        running.ok_or_else(|| crashed("The native helper is not usable.").state("not_started"))
    }

    #[must_use]
    pub fn handshake(&self) -> Option<Handshake> {
        let state = held(&self.state);
        let running = state.running.as_ref()?;
        let ended = running.line.ended.load(Ordering::Acquire);
        running.handshake.clone().filter(|_| !ended)
    }

    #[must_use]
    pub fn has_feature(&self, feature: &str) -> bool {
        self.handshake()
            .is_some_and(|handshake| handshake.features.contains(feature))
    }

    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        Some(held(&self.state).running.as_ref()?.child.id())
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        let mut state = held(&self.state);
        state.running.as_mut().is_some_and(Running::is_ready)
    }

    /// The end of what it wrote to its error output.
    #[must_use]
    pub fn said(&self) -> String {
        let state = held(&self.state);
        let said = state
            .running
            .as_ref()
            .map(|running| held(&running.line.said).clone());
        String::from_utf8_lossy(&said.unwrap_or_default()).into_owned()
    }

    fn started(&self) -> Result<MutexGuard<'_, State>> {
        let mut state = held(&self.state);
        if state.closed {
            let text = "The native client was closed.";
            return Err(
                error(Code::Cancelled, text, "create_a_new_native_client").state("not_started")
            );
        }
        if state.running.as_mut().is_some_and(Running::is_ready) {
            return Ok(state);
        }
        if let Some(old) = state.running.take() {
            self.stop(old, false);
        }
        state.running = Some(self.spawn()?);
        Ok(state)
    }

    fn spawn(&self) -> Result<Running> {
        let settings = &self.settings;
        let binary = settings.binary.display();
        let secret = |name: &str| {
            let name = name.to_uppercase();
            ["API_KEY", "PASSWORD", "SECRET", "TOKEN"]
                .iter()
                .any(|word| name.contains(word))
        };
        let own = settings
            .environment
            .iter()
            .filter(|(name, _)| !secret(name))
            .cloned();
        let mut command = Command::new(&settings.binary);
        command.env_clear().envs(helper_environment()).envs(own);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Ctrl-C in a terminal is for pcbridge, which lets go of the keys.
        command.process_group(0);
        let mut child = command.spawn().map_err(|problem| match problem.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => error(
                Code::NativeNotFound,
                &format!("Cannot start the native helper: {binary}"),
                "configure_native_binary",
            ),
            _ => error(
                Code::BackendUnavailable,
                "The native helper process could not be started.",
                "inspect_native_runtime",
            )
            .retry(),
        })?;
        let line = Arc::<Line>::default();
        let (out, outgoing) = mpsc::sync_channel(settings.pending + 1);
        if let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        {
            let lines = [(); 3].map(|()| Arc::clone(&line));
            let [a, b, c] = lines;
            thread::spawn(move || write_all(stdin, &outgoing, &a));
            let registry = self.registry.clone();
            thread::spawn(move || read_all(stdout, &b, &registry));
            thread::spawn(move || keep_said(stderr, &c));
        }
        let mut running = Running {
            child,
            line,
            out: Some(out),
            handshake: None,
        };
        match self.introduce(&mut running) {
            Ok(()) => Ok(running),
            Err(problem) => {
                self.stop(running, false);
                Err(problem)
            }
        }
    }

    fn introduce(&self, running: &mut Running) -> Result<()> {
        let sent = self.send(
            running,
            "initialize",
            json!({
                "client_version": env!("CARGO_PKG_VERSION"),
                "supported_minor": [PROTOCOL_MINOR],
                "state_dir": self.settings.state_dir,
                "runtime_dir": self.settings.runtime_dir,
            }),
            Vec::new(),
        )?;
        let reply = self.answer(sent, self.settings.startup)?;
        let handshake = read_handshake(&reply.result).ok_or_else(|| {
            let text = "The native initialize response is invalid.";
            error(Code::InvalidFrame, text, "check_native_protocol")
        })?;
        let entry = self
            .registry
            .register(running.child.id() as i32, &handshake.instance_id);
        *held(&running.line.entry) = Some(entry.map_err(|_| {
            let text = "The native helper process could not be registered.";
            error(Code::BackendUnavailable, text, "inspect_native_runtime")
        })?);
        running.handshake = Some(handshake);
        Ok(())
    }

    fn send(
        &self,
        running: &mut Running,
        method: &str,
        params: Json,
        binary: Vec<u8>,
    ) -> Result<Sent> {
        let id = format!(
            "{}:{}",
            self.name,
            self.numbers.fetch_add(1, Ordering::Relaxed)
        );
        let header = header(&id, method, params, binary.len());
        let size = serde_json::to_vec(&header).map_or(usize::MAX, |raw| raw.len());
        if size > MAX_HEADER_BYTES || binary.len() as u64 > MAX_BINARY_BYTES {
            let text = "The native helper request could not be encoded as a frame.";
            return Err(
                error(Code::InvalidFrame, text, "check_native_request").state("not_started")
            );
        }
        let busy = |text| {
            error(Code::Busy, text, "retry_after_pending_requests_finish")
                .retry()
                .state("not_started")
        };
        let gone = || crashed("The native helper is not usable.").state("not_started");
        let out = running.out.clone().ok_or_else(gone)?;
        let (answer, received) = mpsc::sync_channel(1);
        {
            let mut waiting = held(&running.line.waiting);
            if waiting.len() >= self.settings.pending {
                return Err(busy(
                    "The native helper reached its limit of pending requests.",
                ));
            }
            waiting.insert(id.clone(), answer);
        }
        let line = Arc::clone(&running.line);
        match out.try_send((Frame { header, binary }, Some(id.clone()))) {
            Ok(()) => Ok(Sent {
                id,
                received,
                line,
                out,
            }),
            Err(problem) => {
                held(&line.waiting).remove(&id);
                Err(match problem {
                    TrySendError::Full(_) => {
                        busy("The native helper reached its limit of outgoing frames.")
                    }
                    TrySendError::Disconnected(_) => gone(),
                })
            }
        }
    }

    fn answer(&self, sent: Sent, timeout: Duration) -> Result<Reply> {
        match sent.received.recv_timeout(timeout) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Disconnected) => {
                Err(crashed("The native helper connection closed.").state("unknown"))
            }
            Err(RecvTimeoutError::Timeout) => {
                if held(&sent.line.waiting).remove(&sent.id).is_none() {
                    // The answer came at this very moment.
                    if let Ok(answer) = sent.received.recv() {
                        return answer;
                    }
                }
                let id = format!(
                    "{}:{}",
                    self.name,
                    self.numbers.fetch_add(1, Ordering::Relaxed)
                );
                let cancel = header(&id, "cancel", json!({ "target_id": sent.id }), 0);
                let _ = sent.out.try_send((
                    Frame {
                        header: cancel,
                        binary: Vec::new(),
                    },
                    None,
                ));
                let text = "A native helper request timed out.";
                Err(
                    error(Code::Timeout, text, "inspect_native_status_before_retry")
                        .state("unknown"),
                )
            }
        }
    }

    /// Asks it to end, then makes it end. Afterwards no request is taken.
    pub fn close(&self) {
        let mut state = held(&self.state);
        state.closed = true;
        let Some(mut running) = state.running.take() else {
            return;
        };
        drop(state);
        let cancelled = || {
            let text = "The native helper is shutting down.";
            error(Code::Cancelled, text, "start_a_new_native_request").state("canceled")
        };
        for (_, waiting) in held(&running.line.waiting).drain() {
            let _ = waiting.try_send(Err(cancelled()));
        }
        let asked = running.is_ready()
            && self
                .send(&mut running, "shutdown", json!({}), Vec::new())
                .and_then(|sent| self.answer(sent, self.settings.shutdown))
                .is_ok();
        self.stop(running, asked);
    }

    /// `asked`: it was told to end and gets its time for that.
    fn stop(&self, mut running: Running, asked: bool) {
        drop(running.out.take());
        let child = &mut running.child;
        let ended = |child: &mut Child, time| matches!(command::wait(child, time), Ok(Some(_)));
        let done = ended(child, Duration::ZERO) || (asked && ended(child, self.settings.shutdown));
        if !done {
            if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
            }
            if !ended(child, self.settings.shutdown) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        leave(&running.line, &self.registry);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

impl Running {
    fn is_ready(&mut self) -> bool {
        let open = !self.line.ended.load(Ordering::Acquire);
        open && self.handshake.is_some() && matches!(self.child.try_wait(), Ok(None))
    }
}

struct Sent {
    id: String,
    received: Receiver<Result<Reply>>,
    line: Arc<Line>,
    out: SyncSender<(Frame, Option<String>)>,
}

fn fail(line: &Line, problem: &Error) {
    for (_, waiting) in held(&line.waiting).drain() {
        let _ = waiting.try_send(Err(Box::new(problem.clone())));
    }
}

fn write_all(mut stdin: ChildStdin, frames: &Receiver<(Frame, Option<String>)>, line: &Line) {
    while let Ok((frame, id)) = frames.recv() {
        // Given up on before it was sent: it must not happen any more.
        if id.is_some_and(|id| !held(&line.waiting).contains_key(&id)) {
            continue;
        }
        if write_frame(&mut stdin, &frame.header, &frame.binary).is_err() {
            fail(
                line,
                &crashed("The native helper's request pipe closed.").state("unknown"),
            );
            return;
        }
    }
}

/// Takes it out of the registry now and not at the next request: `doctor` and
/// `lock` read that list.
fn leave(line: &Line, registry: &Registry) {
    if let Some(entry) = held(&line.entry).take() {
        registry.unregister(&entry);
    }
}

fn read_all(mut stdout: ChildStdout, line: &Line, registry: &Registry) {
    let problem = loop {
        let frame = match read_frame(&mut stdout) {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                break crashed("The native helper connection closed.").state("unknown");
            }
            Err(_) => {
                let text = "The native helper returned an invalid frame.";
                break error(Code::InvalidFrame, text, "check_native_protocol");
            }
        };
        match read_reply(frame) {
            Ok((id, reply)) => {
                if let Some(waiting) = held(&line.waiting).remove(&id) {
                    let _ = waiting.try_send(reply);
                }
            }
            Err(problem) => break problem,
        }
    };
    line.ended.store(true, Ordering::Release);
    fail(line, &problem);
    leave(line, registry);
}

fn keep_said(mut stderr: ChildStderr, line: &Line) {
    let mut chunk = [0; 4096];
    while let Ok(read) = stderr.read(&mut chunk) {
        if read == 0 {
            return;
        }
        let mut said = held(&line.said);
        said.extend_from_slice(&chunk[..read]);
        let old = said.len().saturating_sub(STDERR_LIMIT);
        said.drain(..old);
    }
}

type Answered = (String, Result<Reply>);

fn read_reply(frame: Frame) -> Result<Answered> {
    let mut header = frame.header;
    let invalid = || {
        let text = "The native helper returned an invalid frame.";
        error(Code::InvalidFrame, text, "check_native_protocol")
    };
    let version = &header["protocol"];
    let (Some(major), Some(minor)) = (version["major"].as_u64(), version["minor"].as_u64()) else {
        return Err(invalid());
    };
    if (major, minor) != (PROTOCOL_MAJOR.into(), PROTOCOL_MINOR.into()) {
        let text = "The native helper answered with an incompatible protocol version.";
        return Err(error(
            Code::ProtocolMismatch,
            text,
            "install_matching_native_binary",
        ));
    }
    let id = header["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(invalid)?
        .to_owned();
    let has = |key: &str| header.get(key).is_some();
    match (has("result"), has("error")) {
        (true, false) => Ok((
            id,
            Ok(Reply {
                result: header["result"].take(),
                binary: frame.binary,
            }),
        )),
        (false, true) => Ok((id, Err(read_error(&header["error"]).ok_or_else(invalid)?))),
        _ => Err(invalid()),
    }
}

fn read_error(raw: &Json) -> Option<Box<Error>> {
    let known = |text: &str| serde_json::from_value::<Code>(text.into()).ok();
    let code = match raw["code"].as_str()? {
        "UNSUPPORTED_PROTOCOL"
        | "UNSUPPORTED_PROTOCOL_MINOR"
        | "NOT_INITIALIZED"
        | "ALREADY_INITIALIZED" => Code::ProtocolMismatch,
        "UNKNOWN_METHOD" => Code::Unsupported,
        other => known(other).unwrap_or(Code::InvalidFrame),
    };
    let category = serde_json::from_value(raw["category"].as_str()?.into());
    let action = if code == Code::ProtocolMismatch {
        "install_matching_native_binary"
    } else {
        "check_native_request"
    };
    let category = category.unwrap_or(Category::Ipc);
    let problem = Error::new(code, category, raw["message"].as_str()?);
    let problem = problem.action(action).backend("pcbridge-native");
    Some(if raw["retryable"].as_bool()? {
        problem.retry()
    } else {
        problem
    })
}

fn read_handshake(raw: &Json) -> Option<Handshake> {
    let text = |key: &str| {
        raw[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(String::from)
    };
    let features = raw["features"].as_array()?.iter();
    let features = features.map(|name| name.as_str().filter(|name| !name.is_empty()));
    Some(Handshake {
        instance_id: text("instance_id")?,
        native_version: text("native_version")?,
        platform: text("platform")?,
        features: features
            .map(|name| name.map(String::from))
            .collect::<Option<_>>()?,
        build_id: text("build_id").unwrap_or_default(),
    })
}
