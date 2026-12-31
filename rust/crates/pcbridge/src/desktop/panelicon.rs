//! Whether pcbridge's icon is always in GNOME's panel or only while a grant is
//! open. The setting is the extension's own; an open grant is shown either way,
//! which the extension sees to.

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use super::session::busctl;
use crate::{command, paths};

const SCHEMA: &str = "org.gnome.shell.extensions.pcbridge-gorunur";
const KEY: &str = "indicator-mode";
pub const MODES: [&str; 2] = ["always", "when-granted"];
/// Where the extension answers.
const EXTENSION: &str = "io.github.eymistaken.Pcbridge.WindowFocus";

/// The compiled schema of the installed extension, the user's copy first, as
/// GNOME Shell does it.
fn schema_folder() -> Option<PathBuf> {
    let own = env::var_os("XDG_DATA_HOME").filter(|path| !path.is_empty());
    let own = own.map_or_else(|| paths::home().join(".local/share"), PathBuf::from);
    let place = "gnome-shell/extensions/pcbridge-gorunur@eymistaken.local/schemas";
    let mut folders = [own, "/usr/share".into()]
        .into_iter()
        .map(|folder| folder.join(place));
    folders.find(|folder| folder.join("gschemas.compiled").is_file())
}

fn gsettings(args: &[&str]) -> Result<String, String> {
    let schema = schema_folder().ok_or(
        "pcbridge's GNOME extension is not installed, or its settings schema is not compiled. Run \
         `pcbridge setup`.",
    )?;
    let mut command = Command::new("gsettings");
    // The message below is looked for in English.
    command
        .arg("--schemadir")
        .arg(schema)
        .args(args)
        .env("LC_ALL", "C");
    let done =
        command::run(&mut command, Duration::from_secs(5)).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "`gsettings` was not found (it comes with GLib).",
            _ => "`gsettings` did not answer within 5 s.",
        })?;
    if done.ok() {
        return Ok(done.out().trim().into());
    }
    let said = done.err() + &done.out();
    if said.contains("No such key") {
        return Err(
            "The installed extension predates this setting. Update pcbridge (`pcbridge \
                    setup` installs the current extension), then log in again."
                .into(),
        );
    }
    Err(format!(
        "gsettings failed: {}",
        said.trim().chars().take(200).collect::<String>()
    ))
}

pub fn mode() -> Result<String, String> {
    let mode = gsettings(&["get", SCHEMA, KEY])?;
    Ok(mode.trim_matches(['\'', '"']).into())
}

pub fn set_mode(mode: &str) -> Result<(), String> {
    if !MODES.contains(&mode) {
        return Err(format!("unknown mode '{mode}'"));
    }
    gsettings(&["set", SCHEMA, KEY, mode]).map(drop)
}

/// The version of the extension that this session loaded. New files count from
/// the next login on.
#[must_use]
pub fn running_version() -> Option<String> {
    let path = "/io/github/eymistaken/Pcbridge/WindowFocus";
    let answer = busctl(&["get-property", EXTENSION, path, EXTENSION, "Version"])?;
    answer.as_str().map(String::from)
}

/// Whether that version reads the setting: 2.2 is the first.
#[must_use]
pub fn is_supported(version: Option<&str>) -> bool {
    let mut parts = version
        .unwrap_or_default()
        .split('.')
        .map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (2, 2),
        _ => false,
    }
}
