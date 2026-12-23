//! The frame around the screen that shows an open grant, and the proof that it
//! is really there.
//!
//! On Hyprland and on X11 control is open only while the frame is proven to be
//! on every output (`Owner`). On KDE Plasma the same frame only shows the grant
//! (`show_grants`); on GNOME the extension draws it.

use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use pcbridge_core::LeaseToken;
use pcbridge_core::evidence::{FrameRecord, FrameSession, read_frame, unix_ms};

use super::errors::{Category, Code, Error, Result};
use super::lease::{Store, Token};
use super::monitors;
use super::session::{environment, is_x11_session};
use crate::command;
use crate::jobs::now;
use crate::native::helper_environment;
use crate::paths;
use crate::seam;

/// The session a frame here must name.
#[must_use]
pub fn session() -> FrameSession {
    let own = |name: &str| env::var(name).unwrap_or_default();
    if is_x11_session(&environment()) {
        FrameSession::X11 {
            display: own("DISPLAY"),
        }
    } else {
        FrameSession::Wayland {
            display: own("WAYLAND_DISPLAY"),
            signature: own("HYPRLAND_INSTANCE_SIGNATURE"),
        }
    }
}

/// The frame of this grant as it was presented less than a second ago. None is
/// "not known", and never "go on".
#[must_use]
pub fn read(state: &Path, token: &Token, binary: &Path) -> Option<FrameRecord> {
    let token = LeaseToken::new(&token.grant_id, token.revoke_epoch);
    let now = unix_ms(SystemTime::now());
    read_frame(&paths::resolve(state), &token, &session(), binary, now)
}

/// Whether the frame of this grant is there; with `everywhere`, on all outputs
/// that the compositor has now.
#[must_use]
pub fn is_visible(state: &Path, token: &Token, binary: &Path, everywhere: bool) -> bool {
    let seam = if everywhere {
        "frame.is_visible.everywhere"
    } else {
        "frame.is_visible"
    };
    if let Some(answer) = seam::replaced(seam, (state, token)) {
        return answer.unwrap_or(false);
    }
    let monitors = if everywhere {
        monitors::list_now().ok()
    } else {
        None
    };
    if everywhere && monitors.is_none() {
        return false;
    }
    // Read after the question, so that a slow compositor cannot make an old
    // proof count as a fresh one.
    let record = read(state, token, binary);
    record.is_some_and(|record| monitors.is_none_or(|all| record.covers_outputs(&all)))
}

fn unavailable(code: Code) -> Box<Error> {
    // From the variables alone: an error must not start a program.
    let backend = if is_x11_session(&environment()) {
        "linux.x11.frame"
    } else {
        "linux.hyprland.glow"
    };
    Error::new(
        code,
        Category::Safety,
        "The desktop grant could not obtain a visible native frame; control remains closed.",
    )
    .retry()
    .action("Run pcbridge doctor and restore the visible grant frame before granting access again.")
    .scope("pcbridge.desktop")
    .backend(backend)
}

/// Called when the helper that draws the frame ended by itself.
pub type OnExit = Arc<dyn Fn(&Token) + Send + Sync>;

struct Shown {
    child: Arc<Mutex<Child>>,
    token: Token,
    stop: Arc<AtomicBool>,
}

/// Owns the frame of one grant: when the helper ends, that grant ends. It
/// never ends a grant that came after it.
pub struct Owner {
    state: PathBuf,
    binary: PathBuf,
    store: Store,
    on_exit: OnExit,
    shown: Mutex<(Option<Shown>, bool)>,
}

fn is_running(child: &Mutex<Child>) -> bool {
    let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
    matches!(child.try_wait(), Ok(None))
}

impl Owner {
    #[must_use]
    pub fn new(state: &Path, binary: PathBuf, on_exit: OnExit) -> Self {
        let state = paths::resolve(state);
        Self {
            store: Store::new(&state),
            state,
            binary,
            on_exit,
            shown: Mutex::default(),
        }
    }

    fn is_on_screen(&self, token: &Token) -> bool {
        match seam::replaced::<serde_json::Value>("frame.health", (token,)) {
            Some(answer) => answer.is_ok_and(|record| record.is_object()),
            None => read(&self.state, token, &self.binary).is_some(),
        }
    }

    fn holds(&self, token: &Token) -> bool {
        let lease = self.store.read();
        lease.is_native_eligible(now()) && lease.identity() == *token
    }

    /// Shows the frame of this grant and comes back once it is on the screen.
    /// When that fails the grant is ended.
    pub fn open(&self, token: &Token, timeout: Duration) -> Result<()> {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if shown.1 {
            return Err(unavailable(Code::BackendUnavailable));
        }
        // Before anything is stopped: a late request for an old grant must not
        // take the frame of a newer one away.
        if !self.holds(token) {
            return Err(unavailable(Code::Revoked));
        }
        let same = shown
            .0
            .as_ref()
            .is_some_and(|s| s.token == *token && is_running(&s.child));
        if same && self.is_on_screen(token) {
            return Ok(());
        }
        let result = if same {
            Err(unavailable(Code::BackendUnavailable))
        } else {
            self.stop(shown.0.take());
            self.start(token, timeout).map(|new| shown.0 = Some(new))
        };
        if result.is_err() {
            let _ = self.store.revoke_if(token);
            self.stop(shown.0.take());
        }
        result
    }

    fn start(&self, token: &Token, timeout: Duration) -> Result<Shown> {
        let failed = || unavailable(Code::BackendUnavailable);
        let child = watch_command(&self.binary, &self.state, token)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| failed())?;
        let new = Shown {
            child: Arc::new(Mutex::new(child)),
            token: token.clone(),
            stop: Arc::default(),
        };
        let end = Instant::now() + timeout;
        let visible = loop {
            if Instant::now() >= end || !is_running(&new.child) {
                break Err(failed());
            }
            if !self.holds(token) {
                break Err(unavailable(Code::Revoked));
            }
            if self.is_on_screen(token) {
                break Ok(());
            }
            thread::sleep(Duration::from_millis(25));
        };
        if let Err(error) = visible {
            let _ = self.store.revoke_if(token);
            self.stop(Some(new));
            return Err(error);
        }
        let (child, stop) = (Arc::clone(&new.child), Arc::clone(&new.stop));
        let (store, on_exit, token) =
            (self.store.clone(), Arc::clone(&self.on_exit), token.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                if !is_running(&child) {
                    if store.revoke_if(&token).unwrap_or(false) {
                        on_exit(&token);
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        Ok(new)
    }

    /// The grant has ended before: the helper gets time to fade out, then it is
    /// made to end.
    fn stop(&self, shown: Option<Shown>) {
        let Some(shown) = shown else {
            return;
        };
        shown.stop.store(true, Ordering::Release);
        let mut child = shown.child.lock().unwrap_or_else(PoisonError::into_inner);
        let ended = |child: &mut Child, ms| {
            matches!(command::wait(child, Duration::from_millis(ms)), Ok(Some(_)))
        };
        if ended(&mut child, 800) {
            return;
        }
        if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        if !ended(&mut child, 500) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn close(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if std::mem::replace(&mut shown.1, true) {
            return;
        }
        if let Some(old) = shown.0.take() {
            let _ = self.store.revoke_if(&old.token);
            self.stop(Some(old));
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.close();
    }
}

fn watch_command(binary: &Path, state: &Path, token: &Token) -> Command {
    let mut command = Command::new(binary);
    command
        .arg("glow-watch")
        .arg(state)
        .arg(&token.grant_id)
        .arg(token.revoke_epoch.to_string());
    command.env_clear().envs(helper_environment());
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command
}

/// KDE Plasma: draws the frame of every grant, whoever opened it, until `stop`.
/// The helper ends by itself with its grant.
pub fn show_grants(state: &Path, binary: &Path, stop: &AtomicBool) {
    let state = paths::resolve(state);
    let store = Store::new(&state);
    let pause = |time: Duration| {
        let end = Instant::now() + time;
        while Instant::now() < end && !stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(100).min(time));
        }
    };
    while !stop.load(Ordering::Acquire) {
        let lease = store.read();
        let token = Some(lease.identity()).filter(|_| lease.is_native_eligible(now()));
        let Some(token) = token else {
            pause(Duration::from_millis(500));
            continue;
        };
        let child = watch_command(binary, &state, &token)
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                log::warn!("the grant's frame did not start: {error}");
                pause(Duration::from_secs(10));
                continue;
            }
        };
        let stderr = child.stderr.take();
        let said = thread::spawn(move || {
            let mut said = String::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_string(&mut said);
            }
            said
        });
        let status = loop {
            if stop.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            if let Ok(Some(status)) = command::wait(&mut child, Duration::from_millis(200)) {
                break status;
            }
        };
        if !status.success() {
            let said = said.join().unwrap_or_default();
            let said = said.trim();
            log::warn!(
                "the grant's frame ended ({}): {said}",
                command::code_of(status)
            );
            pause(Duration::from_secs(10));
        }
    }
}

/// Where the idle watcher of the native helper writes.
#[must_use]
pub fn idle_file() -> Option<PathBuf> {
    Some(paths::runtime_base()?.join("pcbridge/idle.json"))
}

/// Milliseconds since the last input, from the native idle watcher's record.
/// Below a second it is 0: someone is at the machine.
#[must_use]
pub fn read_idle_ms(path: Option<&Path>, now: Option<u64>) -> Option<u64> {
    use pcbridge_core::evidence::{SessionDisplay, read_idle_ms};
    let own = idle_file();
    let now = now.unwrap_or_else(|| unix_ms(SystemTime::now()));
    let signature = env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    let x11 = is_x11_session(&environment());
    let display = env::var(if x11 { "DISPLAY" } else { "WAYLAND_DISPLAY" }).unwrap_or_default();
    let session = if x11 {
        SessionDisplay::X11(&display)
    } else {
        SessionDisplay::Wayland(&display)
    };
    read_idle_ms(path.or(own.as_deref())?, session, &signature, now)
}
