//! Installed applications: finding one by its name, starting it, and bringing
//! its window to the front.
//!
//! `bring_to_front` is the one way, for every tool: the compositor raises an
//! open window without a key; nothing happens when the window has the focus
//! already; a closed application is started; and only an open window that the
//! compositor could not raise is looked for in the desktop's search, with keys.
//! That search also finds files, chats and the web, so only the name of an
//! installed application is typed there, and what came to the front is checked
//! by the application and not by its title: a web search opens a tab with
//! exactly the title that was looked for.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Read as _, Seek as _};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::errors::{Category, Code, Error, Result};
use super::provider::{Input, Windows};
use super::session::{Kind, kind};
use super::tree::Window;
use super::{focused, windows};
use crate::executables::which;
use crate::{clock, command, distro, paths, seam, shell, text};

/// Seconds for the search to open, to find something, and for the application
/// to come to the front.
const SEARCH: [f64; 3] = [1.2, 1.5, 3.0];
/// The whole search (measured: 6.9 s, and 1.3 s for the keyboard device).
const SEARCH_COST: f64 = 8.0;
/// How long a window may take to appear, and then to get the focus.
const LAUNCH: f64 = 10.0;
const LAUNCH_FOCUS: f64 = 1.0;
/// Less is not worth starting anything for.
const LAUNCH_COST: f64 = 1.5;
const LAUNCHER_TIMEOUT: Duration = Duration::from_secs(15);

/// One `.desktop` file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its name without `.desktop`.
    pub id: String,
    pub name: String,
    pub hidden: bool,
    /// The name in every language that is known here.
    pub names: Vec<String>,
    /// `GenericName`: weaker, since VS Code's is "Text Editor".
    pub other_names: Vec<String>,
    /// The program of its `Exec`, unless that is one that starts others.
    pub program: String,
}

/// Lower case, without accents, spaces and signs: `Metin Düzenleyici` and
/// `metin duzenleyici` are the same name.
#[must_use]
pub fn plain(text: &str) -> String {
    let letter = |c: char| match c {
        'ı' | 'İ' | 'î' => 'i',
        'ş' | 'Ş' => 's',
        'ğ' | 'Ğ' => 'g',
        'ü' | 'Ü' | 'û' => 'u',
        'ö' | 'Ö' => 'o',
        'ç' | 'Ç' => 'c',
        'â' => 'a',
        'é' => 'e',
        c => c.to_ascii_lowercase(),
    };
    text.chars()
        .map(letter)
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

impl Entry {
    fn has_name(names: &[String], wanted: &str) -> bool {
        names.iter().any(|name| plain(name) == wanted)
    }

    /// `org.gnome.TextEditor` is `TextEditor`.
    fn short_id(&self) -> &str {
        self.id.rsplit('.').next().unwrap_or(&self.id)
    }

    /// Whether this is what the tree calls the application.
    #[must_use]
    pub fn is_app(&self, app: &str) -> bool {
        let app = plain(app);
        let program = plain(&self.program);
        let known = [plain(&self.id), plain(self.short_id()), program.clone()];
        // The windows of gnome-terminal are gnome-terminal-server's.
        let is_longer = program.len() >= 6 && app.starts_with(&program);
        !app.is_empty() && (known.contains(&app) || Self::has_name(&self.names, &app) || is_longer)
    }
}

fn folders() -> Vec<PathBuf> {
    let var = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let home = paths::home().join(".local/share");
    let own = var("XDG_DATA_HOME").map_or_else(|| home.clone(), PathBuf::from);
    let shared = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut all = vec![own];
    all.extend(shared.split(':').map(PathBuf::from));
    all.push("/var/lib/flatpak/exports/share".into());
    all.push(home.join("flatpak/exports/share"));
    let mut found: Vec<PathBuf> = Vec::new();
    for folder in all.into_iter().map(|folder| folder.join("applications")) {
        if folder.is_dir() && !found.contains(&folder) {
            found.push(folder);
        }
    }
    found
}

/// The translations of a gettext catalog.
fn read_catalog(data: &[u8]) -> Option<HashMap<String, String>> {
    let little = data.starts_with(&[0xde, 0x12, 0x04, 0x95]);
    let number = |at: usize| -> Option<usize> {
        let bytes = data.get(at..at + 4)?.try_into().ok()?;
        let number = if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        };
        usize::try_from(number).ok()
    };
    if !little && !data.starts_with(&[0x95, 0x04, 0x12, 0xde]) {
        return None;
    }
    let string = |table: usize, i: usize| -> Option<String> {
        let (length, start) = (number(table + i * 8)?, number(table + i * 8 + 4)?);
        String::from_utf8(data.get(start..start.checked_add(length)?)?.to_vec()).ok()
    };
    let (count, from, to) = (number(8)?, number(12)?, number(16)?);
    let pairs = (0..count.min(100_000)).filter_map(|i| Some((string(from, i)?, string(to, i)?)));
    Some(pairs.collect())
}

type Catalogs = HashMap<String, HashMap<String, String>>;

/// This text in the user's language. Most names are not translated in the
/// `.desktop` file but in the program's catalog, and the user says them in
/// their own language.
fn translate(domain: &str, text: &str) -> Option<String> {
    static CATALOGS: Mutex<Option<Catalogs>> = Mutex::new(None);
    let locales = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].map(env::var);
    let locales = locales
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())?;
    let mut catalogs = CATALOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let catalogs = catalogs.get_or_insert_default();
    let catalog = catalogs.entry(domain.into()).or_insert_with(|| {
        let roots: Vec<PathBuf> = folders()
            .iter()
            .filter_map(|folder| Some(folder.parent()?.join("locale")))
            .collect();
        let names = locales.split(':').flat_map(|locale| {
            let locale = locale.split(['.', '@']).next().unwrap_or(locale).to_owned();
            let language = locale.split('_').next().unwrap_or(&locale).to_owned();
            [locale, language]
        });
        let mut files = names.flat_map(|name| {
            let file = format!("{name}/LC_MESSAGES/{domain}.mo");
            roots
                .iter()
                .map(move |root| root.join(&file))
                .collect::<Vec<_>>()
        });
        files
            .find_map(|file| read_catalog(&fs::read(file).ok()?))
            .unwrap_or_default()
    });
    catalog
        .get(text)
        .filter(|found| !found.is_empty() && *found != text)
        .cloned()
}

/// The words without what comes before the program: variables, `env`, ...
fn without_wrappers(words: &[String]) -> &[String] {
    const WRAPPERS: [&str; 7] = [
        "nohup", "setsid", "exec", "command", "time", "stdbuf", "env",
    ];
    let is_variable = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            let is_name = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
            let starts = name.bytes().next().is_some_and(|b| !b.is_ascii_digit());
            starts && name.bytes().all(is_name)
        })
    };
    let is_field = |word: &str| {
        ["@@", "@@u", "@@U"].contains(&word) || (word.len() == 2 && word.starts_with('%'))
    };
    let start = words.iter().position(|word| {
        !is_field(word) && !is_variable(word) && !WRAPPERS.contains(&file_name(word))
    });
    &words[start.unwrap_or(words.len())..]
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The program of an `Exec` line. One that only starts others has no name of
/// its own: a block on one Flatpak would block them all.
fn program_of(exec: &str) -> String {
    const STARTERS: [&str; 10] = [
        "flatpak", "sh", "bash", "zsh", "python", "python3", "gjs", "wine", "sudo", "pkexec",
    ];
    let words = shell::split(exec);
    let name = without_wrappers(&words)
        .first()
        .map_or("", |word| file_name(word));
    if STARTERS.contains(&name) {
        String::new()
    } else {
        name.into()
    }
}

fn read_entry(id: &str, text: &str) -> Entry {
    let mut entry = Entry {
        id: id.into(),
        ..Entry::default()
    };
    let mut domain = "";
    for line in text.lines() {
        if line.starts_with('[') && !entry.name.is_empty() {
            // The sections after the first are actions.
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "Name" if entry.name.is_empty() => {
                entry.name = value.into();
                entry.names.push(value.into());
            }
            "Exec" if entry.program.is_empty() => entry.program = program_of(value),
            "X-Ubuntu-Gettext-Domain" | "X-GNOME-Gettext-Domain" => domain = value,
            "NoDisplay" | "Hidden" => entry.hidden |= value == "true",
            _ if value.is_empty() => {}
            _ if key.starts_with("Name[") => entry.names.push(value.into()),
            _ if key.starts_with("GenericName") => entry.other_names.push(value.into()),
            _ => {}
        }
    }
    for names in [&mut entry.names, &mut entry.other_names] {
        if !domain.is_empty() {
            let translated: Vec<_> = names
                .iter()
                .filter_map(|name| translate(domain, name))
                .collect();
            names.extend(translated);
        }
        let mut seen: Vec<String> = Vec::new();
        names.retain(|name| {
            let new = !seen.contains(name);
            seen.push(name.clone());
            new
        });
    }
    if entry.name.is_empty() {
        entry.name = id.into();
    }
    entry
}

/// Every installed application. The first folder with an entry wins.
#[must_use]
pub fn installed() -> Vec<Entry> {
    if let Some(answer) = seam::replaced("apps.installed", ()) {
        return answer.unwrap_or_default();
    }
    let mut found: IndexMap<String, Entry> = IndexMap::new();
    for folder in folders() {
        let files = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = files.map(|file| file.path()).collect();
        files.sort();
        for file in files {
            let name = file.file_name().and_then(|name| name.to_str());
            let Some(id) = name.and_then(|name| name.strip_suffix(".desktop")) else {
                continue;
            };
            if found.contains_key(id) {
                continue;
            }
            if let Ok(data) = fs::read(&file) {
                found.insert(id.into(), read_entry(id, &String::from_utf8_lossy(&data)));
            }
        }
    }
    found.into_values().collect()
}

/// The applications that this plain name fits, by how well: its name, its id,
/// a weaker name, a part of one.
fn tiers<'a>(wanted: &'a str, all: &'a [Entry]) -> impl Iterator<Item = Vec<&'a Entry>> {
    let fits: [fn(&str, &Entry) -> bool; 4] = [
        |wanted, entry| Entry::has_name(&entry.names, wanted),
        |wanted, entry| plain(&entry.id).ends_with(wanted),
        |wanted, entry| Entry::has_name(&entry.other_names, wanted),
        |wanted, entry| {
            let has = |name: &String| plain(name).contains(wanted);
            entry.names.iter().any(has) || has(&entry.id)
        },
    ];
    let shown = move |fits: fn(&str, &Entry) -> bool| {
        all.iter()
            .filter(|entry| !entry.hidden && fits(wanted, entry))
            .collect::<Vec<_>>()
    };
    fits.into_iter()
        .map(shown)
        .filter(|tier| !tier.is_empty() && !wanted.is_empty())
}

/// The first application this name fits.
#[must_use]
pub fn find<'a>(name: &str, all: &'a [Entry]) -> Option<&'a Entry> {
    let wanted = plain(name);
    let id = tiers(&wanted, all).next()?.first()?.id.clone();
    all.iter().find(|entry| entry.id == id)
}

/// A name that somebody gave, and what it is here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub text: String,
    /// The one application that it fits.
    pub entry: Option<Entry>,
    /// The names of those it fits equally well.
    pub rivals: Vec<String>,
    all: Vec<Entry>,
}

/// Which application this name means. Two entries with the same name are one
/// application; two with different ones are no answer.
#[must_use]
pub fn resolve(name: &str, all: Vec<Entry>) -> App {
    let wanted = plain(name);
    let mut app = App {
        text: name.into(),
        ..App::default()
    };
    if let Some(tier) = tiers(&wanted, &all).next() {
        let mut names: Vec<String> = Vec::new();
        for entry in &tier {
            if !names.contains(&entry.name) {
                names.push(entry.name.clone());
            }
        }
        if names.len() == 1 {
            app.entry = tier.first().map(|entry| (*entry).clone());
        } else {
            app.rivals = names;
        }
    }
    app.all = all;
    app
}

impl App {
    /// Whether this window is the one that was meant. The title counts for an
    /// application only when the window is no other installed one's:
    /// LibreOffice runs as `soffice`, and a browser tab can have any title.
    #[must_use]
    pub fn is_shown(&self, app: &str, title: &str) -> bool {
        let wanted = plain(&self.text);
        let title = plain(title);
        let Some(entry) = &self.entry else {
            return !wanted.is_empty() && (title.contains(&wanted) || plain(app) == wanted);
        };
        let mut names = entry.names.iter().map(|name| plain(name));
        let named = names.any(|name| !name.is_empty() && title.contains(&name));
        let others = || {
            self.all
                .iter()
                .any(|other| other.id != entry.id && other.is_app(app))
        };
        entry.is_app(app) || (named && !others())
    }
}

/// The programs one part of a command may start.
fn started_by(part: &str) -> Vec<String> {
    let words = shell::split(part);
    let words = without_wrappers(&words);
    let Some(first) = words.first().map(|word| file_name(word)) else {
        return Vec::new();
    };
    let rest: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    let named = match (first, &rest[..]) {
        ("gtk-launch" | "xdg-open" | "kde-open" | "exo-open", [name, ..])
        | ("gio", ["launch" | "open", name, ..]) => Some(*name),
        // `flatpak run --branch=stable dev.vencord.Vesktop`
        ("flatpak", ["run", more @ ..]) => more.iter().find(|word| !word.starts_with('-')).copied(),
        _ => None,
    };
    let named = named.map(|name| file_name(name.trim_end_matches(".desktop")));
    [Some(first), named]
        .into_iter()
        .flatten()
        .map(String::from)
        .collect()
}

/// The application from `blocked` that this shell command starts, if any. One
/// started from the shell belongs to pcbridge's service, ends with it, and often
/// cannot be found by `window_focus` later.
#[must_use]
pub fn blocked_launch(command: &str, blocked: &[String]) -> Option<String> {
    let mut names = blocked
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty());
    if command.is_empty() || names.clone().next().is_none() {
        return None;
    }
    let all = installed();
    let parts = command.split([';', '|', '\n', '&']);
    let started: Vec<String> = parts
        .flat_map(started_by)
        .map(|name| plain(&name))
        .collect();
    names.find_map(|name| {
        let entry = find(name, &all);
        let mut keys = vec![plain(name)];
        if let Some(entry) = entry {
            keys.extend([
                plain(&entry.id),
                plain(entry.short_id()),
                plain(&entry.program),
            ]);
        }
        let is_started = keys
            .iter()
            .any(|key| !key.is_empty() && started.contains(key));
        is_started.then(|| entry.map_or(name, |entry| &entry.name).to_owned())
    })
}

const BACKEND: &str = "desktop.window";

/// Nothing was done: no key was sent and nothing was started.
fn refused(code: Code, message: impl Into<String>, action: impl Into<String>) -> Box<Error> {
    Error::new(code, Category::Accessibility, message)
        .retry()
        .action(action)
        .scope("os.window")
        .backend(BACKEND)
        .state("not_started")
}

/// Something was done and did not lead to what was wanted. Not to be repeated:
/// the search may have opened a tab, or the start a second window.
fn unknown(message: impl Into<String>, action: &str) -> Box<Error> {
    Error::new(Code::ExecutionUnknown, Category::Execution, message)
        .action(action)
        .scope("os.window")
        .backend(BACKEND)
        .state("unknown")
}

const NO_TIME: &str = "desktop.budget";

/// Whether an error says that the time was too short to begin.
#[must_use]
pub fn is_no_time(error: &Error) -> bool {
    error.backend.as_deref() == Some(NO_TIME)
}

/// An error unless `needed` seconds are left. Nothing was done then.
pub fn check_time(deadline: Option<f64>, needed: f64, what: &str) -> Result<()> {
    let Some(left) = deadline.map(|deadline| deadline - clock::monotonic()) else {
        return Ok(());
    };
    if left > 0.0 && left >= needed {
        return Ok(());
    }
    let left = left.max(0.0);
    let message = format!("{what} needs ~{needed:.1} s, {left:.1} s are left; nothing was done");
    Err(Error::new(Code::Timeout, Category::Execution, message)
        .retry()
        .backend(NO_TIME)
        .state("not_started"))
}

fn no_app(app: &App) -> Box<Error> {
    let name = app.text.as_str();
    if !app.rivals.is_empty() {
        let shown = app
            .rivals
            .iter()
            .take(5)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let more = match app.rivals.len().saturating_sub(5) {
            0 => String::new(),
            more => format!(" (+{more})"),
        };
        return refused(
            Code::ElementAmbiguous,
            format!(
                "'{name}' matches more than one application: {shown}{more}. Nothing was started \
                 or searched."
            ),
            "Give the full application name; window_list shows the open windows.",
        );
    }
    let why = if kind() == Kind::Gnome {
        "No key was sent: a name typed into GNOME search that is not an application can open a \
         file, a chat or a web search. Raising a window by its title needs the GNOME Shell \
         extension."
            .into()
    } else {
        format!(
            "No key was sent: {} found no single open window by that name, and a name typed into \
             a desktop search could open a file or a web search.",
            kind().backends().focus_path
        )
    };
    refused(
        Code::TargetMismatch,
        format!(
            "'{name}' is neither the name of an installed application nor one open window that \
             can be raised. {why}"
        ),
        "Look at the open windows with window_list and give the name as shown there; for a closed \
         application give its installed name.",
    )
}

/// The focused window. No window at all is an answer too: after a login or a
/// click on the wallpaper nothing has the focus. Without an answer nothing is
/// done, since what it led to could not be checked.
fn observe(windows: &dyn Windows) -> Result<(String, String)> {
    match windows.focused() {
        Err(error) if error.code == Code::TargetMismatch => Ok(Default::default()),
        Err(error) => {
            let why: String = error.message.chars().take(80).collect();
            let mut error = refused(
                Code::BackendUnavailable,
                format!(
                    "The focused window could not be read ({why}). Since the result could not be \
                     checked, no key was sent and nothing was started."
                ),
                "Check with system_capabilities why accessibility cannot be read.",
            );
            error.category = Category::Capability;
            Err(error)
        }
        focused => focused,
    }
}

fn start(entry: &Entry) -> Result<()> {
    if let Some(answer) = seam::replaced::<()>("apps.start", (entry,)) {
        return answer.map_err(|raised| match raised {
            seam::Raised::Desktop(error) => error,
            seam::Raised::Other(text) => unknown(text, ""),
        });
    }
    if which("gtk-launch", None).is_none() {
        let mut error = refused(
            Code::DependencyMissing,
            "`gtk-launch` is not installed.",
            format!("Install it: {}", distro::how_to_install("gtk-launch")),
        );
        (error.category, error.retryable) = (Category::Capability, false);
        return Err(error);
    }
    // To a file and not a pipe: what gtk-launch starts holds the pipe open,
    // and a cold Flatpak looked like a failure for that (measured).
    let mut said = tempfile()?;
    let mut argv = vec!["gtk-launch".to_owned(), entry.id.clone()];
    if which("systemd-run", None).is_some() {
        argv = in_own_scope(&entry.id, argv);
    }
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let clone = said
        .try_clone()
        .map_err(|error| unknown(error.to_string(), ""))?;
    command.stderr(clone).process_group(0);
    let done = command
        .spawn()
        .and_then(|mut child| command::wait(&mut child, LAUNCHER_TIMEOUT));
    let status = done.map_err(|error| {
        unknown(
            format!("{} could not be started: {error}", entry.name),
            "Check gtk-launch.",
        )
    })?;
    // It is not killed when it is late: the application can be its child.
    let status = status.ok_or_else(|| {
        unknown(
            format!(
                "{} did not start within {} seconds.",
                entry.name,
                LAUNCHER_TIMEOUT.as_secs()
            ),
            "The application may still be opening; look with window_list or screen_capture before \
             starting it again.",
        )
    })?;
    if status.success() {
        return Ok(());
    }
    let mut text = String::new();
    let _ = said.rewind().and_then(|()| said.read_to_string(&mut text));
    let why = text.trim().lines().last().unwrap_or("unknown");
    Err(unknown(
        format!("{} could not be started: {why}", entry.name),
        "Before trying again, check with window_list whether the application opened after all.",
    ))
}

/// A file without a name.
fn tempfile() -> Result<fs::File> {
    let flags = rustix::fs::OFlags::TMPFILE | rustix::fs::OFlags::RDWR;
    let mode = rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR;
    rustix::fs::open(env::temp_dir(), flags, mode)
        .map(fs::File::from)
        .map_err(|error| unknown(format!("no temporary file: {error}"), ""))
}

/// The command in a systemd scope of its own: without one the application would
/// belong to pcbridge's service and end with it (measured).
#[must_use]
pub fn in_own_scope(name: &str, argv: Vec<String>) -> Vec<String> {
    let safe = |c: char| {
        if c.is_ascii_alphanumeric() || "_.:".contains(c) {
            c
        } else {
            '_'
        }
    };
    let name: String = name.chars().map(safe).collect();
    let mut random = [0; 4];
    let _ = getrandom::fill(&mut random);
    let unit = format!("--unit=app-pcbridge-{name}-{}.scope", text::hex(&random));
    let start = [
        "systemd-run",
        "--user",
        "--scope",
        "--collect",
        "--quiet",
        &unit,
    ];
    start.map(String::from).into_iter().chain(argv).collect()
}

/// What came of it: which way, and what to say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub path: &'static str,
    pub note: String,
    pub app: String,
    pub window: String,
}

impl Outcome {
    fn new(path: &'static str, note: String, app: &str, window: &str) -> Self {
        Self {
            path,
            note,
            app: app.into(),
            window: window.into(),
        }
    }
}

/// The application's window, once it is there, and whether it has the focus.
/// Nothing read counts as nothing there yet: a tree can be broken for a moment
/// while an application opens.
fn wait_for(app: &App, windows: &dyn Windows, deadline: Option<f64>) -> Result<(bool, Window)> {
    let began = clock::monotonic();
    let until = began + LAUNCH;
    let until = deadline.map_or(until, |deadline| deadline.min(until));
    let mut listed: Option<(f64, Window)> = None;
    loop {
        let now = clock::monotonic();
        if let Ok((name, title)) = windows.focused()
            && app.is_shown(&name, &title)
        {
            return Ok((
                true,
                Window {
                    app: name,
                    title,
                    ..Window::default()
                },
            ));
        }
        if listed.is_none() {
            let all = windows.list().unwrap_or_default();
            let own = all
                .into_iter()
                .find(|window| app.is_shown(&window.app, &window.title));
            listed = own.map(|window| (now, window));
        }
        if let Some((at, window)) = &listed
            && (now - at >= LAUNCH_FOCUS || now >= until)
        {
            return Ok((false, window.clone()));
        }
        if now >= until {
            let name = app
                .entry
                .as_ref()
                .map_or(app.text.as_str(), |entry| &entry.name);
            return Err(unknown(
                format!(
                    "{name} was started (gtk-launch returned 0) but within {:.0} s its window did \
                     not show up in the accessibility list. The application may still be opening, \
                     may have opened and closed, or may not publish a tree.",
                    now - began
                ),
                "Do not start it again (a second window could open); look with screen_capture or \
                 window_list first.",
            ));
        }
        clock::sleep(0.1)?;
    }
}

/// Starts the application and waits until its window is there: that gtk-launch
/// worked says only that it was asked.
pub fn launch(app: &App, windows: &dyn Windows, deadline: Option<f64>) -> Result<Outcome> {
    let entry = app.entry.as_ref().ok_or_else(|| no_app(app))?;
    check_time(deadline, LAUNCH_COST, &format!("Starting {}", entry.name))?;
    start(entry)?;
    let (has_focus, window) = wait_for(app, windows, deadline)?;
    let state = if has_focus { "focused" } else { "listed" };
    let Window {
        app: name, title, ..
    } = &window;
    let note = format!(
        "{} started, its window is {state}: {name} | {title}",
        entry.name
    );
    Ok(Outcome::new("launch", note, name, title))
}

/// What `bring_to_front` works with.
pub struct Front<'a> {
    pub input: &'a dyn Input,
    pub windows: &'a dyn Windows,
    /// Seconds of `clock::monotonic`: a slow step that would end after it does
    /// not begin.
    pub deadline: Option<f64>,
    /// Asked before the compositor does something; Hyprland needs it.
    pub checkpoint: Option<&'a dyn Fn() -> Result<()>>,
}

fn on_hyprland(target: &str, app: &App, front: &Front) -> Result<Outcome> {
    let checkpoint = front.checkpoint.ok_or_else(|| {
        refused(
            Code::GrantRequired,
            "Hyprland activation requires an admitted desktop write sequence",
            "Open a grant and use window_focus or computer_batch.",
        )
    })?;
    if let Some(Window { app, title, .. }) =
        windows::activate(target, app, checkpoint, front.deadline)?
    {
        let note = format!("{} | {} raised by Hyprland IPC", json!(app), json!(title));
        return Ok(Outcome::new("compositor", note, &app, &title));
    }
    if app.entry.is_none() {
        return Err(no_app(app));
    }
    checkpoint()?;
    let launched = launch(app, front.windows, front.deadline)?;
    let window = windows::activate(target, app, checkpoint, front.deadline)?;
    let window = window.ok_or_else(|| {
        unknown(
            "The application was launched but its Hyprland window could not be selected",
            "Inspect window_list before launching again.",
        )
    })?;
    let note = format!("{}; focus verified by Hyprland IPC", launched.note);
    Ok(Outcome::new("launch", note, &window.app, &window.title))
}

/// Brings this window to the front, or starts the application when it is
/// closed.
pub fn bring_to_front(target: &str, front: &Front) -> Result<Outcome> {
    if plain(target).is_empty() {
        return Err(refused(
            Code::TargetMismatch,
            "`focus` needs a window or application name.",
            "Read window_list and give a name shown there.",
        ));
    }
    let backends = kind().backends();
    if kind() == Kind::Hyprland {
        return on_hyprland(target, &resolve(target, installed()), front);
    }
    if focused::activate(target) {
        let note = format!("{target} raised by {}", backends.focus_path);
        return Ok(Outcome::new("extension", note, "", ""));
    }
    let app = resolve(target, installed());
    let (name, title) = observe(front.windows)?;
    if app.is_shown(&name, &title) {
        let note = format!("{name} | {title} is already focused; no key was sent");
        return Ok(Outcome::new("already", note, &name, &title));
    }
    let entry = app.entry.as_ref().ok_or_else(|| no_app(&app))?;
    let open = front.windows.list().map(|windows| {
        windows
            .iter()
            .any(|window| app.is_shown(&window.app, &window.title))
    });
    if matches!(open, Ok(false)) {
        check_time(
            front.deadline,
            LAUNCH_COST,
            &format!("starting {}", entry.name),
        )?;
        start(entry)?;
        let (has_focus, window) = wait_for(&app, front.windows, front.deadline)?;
        let Window {
            app: name, title, ..
        } = &window;
        if has_focus {
            let note = format!("{} started and focused: {name} | {title}", entry.name);
            return Ok(Outcome::new("launch", note, name, title));
        }
        // It is an open window now.
        if focused::activate(target) {
            let note = format!(
                "{} started and raised by {}",
                entry.name, backends.focus_path
            );
            return Ok(Outcome::new("launch", note, name, title));
        }
    }
    check_time(
        front.deadline,
        SEARCH_COST,
        &format!("the {}", backends.search_path),
    )?;
    search(&app, front)
}

fn escape(input: &dyn Input) {
    // The first empties the search, the second closes it.
    for _ in 0..2 {
        let _ = input.key("Escape").and_then(|()| clock::sleep(0.4));
    }
}

/// The desktop's own search, for an installed application whose window the
/// compositor could not raise.
fn search(app: &App, front: &Front) -> Result<Outcome> {
    let (input, search_path) = (front.input, kind().backends().search_path);
    let key = match kind() {
        Kind::Gnome => "super",
        Kind::Kde => "alt+space",
        kind => {
            return Err(refused(
                Code::Unsupported,
                format!(
                    "{} has no configured desktop-search fallback. No key was sent.",
                    kind.backends().name
                ),
                "Read window_list and select an unambiguous compositor window identity.",
            ));
        }
    };
    input.key(key)?;
    clock::sleep(SEARCH[0])?;
    // One line: a line break is Enter, which opens the first result. As keys,
    // since the overview blocks the clipboard (measured).
    let words = app.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let words: String = words.chars().take(120).collect();
    input.type_text(&words, true, true)?;
    clock::sleep(SEARCH[1])?;
    input.key("Return")?;
    clock::sleep(SEARCH[2])?;
    let name = &app.text;
    match front.windows.focused() {
        Ok((shown, title)) if app.is_shown(&shown, &title) => {
            let note = format!("{shown} | {title} raised ({search_path}, fallback path)");
            Ok(Outcome::new("search", note, &shown, &title))
        }
        Ok((shown, title)) => {
            escape(input);
            Err(unknown(
                format!(
                    "'{name}' could not be raised; {shown} | '{title}' has the focus. \
                     {search_path} may have picked another result (a file, a chat or a web \
                     search)."
                ),
                "See the open windows with window_list; the search may have opened a tab or a \
                 file.",
            ))
        }
        Err(error) => {
            escape(input);
            let why: String = error.message.chars().take(80).collect();
            Err(unknown(
                format!(
                    "searched for '{name}' but the result could not be checked (focus unreadable: \
                     {why})."
                ),
                "Look at the screen: screen_capture. See what opened before searching again.",
            ))
        }
    }
}
