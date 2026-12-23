//! The files pcbridge installs: the GNOME extension, the units, the udev rule,
//! the skill. What it only reads itself is compiled in.
//!
//! An installation has them in `share/pcbridge` beside `bin`; a checkout has
//! them where git does.

use std::env;
use std::io;
use std::path::PathBuf;

/// The name everything uses, and where a checkout keeps it.
const ASSETS: [(&str, &str); 6] = [
    (
        "gnome-extension",
        "gnome-extension/pcbridge-gorunur@eymistaken.local",
    ),
    ("cinnamon-applet", "cinnamon-applet/pcbridge@eymistaken"),
    ("systemd", "systemd"),
    ("udev", "packaging/udev"),
    ("modules-load", "packaging/modules-load"),
    ("skills", "skills"),
];

/// The git checkout this program was built in, if it still runs from there.
#[must_use]
pub fn checkout() -> Option<PathBuf> {
    let program = env::current_exe().ok()?.canonicalize().ok()?;
    let root = |path: &&std::path::Path| {
        path.join("rust/Cargo.toml").is_file() && path.join("config.example.toml").is_file()
    };
    program.ancestors().find(root).map(PathBuf::from)
}

fn installed() -> Option<PathBuf> {
    if let Some(path) = env::var_os("PCBRIDGE_ASSETS") {
        return Some(path.into());
    }
    let program = env::current_exe().ok()?.canonicalize().ok()?;
    let share = program.parent()?.parent()?.join("share/pcbridge");
    share.is_dir().then_some(share)
}

/// The path of an asset, for example `systemd/pcbridge.service`.
pub fn path(name: &str) -> io::Result<PathBuf> {
    let (top, rest) = name.split_once('/').unwrap_or((name, ""));
    let missing = |text| io::Error::new(io::ErrorKind::NotFound, text);
    let Some((_, place)) = ASSETS.iter().find(|(asset, _)| *asset == top) else {
        return Err(missing(format!("unknown pcbridge asset: {name}")));
    };
    let places = [
        installed().map(|share| share.join(top)),
        checkout().map(|root| root.join(place)),
    ];
    let places: Vec<PathBuf> = places
        .into_iter()
        .flatten()
        .map(|base| {
            if rest.is_empty() {
                base
            } else {
                base.join(rest)
            }
        })
        .collect();
    if let Some(found) = places.iter().find(|path| path.exists()) {
        return Ok(found.clone());
    }
    let places: Vec<String> = places
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    let places = places.join(", ");
    Err(missing(format!(
        "pcbridge asset {name} is missing; looked in: {places}"
    )))
}
