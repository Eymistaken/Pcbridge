//! The screen through the native helper: the share that opens with the grant,
//! its frames, the screen history and recordings.
//!
//! The share opens at `desktop_unlock` and not with the first picture: its sign
//! in the panel is how the user sees that an agent can look.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use super::capability::{Capabilities, Capability, State};
use super::capture::{self, Check, Region, Screen, Shot, Taken, table};
use super::errors::{Category, Code, Error, Result};
use super::helper::{Bound, Create, ready, token};
use super::lease::Token;
use super::monitors::{self, Monitor};
use super::provider::{Capture, Helper, Place, Recording, SharedGrants, Wanted};
use super::session::{Kind, kind};
use super::{focused, helper, kwin, recording, windows};
use crate::config::Config;
use crate::jobs::now;
use crate::native::Reply;
use crate::{native, seam, text};

/// A frame that did not come in this time does not come.
const FRAME: Duration = Duration::from_secs(8);
/// A session of the compositor's: each step of opening one may take 10 s.
const OPEN: Duration = Duration::from_secs(45);
/// How often a tool call may ask to keep the history open.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// How long `desktop_unlock` waits for it.
const HISTORY_WAIT: Duration = Duration::from_secs(10);

/// What takes the pictures on this desktop.
#[must_use]
pub fn backend_name() -> &'static str {
    match kind() {
        Kind::Gnome => "linux.mutter.pipewire",
        Kind::Kde => "linux.kwin.screenshot2",
        Kind::Hyprland => "linux.hyprland.image-copy",
        Kind::Cinnamon | Kind::Xfce => "linux.x11.getimage",
        Kind::Unknown => "unavailable",
    }
}

/// How the helper names a monitor. One for another compositor refuses it.
fn display_id(connector: &str) -> String {
    let scheme = match kind() {
        Kind::Gnome => "mutter",
        Kind::Kde => "kwin",
        Kind::Cinnamon | Kind::Xfce => "x11",
        kind => kind.id(),
    };
    format!("{scheme}:{connector}")
}

fn unavailable(message: impl Into<String>) -> Box<Error> {
    Error::new(Code::BackendUnavailable, Category::Capability, message)
        .retry()
        .action("Check the native capture helper and the desktop grant.")
        .backend(backend_name())
}

/// One question for the history, on a thread of its own.
#[derive(Default)]
struct Ask {
    done: Mutex<bool>,
    ended: Condvar,
}

impl Ask {
    fn is_done(&self) -> bool {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn finish(&self) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.ended.notify_all();
    }
    fn wait(&self, time: Duration) {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.ended.wait_timeout_while(done, time, |done| !*done));
    }
}

#[derive(Default)]
struct Status {
    open: bool,
    pointer: bool,
    /// One for each share: an answer that comes late is of an older one.
    number: u64,
    asked: Option<Instant>,
    ask: Option<Arc<Ask>>,
    /// This helper has no history.
    no_history: bool,
    /// The audit log names the history that the helper has.
    audited: bool,
}

struct Inner {
    cfg: Arc<Config>,
    gate: SharedGrants,
    helper: Bound,
    session: String,
    state: Mutex<Status>,
}

#[derive(Clone)]
pub struct Share(Arc<Inner>);

impl Share {
    #[must_use]
    pub fn new(cfg: Arc<Config>, gate: SharedGrants, create: Create) -> Self {
        let mut random = [0; 6];
        let _ = getrandom::fill(&mut random);
        let state = Status {
            pointer: cfg.desktop.include_pointer,
            ..Status::default()
        };
        Self(Arc::new(Inner {
            cfg,
            gate,
            helper: Bound::new(create),
            session: format!("pcb-{}", text::hex(&random)),
            state: Mutex::new(state),
        }))
    }

    fn state(&self) -> MutexGuard<'_, Status> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn token(&self) -> Result<Token> {
        token(
            &*self.0.gate,
            "native capture cannot be requested",
            backend_name(),
        )
    }

    fn helper(&self, token: &Token) -> Result<Arc<dyn Helper>> {
        self.0.helper.for_grant(token, |_| ())
    }

    /// Sends one request under this grant and for the monitors as they are.
    fn request(
        &self,
        helper: &dyn Helper,
        method: &str,
        token: &Token,
        mut params: Json,
        timeout: Duration,
    ) -> Result<Reply> {
        params["grant_id"] = token.grant_id.as_str().into();
        params["revoke_epoch"] = token.revoke_epoch.into();
        params["topology_id"] = monitors::topology_id(&table()?).into();
        helper.request(method, params, Vec::new(), timeout)
    }

    /// Opens the share. No frame is read.
    fn open(&self, pointer: bool) -> Result<Json> {
        self.state().pointer = pointer;
        let token = self.token()?;
        let helper = self.helper(&token)?;
        let params = json!({ "session_id": self.0.session, "include_pointer": pointer });
        let reply = self.request(&*helper, "capture.session_open", &token, params, OPEN);
        let reply = match reply {
            // A helper from before this method opens with the first frame.
            Err(error)
                if error.code == Code::Unsupported
                    && helper.has("capture.session_open") != Some(true)
                    && kind() != Kind::Hyprland =>
            {
                None
            }
            reply => Some(reply?.result),
        };
        self.state().open = true;
        let outcome = reply.as_ref().and_then(|reply| reply["outcome"].as_str());
        Ok(json!({
            "already": outcome == Some("reused"),
            "on_demand": reply.is_none(),
            "outcome": outcome.unwrap_or_default(),
        }))
    }

    fn close(&self) {
        {
            let mut state = self.state();
            let (pointer, number) = (state.pointer, state.number + 1);
            *state = Status {
                pointer,
                number,
                ..Status::default()
            };
        }
        self.0.helper.close();
    }

    /// Asks the helper to keep the history open. It never opens it again by
    /// itself after a screen lock, so the daemon asks with every tool call; the
    /// question has its own thread, since a tool must not wait for it. Asking
    /// for one that is open changes nothing. Nothing about it is an error.
    fn keep_history(&self, wait: bool) {
        let seconds = self.0.cfg.desktop.screen_buffer_seconds;
        if seconds <= 0 || !recording::is_possible(kind()) {
            return;
        }
        let Ok(token) = self.token() else {
            return;
        };
        let ask = {
            let mut state = self.state();
            if state.no_history || !state.open {
                return;
            }
            match state.ask.clone().filter(|ask| !ask.is_done()) {
                Some(running) => running,
                None if !wait && state.asked.is_some_and(|at| at.elapsed() < ASK_AGAIN) => return,
                None => {
                    state.asked = Some(Instant::now());
                    let ask = Arc::new(Ask::default());
                    state.ask = Some(Arc::clone(&ask));
                    let (share, ours, number) = (self.clone(), Arc::clone(&ask), state.number);
                    thread::spawn(move || {
                        share.open_history(&token, number);
                        ours.finish();
                    });
                    ask
                }
            }
        };
        if wait {
            ask.wait(HISTORY_WAIT);
        }
    }

    fn open_history(&self, token: &Token, number: u64) {
        let desktop = &self.0.cfg.desktop;
        // Never a new helper from here: only the one of the share.
        let Some(helper) = self.0.helper.of(token) else {
            return;
        };
        let failed = |unknown: bool| {
            let mut state = self.state();
            if state.number == number {
                state.audited = false;
                state.no_history |= unknown;
            }
        };
        if helper.has("capture.buffer") == Some(false) {
            return failed(true);
        }
        let (seconds, fps, megabytes) = (
            desktop.screen_buffer_seconds,
            desktop.screen_buffer_fps,
            desktop.screen_buffer_max_mb,
        );
        let params = json!({
            "include_pointer": self.state().pointer, "seconds": seconds, "fps": fps,
            "max_bytes": megabytes * 1024 * 1024,
        });
        let answer = match self.request(&*helper, "capture.buffer_open", token, params, OPEN) {
            Ok(reply) => reply.result,
            Err(error) => {
                log::info!(
                    "the screen history was not opened: {:?} {error}",
                    error.code
                );
                let old = error.code == Code::Unsupported;
                return failed(old && helper.has("capture.buffer") != Some(true));
            }
        };
        let outcome = answer["outcome"].as_str().unwrap_or_default();
        let is_new = {
            let mut state = self.state();
            let ours = state.number == number;
            // The helper may have opened it after we stopped waiting.
            let is_new = ["opened", "recreated"].contains(&outcome)
                || (outcome == "reused" && !state.audited);
            state.audited |= ours && !outcome.is_empty();
            ours && is_new
        };
        if is_new {
            self.0.gate.audit(
                "screen_buffer_open",
                json!({
                    "outcome": outcome, "seconds": seconds, "fps": fps, "max_mb": megabytes,
                    "monitors": answer["monitors"].as_array().map(Vec::len),
                }),
            );
        }
    }

    /// The helper of this grant that records, made when there is none.
    fn recorder(&self, token: &Token) -> Result<Arc<dyn Helper>> {
        let helper = self.helper(token)?;
        helper.start()?;
        if helper.has("capture.record") == Some(true) {
            return Ok(helper);
        }
        Err(Error::new(
            Code::Unsupported,
            Category::Capability,
            "screen recording needs a native helper of this version on GNOME, KDE Plasma, \
             Hyprland or an X11 desktop",
        )
        .action("Use screen_capture for single pictures.")
        .scope("os.capture")
        .backend(backend_name()))
    }

    fn recording(&self, what: Recording) -> Result<(Json, Vec<u8>)> {
        let seconds = Duration::from_secs;
        let reply = match what {
            Recording::Status | Recording::Stop => {
                // Only the one that lives has something to tell.
                let Some(helper) = self.0.helper.live() else {
                    return Ok((Json::Null, Vec::new()));
                };
                let (method, time) = match what {
                    Recording::Stop => ("capture.record_stop", 15),
                    _ => ("capture.record_status", 10),
                };
                helper.request(method, json!({}), Vec::new(), seconds(time))?
            }
            Recording::Start(mut params) => {
                let token = self.token()?;
                let helper = self.recorder(&token)?;
                if params["include_pointer"].is_null() {
                    params["include_pointer"] = self.state().pointer.into();
                }
                self.request(&*helper, "capture.record_start", &token, params, OPEN)?
            }
            Recording::Frame(id, number) => {
                let token = self.token()?;
                let params = json!({
                    "id": id, "number": number,
                    "grant_id": token.grant_id, "revoke_epoch": token.revoke_epoch,
                });
                let helper = self.recorder(&token)?;
                helper.request("capture.record_frame", params, Vec::new(), seconds(20))?
            }
            Recording::Clip {
                seconds: length,
                space,
            } => {
                let token = self.token()?;
                let helper = self.recorder(&token)?;
                let mut params = space;
                params["seconds"] = length.into();
                self.request(&*helper, "capture.buffer_clip", &token, params, seconds(30))?
            }
            Recording::History => self.history("capture.buffer_status", json!({}), 10)?,
            Recording::Index { after, limit } => self.history(
                "capture.buffer_index",
                json!({ "after": after, "limit": limit }),
                20,
            )?,
            Recording::HistoryFrame(number) => {
                self.history("capture.buffer_frame", json!({ "number": number }), 20)?
            }
        };
        Ok((reply.result, reply.binary))
    }

    fn history(&self, method: &str, params: Json, seconds: u64) -> Result<Reply> {
        let token = self.token()?;
        let helper = self.0.helper.of(&token).ok_or_else(|| {
            Error::new(
                Code::BufferNotOpen,
                Category::Capture,
                "the screen history is not open (it opens with the desktop grant)",
            )
            .retry()
            .action("Call desktop_unlock, or use screen_record to record.")
            .scope("os.capture")
            .backend(backend_name())
        })?;
        self.request(
            &*helper,
            method,
            &token,
            params,
            Duration::from_secs(seconds),
        )
    }
}

impl Screen for Share {
    fn is_open(&self) -> bool {
        self.state().open
    }

    fn set_pointer(&self, shown: bool) {
        self.state().pointer = shown;
    }

    fn frame(&self, connector: &str) -> Result<Taken> {
        if !self.is_open() {
            return Err(unavailable(
                "native capture is not ready (it opens when the desktop grant is given)",
            ));
        }
        let token = self.token()?;
        let helper = self.helper(&token)?;
        let began = now();
        let params = json!({
            "display_id": display_id(connector),
            "session_id": self.0.session,
            "timeout_ms": FRAME.as_millis() as u64,
            "freshness": "after_request",
            "include_pointer": self.state().pointer,
        });
        let time = FRAME + Duration::from_secs(5);
        let reply = self.request(&*helper, "capture.frame", &token, params, time)?;
        if reply.binary.is_empty() {
            return Err(unavailable(format!("empty frame returned for {connector}")));
        }
        if kind() == Kind::Hyprland {
            self.0.gate.verify(Some(&token))?;
        }
        // The frame shows this moment, not the one when it was asked for.
        let waited = reply.result["wait_ms"].as_f64().unwrap_or(0.0);
        Ok(Taken {
            png: reply.binary,
            at: Some(began + waited / 1000.0),
        })
    }

    /// Hyprland: the grant, the monitors and the window stay the same until the
    /// pictures are out.
    fn guard(&self, what: &str) -> Result<Option<Check>> {
        if kind() != Kind::Hyprland {
            return Ok(None);
        }
        let (share, token) = (self.clone(), self.token()?);
        let now = |()| monitors::list_now().map_err(unavailable);
        let layout = |table: &[Monitor]| {
            let names: Vec<_> = table
                .iter()
                .map(|monitor| monitor.connector.clone())
                .collect();
            (monitors::topology_id(table), names)
        };
        let before = layout(&now(())?);
        let window = what.trim().eq_ignore_ascii_case("window");
        let window = if window {
            Some(windows::focused_region()?.1)
        } else {
            None
        };
        Ok(Some(Box::new(move || {
            share.0.gate.verify(Some(&token))?;
            if layout(&table()?) != before {
                return Err(Error::new(
                    Code::DisplayChanged,
                    Category::Capture,
                    "The output layout changed while the screenshot was being prepared",
                )
                .retry()
                .action("Capture the current layout again.")
                .backend(backend_name()));
            }
            window.as_ref().map_or(Ok(()), |window| window())
        })))
    }
}

/// The screen, for the tools.
pub struct NativeCapture {
    cfg: Arc<Config>,
    share: Box<dyn SharedScreen>,
}

/// What `NativeCapture` needs of a share beyond its frames.
pub trait SharedScreen: Screen + Send + Sync {
    fn open(&self, pointer: bool) -> Result<Json>;
    fn close(&self) -> Result<()>;
    fn keep_history(&self, _wait: bool) {}
    fn recording(&self, _what: Recording) -> Result<(Json, Vec<u8>)> {
        Err(Error::new(
            Code::Unsupported,
            Category::Capability,
            "this capture backend does not record",
        )
        .action("Use screen_capture for single pictures.")
        .scope("os.capture")
        .backend(backend_name()))
    }
}

impl SharedScreen for Share {
    fn open(&self, pointer: bool) -> Result<Json> {
        Self::open(self, pointer)
    }
    fn close(&self) -> Result<()> {
        Self::close(self);
        Ok(())
    }
    fn keep_history(&self, wait: bool) {
        Self::keep_history(self, wait);
    }
    fn recording(&self, what: Recording) -> Result<(Json, Vec<u8>)> {
        Self::recording(self, what)
    }
}

impl NativeCapture {
    #[must_use]
    pub fn new(cfg: Arc<Config>, share: Box<dyn SharedScreen>) -> Self {
        Self { cfg, share }
    }

    /// Whether the helper of this Hyprland can copy the screen: it is asked,
    /// since the protocols differ between versions.
    fn hyprland_ready(&self) -> std::result::Result<(), String> {
        if let Some(Ok(why)) = seam::replaced::<Option<String>>("share.hyprland_ready", ()) {
            return why.map_or(Ok(()), Err);
        }
        let helper = helper::create(&self.cfg)().map_err(|error| error.message)?;
        let reply = helper.request(
            "capabilities",
            json!({}),
            Vec::new(),
            Duration::from_secs(2),
        );
        helper.close();
        let answer = reply.map_err(|error| error.message)?.result;
        let entries = answer["capabilities"].as_array();
        let Some(entries) = entries.filter(|_| answer["backend"] == backend_name()) else {
            return Err("The native helper did not confirm the Hyprland image-copy backend".into());
        };
        let entry = entries
            .iter()
            .find(|entry| entry["name"] == "capture.monitor");
        if entry.is_some_and(|entry| entry["status"] == "supported") {
            return Ok(());
        }
        let reason = entry.and_then(|entry| entry["reason"].as_str());
        Err(reason
            .unwrap_or("Native image-copy protocols are unavailable")
            .into())
    }

    fn monitor_capability(&self) -> Capability {
        let capability = |state| Capability::new(state, backend_name(), "os.capture");
        if kind() == Kind::Unknown {
            return capability(State::Unavailable)
                .because(Code::BackendUnavailable)
                .note("No native capture backend is ready for this compositor.");
        }
        if monitors::list().is_err() {
            return Capability::new(State::Unavailable, kind().backends().display, "os.capture")
                .because(Code::DisplayMappingUnknown);
        }
        if let Err(why) = ready(&self.cfg) {
            return capability(State::Unavailable)
                .because(Code::DependencyMissing)
                .note(why);
        }
        let hyprland = if kind() == Kind::Hyprland {
            self.hyprland_ready()
        } else {
            Ok(())
        };
        if let Err(why) = hyprland {
            return capability(State::Unavailable)
                .because(Code::BackendUnavailable)
                .note(why);
        }
        let allowed = || {
            let given = seam::replaced("share.kwin_allows", ()).and_then(std::result::Result::ok);
            let helper = || native::discover(&self.cfg.native);
            given.unwrap_or_else(|| helper().is_ok_and(|helper| kwin::allows(&helper)))
        };
        if kind() == Kind::Kde && !allowed() {
            return capability(State::PermissionRequired)
                .because(Code::PermissionRequired)
                .note(
                    "KWin allows screenshots only to programs its .desktop files authorize; run \
                 `pcbridge setup` to install the native helper's.",
                );
        }
        capability(State::Supported)
    }
}

/// A window is a part of its monitor's picture, so it can be taken when that
/// one can and the compositor tells where the window is.
fn window_capability(monitor: &Capability) -> Capability {
    let focus = kind().backends().focus;
    let tells = if kind() == Kind::Gnome {
        focused::extension_tells_frames()
    } else {
        Some(true)
    };
    let why = match tells {
        Some(true) => {
            return Capability {
                backend: focus.into(),
                ..monitor.clone()
            };
        }
        Some(false) => {
            "The GNOME extension loaded in this session cannot report window frames; log out and \
             back in to load the new one."
        }
        None => {
            "The pcbridge GNOME extension is not running; `pcbridge setup` installs and enables \
             it, and the next login loads it."
        }
    };
    Capability::new(State::Unavailable, focus, "os.capture")
        .because(Code::BackendUnavailable)
        .note(why)
}

/// The screen history and recordings.
fn recording_capabilities(monitor: &Capability, seconds: i64) -> [(&'static str, Capability); 2] {
    let how = match kind() {
        Kind::Unknown => {
            let none = Capability::new(State::Unsupported, "unavailable", "os.capture")
                .because(Code::Unsupported)
                .note(
                    "Screen recording needs GNOME, KDE Plasma, Hyprland or an X11 desktop \
                     (Cinnamon, Xfce).",
                );
            return [("capture.history", none.clone()), ("capture.record", none)];
        }
        Kind::Gnome => "",
        Kind::Kde => "one KWin ScreenShot2 call",
        Kind::Hyprland => "one image-copy capture",
        Kind::Cinnamon | Kind::Xfce => "one X11 GetImage",
    };
    let mut record = Capability {
        limitations: Vec::new(),
        ..monitor.clone()
    };
    if how.is_empty() {
        record = record.note("Every frame Mutter paints, timed by its presentation timestamps.");
    } else {
        record = record
            .note(format!(
                "Frames are polled, {how} per monitor and frame, at up to {} frames a second: a \
                 change shorter than the interval can fall between two frames.",
                recording::POLLED_FPS
            ))
            .note("Frame times are when each frame arrived, not when it was presented.")
            .note(
                "The layout is read every second while a history or recording runs; any change \
                 ends both.",
            );
    }
    record.limitations.extend(monitor.limitations.clone());
    let history = if seconds > 0 {
        record.clone()
    } else {
        Capability::new(State::Unavailable, &monitor.backend, "os.capture")
            .because(Code::Unsupported)
            .note("Off: [desktop] screen_buffer_seconds = 0.")
    };
    [("capture.history", history), ("capture.record", record)]
}

impl Capture for NativeCapture {
    fn token(&self) -> Json {
        let layout = monitors::list_now().map(|table| monitors::topology_id(&table));
        let frames = (kind() == Kind::Gnome).then(focused::extension_tells_frames);
        json!([
            ready(&self.cfg).err(),
            self.share.is_open(),
            layout.ok(),
            frames
        ])
    }

    fn probe(&self) -> Capabilities {
        let monitor = self.monitor_capability();
        let window = if kind() == Kind::Unknown {
            monitor.clone()
        } else {
            window_capability(&monitor)
        };
        let recordings = recording_capabilities(&monitor, self.cfg.desktop.screen_buffer_seconds);
        let all = [("capture.monitor", monitor), ("capture.window", window)];
        all.into_iter()
            .chain(recordings)
            .map(|(name, found)| (name.into(), found))
            .collect()
    }

    fn start(&self, pointer: Option<bool>) -> Result<Json> {
        table()?;
        self.share
            .open(pointer.unwrap_or(self.cfg.desktop.include_pointer))
    }

    fn close(&self) -> Result<()> {
        self.share.close()
    }

    fn is_open(&self) -> bool {
        self.share.is_open()
    }

    fn available(&self) -> std::result::Result<(), String> {
        ready(&self.cfg)
    }

    fn backend(&self) -> String {
        if self.is_open() {
            backend_name()
        } else {
            "pcbridge-native"
        }
        .into()
    }

    fn capture(&self, wanted: &Wanted) -> Result<Vec<Shot>> {
        // `pcbridge shot` comes without a share, and one of Hyprland belongs to
        // one grant.
        if !self.is_open() || matches!(kind(), Kind::Hyprland | Kind::Unknown) {
            self.start(Some(wanted.pointer))?;
        }
        capture::capture(wanted, &*self.share)
    }

    fn monitors(&self) -> Result<Vec<Monitor>> {
        table()
    }

    fn to_global(&self, at: (i32, i32), place: Place, guard_age: f64) -> Result<(i32, i32)> {
        capture::to_global(at, place, guard_age)
    }

    fn region(&self, area: [i32; 4], place: Place) -> Result<Region> {
        capture::region(area, place)
    }

    fn load_shot(&self, id: &str, folders: &[PathBuf]) -> Result<Shot> {
        capture::load(id, folders)
    }

    fn keep_history(&self, wait: bool) {
        self.share.keep_history(wait);
    }

    fn recording(&self, what: Recording) -> Result<(Json, Vec<u8>)> {
        self.share.recording(what)
    }
}
