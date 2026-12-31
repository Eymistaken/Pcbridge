//! Text through the clipboard, so that the keyboard layout does not matter; or
//! as single keys, which does.

use super::errors::{Category, Code, Error, Result};
use crate::clock;

pub const TEXT: &str = "text/plain;charset=utf-8";

/// The one kind that is kept of what was in the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub mime: String,
    pub data: Vec<u8>,
}

pub trait Clipboard {
    fn save(&self) -> Result<Option<Saved>>;
    fn put(&self, text: &str) -> Result<()>;
    /// Without something saved it is emptied.
    fn restore(&self, saved: Option<&Saved>) -> Result<()>;
}

/// Presses one combination of keys.
pub type Press<'a> = &'a dyn Fn(&str) -> Result<()>;

/// Types `text`: what was done, for the caller.
pub fn type_text(
    text: &str,
    raw: bool,
    restore: bool,
    press: Press,
    clipboard: &dyn Clipboard,
) -> Result<String> {
    if text.is_empty() {
        return Ok("empty text, nothing done".into());
    }
    if raw {
        return press_all(text, press);
    }
    let saved = if restore { clipboard.save()? } else { None };
    clipboard.put(text)?;
    clock::sleep(0.15)?;
    press("ctrl+v")?;
    clock::sleep(0.25)?;
    let note = format!(
        "pasted {} characters through the clipboard",
        text.chars().count()
    );
    if !restore {
        return Ok(note);
    }
    // Somebody may have copied something meanwhile; that stays.
    let ours = |now: &Saved| {
        let kinds = [TEXT, "text/plain", "UTF8_STRING", "STRING", "TEXT"];
        kinds.contains(&now.mime.as_str()) && now.data == text.as_bytes()
    };
    if !clipboard.save()?.as_ref().is_some_and(ours) {
        return Ok(format!(
            "{note}; clipboard changed or unreadable; left as is"
        ));
    }
    clipboard.restore(saved.as_ref())?;
    let state = if saved.is_some() {
        "restored"
    } else {
        "cleared"
    };
    Ok(format!("{note}; clipboard {state}"))
}

/// The key of a sign on a US keyboard, and whether it needs shift.
fn key_of(sign: char) -> Option<(String, bool)> {
    const SIGNS: [(&str, char, char); 12] = [
        ("minus", '-', '_'),
        ("equal", '=', '+'),
        ("comma", ',', '<'),
        ("dot", '.', '>'),
        ("slash", '/', '?'),
        ("backslash", '\\', '|'),
        ("semicolon", ';', ':'),
        ("apostrophe", '\'', '"'),
        ("grave", '`', '~'),
        ("leftbrace", '[', '{'),
        ("rightbrace", ']', '}'),
        ("space", ' ', ' '),
    ];
    if sign.is_ascii_alphanumeric() {
        return Some((sign.to_ascii_lowercase().into(), sign.is_ascii_uppercase()));
    }
    if let Some(digit) = "!@#$%^&*()".find(sign) {
        return Some(("1234567890"[digit..=digit].into(), true));
    }
    match sign {
        '\n' => return Some(("return".into(), false)),
        '\t' => return Some(("tab".into(), false)),
        _ => {}
    }
    let (name, plain, _) = SIGNS
        .iter()
        .find(|(_, plain, shifted)| sign == *plain || sign == *shifted)?;
    Some(((*name).into(), sign != *plain))
}

fn press_all(text: &str, press: Press) -> Result<String> {
    let mut skipped: Vec<char> = Vec::new();
    for sign in text.chars() {
        let Some((key, shift)) = key_of(sign) else {
            skipped.push(sign);
            continue;
        };
        press(&if shift { format!("shift+{key}") } else { key })?;
        clock::sleep(0.012)?;
    }
    let count = skipped.len();
    let mut note = format!(
        "typed {} characters as raw keys",
        text.chars().count() - count
    );
    if count > 0 {
        skipped.sort_unstable();
        skipped.dedup();
        let shown: String = skipped.iter().take(20).collect();
        note += &format!(
            "; {count} characters skipped ({shown}) — the raw path only handles ASCII; use the \
             clipboard path for other text"
        );
    }
    Ok(note)
}

/// The longest a click may hold its button; longer is a job for `mouse_down`.
const LONGEST_CLICK: i64 = 1000;

/// How long a click holds its button, in milliseconds.
pub fn click_hold(ms: i64) -> Result<i64> {
    if (0..=LONGEST_CLICK).contains(&ms) {
        return Ok(ms);
    }
    Err(Error::new(
        Code::Unsupported,
        Category::Execution,
        format!(
            "hold_ms must be between 0 and {LONGEST_CLICK} ({ms} given); to hold longer use \
             mouse_down/mouse_up"
        ),
    )
    .action("Give a shorter hold_ms.")
    .backend("desktop.input")
    .state("not_started"))
}
