//! One sequence of desktop actions at a time, on the whole computer: the keys
//! of two would mix. The lock is a file, so `pcbridge do` and the daemon wait
//! for each other, and the kernel lets go of it when a process dies.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::errors::{Category, Code, Error, Result};
use crate::jobs::now;
use crate::{cancel, clock, oscompat, text};

/// How long a call waits for another sequence. It is taken off the time that
/// the call may use.
pub const WAIT: f64 = 10.0;
const POLL: f64 = 0.05;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Holder {
    tool: String,
    pid: u32,
    since: f64,
}

/// Who holds the lock, and when the last actions were.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    holder: Option<Holder>,
    recent: Vec<f64>,
}

#[derive(Clone)]
pub struct Lock {
    folder: PathBuf,
}

fn busy(holder: Option<Holder>, waited: f64) -> Box<Error> {
    let who = holder.map_or_else(String::new, |holder| {
        let tool: String = holder.tool.chars().take(40).collect();
        let since = (now() - holder.since).max(0.0);
        format!(" ({tool}, pid {}, for {since:.0} s)", holder.pid)
    });
    Error::new(
        Code::Busy,
        Category::Execution,
        format!(
            "Another desktop action sequence is running{who}. Only one runs at a time so that the \
             input of two sequences never mixes; waited {waited:.0} seconds. Try again when it \
             has finished."
        ),
    )
    .retry()
    .action("Wait for the running desktop sequence to finish, then retry.")
    .scope("pcbridge.desktop")
    .backend("desktop.execution")
    .state("not_started")
}

impl Lock {
    #[must_use]
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    fn failed(error: &io::Error) -> Box<Error> {
        let message = format!("The desktop's execution lock cannot be used: {error}");
        Error::new(Code::BackendUnavailable, Category::Execution, message)
            .action("Check pcbridge's state directory.")
            .backend("desktop.execution")
            .state("not_started")
    }

    /// The lock, for this tool, after at most `wait` seconds.
    pub fn hold(&self, tool: &str, wait: f64) -> Result<Slot> {
        cancel::check()?;
        fs::create_dir_all(&self.folder).map_err(|error| Self::failed(&error))?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).mode(0o600);
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed());
        let file = options.open(self.folder.join("desktop_execution.lock"));
        let file = file.map_err(|error| Self::failed(&error))?;
        let began = clock::monotonic();
        loop {
            match oscompat::lock(&file, true, false) {
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(Self::failed(&error)),
            }
            let waited = clock::monotonic() - began;
            if waited >= wait {
                return Err(busy(self.notes().holder, waited));
            }
            clock::sleep(POLL.min(wait - waited))?;
        }
        let slot = Slot {
            lock: self.clone(),
            file,
            waited: clock::monotonic() - began,
        };
        let holder = Holder {
            tool: tool.into(),
            pid: std::process::id(),
            since: now(),
        };
        slot.note(|notes| notes.holder = Some(holder));
        cancel::check()?;
        Ok(slot)
    }

    fn notes_file(&self) -> PathBuf {
        self.folder.join("desktop_execution.json")
    }

    fn notes(&self) -> Notes {
        let small = |info: fs::Metadata| info.is_file() && info.len() <= 16 * 1024;
        if !fs::symlink_metadata(self.notes_file()).is_ok_and(small) {
            return Notes::default();
        }
        let text = fs::read(self.notes_file()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    fn write(&self, notes: &Notes) -> io::Result<()> {
        let mut random = [0; 4];
        let _ = getrandom::fill(&mut random);
        let name = format!(".desktop_execution.json.{}.tmp", text::hex(&random));
        let new = self.folder.join(name);
        let mut options = OpenOptions::new();
        let mut file = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        let written = file
            .write_all(&serde_json::to_vec(notes)?)
            .and_then(|()| fs::rename(&new, self.notes_file()));
        if written.is_err() {
            let _ = fs::remove_file(&new);
        }
        written
    }
}

/// Holds the lock until it is dropped.
pub struct Slot {
    lock: Lock,
    file: File,
    /// Seconds.
    pub waited: f64,
}

impl Slot {
    /// The notes are for people and for the pace; the lock itself is the
    /// kernel's, so one that cannot be written stops nothing.
    fn note(&self, change: impl FnOnce(&mut Notes)) {
        let mut notes = self.lock.notes();
        change(&mut notes);
        if let Err(error) = self.lock.write(&notes) {
            log::warn!("the state of the desktop's execution was not written: {error}");
        }
    }

    /// Counts one action, after waiting when `limit` of them were within the
    /// last second, here or in the process before.
    pub fn pace(&self, limit: i64) -> Result<()> {
        let Some(limit) = usize::try_from(limit).ok().filter(|limit| *limit > 0) else {
            return Ok(());
        };
        let mut recent = self.lock.notes().recent;
        // A time from the future: the clock was set back.
        let keep = |recent: &mut Vec<f64>, now: f64| {
            recent.retain(|at| now - 1.0 < *at && *at <= now);
            recent.sort_by(f64::total_cmp);
        };
        keep(&mut recent, now());
        if recent.len() >= limit {
            let wait = recent[recent.len() - limit] + 1.0 - now();
            clock::sleep(wait.max(0.0))?;
            keep(&mut recent, now());
        }
        recent.push(now());
        let start = recent.len().saturating_sub(limit);
        self.note(|notes| notes.recent = recent.split_off(start));
        Ok(())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.note(|notes| notes.holder = None);
        // Said and not only by closing: a program started at this moment has a
        // copy of the file.
        let _ = oscompat::unlock(&self.file);
    }
}

pub type Verify<'a> = Box<dyn Fn() -> Result<()> + 'a>;

/// Looks again before each action whether it may still be done.
pub struct Guard<'a> {
    verify: Verify<'a>,
    slot: Option<Slot>,
    limit: i64,
}

impl<'a> Guard<'a> {
    #[must_use]
    pub fn new(verify: Verify<'a>, slot: Option<Slot>, limit: i64) -> Self {
        Self {
            verify,
            slot,
            limit,
        }
    }

    /// Seconds that the lock took.
    #[must_use]
    pub fn waited(&self) -> f64 {
        self.slot.as_ref().map_or(0.0, |slot| slot.waited)
    }

    /// Whether the same grant is still open.
    pub fn check(&self) -> Result<()> {
        cancel::check()?;
        (self.verify)().map_err(|error| {
            if error.execution_state.is_none() {
                error.state("not_started")
            } else {
                error
            }
        })
    }

    /// Before an action. A `wait` sends nothing and is not counted.
    pub fn before(&self, action: &str) -> Result<()> {
        cancel::check()?;
        if action == "wait" {
            return Ok(());
        }
        self.check()?;
        self.slot
            .as_ref()
            .map_or(Ok(()), |slot| slot.pace(self.limit))
    }
}
