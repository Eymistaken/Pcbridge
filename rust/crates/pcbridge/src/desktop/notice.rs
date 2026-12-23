//! The notification of an open grant.
//!
//! On GNOME it is said once; the frame and the panel item show the rest. On
//! Plasma, Xfce and Cinnamon it stays on the screen for the whole grant, with
//! a "Lock now" button: neither a frame nor a tray has to be there. Its number
//! is kept in the runtime directory, so that whoever ends the grant can close
//! it, the kill switch in another process too.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use serde_json::{Value as Json, json};

use super::session::{Kind, kind};
use crate::executables::which;
use crate::{command, paths, seam};

const LOCK: &str = "lock";
const SERVER: [&str; 3] = [
    "org.freedesktop.Notifications",
    "/org/freedesktop/Notifications",
    "org.freedesktop.Notifications",
];

fn state_file() -> Option<PathBuf> {
    Some(paths::runtime_base()?.join("pcbridge/grant-notice.json"))
}

/// The button: the kill switch, in a process of its own.
fn lock_now() {
    log::info!("grant notification: Lock now");
    if seam::replaced::<Json>("notice.lock_now", ()).is_some() {
        return;
    }
    let program = std::env::current_exe();
    let started = program.and_then(|program| {
        let mut command = Command::new(program);
        command.arg("lock").process_group(0);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    match started {
        Ok(mut child) => drop(thread::spawn(move || child.wait())),
        Err(error) => log::warn!("the kill switch did not start: {error}"),
    }
}

/// Whether the notification stays while the grant is open.
#[must_use]
pub fn stays() -> bool {
    if let Some(answer) = seam::replaced("notice.stays", ()) {
        return answer.unwrap_or(false);
    }
    let kind = kind();
    kind == Kind::Kde || kind.is_x11()
}

/// Whether `notify-send` can wait for a button. libnotify 0.7.9 (Ubuntu 22.04,
/// Linux Mint 21) has no --action, --wait or --print-id (measured).
fn sends_actions() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    if let Some(answer) = seam::replaced("notice.sends_actions", ()) {
        return answer.unwrap_or(false);
    }
    *KNOWN.get_or_init(|| {
        let mut help = Command::new("notify-send");
        let done = command::run(help.arg("--help"), Duration::from_secs(5));
        done.is_ok_and(|done| done.out().contains("--action"))
    })
}

fn keep(id: u32, pid: Option<u32>) {
    let Some(path) = state_file() else {
        return;
    };
    let mut state = json!({ "id": id });
    if let Some(pid) = pid {
        state["pid"] = pid.into();
    }
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder);
    }
    let _ = fs::write(path, state.to_string());
}

pub fn show(title: &str, body: &str) {
    // A second grant must not leave the notification of the first.
    close();
    let shown = if !stays() {
        show_once(title, body)
    } else if sends_actions() {
        show_with_button(title, body)
    } else {
        show_through_bus(title, body)
    };
    if let Err(error) = shown {
        log::warn!("grant notification not shown: {error}");
    }
}

/// GNOME keeps a critical notification until it is closed, so its number is
/// kept here too.
fn show_once(title: &str, body: &str) -> Result<(), String> {
    let id = if sends_actions() {
        let mut send = Command::new("notify-send");
        send.args(["-a", "pcbridge", "-u", "critical", "-p", title, body]);
        let done = command::run(&mut send, Duration::from_secs(10));
        let done = done.map_err(|error| error.to_string())?;
        done.out()
            .lines()
            .next()
            .and_then(|line| line.trim().parse().ok())
    } else {
        Some(notify(title, body, &[])?)
    };
    if let Some(id) = id {
        keep(id, None);
    }
    Ok(())
}

/// Asks the notification server itself; the number it gives.
fn notify(title: &str, body: &str, actions: &[&str]) -> Result<u32, String> {
    let count = actions.len().to_string();
    let mut args = vec!["--user", "call"];
    args.extend(SERVER);
    args.extend([
        "Notify",
        "susssasa{sv}i",
        "pcbridge",
        "0",
        "",
        title,
        body,
        &count,
    ]);
    args.extend(actions);
    args.extend(["1", "urgency", "y", "2", "0"]);
    let done = command::run(Command::new("busctl").args(args), Duration::from_secs(5));
    let done = done.map_err(|error| error.to_string())?;
    let out = done.out();
    let id = out.strip_prefix("u ").and_then(|id| id.trim().parse().ok());
    id.filter(|_| done.ok())
        .ok_or_else(|| done.err().trim().chars().take(200).collect())
}

fn start(mut command: Command) -> Result<Child, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    command.spawn().map_err(|error| error.to_string())
}

/// `notify-send --wait` prints the number, then the button when it is pressed.
fn show_with_button(title: &str, body: &str) -> Result<(), String> {
    // libnotify 0.8.1 keeps the number in its buffer until it ends when it
    // writes to a pipe (measured), and without it nobody could close this.
    let mut command = match which("stdbuf", None) {
        Some(program) => {
            let mut command = Command::new(program);
            command.args(["-oL", "notify-send"]);
            command
        }
        None => Command::new("notify-send"),
    };
    command.args([
        "-a",
        "pcbridge",
        "-u",
        "critical",
        "-p",
        "-w",
        "-A",
        "lock=Lock now",
    ]);
    command.args([title, body]);
    let mut child = start(command)?;
    let pid = child.id();
    let lines = child
        .stdout
        .take()
        .map(|stdout| BufReader::new(stdout).lines());
    thread::spawn(move || {
        let mut first = true;
        for line in lines.into_iter().flatten().map_while(Result::ok) {
            if let Some(id) = line.trim().parse().ok().filter(|_| first) {
                keep(id, Some(pid));
            } else if line.trim() == LOCK {
                lock_now();
            }
            first = false;
        }
        let _ = child.wait();
    });
    Ok(())
}

/// The same without `notify-send`: a `busctl monitor` waits for the button. It
/// starts first, so that no click comes before someone listens.
fn show_through_bus(title: &str, body: &str) -> Result<(), String> {
    let mut command = Command::new("busctl");
    command.args(["--user", "monitor", "--json=short", "--match"]);
    command.arg("type=signal,interface=org.freedesktop.Notifications");
    let mut monitor = start(command)?;
    let id = match notify(title, body, &[LOCK, "Lock now"]) {
        Ok(id) => id,
        Err(error) => {
            let _ = monitor.kill();
            let _ = monitor.wait();
            return Err(error);
        }
    };
    keep(id, Some(monitor.id()));
    let lines = monitor
        .stdout
        .take()
        .map(|stdout| BufReader::new(stdout).lines());
    thread::spawn(move || {
        for line in lines.into_iter().flatten().map_while(Result::ok) {
            let message: Json = serde_json::from_str(&line).unwrap_or_default();
            let data = &message["payload"]["data"];
            if data[0] != id {
                continue;
            }
            if message["member"] == "ActionInvoked" && data[1] == LOCK {
                lock_now();
            } else if message["member"] == "NotificationClosed" {
                break;
            }
        }
        let _ = monitor.kill();
        let _ = monitor.wait();
    });
    Ok(())
}

/// Whether a notification is on the screen that the end of the grant closes.
#[must_use]
pub fn is_shown() -> bool {
    if let Some(answer) = seam::replaced("notice.is_shown", ()) {
        return answer.unwrap_or(false);
    }
    state_file().is_some_and(|path| path.exists())
}

/// Closes it, from any process; whether there was one.
pub fn close() -> bool {
    if let Some(answer) = seam::replaced("notice.close", ()) {
        return answer.unwrap_or(false);
    }
    let state = state_file().and_then(|path| {
        let state = fs::read(&path).ok()?;
        fs::remove_file(path).ok()?;
        serde_json::from_slice::<Json>(&state).ok()
    });
    let Some(state) = state else {
        return false;
    };
    if let Some(id) = state["id"].as_u64() {
        let mut busctl = Command::new("busctl");
        busctl
            .args(["--user", "call"])
            .args(SERVER)
            .args(["CloseNotification", "u"]);
        let _ = command::run(busctl.arg(id.to_string()), Duration::from_secs(3));
    }
    // The number may be another program's by now.
    let pid = state["pid"]
        .as_i64()
        .and_then(|pid| i32::try_from(pid).ok());
    let is_ours = |pid: &i32| {
        let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let program = line.split(|byte| *byte == 0).next().unwrap_or_default();
        let name = Path::new(std::str::from_utf8(program).unwrap_or_default()).file_name();
        name.is_some_and(|name| name == "notify-send" || name == "busctl")
    };
    if let Some(pid) = pid.filter(is_ours).and_then(rustix::process::Pid::from_raw) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
    true
}
