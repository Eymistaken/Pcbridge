//! Where the native helper is. PATH is never searched: what gets the virtual
//! keyboard is this installation's own program or the one the user named.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use regex::bytes::Regex;

use crate::assets;
use crate::config::NativeSpec;
use crate::desktop::errors::{Category, Code, Error, Result};
use crate::executables::{is_executable, which};
use crate::install;
use crate::paths;
use crate::seam;

pub const TARGET: Option<&str> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("x86_64-unknown-linux-gnu")
} else {
    None
};

fn missing(message: String, action: &str) -> Box<Error> {
    Error::new(Code::NativeNotFound, Category::Ipc, message)
        .action(action)
        .backend("pcbridge-native")
}

/// The newest glibc a program needs, from the version names in the file, so a
/// helper built on this computer is judged by what it really needs.
#[must_use]
pub fn glibc_needed(path: &Path) -> Option<(u32, u32)> {
    type Known = HashMap<(PathBuf, i64, u64), Option<u32>>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"GLIBC_2\.([0-9]+)").expect("the pattern is valid"));
    let info = fs::metadata(path).ok()?;
    let mut known = KNOWN.lock().ok()?;
    let minor = known
        .entry((path.into(), info.mtime(), info.len()))
        .or_insert_with(|| {
            let raw = fs::read(path).unwrap_or_default();
            let names = NAME.captures_iter(&raw);
            names
                .filter_map(|name| std::str::from_utf8(&name[1]).ok()?.parse().ok())
                .max()
        });
    minor.map(|minor| (2, minor))
}

/// This system's glibc, when it has one.
#[must_use]
pub fn glibc_have() -> Option<(u32, u32)> {
    unsafe extern "C" {
        fn gnu_get_libc_version() -> *const std::ffi::c_char;
    }
    // SAFETY: it returns a text that is always there.
    let version = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) };
    let (major, rest) = version.to_str().ok()?.split_once('.')?;
    let minor = rest.split('.').next()?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Why this helper cannot start on this system's glibc; empty when it can.
#[must_use]
pub fn glibc_shortfall(path: &Path, have: Option<(u32, u32)>) -> String {
    match (glibc_needed(path), have) {
        (Some(need), Some(have)) if have < need => format!(
            "the packaged native helper needs glibc {}.{} and this system has {}.{}, so desktop \
             control cannot use it; a helper built on this machine (scripts/build-native.sh) can \
             be named in [native] binary_path",
            need.0, need.1, have.0, have.1
        ),
        _ => String::new(),
    }
}

/// Where this installation keeps its helper: `lib/pcbridge` beside `bin`, or
/// what `scripts/build-native.sh` built in a checkout.
#[must_use]
pub fn packaged_path() -> Option<PathBuf> {
    #[cfg(feature = "test-harness")]
    if let Some(folder) = env::var_os("PCBRIDGE_TEST_NATIVE_FOLDER") {
        return Some(PathBuf::from(folder).join(TARGET?).join("pcbridge-native"));
    }
    if let Some(checkout) = assets::checkout() {
        return Some(
            checkout
                .join("build/native")
                .join(TARGET?)
                .join("pcbridge-native"),
        );
    }
    let program = env::current_exe().ok()?.canonicalize().ok()?;
    Some(
        program
            .parent()?
            .parent()?
            .join("lib/pcbridge/pcbridge-native"),
    )
}

/// The helper to use: the environment's, the config's, this installation's.
pub fn discover(spec: &NativeSpec) -> Result<PathBuf> {
    if let Some(answer) = seam::replaced("native.discover", spec) {
        return answer.map_err(|raised| match raised {
            seam::Raised::Desktop(error) => error,
            seam::Raised::Other(text) => missing(text, "configure_native_binary"),
        });
    }
    let named = env::var("PCBRIDGE_NATIVE_BIN").unwrap_or_default();
    let named = Some(named.trim())
        .filter(|name| !name.is_empty())
        .map(paths::expand);
    let named = named.map(|path| (path, "environment"));
    let set = spec
        .binary_path
        .as_ref()
        .map(|path| (paths::resolve(path), "configured"));
    if let Some((path, source)) = named.or(set) {
        if is_executable(&path) {
            return Ok(path);
        }
        let text = format!(
            "The native helper is missing or not executable: {}",
            path.display()
        );
        return Err(missing(text, &format!("check_{source}_native_binary")));
    }
    if let Some(path) = packaged_path().filter(|path| is_executable(path)) {
        // Only this one is judged: the user's own is theirs to choose.
        let why = glibc_shortfall(&path, glibc_have());
        if why.is_empty() {
            return Ok(paths::resolve(&path));
        }
        let why = why.replacen('t', "T", 1);
        return Err(missing(format!("{why}."), "build_native_helper"));
    }
    let remedy = install::helper_remedy(install::kind(), which("cargo", None).is_some());
    Err(missing(
        format!(
            "The pcbridge native helper was not found. Desktop control needs it. Fix: {remedy}."
        ),
        "configure_native_binary",
    ))
}
