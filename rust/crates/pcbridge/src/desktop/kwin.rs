//! KWin takes screenshots only for programs that a `.desktop` file names.
//! pcbridge's names its native helper and nothing else: naming Python, or a
//! shell, would let everything take screenshots.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::paths;

const SERVICE: &str = "org.kde.KWin.ScreenShot2";
const KEY: &str = "X-KDE-DBUS-Restricted-Interfaces";

/// The file that lets this helper take screenshots.
#[must_use]
pub fn entry(helper: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=pcbridge native helper\nComment=Lets pcbridge \
         take screenshots on KDE Plasma while desktop control is granted\nExec={}\nNoDisplay=true\
         \n{KEY}={SERVICE}\n",
        paths::resolve(helper).display()
    )
}

/// Where KWin looks for applications.
#[must_use]
pub fn folders() -> Vec<PathBuf> {
    let var = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let own = var("XDG_DATA_HOME").map_or_else(|| paths::home().join(".local/share"), Into::into);
    let shared = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let shared = shared
        .split(':')
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    std::iter::once(own)
        .chain(shared)
        .map(|folder| folder.join("applications"))
        .collect()
}

fn names(text: &str, helper: &Path) -> bool {
    let of = |key: &str| {
        let line = text
            .lines()
            .filter_map(|line| line.strip_prefix(key))
            .next_back();
        line.unwrap_or_default().trim_start_matches('=')
    };
    let program = of("Exec").split_whitespace().next();
    let listed = of(KEY).split([',', ';']).any(|name| name.trim() == SERVICE);
    listed && program.is_some_and(|program| paths::resolve(Path::new(program)) == helper)
}

/// The file in `folders` that names this helper.
#[must_use]
pub fn allowing_file(helper: &Path) -> Option<PathBuf> {
    let helper = paths::resolve(helper);
    folders().into_iter().find_map(|folder| {
        let files = fs::read_dir(folder).ok()?.flatten().map(|file| file.path());
        let is_ours = |file: &PathBuf| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("pcbridge") && name.ends_with(".desktop")
        };
        let mut files: Vec<PathBuf> = files.filter(is_ours).collect();
        files.sort();
        files
            .into_iter()
            .find(|file| fs::read_to_string(file).is_ok_and(|text| names(&text, &helper)))
    })
}

#[must_use]
pub fn allows(helper: &Path) -> bool {
    allowing_file(helper).is_some()
}

/// Writes the user's own file: where it is, and whether it changed.
pub fn allow(helper: &Path) -> io::Result<(PathBuf, bool)> {
    let folder = folders().swap_remove(0);
    fs::create_dir_all(&folder)?;
    let file = folder.join("pcbridge-native.desktop");
    let text = entry(helper);
    if fs::read_to_string(&file).is_ok_and(|now| now == text) {
        return Ok((file, false));
    }
    let new = folder.join("pcbridge-native.desktop.tmp");
    fs::write(&new, text)?;
    fs::rename(&new, &file)?;
    Ok((file, true))
}
