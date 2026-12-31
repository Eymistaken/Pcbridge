//! Finds the agents' programs (claude, codex, agy, ...) wherever they are.
//!
//! A daemon that systemd started does not see the PATH of an interactive
//! shell: nvm, npm's user prefix and bun add their directories in ~/.bashrc.
//! So a bare name is looked up on PATH first and then in the usual places.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths;
use crate::seam;

pub const WELL_KNOWN: [&str; 7] = [
    "~/.local/bin",
    "~/bin",
    "~/.npm-global/bin",
    "~/.bun/bin",
    "~/.cargo/bin",
    "~/.deno/bin",
    "/usr/local/bin",
];

#[must_use]
pub fn is_executable(path: &Path) -> bool {
    path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

/// The numbers in `v22.3.1`, to put the newest node first.
fn version(path: &Path) -> Vec<u64> {
    let name = path.parent().and_then(Path::file_name);
    let name = name.unwrap_or_default().to_string_lossy().into_owned();
    let numbers = name.split(|c: char| !c.is_ascii_digit());
    numbers.filter_map(|number| number.parse().ok()).collect()
}

/// The `bin` folders of nvm's node versions, the current one first.
#[must_use]
pub fn nvm_folders() -> Vec<PathBuf> {
    let root = env::var_os("NVM_DIR").filter(|root| !root.is_empty());
    let root = root.map_or_else(|| paths::home().join(".nvm"), PathBuf::from);
    let versions = fs::read_dir(root.join("versions/node"));
    let versions = versions.into_iter().flatten().flatten();
    let mut versions: Vec<PathBuf> = versions
        .map(|entry| entry.path().join("bin"))
        .filter(|path| path.exists())
        .collect();
    versions.sort_by_key(|path| std::cmp::Reverse(version(path)));
    let current = Some(root.join("current/bin")).filter(|path| path.is_dir());
    current.into_iter().chain(versions).collect()
}

/// `name` on this PATH, or on the process's own one.
#[must_use]
pub fn which(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(answer) = seam::replaced("executables.which", (name,)) {
        return answer.ok().flatten();
    }
    let own = env::var_os("PATH");
    let path = path.or(own.as_deref())?;
    env::split_paths(path)
        .map(|folder| folder.join(name))
        .find(|candidate| is_executable(candidate))
}

/// Where `name` is, or none when it is not installed anywhere known. `path` is
/// the PATH to search first: a client's, when the daemon starts something for it.
#[must_use]
pub fn find(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.contains('/') {
        let path = home_expanded(name);
        return is_executable(&path).then(|| paths::resolve(&path));
    }
    which(name, path).or_else(|| {
        let known = WELL_KNOWN.iter().map(|folder| home_expanded(folder));
        known
            .chain(nvm_folders())
            .map(|folder| folder.join(name))
            .find(|candidate| is_executable(candidate))
    })
}

fn home_expanded(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => paths::home().join(rest),
        None => path.into(),
    }
}

#[must_use]
pub fn not_found(agent: &str, name: &str, config: &Path) -> String {
    format!(
        "Agent '{agent}': the command '{name}' was not found on PATH or in {} or nvm's node \
         versions. Install it, or set its full path as the first element of `command` in \
         [agents.{agent}] of {}.",
        WELL_KNOWN[..4].join(", "),
        config.display()
    )
}
