//! Every setting in one list, and an editor that changes `config.toml`
//! without losing a comment.
//!
//! What a setting means is the comment above it in `config.example.toml`, so
//! the documentation has one source. A save refuses when the file changed on
//! disk since it was read, checks the new text with the real loader, backs the
//! old file up and replaces it in one step.
//!
//! The password and the static token are secrets: only their hashes are
//! written, and nothing here gives one out.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use toml::{Table, Value};
use toml_edit::{Array, DocumentMut, Item, TableLike};

use crate::config::{self, AgentSpec, BOUNDS, Bounds, Config, DesktopSpec, Kind};
use crate::models::or_dash;
use crate::value::{quoted, text, truth};
use crate::{hashing, oscompat};

/// The commented config a new installation starts from.
pub const EXAMPLE: &str = include_str!("../../../../config.example.toml");

/// What a change needs before it takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Restart {
    /// The running daemon reads it again.
    Live,
    Daemon,
    /// The clients too: they keep the tool list.
    Clients,
}

impl Restart {
    #[must_use]
    pub const fn advice(self) -> &'static str {
        match self {
            Self::Live => "",
            Self::Daemon => "Takes effect after `pcbridge restart`.",
            Self::Clients => {
                "Takes effect after `pcbridge restart`; restart the MCP clients too, they cache \
                 the tool list."
            }
        }
    }
}

/// Environment variables that win over the file.
const ENVIRONMENT: [(&str, &str); 4] = [
    ("public_url", "PCBRIDGE_PUBLIC_URL"),
    ("auth.password", "PCBRIDGE_PASSWORD"),
    ("auth.static_token", "PCBRIDGE_STATIC_TOKEN"),
    ("auth.manual_redirect", "PCBRIDGE_MANUAL_REDIRECT"),
];

/// Keys that are read and not offered, with the reason.
const NOT_EDITABLE: [(&str, &str); 2] = [
    (
        "config_version",
        "written by the migration; changing it by hand breaks upgrades",
    ),
    (
        "desktop.keyboard_layout",
        "not used any more; kept only so older files still load",
    ),
];

/// The sections in the order they are shown.
const SECTIONS: [(&str, &str); 11] = [
    ("", "General"),
    ("server", "Server"),
    ("auth", "Authentication"),
    ("paths", "Paths"),
    ("limits", "Limits"),
    ("files", "File links"),
    ("shell", "Shell"),
    ("power", "Power"),
    ("native", "Native helper"),
    ("desktop", "Desktop control"),
    ("tools", "Tools"),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setting {
    /// Dotted: `port`, `desktop.enabled`, `agents.claude.models`.
    pub key: String,
    pub section: String,
    pub name: String,
    pub kind: Kind,
    pub default: Value,
    pub choices: Vec<String>,
    pub secret: bool,
    pub restart: Restart,
    pub help: String,
}

impl Setting {
    #[must_use]
    pub fn section_title(&self) -> String {
        if let Some(agent) = self.section.strip_prefix("agents.") {
            return format!("Agent: {agent}");
        }
        let known = SECTIONS.iter().find(|(name, _)| *name == self.section);
        known
            .map_or(self.section.as_str(), |(_, title)| title)
            .into()
    }
}

/// The range the loader accepts for a number.
#[must_use]
pub fn bounds(key: &str) -> Option<&'static Bounds> {
    BOUNDS
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, bounds)| bounds)
}

/// The unit of a number, or nothing.
#[must_use]
pub fn unit(key: &str) -> &'static str {
    match key {
        "auth.access_token_ttl"
        | "auth.refresh_token_ttl"
        | "auth.auth_code_ttl"
        | "auth.lockout_seconds"
        | "limits.default_job_timeout"
        | "limits.max_sync_timeout"
        | "desktop.idle_guard_seconds"
        | "desktop.agent_shot_max_age_seconds" => "s",
        "desktop.unlock_default_minutes" | "desktop.unlock_max_minutes" => "min",
        "desktop.shot_keep_hours" => "h",
        "limits.audit_max_bytes" => "bytes",
        "limits.max_output_chars" => "chars",
        _ => bounds(key).map_or("", |bounds| bounds.unit),
    }
}

/// The settings outside `[desktop]` and `[agents.*]`. A contract test compares
/// the defaults with the loader's.
fn fixed() -> Vec<(&'static str, Kind, Value, &'static [&'static str])> {
    let text = |key, value: &str| (key, Kind::Str, Value::from(value), [].as_slice());
    let number = |key, value: i64| (key, Kind::Int, Value::from(value), [].as_slice());
    let switch = |key| (key, Kind::Bool, Value::from(false), [].as_slice());
    let native = |key| {
        (
            key,
            Kind::Choice,
            Value::from("auto"),
            ["auto", "rust"].as_slice(),
        )
    };
    vec![
        text("default_agent", "claude"),
        text("public_url", ""),
        text("host", "127.0.0.1"),
        number("port", 8765),
        text("mcp_path", "/mcp"),
        (
            "server.inline_images",
            Kind::Choice,
            "true".into(),
            &["true", "false", "auto"],
        ),
        text("auth.password", ""),
        text("auth.static_token", ""),
        number("auth.access_token_ttl", 43200),
        number("auth.refresh_token_ttl", 7_776_000),
        number("auth.auth_code_ttl", 300),
        number("auth.max_failed_attempts", 8),
        number("auth.lockout_seconds", 900),
        switch("auth.manual_redirect"),
        text("paths.default_workdir", "~"),
        text("paths.state_dir", ""),
        number("limits.max_output_chars", 12000),
        number("limits.default_job_timeout", 1800),
        number("limits.max_sync_timeout", 120),
        number("limits.audit_max_bytes", 5_000_000),
        switch("power.keep_awake"),
        text("shell.program", ""),
        number("files.link_ttl_seconds", 300),
        number("files.upload_max_mb", 512),
        number("files.download_max_mb", 2048),
        native("native.capture"),
        native("native.input"),
        native("native.accessibility"),
        text("native.binary_path", ""),
        (
            "tools.profile",
            Kind::Choice,
            "full".into(),
            &config::TOOL_PROFILES,
        ),
        (
            "tools.remote_profile",
            Kind::Choice,
            "same".into(),
            &config::REMOTE_TOOL_PROFILES,
        ),
    ]
}

/// Help for the keys `config.example.toml` explains in a block of text and not
/// right above the key.
fn own_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "files.link_ttl_seconds" => {
            "Seconds a link from fs_download_link or fs_upload_link stays usable (10-3600). The \
             transfer must start within it; a started transfer may finish later. Each link works \
             for one complete transfer, and its token is the authorization."
        }
        "files.upload_max_mb" => {
            "The largest file an upload link accepts, in MB (1-16384). An upload must also leave \
             256 MB of free space behind it."
        }
        "files.download_max_mb" => {
            "The largest file a download link is made for, in MB (1-16384)."
        }
        "paths.state_dir" => {
            "Job records, logs, the grant state and the OAuth database live here. Empty = \
             $XDG_STATE_HOME/pcbridge (~/.local/state/pcbridge)."
        }
        "tools.profile" => {
            "Which tools this server offers.
  full     every tool (default)
  core     no desktop tools: agents, jobs, shell, files, tmux, status
  desktop  the desktop tools plus job and status tools
  readonly only tools that change nothing: job status and output, file
           reads, tmux capture, system status
A smaller set saves the client's context. Restart pcbridge and the clients after a change: \
             clients cache the tool list."
        }
        "tools.remote_profile" => {
            "Which tools remote clients get: every client that comes over HTTP, through the tunnel \
             or not, the static token included. Local clients on the socket keep `profile`.
  same     follow `profile` (default)
  full, core, desktop, readonly   as for `profile`
A call to a tool outside it is refused. \"readonly\" or \"core\" keeps a lost phone or a leaked \
             password from running commands or driving the desktop. Restart pcbridge and the remote \
             clients after a change."
        }
        _ => return None,
    })
}

fn agent_help(name: &str) -> &'static str {
    match name {
        "enabled" => "Whether agent_run and computer_task may use this agent.",
        "description" => "One line shown to clients in the agent list.",
        "command" => {
            "The command, as a list; the first element is the executable. {prompt} is replaced by \
             the prompt."
        }
        "resume_args" => {
            "Arguments added to the command to resume a session; {session_id} is replaced."
        }
        "parser" => "How the output is read: \"claude_stream_json\", \"agy_json\" or \"plain\".",
        "pty" => "Run the command in a pseudo-terminal, for CLIs that print nothing without a TTY.",
        "model_args" => "Syntax of the model flag, for example [\"--model\", \"{model}\"].",
        "effort_args" => "Syntax of the effort flag, for example [\"--effort\", \"{effort}\"].",
        "models" => "Models that can be chosen freely.",
        "restricted_models" => {
            "Models chosen only when the user names them explicitly; never a default."
        }
        "blocked_models" => "Models that can never be chosen.",
        "efforts" => "Effort levels the agent accepts.",
        "model_efforts" => {
            "Allowed efforts per model; overrides `efforts`. An empty list means the model takes no \
             effort flag."
        }
        "default_model" => "Model used when a call gives none. Must be in `models`.",
        "default_effort" => "Effort used when a call gives none (after `model_effort`).",
        "model_effort" => "Default effort per model.",
        "effort_required_with_model" => "Require an effort whenever a model is given.",
        "aliases" => "Free text to canonical name, for models and efforts alike.",
        _ => "",
    }
}

/// A comment as text: its lines joined, an empty one or an indented one (a
/// list of values) starts a new line.
fn comment_text(lines: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut joins = false;
    for line in lines {
        let line = line.trim();
        let line = line.strip_prefix('#').unwrap_or(line);
        let line = line.strip_prefix(' ').unwrap_or(line).trim_end();
        let bare = line.trim();
        // "-----" or "--- screenshots ---".
        if bare.is_empty() || (bare.starts_with("---") && bare.ends_with("---")) {
            joins &= !bare.is_empty();
        } else if line.starts_with(' ') || !joins {
            let indent = if line.starts_with(' ') { "  " } else { "" };
            out.push(format!("{indent}{bare}"));
            joins = true;
        } else if let Some(last) = out.last_mut() {
            last.push(' ');
            last.push_str(bare);
        }
    }
    out.join("\n").trim().to_owned()
}

fn read_help(table: &dyn TableLike, prefix: &str, out: &mut HashMap<String, String>) {
    // Keys that follow each other share the comment above the first; an empty
    // line ends it.
    let mut lines: Vec<&str> = Vec::new();
    for (name, item) in table.iter() {
        let key = format!("{prefix}{name}");
        if let Item::Table(table) = item {
            read_help(table, &format!("{key}."), out);
            lines.clear();
            continue;
        }
        let Some(value) = item.as_value() else {
            continue;
        };
        let above = table
            .key(name)
            .and_then(|key| key.leaf_decor().prefix()?.as_str());
        for line in above.unwrap_or_default().lines() {
            if line.trim().is_empty() {
                lines.clear();
            } else {
                lines.push(line);
            }
        }
        let mut help = comment_text(&lines);
        let beside = value.decor().suffix().and_then(|suffix| suffix.as_str());
        let beside = beside
            .unwrap_or_default()
            .trim()
            .trim_start_matches('#')
            .trim();
        if !beside.is_empty() {
            help = if help.is_empty() {
                beside.into()
            } else {
                format!("{help} ({beside})")
            };
        }
        if !help.is_empty() {
            out.insert(key, help);
        }
    }
}

/// The comment above each key in `config.example.toml`.
pub static EXAMPLE_HELP: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let mut out = HashMap::new();
    if let Ok(doc) = EXAMPLE.parse::<DocumentMut>() {
        read_help(doc.as_table(), "", &mut out);
    }
    out
});

/// Every setting that can be changed, in the order it is shown, with those of
/// each `[agents.NAME]` block.
#[must_use]
pub fn registry(agents: &[String]) -> Vec<Setting> {
    let help = |key: &str| {
        let own = own_help(key).or_else(|| EXAMPLE_HELP.get(key).map(String::as_str));
        own.unwrap_or_default().to_owned()
    };
    let mut out = Vec::new();
    for (key, kind, default, choices) in fixed() {
        let (section, name) = key.rsplit_once('.').unwrap_or(("", key));
        let mut setting = Setting {
            key: key.into(),
            section: section.into(),
            name: name.into(),
            kind,
            default,
            choices: choices.iter().map(|choice| (*choice).into()).collect(),
            secret: matches!(key, "auth.password" | "auth.static_token"),
            restart: match key {
                "tools.profile" | "tools.remote_profile" | "default_agent" => Restart::Clients,
                "power.keep_awake" | "auth.password" => Restart::Live,
                _ => Restart::Daemon,
            },
            help: help(key),
        };
        if key == "default_agent" && !agents.is_empty() {
            (setting.kind, setting.choices) = (Kind::Choice, agents.into());
        }
        out.push(setting);
    }
    for (name, kind, default) in DesktopSpec::settings() {
        let key = format!("desktop.{name}");
        if NOT_EDITABLE.iter().any(|(hidden, _)| *hidden == key) {
            continue;
        }
        let encoder = name == "export_encoder";
        let choices: &[&str] = if encoder {
            &config::EXPORT_ENCODERS
        } else {
            &[]
        };
        out.push(Setting {
            help: help(&key),
            key,
            section: "desktop".into(),
            name: name.into(),
            kind: if encoder { Kind::Choice } else { kind },
            default,
            choices: choices.iter().map(|choice| (*choice).into()).collect(),
            secret: false,
            restart: Restart::Daemon,
        });
    }
    let rank = |section: &str| SECTIONS.iter().position(|(name, _)| *name == section);
    out.sort_by_key(|setting| rank(&setting.section));
    for agent in agents {
        for (name, kind, default) in AgentSpec::settings() {
            let parser = name == "parser";
            let choices: &[&str] = if parser {
                &["claude_stream_json", "agy_json", "plain"]
            } else {
                &[]
            };
            out.push(Setting {
                key: format!("agents.{agent}.{name}"),
                section: format!("agents.{agent}"),
                name: name.into(),
                kind: if parser { Kind::Choice } else { kind },
                default,
                choices: choices.iter().map(|choice| (*choice).into()).collect(),
                secret: false,
                restart: Restart::Clients,
                help: agent_help(name).into(),
            });
        }
    }
    out
}

fn literal(source: &str) -> Result<Value, String> {
    let source = format!("v = {source}");
    let table: Result<Table, _> = source.parse();
    let mut table = table.map_err(|error| config::syntax_error(&source, &error))?;
    table.remove("v").ok_or_else(|| "nothing was given".into())
}

/// What a person typed as the value of this setting.
pub fn parse_value(setting: &Setting, typed: &str) -> Result<Value, String> {
    let (key, raw) = (&setting.key, typed.trim());
    match setting.kind {
        Kind::Bool => match raw.to_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(true.into()),
            "false" | "no" | "off" | "0" => Ok(false.into()),
            _ => Err(format!("{key} takes true or false, not {}.", quoted(raw))),
        },
        Kind::Int => raw
            .replace('_', "")
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| format!("{key} takes a whole number, not {}.", quoted(raw))),
        Kind::Choice => check_choice(setting, raw.trim_matches('"')).map(Value::from),
        Kind::Str if setting.secret => Ok(typed.into()),
        Kind::Str => {
            let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\''));
            match quote.filter(|quote| raw.len() >= 2 && raw.ends_with(*quote)) {
                Some(_) => Ok(literal(raw).unwrap_or_else(|_| raw[1..raw.len() - 1].into())),
                None => Ok(raw.into()),
            }
        }
        Kind::List if raw.starts_with('[') => {
            let value =
                literal(raw).map_err(|error| format!("{key}: not a TOML list ({error})."))?;
            let items = value.as_array().into_iter().flatten().map(text);
            Ok(items.collect::<Vec<_>>().into())
        }
        Kind::List => {
            let items = raw
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty());
            Ok(items.collect::<Vec<_>>().into())
        }
        Kind::Table => {
            let body = if raw.starts_with('{') {
                raw.into()
            } else {
                format!("{{{raw}}}")
            };
            literal(&body).map_err(|error| {
                format!("{key}: not a TOML table, for example {{ opus = \"high\" }} ({error}).")
            })
        }
    }
}

fn check_choice(setting: &Setting, value: &str) -> Result<String, String> {
    let value = value.trim().to_lowercase();
    // An agent's name may have capitals.
    let choice = setting
        .choices
        .iter()
        .find(|choice| choice.to_lowercase() == value);
    choice.cloned().ok_or_else(|| {
        format!(
            "{} takes one of: {}.",
            setting.key,
            setting.choices.join(", ")
        )
    })
}

/// How a value is shown. A secret never is.
#[must_use]
pub fn format_value(setting: &Setting, value: &Value) -> String {
    match setting.kind {
        _ if setting.secret => if truth(value) {
            "set (hidden)"
        } else {
            "not set"
        }
        .into(),
        Kind::Bool => truth(value).to_string(),
        Kind::Str if text(value).is_empty() => "\"\"".into(),
        Kind::List | Kind::Table => value.to_string(),
        _ => text(value),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Saved {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
    pub changed: Vec<String>,
    /// None when there is nothing to restart.
    pub restart: Option<Restart>,
}

/// Reads, changes and saves one config file.
pub struct Editor {
    pub path: PathBuf,
    pub changed: Vec<String>,
    pub agents: Vec<String>,
    pub settings: Vec<Setting>,
    source: String,
    doc: DocumentMut,
}

impl Editor {
    pub fn open(path: Option<&Path>) -> Result<Self, String> {
        let path = match path {
            Some(path) => path.to_owned(),
            None => config::locate(None)?.0,
        };
        let source = read(&path)?;
        let doc: DocumentMut = source
            .parse()
            .map_err(|error| format!("{} is not valid TOML: {error}", path.display()))?;
        let agents = doc.get("agents").and_then(Item::as_table_like);
        let agents = agents.map_or_else(Vec::new, |agents| {
            agents.iter().map(|(name, _)| name.to_owned()).collect()
        });
        Ok(Self {
            settings: registry(&agents),
            changed: Vec::new(),
            path,
            agents,
            source,
            doc,
        })
    }

    pub fn setting(&self, key: &str) -> Result<&Setting, String> {
        let key = key.trim();
        if let Some(setting) = self.settings.iter().find(|setting| setting.key == key) {
            return Ok(setting);
        }
        if let Some((_, reason)) = NOT_EDITABLE.iter().find(|(name, _)| *name == key) {
            return Err(format!("{key} is not editable: {reason}."));
        }
        if let Some((agent, _)) = key
            .strip_prefix("agents.")
            .and_then(|key| key.split_once('.'))
            && !self.agents.iter().any(|name| name == agent)
        {
            return Err(format!(
                "There is no [agents.{agent}] block. Defined: {}. Add a new agent in {}.",
                or_dash(self.agents.iter().map(String::as_str)),
                self.path.display()
            ));
        }
        let name = key.rsplit('.').next().unwrap_or(key);
        let close = self.settings.iter().filter(|setting| setting.name == name);
        let close: Vec<&str> = close.map(|setting| setting.key.as_str()).take(4).collect();
        let hint = if close.is_empty() {
            String::new()
        } else {
            format!(" Did you mean: {}?", close.join(", "))
        };
        Err(format!(
            "Unknown setting {}.{hint} `pcbridge settings` lists them all.",
            quoted(key)
        ))
    }

    fn table(&self, section: &str) -> Option<&dyn TableLike> {
        let mut table: &dyn TableLike = self.doc.as_table();
        for part in section.split('.').filter(|part| !part.is_empty()) {
            table = table.get(part)?.as_table_like()?;
        }
        Some(table)
    }

    fn table_mut(&mut self, section: &str) -> Result<&mut dyn TableLike, String> {
        let mut table: &mut dyn TableLike = self.doc.as_table_mut();
        for part in section.split('.').filter(|part| !part.is_empty()) {
            let item = table.entry(part).or_insert_with(toml_edit::table);
            table = item
                .as_table_like_mut()
                .ok_or_else(|| format!("`{part}` in the config file is no table."))?;
        }
        Ok(table)
    }

    fn item(&self, setting: &Setting) -> Option<&Item> {
        let own = self
            .table(&setting.section)
            .and_then(|table| table.get(&setting.name));
        // An older place of the same setting.
        own.or_else(|| {
            self.doc
                .get("inline_images")
                .filter(|_| setting.key == "server.inline_images")
        })
    }

    pub fn is_set(&self, key: &str) -> Result<bool, String> {
        Ok(self.item(self.setting(key)?).is_some())
    }

    /// The file's value, or the default.
    pub fn value(&self, key: &str) -> Result<Value, String> {
        let setting = self.setting(key)?;
        let Some(item) = self.item(setting) else {
            return self.default(key);
        };
        let value = plain(item).ok_or_else(|| format!("{key} has no value."))?;
        Ok(match setting.kind {
            Kind::Choice => match value {
                Value::Boolean(on) => on.to_string().into(),
                other if key == "default_agent" => other,
                other => text(&other).trim().to_lowercase().into(),
            },
            _ => value,
        })
    }

    /// The default for this file: an older one keeps those of its version.
    pub fn default(&self, key: &str) -> Result<Value, String> {
        let setting = self.setting(key)?;
        let version = self
            .doc
            .get("config_version")
            .and_then(Item::as_integer)
            .unwrap_or(1);
        let pinned = config::pinned_default(version, &setting.section, &setting.name);
        Ok(pinned.unwrap_or_else(|| setting.default.clone()))
    }

    /// The environment variable that wins over the file, when one is set.
    #[must_use]
    pub fn override_of(&self, key: &str) -> Option<&'static str> {
        let known = ENVIRONMENT.iter().find(|(name, _)| *name == key);
        known
            .map(|(_, name)| *name)
            .filter(|name| env::var(name).is_ok_and(|v| !v.is_empty()))
    }

    pub fn set(&mut self, key: &str, value: Value) -> Result<(), String> {
        let setting = self.setting(key)?.clone();
        let value = if setting.secret {
            let value = text(&value);
            let short = setting.name == "password"
                && !value.is_empty()
                && !hashing::is_password_hash(&value)
                && value.chars().count() < 12;
            if short {
                return Err(
                    "auth.password must be at least 12 characters. Pick a long, \
                            unguessable one."
                        .into(),
                );
            }
            hashing::hash_secret(&setting.name, &value).into()
        } else if setting.kind == Kind::Choice {
            let choice = check_choice(&setting, &text(&value))?;
            match choice.as_str() {
                "true" | "false" if setting.name == "inline_images" => (choice == "true").into(),
                _ => choice.into(),
            }
        } else {
            value
        };
        let table = self.table_mut(&setting.section)?;
        put(table, &setting.name, &value);
        self.mark(setting.key);
        Ok(())
    }

    /// Takes the key out of the file, so the default applies.
    pub fn reset(&mut self, key: &str) -> Result<(), String> {
        let setting = self.setting(key)?.clone();
        let mut removed = self.table(&setting.section).is_some()
            && self
                .table_mut(&setting.section)?
                .remove(&setting.name)
                .is_some();
        if setting.key == "server.inline_images" {
            removed |= self.doc.remove("inline_images").is_some();
        }
        if removed {
            self.mark(setting.key);
        }
        Ok(())
    }

    fn mark(&mut self, key: String) {
        if !self.changed.contains(&key) {
            self.changed.push(key);
        }
    }

    #[must_use]
    pub fn render(&self) -> String {
        self.doc.to_string()
    }

    /// The config this text would be, or why it cannot be one.
    pub fn check(&self, text: &str) -> Result<Config, String> {
        config::check(text, &self.path, config::Source::Explicit)
    }

    #[must_use]
    pub fn restart_needed(&self) -> Option<Restart> {
        let changed = self
            .settings
            .iter()
            .filter(|setting| self.changed.contains(&setting.key));
        changed
            .map(|setting| setting.restart)
            .max()
            .filter(|restart| *restart != Restart::Live)
    }

    pub fn save(&mut self) -> Result<Saved, String> {
        let mut saved = Saved {
            path: self.path.clone(),
            backup: None,
            changed: Vec::new(),
            restart: None,
        };
        if self.changed.is_empty() {
            return Ok(saved);
        }
        // A secret still in plaintext is hashed along with the change.
        let (text, _) = hashing::harden_text(&self.render(), None);
        if read(&self.path)? != self.source {
            return Err(format!(
                "{} changed on disk since it was read; nothing was written. Reload and make the \
                 change again.",
                self.path.display()
            ));
        }
        self.check(&text)?;
        let failed = |error: std::io::Error| {
            format!(
                "Cannot write {}: {}.",
                self.path.display(),
                oscompat::reason(&error)
            )
        };
        saved.backup = Some(config::backup(&self.path).map_err(failed)?);
        oscompat::write_private(&self.path, &text).map_err(failed)?;
        saved.restart = self.restart_needed();
        saved.changed = std::mem::take(&mut self.changed);
        self.doc = text.parse().map_err(|error| format!("{error}"))?;
        self.source = text;
        Ok(saved)
    }
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| {
        format!(
            "Cannot read {}: {}.",
            path.display(),
            oscompat::reason(&error)
        )
    })
}

/// An item without its comments.
fn plain(item: &Item) -> Option<Value> {
    if let Some(table) = item.as_table_like() {
        let entries = table.iter();
        let entries = entries.filter_map(|(key, item)| Some((key.to_owned(), plain(item)?)));
        return Some(Value::Table(entries.collect()));
    }
    Some(match item.as_value()? {
        toml_edit::Value::String(text) => text.value().as_str().into(),
        toml_edit::Value::Integer(number) => (*number.value()).into(),
        toml_edit::Value::Float(number) => (*number.value()).into(),
        toml_edit::Value::Boolean(on) => (*on.value()).into(),
        toml_edit::Value::Datetime(time) => Value::Datetime(*time.value()),
        toml_edit::Value::Array(items) => {
            let items = items.iter().map(|item| plain(&Item::Value(item.clone())));
            Value::Array(items.collect::<Option<_>>()?)
        }
        toml_edit::Value::InlineTable(_) => return None,
    })
}

/// Puts a value in its place: the comment beside the old one stays, and so do
/// the entries of a table that did not change.
fn put(table: &mut dyn TableLike, name: &str, value: &Value) {
    if let (Some(old), Value::Table(new)) =
        (table.get_mut(name).and_then(Item::as_table_like_mut), value)
    {
        let gone: Vec<String> = old.iter().map(|(key, _)| key.to_owned()).collect();
        for key in gone.iter().filter(|key| !new.contains_key(*key)) {
            old.remove(key);
        }
        for (key, value) in new {
            if old.get(key).and_then(plain).as_ref() != Some(value) {
                put(old, key, value);
            }
        }
        return;
    }
    let mut new = editable(value);
    if let Some(old) = table.get(name).and_then(Item::as_value) {
        if let (Some(old), Some(new)) = (old.as_array(), new.as_array_mut())
            && old.to_string().contains('\n')
        {
            one_per_line(new);
        }
        *new.decor_mut() = old.decor().clone();
    }
    match table.get_mut(name) {
        Some(item) => *item = Item::Value(new),
        None => {
            table.insert(name, Item::Value(new));
        }
    }
}

fn one_per_line(array: &mut Array) {
    for item in array.iter_mut() {
        item.decor_mut().set_prefix("\n    ");
        item.decor_mut().set_suffix("");
    }
    array.set_trailing("\n");
    array.set_trailing_comma(!array.is_empty());
}

fn editable(value: &Value) -> toml_edit::Value {
    match value {
        Value::String(text) => text.as_str().into(),
        Value::Integer(number) => (*number).into(),
        Value::Float(number) => (*number).into(),
        Value::Boolean(on) => (*on).into(),
        Value::Datetime(time) => (*time).into(),
        Value::Array(items) => toml_edit::Value::Array(items.iter().map(editable).collect()),
        Value::Table(table) => {
            let entries = table
                .iter()
                .map(|(key, value)| (key.as_str(), editable(value)));
            toml_edit::Value::InlineTable(entries.collect())
        }
    }
}
