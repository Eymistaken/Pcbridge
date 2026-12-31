//! The keyboard, the pointer and the clipboard through the native helper. Every
//! coordinate is one of the canvas.

use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::fs::{Access, access};
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

use super::capability::{Capabilities, Capability, State};
use super::errors::{Category, Code, Error, Result};
use super::helper::{Bound, Create, ready, token};
use super::monitors;
use super::provider::{Helper, Input, SharedGrants};
use super::session::kind;
use super::typing::{self, Clipboard, Saved, TEXT};
use crate::config::Config;
use crate::executables::which;
use crate::seam;

const BACKEND: &str = "linux.uinput.native";
const TIMEOUT: Duration = Duration::from_secs(5);
/// A read runs two programs, each with 10 s.
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(25);

fn device() -> PathBuf {
    let given = seam::replaced("input.device", ()).and_then(std::result::Result::ok);
    given.unwrap_or_else(|| "/dev/uinput".into())
}

fn device_exists() -> bool {
    let given = seam::replaced("input.exists", ()).and_then(std::result::Result::ok);
    given.unwrap_or_else(|| device().exists())
}

fn device_is_writable() -> bool {
    let given = seam::replaced("input.is_writable", ()).and_then(std::result::Result::ok);
    given.unwrap_or_else(|| access(device(), Access::WRITE_OK).is_ok())
}

fn invalid(what: &str) -> Box<Error> {
    Error::new(
        Code::InvalidFrame,
        Category::Ipc,
        format!("The native helper {what}."),
    )
    .action("Check the native input protocol.")
    .backend("pcbridge-native")
}

/// The answer's field, of the right type.
fn field<T: DeserializeOwned>(answer: &Json, name: &str) -> Result<T> {
    let value = serde_json::from_value(answer[name].clone());
    value.map_err(|_| invalid(&format!("answered without a valid {name}")))
}

pub struct NativeInput {
    cfg: Arc<Config>,
    gate: SharedGrants,
    helper: Bound,
    /// Whether this helper made a device: one that did not holds nothing.
    keyboard: AtomicBool,
    pointer: AtomicBool,
}

impl NativeInput {
    #[must_use]
    pub fn new(cfg: Arc<Config>, gate: SharedGrants, create: Create) -> Self {
        Self {
            cfg,
            gate,
            helper: Bound::new(create),
            keyboard: AtomicBool::new(false),
            pointer: AtomicBool::new(false),
        }
    }

    /// One request, once: the first may have reached the device when it fails.
    fn send(
        &self,
        method: &str,
        mut params: Json,
        binary: Vec<u8>,
        timeout: Duration,
    ) -> Result<(Json, Vec<u8>)> {
        let token = token(&*self.gate, "native input cannot be used", BACKEND)?;
        params["grant_id"] = token.grant_id.as_str().into();
        params["revoke_epoch"] = token.revoke_epoch.into();
        let helper = self.helper.for_grant(&token, |old| {
            if let Err(error) = self.release(old) {
                log::warn!("the superseded native helper did not release its input: {error}");
            }
        })?;
        if method.starts_with("input.keyboard.") {
            self.keyboard.store(true, Ordering::Release);
        } else if method.starts_with("input.pointer.") {
            self.pointer.store(true, Ordering::Release);
        }
        let reply = helper
            .request(method, params, binary, timeout)
            .map_err(|error| {
                let old = error.code == Code::Unsupported && method.starts_with("clipboard.");
                if !old || helper.has("clipboard") == Some(true) {
                    return error;
                }
                Error::new(
                Code::BackendUnavailable,
                Category::Capability,
                "The native helper does not know the clipboard methods (an old build). Rebuild it \
                 with `scripts/build-native.sh`.",
            )
            .action("scripts/build-native.sh")
            .backend("pcbridge-native")
            })?;
        if reply.result.is_object() {
            Ok((reply.result, reply.binary))
        } else {
            Err(invalid("returned an invalid answer"))
        }
    }

    fn on_keyboard(&self, method: &str, mut params: Json) -> Result<Json> {
        params["hold_max_seconds"] = self.cfg.desktop.hold_max_seconds.into();
        let method = format!("input.keyboard.{method}");
        self.send(&method, params, Vec::new(), TIMEOUT)
            .map(|(answer, _)| answer)
    }

    fn on_pointer(&self, method: &str, mut params: Json) -> Result<Json> {
        let table = monitors::list_now().map_err(|error| {
            Error::new(Code::DisplayMappingUnknown, Category::Coordinate, error)
                .retry()
                .action("Refresh the display topology and try again.")
                .backend(BACKEND)
        })?;
        let desktop = &self.cfg.desktop;
        params["topology_id"] = monitors::topology_id(&table).into();
        params["pointer_speed"] = desktop.pointer_speed.into();
        params["pointer_max_ms"] = desktop.pointer_move_max_ms.into();
        params["hold_max_seconds"] = desktop.hold_max_seconds.into();
        let method = format!("input.pointer.{method}");
        self.send(&method, params, Vec::new(), TIMEOUT)
            .map(|(answer, _)| answer)
    }

    /// Asks a helper that already works with this device, and never starts one.
    fn ask<T: DeserializeOwned + Default>(
        &self,
        helper: Option<&dyn Helper>,
        device: &str,
        question: &str,
        name: &str,
    ) -> Result<T> {
        let used = if device == "pointer" {
            &self.pointer
        } else {
            &self.keyboard
        };
        let Some(helper) = helper.filter(|_| used.load(Ordering::Acquire)) else {
            return Ok(T::default());
        };
        if !helper.is_running() {
            self.keyboard.store(false, Ordering::Release);
            self.pointer.store(false, Ordering::Release);
            return Ok(T::default());
        }
        let method = format!("input.{device}.{question}");
        let reply = helper.request(&method, json!({}), Vec::new(), Duration::from_secs(2))?;
        if reply.result[name].is_null() {
            Ok(T::default())
        } else {
            field(&reply.result, name)
        }
    }

    fn ask_both(&self, question: &str, name: &str) -> Result<Vec<String>> {
        let helper = self.helper.live();
        let ask = |device| self.ask::<Vec<String>>(helper.as_deref(), device, question, name);
        let mut all = ask("keyboard")?;
        all.extend(ask("pointer")?);
        Ok(all)
    }

    /// Lets go of every key and button. The pointer's too when the keyboard's
    /// fail.
    fn release(&self, helper: &dyn Helper) -> Result<Vec<String>> {
        let let_go = |device, used: &AtomicBool| {
            let released = self.ask::<Vec<String>>(Some(helper), device, "release_all", "released");
            used.store(false, Ordering::Release);
            released
        };
        let keyboard = let_go("keyboard", &self.keyboard);
        let pointer = let_go("pointer", &self.pointer);
        let mut all = keyboard?;
        all.extend(pointer?);
        Ok(all)
    }
}

impl Clipboard for NativeInput {
    fn save(&self) -> Result<Option<Saved>> {
        let (answer, data) =
            self.send("clipboard.read", json!({}), Vec::new(), CLIPBOARD_TIMEOUT)?;
        if answer["empty"] != false {
            return Ok(None);
        }
        let mime = answer["mime"].as_str().unwrap_or_default().to_owned();
        Ok(Some(Saved { mime, data }))
    }

    fn put(&self, text: &str) -> Result<()> {
        let params = json!({ "mime": TEXT });
        self.send("clipboard.write", params, text.into(), CLIPBOARD_TIMEOUT)
            .map(drop)
    }

    fn restore(&self, saved: Option<&Saved>) -> Result<()> {
        let done = match saved {
            None => self.send("clipboard.clear", json!({}), Vec::new(), CLIPBOARD_TIMEOUT),
            Some(Saved { mime, data }) => {
                let params = json!({ "mime": mime });
                self.send("clipboard.write", params, data.clone(), CLIPBOARD_TIMEOUT)
            }
        };
        match done {
            // The text is there already; an error now would have it typed twice.
            Err(error) if error.code == Code::ExecutionUnknown => {
                log::warn!("the clipboard was not restored: {error}");
                Ok(())
            }
            done => done.map(drop),
        }
    }
}

/// The Wayland display, when its socket is there.
fn wayland_socket() -> Option<PathBuf> {
    if let Some(answer) = seam::replaced("input.wayland_socket", ()) {
        return answer.ok().flatten();
    }
    let display = env::var("WAYLAND_DISPLAY").ok()?;
    let display = Some(display.trim()).filter(|display| !display.is_empty())?;
    let runtime = env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let path = PathBuf::from(runtime.trim()).join(display);
    (path.is_absolute() && path.exists()).then_some(path)
}

/// Reading and writing the clipboard, from the programs and the display alone.
fn clipboard_capabilities() -> Capabilities {
    let x11 = kind().is_x11();
    let backend = if x11 {
        "linux.xclip.native"
    } else {
        "linux.wl-clipboard.native"
    };
    let display = || {
        if x11 {
            env::var_os("DISPLAY").is_some_and(|display| !display.is_empty())
        } else {
            wayland_socket().is_some()
        }
    };
    let loses =
        "Clipboard restore keeps only the first offered type; other representations are lost.";
    let programs = [
        ("clipboard.read", "wl-paste", ""),
        ("clipboard.write", "wl-copy", loses),
    ];
    let found = programs.map(|(name, program, note)| {
        let capability = |state| Capability::new(state, backend, "os.clipboard");
        let capability = if which(if x11 { "xclip" } else { program }, None).is_none() {
            capability(State::Unavailable).because(Code::DependencyMissing)
        } else if display() {
            capability(State::Supported).note(note)
        } else {
            capability(State::Unavailable).because(Code::BackendUnavailable)
        };
        (name.into(), capability)
    });
    found.into()
}

impl Input for NativeInput {
    fn token(&self) -> Json {
        let info = std::fs::metadata(device()).ok().map(|info| {
            use std::os::unix::fs::MetadataExt as _;
            (info.dev(), info.ino(), info.mode())
        });
        let programs = ["wl-copy", "wl-paste", "xclip"].map(|name| which(name, None));
        json!([
            ready(&self.cfg).err(),
            info,
            device_is_writable(),
            programs,
            wayland_socket(),
            env::var("DISPLAY").ok(),
        ])
    }

    fn probe(&self) -> Capabilities {
        let ready = ready(&self.cfg);
        let mut found = Capabilities::new();
        for (name, scope) in [
            ("input.keyboard", "os.keyboard"),
            ("input.pointer", "os.pointer"),
            ("input.pointer_relative", "os.pointer"),
        ] {
            let capability = |state| Capability::new(state, BACKEND, scope);
            let missing = || capability(State::Unavailable).because(Code::DependencyMissing);
            let capability = match &ready {
                Err(why) => missing().note(why),
                Ok(()) if !device_exists() => missing(),
                Ok(()) if !device_is_writable() => {
                    capability(State::PermissionRequired).because(Code::DeviceNotGranted)
                }
                Ok(()) => capability(State::Supported),
            };
            found.insert(name.into(), capability);
        }
        let mut clipboard = clipboard_capabilities();
        if let Err(why) = ready {
            for capability in clipboard.values_mut() {
                *capability =
                    Capability::new(State::Unavailable, &capability.backend, "os.clipboard")
                        .because(Code::DependencyMissing)
                        .note(&why);
            }
        }
        found.append(&mut clipboard);
        found
    }

    fn available(&self) -> std::result::Result<(), String> {
        ready(&self.cfg)?;
        let device = device();
        if !device_exists() {
            return Err(format!("{} does not exist", device.display()));
        }
        if device_is_writable() {
            return Ok(());
        }
        Err(format!("no write access to {}", device.display()))
    }

    fn ensure(&self, keyboard: bool, pointer: bool, relative: bool) -> Result<f64> {
        let waited = |answer: &Json| answer["waited_seconds"].as_f64().unwrap_or(0.0);
        let mut seconds = 0.0;
        if keyboard {
            seconds += waited(&self.on_keyboard("ensure", json!({}))?);
        }
        if pointer || relative {
            // Together: each request waits for its devices.
            let params = json!({ "pointer": pointer, "relative": relative });
            seconds += waited(&self.on_pointer("ensure", params)?);
        }
        Ok(seconds)
    }

    fn position(&self) -> Result<Option<(i32, i32)>> {
        self.ask(
            self.helper.live().as_deref(),
            "pointer",
            "position",
            "position",
        )
    }

    fn move_to(&self, x: i32, y: i32, smooth: Option<bool>) -> Result<(i32, i32)> {
        let answer = self.on_pointer("move", json!({ "x": x, "y": y, "smooth": smooth }))?;
        field(&answer, "position")
    }

    fn move_by(&self, dx: i32, dy: i32) -> Result<(i32, i32)> {
        // A device without a place: the monitors say nothing about it.
        let params = json!({ "dx": dx, "dy": dy });
        let (answer, _) = self.send("input.pointer.move_by", params, Vec::new(), TIMEOUT)?;
        field(&answer, "sent")
    }

    fn click(&self, button: &str, count: u32, hold_ms: Option<i64>) -> Result<()> {
        let hold = match hold_ms {
            Some(ms) => typing::click_hold(ms)?,
            None => self.cfg.desktop.click_hold_ms,
        };
        let params = json!({ "button": button, "count": count, "hold_ms": hold });
        self.on_pointer("click", params).map(drop)
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32), button: &str) -> Result<()> {
        let params =
            json!({ "x1": from.0, "y1": from.1, "x2": to.0, "y2": to.1, "button": button });
        self.on_pointer("drag", params).map(drop)
    }

    fn scroll(&self, amount: i32, horizontal: bool) -> Result<()> {
        let params = json!({ "amount": amount, "horizontal": horizontal });
        self.on_pointer("scroll", params).map(drop)
    }

    fn button(&self, button: &str, down: bool) -> Result<()> {
        let method = if down { "mouse_down" } else { "mouse_up" };
        self.on_pointer(method, json!({ "button": button }))
            .map(drop)
    }

    fn key(&self, combo: &str) -> Result<()> {
        self.on_keyboard("key", json!({ "combo": combo })).map(drop)
    }

    fn hold_key(&self, combo: &str, down: bool) -> Result<()> {
        let method = if down { "key_down" } else { "key_up" };
        self.on_keyboard(method, json!({ "combo": combo }))
            .map(drop)
    }

    fn type_text(&self, text: &str, raw: bool, restore: bool) -> Result<String> {
        typing::type_text(text, raw, restore, &|combo| self.key(combo), self)
    }

    fn held(&self) -> Result<Vec<String>> {
        self.ask_both("held", "held")
    }

    fn release_all(&self) -> Result<Vec<String>> {
        self.helper
            .live()
            .map_or_else(|| Ok(Vec::new()), |helper| self.release(&*helper))
    }

    fn auto_released(&self) -> Result<Vec<String>> {
        self.ask_both("take_auto_released", "released")
    }

    fn close(&self) -> Result<()> {
        let released = self.release_all();
        self.helper.close();
        released.map(drop)
    }
}
