//! What is off limits whoever asks: the target and not the caller. The safety
//! gate says whether someone may act at all (docs/dev/desktop-rules.md, §4).
//!
//! `force` opens none of these: a flag that did would be the first thing an
//! agent tries after a refusal.

use serde_json::Value as Json;

use super::errors::{Category, Code, Error, Result};
use crate::value::quoted;

/// GTK, Firefox and Chromium all give a password field this accessibility
/// role; there is no state for it (measured).
const PASSWORD_ROLE: &str = "password text";

/// No text goes into a password field.
pub fn check_text_target(role: &str, name: &str) -> Result<()> {
    if role.trim().to_lowercase() != PASSWORD_ROLE {
        return Ok(());
    }
    let name = name.trim();
    let place = if name.is_empty() {
        String::new()
    } else {
        format!(" ({name})")
    };
    Err(Error::new(
        Code::PasswordField,
        Category::Safety,
        format!(
            "This is a password field{place}; nothing will be typed into it. The rule is \
             independent of the desktop grant and `force` does not lift it. The user or a password \
             manager must enter the password; ask the user first if needed."
        ),
    )
    .action(
        "Ask the user to fill this field themselves, or use their password manager. Do not retry \
         with force.",
    )
    .backend("desktop.accessibility"))
}

/// Actions that count as a click when the same target is clicked again and
/// again. A `wait` between them does not end the row: click, wait, click is
/// just what an agent in a loop does.
pub const CLICKS: [&str; 6] = [
    "click",
    "double_click",
    "triple_click",
    "right_click",
    "middle_click",
    "ui_click",
];

/// The same for two clicks on the same target. The same x and y in another
/// screenshot are another point.
#[must_use]
pub fn click_target(action: &str, args: &Json) -> String {
    if action == "ui_click" {
        return format!("ui {}", args["id"]);
    }
    let parts = ["button", "x", "y", "monitor", "shot"].map(|key| args[key].to_string());
    format!("pt {action} {}", parts.join(" "))
}

/// The keys of a combination, sorted, each by one name: the native helper
/// takes these spellings for the same key.
fn chord(keys: &str) -> Vec<String> {
    let names = keys.split('+').map(|key| key.trim().to_lowercase());
    let names = names
        .filter(|key| !key.is_empty())
        .map(|key| match key.as_str() {
            "control" => "ctrl".into(),
            "meta" | "win" | "cmd" => "super".into(),
            "rightshift" | "rshift" | "shift_r" | "right_shift" => "shift".into(),
            _ => key,
        });
    let mut names: Vec<String> = names.collect();
    names.sort();
    names.dedup();
    names
}

/// Whether these keys close a window or quit an application. Only what the
/// caller sends is looked at: the name of a close button is in the desktop's
/// language, and a button that closes a tip would be caught too.
#[must_use]
pub fn is_close_combo(keys: &str) -> bool {
    const CLOSE: [&[&str]; 5] = [
        &["alt", "f4"],
        &["ctrl", "q"],
        &["ctrl", "w"],
        &["ctrl", "q", "shift"],
        &["q", "super"],
    ];
    CLOSE.iter().any(|combo| chord(keys) == *combo)
}

/// Keys that close something are only sent when the caller says so. Not with
/// `force`: that one skips the activity check.
pub fn check_key_combo(keys: &str, confirm_close: bool) -> Result<()> {
    if confirm_close || !is_close_combo(keys) {
        return Ok(());
    }
    Err(Error::new(
        Code::ConfirmationRequired,
        Category::Safety,
        format!(
            "{} closes a window or quits the application; unsaved work would be gone without \
             anyone being asked. If that is really what you want, repeat the call with \
             `confirm_close`. If you do not mean to close anything, pick another shortcut.",
            quoted(keys)
        ),
    )
    .action(
        "Repeat the call with confirm_close set, but only if closing is actually intended; \
         otherwise ask the user first.",
    )
    .backend("desktop.input"))
}
