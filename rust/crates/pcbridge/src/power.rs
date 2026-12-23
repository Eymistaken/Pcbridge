//! Keeps the computer awake while jobs run (`[power] keep_awake`).
//!
//! Each desktop honors another inhibitor (measured, docs/dev/measured-facts.md):
//!
//! * GNOME looks at its session's inhibitors before it suspends, not at
//!   logind's. `gnome-session-inhibit` leaves the screen lock alone.
//! * KDE Plasma: `kde-inhibit --power` asks PowerDevil; without it, a logind
//!   `sleep` block. A logind `idle` block would stop the screen lock too.
//! * Everything else honors logind's `idle` inhibitors.
//!
//! An inhibitor is a child that holds the lock while `cat` reads a pipe from
//! the daemon. However the daemon ends, the kernel closes that pipe, `cat`
//! sees the end and the inhibitor goes: it cannot outlive the daemon.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value as Json;

use crate::command;
use crate::executables;

const WHY: &str = "pcbridge jobs are running";
/// A refusal (no polkit, no session) ends the child at once.
const SETTLE: Duration = Duration::from_millis(500);
/// The next attempt after a failure.
pub const RETRY_S: f64 = 60.0;
/// PowerDevil applies an inhibition 5 seconds after it was asked.
pub const CONFIRM_AFTER_S: f64 = 6.0;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Method {
    pub name: &'static str,
    /// What is stopped, for a person.
    pub what: &'static str,
    pub argv: Vec<String>,
    /// `kde-inhibit` exits with 0 even when nobody listens: ask afterwards.
    pub unconfirmed: bool,
}

/// What this desktop honors, the best first.
#[must_use]
pub fn methods_for(desktop: &str) -> Vec<Method> {
    let method = |name, what, argv: &[&str]| Method {
        name,
        what,
        argv: argv.iter().map(|word| (*word).into()).collect(),
        unconfirmed: name == "powerdevil",
    };
    let why = format!("--why={WHY}");
    let logind = |what: &'static str| {
        let what_flag = format!("--what={what}");
        let argv = [
            "systemd-inhibit",
            &what_flag,
            "--mode=block",
            "--who=pcbridge",
            &why,
            "cat",
        ];
        method("logind", what, &argv)
    };
    match desktop.to_lowercase().as_str() {
        "gnome" => {
            let program = [
                "gnome-session-inhibit",
                "--app-id",
                "pcbridge",
                "--reason",
                WHY,
            ];
            let argv = [&program[..], &["--inhibit", "suspend", "cat"]].concat();
            vec![method("gnome-session", "suspend", &argv)]
        }
        "kde" => {
            let argv = ["kde-inhibit", "--power", "cat"];
            vec![method("powerdevil", "suspend", &argv), logind("sleep")]
        }
        _ => vec![logind("idle")],
    }
}

/// The first one that is installed and not in `skip`; the best when none is.
#[must_use]
pub fn method_for(desktop: &str, installed: &dyn Fn(&str) -> bool, skip: &[&str]) -> Method {
    let all = methods_for(desktop);
    let mut left: Vec<&Method> = all.iter().filter(|m| !skip.contains(&m.name)).collect();
    if left.is_empty() {
        left = all.iter().collect();
    }
    let chosen = left.iter().find(|method| installed(&method.argv[0]));
    (**chosen.unwrap_or(&left[0])).clone()
}

/// What the keeper needs from the computer.
pub trait World: Send {
    fn desktop(&self) -> String;
    fn installed(&self, program: &str) -> bool {
        executables::which(program, None).is_some()
    }
    /// The words that start the inhibitor.
    fn argv(&self, method: &Method) -> Vec<String> {
        method.argv.clone()
    }
    /// Seconds that only go forward.
    fn now(&self) -> f64;
    /// Whether the desktop really took it.
    fn confirmed(&self, method: &Method) -> bool {
        method.name != "powerdevil" || powerdevil_holds_ours()
    }
}

/// kde-inhibit registers its command as the reason, so PowerDevil lists
/// `["Running Script", "cat"]` while it holds.
fn powerdevil_holds_ours() -> bool {
    let mut busctl = Command::new("busctl");
    busctl.args([
        "--user",
        "--json=short",
        "call",
        "org.kde.Solid.PowerManagement",
        "/org/kde/Solid/PowerManagement/PolicyAgent",
        "org.kde.Solid.PowerManagement.PolicyAgent",
        "ListInhibitions",
    ]);
    let Ok(done) = command::run(&mut busctl, Duration::from_secs(5)) else {
        return false;
    };
    let answer: Json = serde_json::from_slice(&done.stdout).unwrap_or_default();
    let entries = answer["data"][0].as_array().into_iter().flatten();
    entries
        .filter_map(Json::as_array)
        .any(|entry| entry.last().is_some_and(|why| why == "cat"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub held: bool,
    pub reason: String,
    pub method: String,
    pub what: String,
    pub since: Option<u64>,
    pub error: String,
}

struct Held {
    child: Child,
    method: Method,
    /// On `World::now`'s clock.
    started: f64,
    /// Seconds since 1970.
    since: u64,
    confirmed: bool,
}

/// Holds at most one inhibitor.
pub struct KeepAwake {
    world: Box<dyn World>,
    held: Option<Held>,
    skip: Vec<&'static str>,
    enabled: bool,
    jobs: usize,
    error: String,
    retry_at: f64,
}

impl KeepAwake {
    #[must_use]
    pub fn new(world: Box<dyn World>) -> Self {
        Self {
            world,
            held: None,
            skip: Vec::new(),
            enabled: false,
            jobs: 0,
            error: String::new(),
            retry_at: 0.0,
        }
    }

    /// Holds the inhibitor when it is wanted and a job runs, and lets go
    /// otherwise.
    pub fn update(&mut self, enabled: bool, jobs: usize) {
        (self.enabled, self.jobs) = (enabled, jobs);
        if !enabled {
            self.error.clear();
        }
        if !enabled || jobs == 0 {
            self.release();
            self.retry_at = 0.0;
            // The next job tries the best method again.
            self.skip.clear();
            return;
        }
        if self.alive() {
            if self.took() {
                return;
            }
            // Try the next method now and not in a minute.
            self.retry_at = 0.0;
        } else if let Some(held) = self.held.take() {
            self.fail(exit_reason(held));
        }
        if self.world.now() >= self.retry_at {
            self.acquire();
        }
    }

    pub fn alive(&mut self) -> bool {
        self.held
            .as_mut()
            .is_some_and(|held| matches!(held.child.try_wait(), Ok(None)))
    }

    pub fn status(&mut self) -> Status {
        let alive = self.alive();
        let held = self.held.as_ref().filter(|_| alive);
        let mut status = Status {
            enabled: self.enabled,
            held: alive,
            ..Status::default()
        };
        if let Some(held) = held {
            status.reason = format!("{} job(s) running", self.jobs);
            status.method = held.method.name.into();
            status.what = held.method.what.into();
            status.since = Some(held.since);
        } else {
            status.error.clone_from(&self.error);
        }
        status
    }

    /// False once an unconfirmed inhibitor turned out not to have taken.
    fn took(&mut self) -> bool {
        let now = self.world.now();
        let Some(held) = self.held.as_mut() else {
            return true;
        };
        if !held.method.unconfirmed || held.confirmed || now - held.started < CONFIRM_AFTER_S {
            return true;
        }
        if self.world.confirmed(&held.method) {
            held.confirmed = true;
            return true;
        }
        let method = held.method.clone();
        self.skip.push(method.name);
        self.fail(format!(
            "{} ran but the desktop did not take the inhibition; trying the next method",
            method.argv[0]
        ));
        false
    }

    fn acquire(&mut self) {
        let installed = |program: &str| self.world.installed(program);
        let method = method_for(&self.world.desktop(), &installed, &self.skip);
        let program = method.argv[0].clone();
        if !installed(&program) {
            self.fail(format!(
                "`{program}` is not installed; nothing can keep the machine awake on this desktop"
            ));
            return;
        }
        let argv = self.world.argv(&method);
        let child = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                self.fail(format!("{program} did not start: {error}"));
                return;
            }
        };
        let ended = matches!(command::wait(&mut child, SETTLE), Ok(Some(_)));
        let since = crate::jobs::now() as u64;
        let held = Held {
            child,
            method,
            started: self.world.now(),
            since,
            confirmed: false,
        };
        if ended {
            self.fail(exit_reason(held));
            return;
        }
        self.error.clear();
        log::info!(
            "keep-awake: holding a {} {} inhibitor ({} job(s) running)",
            held.method.name,
            held.method.what,
            self.jobs
        );
        self.held = Some(held);
    }

    fn fail(&mut self, message: String) {
        if message != self.error {
            log::warn!("keep-awake: {message}");
        }
        self.error = message;
        self.retry_at = self.world.now() + RETRY_S;
        self.release();
    }

    fn release(&mut self) {
        if let Some(mut held) = self.held.take() {
            if matches!(held.child.try_wait(), Ok(None)) {
                log::info!("keep-awake: released the {} inhibitor", held.method.name);
            }
            end(&mut held.child);
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.release();
    }
}

fn end(child: &mut Child) {
    // `cat` sees the end of its input and exits.
    drop(child.stdin.take());
    if !matches!(command::wait(child, Duration::from_secs(2)), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn exit_reason(mut held: Held) -> String {
    let program = &held.method.argv[0];
    let mut said = String::new();
    if let Some(mut stderr) = held.child.stderr.take() {
        let _ = stderr.read_to_string(&mut said);
    }
    let code = held.child.wait().map_or(1, command::code_of);
    refusal(program, &said, code)
}

fn refusal(program: &str, said: &str, code: i32) -> String {
    let Some(last) = said.trim().lines().last() else {
        return if code < 0 {
            format!("{program} was stopped by signal {}; taking it again", -code)
        } else {
            format!("{program} refused: exited with code {code}")
        };
    };
    let denied = said.contains("Access denied") || said.to_lowercase().contains("not authorized");
    let hint = if denied {
        " (logind needs polkit to grant inhibitors to a user)"
    } else {
        ""
    };
    format!("{program} refused: {last}{hint}")
}

/// Takes this desktop's inhibitor and gives it back at once, for `doctor`:
/// what would be used, or why it would not work.
pub fn probe(desktop: &str) -> Result<String, String> {
    let installed = |program: &str| executables::which(program, None).is_some();
    let limit = Duration::from_secs(5);
    let mut method = method_for(desktop, &installed, &[]);
    if !installed(&method.argv[0]) {
        return Err(format!("`{}` is not installed", method.argv[0]));
    }
    let name = |method: &Method| format!("{} {} inhibitor", method.name, method.what);
    if method.unconfirmed {
        // It exits with 0 either way; what counts is PowerDevil on the bus.
        let mut busctl = Command::new("busctl");
        busctl.args(["--user", "status", "org.kde.Solid.PowerManagement"]);
        let asked = command::run(&mut busctl, limit)
            .map_err(|error| format!("PowerDevil could not be asked: {error}"))?;
        if asked.ok() {
            return Ok(name(&method));
        }
        let next = method_for(desktop, &installed, &[method.name]);
        if next == method {
            return Err("PowerDevil is not running on the session bus".into());
        }
        method = next;
    }
    let program = &method.argv[0];
    let mut once = Command::new(program);
    once.args(&method.argv[1..method.argv.len() - 1])
        .arg("true");
    let failed = |error: io::Error| format!("{program} failed: {error}");
    let done = command::run(&mut once, limit).map_err(failed)?;
    if done.ok() {
        return Ok(name(&method));
    }
    let said = if done.stderr.is_empty() {
        done.out()
    } else {
        done.err()
    };
    Err(refusal(program, &said, done.code))
}
