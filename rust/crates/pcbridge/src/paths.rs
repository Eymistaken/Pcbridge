//! Where pcbridge keeps its files: one place that knows the XDG layout.
//!
//!     config   $XDG_CONFIG_HOME/pcbridge/config.toml   (~/.config/pcbridge)
//!     state    $XDG_STATE_HOME/pcbridge                (~/.local/state/pcbridge)
//!     cache    $XDG_CACHE_HOME/pcbridge                (~/.cache/pcbridge)
//!     data     $XDG_DATA_HOME/pcbridge                 (~/.local/share/pcbridge)
//!     runtime  $XDG_RUNTIME_DIR/pcbridge               (mode 0700; the socket)
//!
//! Older pcbridge versions and the GNOME extension read the same places, so
//! none of them moves. Nothing here creates a directory unless asked to.

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use crate::seam;

const APP: &str = "pcbridge";

#[must_use]
pub fn home() -> PathBuf {
    env::home_dir().unwrap_or_else(|| "/".into())
}

fn xdg(variable: &str, fallback: &str) -> PathBuf {
    // The XDG spec says relative values are invalid and must be ignored.
    match env::var_os(variable).map(PathBuf::from) {
        Some(value) if value.is_absolute() => value,
        _ => home().join(fallback),
    }
}

#[must_use]
pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(APP)
}

#[must_use]
pub fn config_file() -> PathBuf {
    config_home().join("config.toml")
}

#[must_use]
pub fn state_home() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join(APP)
}

#[must_use]
pub fn cache_home() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join(APP)
}

#[must_use]
pub fn data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join(APP)
}

#[must_use]
pub fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// The user's runtime directory, or none when there is no usable one.
#[must_use]
pub fn runtime_base() -> Option<PathBuf> {
    if let Some(answer) = seam::replaced("paths.runtime_base", ()) {
        return answer.ok().flatten();
    }
    let set = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let set = set.filter(|path| path.is_absolute());
    set.into_iter()
        .chain([PathBuf::from(format!("/run/user/{}", uid()))])
        .find(|base| {
            let ours = fs::metadata(base).is_ok_and(|info| info.is_dir() && info.uid() == uid());
            let access = rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK;
            ours && rustix::fs::access(base, access).is_ok()
        })
}

/// `$XDG_RUNTIME_DIR/pcbridge`, private to the user. With `create` it is made
/// with mode 0700 and an existing one is tightened to it.
pub fn runtime_dir(create: bool) -> io::Result<PathBuf> {
    let Some(base) = runtime_base() else {
        return Err(io::Error::other(format!(
            "no usable runtime directory: XDG_RUNTIME_DIR is unset or not writable and \
             /run/user/{} does not exist",
            uid()
        )));
    };
    let path = base.join(APP);
    if create {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
    }
    let info = match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => return Ok(path),
        other => other?,
    };
    if !info.is_dir() || info.uid() != uid() {
        let text = format!("{} is not a directory owned by this user", path.display());
        return Err(io::Error::other(text));
    }
    if create && info.permissions().mode() & 0o7777 != 0o700 {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

/// Where the daemon listens for local MCP sessions.
pub fn socket_path() -> io::Result<PathBuf> {
    match env::var_os("PCBRIDGE_SOCKET") {
        Some(path) if !path.is_empty() => Ok(path.into()),
        _ => Ok(runtime_dir(false)?.join("mcp.sock")),
    }
}

/// `~`, `~user` stays, `$NAME` and `${NAME}`; an unknown name stays as it is.
#[must_use]
pub fn expand_vars(text: &str) -> String {
    let text = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", home().display())
        }
        _ => text.to_owned(),
    };
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, length) = if let Some(braced) = after.strip_prefix('{') {
            braced
                .find('}')
                .map_or(("", 0), |end| (&braced[..end], end + 2))
        } else {
            let word = |c: char| c.is_alphanumeric() || c == '_';
            let end = after.find(|c| !word(c)).unwrap_or(after.len());
            (&after[..end], end)
        };
        match env::var(name).ok().filter(|_| !name.is_empty()) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[at..=at + length]),
        }
        rest = &after[length..];
    }
    out + rest
}

/// An absolute path without links or `..`, whether it exists or not.
#[must_use]
pub fn resolve(path: &Path) -> PathBuf {
    let path = env::current_dir().unwrap_or_default().join(path);
    let mut out = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => {
                out.push(name);
                if let Ok(real) = fs::canonicalize(&out) {
                    out = real;
                }
            }
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// A path as it is written in the config file.
#[must_use]
pub fn expand(text: &str) -> PathBuf {
    resolve(Path::new(&expand_vars(text)))
}

/// Where things live that belong to this login only: readable by the user and
/// gone with the session.
#[must_use]
pub fn session_dir() -> PathBuf {
    let set = env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty());
    set.map_or_else(|| "/tmp/pcb".into(), PathBuf::from)
}
