//! What this computer is, for `setup` and `doctor`.
//!
//! Over SSH none of the graphical session's variables are there, so the session
//! is read from logind. Nothing is changed, every question has a short limit,
//! and what is not known is empty.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Serialize;

use crate::command;
use crate::desktop::session::{Kind, Vars, environment, kind_of_name};
use crate::distro::{self, Family};
use crate::native;
use crate::paths::uid;

fn said(argv: &[&str], vars: &Vars) -> String {
    let mut command = Command::new(argv[0]);
    let done = command::run(command.args(&argv[1..]).envs(vars), Duration::from_secs(3));
    done.ok()
        .filter(command::Done::ok)
        .map_or_else(String::new, |done| done.out())
}

/// `name=value` lines.
fn properties(text: &str) -> Vars {
    let lines = text.lines().filter_map(|line| line.split_once('='));
    lines
        .map(|(key, value)| (key.trim().into(), value.trim().into()))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GraphicalSession {
    /// `wayland`, `x11`, or empty when there is none.
    #[serde(rename = "type")]
    pub kind: String,
    pub desktop: String,
    pub language: String,
    /// `environment`, `loginctl` or `none`.
    pub source: &'static str,
}

/// The session this process is in, when it is a graphical one.
#[must_use]
pub fn session_from_environment(vars: &Vars) -> Option<GraphicalSession> {
    let own = |name: &str| {
        vars.get(name)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    let kind = own("XDG_SESSION_TYPE").to_lowercase();
    let desktop = [own("XDG_CURRENT_DESKTOP"), own("XDG_SESSION_DESKTOP")];
    let desktop = desktop.into_iter().find(|name| !name.is_empty())?;
    ["wayland", "x11"]
        .contains(&kind.as_str())
        .then(|| GraphicalSession {
            kind,
            desktop,
            language: own("LANG"),
            source: "environment",
        })
}

/// The user's own graphical session at the machine: the active one before
/// another, and never a remote one.
#[must_use]
pub fn session_from_logind(vars: &Vars) -> GraphicalSession {
    let own = uid().to_string();
    let show = [
        "loginctl",
        "show-user",
        &own,
        "-p",
        "Sessions",
        "-p",
        "Display",
    ];
    let listed = properties(&said(&show, vars));
    let mut ids: Vec<&str> = listed
        .get("Sessions")
        .map(|ids| ids.split_whitespace().collect())
        .unwrap_or_default();
    let display = listed.get("Display").map_or("", String::as_str);
    ids.sort_by_key(|id| *id != display);
    let mut best: Option<Vars> = None;
    let is_active = |session: &Vars| session.get("Active").is_some_and(|value| value == "yes");
    for id in ids {
        let fields = [
            "-p", "Type", "-p", "Desktop", "-p", "Class", "-p", "Remote", "-p", "Active",
        ];
        let show = [&["loginctl", "show-session", id], &fields[..]].concat();
        let session = properties(&said(&show, vars));
        let is = |name: &str, value: &str| session.get(name).is_some_and(|v| v == value);
        let graphical = is("Type", "wayland") || is("Type", "x11");
        let user = is("Class", "user") || !session.contains_key("Class");
        if !graphical || !user || is("Remote", "yes") {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|best| is_active(&session) && !is_active(best))
        {
            best = Some(session);
        }
    }
    let Some(mut best) = best else {
        return GraphicalSession {
            source: "none",
            ..GraphicalSession::default()
        };
    };
    // `su` and `env -i` leave this out, and systemctl needs it.
    let mut vars = vars.clone();
    let runtime = format!("/run/user/{own}");
    if vars.get("XDG_RUNTIME_DIR").is_none_or(String::is_empty) && Path::new(&runtime).is_dir() {
        vars.insert("XDG_RUNTIME_DIR".into(), runtime);
    }
    let mut manager = properties(&said(&["systemctl", "--user", "show-environment"], &vars));
    let take = |vars: &mut Vars, name: &str| vars.remove(name).unwrap_or_default();
    let desktop = take(&mut manager, "XDG_CURRENT_DESKTOP");
    GraphicalSession {
        kind: take(&mut best, "Type"),
        desktop: if desktop.is_empty() {
            take(&mut best, "Desktop")
        } else {
            desktop
        },
        language: take(&mut manager, "LANG"),
        source: "loginctl",
    }
}

#[must_use]
pub fn graphical_session(vars: &Vars) -> GraphicalSession {
    session_from_environment(vars).unwrap_or_else(|| session_from_logind(vars))
}

/// `GNOME` for `zorin:GNOME`; what is not known stays as it is.
#[must_use]
pub fn desktop_name(desktop: &str) -> String {
    let known = |token: &str| {
        Some(match token.to_lowercase().as_str() {
            "gnome" | "ubuntu" | "zorin" | "pop" => "GNOME",
            "kde" | "plasma" | "plasmawayland" => "KDE Plasma",
            "hyprland" => "Hyprland",
            "x-cinnamon" | "cinnamon" => "Cinnamon",
            "xfce" => "Xfce",
            "mate" => "MATE",
            "lxqt" => "LXQt",
            "lxde" => "LXDE",
            "budgie" | "budgie-desktop" => "Budgie",
            "sway" => "Sway",
            "pantheon" => "Pantheon",
            "deepin" | "dde" => "Deepin",
            "unity" => "Unity",
            "i3" => "i3",
            "cosmic" => "COSMIC",
            "niri" => "niri",
            _ => return None,
        })
    };
    let tokens: Vec<&str> = desktop
        .split(':')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect();
    // `ubuntu:GNOME`: the desktop is the last one.
    let name = tokens.iter().rev().find_map(|token| known(token));
    name.or(tokens.last().copied())
        .unwrap_or_default()
        .to_owned()
}

/// Plasma's version is in its session file: `plasmashell --version` crashes
/// without a display (measured). NixOS has the file below `$XDG_DATA_DIRS`.
fn plasma_version() -> String {
    let names = [
        "wayland-sessions/plasma.desktop",
        "xsessions/plasmax11.desktop",
        "xsessions/plasma.desktop",
    ];
    let data = env::var("XDG_DATA_DIRS").unwrap_or_default();
    let folders = ["/usr/share"]
        .into_iter()
        .chain(data.split(':'))
        .filter(|path| !path.is_empty());
    let files = folders.flat_map(|folder| names.map(|name| PathBuf::from(folder).join(name)));
    let versions = files.filter_map(|file| {
        let text = fs::read_to_string(file).ok()?;
        properties(&text)
            .remove("X-KDE-PluginInfo-Version")
            .filter(|version| !version.is_empty())
    });
    versions.into_iter().next().unwrap_or_default()
}

/// The first number with a dot in it.
#[must_use]
pub fn version_in(text: &str) -> String {
    let words = text.split(|c: char| !c.is_ascii_digit() && c != '.');
    let words = words.map(|word| word.trim_matches('.'));
    words
        .into_iter()
        .find(|word| word.contains('.'))
        .unwrap_or_default()
        .to_owned()
}

/// The version of a desktop by its name; empty when it does not say.
#[must_use]
pub fn desktop_version(name: &str) -> String {
    let program = match name {
        "KDE Plasma" => return plasma_version(),
        "GNOME" => "gnome-shell",
        "Hyprland" => "Hyprland",
        "Cinnamon" => "cinnamon",
        "Xfce" => "xfce4-session",
        "MATE" => "mate-session",
        "LXQt" => "lxqt-session",
        "Budgie" => "budgie-desktop",
        "Sway" => "sway",
        _ => return String::new(),
    };
    let said = said(&[program, "--version"], &environment());
    // "xfce4-session 4.18.1 (Xfce 4.18)"
    let xfce = said.split_once("(Xfce ").filter(|_| name == "Xfce");
    version_in(xfce.map_or(said.as_str(), |(_, version)| version))
}

/// The language of the first real locale: `tr` for `tr_TR.UTF-8`.
#[must_use]
pub fn locale_language(first: &str) -> String {
    let mut values = vec![first.to_owned()];
    values.extend(["LC_ALL", "LC_MESSAGES", "LANG"].map(|name| env::var(name).unwrap_or_default()));
    for path in ["/etc/locale.conf", "/etc/default/locale"] {
        let text = fs::read_to_string(path).unwrap_or_default();
        values.extend(
            properties(&text)
                .remove("LANG")
                .map(|value| value.replace('"', "")),
        );
    }
    let language = |value: &String| {
        let name = value.split(['_', '.', '@']).next().unwrap_or_default();
        let real = (2..=3).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase());
        real.then(|| name.to_owned())
    };
    values.iter().find_map(language).unwrap_or_default()
}

#[derive(Clone, Debug, Serialize)]
pub struct Platform {
    pub arch: String,
    /// `Debian GNU/Linux 12`.
    pub distro_name: String,
    pub distro_id: String,
    pub family: Option<Family>,
    /// Empty when there is none.
    pub package_manager: &'static str,
    pub session_type: String,
    pub desktop: String,
    pub desktop_kind: Kind,
    pub desktop_version: String,
    pub session_source: &'static str,
    pub glibc: Option<(u32, u32)>,
    pub language: String,
}

impl Platform {
    /// Releases have the native helper for x86_64 only.
    fn has_helper(&self) -> bool {
        ["x86_64", "amd64"].contains(&self.arch.to_lowercase().as_str())
    }

    #[must_use]
    pub fn desktop_supported(&self) -> bool {
        self.desktop_kind != Kind::Unknown
            && ["wayland", "x11"].contains(&self.session_type.as_str())
            && self.desktop_kind.fits(&self.session_type)
            && self.has_helper()
    }

    /// Why the desktop cannot be controlled here; empty when it can.
    #[must_use]
    pub fn unsupported_reason(&self) -> String {
        if self.desktop_supported() {
            return String::new();
        }
        if !self.has_helper() {
            let arch = if self.arch.is_empty() {
                "this architecture"
            } else {
                &self.arch
            };
            return format!(
                "no native helper is built for {arch} (release builds are x86_64 only), and \
                 desktop control needs it; see Architectures in docs/install.md"
            );
        }
        let session = match self.session_type.as_str() {
            "" => {
                return "no graphical session was found for this user (log in to the desktop once, \
                        then run `pcbridge setup` again)"
                    .into();
            }
            "x11" => "X11",
            "wayland" => "Wayland",
            other => other,
        };
        let name = if self.desktop.is_empty() {
            "this desktop"
        } else {
            &self.desktop
        };
        match self.desktop_kind {
            Kind::Unknown => format!("{name} on {session} is not supported yet"),
            kind => format!(
                "{name} on {session} is not supported; log in to the {name} {} session",
                if kind.is_x11() { "X11" } else { "Wayland" }
            ),
        }
    }

    /// Controlled through X11, where every program can read the keyboard.
    #[must_use]
    pub fn is_x11(&self) -> bool {
        self.desktop_supported() && self.desktop_kind.is_x11()
    }

    /// `Found: Pardus 25 (Debian family) · Cinnamon 6.4 · X11 · x86_64`.
    #[must_use]
    pub fn found_line(&self) -> String {
        let distro = if self.distro_name.is_empty() {
            "unknown distribution".into()
        } else {
            self.distro_name.clone()
        };
        let family = self.family.filter(|family| family.id() != self.distro_id);
        let family = family.map_or_else(String::new, |f| format!(" ({} family)", f.name()));
        let mut parts = vec![format!("{distro}{family}")];
        if self.session_type.is_empty() {
            parts.push("no graphical session".into());
        } else {
            let desktop = if self.desktop.is_empty() {
                "unknown desktop"
            } else {
                &self.desktop
            };
            parts.push(format!("{desktop} {}", self.desktop_version).trim().into());
            parts.push(match self.session_type.as_str() {
                "wayland" => "Wayland".into(),
                "x11" => "X11".into(),
                other => other.into(),
            });
        }
        parts.push(self.arch.clone());
        format!("Found: {}", parts.join(" · "))
    }
}

/// The computer as it is now. `release` stands for /etc/os-release in a test.
#[must_use]
pub fn detect(vars: &Vars, release: Option<&str>) -> Platform {
    let mut fields = release.map_or_else(distro::release, distro::parse_release);
    let mut take = |name: &str| fields.shift_remove(name).unwrap_or_default();
    let (name, pretty) = (take("NAME"), take("PRETTY_NAME"));
    let name = if name.is_empty() { pretty } else { name };
    let version = take("VERSION_ID");
    let name = if version.is_empty() || name.contains(&version) {
        name
    } else {
        format!("{name} {version}")
    };
    let fields = release.map_or_else(distro::release, distro::parse_release);
    let family = distro::detect(&fields);
    let session = graphical_session(vars);
    let desktop = desktop_name(&session.desktop);
    let kind = match kind_of_name(&session.desktop) {
        // logind says "plasma" and not "KDE".
        Kind::Unknown if desktop == "KDE Plasma" => Kind::Kde,
        kind => kind,
    };
    let known = !session.kind.is_empty();
    Platform {
        arch: rustix::system::uname()
            .machine()
            .to_string_lossy()
            .into_owned(),
        distro_name: name,
        distro_id: fields.get("ID").cloned().unwrap_or_default(),
        family,
        package_manager: family.and_then(Family::package_manager).unwrap_or_default(),
        session_type: session.kind,
        desktop_version: if known {
            desktop_version(&desktop)
        } else {
            String::new()
        },
        desktop,
        desktop_kind: kind,
        session_source: session.source,
        glibc: native::glibc_have(),
        language: locale_language(&session.language),
    }
}
