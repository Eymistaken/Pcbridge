//! What the compositor itself says about the focused window, and asking it to
//! focus another one: pcbridge's GNOME Shell extension, a KWin script, Hyprland
//! or X11's window manager. The accessibility tree does not know every window.

use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::capture::{Check, Region, SMALLEST_REGION, failed, table};
use super::errors::{Category, Code, Error, Result};
use super::monitors::{self, Monitor};
use super::session::{Kind, busctl, kind};
use super::{hyprland, windows, x11};
use crate::{command, seam};

const EXTENSION: &str = "io.github.eymistaken.Pcbridge.WindowFocus";
const EXTENSION_PATH: &str = "/io/github/eymistaken/Pcbridge/WindowFocus";

fn extension(method: &[&str]) -> Option<Json> {
    let call = [
        "--timeout=500ms",
        "call",
        EXTENSION,
        EXTENSION_PATH,
        EXTENSION,
    ];
    busctl(&[&call[..], method].concat())
}

fn has_owner(name: &str) -> bool {
    let bus = "org.freedesktop.DBus";
    let ask = [
        "--timeout=500ms",
        "call",
        bus,
        "/org/freedesktop/DBus",
        bus,
        "NameHasOwner",
    ];
    busctl(&[&ask[..], &["s", name]].concat()).is_some_and(|answer| answer[0] == true)
}

/// One question to KWin, through a script that the native helper gives it; none
/// when it does not say that it worked.
fn kwin(request: &Json) -> Option<Json> {
    if let Some(answer) = seam::replaced("focused.kwin", (request,)) {
        return answer.ok().flatten();
    }
    let helper = x11::helper()?;
    let input = request.to_string();
    let done = command::run_with(
        Command::new(helper).arg("kwin"),
        Some(input.as_bytes()),
        Duration::from_secs(6),
    );
    let answer: Json = serde_json::from_slice(&done.ok()?.stdout).ok()?;
    (answer["ok"] == true).then_some(answer)
}

/// Whether windows can be raised without keys here.
#[must_use]
pub fn can_activate() -> bool {
    if let Some(answer) = seam::replaced("focused.can_activate", ()) {
        return answer.unwrap_or(false);
    }
    match kind() {
        Kind::Hyprland => hyprland::focus_context().is_ok(),
        Kind::Cinnamon | Kind::Xfce => x11::helper().is_some(),
        Kind::Kde => has_owner("org.kde.KWin"),
        Kind::Gnome => has_owner(EXTENSION),
        Kind::Unknown => false,
    }
}

/// Raises the one open window that this name fits. False: nothing was done.
#[must_use]
pub fn activate(window: &str) -> bool {
    if let Some(answer) = seam::replaced("focused.activate", (window,)) {
        return answer.unwrap_or(false);
    }
    let answer = match kind() {
        Kind::Kde => kwin(&json!({ "cmd": "activate", "target": window })),
        Kind::Cinnamon | Kind::Xfce => x11::activate(window),
        Kind::Gnome => {
            return extension(&["ActivateWindow", "s", window])
                .is_some_and(|answer| answer[0] == true);
        }
        Kind::Hyprland | Kind::Unknown => None,
    };
    answer.is_some_and(|answer| answer["activated"] == true)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GnomeWindow {
    class: String,
    app: String,
    title: String,
}

fn gnome_window() -> Option<GnomeWindow> {
    if kind() != Kind::Gnome {
        return None;
    }
    let answer = extension(&["FocusedWindow"])?;
    let (found, class, app, title): (bool, String, String, String) =
        serde_json::from_value(answer).ok()?;
    found.then_some(GnomeWindow { class, app, title })
}

fn or_unknown(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() { "?" } else { name }.to_owned()
}

/// `{found, app, title, geometry}` where the compositor tells it that way.
fn frame_of_desktop() -> Option<Json> {
    let answer = match kind() {
        Kind::Kde => kwin(&json!({ "cmd": "focused" })),
        kind if kind.is_x11() => x11::focused(),
        _ => None,
    };
    answer.filter(|answer| answer["found"] == true)
}

/// The application and the title of the focused window, as the compositor
/// names them; none when it does not say or no window has the focus.
#[must_use]
pub fn window() -> Option<(String, String)> {
    if let Some(answer) = seam::replaced("focused.window", ()) {
        return answer.ok().flatten();
    }
    if kind() == Kind::Gnome {
        let window = gnome_window()?;
        let app = if window.app.is_empty() {
            window.class
        } else {
            window.app
        };
        return Some((or_unknown(&app), window.title));
    }
    let answer = frame_of_desktop()?;
    let text = |name: &str| answer[name].as_str().unwrap_or_default().to_owned();
    Some((or_unknown(&text("app")), text("title")))
}

/// GNOME's word for the native helper, which looks for that window in the tree:
/// the tree's own mark is missing on Chromium's windows and old elsewhere
/// (measured).
#[must_use]
pub fn hint() -> Option<Json> {
    if let Some(answer) = seam::replaced("focused.hint", ()) {
        return answer.ok().flatten();
    }
    let window = gnome_window()?;
    let mut apps = vec![window.class.trim(), window.app.trim()];
    apps.retain(|name| !name.is_empty());
    apps.dedup();
    let empty = window.title.trim().is_empty() && apps.is_empty();
    (!empty).then(|| json!({ "title": window.title, "apps": apps }))
}

/// Whether the extension of this session tells where the window is; none
/// without an extension.
#[must_use]
pub fn extension_tells_frames() -> Option<bool> {
    if let Some(answer) = seam::replaced("focused.extension_tells_frames", ()) {
        return answer.ok().flatten();
    }
    let mut ask = Command::new("busctl");
    ask.args(["--user", "--timeout=500ms", "introspect"]);
    ask.args([EXTENSION, EXTENSION_PATH, EXTENSION]);
    let done = command::run(&mut ask, Duration::from_secs(1))
        .ok()
        .filter(command::Done::ok)?;
    let mut lines = done.out();
    lines.make_ascii_lowercase();
    let is_it = |line: &str| {
        let mut words = line.split_whitespace();
        words.next() == Some(".focusedwindowframe") && words.next() == Some("method")
    };
    Some(lines.lines().any(is_it))
}

/// The focused window: what it is, and its box in the compositor's numbers.
pub type Frame = (String, String, [f64; 4]);

/// The same on GNOME, or why the extension cannot tell.
pub fn gnome_frame() -> std::result::Result<Option<Frame>, String> {
    if let Some(answer) = seam::replaced("focused.gnome_frame", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let Some(answer) = extension(&["FocusedWindowFrame"]) else {
        return Err(match extension_tells_frames() {
            None => {
                "the pcbridge GNOME extension is not running in this session; `pcbridge setup` \
                     installs and enables it"
            }
            Some(_) => {
                "the GNOME extension loaded in this session is older than this pcbridge and \
                        cannot report window frames; log out and back in to load the new one"
            }
        }
        .into());
    };
    type Answer = (bool, String, String, String, f64, f64, f64, f64);
    let (found, class, app, title, x, y, width, height): Answer = serde_json::from_value(answer)
        .map_err(|_| "the GNOME extension gave an unreadable window frame".to_owned())?;
    let app = if app.is_empty() { class } else { app };
    let is_there = found && width > 0.0 && height > 0.0;
    Ok(is_there.then(|| (or_unknown(&app), title, [x, y, width, height])))
}

fn read_frame() -> std::result::Result<Option<Frame>, String> {
    if kind() == Kind::Gnome {
        return gnome_frame();
    }
    let frame = frame_of_desktop().and_then(|answer| {
        let text = |name: &str| answer[name].as_str().unwrap_or_default().to_owned();
        let area = serde_json::from_value(answer["geometry"].clone()).ok()?;
        Some((text("app"), text("title"), area))
    });
    Ok(frame)
}

/// This box in the compositor's numbers on the canvas, cut to the monitor that
/// holds its middle.
pub fn on_monitor(area: [f64; 4], table: &[Monitor], round_out: bool) -> Result<Region> {
    let (left, top) = monitors::platform_origin(table);
    let [x, y, width, height] = area;
    let (x, y) = (x - f64::from(left), y - f64::from(top));
    let home = monitors::at((x + width / 2.0) as i32, (y + height / 2.0) as i32, table);
    let home = home.ok_or_else(|| failed("The focused window is not on any monitor."))?;
    let start = |at: f64| if round_out { at.floor() } else { at.round() } as i32;
    let end = |at: f64| if round_out { at.ceil() } else { at.round() } as i32;
    let (x1, y1) = (start(x).max(home.x), start(y).max(home.y));
    let x2 = end(x + width).min(home.x + home.width as i32);
    let y2 = end(y + height).min(home.y + home.height as i32);
    if x2 - x1 < SMALLEST_REGION || y2 - y1 < SMALLEST_REGION {
        return Err(failed("The focused window is too small to capture."));
    }
    Ok(Region {
        area: [x1, y1, x2 - x1, y2 - y1],
        monitor: home.clone(),
    })
}

/// The focused window as a part of its monitor, and a check for after the
/// frames came: the same window is still at the same place. Otherwise the
/// picture would show something else.
pub fn region() -> Result<(Region, Option<Check>)> {
    let kind = kind();
    if kind == Kind::Hyprland {
        let (region, check) = windows::focused_region()?;
        return Ok((region, Some(check)));
    }
    if kind == Kind::Unknown {
        return Err(failed(
            "Window capture is not available on this compositor.",
        ));
    }
    let frame = read_frame().map_err(|why| {
        failed(format!(
            "No window capture: {why}. Capture the monitor instead (`monitor` = its number) and \
             cut the window out with `region`."
        ))
    })?;
    let frame = frame.ok_or_else(|| {
        failed(
            "No focused window to capture: the compositor named none (an empty desktop or the \
             overview has the focus, or the grant is closed).",
        )
    })?;
    let region = on_monitor(frame.2, &table()?, false)?;
    let check: Check = Box::new(move || {
        let why = match read_frame() {
            Ok(now) if now.as_ref() == Some(&frame) => return Ok(()),
            Ok(_) => "the focused window changed or moved during the capture".into(),
            Err(why) => why,
        };
        Err(Error::new(
            Code::TargetMismatch,
            Category::Safety,
            format!("No window picture: {why}."),
        )
        .retry()
        .action("Bring the window forward and capture it again.")
        .backend(kind.backends().focus))
    });
    Ok((region, Some(check)))
}
