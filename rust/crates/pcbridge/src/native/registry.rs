//! Which helpers run, so that `lock` and `doctor` can find one whose owner
//! hangs. Each is named with its start time: a number that is used again is
//! never taken for it.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::jobs::now;
use crate::oscompat::{self, process_is_mine, process_start_ticks};
use crate::text::hex;

const MAX_BYTES: u64 = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub pid: i32,
    pub process_start_id: String,
    pub instance_id: String,
    pub path: PathBuf,
}

impl Entry {
    /// Whether that very process still runs.
    #[must_use]
    pub fn is_running(&self) -> bool {
        process_is_mine(self.pid)
            && process_start_ticks(self.pid).is_ok_and(|t| t.to_string() == self.process_start_id)
    }

    /// Signals that very process and no other: the handle is taken first and
    /// what it leads to is looked at then.
    #[must_use]
    pub fn end(&self, force: bool) -> bool {
        let signal = if force { Signal::KILL } else { Signal::TERM };
        let handle = Pid::from_raw(self.pid).map(|pid| pidfd_open(pid, PidfdFlags::empty()));
        match handle {
            Some(Ok(handle)) => self.is_running() && pidfd_send_signal(handle, signal).is_ok(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Registry {
    pub folder: PathBuf,
}

impl Registry {
    #[must_use]
    pub fn new(runtime: &Path) -> Self {
        Self {
            folder: runtime.join("pcbridge/native"),
        }
    }

    fn make_folder(&self) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        self.folder
            .ancestors()
            .take(2)
            .try_for_each(oscompat::restrict)
    }

    pub fn register(&self, pid: i32, instance: &str) -> io::Result<Entry> {
        self.make_folder()?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let entry = Entry {
            pid,
            process_start_id: process_start_ticks(pid)?.to_string(),
            instance_id: instance.into(),
            path: self
                .folder
                .join(format!("native-{pid}-{}.json", hex(&random))),
        };
        let record = json!({
            "pid": pid,
            "process_start_id": entry.process_start_id,
            "instance_id": instance,
            "registered_at": now(),
        });
        oscompat::write_private(&entry.path, &record.to_string())?;
        oscompat::sync_directory(&self.folder)?;
        Ok(entry)
    }

    fn files(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        files.retain(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("native-") && name.ends_with(".json")
        });
        files.sort();
        files
    }

    #[must_use]
    pub fn entries(&self) -> Vec<Entry> {
        self.files().iter().filter_map(|path| read(path)).collect()
    }

    pub fn unregister(&self, entry: &Entry) {
        if read(&entry.path).as_ref() == Some(entry) {
            let _ = fs::remove_file(&entry.path);
        }
    }

    /// Takes out what no longer runs; how many that were.
    pub fn prune(&self) -> usize {
        let files = self.files();
        let gone = files
            .iter()
            .filter(|path| !read(path).is_some_and(|entry| entry.is_running()));
        gone.filter(|path| fs::remove_file(path).is_ok()).count()
    }
}

fn read(path: &Path) -> Option<Entry> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    let file: File = options.open(path).ok()?;
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > MAX_BYTES {
        return None;
    }
    let value: Json = serde_json::from_slice(&raw).ok()?;
    let text = |key: &str| {
        value[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(String::from)
    };
    Some(Entry {
        pid: value["pid"]
            .as_i64()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 0)?,
        process_start_id: text("process_start_id")?,
        instance_id: text("instance_id")?,
        path: path.into(),
    })
}
