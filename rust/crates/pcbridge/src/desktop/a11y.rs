//! KDE Plasma: Qt programs can be read only while `org.a11y.Status.IsEnabled`
//! is true (measured), so it goes on for a grant and off again after it.
//!
//! It is the user's setting and stays set. When it was off, a marker in the
//! state directory says that pcbridge turned it on; whoever ends the grant, or
//! the next one after a crash, turns it back. A user who had it on keeps it.

use std::fs;
use std::path::{Path, PathBuf};

use super::session::{Kind, busctl, kind};

const STATUS: [&str; 4] = [
    "org.a11y.Bus",
    "/org/a11y/bus",
    "org.a11y.Status",
    "IsEnabled",
];

fn marker(state: &Path) -> PathBuf {
    state.join("a11y-enabled-by-pcbridge")
}

#[must_use]
pub fn is_enabled() -> Option<bool> {
    busctl(&[&["get-property"], &STATUS[..]].concat())?.as_bool()
}

fn set(on: bool) -> bool {
    let value = if on { "true" } else { "false" };
    busctl(&[&["set-property"], &STATUS[..], &["b", value]].concat()).is_some()
}

/// Turns it on; what the user should know about it, or nothing.
#[must_use]
pub fn enable_for_grant(state: &Path) -> &'static str {
    if kind() != Kind::Kde || is_enabled() == Some(true) {
        return "";
    }
    if is_enabled().is_none() || !set(true) {
        return "⚠️ Qt accessibility could not be turned on; ui_dump and ui_click may not see KDE \
                applications.";
    }
    let marker = marker(state);
    if let Err(error) = fs::create_dir_all(state).and_then(|()| fs::write(marker, "false\n")) {
        log::warn!("a11y marker not written: {error}");
    }
    "♿ Qt accessibility is on for this grant (KDE applications need it for ui_dump and ui_click); \
     it goes back off when the grant ends."
}

/// Undoes it when pcbridge did it.
pub fn restore(state: &Path) -> bool {
    let marker = marker(state);
    let restored = marker.exists() && set(false);
    if restored {
        let _ = fs::remove_file(marker);
    }
    restored
}
