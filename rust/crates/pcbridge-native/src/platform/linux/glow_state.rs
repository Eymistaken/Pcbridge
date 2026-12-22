//! Fresh, process- and grant-bound evidence from the native frame owner.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::SystemTime;

use pcbridge_core::display::{Monitor, topology_id};
use pcbridge_core::{DesktopLease, LEASE_LOCK_FILE, LEASE_STATE_FILE, LeaseToken};
use serde::{Deserialize, Serialize};

use super::idle::{unix_ms, writer_start_ticks};

pub const STATE_FILE: &str = "glow.json";
pub const MAX_AGE_MS: u64 = 1000;
const MAX_RECORD_BYTES: u64 = 8192;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FrameRecord {
    pub version: u32,
    pub ready: bool,
    pub pid: u32,
    pub writer_start_ticks: u64,
    pub owner_pid: u32,
    pub owner_start_ticks: u64,
    pub grant_id: String,
    pub revoke_epoch: u64,
    pub wayland_display: String,
    pub hyprland_instance: String,
    /// The X display of an X11 frame (Cinnamon, Xfce); empty on Wayland.
    #[serde(default)]
    pub x11_display: String,
    pub topology_id: String,
    pub outputs: Vec<String>,
    pub strip_count: u32,
    pub presented_unix_ms: u64,
}

/// The display session a frame record belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FrameSession {
    /// Hyprland: its Wayland socket and instance signature.
    Wayland { display: String, signature: String },
    /// KDE Plasma: its Wayland socket. The frame there only shows the grant;
    /// nothing is refused when it is missing.
    Plasma { display: String },
    /// Cinnamon or Xfce: the X display.
    X11 { display: String },
}

impl FrameSession {
    /// This process's session, from the environment the daemon passed.
    #[must_use]
    pub fn current() -> Option<Self> {
        let kind = super::desktop::DesktopKind::detect();
        if kind.is_x11() {
            let display = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty())?;
            Some(Self::X11 { display })
        } else if kind == super::desktop::DesktopKind::Kde {
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            (!display.is_empty()).then_some(Self::Plasma { display })
        } else {
            Some(Self::Wayland {
                display: std::env::var("WAYLAND_DISPLAY").ok()?,
                signature: std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?,
            })
        }
    }

    /// The environment entries a frame writer for this session must carry.
    fn environment(&self) -> Vec<String> {
        match self {
            Self::Wayland { display, signature } => vec![
                format!("WAYLAND_DISPLAY={display}"),
                format!("HYPRLAND_INSTANCE_SIGNATURE={signature}"),
            ],
            Self::Plasma { display } => vec![format!("WAYLAND_DISPLAY={display}")],
            Self::X11 { display } => vec![format!("DISPLAY={display}")],
        }
    }
}

impl FrameRecord {
    /// The Hyprland form of `matches_session`.
    #[must_use]
    pub fn matches(&self, token: &LeaseToken, display: &str, signature: &str, now: u64) -> bool {
        self.matches_session(
            token,
            &FrameSession::Wayland {
                display: display.to_owned(),
                signature: signature.to_owned(),
            },
            now,
        )
    }

    #[must_use]
    pub fn matches_session(&self, token: &LeaseToken, session: &FrameSession, now: u64) -> bool {
        let session_matches = match session {
            FrameSession::Wayland { display, signature } => {
                !display.is_empty()
                    && self.wayland_display == *display
                    && !signature.is_empty()
                    && self.hyprland_instance == *signature
                    && self.x11_display.is_empty()
            }
            FrameSession::Plasma { display } => {
                !display.is_empty()
                    && self.wayland_display == *display
                    && self.hyprland_instance.is_empty()
                    && self.x11_display.is_empty()
            }
            FrameSession::X11 { display } => {
                !display.is_empty()
                    && self.x11_display == *display
                    && self.wayland_display.is_empty()
                    && self.hyprland_instance.is_empty()
            }
        };
        self.version == 2
            && self.ready
            && self.pid > 0
            && self.writer_start_ticks > 0
            && self.owner_pid > 0
            && self.owner_start_ticks > 0
            && self.grant_id == token.grant_id()
            && self.revoke_epoch == token.revoke_epoch()
            && session_matches
            && self.topology_id.starts_with("v1|")
            && self.topology_id.len() <= 2048
            && self.strip_count >= 4
            && self.strip_count <= 64
            && self.strip_count.is_multiple_of(4)
            && self.outputs.len() * 4 == self.strip_count as usize
            && self.outputs.iter().enumerate().all(|(index, name)| {
                !name.is_empty() && name.len() <= 256 && !self.outputs[..index].contains(name)
            })
            && self.presented_unix_ms <= now
            && now - self.presented_unix_ms <= MAX_AGE_MS
    }

    #[must_use]
    pub fn covers_outputs(&self, monitors: &[Monitor]) -> bool {
        self.topology_id == topology_id(monitors)
            && self
                .outputs
                .iter()
                .eq(monitors.iter().map(|monitor| &monitor.connector))
            && self.strip_count as usize == monitors.len() * 4
    }

    pub fn write(&self, directory: &Path) -> std::io::Result<()> {
        // Serialize with Python LeaseStore's flock, then check identity under
        // that lock. Replacement/revoke can never be clobbered by an old
        // observer's delayed final write.
        let path = directory.join(LEASE_LOCK_FILE);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        let info = path.symlink_metadata()?;
        let opened = lock.metadata()?;
        let uid = std::fs::metadata("/proc/self")?.uid();
        if !info.is_file()
            || info.uid() != uid
            || info.mode() & 0o077 != 0
            || opened.dev() != info.dev()
            || opened.ino() != info.ino()
        {
            return Err(std::io::Error::other("Invalid lease lock file"));
        }
        lock.lock()?;
        let expected = LeaseToken::new(&self.grant_id, self.revoke_epoch);
        if !DesktopLease::read(&directory.join(LEASE_STATE_FILE))
            .is_ok_and(|lease| lease.has_identity(&expected))
        {
            return Ok(());
        }
        let temporary = directory.join(format!(
            ".glow-{}-{}.tmp",
            self.pid, self.writer_start_ticks
        ));
        let mut created = false;
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            created = true;
            file.write_all(&serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
            file.sync_all()?;
            std::fs::rename(&temporary, directory.join(STATE_FILE))
        })();
        if result.is_err() && created {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
}

fn writer_matches_binary(
    pid: u32,
    directory: &Path,
    token: &LeaseToken,
    session: &FrameSession,
) -> bool {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    let arguments: Vec<_> = raw.split(|byte| *byte == 0).collect();
    let epoch = token.revoke_epoch().to_string();
    if arguments.get(1).copied() != Some(b"glow-watch".as_slice())
        || arguments.get(2).copied() != Some(directory.as_os_str().as_encoded_bytes())
        || arguments.get(3).copied() != Some(token.grant_id().as_bytes())
        || arguments.get(4).copied() != Some(epoch.as_bytes())
    {
        return false;
    }
    let environment = || -> Option<bool> {
        let file = File::open(format!("/proc/{pid}/environ")).ok()?;
        let mut raw = Vec::new();
        file.take(65537).read_to_end(&mut raw).ok()?;
        if raw.len() > 65536 {
            return None;
        }
        let entries: Vec<_> = raw.split(|byte| *byte == 0).collect();
        Some(
            session
                .environment()
                .iter()
                .all(|entry| entries.contains(&entry.as_bytes())),
        )
    };
    if environment() != Some(true) {
        return false;
    }
    let same = || -> Option<bool> {
        let actual = std::fs::metadata(format!("/proc/{pid}/exe")).ok()?;
        let expected = std::env::current_exe().ok()?.metadata().ok()?;
        Some(
            actual.dev() == expected.dev()
                && actual.ino() == expected.ino()
                && actual.uid() == expected.uid(),
        )
    };
    same() == Some(true)
}

pub(crate) fn parent_pid(pid: u32) -> Option<u32> {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()?
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// A current monitor query must agree with the outputs actually presented.
/// The trusted record is read afterward so an IPC delay cannot age its proof
/// past the freshness limit while a protected operation is being admitted.
#[must_use]
pub fn read_on_current_outputs(
    directory: &Path,
    token: &LeaseToken,
    socket: Option<&Path>,
) -> Option<FrameRecord> {
    let state = match socket {
        Some(socket) => {
            let data = super::hyprland::query(socket, super::hyprland::ReadQuery::Monitors).ok()?;
            super::display::hyprland_state(&data).ok()?
        }
        // X11: a fresh RandR read on its own connection.
        None => super::x11::X11::connect().ok()?.display_state().ok()?,
    };
    let monitors = pcbridge_core::display::resolve(&state).ok()?;
    let record = read(directory, token)?;
    record.covers_outputs(&monitors).then_some(record)
}

/// Metadata is also checked on the opened file. An absent, foreign, stale,
/// dead, or replaced writer must never enable invisible desktop control.
#[must_use]
pub fn read(directory: &Path, token: &LeaseToken) -> Option<FrameRecord> {
    let path = directory.join(STATE_FILE);
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let info = path.symlink_metadata().ok()?;
    if !info.is_file()
        || info.uid() != uid
        || info.mode() & 0o077 != 0
        || info.len() > MAX_RECORD_BYTES
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    if opened.dev() != info.dev() || opened.ino() != info.ino() {
        return None;
    }
    let mut raw = Vec::new();
    file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    let record: FrameRecord = serde_json::from_slice(&raw).ok()?;
    let session = FrameSession::current()?;
    if !record.matches_session(token, &session, unix_ms(SystemTime::now()))
        || writer_start_ticks(record.pid) != Some(record.writer_start_ticks)
        || writer_start_ticks(record.owner_pid) != Some(record.owner_start_ticks)
        || parent_pid(record.pid) != Some(record.owner_pid)
        || std::fs::metadata(format!("/proc/{}", record.pid))
            .ok()?
            .uid()
            != uid
        || std::fs::metadata(format!("/proc/{}", record.owner_pid))
            .ok()?
            .uid()
            != uid
        || !writer_matches_binary(record.pid, directory, token, &session)
    {
        return None;
    }
    Some(record)
}
