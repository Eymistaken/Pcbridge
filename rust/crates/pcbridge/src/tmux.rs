//! Live terminals in tmux: a prompt sent from a phone is typed into a terminal
//! that is really open on the computer, and `tmux attach` goes on from there.

use std::ffi::OsStr;
use std::process::Command;
use std::thread;
use std::time::Duration;

use chrono::{Local, TimeZone};

use crate::command;
use crate::shell::quote;

fn run<S: AsRef<OsStr>>(args: &[S]) -> Result<String, String> {
    let done = command::run(Command::new("tmux").args(args), Duration::from_secs(15))
        .map_err(|error| format!("tmux: {error}"))?;
    if done.ok() {
        return Ok(done.out());
    }
    let said = if done.stderr.is_empty() {
        done.out()
    } else {
        done.err()
    };
    let said = said.trim();
    if said.is_empty() {
        let args: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ref().to_string_lossy())
            .collect();
        return Err(format!("tmux {} failed", args.join(" ")));
    }
    Err(said.into())
}

#[must_use]
pub fn available() -> bool {
    run(&["-V"]).is_ok()
}

#[must_use]
pub fn exists(session: &str) -> bool {
    run(&["has-session", "-t", &format!("={session}")]).is_ok()
}

fn must_exist(session: &str) -> Result<(), String> {
    if exists(session) {
        Ok(())
    } else {
        Err(format!("no open session named '{session}'"))
    }
}

#[derive(Clone, Debug)]
pub struct Terminal {
    pub session: String,
    pub windows: String,
    pub created: String,
    /// Whether someone has it open on the computer.
    pub attached: bool,
    pub running: String,
    pub path: String,
}

pub fn list() -> Result<Vec<Terminal>, String> {
    let format = "#{session_name}\t#{session_windows}\t#{session_created}\t#{session_attached}\t\
                  #{pane_current_command}\t#{pane_current_path}";
    let out = match run(&["list-sessions", "-F", format]) {
        // Before the first session there is no tmux server.
        Err(error) if is_empty(&error) => return Ok(Vec::new()),
        other => other?,
    };
    let terminals = out.trim().lines().map(|line| {
        let mut parts = line.split('\t').map(String::from);
        let mut next = || parts.next().unwrap_or_default();
        let (session, windows, created) = (next(), next(), next());
        let time = Local
            .timestamp_opt(created.parse().unwrap_or(0), 0)
            .earliest();
        Terminal {
            session,
            windows,
            created: time.map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M").to_string()),
            attached: next() == "1",
            running: next(),
            path: next(),
        }
    });
    Ok(terminals.collect())
}

fn is_empty(error: &str) -> bool {
    let error = error.to_lowercase();
    [
        "no server running",
        "error connecting",
        "failed to connect",
        "no such file or directory",
        "no sessions",
    ]
    .iter()
    .any(|text| error.contains(text))
}

pub fn start(session: &str, command: Option<&str>, cwd: &str) -> Result<String, String> {
    if exists(session) {
        return Ok(format!("'{session}' is already open"));
    }
    let mut args = vec![
        "new-session",
        "-d",
        "-s",
        session,
        "-c",
        cwd,
        "-x",
        "200",
        "-y",
        "50",
    ];
    args.extend(command.filter(|command| !command.is_empty()));
    run(&args)?;
    let _ = run(&["set-option", "-t", session, "history-limit", "50000"]);
    Ok(format!("'{session}' created"))
}

/// Types `text`. With `one_line` its line breaks become spaces, so that a
/// prompt of several lines is not sent line by line.
pub fn send_text(session: &str, text: &str, enter: bool, one_line: bool) -> Result<(), String> {
    must_exist(session)?;
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    run(&[
        "send-keys",
        "-t",
        session,
        "-l",
        if one_line { &joined } else { text },
    ])?;
    if enter {
        thread::sleep(Duration::from_millis(150));
        run(&["send-keys", "-t", session, "Enter"])?;
    }
    Ok(())
}

pub fn send_keys(session: &str, keys: &[String]) -> Result<(), String> {
    must_exist(session)?;
    let keys = keys.iter().map(String::as_str);
    run(&["send-keys", "-t", session]
        .into_iter()
        .chain(keys)
        .collect::<Vec<_>>())?;
    Ok(())
}

/// The last lines on the terminal, without the empty ones at the end.
pub fn capture(session: &str, lines: usize) -> Result<String, String> {
    must_exist(session)?;
    let start = format!("-{}", lines.max(1));
    let out = run(&["capture-pane", "-p", "-t", session, "-S", &start])?;
    let out: Vec<&str> = out.trim_end().lines().map(str::trim_end).collect();
    Ok(out[out.len().saturating_sub(lines)..].join("\n"))
}

pub fn kill(session: &str) -> Result<String, String> {
    if !exists(session) {
        return Ok(format!("'{session}' does not exist"));
    }
    run(&["kill-session", "-t", session])?;
    Ok(format!("'{session}' closed"))
}

#[must_use]
pub fn attach_hint(session: &str) -> String {
    format!("tmux attach -t {}", quote(session))
}
