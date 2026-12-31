//! File privacy, file locks and process checks, in one place.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rustix::fs::FlockOperation;
use rustix::process::{Pid, Signal, getpgid, kill_process_group, test_kill_process};

use crate::paths::uid;

/// What went wrong, without Rust's "(os error 13)".
#[must_use]
pub fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    text.split_once(" (os error ")
        .map_or(text.clone(), |(reason, _)| reason.to_owned())
}

/// Lock an open file; `WouldBlock` when it is held and `wait` is false.
pub fn lock(file: &File, exclusive: bool, wait: bool) -> io::Result<()> {
    Ok(rustix::fs::flock(
        file,
        match (exclusive, wait) {
            (true, true) => FlockOperation::LockExclusive,
            (true, false) => FlockOperation::NonBlockingLockExclusive,
            (false, true) => FlockOperation::LockShared,
            (false, false) => FlockOperation::NonBlockingLockShared,
        },
    )?)
}

pub fn unlock(file: &File) -> io::Result<()> {
    Ok(rustix::fs::flock(file, FlockOperation::Unlock)?)
}

/// Mode 0700 for a directory, 0600 for a file.
pub fn restrict(path: &Path) -> io::Result<()> {
    let mode = if path.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// None when only the owner can read `path`, else what is wrong.
#[must_use]
pub fn private_problem(path: &Path) -> Option<String> {
    let mode = fs::metadata(path).ok()?.permissions().mode() & 0o7777;
    (mode & 0o077 != 0).then(|| format!("mode {mode:o}"))
}

/// Whether this user owns `path` itself, not what a link points to.
#[must_use]
pub fn is_mine(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|info| info.uid() == uid())
}

/// Write a private file whole: a reader sees the old one or the new one, and
/// a full disk leaves the old one.
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let new = path.with_file_name(name);
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    let mut file = options.open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    restrict(path)
}

/// Flush a directory entry change (a rename) to disk.
pub fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// The fields of /proc/PID/stat after the name, the state first.
fn stat_fields(pid: i32) -> io::Result<Vec<String>> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, fields) = raw
        .rsplit_once(") ")
        .ok_or_else(|| io::Error::other("invalid /proc process stat"))?;
    Ok(fields.split_whitespace().map(String::from).collect())
}

/// Whether the process runs. A zombie does not: it has exited and only waits
/// for its parent to reap it, which may never happen when it was reparented
/// to an init that does not reap (a container's PID 1).
#[must_use]
pub fn pid_alive(pid: i32) -> bool {
    // In this order: one that is reaped in between is gone for the second look.
    if stat_fields(pid).is_ok_and(|fields| matches!(fields[0].as_str(), "Z" | "X")) {
        return false;
    }
    let Some(pid) = Pid::from_raw(pid) else {
        return false;
    };
    match test_kill_process(pid) {
        Err(error) => error == rustix::io::Errno::PERM,
        Ok(()) => true,
    }
}

/// The process's start ticks, which differ when a PID is used again.
pub fn process_start_ticks(pid: i32) -> io::Result<u64> {
    stat_fields(pid)?
        .get(19)
        .and_then(|ticks| ticks.parse().ok())
        .ok_or_else(|| io::Error::other("process start identity is unavailable"))
}

/// When a process started, in seconds since 1970.
#[must_use]
pub fn process_started_at(pid: i32) -> Option<f64> {
    let ticks = process_start_ticks(pid).ok()? as f64;
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let boot = stat.lines().find_map(|line| line.strip_prefix("btime "))?;
    let rate = rustix::param::clock_ticks_per_second() as f64;
    Some(boot.trim().parse::<f64>().ok()? + ticks / rate)
}

#[must_use]
pub fn process_is_mine(pid: i32) -> bool {
    fs::metadata(format!("/proc/{pid}")).is_ok_and(|info| info.uid() == uid())
}

/// Signal the process group of `pid`: SIGTERM, or SIGKILL with `force`.
/// `own_group` says `pid` leads its group (it was started with a new session),
/// so its id is the group's even after it has exited.
pub fn end_group(pid: i32, force: bool, own_group: bool) -> io::Result<()> {
    let gone = || io::Error::from(io::ErrorKind::NotFound);
    let pid = Pid::from_raw(pid).ok_or_else(gone)?;
    let group = if own_group { pid } else { getpgid(Some(pid))? };
    let signal = if force { Signal::KILL } else { Signal::TERM };
    Ok(kill_process_group(group, signal)?)
}
