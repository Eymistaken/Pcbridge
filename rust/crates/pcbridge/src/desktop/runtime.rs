//! What one process has of the desktop: the parts that look and act, the grant
//! they work under, and the end of it all when the grant ends.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use serde_json::{Value as Json, json};

use super::capability::{self, Authorization, Capabilities, Capability, Registry, Snapshot, State};
use super::errors::{Category, Code, Error, Result};
use super::execution::{self, Guard};
use super::input::NativeInput;
use super::provider::{Capture, Grants, Input, SharedGrants, Tree, Windows};
use super::safety::{self, Gate, Lock};
use super::session::{Kind, kind};
use super::share::{NativeCapture, Share};
use super::tree::NativeTree;
use super::watch::Watch;
use super::{a11y, focused, helper, notice, windows};
use crate::config::Config;

/// What is reported even where nothing answers for it.
const NAMES: [(&str, &str, &str); 14] = [
    ("capture.monitor", "desktop.capture", "os.capture"),
    ("capture.window", "desktop.capture", "os.capture"),
    ("input.pointer", "desktop.input", "os.pointer"),
    ("input.pointer_relative", "desktop.input", "os.pointer"),
    ("input.keyboard", "desktop.input", "os.keyboard"),
    (
        "accessibility.read",
        "desktop.accessibility",
        "os.accessibility",
    ),
    (
        "accessibility.action",
        "desktop.accessibility",
        "os.accessibility",
    ),
    ("window.list", "desktop.accessibility", "os.window"),
    ("window.focus", "desktop.window", "os.window"),
    ("window.move_resize", "desktop.window", "os.window"),
    ("clipboard.read", "desktop.clipboard", "os.clipboard"),
    ("clipboard.write", "desktop.clipboard", "os.clipboard"),
    ("user_activity", "desktop.session", "os.session"),
    ("screen_lock", "desktop.session", "os.session"),
];

/// The parts a runtime is made of.
pub struct Parts {
    pub gate: SharedGrants,
    pub capture: Arc<dyn Capture>,
    pub input: Arc<dyn Input>,
    pub tree: Arc<dyn Tree>,
    /// The compositor's own windows; without them the tree's are used.
    pub windows: Option<Arc<dyn Windows>>,
    pub state: Arc<dyn safety::State>,
    pub lock: Option<execution::Lock>,
    /// Actions a second.
    pub limit: i64,
}

#[derive(Default)]
struct Timer {
    /// Each new time makes the threads of the older ones end.
    number: u64,
    closed: bool,
}

pub struct Runtime {
    parts: Parts,
    capabilities: Registry,
    timer: Arc<(Mutex<Timer>, Condvar)>,
    watch: Mutex<Option<Watch>>,
    me: Weak<Self>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn closed() -> Box<Error> {
    Error::new(
        Code::BackendUnavailable,
        Category::Capability,
        "The desktop runtime is closed.",
    )
    .state("not_started")
}

impl Runtime {
    /// The desktop of this computer.
    #[must_use]
    pub fn new(cfg: &Arc<Config>) -> Arc<Self> {
        let state: Arc<dyn safety::State> = Arc::new(safety::Session);
        let gate: SharedGrants = Arc::new(Gate::new(Arc::clone(cfg), Box::new(safety::Session)));
        let share = Share::new(Arc::clone(cfg), Arc::clone(&gate), helper::create(cfg));
        let hyprland = kind() == Kind::Hyprland;
        Self::with(Parts {
            capture: Arc::new(NativeCapture::new(Arc::clone(cfg), Box::new(share))),
            input: Arc::new(NativeInput::new(
                Arc::clone(cfg),
                Arc::clone(&gate),
                helper::create(cfg),
            )),
            tree: Arc::new(NativeTree::new(
                Arc::clone(cfg),
                Arc::clone(&gate),
                helper::create(cfg),
            )),
            windows: hyprland.then(|| Arc::new(windows::Hyprland) as Arc<dyn Windows>),
            state,
            lock: Some(execution::Lock::new(cfg.state_dir.clone())),
            limit: cfg.desktop.max_actions_per_second,
            gate,
        })
    }

    #[must_use]
    pub fn with(parts: Parts) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            parts,
            capabilities: Registry::default(),
            timer: Arc::default(),
            watch: Mutex::default(),
            me: Weak::clone(me),
        })
    }

    #[must_use]
    pub fn gate(&self) -> &dyn Grants {
        &*self.parts.gate
    }
    #[must_use]
    pub fn capture(&self) -> &dyn Capture {
        &*self.parts.capture
    }
    #[must_use]
    pub fn input(&self) -> &dyn Input {
        &*self.parts.input
    }
    #[must_use]
    pub fn tree(&self) -> &dyn Tree {
        &*self.parts.tree
    }
    #[must_use]
    pub fn windows(&self) -> &dyn Windows {
        match &self.parts.windows {
            Some(windows) => &**windows,
            None => &*self.parts.tree,
        }
    }

    /// Where a frame has to be seen, what this opens ends with the grant at
    /// once.
    fn track(&self) -> Result<()> {
        if !self.gate().needs_frame() {
            return Ok(());
        }
        if held(&self.timer.0).closed {
            return Err(closed());
        }
        let mut watch = held(&self.watch);
        let watch = watch.get_or_insert_with(|| {
            let me = Weak::clone(&self.me);
            let release = move || {
                if let Some(runtime) = me.upgrade() {
                    runtime.release();
                }
            };
            Watch::new(Arc::clone(&self.parts.gate), Arc::new(release))
        });
        watch.track(self.gate().token());
        Ok(())
    }

    fn focus_capability(found: &Capabilities) -> Capability {
        let backends = kind().backends();
        let raises = focused::can_activate();
        let of = |name: &str| found.get(name);
        let needs = match kind() {
            Kind::Hyprland => vec![of("window.list")],
            _ if raises => Vec::new(),
            _ => vec![of("input.keyboard"), of("accessibility.read")],
        };
        let blocker = needs
            .iter()
            .flatten()
            .find(|capability| !capability.usable_now);
        let usable = match kind() {
            Kind::Unknown => false,
            Kind::Hyprland => raises && blocker.is_none(),
            _ => blocker.is_none() && !needs.iter().any(Option::is_none),
        };
        let backend = if raises {
            backends.focus
        } else {
            backends.search
        };
        let capability = |state| Capability::new(state, backend, "os.window");
        if !usable {
            let asks = blocker.filter(|blocker| blocker.state == State::PermissionRequired);
            return match asks {
                Some(blocker) => capability(State::PermissionRequired).because(blocker.reason_code),
                None => capability(State::Unavailable).because(Code::BackendUnavailable),
            };
        }
        let (focus_path, search_path) = (backends.focus_path, backends.search_path);
        if kind() == Kind::Hyprland {
            return capability(State::Supported).note(
                "Open windows are activated by exact compositor identity and verified against \
                 fresh focus. Closed applications launch directly. Ambiguous targets are refused; \
                 no desktop-search keys are guessed.",
            );
        }
        if raises {
            return capability(State::Supported).note(format!(
                "Already-open windows use {focus_path}; closed applications are launched \
                 directly; {search_path} is the fallback for a window it cannot activate. Results \
                 are verified through accessibility."
            ));
        }
        capability(State::Degraded).note(format!(
            "Closed applications are launched directly; open windows come forward through \
             {search_path}, for installed applications only. Results are verified through \
             accessibility."
        ))
    }

    fn probe(&self) -> Capabilities {
        let mut found = self.capture().probe();
        found.extend(self.input().probe());
        found.extend(self.tree().probe());
        let backends = kind().backends();
        if let Some(windows) = &self.parts.windows {
            let capability = |state| Capability::new(state, backends.focus, "os.window");
            let listing = match windows.available() {
                Ok(()) => capability(State::Supported),
                Err(why) => capability(State::Unavailable)
                    .because(Code::BackendUnavailable)
                    .note(why),
            };
            found.insert("window.list".into(), listing);
        }
        found.insert("window.focus".into(), Self::focus_capability(&found));
        let none = Capability::new(State::Unsupported, "none", "os.window");
        found.insert("window.move_resize".into(), none.because(Code::Unsupported));
        let session = |known: bool, backend: &str, code: Code| {
            let state = if known {
                State::Supported
            } else {
                State::Unavailable
            };
            Capability::new(state, backend, "os.session").because(Some(code).filter(|_| !known))
        };
        let state = &self.parts.state;
        let activity = session(
            state.idle_ms().is_some(),
            backends.idle,
            Code::ActivityUnknown,
        );
        found.insert("user_activity".into(), activity);
        let is_known = state.screen_lock() != Lock::Unknown;
        let lock = session(is_known, backends.lock, Code::LockStateUnknown);
        found.insert("screen_lock".into(), lock);
        for (name, backend, scope) in NAMES {
            found.entry(name.into()).or_insert_with(|| {
                Capability::new(State::Unavailable, backend, scope)
                    .because(Code::BackendUnavailable)
            });
        }
        capability::add_install_hints(&mut found);
        found
    }

    /// What the desktop can do now. The answers of the parts are kept until one
    /// of them changes; the grant is always read.
    #[must_use]
    pub fn capabilities(&self, refresh: bool) -> Snapshot {
        if refresh {
            self.capabilities.forget();
        }
        let windows = self.parts.windows.as_ref().map(|windows| windows.token());
        let token = json!([
            self.capture().token(),
            self.input().token(),
            self.tree().token(),
            windows,
        ]);
        let gate = self.gate();
        let authorization = Authorization {
            desktop_enabled: gate.is_enabled(),
            grant_remaining_seconds: gate.remaining_seconds(),
            hard_remaining_seconds: gate.hard_remaining_seconds(),
            screen_lock_state: match self.parts.state.screen_lock() {
                Lock::Locked => "known_locked",
                Lock::Unlocked => "known_unlocked",
                Lock::Unknown => "unknown",
            }
            .into(),
            revoke_epoch: gate.revoke_epoch(),
        };
        self.capabilities
            .snapshot(token, || self.probe(), authorization)
    }

    /// What a tool found out when it tried.
    pub fn record(&self, name: &str, capability: Capability) {
        self.capabilities.record(name, capability);
    }

    pub fn forget_capabilities(&self) {
        self.capabilities.forget();
    }

    /// Opens the screen share; it closes with the grant.
    pub fn start_capture(&self, pointer: Option<bool>) -> Result<Json> {
        if held(&self.timer.0).closed {
            return Err(closed());
        }
        self.track()?;
        let started = self.capture().start(pointer)?;
        self.capabilities.forget();
        self.follow_grant();
        Ok(started)
    }

    /// Closes what is open when the grant runs out, whose end may have moved.
    /// The notification too: a share that did not open must not leave it.
    pub fn follow_grant(&self) {
        let number = {
            let mut timer = held(&self.timer.0);
            timer.number += 1;
            self.timer.1.notify_all();
            if timer.closed {
                return;
            }
            timer.number
        };
        if !self.capture().is_open() && !notice::is_shown() {
            return;
        }
        let left = self.gate().remaining_seconds();
        if left == 0 {
            return;
        }
        let (timer, me) = (Arc::clone(&self.timer), Weak::clone(&self.me));
        thread::spawn(move || {
            let same = |timer: &mut Timer| timer.number == number;
            let time = Duration::from_secs(left + 2);
            let (timer, result) = timer
                .1
                .wait_timeout_while(held(&timer.0), time, same)
                .unwrap_or_else(PoisonError::into_inner);
            drop(timer);
            if result.timed_out()
                && let Some(runtime) = me.upgrade()
            {
                runtime.close_if_ended();
            }
        });
    }

    /// Whether the share itself believes to be open is not asked: a screen lock
    /// closes it without a word (measured), and closing twice costs nothing.
    pub fn close_if_ended(&self) {
        if held(&self.timer.0).closed {
            return;
        }
        if self.gate().is_unlocked() {
            return self.follow_grant();
        }
        if let Some(state) = self.gate().state_dir() {
            a11y::restore(&state);
        }
        notice::close();
        if let Err(error) = self.stop_capture() {
            log::warn!("the screen share was not closed: {error}");
        }
    }

    pub fn stop_capture(&self) -> Result<()> {
        self.stop_timer(false);
        let done = self.capture().close();
        self.capabilities.forget();
        done
    }

    fn stop_timer(&self, for_good: bool) {
        let mut timer = held(&self.timer.0);
        timer.number += 1;
        timer.closed |= for_good;
        self.timer.1.notify_all();
    }

    /// Moves the end of the grant, and with it the end of the share.
    pub fn touch(&self) -> bool {
        let done = self.gate().touch(self.gate().admitted().as_ref());
        if done {
            self.follow_grant();
        }
        done
    }

    /// Does `work` as the only one that writes to the desktop, and looks again
    /// before each of its actions whether it may. Call it after `gate.check`:
    /// the grant of that moment is the one it stays with. An error from before
    /// the first action has the state `not_started`.
    ///
    /// When `work` fails, everything it still holds is let go of before the
    /// next sequence can begin.
    pub fn write<T>(&self, tool: &str, work: impl FnOnce(&Guard) -> Result<T>) -> Result<T> {
        let token = self.gate().admitted();
        let verify = || {
            self.gate().verify(token.as_ref())?;
            self.follow_grant();
            Ok(())
        };
        let lock = self.parts.lock.as_ref();
        let slot = lock
            .map(|lock| lock.hold(tool, execution::WAIT))
            .transpose()?;
        let guard = Guard::new(Box::new(verify), slot, self.parts.limit);
        let done = guard
            .check()
            .and_then(|()| self.track())
            .and_then(|()| work(&guard))
            .and_then(|value| crate::cancel::check().map(|()| value));
        if done.is_err()
            && let Err(error) = self.input().release_all()
        {
            log::warn!("what the ended sequence held was not released: {error}");
        }
        done
    }

    /// Closes what the grant opened; the runtime itself stays.
    pub fn release(&self) {
        self.stop_timer(false);
        for (name, done) in [
            ("input", self.input().close()),
            ("capture", self.capture().close()),
            ("accessibility", self.tree().close()),
        ] {
            if let Err(error) = done {
                log::warn!("{name}: the cleanup failed: {error}");
            }
        }
        self.capabilities.forget();
    }

    /// The end of it all. A second time does nothing.
    pub fn close(&self) {
        if held(&self.timer.0).closed {
            return;
        }
        self.stop_timer(true);
        if let Err(error) = self.gate().close() {
            log::warn!("the desktop's frame was not closed: {error}");
        }
        drop(held(&self.watch).take());
        self.release();
    }
}
