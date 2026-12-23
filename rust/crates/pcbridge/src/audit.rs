//! The one writer of the audit log (`<state_dir>/audit.log`).
//!
//! What is recorded is what was done, never the content: the command but not
//! its output, the path but not the file. At `[limits] audit_max_bytes` the
//! file becomes `audit.log.1` and a new one starts: it is a trail, not an
//! archive. Every part of pcbridge writes through here, so that holds for all.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value as Json};

use crate::config::Config;
use crate::json;

/// One line: the time, the event, then the fields that have a value.
#[must_use]
pub fn record(event: &str, fields: Json) -> String {
    let mut line = Map::new();
    let time = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    line.insert("ts".into(), time.into());
    line.insert("event".into(), event.into());
    if let Json::Object(fields) = fields {
        line.extend(fields.into_iter().filter(|(_, value)| !value.is_null()));
    }
    json::line(&line)
}

/// Appends a line, after moving a full log away. Auditing never breaks what it
/// records: a disk that takes no write is no error here.
pub fn write_line(path: &Path, line: &str, max_bytes: i64) {
    let full = fs::metadata(path).is_ok_and(|info| i128::from(info.len()) >= i128::from(max_bytes));
    if max_bytes > 0 && full {
        let mut name = path.as_os_str().to_owned();
        name.push(".1");
        let _ = fs::rename(path, name);
    }
    let mut options = OpenOptions::new();
    if let Ok(mut file) = options.append(true).create(true).mode(0o600).open(path) {
        // One write, so two processes cannot mix their lines.
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// Records `event` and returns the line.
pub fn append(cfg: &Config, event: &str, fields: Json) -> String {
    let line = record(event, fields);
    write_line(&cfg.audit_log(), &line, cfg.audit_max_bytes);
    line
}
