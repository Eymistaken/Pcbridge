//! Which desktop this is, and the variables that lead to it.
//!
//! A client starts `pcbridge stdio` with an environment of its own, and it is
//! not always right: Codex once gave `DBUS_SESSION_BUS_ADDRESS` as the text
//! `$DBUS_SESSION_BUS_ADDRESS`, and every desktop tool failed (measured). The
//! sockets are at their usual places, so what is missing or leads nowhere is
//! found there. A value that works is never touched: it may be a nested
//! session on purpose.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::command;
use crate::paths::{self, uid};
use crate::platform::{desktop_version, version_in};
use crate::seam;

pub type Vars = BTreeMap<String, String>;

#[must_use]
pub fn environment() -> Vars {
    let vars = env::vars_os();
    vars.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

fn var<'a>(vars: &'a Vars, name: &str) -> &'a str {
    vars.get(name).map_or("", |value| value.trim())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Gnome,
    Kde,
    Hyprland,
    Cinnamon,
    Xfce,
    Unknown,
}

impl Kind {
    /// The name people know it by.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Gnome => "GNOME",
            Self::Kde => "KDE Plasma",
            Self::Hyprland => "Hyprland",
            Self::Cinnamon => "Cinnamon",
            Self::Xfce => "Xfce",
            Self::Unknown => "unknown",
        }
    }

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Gnome => "gnome",
            Self::Kde => "kde",
            Self::Hyprland => "hyprland",
            Self::Cinnamon => "cinnamon",
            Self::Xfce => "xfce",
            Self::Unknown => "unknown",
        }
    }

    /// The names of what answers here, for the capability report.
    #[must_use]
    pub const fn backends(self) -> Backends {
        match self {
            Self::Gnome => Backends {
                name: "GNOME Shell",
                lock: "linux.gnome-screen-saver",
                idle: "linux.mutter-idle-monitor",
                display: "linux.mutter-display-config",
                focus: "linux.gnome-shell-extension",
                search: "linux.gnome-search",
                focus_path: "the GNOME Shell extension",
                search_path: "GNOME search",
            },
            Self::Kde => Backends {
                name: "KWin",
                lock: "linux.freedesktop-screen-saver",
                idle: "linux.freedesktop-screen-saver",
                display: "linux.kscreen",
                focus: "linux.kwin-script",
                search: "linux.krunner",
                focus_path: "a KWin script",
                search_path: "KRunner",
            },
            Self::Hyprland => Backends {
                name: "Hyprland",
                lock: "linux.hyprland-ipc",
                idle: "linux.ext-idle-notifier",
                display: "linux.hyprland-ipc",
                focus: "linux.hyprland-ipc",
                search: "linux.hyprland-ipc",
                focus_path: "Hyprland IPC",
                search_path: "Hyprland IPC",
            },
            Self::Cinnamon | Self::Xfce => Backends {
                name: self.name(),
                lock: if matches!(self, Self::Xfce) {
                    "linux.xfce-screensaver+logind"
                } else {
                    "linux.cinnamon-screensaver+logind"
                },
                idle: "linux.x11-screensaver",
                display: "linux.x11.randr",
                focus: "linux.x11.ewmh",
                search: "linux.x11.ewmh",
                focus_path: "EWMH window activation",
                search_path: "EWMH window activation",
            },
            Self::Unknown => Backends {
                name: "Unknown desktop",
                lock: "unavailable",
                idle: "unavailable",
                display: "unavailable",
                focus: "unavailable",
                search: "unavailable",
                focus_path: "an unsupported compositor",
                search_path: "an unsupported compositor",
            },
        }
    }

    /// Driven through X11; the others through Wayland.
    #[must_use]
    pub const fn is_x11(self) -> bool {
        matches!(self, Self::Cinnamon | Self::Xfce)
    }

    /// Whether it can be driven in a session of this type. An unknown type is
    /// no answer: clients and systemd often pass none.
    #[must_use]
    pub fn fits(self, session_type: &str) -> bool {
        let session_type = session_type.trim().to_lowercase();
        session_type.is_empty() || session_type == if self.is_x11() { "x11" } else { "wayland" }
    }
}

/// What answers for one desktop.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Backends {
    pub name: &'static str,
    pub lock: &'static str,
    pub idle: &'static str,
    pub display: &'static str,
    pub focus: &'static str,
    pub search: &'static str,
    /// For a sentence: "through ...".
    pub focus_path: &'static str,
    pub search_path: &'static str,
}

fn runtime_folder(vars: &Vars) -> Option<PathBuf> {
    let set = Some(PathBuf::from(var(vars, "XDG_RUNTIME_DIR")));
    let usual = Some(PathBuf::from(format!("/run/user/{}", uid())));
    [set, usual]
        .into_iter()
        .flatten()
        .find(|path| path.is_absolute() && path.is_dir())
}

fn is_own_socket(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|info| info.uid() == uid() && info.file_type().is_socket())
}

/// Whether the session bus can be there. Only a path can be looked at; any
/// other address is left as it is.
fn bus_is_right(address: &str) -> bool {
    match address.strip_prefix("unix:path=") {
        Some(path) => Path::new(path.split(',').next().unwrap_or(path)).exists(),
        None => !address.is_empty() && !address.starts_with('$'),
    }
}

/// `wayland-1`.
fn is_wayland_name(name: &str) -> bool {
    let number = name.strip_prefix("wayland-");
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What a program prints within a few seconds, or nothing.
fn said(program: &str, args: &[&str], vars: &Vars) -> String {
    let done = command::run(
        Command::new(program).args(args).envs(vars),
        Duration::from_secs(3),
    );
    done.ok()
        .filter(command::Done::ok)
        .map_or_else(String::new, |done| done.out())
}

/// `NAME=value` lines.
fn pairs(text: &str) -> Vars {
    let lines = text.lines().filter_map(|line| line.split_once('='));
    lines
        .map(|(name, value)| (name.into(), value.into()))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    pub instance: String,
    pub wl_socket: String,
}

fn hyprctl_instances(vars: &Vars) -> Vec<Instance> {
    if let Some(answer) = seam::replaced("session.hyprctl_instances", ()) {
        return answer.unwrap_or_default();
    }
    let out: Json =
        serde_json::from_str(&said("hyprctl", &["-j", "instances"], vars)).unwrap_or_default();
    let instances = out.as_array().into_iter().flatten();
    instances
        .filter_map(|instance| Instance::deserialize(instance).ok())
        .collect()
}

/// The Hyprland of this session. None when there are several: another
/// session's compositor must never be driven by mistake.
#[must_use]
pub fn hyprland_instance(vars: &Vars) -> Option<Instance> {
    if let Some(answer) = seam::replaced("session.hyprland_instance", ()) {
        return answer.ok().flatten();
    }
    let runtime = runtime_folder(vars)?;
    if fs::metadata(&runtime).ok()?.uid() != uid() {
        return None;
    }
    let (signature, display) = (
        var(vars, "HYPRLAND_INSTANCE_SIGNATURE"),
        var(vars, "WAYLAND_DISPLAY"),
    );
    let is_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    let mut found = hyprctl_instances(vars).into_iter().filter(|instance| {
        is_name(&instance.instance)
            && is_wayland_name(&instance.wl_socket)
            && (signature.is_empty() || instance.instance == signature)
            && (display.is_empty() || instance.wl_socket == display)
            && is_own_socket(
                &runtime
                    .join("hypr")
                    .join(&instance.instance)
                    .join(".socket.sock"),
            )
            && is_own_socket(&runtime.join(&instance.wl_socket))
    });
    let first = found.next();
    first.filter(|_| found.next().is_none())
}

/// Fills in what is missing or leads nowhere, and gives the names it set.
pub fn repair(vars: &mut Vars) -> Vec<&'static str> {
    let mut fixed = Vec::new();
    let runtime = runtime_folder(vars);
    if let Some(runtime) = &runtime {
        let path = runtime.to_string_lossy().into_owned();
        if vars.get("XDG_RUNTIME_DIR") != Some(&path) {
            vars.insert("XDG_RUNTIME_DIR".into(), path);
            fixed.push("XDG_RUNTIME_DIR");
        }
        let bus = runtime.join("bus");
        if !bus_is_right(var(vars, "DBUS_SESSION_BUS_ADDRESS")) && bus.exists() {
            let address = format!("unix:path={}", bus.display());
            vars.insert("DBUS_SESSION_BUS_ADDRESS".into(), address);
            fixed.push("DBUS_SESSION_BUS_ADDRESS");
        }
    }
    repair_wayland(vars, runtime.as_deref(), &mut fixed);
    // Chromium's programs choose their way by this one. Empty, they take X11
    // even with WAYLAND_DISPLAY set, and then crash without a DISPLAY.
    if var(vars, "XDG_SESSION_TYPE").is_empty() && !var(vars, "WAYLAND_DISPLAY").is_empty() {
        vars.insert("XDG_SESSION_TYPE".into(), "wayland".into());
        fixed.push("XDG_SESSION_TYPE");
    }
    if var(vars, "WAYLAND_DISPLAY").is_empty() {
        fixed.extend(repair_x11(vars));
    }
    if var(vars, "DISPLAY").is_empty()
        && let Some((display, auth)) = xwayland()
    {
        vars.insert("DISPLAY".into(), display);
        fixed.push("DISPLAY");
        if !auth.is_empty() && var(vars, "XAUTHORITY").is_empty() {
            vars.insert("XAUTHORITY".into(), auth);
            fixed.push("XAUTHORITY");
        }
    }
    fixed
}

fn repair_wayland(vars: &mut Vars, runtime: Option<&Path>, fixed: &mut Vec<&'static str>) {
    let tokens = desktop_tokens(vars);
    let named = kind_of(&tokens);
    let given = |name: &str| !var(vars, name).is_empty();
    let may_be_hyprland = named == Kind::Hyprland
        || (tokens.is_empty()
            && (given("HYPRLAND_INSTANCE_SIGNATURE")
                || given("WAYLAND_DISPLAY")
                || kind_on_bus(&bus_names()).is_none()));
    if may_be_hyprland {
        let mut asked = vars.clone();
        let display = var(vars, "WAYLAND_DISPLAY");
        let right =
            |runtime: &Path| is_wayland_name(display) && is_own_socket(&runtime.join(display));
        if runtime.is_some_and(|runtime| !right(runtime)) {
            asked.remove("WAYLAND_DISPLAY");
        }
        if let Some(found) = hyprland_instance(&asked) {
            for (name, value) in [
                ("HYPRLAND_INSTANCE_SIGNATURE", found.instance),
                ("WAYLAND_DISPLAY", found.wl_socket),
            ] {
                if vars.get(name) != Some(&value) {
                    vars.insert(name.into(), value);
                    fixed.push(name);
                }
            }
        }
    }
    // Never the first socket when it could be another Hyprland's.
    let display = var(vars, "WAYLAND_DISPLAY");
    let missing = display.is_empty() || display.starts_with('$');
    let hyprland = named == Kind::Hyprland
        || (named == Kind::Unknown && missing && !hyprctl_instances(vars).is_empty());
    if let Some(runtime) = runtime.filter(|_| missing && !hyprland) {
        let entries = fs::read_dir(runtime).into_iter().flatten().flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        if let Some(first) = names.filter(|name| is_wayland_name(name)).min() {
            vars.insert("WAYLAND_DISPLAY".into(), first);
            fixed.push("WAYLAND_DISPLAY");
        }
    }
}

/// The variables of an X11 session, from logind and the user's systemd. Xfce
/// under LightDM starts the daemon before the session imports anything, and
/// never imports XDG_SESSION_TYPE (measured on Debian 12).
fn repair_x11(vars: &mut Vars) -> Vec<&'static str> {
    const NAMES: [&str; 4] = [
        "DISPLAY",
        "XDG_SESSION_TYPE",
        "XDG_CURRENT_DESKTOP",
        "XAUTHORITY",
    ];
    if NAMES.iter().all(|name| !var(vars, name).is_empty()) {
        return Vec::new();
    }
    let Some((display, desktop)) = logind_x11_session(vars) else {
        return Vec::new();
    };
    let chosen = var(vars, "DISPLAY");
    if !chosen.is_empty() && chosen != display {
        // Another display, on purpose.
        return Vec::new();
    }
    let mut manager = pairs(&said("systemctl", &["--user", "show-environment"], vars));
    if manager
        .get("DISPLAY")
        .is_some_and(|other| *other != display)
    {
        manager.clear();
    }
    let own_auth = paths::home().join(".Xauthority");
    let own_auth = if own_auth.is_file() {
        own_auth.display().to_string()
    } else {
        String::new()
    };
    let mut known = |name: &str| manager.remove(name).filter(|value| !value.is_empty());
    let current =
        known("XDG_CURRENT_DESKTOP").unwrap_or_else(|| match desktop.to_lowercase().as_str() {
            "cinnamon" => "X-Cinnamon".into(),
            "xfce" => "XFCE".into(),
            _ => desktop,
        });
    let auth = known("XAUTHORITY").unwrap_or(own_auth);
    let mut fixed = Vec::new();
    for (name, value) in NAMES
        .into_iter()
        .zip([display, "x11".into(), current, auth])
    {
        if !value.is_empty() && var(vars, name).is_empty() {
            vars.insert(name.into(), value);
            fixed.push(name);
        }
    }
    fixed
}

/// The display and the desktop of the user's own X11 session at the machine.
fn logind_x11_session(vars: &Vars) -> Option<(String, String)> {
    let show = |args: &[&str]| pairs(&said("loginctl", args, vars));
    let id = show(&["show-user", &uid().to_string(), "-p", "Display"]).remove("Display")?;
    if id.is_empty() {
        return None;
    }
    let args = [
        "show-session",
        &id,
        "-p",
        "Type",
        "-p",
        "Display",
        "-p",
        "Desktop",
    ];
    let mut session = show(&[&args[..], &["-p", "Remote", "-p", "Class"]].concat());
    let is = |name: &str, value: &str| session.get(name).is_some_and(|v| v == value);
    let user = is("Class", "user") || !session.contains_key("Class");
    if !is("Type", "x11") || is("Remote", "yes") || !user {
        return None;
    }
    let display = session.remove("Display")?;
    let number = display
        .strip_prefix(':')?
        .split('.')
        .next()?
        .parse::<u32>()
        .ok()?;
    let there = Path::new(&format!("/tmp/.X11-unix/X{number}")).exists();
    there.then(|| (display, session.remove("Desktop").unwrap_or_default()))
}

/// The display and the key file of the running Xwayland, from its own command
/// line: both change with the session. The lowest number when there are more.
fn xwayland() -> Option<(String, String)> {
    if let Some(answer) = seam::replaced("session.xwayland", ()) {
        return answer.ok().flatten();
    }
    let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
    let found = processes.filter_map(|process| {
        let raw = fs::read(process.path().join("cmdline")).ok()?;
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let argv: Vec<&str> = raw.split('\0').filter(|part| !part.is_empty()).collect();
        if Path::new(argv.first()?).file_name()? != "Xwayland" {
            return None;
        }
        let number = argv
            .iter()
            .find_map(|arg| arg.strip_prefix(':')?.parse::<u32>().ok())?;
        if !Path::new(&format!("/tmp/.X11-unix/X{number}")).exists() {
            return None;
        }
        let auth = argv.iter().skip_while(|arg| **arg != "-auth").nth(1);
        let auth = auth.filter(|path| Path::new(path).exists());
        Some((number, auth.map_or_else(String::new, |path| (*path).into())))
    });
    found
        .min()
        .map(|(number, auth)| (format!(":{number}"), auth))
}

/// `repair` for this process.
pub fn repair_own() -> Vec<&'static str> {
    let mut vars = environment();
    let fixed = repair(&mut vars);
    for name in &fixed {
        // SAFETY: Rust's own reads of the environment take the same lock, and
        // no C library that reads it runs in this process at the same time.
        unsafe { env::set_var(name, &vars[*name]) };
    }
    fixed
}

/// `repair_own` again while this process knows no display: a daemon that was
/// started before the X session finds it once it is there. At most every two
/// seconds.
pub fn refresh() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let known = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    if known("DISPLAY") || known("WAYLAND_DISPLAY") {
        return;
    }
    let Ok(mut last) = LAST.lock() else {
        return;
    };
    if last.is_some_and(|last| last.elapsed() < Duration::from_secs(2)) {
        return;
    }
    let fixed = repair_own();
    *last = Some(Instant::now());
    if !fixed.is_empty() {
        let fixed = fixed.join(", ");
        log::warn!("Session environment found after startup; repaired: {fixed}");
    }
}

/// The variables in one line, for `doctor`.
#[must_use]
pub fn describe(vars: &Vars) -> String {
    let shown = |name: &str| match var(vars, name) {
        "" => format!("{name}=(unset)"),
        value => format!("{name}={value}"),
    };
    let bus = bus_is_right(var(vars, "DBUS_SESSION_BUS_ADDRESS"));
    let bus = if bus { "DBUS=valid" } else { "DBUS=INVALID" };
    [
        &shown("XDG_RUNTIME_DIR"),
        bus,
        &shown("WAYLAND_DISPLAY"),
        &shown("DISPLAY"),
    ]
    .join(" · ")
}

fn desktop_tokens(vars: &Vars) -> Vec<String> {
    let names = [
        var(vars, "XDG_CURRENT_DESKTOP"),
        var(vars, "XDG_SESSION_DESKTOP"),
    ];
    let name = names
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_default();
    let tokens = name.split(':').map(|token| token.trim().to_lowercase());
    tokens.filter(|token| !token.is_empty()).collect()
}

/// Zorin says `zorin:GNOME`, Linux Mint `X-Cinnamon`. Cinnamon comes first: its
/// session may name GNOME as well.
fn kind_of(tokens: &[String]) -> Kind {
    let any = |test: &dyn Fn(&str) -> bool| tokens.iter().any(|token| test(token));
    if any(&|token| matches!(token, "x-cinnamon" | "cinnamon")) {
        Kind::Cinnamon
    } else if any(&|token| token == "xfce") {
        Kind::Xfce
    } else if any(&|token| token.contains("gnome")) {
        Kind::Gnome
    } else if any(&|token| token == "kde") {
        Kind::Kde
    } else if any(&|token| token == "hyprland") {
        Kind::Hyprland
    } else {
        Kind::Unknown
    }
}

/// `zorin:GNOME`, as `XDG_CURRENT_DESKTOP` has it.
#[must_use]
pub fn kind_of_name(name: &str) -> Kind {
    kind_of(&desktop_tokens(&Vars::from([(
        "XDG_CURRENT_DESKTOP".into(),
        name.into(),
    )])))
}

/// The versions pcbridge has really run on; another one is named so and not
/// refused.
fn is_tested(kind: Kind, version: &str) -> bool {
    let major = version.split('.').next().unwrap_or_default();
    match kind {
        Kind::Gnome => ["46", "50"].contains(&major),
        Kind::Kde => major == "6",
        Kind::Hyprland => version == "0.56.2",
        Kind::Cinnamon => ["5", "6"].contains(&major),
        Kind::Xfce => major == "4",
        Kind::Unknown => true,
    }
}

fn version_of(kind: Kind, vars: &Vars) -> String {
    if let Some(answer) = seam::replaced("session.version_of", (kind,)) {
        return answer.unwrap_or_default();
    }
    match kind {
        Kind::Gnome => {
            let name = "org.gnome.Shell";
            let version = busctl(&[
                "get-property",
                name,
                "/org/gnome/Shell",
                name,
                "ShellVersion",
            ]);
            version
                .and_then(|version| version.as_str().map(String::from))
                .unwrap_or_default()
        }
        Kind::Kde => version_in(&said("plasmashell", &["--version"], vars)),
        Kind::Hyprland => {
            let version = || {
                let instance = hyprland_instance(vars)?.instance;
                let reply = said("hyprctl", &["-i", &instance, "-j", "version"], vars);
                let reply: Json = serde_json::from_str(&reply).ok()?;
                Some(reply["version"].as_str()?.to_owned())
            };
            version().unwrap_or_default()
        }
        Kind::Unknown => String::new(),
        kind => desktop_version(kind.name()),
    }
}

/// The desktop, its version and the interfaces that pcbridge uses, for the
/// capability report. Kept for a minute.
#[must_use]
pub fn summary() -> Json {
    static LAST: Mutex<Option<(Instant, Json)>> = Mutex::new(None);
    if let Some(Ok(answer)) = seam::replaced("session.summary", ()) {
        return answer;
    }
    let Ok(mut last) = LAST.lock() else {
        return summary_of(&environment(), kind());
    };
    if let Some((_, summary)) = last.as_ref().filter(|(at, _)| at.elapsed() < KEPT) {
        return summary.clone();
    }
    let summary = summary_of(&environment(), kind());
    *last = Some((Instant::now(), summary.clone()));
    summary
}

#[must_use]
pub fn summary_of(vars: &Vars, kind: Kind) -> Json {
    let names = bus_names();
    let has = |name: &str| names.iter().any(|other| other == name);
    let version = version_of(kind, vars);
    let mut notes = vec![support_note(vars)];
    if version.is_empty() {
        notes.push(match kind {
            Kind::Kde => "KDE Plasma did not report its version (plasmashell --version).".into(),
            Kind::Hyprland => "Hyprland IPC did not report its version in this session.".into(),
            Kind::Gnome => "GNOME Shell did not answer on the session bus.".into(),
            _ => String::new(),
        });
    } else if !is_tested(kind, &version) {
        notes.push(match kind {
            Kind::Hyprland => {
                format!("Hyprland {version} is untested; capabilities must be probed.")
            }
            Kind::Gnome => format!(
                "GNOME Shell {version} is untested (pcbridge was tested on 46, 50); the \
                 capabilities above are what was actually found."
            ),
            kind => format!(
                "{} {version} is untested; the capabilities above are what was actually found.",
                kind.name()
            ),
        });
    }
    notes.retain(|note| !note.is_empty());
    let version = Some(version).filter(|version| !version.is_empty());
    let of = |wanted: bool| version.as_ref().filter(|_| wanted);
    let own = |name: &str| vars.get(name).filter(|value| !value.is_empty());
    json!({
        "environment": kind,
        "gnome_shell": of(kind == Kind::Gnome),
        "plasma": of(kind == Kind::Kde),
        "hyprland": of(kind == Kind::Hyprland),
        "x11_desktop": of(kind.is_x11()),
        "session_type": own("XDG_SESSION_TYPE"),
        "desktop": own("XDG_CURRENT_DESKTOP"),
        "screencast": has("org.gnome.Mutter.ScreenCast"),
        "remote_desktop": has("org.gnome.Mutter.RemoteDesktop"),
        "notes": notes,
    })
}

/// One call on the session bus; what is returned, without its type.
#[must_use]
pub fn busctl(args: &[&str]) -> Option<Json> {
    if let Some(answer) = seam::replaced("session.busctl", args) {
        return answer.ok().flatten();
    }
    let mut command = Command::new("busctl");
    command.args(["--user", "--json=short"]).args(args);
    // Those that ask the bus for a short answer get no longer time here.
    let quick = args.first().is_some_and(|arg| arg.starts_with("--timeout"));
    let time = Duration::from_secs(if quick { 1 } else { 5 });
    let done = command::run(&mut command, time).ok()?;
    let answer: Json = serde_json::from_slice(&done.stdout)
        .ok()
        .filter(|_| done.ok())?;
    answer.get("data").cloned()
}

#[must_use]
pub fn bus_names() -> Vec<String> {
    if let Some(answer) = seam::replaced("session.bus_names", ()) {
        return answer.unwrap_or_default();
    }
    let bus = "org.freedesktop.DBus";
    let names = busctl(&["call", bus, "/org/freedesktop/DBus", bus, "ListNames"]);
    let names = names.and_then(|names| Vec::<String>::deserialize(&names[0]).ok());
    names.unwrap_or_default()
}

fn kind_on_bus(names: &[String]) -> Option<Kind> {
    let has = |name: &str| names.iter().any(|other| other == name);
    let gnome = has("org.gnome.Shell").then_some(Kind::Gnome);
    gnome.or_else(|| has("org.kde.KWin").then_some(Kind::Kde))
}

/// `kind`, or unknown when it cannot be driven in this session. Without a
/// session type an X11 desktop needs DISPLAY and no WAYLAND_DISPLAY.
fn fitting(kind: Kind, vars: &Vars) -> Kind {
    let session_type = var(vars, "XDG_SESSION_TYPE");
    let on_x11 = !var(vars, "DISPLAY").is_empty() && var(vars, "WAYLAND_DISPLAY").is_empty();
    let fits = if kind.is_x11() && session_type.is_empty() {
        on_x11
    } else {
        kind.fits(session_type)
    };
    if fits { kind } else { Kind::Unknown }
}

/// Which desktop the variables name, or, when they name none, which one is on
/// the session bus.
#[must_use]
pub fn kind_from(vars: &Vars) -> Kind {
    let tokens = desktop_tokens(vars);
    let signature = !var(vars, "HYPRLAND_INSTANCE_SIGNATURE").is_empty();
    if !tokens.is_empty() && !signature {
        return fitting(kind_of(&tokens), vars);
    }
    if hyprland_instance(vars).is_some() {
        Kind::Hyprland
    } else if signature {
        // A wrong signature must not lead to the GNOME around it.
        Kind::Unknown
    } else {
        kind_on_bus(&bus_names()).unwrap_or(Kind::Unknown)
    }
}

const KEPT: Duration = Duration::from_mins(1);

/// Which desktop this process is in. An answer from the bus or from Hyprland
/// is kept for a minute.
#[must_use]
pub fn kind() -> Kind {
    if let Some(answer) = seam::replaced("session.kind", ()) {
        return answer.unwrap_or(Kind::Unknown);
    }
    static LAST: Mutex<Option<(Instant, Vars, Kind)>> = Mutex::new(None);
    const ASKED: [&str; 6] = [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
        "XDG_RUNTIME_DIR",
        "WAYLAND_DISPLAY",
        "HYPRLAND_INSTANCE_SIGNATURE",
    ];
    let mut vars = environment();
    if !desktop_tokens(&vars).is_empty() && var(&vars, "HYPRLAND_INSTANCE_SIGNATURE").is_empty() {
        return kind_from(&vars);
    }
    vars.retain(|name, _| ASKED.contains(&name.as_str()));
    let Ok(mut last) = LAST.lock() else {
        return Kind::Unknown;
    };
    if let Some((at, same, kind)) = &*last
        && *same == vars
        && at.elapsed() < KEPT
    {
        return *kind;
    }
    let kind = kind_from(&vars);
    *last = Some((Instant::now(), vars, kind));
    kind
}

/// Whether this is Cinnamon or Xfce on X11, from the variables alone.
#[must_use]
pub fn is_x11_session(vars: &Vars) -> bool {
    let tokens = desktop_tokens(vars);
    !tokens.is_empty() && fitting(kind_of(&tokens), vars).is_x11()
}

/// The session, for a client that asks where a grant would hold.
#[must_use]
pub fn grant_context(state: &Path) -> Json {
    let kind = kind();
    let instance = (kind == Kind::Hyprland)
        .then(|| hyprland_instance(&environment()))
        .flatten();
    let (signature, display) =
        instance.map_or_else(Default::default, |found| (found.instance, found.wl_socket));
    let mut context = json!({
        "version": 1,
        "state_dir": paths::resolve(state),
        "compositor": kind,
        "wayland_display": display,
        "hyprland_instance": signature,
    });
    if kind.is_x11() {
        context["x11_display"] = env::var("DISPLAY").unwrap_or_default().into();
    }
    context
}

/// Names a session that cannot be driven, so that a refusal is not blamed on
/// the screen lock. Empty when it can be, and when nothing is known.
#[must_use]
pub fn support_note(vars: &Vars) -> String {
    if let Some(answer) = seam::replaced("session.support_note", ()) {
        return answer.unwrap_or_default();
    }
    let session_type = var(vars, "XDG_SESSION_TYPE").to_lowercase();
    let tokens = desktop_tokens(vars);
    let kind = kind_of(&tokens);
    let unknown = kind == Kind::Unknown;
    let known_type = ["", "wayland", "x11"].contains(&session_type.as_str());
    let mut problems = Vec::new();
    if (!unknown && !kind.fits(&session_type)) || (unknown && !known_type) {
        problems.push(match session_type.as_str() {
            "x11" => "an X11 session".into(),
            "wayland" => "a Wayland session".into(),
            other if other.starts_with(['a', 'e', 'i', 'o', 'x']) => format!("an {other} session"),
            other => format!("a {other} session"),
        });
    }
    if unknown && !tokens.is_empty() {
        problems.push(format!("the {} desktop", var(vars, "XDG_CURRENT_DESKTOP")));
    }
    if problems.is_empty() {
        return String::new();
    }
    format!(
        "Unsupported session: {}. pcbridge's desktop tools need GNOME, KDE Plasma, or Hyprland on \
         Wayland, or Cinnamon or Xfce on X11, and refuse here; the shell, file, tmux and agent \
         tools work anywhere.",
        problems.join(" on ")
    )
}
