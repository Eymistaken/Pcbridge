//! The one gate that everything on the desktop goes through.
//!
//! 1. `[desktop] enabled`: off when the key is missing.
//! 2. A grant for some minutes, kept on disk: a restart neither loses nor
//!    lengthens it. It slides with each action and never beyond its hard end.
//! 3. The screen lock: nothing is typed behind a locked screen.
//! 4. Someone at the machine: writing waits until nobody has used the keyboard
//!    or the pointer for a while. `force` skips this and nothing else.
//! 5. A limit of actions per second, and the audit log.
//!
//! What cannot be read counts as "no".

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::errors::{Code, Error, Result};
use super::frame::{self, Owner};
use super::lease::{Store, Token};
use super::provider::Grants;
use super::session::{Kind, bus_names, busctl, environment, kind, refresh, support_note};
use super::{a11y, hyprland, notice};
use crate::config::Config;
use crate::jobs::now;
use crate::paths::uid;
use crate::session::{self, PerSession};
use crate::{audit, native, seam};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lock {
    Locked,
    Unlocked,
    Unknown,
}

/// What the gate has to know about the session.
pub trait State: Send + Sync {
    fn screen_lock(&self) -> Lock;
    /// Milliseconds since the last input; none when that is not known.
    fn idle_ms(&self) -> Option<u64>;
}

/// This computer's session.
pub struct Session;

impl State for Session {
    fn screen_lock(&self) -> Lock {
        match is_screen_locked() {
            Some(true) => Lock::Locked,
            Some(false) => Lock::Unlocked,
            None => Lock::Unknown,
        }
    }

    fn idle_ms(&self) -> Option<u64> {
        idle_ms()
    }
}

/// The desktop now, looked for again when this process was started before it.
#[must_use]
pub fn desktop() -> Kind {
    refresh();
    kind()
}

type Name = [&'static str; 3];
const FREEDESKTOP: Name = [
    "org.freedesktop.ScreenSaver",
    "/ScreenSaver",
    "org.freedesktop.ScreenSaver",
];
const GNOME: Name = [
    "org.gnome.ScreenSaver",
    "/org/gnome/ScreenSaver",
    "org.gnome.ScreenSaver",
];
const CINNAMON: Name = [
    "org.cinnamon.ScreenSaver",
    "/org/cinnamon/ScreenSaver",
    "org.cinnamon.ScreenSaver",
];
const XFCE: Name = [
    "org.xfce.ScreenSaver",
    "/org/xfce/ScreenSaver",
    "org.xfce.ScreenSaver",
];
const XFCE_OTHER: Name = [
    "org.freedesktop.ScreenSaver",
    "/org/freedesktop/ScreenSaver",
    "org.freedesktop.ScreenSaver",
];

fn call([name, path, interface]: Name, method: &str) -> Option<Json> {
    busctl(&["call", name, path, interface, method]).map(|mut data| data[0].take())
}

/// None when nothing says so.
#[must_use]
pub fn is_screen_locked() -> Option<bool> {
    if let Some(answer) = seam::replaced("state.is_screen_locked", ()) {
        return answer.ok().flatten();
    }
    match desktop() {
        Kind::Kde => call(FREEDESKTOP, "GetActive")?.as_bool(),
        Kind::Gnome => call(GNOME, "GetActive")?.as_bool(),
        Kind::Hyprland => hyprland::is_locked(),
        Kind::Cinnamon => is_x11_locked(&[CINNAMON]),
        Kind::Xfce => is_x11_locked(&[XFCE, XFCE_OTHER]),
        Kind::Unknown => None,
    }
}

/// The locker's answer with logind's. light-locker locks by going to the login
/// screen and says "not active" meanwhile; that the session is not the active
/// one is what shows it (measured on Debian 12).
fn is_x11_locked(lockers: &[Name]) -> Option<bool> {
    let names = bus_names();
    let running = lockers
        .iter()
        .find(|locker| names.iter().any(|name| name == locker[0]));
    let locker = running.map(|locker| call(*locker, "GetActive").and_then(|v| v.as_bool()));
    let (active, hint) = logind_session();
    if locker == Some(Some(true)) || active == Some(false) || hint == Some(true) {
        return Some(true);
    }
    let open = matches!(locker, None | Some(Some(false)));
    (open && active == Some(true) && hint == Some(false)).then_some(false)
}

/// (Active, LockedHint) of the user's graphical session.
fn logind_session() -> (Option<bool>, Option<bool>) {
    let login = "org.freedesktop.login1";
    let ask = |args: &[&str]| {
        let args = [&["--system", "--json=short"], args].concat();
        let mut command = std::process::Command::new("busctl");
        let done = crate::command::run(command.args(args), Duration::from_secs(5)).ok()?;
        let answer: Json = serde_json::from_slice(&done.stdout)
            .ok()
            .filter(|_| done.ok())?;
        answer.get("data").cloned()
    };
    let session = || {
        let manager = "org.freedesktop.login1.Manager";
        let user = uid().to_string();
        let user = ask(&[
            "call",
            login,
            "/org/freedesktop/login1",
            manager,
            "GetUser",
            "u",
            &user,
        ])?;
        let of_user = "org.freedesktop.login1.User";
        let display = ask(&["get-property", login, user[0].as_str()?, of_user, "Display"])?;
        display[1]
            .as_str()
            .filter(|path| *path != "/")
            .map(String::from)
    };
    let Some(session) = session() else {
        return (None, None);
    };
    let of_session = "org.freedesktop.login1.Session";
    let property =
        |name: &str| ask(&["get-property", login, &session, of_session, name])?.as_bool();
    (property("Active"), property("LockedHint"))
}

#[must_use]
pub fn idle_ms() -> Option<u64> {
    if let Some(answer) = seam::replaced("state.idle_ms", ()) {
        return answer.ok().flatten();
    }
    match desktop() {
        Kind::Unknown => None,
        Kind::Gnome => {
            let name = "org.gnome.Mutter.IdleMonitor";
            call(
                [name, "/org/gnome/Mutter/IdleMonitor/Core", name],
                "GetIdletime",
            )?
            .as_u64()
        }
        _ => match seam::replaced("state.read_idle_ms", ()) {
            Some(answer) => answer.ok().flatten(),
            None => frame::read_idle_ms(None, None),
        },
    }
}

fn check_lock(lock: Lock) -> Result<()> {
    match lock {
        Lock::Unlocked => Ok(()),
        Lock::Locked => Err(Error::safety(
            Code::ScreenLocked,
            "The screen is locked. No input is sent behind a locked screen — unlock it at the \
             machine.",
        )
        .retry()
        .action("Unlock the local desktop session and retry.")),
        Lock::Unknown => {
            let note = support_note(&environment());
            let note = if note.is_empty() {
                note
            } else {
                format!(" {note}")
            };
            Err(Error::safety(
                Code::LockStateUnknown,
                format!(
                    "The screen lock state could not be read. No desktop action starts before it \
                     is confirmed that the session is unlocked.{note}"
                ),
            )
            .retry()
            .action("Restore the desktop session connection and retry."))
        }
    }
}

fn seconds(number: u64) -> String {
    format!("{number} second{}", if number == 1 { "" } else { "s" })
}

/// Worded so that an agent takes the right next step. Mostly nobody fights
/// over the mouse: the user typed the request on this machine a moment ago, or
/// the last input was the agent's own. An older text only said "pass
/// force=true", and agents read it as a locked desktop and stopped.
fn user_active(idle: u64, guard: u64) -> Box<Error> {
    let used = if idle < 1000 {
        "just now".into()
    } else {
        format!("{} ago", seconds(idle / 1000))
    };
    let wait = seconds((guard - idle).div_ceil(1000).max(1));
    Error::safety(
        Code::UserActive,
        format!(
            "The keyboard or pointer was used {used}. Write actions wait until nobody has used \
             them for {} ([desktop] idle_guard_seconds), so an agent and a person at the machine \
             do not fight over them. Right after the user types a request on this machine this \
             refusal is expected: that keystroke was the request. pcbridge's own keyboard and \
             pointer actions count too. If the user asked you for this desktop work, call the same \
             tool again with force=true (a parameter of this tool, not of desktop_unlock; pcb-do \
             takes --force) and keep passing it for the rest of that work. If nobody asked you, or \
             someone else may be using the machine, do not force: retry in about {wait} or ask the \
             user.",
            seconds(guard / 1000)
        ),
    )
    .retry()
    .action(format!(
        "If the user asked for this desktop work, retry the same call with force=true; otherwise \
         wait about {wait} for the machine to be idle, or ask the user."
    ))
}

pub struct Gate {
    pub cfg: Arc<Config>,
    pub store: Store,
    state: Box<dyn State>,
    /// When each session acted within the last second.
    events: Arc<PerSession<VecDeque<Instant>>>,
    /// The frame of the grant this process opened, and whether it is closed.
    owner: Mutex<(Option<Owner>, bool)>,
}

impl Gate {
    #[must_use]
    pub fn new(cfg: Arc<Config>, state: Box<dyn State>) -> Self {
        Self {
            store: Store::new(&cfg.state_dir),
            state,
            events: PerSession::new(64),
            owner: Mutex::default(),
            cfg,
        }
    }

    /// Whether control needs a frame that is proven to be on the screen: where
    /// nothing else shows the grant for certain.
    #[must_use]
    pub fn needs_frame(&self) -> bool {
        let kind = desktop();
        kind == Kind::Hyprland || kind.is_x11()
    }

    /// Whether that frame is there; always where none is needed.
    #[must_use]
    pub fn has_frame(&self, token: Option<&Token>, everywhere: bool) -> bool {
        if !self.needs_frame() {
            return true;
        }
        let Some(token) = token else {
            return false;
        };
        let binary = native::discover(&self.cfg.native);
        binary
            .is_ok_and(|binary| frame::is_visible(&self.cfg.state_dir, token, &binary, everywhere))
    }

    fn check_frame(&self, token: &Token, everywhere: bool) -> Result<()> {
        if self.has_frame(Some(token), everywhere) {
            return Ok(());
        }
        Err(Error::safety(
            Code::BackendUnavailable,
            "The native grant frame has no fresh presentation evidence. Desktop control is paused.",
        )
        .retry()
        .action("Restore the visible grant frame and run pcbridge doctor."))
    }

    fn check_enabled(&self) -> Result<()> {
        if self.cfg.desktop.enabled {
            return Ok(());
        }
        Err(Error::safety(
            Code::DesktopDisabled,
            "Desktop control is disabled. To enable it, set `[desktop] enabled = true` in the \
             pcbridge config and restart pcbridge (`pcbridge update`). (It is off by default on \
             purpose: it means access to every application in your session.)",
        )
        .action("Enable desktop control in config.toml and restart pcbridge."))
    }

    fn check_desktop(&self) -> Result<()> {
        if desktop() != Kind::Unknown {
            return Ok(());
        }
        Err(Error::safety(
            Code::BackendUnavailable,
            "Desktop control is unavailable for unknown until its lock state and visible grant \
             frame are verified.",
        )
        .action("Run pcbridge doctor to inspect the desktop session."))
    }

    fn check_activity_known(&self) -> Result<u64> {
        self.state.idle_ms().ok_or_else(|| {
            Error::safety(
                Code::ActivityUnknown,
                format!(
                    "User activity could not be read. {} actions require a reliable idle observer, \
                     including with force=true.",
                    desktop().backends().name
                ),
            )
            .retry()
            .action("Restore the native idle watcher and run pcbridge doctor.")
        })
    }

    fn grant_required(&self) -> Box<Error> {
        Error::safety(
            Code::GrantRequired,
            format!(
                "Desktop control is locked right now. Grant time-limited access with \
                 desktop_unlock first (default {} minutes).",
                self.cfg.desktop.unlock_default_minutes
            ),
        )
        .retry()
        .action("Call desktop_unlock before using desktop tools.")
    }

    /// Whether what this grant opened may stay open. It lets nobody act and
    /// moves no end; the screen lock shows in the frame, which the helper takes
    /// away, so a slow question to the locker cannot delay an emergency.
    pub fn check_resources(&self, token: &Token) -> Result<()> {
        self.check_enabled()?;
        self.check_desktop()?;
        let lease = self.store.read();
        if !lease.is_native_eligible(now()) || lease.identity() != *token {
            return Err(Error::safety(
                Code::Revoked,
                "The resource's desktop grant ended.",
            ));
        }
        self.check_frame(token, false)?;
        if self.needs_frame() {
            self.check_activity_known()?;
        }
        Ok(())
    }

    /// Ends the frame this process owns, and with it only its own grant.
    pub fn close(&self) {
        let mut owner = self.owner.lock().unwrap_or_else(PoisonError::into_inner);
        owner.1 = true;
        close_owner(owner.0.take());
    }

    #[must_use]
    pub fn current_token(&self) -> Option<Token> {
        self.store.read().token(now())
    }

    #[must_use]
    pub fn revoke_epoch(&self) -> u64 {
        self.store.read().revoke_epoch
    }

    /// What `desktop_unlock` tells about the grant it opened.
    pub fn grant_info(&self, token: &Token) -> Result<Json> {
        let lease = self.store.read();
        if lease.token(now()).as_ref() != Some(token) {
            return Err(Error::safety(
                Code::Revoked,
                "The grant changed before desktop_unlock completed.",
            )
            .retry()
            .action("Inspect the current grant before requesting desktop control again."));
        }
        if self.needs_frame() {
            let safe = self
                .check_resources(token)
                .and_then(|()| self.check_frame(token, true));
            if safe.is_err() {
                let _ = self.store.revoke_if(token);
            }
            safe?;
        }
        Ok(json!({
            "grant_id": token.grant_id,
            "revoke_epoch": token.revoke_epoch,
            "until": lease.until,
            "hard_until": lease.hard_until,
        }))
    }

    #[must_use]
    pub fn remaining_seconds(&self) -> u64 {
        let lease = self.store.read();
        if self.needs_frame() && !self.has_frame(lease.token(now()).as_ref(), false) {
            return 0;
        }
        (lease.until - now()).max(0.0) as u64
    }

    #[must_use]
    pub fn hard_remaining_seconds(&self) -> u64 {
        (self.store.read().hard_until - now()).max(0.0) as u64
    }

    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.remaining_seconds() > 0
    }

    /// Opens a grant: what to say about it, and its token.
    pub fn unlock(&self, minutes: Option<i64>, reason: &str, by: &str) -> Result<(String, Token)> {
        let closed = || {
            Error::safety(Code::BackendUnavailable, "This desktop owner is closed.")
                .action("Use the resident desktop owner.")
        };
        if self.owner.lock().unwrap_or_else(PoisonError::into_inner).1 {
            return Err(closed());
        }
        self.check_desktop()?;
        if !self.needs_frame() {
            return self.grant(minutes, reason, by, "desktop_unlock");
        }
        self.check_enabled()?;
        check_lock(self.state.screen_lock())?;
        self.check_activity_known()?;
        // One at a time. `lock` ends the grant before it waits for this.
        let mut owner = self.owner.lock().unwrap_or_else(PoisonError::into_inner);
        if owner.1 {
            return Err(closed());
        }
        let (message, token) = self.grant(minutes, reason, by, "desktop_unlock_pending")?;
        let shown = self.show_frame(&mut owner.0, &token).and_then(|()| {
            check_lock(self.state.screen_lock())?;
            self.check_resources(&token)?;
            self.check_frame(&token, true)
        });
        if let Err(error) = shown {
            let _ = self.store.revoke_if(&token);
            let reason = "Native frame startup or safety validation failed";
            self.audit("desktop_unlock_denied", json!({ "reason": reason }));
            return Err(error);
        }
        self.audit(
            "desktop_unlock",
            json!({
                "grant_id": token.grant_id, "revoke_epoch": token.revoke_epoch,
                "visible_frame": true, "granted_by": by,
            }),
        );
        Ok((message, token))
    }

    fn show_frame(&self, owner: &mut Option<Owner>, token: &Token) -> Result<()> {
        if let Some(answer) = seam::replaced::<Json>("frame.open", (token,)) {
            return answer.map(drop).map_err(|raised| match raised {
                seam::Raised::Desktop(error) => error,
                seam::Raised::Other(text) => Error::safety(Code::BackendUnavailable, text),
            });
        }
        if owner.is_none() {
            let cfg = Arc::clone(&self.cfg);
            let on_exit = move |token: &Token| {
                let fields = json!({
                    "grant_id": token.grant_id, "revoke_epoch": token.revoke_epoch,
                });
                log::info!(
                    "{}",
                    audit::append(&cfg, "desktop_frame_owner_exit", fields)
                );
            };
            let binary = native::discover(&self.cfg.native)?;
            *owner = Some(Owner::new(&self.cfg.state_dir, binary, Arc::new(on_exit)));
        }
        owner
            .as_ref()
            .map_or(Ok(()), |owner| owner.open(token, Duration::from_secs(5)))
    }

    fn grant(
        &self,
        minutes: Option<i64>,
        reason: &str,
        by: &str,
        event: &str,
    ) -> Result<(String, Token)> {
        let spec = &self.cfg.desktop;
        // 0 is not "the default": longer than asked for is worse than shorter.
        let minutes = minutes.unwrap_or(spec.unlock_default_minutes);
        let minutes = minutes.min(spec.unlock_max_minutes).max(1);
        let until = now() + minutes as f64 * 60.0;
        let lease = self.store.grant(until, reason, by).map_err(|error| {
            Error::safety(
                Code::BackendUnavailable,
                format!("The desktop grant could not be stored: {error}"),
            )
        })?;
        self.audit(
            event,
            json!({
                "minutes": minutes,
                "reason": Some(reason).filter(|reason| !reason.is_empty()),
                "granted_by": by,
            }),
        );
        let time = chrono::Local::now() + chrono::Duration::minutes(minutes);
        let mut message = format!(
            "Desktop control granted for {minutes} minutes (until {}).",
            time.format("%H:%M")
        );
        if spec.unlock_idle_seconds > 0 {
            message.push_str(&format!(
                " It closes by itself {} seconds after the last desktop action; {minutes} minutes \
                 is the hard ceiling.",
                spec.unlock_idle_seconds
            ));
        }
        Ok((message, lease.identity()))
    }

    /// Ends the grant, whoever opened it.
    pub fn lock(&self) -> &'static str {
        let (epoch, left) = match self.store.revoke() {
            Ok((lease, left)) => (lease.revoke_epoch, left),
            Err(error) => {
                log::error!("the desktop grant could not be ended: {error}");
                (0, 0)
            }
        };
        close_owner(
            self.owner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .0
                .take(),
        );
        a11y::restore(&self.cfg.state_dir);
        notice::close();
        self.audit(
            "desktop_lock",
            json!({ "was_remaining": left, "revoke_epoch": epoch }),
        );
        if left > 0 {
            "Desktop control closed."
        } else {
            "Desktop control was already closed."
        }
    }

    /// Whether this grant is still open; its end moves away from now. An agent
    /// does not know which of its actions is the last one, so it forgets
    /// `desktop_lock`: the end follows the last action.
    #[must_use]
    pub fn touch(&self, token: &Token) -> bool {
        self.store
            .touch(token, self.cfg.desktop.unlock_idle_seconds)
            .unwrap_or(false)
    }

    fn within_rate(&self) -> bool {
        let limit = self.cfg.desktop.max_actions_per_second;
        let Ok(limit) = usize::try_from(limit) else {
            return true;
        };
        limit == 0
            || self.events.with(VecDeque::new, |events| {
                events.retain(|at| at.elapsed() <= Duration::from_secs(1));
                let free = events.len() < limit;
                if free {
                    events.push_back(Instant::now());
                }
                free
            })
    }

    /// Whether a tool may work now, and with which grant. Only a call that is
    /// let in moves the end of the grant.
    pub fn check(&self, write: bool, force: bool) -> Result<Token> {
        self.check_enabled()?;
        self.check_desktop()?;
        check_lock(self.state.screen_lock())?;
        let token = self.current_token().ok_or_else(|| self.grant_required())?;
        self.check_frame(&token, true)?;
        let framed = self.needs_frame();
        if write && (framed || !force) {
            let idle = if framed {
                self.check_activity_known()?
            } else {
                self.state.idle_ms().ok_or_else(|| {
                    Error::safety(
                        Code::ActivityUnknown,
                        "User activity could not be read. A write action only starts when the \
                         activity state is known or force=true is given explicitly.",
                    )
                    .retry()
                    .action("Restore the activity monitor or retry with explicit force.")
                })?
            };
            let guard = u64::try_from(self.cfg.desktop.idle_guard_seconds).unwrap_or(0) * 1000;
            if !force && idle < guard {
                return Err(user_active(idle, guard));
            }
        }
        if !self.within_rate() {
            return Err(Error::safety(
                Code::RateLimited,
                format!(
                    "Rate limit: at most {} actions per second. Try again in the next second.",
                    self.cfg.desktop.max_actions_per_second
                ),
            )
            .retry()
            .action("Retry after one second."));
        }
        if !self.touch(&token) {
            return Err(Error::safety(
                Code::GrantRequired,
                "Desktop control was closed during this call. Nothing starts without a new \
                 desktop_unlock grant.",
            )
            .retry()
            .action("Call desktop_unlock before using desktop tools."));
        }
        Ok(token)
    }

    /// Whether a sequence that was let in may make one more action: the screen
    /// is not locked and it is the same grant. The activity is not looked at
    /// again, since our own input resets it (measured), nor the rate, since the
    /// sequence keeps its own pace.
    pub fn verify(&self, token: Option<&Token>) -> Result<()> {
        self.check_enabled()?;
        self.check_desktop()?;
        check_lock(self.state.screen_lock())?;
        let token = token.ok_or_else(|| self.grant_required())?;
        // Whose grant it is comes first: a replaced one must be named so.
        if self.current_token().as_ref() == Some(token) {
            self.check_frame(token, true)?;
            if self.needs_frame() {
                self.check_activity_known()?;
            }
        }
        if self.touch(token) {
            return Ok(());
        }
        let current = self.store.read();
        if current.identity() == *token {
            return Err(Error::safety(
                Code::GrantExpired,
                "The desktop grant expired while this sequence was running; the remaining actions \
                 were not sent. To continue, grant access again with desktop_unlock, then read the \
                 screen again.",
            )
            .retry()
            .action(
                "Call desktop_unlock again, re-read the screen, then send the remaining \
                     actions.",
            ));
        }
        if current.is_active(now()) {
            return Err(Error::safety(
                Code::Revoked,
                "Desktop access was granted anew while this sequence was running; the sequence \
                 that started under the old grant was stopped and the rest was not sent. Read the \
                 screen again and send the rest in a new call.",
            )
            .retry()
            .action("Re-read the screen and send the remaining actions in a new call."));
        }
        Err(Error::safety(
            Code::Revoked,
            "The desktop grant was closed while this sequence was running; the remaining actions \
             were not sent. Do not continue until the user grants access again.",
        )
        .action("Stop here; continue only after the user grants desktop_unlock again."))
    }

    /// Records what was done, never what it was about; which client asked is
    /// added when it is known.
    pub fn audit(&self, event: &str, mut fields: Json) {
        if fields.get("client").is_none_or(Json::is_null)
            && let (Some(client), Some(fields)) = (session::client_name(), fields.as_object_mut())
        {
            fields.insert("client".into(), client.into());
        }
        log::info!("{}", audit::append(&self.cfg, event, fields));
    }

    /// One line for `system_status`.
    #[must_use]
    pub fn status_line(&self) -> String {
        if !self.cfg.desktop.enabled {
            return "desktop control: disabled (config.toml → [desktop] enabled)".into();
        }
        let left = self.remaining_seconds();
        if left == 0 {
            return if self.needs_frame() && self.current_token().is_some() {
                "desktop control: paused (visible grant frame unavailable)"
            } else {
                "desktop control: enabled but locked (waiting for desktop_unlock)"
            }
            .into();
        }
        let lock = match self.state.screen_lock() {
            Lock::Locked => " · SCREEN LOCKED",
            Lock::Unknown => " · SCREEN STATE UNKNOWN",
            Lock::Unlocked => "",
        };
        // One number alone would mislead: the grant was opened for 15 minutes.
        let hard = self.hard_remaining_seconds();
        let time = |seconds: u64| format!("{} min {} s", seconds / 60, seconds % 60);
        let hard = if hard > left {
            format!(" · hard ceiling {}", time(hard))
        } else {
            String::new()
        };
        format!("desktop control: granted, {} left{hard}{lock}", time(left))
    }
}

thread_local! {
    /// The grant that this thread's call was let in with.
    static ADMITTED: RefCell<Option<Token>> = const { RefCell::new(None) };
}

/// For a thread that works for the call of another one.
pub fn set_admitted(token: Option<Token>) {
    ADMITTED.set(token);
}

impl Grants for Gate {
    fn is_enabled(&self) -> bool {
        self.cfg.desktop.enabled
    }
    fn needs_frame(&self) -> bool {
        Self::needs_frame(self)
    }
    fn check(&self, write: bool, force: bool) -> Result<Token> {
        set_admitted(None);
        let token = Self::check(self, write, force)?;
        set_admitted(Some(token.clone()));
        Ok(token)
    }
    fn verify(&self, token: Option<&Token>) -> Result<()> {
        Self::verify(self, token)
    }
    fn check_resources(&self, token: &Token) -> Result<()> {
        Self::check_resources(self, token)
    }
    fn admitted(&self) -> Option<Token> {
        ADMITTED.with_borrow(Clone::clone)
    }
    fn current_token(&self) -> Option<Token> {
        Self::current_token(self)
    }
    fn touch(&self, token: Option<&Token>) -> bool {
        let token = token.cloned().or_else(|| Self::current_token(self));
        token.is_some_and(|token| Self::touch(self, &token))
    }
    fn unlock(&self, minutes: Option<i64>, reason: &str, by: &str) -> Result<(String, Token)> {
        set_admitted(None);
        let (message, token) = Self::unlock(self, minutes, reason, by)?;
        set_admitted(Some(token.clone()));
        Ok((message, token))
    }
    fn grant_info(&self, token: &Token) -> Result<Json> {
        Self::grant_info(self, token)
    }
    fn lock(&self) -> String {
        set_admitted(None);
        Self::lock(self).into()
    }
    fn revoke_epoch(&self) -> u64 {
        Self::revoke_epoch(self)
    }
    fn remaining_seconds(&self) -> u64 {
        Self::remaining_seconds(self)
    }
    fn hard_remaining_seconds(&self) -> u64 {
        Self::hard_remaining_seconds(self)
    }
    fn status_line(&self) -> String {
        Self::status_line(self)
    }
    fn audit(&self, event: &str, fields: Json) {
        Self::audit(self, event, fields);
    }
    fn close(&self) -> Result<()> {
        Self::close(self);
        Ok(())
    }
    fn state_dir(&self) -> Option<PathBuf> {
        Some(self.cfg.state_dir.clone())
    }
}

fn close_owner(owner: Option<Owner>) {
    if seam::replaced::<Json>("frame.close", ()).is_none() {
        drop(owner);
    }
}
