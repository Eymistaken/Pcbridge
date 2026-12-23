//! The desktop grant on disk, shared by every pcbridge process, the native
//! helper and the GNOME extension.
//!
//! Each change reads, checks and writes under one file lock, and the file is
//! replaced in one step. A revoke counts `revoke_epoch` up, so whoever was let
//! in before it can see that the grant is no longer the same.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};

use crate::jobs::now;
use crate::oscompat;
use crate::text::hex;

pub const SCHEMA_VERSION: u64 = 1;
pub const STATE_FILE: &str = "desktop_unlock.json";
pub const LOCK_FILE: &str = "desktop_unlock.lock";
const MAX_BYTES: u64 = 64 * 1024;

/// Which grant an operation was let in with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub grant_id: String,
    pub revoke_epoch: u64,
}

/// The grant as the file has it. What is damaged counts as "no grant".
#[derive(Clone, Debug, Default, Serialize)]
pub struct Lease {
    pub raw: Map<String, Json>,
    pub schema_version: u64,
    pub grant_id: String,
    pub revoke_epoch: u64,
    /// Seconds since 1970: it slides with each action.
    pub until: f64,
    /// It never slides beyond this.
    pub hard_until: f64,
}

fn number(raw: &Map<String, Json>, key: &str) -> f64 {
    let value = raw.get(key);
    let number = value.and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
    number.filter(|number| number.is_finite()).unwrap_or(0.0)
}

impl From<Map<String, Json>> for Lease {
    fn from(raw: Map<String, Json>) -> Self {
        Self {
            schema_version: number(&raw, "schema_version") as u64,
            grant_id: raw
                .get("grant_id")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .into(),
            revoke_epoch: number(&raw, "revoke_epoch") as u64,
            until: number(&raw, "until"),
            hard_until: number(&raw, "hard_until"),
            raw,
        }
    }
}

impl Lease {
    #[must_use]
    pub fn is_active(&self, now: f64) -> bool {
        self.until > now && (self.schema_version != SCHEMA_VERSION || self.hard_until > now)
    }

    /// Whether the native helper takes it, too.
    #[must_use]
    pub fn is_native_eligible(&self, now: f64) -> bool {
        self.schema_version == SCHEMA_VERSION
            && !self.grant_id.is_empty()
            && self.hard_until > now
            && self.is_active(now)
    }

    #[must_use]
    pub fn identity(&self) -> Token {
        Token {
            grant_id: self.grant_id.clone(),
            revoke_epoch: self.revoke_epoch,
        }
    }

    #[must_use]
    pub fn token(&self, now: f64) -> Option<Token> {
        self.is_active(now).then(|| self.identity())
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    pub folder: PathBuf,
}

impl Store {
    #[must_use]
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    #[must_use]
    pub fn state_file(&self) -> PathBuf {
        self.folder.join(STATE_FILE)
    }

    /// Held until the result is dropped.
    fn lock(&self, exclusive: bool) -> io::Result<File> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        oscompat::restrict(&self.folder)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).mode(0o600);
        let file = options
            .custom_flags(no_follow())
            .open(self.folder.join(LOCK_FILE))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        oscompat::lock(&file, exclusive, true)?;
        Ok(file)
    }

    fn read_locked(&self) -> Lease {
        let mut options = OpenOptions::new();
        let file = options
            .read(true)
            .custom_flags(no_follow())
            .open(self.state_file());
        let mut raw = Vec::new();
        let read = file.and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut raw));
        if read.is_err() || raw.len() as u64 > MAX_BYTES {
            return Lease::default();
        }
        serde_json::from_slice::<Map<String, Json>>(&raw)
            .unwrap_or_default()
            .into()
    }

    fn write_locked(&self, data: &Map<String, Json>) -> io::Result<()> {
        let text = serde_json::to_vec(data)?;
        if text.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("desktop lease state exceeds 64 KiB"));
        }
        let state = self.state_file();
        let (mut file, new) = crate::files::temporary(&state, ".tmp")?;
        let written = file.write_all(&text).and_then(|()| file.sync_all());
        let written = written.and_then(|()| fs::rename(&new, &state));
        if written.is_err() {
            let _ = fs::remove_file(&new);
        }
        written.and_then(|()| oscompat::sync_directory(&self.folder))
    }

    /// The grant now. An unreadable place is "no grant".
    #[must_use]
    pub fn read(&self) -> Lease {
        match self.lock(false) {
            Ok(_held) => self.read_locked(),
            Err(error) => {
                log::warn!("could not read the desktop grant: {error}");
                Lease::default()
            }
        }
    }

    pub fn replace(&self, data: &Map<String, Json>) -> io::Result<()> {
        let _held = self.lock(true)?;
        self.write_locked(data)
    }

    pub fn grant(&self, until: f64, reason: &str, by: &str) -> io::Result<Lease> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(io::Error::other)?;
        let _held = self.lock(true)?;
        let data = json!({
            "schema_version": SCHEMA_VERSION,
            "grant_id": hex(&id),
            "revoke_epoch": self.read_locked().revoke_epoch,
            "until": until,
            "hard_until": until,
            "reason": reason,
            "granted": now(),
            "granted_by": by,
        });
        let Json::Object(data) = data else {
            return Err(io::Error::other("no grant was made"));
        };
        self.write_locked(&data)?;
        Ok(data.into())
    }

    /// Ends the grant; the seconds it still had.
    pub fn revoke(&self) -> io::Result<(Lease, u64)> {
        let _held = self.lock(true)?;
        self.revoke_locked(&self.read_locked())
    }

    fn revoke_locked(&self, current: &Lease) -> io::Result<(Lease, u64)> {
        let now = now();
        let mut data = current.raw.clone();
        data.entry("grant_id")
            .or_insert_with(|| current.grant_id.clone().into());
        data.entry("reason").or_insert_with(|| "".into());
        data.entry("granted").or_insert_with(|| 0.0.into());
        data.entry("granted_by").or_insert_with(|| "".into());
        data.insert("schema_version".into(), SCHEMA_VERSION.into());
        data.insert("revoke_epoch".into(), (current.revoke_epoch + 1).into());
        data.insert("until".into(), 0.0.into());
        data.insert("hard_until".into(), 0.0.into());
        self.write_locked(&data)?;
        let left = if current.is_active(now) {
            (current.until - now) as u64
        } else {
            0
        };
        Ok((data.into(), left))
    }

    /// Ends this grant and never one that has replaced it.
    pub fn revoke_if(&self, token: &Token) -> io::Result<bool> {
        let _held = self.lock(true)?;
        let current = self.read_locked();
        let ours = current.schema_version == SCHEMA_VERSION
            && !token.grant_id.is_empty()
            && current.identity() == *token;
        if ours {
            self.revoke_locked(&current)?;
        }
        Ok(ours)
    }

    /// Whether this grant is still open; its end moves to `idle_seconds` from
    /// now, never beyond the hard one. 0 seconds moves nothing.
    pub fn touch(&self, token: &Token, idle_seconds: i64) -> io::Result<bool> {
        let _held = self.lock(true)?;
        let (current, now) = (self.read_locked(), now());
        if !current.is_active(now) || current.identity() != *token {
            return Ok(false);
        }
        // A file without `hard_until` is from an old version: its end stays.
        if idle_seconds <= 0 || current.hard_until <= 0.0 {
            return Ok(true);
        }
        if current.hard_until <= now {
            return Ok(false);
        }
        let until = current.hard_until.min(now + idle_seconds as f64);
        if (until - current.until).abs() >= 1.0 {
            let mut data = current.raw;
            data.insert("until".into(), until.into());
            self.write_locked(&data)?;
        }
        Ok(true)
    }
}

/// A link in the place of the file is not followed.
fn no_follow() -> i32 {
    rustix::fs::OFlags::NOFOLLOW.bits() as i32
}
