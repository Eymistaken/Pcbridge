//! How this pcbridge got here, and where its parts are.

use std::env;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::distro::{self, Family};
use crate::{assets, native, paths, seam};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The Debian package.
    Deb,
    /// The Arch package.
    Pacman,
    /// In the user's own folder, by install.sh.
    User,
    /// A checkout.
    Git,
    /// Built by Nix.
    Nix,
    /// Somewhere else.
    Other,
}

/// The folder with `bin`, `lib` and `share` of this pcbridge.
#[must_use]
pub fn prefix() -> PathBuf {
    if let Some(Ok(prefix)) = seam::replaced("install.prefix", ()) {
        return prefix;
    }
    let program = env::current_exe().and_then(|program| program.canonicalize());
    let prefix = program
        .ok()
        .and_then(|program| Some(program.parent()?.parent()?.to_owned()));
    prefix.unwrap_or_else(|| "/".into())
}

/// Where install.sh puts it.
#[must_use]
pub fn user_prefix() -> PathBuf {
    paths::data_home().join("app")
}

#[must_use]
pub fn kind() -> Kind {
    if let Some(answer) = seam::replaced("install.kind", ()) {
        return answer.unwrap_or(Kind::Other);
    }
    let prefix = prefix();
    if prefix.starts_with("/usr") {
        return if distro::family() == Family::Arch {
            Kind::Pacman
        } else {
            Kind::Deb
        };
    }
    if prefix == paths::resolve(&user_prefix()) {
        return Kind::User;
    }
    if assets::checkout().is_some() {
        return Kind::Git;
    }
    if prefix.starts_with("/nix/store") {
        Kind::Nix
    } else {
        Kind::Other
    }
}

/// The path that stays the same: clients and units run this one, and an update
/// changes only what it leads to.
#[must_use]
pub fn launcher() -> PathBuf {
    match kind() {
        Kind::Deb | Kind::Pacman => "/usr/bin/pcbridge".into(),
        Kind::User | Kind::Nix => paths::home().join(".local/bin/pcbridge"),
        Kind::Git | Kind::Other => env::current_exe().unwrap_or_else(|_| "pcbridge".into()),
    }
}

/// How this installation gets a native helper, in one sentence.
#[must_use]
pub fn helper_remedy(kind: Kind, has_cargo: bool) -> String {
    let target = seam::replaced("native.target", ()).and_then(Result::ok);
    if target
        .unwrap_or_else(|| native::TARGET.map(String::from))
        .is_none()
    {
        let arch = rustix::system::uname();
        return format!(
            "no native helper is built for {} (release builds are x86_64 only), so desktop control \
             is not available here",
            arch.machine().to_string_lossy()
        );
    }
    match kind {
        Kind::Deb | Kind::Pacman => {
            "reinstall the pcbridge package: it carries the native helper".into()
        }
        Kind::Nix => "rebuild pcbridge with Nix (`pcbridge upgrade`, or install.sh again): the \
                      package carries the native helper"
            .into(),
        Kind::Git if has_cargo => "build it with scripts/build-native.sh, or let `pcbridge doctor \
                                   --fix` download the release's prebuilt helper"
            .into(),
        _ => "`pcbridge doctor --fix` downloads the release's prebuilt helper".into(),
    }
}
