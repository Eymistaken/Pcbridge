//! What the screen and `pcbridge/tui/setup_screen.py` tell each other: one
//! JSON object a line, on two pipes beside the terminal.

use serde::{Deserialize, Serialize};

use crate::style::Rgb;

#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub tag: String,
    pub on: bool,
    #[serde(default)]
    pub locked: bool,
}

/// Everything known before anything changes.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub version: String,
    pub base: Option<Rgb>,
    pub motion: bool,
    pub steps: Vec<String>,
    pub probes: Vec<(String, String, bool)>,
    pub needed: Vec<(String, String, String)>,
    pub optional: Vec<Item>,
    pub clients: Vec<Item>,
    pub missing: Vec<String>,
    pub configuration: String,
    pub snippet: String,
}

/// What the choices made so far lead to.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub note: String,
    pub items: Vec<(String, String)>,
    pub command: String,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PathOffer {
    pub system: String,
    pub folder: String,
    pub file: String,
    pub shell: String,
    pub line: String,
    pub mark: String,
}

/// How the installation ended.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Finished {
    pub error: String,
    pub ready: bool,
    pub clients: Vec<(String, String)>,
    pub notes: Vec<String>,
    pub undo: String,
    pub nixos: bool,
    /// Why pcbridge cannot add the NixOS lines itself, or what it offers.
    pub nixos_adds: bool,
    pub nixos_how: String,
    pub path: Option<PathOffer>,
    /// Desktop control after setup; none where it is not supported.
    pub desktop: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum In {
    Facts(Box<Facts>),
    Plan(Plan),
    /// The rows of the installation, then its lines as they come.
    Steps {
        steps: Vec<(String, String)>,
    },
    Line {
        kind: String,
        text: String,
    },
    /// sudo needs the terminal for this command, and is done with it.
    Release {
        command: String,
    },
    Resume,
    Finished(Box<Finished>),
    /// `by_hand` replaces the offer; notes are the ones still open.
    Nixos {
        ok: bool,
        text: String,
        by_hand: Option<String>,
        notes: Vec<String>,
        undo: String,
    },
    Path {
        ok: bool,
        text: String,
        more: String,
        notes: Vec<String>,
    },
    // A test's hands and eyes (`--headless`).
    Key {
        key: String,
    },
    Click {
        x: u16,
        y: u16,
    },
    Screen,
}

#[derive(Debug, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Out {
    /// The keys that are ticked; answered with a `Plan`.
    Choices {
        optional: Vec<String>,
        clients: Vec<String>,
    },
    Install,
    NixosAdd,
    NixosCheck,
    Path {
        yes: bool,
    },
    /// The terminal is free for sudo.
    Released,
    /// "stopped" (nothing ran), "done" or "open".
    Exit {
        how: &'static str,
    },
    Screen {
        rows: Vec<String>,
        step: String,
    },
}
