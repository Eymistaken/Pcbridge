//! What the desktop runtime needs from the parts below it. There is one of
//! each; the tests put their own in its place.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value as Json;

use super::capability::Capabilities;
use super::capture::{Region, Shot};
use super::errors::Result;
use super::lease::Token;
use super::monitors::Monitor;
use super::tree::{Dump, Window};
use crate::native::{Client, Reply};

/// Who may act: `safety::Gate`.
pub trait Grants: Send + Sync {
    fn is_enabled(&self) -> bool;
    fn needs_frame(&self) -> bool;
    fn check(&self, write: bool, force: bool) -> Result<Token>;
    fn verify(&self, token: Option<&Token>) -> Result<()>;
    fn check_resources(&self, token: &Token) -> Result<()>;
    /// The grant this call was let in with.
    fn admitted(&self) -> Option<Token>;
    fn current_token(&self) -> Option<Token>;
    fn touch(&self, token: Option<&Token>) -> bool;
    fn unlock(&self, minutes: Option<i64>, reason: &str, by: &str) -> Result<(String, Token)>;
    fn grant_info(&self, token: &Token) -> Result<Json>;
    fn lock(&self) -> String;
    fn revoke_epoch(&self) -> u64;
    fn remaining_seconds(&self) -> u64;
    fn hard_remaining_seconds(&self) -> u64;
    fn status_line(&self) -> String;
    fn audit(&self, event: &str, fields: Json);
    fn close(&self) -> Result<()>;
    fn state_dir(&self) -> Option<PathBuf>;

    fn is_unlocked(&self) -> bool {
        self.remaining_seconds() > 0
    }

    /// The grant a request belongs to: the one of this call before a newer one.
    fn token(&self) -> Option<Token> {
        self.admitted().or_else(|| self.current_token())
    }
}

/// One process of the native helper.
pub trait Helper: Send + Sync {
    fn request(
        &self,
        method: &str,
        params: Json,
        binary: Vec<u8>,
        timeout: Duration,
    ) -> Result<Reply>;
    /// Starts it, so that its features are known.
    fn start(&self) -> Result<()>;
    /// Whether it says that it has this feature; none before it started.
    fn has(&self, feature: &str) -> Option<bool>;
    fn is_running(&self) -> bool;
    fn close(&self);
}

impl Helper for Client {
    fn request(
        &self,
        method: &str,
        params: Json,
        binary: Vec<u8>,
        timeout: Duration,
    ) -> Result<Reply> {
        self.request_with(method, params, binary, timeout)
    }
    fn start(&self) -> Result<()> {
        Self::start(self).map(drop)
    }
    fn has(&self, feature: &str) -> Option<bool> {
        Some(self.handshake()?.features.contains(feature))
    }
    fn is_running(&self) -> bool {
        Self::is_running(self)
    }
    fn close(&self) {
        Self::close(self);
    }
}

/// How a picture is asked for.
#[derive(Clone, Debug)]
pub struct Wanted<'a> {
    /// `all`, a monitor, or `window`.
    pub what: &'a str,
    pub folder: &'a Path,
    /// 0 is the full resolution.
    pub long_edge: u32,
    pub pointer: bool,
    /// Where the record goes besides `folder`.
    pub copies: &'a [PathBuf],
    /// Other places that must not know the new id yet.
    pub reserved: &'a [PathBuf],
    pub region: Option<Region>,
}

/// Where a coordinate is meant: in a monitor, in a picture, or on the canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place<'a> {
    pub monitor: Option<&'a str>,
    pub shot: Option<&'a str>,
    /// Where the records of the pictures are.
    pub folders: &'a [PathBuf],
}

pub trait Capture: Send + Sync {
    fn token(&self) -> Json;
    fn probe(&self) -> Capabilities;
    /// Opens the screen share: what the helper said about it.
    fn start(&self, pointer: Option<bool>) -> Result<Json>;
    fn close(&self) -> Result<()>;
    fn is_open(&self) -> bool;
    fn available(&self) -> std::result::Result<(), String>;
    fn backend(&self) -> String;
    fn capture(&self, wanted: &Wanted) -> Result<Vec<Shot>>;
    fn monitors(&self) -> Result<Vec<Monitor>>;
    fn to_global(&self, at: (i32, i32), place: Place, guard_age: f64) -> Result<(i32, i32)>;
    fn region(&self, area: [i32; 4], place: Place) -> Result<Region>;
    fn load_shot(&self, id: &str, folders: &[PathBuf]) -> Result<Shot>;
    /// Keeps the screen history open; `wait` for the answer.
    fn keep_history(&self, wait: bool);
    /// `record_start`, `buffer_index`, ...: what the helper answered.
    fn recording(&self, what: Recording) -> Result<(Json, Vec<u8>)>;
}

/// The questions about recordings and the screen history.
#[derive(Clone, Debug)]
pub enum Recording {
    Start(Json),
    Status,
    Stop,
    Frame(String, u64),
    History,
    Index { after: u64, limit: u64 },
    HistoryFrame(u64),
    Clip { seconds: u64, space: Json },
}

pub trait Input: Send + Sync {
    fn token(&self) -> Json;
    fn probe(&self) -> Capabilities;
    fn available(&self) -> std::result::Result<(), String>;
    /// Makes the devices, all with one wait: how long that took.
    fn ensure(&self, keyboard: bool, pointer: bool, relative: bool) -> Result<f64>;
    fn position(&self) -> Result<Option<(i32, i32)>>;
    fn move_to(&self, x: i32, y: i32, smooth: Option<bool>) -> Result<(i32, i32)>;
    fn move_by(&self, dx: i32, dy: i32) -> Result<(i32, i32)>;
    fn click(&self, button: &str, count: u32, hold_ms: Option<i64>) -> Result<()>;
    fn drag(&self, from: (i32, i32), to: (i32, i32), button: &str) -> Result<()>;
    fn scroll(&self, amount: i32, horizontal: bool) -> Result<()>;
    fn button(&self, button: &str, down: bool) -> Result<()>;
    fn key(&self, combo: &str) -> Result<()>;
    fn hold_key(&self, combo: &str, down: bool) -> Result<()>;
    fn type_text(&self, text: &str, raw: bool, restore: bool) -> Result<String>;
    fn held(&self) -> Result<Vec<String>>;
    fn release_all(&self) -> Result<Vec<String>>;
    /// What the helper let go of by itself since the last time.
    fn auto_released(&self) -> Result<Vec<String>>;
    fn close(&self) -> Result<()>;
}

/// What is open and which window has the focus.
pub trait Windows: Send + Sync {
    fn token(&self) -> Json;
    fn available(&self) -> std::result::Result<(), String>;
    /// The application and the title.
    fn focused(&self) -> Result<(String, String)>;
    /// A name for the focused window that no other one has, where there is one.
    fn focused_identity(&self) -> Option<Result<String>> {
        None
    }
    fn list(&self) -> Result<Vec<Window>>;
    fn describe(&self, windows: &[Window]) -> String;
}

pub trait Tree: Windows {
    fn probe(&self) -> Capabilities;
    fn dump(&self, target: &str, interactive_only: bool, max_nodes: u32) -> Result<Dump>;
    fn click(&self, node: &str, action: &str) -> Result<Json>;
    fn set_text(&self, node: &str, text: &str) -> Result<Json>;
    fn close(&self) -> Result<()>;
}

pub type SharedGrants = Arc<dyn Grants>;
