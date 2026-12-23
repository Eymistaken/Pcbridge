//! Reads `config.toml`, checks it, and brings an older one up to date.
//!
//! A mistake that would only show up months later, in the middle of a task, is
//! refused here with the line to change. A key nobody knows is a warning: a
//! typo in one section must not take the rest down.

use std::env;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::models::or_dash;
use crate::value::{Read, get, quoted, section, shown, text, truth};
use crate::{assets, hashing, oscompat, paths};

/// The format this version writes. A file without `config_version` is 1:
/// everything before 2.0.
pub const VERSION: i64 = 2;

/// sysexits.h EX_CONFIG. The service does not restart on it: a broken file
/// stays broken until someone edits it.
pub const EXIT_CODE: u8 = 78;

pub const TOOL_PROFILES: [&str; 4] = ["full", "core", "desktop", "readonly"];
pub const REMOTE_TOOL_PROFILES: [&str; 5] = ["same", "full", "core", "desktop", "readonly"];
/// `auto`, or one H.264 encoder of ffmpeg's, in the order they are tried.
pub const EXPORT_ENCODERS: [&str; 6] = [
    "auto",
    "h264_nvenc",
    "libx264",
    "h264_vaapi",
    "h264_qsv",
    "libopenh264",
];

/// The kind of a setting, for the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bool,
    Int,
    Str,
    Choice,
    List,
    Table,
}

/// A field's type, as a setting: its kind and its value in TOML.
pub trait Setting: Read {
    const KIND: Kind;
    fn value(self) -> Value;
}

macro_rules! setting {
    ($type:ty, $kind:ident, $value:expr) => {
        impl Setting for $type {
            const KIND: Kind = Kind::$kind;
            fn value(self) -> Value {
                $value(self)
            }
        }
    };
}

type Lists = IndexMap<String, Vec<String>>;
type Texts = IndexMap<String, String>;

fn strings(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

setting!(bool, Bool, Value::Boolean);
setting!(i64, Int, Value::Integer);
setting!(String, Str, Value::String);
setting!(Vec<String>, List, strings);
setting!(Lists, Table, |map: Self| Value::Table(
    map.into_iter()
        .map(|(key, items)| (key, strings(items)))
        .collect()
));
setting!(Texts, Table, |map: Self| Value::Table(
    map.into_iter()
        .map(|(key, item)| (key, Value::String(item)))
        .collect()
));

fn read_map<T: Read>(value: &Value, key: &str) -> Result<IndexMap<String, T>, String> {
    let Some(table) = value.as_table() else {
        return Err(format!("`{key} = {}` must be a table.", shown(value)));
    };
    let entries = table.iter();
    entries
        .map(|(name, value)| Ok((name.clone(), T::read(value, &format!("{key}.{name}"))?)))
        .collect()
}

impl Read for Lists {
    fn read(value: &Value, key: &str) -> Result<Self, String> {
        read_map(value, key)
    }
}

impl Read for Texts {
    fn read(value: &Value, key: &str) -> Result<Self, String> {
        read_map(value, key)
    }
}

/// A section whose fields are its keys: reading it, its defaults and what the
/// editor needs to know come from this one list.
macro_rules! section {
    ($(#[$about:meta])* $name:ident {
        $($(#[$doc:meta])* $field:ident: $type:ty = $default:expr,)*
    }) => {
        $(#[$about])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub struct $name {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        impl $name {
            pub const KEYS: &'static [&'static str] = &[$(stringify!($field),)*];

            /// Every key with its kind and its default.
            #[must_use]
            pub fn settings() -> Vec<(&'static str, Kind, Value)> {
                let all = Self::default();
                vec![$((
                    stringify!($field),
                    <$type as Setting>::KIND,
                    Setting::value(all.$field),
                ),)*]
            }

            fn read(table: &Table) -> Result<Self, String> {
                let all = Self::default();
                Ok(Self { $($field: get(table, stringify!($field), all.$field)?,)* })
            }
        }
    };
}

section! {
    /// `[agents.NAME]`: a coding agent's program and the models it may use.
    AgentSpec {
        enabled: bool = true,
        description: String = String::new(),
        command: Vec<String> = Vec::new(),
        resume_args: Vec<String> = Vec::new(),
        parser: String = "plain".into(),
        /// Some programs print only to a real terminal; they get a fake one.
        pty: bool = false,
        /// With neither of these the program's own default is used and nothing
        /// is added to its command.
        model_args: Vec<String> = Vec::new(),
        effort_args: Vec<String> = Vec::new(),
        models: Vec<String> = Vec::new(),
        /// Chosen only when the user names them, never as a default.
        restricted_models: Vec<String> = Vec::new(),
        blocked_models: Vec<String> = Vec::new(),
        efforts: Vec<String> = Vec::new(),
        /// Efforts per model, before `efforts`. An empty list is a model that
        /// takes no effort flag.
        model_efforts: Lists = Lists::new(),
        default_model: String = String::new(),
        default_effort: String = String::new(),
        model_effort: Texts = Texts::new(),
        effort_required_with_model: bool = false,
        /// Free text to a model's or an effort's name.
        aliases: Texts = Texts::new(),
    }
}

impl AgentSpec {
    /// Whether a model or an effort can be chosen at all.
    #[must_use]
    pub fn chooses(&self) -> bool {
        !self.model_args.is_empty() || !self.effort_args.is_empty()
    }

    /// Every model name the agent knows, the blocked ones too.
    #[must_use]
    pub fn known_models(&self) -> Vec<String> {
        [&self.models, &self.restricted_models, &self.blocked_models]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// The efforts this model accepts.
    #[must_use]
    pub fn efforts_for(&self, model: Option<&str>) -> &[String] {
        let own = model.and_then(|model| self.model_efforts.get(model));
        own.unwrap_or(&self.efforts)
    }
}

section! {
    /// `[desktop]`: the keyboard, the pointer and the screen.
    /// `config.example.toml` says what each setting does.
    DesktopSpec {
        /// Off when the key is missing: this is access to every application
        /// of the open session, so the user turns it on.
        enabled: bool = false,
        unlock_default_minutes: i64 = 15,
        unlock_max_minutes: i64 = 120,
        unlock_notification: bool = true,
        unlock_idle_seconds: i64 = 90,
        block_gui_launch_in_shell: bool = false,
        gui_launch_blocklist: Vec<String> = Vec::new(),
        idle_guard_seconds: i64 = 60,
        max_actions_per_second: i64 = 10,
        default_monitor: i64 = 1,
        restore_clipboard: bool = true,
        /// Not used; kept so that older files still load.
        keyboard_layout: String = String::new(),
        pointer_speed: i64 = 5000,
        pointer_move_max_ms: i64 = 500,
        hold_max_seconds: i64 = 120,
        /// An application that looks at its input every 50 ms (a game) misses
        /// a shorter press; two of them still fit in a double click's 400 ms.
        click_hold_ms: i64 = 60,
        screenshot_scale_long_edge: i64 = 1536,
        screenshot_max_pixels: i64 = 1536 * 864,
        shot_ttl_seconds: i64 = 300,
        shot_keep_hours: i64 = 24,
        include_pointer: bool = true,
        screen_buffer_seconds: i64 = 60,
        screen_buffer_fps: i64 = 15,
        screen_buffer_max_mb: i64 = 256,
        recording_max_minutes: i64 = 30,
        recording_max_mb: i64 = 2048,
        recording_total_max_mb: i64 = 10240,
        recording_min_free_mb: i64 = 2048,
        recording_fps: i64 = 0,
        recording_long_fps: i64 = 30,
        export_encoder: String = "auto".into(),
        export_max_mb: i64 = 512,
        export_embed_max_mb: i64 = 16,
        ocr_languages: String = "eng".into(),
        batch_max_actions: i64 = 40,
        /// Most clients give up on a tool after 60 seconds (measured).
        batch_budget_seconds: i64 = 50,
        /// A blind click moves the focus and the next keys go to the wrong
        /// window: 23 desktop icons went to the trash that way.
        batch_check_focus: bool = true,
        computer_task_agent: String = "claude".into(),
        computer_task_model: String = String::new(),
        computer_task_effort: String = String::new(),
        computer_task_max_steps: i64 = 25,
        agent_shot_dir: String = String::new(),
        agent_shot_max_age_seconds: i64 = 60,
        ambiguous_coord_guard: bool = true,
        repeat_click_limit: i64 = 3,
    }
}

/// `[native]`. `auto` and `rust` both mean the native helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NativeSpec {
    pub capture: String,
    pub input: String,
    pub accessibility: String,
    pub binary_path: Option<PathBuf>,
}

impl Default for NativeSpec {
    fn default() -> Self {
        let auto = || String::from("auto");
        Self {
            capture: auto(),
            input: auto(),
            accessibility: auto(),
            binary_path: None,
        }
    }
}

/// Where the file was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// `-c`.
    Explicit,
    /// `$PCBRIDGE_CONFIG`.
    Env,
    Xdg,
    /// `config.toml` in a checkout, from before 2.0.
    Legacy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub public_url: String,
    pub host: String,
    pub port: u16,
    pub mcp_path: String,
    #[serde(skip)]
    pub password: String,
    #[serde(skip)]
    pub static_token: String,
    pub access_token_ttl: i64,
    pub refresh_token_ttl: i64,
    pub auth_code_ttl: i64,
    pub max_failed_attempts: i64,
    pub lockout_seconds: i64,
    pub manual_redirect: bool,
    pub default_workdir: PathBuf,
    pub state_dir: PathBuf,
    pub max_output_chars: i64,
    pub default_job_timeout: i64,
    pub max_sync_timeout: i64,
    pub audit_max_bytes: i64,
    pub link_ttl_seconds: i64,
    pub upload_max_mb: i64,
    pub download_max_mb: i64,
    /// Which tools are offered. Read at the start only: clients keep the list.
    pub tools_profile: String,
    /// The same for clients that come over HTTP; `same` follows the other.
    pub remote_tools_profile: String,
    pub keep_awake: bool,
    pub shell_program: String,
    pub inline_images: String,
    pub agents: IndexMap<String, AgentSpec>,
    pub default_agent: String,
    pub desktop: DesktopSpec,
    pub native: NativeSpec,
    pub source_path: PathBuf,
    pub source_kind: Source,
    pub config_version: i64,
    pub warnings: Vec<String>,
}

impl Config {
    #[must_use]
    pub fn mcp_url(&self) -> String {
        format!("{}{}", self.public_url, self.mcp_path)
    }

    #[must_use]
    pub fn jobs_dir(&self) -> PathBuf {
        self.state_dir.join("jobs")
    }

    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.state_dir.join("oauth.db")
    }

    #[must_use]
    pub fn audit_log(&self) -> PathBuf {
        self.state_dir.join("audit.log")
    }

    /// Where the pointer was last. `pcbridge do` is a new process every time,
    /// and one that does not know has to jump.
    #[must_use]
    pub fn pointer_file(&self) -> PathBuf {
        self.state_dir.join("pointer.json")
    }

    /// Where `pcbridge shot` writes its pictures: private and gone with the
    /// session, unlike /tmp.
    #[must_use]
    pub fn agent_shot_path(&self) -> PathBuf {
        let set = self.desktop.agent_shot_dir.trim();
        if !set.is_empty() {
            return paths::expand(set);
        }
        let runtime = env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty());
        runtime.map_or_else(
            || "/tmp/pcb".into(),
            |path| PathBuf::from(path).join("pcbridge/shots"),
        )
    }

    /// Where `shot="m2-a1b2c3"` is looked for: the daemon's pictures and those
    /// of `pcbridge shot`, so each can click on what the other saw.
    #[must_use]
    pub fn shot_folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.state_dir.join("shots"), self.agent_shot_path()];
        folders.dedup();
        folders
    }
}

/// `config.toml` in a checkout, from before 2.0.
fn legacy_file() -> Option<PathBuf> {
    #[cfg(feature = "test-harness")]
    if let Some(path) = env::var_os("PCBRIDGE_TEST_LEGACY_CONFIG") {
        return Some(path.into());
    }
    Some(assets::checkout()?.join("config.toml"))
}

/// The config file, and how it was found.
pub fn locate(explicit: Option<&str>) -> Result<(PathBuf, Source), String> {
    if let Some(path) = explicit.filter(|path| !path.is_empty()) {
        let path = paths::expand(path);
        if !path.exists() {
            return Err(format!("Config file not found: {}", path.display()));
        }
        return Ok((path, Source::Explicit));
    }
    if let Some(path) = env::var("PCBRIDGE_CONFIG")
        .ok()
        .filter(|path| !path.is_empty())
    {
        return Ok((paths::expand(&path), Source::Env));
    }
    let own = paths::config_file();
    if own.exists() {
        return Ok((own, Source::Xdg));
    }
    if let Some(path) = legacy_file().filter(|path| path.exists()) {
        return Ok((path, Source::Legacy));
    }
    Err(format!(
        "No pcbridge config file found. Run `pcbridge setup` to create one at {}, or copy \
         config.example.toml there and set its mode to 0600.",
        own.display()
    ))
}

pub const TOP_KEYS: [&str; 18] = [
    "config_version",
    "public_url",
    "host",
    "port",
    "mcp_path",
    "default_agent",
    "inline_images",
    "auth",
    "paths",
    "limits",
    "server",
    "native",
    "desktop",
    "agents",
    "tools",
    "power",
    "files",
    "shell",
];

pub const SECTION_KEYS: [(&str, &[&str]); 10] = [
    (
        "auth",
        &[
            "password",
            "static_token",
            "access_token_ttl",
            "refresh_token_ttl",
            "auth_code_ttl",
            "max_failed_attempts",
            "lockout_seconds",
            "manual_redirect",
        ],
    ),
    ("paths", &["state_dir", "default_workdir"]),
    (
        "limits",
        &[
            "max_output_chars",
            "default_job_timeout",
            "max_sync_timeout",
            "audit_max_bytes",
        ],
    ),
    ("server", &["inline_images"]),
    (
        "native",
        &["capture", "input", "accessibility", "binary_path"],
    ),
    ("tools", &["profile", "remote_profile"]),
    ("power", &["keep_awake"]),
    ("shell", &["program"]),
    (
        "files",
        &["link_ttl_seconds", "upload_max_mb", "download_max_mb"],
    ),
    ("desktop", DesktopSpec::KEYS),
];

/// A warning for every key that means nothing.
#[must_use]
pub fn unknown_keys(raw: &Table) -> Vec<String> {
    let mut out = Vec::new();
    let mut note = |section: &str, key: &str| {
        let place = if section.is_empty() {
            String::new()
        } else {
            format!("[{section}] ")
        };
        let hint = match (section, key) {
            ("limits", "default_agent") => {
                "`default_agent` belongs at the top of the file, before any [section]"
            }
            ("", "browser") => {
                "pcbridge 2.7.0 removed the browser tools, so the [browser] section can go"
            }
            ("desktop", "capture_backend") => {
                "pcbridge removed gnome-screenshot and the Python screen share after 2.8; \
                 screenshots always come from the native helper, so the line can go"
            }
            _ => "check the spelling against config.example.toml",
        };
        out.push(format!(
            "Unknown config key {place}`{key}` is ignored; {hint}."
        ));
    };
    for key in raw.keys().filter(|key| !TOP_KEYS.contains(&key.as_str())) {
        note("", key);
    }
    for (name, known) in SECTION_KEYS {
        for key in section(raw, name)
            .keys()
            .filter(|key| !known.contains(&key.as_str()))
        {
            note(name, key);
        }
    }
    let agents = section(raw, "agents");
    for name in agents.keys() {
        let spec = section(&agents, name);
        for key in spec
            .keys()
            .filter(|key| !AgentSpec::KEYS.contains(&key.as_str()))
        {
            note(&format!("agents.{name}"), key);
        }
    }
    out
}

/// Defaults that changed in a version of the file, with the value they had
/// before. A file of an older version keeps its own; the migration writes them
/// out, so nothing moves under the user's feet.
const PINNED: [(i64, &str, &str, &str); 2] = [
    // Version 1 read Turkish text too, and did not cap a picture's area.
    (2, "desktop", "ocr_languages", "\"tur+eng\""),
    (2, "desktop", "screenshot_max_pixels", "0"),
];

/// The default of `section.key` in a file of this version, when it differs.
#[must_use]
pub fn pinned_default(version: i64, section: &str, key: &str) -> Option<Value> {
    let mut pinned = PINNED.into_iter();
    pinned
        .find(|(newer, s, k, _)| *newer > version && (*s, *k) == (section, key))
        .map(|(_, _, _, value)| literal(value))
}

fn literal(value: &str) -> Value {
    let table: Table = format!("v = {value}")
        .parse()
        .expect("a value written here is valid");
    table["v"].clone()
}

#[must_use]
pub fn file_version(raw: &Table) -> i64 {
    raw.get("config_version")
        .and_then(|value| i64::read(value, "config_version").ok())
        .unwrap_or(1)
}

/// One line that says what is wrong with the TOML, and where.
#[must_use]
pub fn syntax_error(source: &str, error: &toml::de::Error) -> String {
    let message = error.message().replace('\n', ", ");
    match error.span().and_then(|span| source.get(..span.start)) {
        Some(before) => {
            let line = before.matches('\n').count() + 1;
            let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
            format!("{message} (at line {line}, column {column})")
        }
        None => message,
    }
}

/// A config that can be brought to this version.
pub struct Migrated {
    pub text: String,
    pub from: i64,
}

/// `text` in the current version, its comments and layout kept.
pub fn migrate_text(source: &str) -> Result<Migrated, String> {
    let raw: Table = source
        .parse()
        .map_err(|error| syntax_error(source, &error))?;
    let from = file_version(&raw);
    if from >= VERSION {
        return Ok(Migrated {
            text: source.to_owned(),
            from,
        });
    }
    let mut out = source.to_owned();
    for (newer, name, key, value) in PINNED {
        if newer > from && !section(&raw, name).contains_key(key) {
            out = with_line(&out, name, &format!("{key} = {value}"));
        }
    }
    let stamp = format!("config_version = {VERSION}");
    if raw.contains_key("config_version") {
        let is_key = |line: &&str| {
            let rest = line.strip_prefix("config_version").map(str::trim_start);
            rest.is_some_and(|rest| rest.starts_with('='))
        };
        if let Some(line) = out.split('\n').find(is_key).map(str::to_owned) {
            out = out.replacen(&line, &stamp, 1);
        }
    } else {
        out = format!(
            "# Written by pcbridge {VERSION}.x migration; see config.example.toml.\n{stamp}\n\n{out}"
        );
    }
    // Never hand out a file that would not load.
    out.parse::<Table>()
        .map_err(|error| syntax_error(&out, &error))?;
    Ok(Migrated { text: out, from })
}

/// `source` with `line` first in `[section]`, which is added when missing.
fn with_line(source: &str, section: &str, line: &str) -> String {
    let header = format!("[{section}]");
    let mut out = String::new();
    let mut done = false;
    for part in source.split_inclusive('\n') {
        out.push_str(part);
        let rest = part.strip_prefix(&header).map(str::trim);
        if !done && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('#')) {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            let _ = writeln!(out, "{line}");
            done = true;
        }
    }
    if !done {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let _ = write!(out, "\n{header}\n{line}\n");
    }
    out
}

#[derive(Clone, Debug, Serialize)]
pub struct Migration {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub from_version: i64,
    pub to_version: i64,
    pub backup: Option<PathBuf>,
    pub changed: bool,
}

/// Copies the file beside itself, with the time in its name. A backup never
/// keeps a plaintext secret: it gets the hashes the file is about to have.
pub fn backup(path: &Path) -> io::Result<PathBuf> {
    let time = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (text, _) = hashing::harden_text(&fs::read_to_string(path)?, None);
    for n in 0.. {
        let more = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let dest = path.with_file_name(format!("{name}.backup-{time}{more}"));
        let mut options = OpenOptions::new();
        match options.write(true).create_new(true).mode(0o600).open(&dest) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
            Ok(mut file) => {
                file.write_all(text.as_bytes())?;
                file.sync_all()?;
                return Ok(dest);
            }
        }
    }
    unreachable!("a number is free")
}

/// Copies or upgrades a config to the current version at `dest`. A file that
/// is about to be replaced is backed up beside itself; the source stays as it
/// is unless it is the destination too.
pub fn migrate(source: &Path, dest: &Path) -> Result<Migration, String> {
    let failed = |error: io::Error| format!("{}: {}", dest.display(), oscompat::reason(&error));
    let text = fs::read_to_string(source).map_err(failed)?;
    let Migrated { text, from } = migrate_text(&text)?;
    let old = match fs::read_to_string(dest) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        other => Some(other.map_err(failed)?),
    };
    let (text, _) = hashing::harden_text(&text, old.as_deref());
    let mut result = Migration {
        source: source.into(),
        dest: dest.into(),
        from_version: from,
        to_version: VERSION,
        backup: None,
        changed: old.as_deref() != Some(text.as_str()),
    };
    if !result.changed {
        oscompat::restrict(dest).map_err(failed)?;
        return Ok(result);
    }
    if old.is_some() {
        result.backup = Some(backup(dest).map_err(failed)?);
    }
    if let Some(folder) = dest.parent() {
        let mut builder = fs::DirBuilder::new();
        builder
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(failed)?;
        oscompat::restrict(folder).map_err(failed)?;
    }
    oscompat::write_private(dest, &text).map_err(failed)?;
    Ok(result)
}

/// The traps in an agent's models: each of these happened once.
fn check_agent(name: &str, spec: &AgentSpec, path: &Path) -> Result<(), String> {
    let refuse = |text: String| Err(format!("[agents.{name}] ({}): {text}", path.display()));
    let default = &spec.default_model;
    if spec.model_args.is_empty() && !(spec.models.is_empty() && default.is_empty()) {
        return refuse(
            "`models`/`default_model` are set but `model_args` is missing. Add the flag syntax: \
             model_args = [\"--model\", \"{model}\"]"
                .into(),
        );
    }
    if !default.is_empty() {
        if spec.blocked_models.contains(default) {
            return refuse(format!(
                "`default_model = \"{default}\"` is also in `blocked_models`."
            ));
        }
        if spec.restricted_models.contains(default) {
            return refuse(format!(
                "`default_model = \"{default}\"` is in `restricted_models`. Restricted models can \
                 only be chosen when asked for by name; they cannot be the default."
            ));
        }
        if !spec.models.is_empty() && !spec.models.contains(default) {
            return refuse(format!(
                "`default_model = \"{default}\"` is not in `models`. The list: {}",
                spec.models.join(", ")
            ));
        }
    }
    let mut known = spec.known_models();
    known.sort();
    let named = spec.model_effort.keys().chain(spec.model_efforts.keys());
    if let Some(key) = named
        .into_iter()
        .find(|key| !known.is_empty() && !known.contains(key))
    {
        return refuse(format!(
            "`{key}` is an unknown model. Check the model id (for Antigravity: `agy models`). \
             Defined: {}",
            known.join(", ")
        ));
    }
    for (model, effort) in &spec.model_effort {
        let allowed = spec.efforts_for(Some(model));
        if allowed.is_empty() {
            return refuse(format!(
                "`model_effort.\"{model}\" = \"{effort}\"` but this model accepts no effort at all \
                 (`model_efforts` is empty)."
            ));
        }
        if !allowed.contains(effort) {
            return refuse(format!(
                "`model_effort.\"{model}\" = \"{effort}\"` is invalid. This model accepts: {}",
                allowed.join(", ")
            ));
        }
    }
    Ok(())
}

/// `computer_task_agent`, `_model` and `_effort` belong together: a change of
/// the first alone would fail only when a task starts, months later.
fn check_computer_task(
    desktop: &DesktopSpec,
    agents: &IndexMap<String, AgentSpec>,
) -> Result<(), String> {
    let name = &desktop.computer_task_agent;
    if name.is_empty() {
        return Ok(());
    }
    let Some(spec) = agents.get(name) else {
        return Err(format!(
            "`computer_task_agent = \"{name}\"` but there is no such [agents.*] block. Defined: {}",
            or_dash(agents.keys().map(String::as_str))
        ));
    };
    if !spec.enabled {
        return Err(format!(
            "`computer_task_agent = \"{name}\"` is disabled (`enabled = false`), so computer_task \
             can never run."
        ));
    }
    let model = &desktop.computer_task_model;
    if !model.is_empty() && !spec.known_models().contains(model) {
        return Err(format!(
            "`computer_task_model = \"{model}\"` is not a model of `{name}`. Selectable: {}. If you \
             changed the agent, change the model too (or leave it empty to use the agent's own \
             default).",
            or_dash(spec.models.iter().map(String::as_str))
        ));
    }
    let model = if model.is_empty() {
        &spec.default_model
    } else {
        model
    };
    let allowed = spec.efforts_for(Some(model.as_str()).filter(|model| !model.is_empty()));
    let effort = &desktop.computer_task_effort;
    if !effort.is_empty() && !allowed.is_empty() && !allowed.contains(effort) {
        return Err(format!(
            "`computer_task_effort = \"{effort}\"` is invalid for this model. Accepted: {}",
            allowed.join(", ")
        ));
    }
    Ok(())
}

/// The range of a number: the lowest and the highest value, whether 0 means
/// "off" below the lowest, and the unit.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Bounds {
    pub low: i64,
    pub high: Option<i64>,
    pub zero_is_off: bool,
    pub unit: &'static str,
}

impl Bounds {
    const fn new(low: i64, high: Option<i64>, zero_is_off: bool, unit: &'static str) -> Self {
        Self {
            low,
            high,
            zero_is_off,
            unit,
        }
    }

    #[must_use]
    pub fn contains(&self, value: i64) -> bool {
        (self.zero_is_off && value == 0)
            || (value >= self.low && self.high.is_none_or(|high| value <= high))
    }

    /// `10 s to 600 s`, `0 (off) or 10 s and more`.
    #[must_use]
    pub fn describe(&self) -> String {
        let with_unit = |value: i64| format!("{value} {}", self.unit).trim_end().to_owned();
        let span = self.high.map_or_else(
            || format!("{} and more", with_unit(self.low)),
            |high| format!("{} to {}", with_unit(self.low), with_unit(high)),
        );
        if self.zero_is_off {
            format!("0 (off) or {span}")
        } else {
            span
        }
    }
}

/// Every number with a range. The loader enforces these and the editor shows
/// them; an MCP call may not take more than 110 s, and a double click's two
/// presses must fit in 400 ms.
pub const BOUNDS: [(&str, Bounds); 26] = [
    (
        "files.link_ttl_seconds",
        Bounds::new(10, Some(3600), false, "s"),
    ),
    (
        "files.upload_max_mb",
        Bounds::new(1, Some(16384), false, "MB"),
    ),
    (
        "files.download_max_mb",
        Bounds::new(1, Some(16384), false, "MB"),
    ),
    (
        "desktop.unlock_idle_seconds",
        Bounds::new(10, None, true, "s"),
    ),
    (
        "desktop.batch_budget_seconds",
        Bounds::new(1, Some(105), false, "s"),
    ),
    ("desktop.batch_max_actions", Bounds::new(1, None, false, "")),
    (
        "desktop.pointer_speed",
        Bounds::new(200, Some(100_000), true, "px/s"),
    ),
    (
        "desktop.pointer_move_max_ms",
        Bounds::new(20, Some(5000), false, "ms"),
    ),
    (
        "desktop.click_hold_ms",
        Bounds::new(0, Some(150), false, "ms"),
    ),
    (
        "desktop.hold_max_seconds",
        Bounds::new(5, Some(3600), true, "s"),
    ),
    (
        "desktop.computer_task_max_steps",
        Bounds::new(1, None, false, ""),
    ),
    (
        "desktop.shot_ttl_seconds",
        Bounds::new(10, None, false, "s"),
    ),
    ("desktop.repeat_click_limit", Bounds::new(2, None, true, "")),
    (
        "desktop.screenshot_scale_long_edge",
        Bounds::new(320, None, true, "px"),
    ),
    (
        "desktop.screenshot_max_pixels",
        Bounds::new(320 * 180, None, true, "px"),
    ),
    (
        "desktop.screen_buffer_seconds",
        Bounds::new(5, Some(300), true, "s"),
    ),
    (
        "desktop.screen_buffer_fps",
        Bounds::new(1, Some(30), false, "fps"),
    ),
    (
        "desktop.screen_buffer_max_mb",
        Bounds::new(16, Some(2048), false, "MB"),
    ),
    (
        "desktop.recording_max_minutes",
        Bounds::new(1, Some(30), false, "min"),
    ),
    (
        "desktop.recording_max_mb",
        Bounds::new(64, Some(16384), false, "MB"),
    ),
    (
        "desktop.recording_total_max_mb",
        Bounds::new(256, Some(1_048_576), false, "MB"),
    ),
    (
        "desktop.recording_min_free_mb",
        Bounds::new(128, Some(1_048_576), false, "MB"),
    ),
    (
        "desktop.recording_fps",
        Bounds::new(0, Some(60), false, "fps"),
    ),
    (
        "desktop.recording_long_fps",
        Bounds::new(1, Some(60), false, "fps"),
    ),
    (
        "desktop.export_max_mb",
        Bounds::new(16, Some(16384), false, "MB"),
    ),
    (
        "desktop.export_embed_max_mb",
        Bounds::new(1, Some(64), false, "MB"),
    ),
];

/// Refuses a number of `[name]` outside its range.
fn check_bounds(name: &str, value: impl Fn(&str) -> i64) -> Result<(), String> {
    let own = BOUNDS.iter().filter_map(|(key, bounds)| {
        let (section, key) = key.split_once('.')?;
        (section == name).then_some((key, bounds))
    });
    for (key, bounds) in own {
        let value = value(key);
        if !bounds.contains(value) {
            return Err(format!("`{key}` ({value}) must be {}.", bounds.describe()));
        }
    }
    Ok(())
}

fn read_desktop(raw: &Table, agents: &IndexMap<String, AgentSpec>) -> Result<DesktopSpec, String> {
    let table = section(raw, "desktop");
    let mut desktop = DesktopSpec::read(&table)?;
    let blocked = desktop
        .gui_launch_blocklist
        .iter()
        .map(|name| name.trim().to_owned());
    desktop.gui_launch_blocklist = blocked.filter(|name| !name.is_empty()).collect();
    for name in [&mut desktop.export_encoder, &mut desktop.ocr_languages] {
        *name = name.trim().to_owned();
    }
    let numbers: IndexMap<_, _> = DesktopSpec::settings()
        .into_iter()
        .filter_map(|(key, _, default)| {
            let value = table.get(key).unwrap_or(&default);
            Some((key, i64::read(value, key).ok()?))
        })
        .collect();
    check_bounds("desktop", |key| numbers[key])?;
    if !EXPORT_ENCODERS.contains(&desktop.export_encoder.as_str()) {
        return Err(format!(
            "`export_encoder` ({}) must be one of: {}.",
            quoted(&desktop.export_encoder),
            EXPORT_ENCODERS.join(", ")
        ));
    }
    if desktop.unlock_default_minutes > desktop.unlock_max_minutes {
        return Err(format!(
            "`unlock_default_minutes` ({}) must not exceed `unlock_max_minutes` ({}).",
            desktop.unlock_default_minutes, desktop.unlock_max_minutes
        ));
    }
    let is_code =
        |code: &str| !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_');
    if !desktop.ocr_languages.split('+').all(is_code) {
        return Err(format!(
            "`ocr_languages` ({}) must be tesseract language codes joined with `+` (for example: \
             eng+deu).",
            quoted(&desktop.ocr_languages)
        ));
    }
    check_computer_task(&desktop, agents)?;
    Ok(desktop)
}

fn read_native(raw: &Table, warnings: &mut Vec<String>) -> Result<NativeSpec, String> {
    let table = section(raw, "native");
    let mut choice = |key: &str| {
        let value = get(&table, key, String::from("auto"))?
            .trim()
            .to_lowercase();
        match value.as_str() {
            "auto" | "rust" => Ok(value),
            "python" => {
                // Told, never refused: the rest of pcbridge must keep working.
                warnings.push(format!(
                    "[native] {key} = \"python\" is no longer supported: pcbridge removed the \
                     Python desktop paths after 2.8 and uses the native helper; set it to \"auto\" \
                     or delete the line"
                ));
                Ok("auto".into())
            }
            _ => Err(format!(
                "`{key}` ({}) must be auto or rust (both mean the native helper).",
                quoted(&value)
            )),
        }
    };
    Ok(NativeSpec {
        capture: choice("capture")?,
        input: choice("input")?,
        accessibility: choice("accessibility")?,
        binary_path: Some(get(&table, "binary_path", String::new())?.trim())
            .filter(|path| !path.is_empty())
            .map(paths::expand),
    })
}

fn read_profile(raw: &Table, key: &str) -> Result<String, String> {
    let (default, choices, hint): (_, &[&str], _) = if key == "remote_profile" {
        (
            "same",
            &REMOTE_TOOL_PROFILES,
            "\"same\" to follow `profile`",
        )
    } else {
        ("full", &TOOL_PROFILES, "\"full\" for every tool")
    };
    let value = get(&section(raw, "tools"), key, String::from(default))?;
    let value = value.trim().to_lowercase();
    if !choices.contains(&value.as_str()) {
        return Err(format!(
            "`{key} = {}` is not one of {}. Use {hint}.",
            quoted(&value),
            choices.join(", ")
        ));
    }
    Ok(value)
}

fn read_keep_awake(raw: &Table) -> Result<bool, String> {
    match section(raw, "power").get("keep_awake") {
        None => Ok(false),
        Some(Value::Boolean(on)) => Ok(*on),
        Some(other) => Err(format!(
            "`keep_awake = {}` must be true or false.",
            shown(other)
        )),
    }
}

/// The file as it is now; none when it cannot be read.
fn current(path: &Path) -> Option<Table> {
    fs::read_to_string(path).ok()?.parse().ok()
}

/// `[power] keep_awake` as the file has it now, for the running daemon. None
/// when that is unknown: the caller keeps what it had.
#[must_use]
pub fn keep_awake_now(path: &Path) -> Option<bool> {
    read_keep_awake(&current(path)?).ok()
}

fn variable(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// `[auth] password` as the file has it now, for the running daemon; the
/// environment wins as it does in `load`.
#[must_use]
pub fn password_now(path: &Path) -> Option<String> {
    variable("PCBRIDGE_PASSWORD").or_else(|| {
        let raw = current(path)?;
        match section(&raw, "auth").get("password") {
            None => Some(String::new()),
            Some(value) => value.as_str().map(String::from),
        }
    })
}

/// The grant, the jobs and the audit log are kept there: a full or read-only
/// disk is one line now and not a failure in the middle of a job.
fn ensure_writable(state: &Path) -> Result<(), String> {
    let jobs = state.join("jobs");
    let probe = jobs.join(format!(".write-probe-{}", std::process::id()));
    let written = fs::create_dir_all(&jobs).and_then(|()| fs::write(&probe, b"x"));
    let _ = fs::remove_file(&probe);
    written.map_err(|error| {
        format!(
            "The state directory {0} cannot be written ({1}). pcbridge keeps its grant, job \
             records and audit log there. Free disk space or fix its permissions (chmod 700 {0}), \
             then start pcbridge again.",
            state.display(),
            oscompat::reason(&error)
        )
    })
}

/// Reads and checks the config, or says what to fix. Without `check_state` the
/// state directory is neither made nor tried: checking a file must not create
/// a directory the user only typed.
pub fn load(explicit: Option<&str>, check_state: bool) -> Result<Config, String> {
    let (path, kind) = locate(explicit)?;
    let source = fs::read_to_string(&path).map_err(|error| {
        let reason = oscompat::reason(&error);
        format!("Cannot read the config file {}: {reason}.", path.display())
    })?;
    let config = check(&source, &path, kind)?;
    if check_state {
        ensure_writable(&config.state_dir)?;
    }
    Ok(config)
}

/// The config this text would be as the file at `path`.
pub fn check(source: &str, path: &Path, source_kind: Source) -> Result<Config, String> {
    let file = path.display().to_string();
    let file = file.as_str();
    let mut raw: Table = source.parse().map_err(|error| {
        let error = syntax_error(source, &error);
        format!("{file} is not valid TOML: {error}. Fix that line and restart pcbridge.")
    })?;
    let mut warnings = unknown_keys(&raw);
    if let Some(problem) = oscompat::private_problem(path) {
        warnings.push(format!(
            "{file} holds the password and static token but is readable by other users \
             ({problem}); run `pcbridge doctor --fix` or `chmod 600 {file}`."
        ));
    }
    if source_kind == Source::Legacy {
        warnings.push(format!(
            "Using the legacy config file {file}; run `pcbridge setup` to move it to {}.",
            paths::config_file().display()
        ));
    }
    let version = file_version(&raw);
    for (_, name, key, value) in PINNED.into_iter().filter(|pinned| pinned.0 > version) {
        let table = raw
            .entry(name)
            .or_insert_with(|| Value::Table(Table::new()));
        if let Some(table) = table.as_table_mut() {
            table.entry(key).or_insert_with(|| literal(value));
        }
    }
    if version > VERSION {
        warnings.push(format!(
            "{file} has config_version {version}, newer than this pcbridge understands \
             ({VERSION}); unknown settings are ignored."
        ));
    }
    let at = |section: &'static str| move |error: String| format!("[{section}] ({file}): {error}");
    let top = |error: String| format!("{file}: {error}");
    let (auth, limits) = (section(&raw, "auth"), section(&raw, "limits"));

    // It belongs in [server], but every other setting of the server is at the
    // top, so it is read there too.
    let server = section(&raw, "server");
    let inline = server
        .get("inline_images")
        .or_else(|| raw.get("inline_images"));
    let inline_images = inline.map_or("true".into(), |value| text(value).trim().to_lowercase());
    if !["auto", "true", "false"].contains(&inline_images.as_str()) {
        return Err(at("server")(format!(
            "`inline_images` = {} is invalid. Valid values: true (default), false, \"auto\" (on for \
             local sessions, off over HTTP).",
            quoted(&inline_images)
        )));
    }

    let secret = |name: &str, key: &str| match variable(name) {
        Some(value) => Ok(value),
        None => get(&auth, key, String::new()).map_err(at("auth")),
    };
    let password = secret("PCBRIDGE_PASSWORD", "password")?;
    let static_token = secret("PCBRIDGE_STATIC_TOKEN", "static_token")?;
    let public_url = match variable("PCBRIDGE_PUBLIC_URL") {
        Some(url) => url,
        None => get(&raw, "public_url", String::new()).map_err(top)?,
    };
    let public_url = public_url.trim_end_matches('/').to_owned();
    if public_url.is_empty() {
        return Err(top(
            "`public_url` is required (for local use: http://localhost:8765).".into(),
        ));
    }
    if !public_url.starts_with("https://") && !public_url.contains("localhost") {
        return Err(top(
            "`public_url` must start with https:// (remote OAuth clients require \
                        HTTPS), or point at localhost."
                .into(),
        ));
    }
    // No password means no remote access. A hash says nothing about its length.
    let long = hashing::is_password_hash(&password) || password.chars().count() >= 12;
    if !password.is_empty() && !long {
        return Err(top(
            "`auth.password` must be at least 12 characters. Pick a long, unguessable one.".into(),
        ));
    }
    let plain = hashing::plaintext_keys(source);
    if !plain.is_empty() {
        warnings.push(format!(
            "{file} holds `auth.{}` in plaintext; the daemon replaces them with hashes when it \
             starts (`pcbridge doctor --fix` does it now).",
            plain.join("` and `auth.")
        ));
    }

    let mut agents = IndexMap::new();
    for (name, value) in section(&raw, "agents") {
        let table = value.as_table().cloned().unwrap_or_default();
        let spec = AgentSpec::read(&table)
            .map_err(|error| format!("[agents.{name}] ({file}): {error}"))?;
        check_agent(&name, &spec, path)?;
        agents.insert(name, spec);
    }
    let default_agent = get(&raw, "default_agent", String::from("claude")).map_err(top)?;
    if !agents.is_empty() && !agents.contains_key(&default_agent) {
        return Err(format!(
            "`default_agent = \"{default_agent}\"` but there is no such [agents.*] block. Defined \
             agents: {}",
            or_dash(agents.keys().map(String::as_str))
        ));
    }
    let desktop = read_desktop(&raw, &agents).map_err(at("desktop"))?;
    let native = read_native(&raw, &mut warnings).map_err(at("native"))?;

    let files = section(&raw, "files");
    let file_number = |key: &str, default: i64| match files.get(key) {
        None => Ok(default),
        Some(Value::Integer(number)) => Ok(*number),
        Some(other) => Err(at("files")(format!(
            "`{key} = {}` must be a whole number.",
            shown(other)
        ))),
    };
    let link_ttl_seconds = file_number("link_ttl_seconds", 300)?;
    let upload_max_mb = file_number("upload_max_mb", 512)?;
    let download_max_mb = file_number("download_max_mb", 2048)?;
    check_bounds("files", |key| match key {
        "link_ttl_seconds" => link_ttl_seconds,
        "upload_max_mb" => upload_max_mb,
        _ => download_max_mb,
    })
    .map_err(at("files"))?;
    let shell_program = match section(&raw, "shell").get("program") {
        None => String::new(),
        Some(Value::String(program)) => program.trim().to_owned(),
        Some(other) => {
            return Err(at("shell")(format!(
                "`program = {}` must be a string.",
                shown(other)
            )));
        }
    };

    let places = section(&raw, "paths");
    let place = |key: &str| get(&places, key, String::new()).map_err(at("paths"));
    let state_dir = match place("state_dir")? {
        set if set.is_empty() => paths::state_home(),
        set => paths::expand(&set),
    };
    let default_workdir = match place("default_workdir")? {
        set if set.is_empty() => paths::home(),
        set => paths::expand(&set),
    };
    let seconds = |key: &str, default: i64| get(&auth, key, default).map_err(at("auth"));
    let limit = |key: &str, default: i64| get(&limits, key, default).map_err(at("limits"));
    let port = get(&raw, "port", 8765).map_err(top)?;
    Ok(Config {
        public_url,
        host: get(&raw, "host", String::from("127.0.0.1")).map_err(top)?,
        port: u16::try_from(port)
            .map_err(|_| top(format!("`port` ({port}) must be between 0 and 65535.")))?,
        mcp_path: get(&raw, "mcp_path", String::from("/mcp")).map_err(top)?,
        password,
        static_token,
        access_token_ttl: seconds("access_token_ttl", 43200)?,
        refresh_token_ttl: seconds("refresh_token_ttl", 7_776_000)?,
        auth_code_ttl: seconds("auth_code_ttl", 300)?,
        max_failed_attempts: seconds("max_failed_attempts", 8)?,
        lockout_seconds: seconds("lockout_seconds", 900)?,
        manual_redirect: variable("PCBRIDGE_MANUAL_REDIRECT").is_some()
            || auth.get("manual_redirect").is_some_and(truth),
        default_workdir,
        state_dir,
        max_output_chars: limit("max_output_chars", 12000)?,
        default_job_timeout: limit("default_job_timeout", 1800)?,
        max_sync_timeout: limit("max_sync_timeout", 120)?,
        audit_max_bytes: limit("audit_max_bytes", 5_000_000)?,
        link_ttl_seconds,
        upload_max_mb,
        download_max_mb,
        tools_profile: read_profile(&raw, "profile").map_err(at("tools"))?,
        remote_tools_profile: read_profile(&raw, "remote_profile").map_err(at("tools"))?,
        keep_awake: read_keep_awake(&raw).map_err(at("power"))?,
        shell_program,
        inline_images,
        agents,
        default_agent,
        desktop,
        native,
        source_kind,
        config_version: version,
        warnings,
        source_path: path.into(),
    })
}

/// `load` for the daemon: the file's plaintext secrets are stored as hashes
/// first. A file that cannot be written still loads and says so. Returns the
/// `[auth]` keys that were hashed as well.
pub fn load_hardened(explicit: Option<&str>) -> Result<(Config, Vec<String>), String> {
    let hashed = locate(explicit)
        .ok()
        .map(|(path, _)| hashing::harden_file(&path));
    let mut config = load(explicit, true)?;
    let keys = match hashed {
        Some(Ok(keys)) => keys,
        Some(Err(error)) => {
            config.warnings.push(format!(
                "could not store the secrets of the config file as hashes ({}); they stay in \
                 plaintext until it can be written.",
                oscompat::reason(&error)
            ));
            Vec::new()
        }
        None => Vec::new(),
    };
    Ok((config, keys))
}
