//! What a program is called on this Linux distribution, and how it is
//! installed there.
//!
//! The family comes from `/etc/os-release`: `ID`, then `ID_LIKE`. One that is
//! not known gets the names of Debian. NixOS installs nothing with a command:
//! its names are nixpkgs attributes and its hints lines for configuration.nix.

use std::fs;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::executables::which;
use crate::{command, nixos, seam, shell};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Debian,
    Arch,
    Fedora,
    Nixos,
}

impl Family {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Debian => "Debian",
            Self::Arch => "Arch",
            Self::Fedora => "Fedora",
            Self::Nixos => "NixOS",
        }
    }

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Debian => "debian",
            Self::Arch => "arch",
            Self::Fedora => "fedora",
            Self::Nixos => "nixos",
        }
    }

    /// The package manager, when it is installed here.
    #[must_use]
    pub fn package_manager(self) -> Option<&'static str> {
        let name = match self {
            Self::Debian => "apt-get",
            Self::Arch => "pacman",
            Self::Fedora => "dnf",
            Self::Nixos => "nix-env",
        };
        which(name, None).map(|_| name)
    }
}

/// What pcbridge needs, and the packages that bring it on Debian, Arch, Fedora
/// and NixOS. `a|b` is the first one that the package manager knows.
const PACKAGES: [(&str, [&str; 4]); 11] = [
    ("tmux", ["tmux"; 4]),
    ("wl-clipboard", ["wl-clipboard"; 4]),
    // The clipboard on X11; the native helper runs it.
    ("xclip", ["xclip"; 4]),
    (
        "notify-send",
        ["libnotify-bin", "libnotify", "libnotify", "libnotify"],
    ),
    (
        "script",
        ["bsdutils", "util-linux", "util-linux", "util-linux"],
    ),
    ("gtk-launch", ["libgtk-3-bin", "gtk3", "gtk3", "gtk3"]),
    // The accessibility bus that the native helper reads.
    ("atspi-bus", ["at-spi2-core"; 4]),
    // English comes with it on Debian and Fedora; Arch leaves every language to
    // the user.
    (
        "tesseract",
        [
            "tesseract-ocr",
            "tesseract tesseract-data-eng",
            "tesseract",
            "tesseract",
        ],
    ),
    // The helper links it on X11 too, where Xfce does not bring it (measured).
    // Debian 13 and Ubuntu 24.04 gave it another name.
    (
        "libpipewire",
        [
            "libpipewire-0.3-0t64|libpipewire-0.3-0",
            "libpipewire",
            "pipewire-libs",
            "pipewire",
        ],
    ),
    (
        "native-build",
        [
            "libpipewire-0.3-dev libspa-0.2-dev libclang-dev pkg-config",
            "libpipewire clang pkgconf",
            "pipewire-devel clang-devel pkgconf-pkg-config",
            "pipewire.dev llvmPackages.libclang pkg-config",
        ],
    ),
    ("readelf", ["binutils"; 4]),
];

/// The language of the locale, and tesseract's code for it. English is not
/// here: every tesseract has it.
const LANGUAGES: [(&str, &str); 35] = [
    ("ar", "ara"),
    ("bg", "bul"),
    ("cs", "ces"),
    ("da", "dan"),
    ("de", "deu"),
    ("el", "ell"),
    ("es", "spa"),
    ("fa", "fas"),
    ("fi", "fin"),
    ("fr", "fra"),
    ("he", "heb"),
    ("hi", "hin"),
    ("hr", "hrv"),
    ("hu", "hun"),
    ("id", "ind"),
    ("it", "ita"),
    ("ja", "jpn"),
    ("ko", "kor"),
    ("nb", "nor"),
    ("nl", "nld"),
    ("nn", "nor"),
    ("no", "nor"),
    ("pl", "pol"),
    ("pt", "por"),
    ("ro", "ron"),
    ("ru", "rus"),
    ("sk", "slk"),
    ("sl", "slv"),
    ("sr", "srp"),
    ("sv", "swe"),
    ("th", "tha"),
    ("tr", "tur"),
    ("uk", "ukr"),
    ("vi", "vie"),
    ("zh", "chi_sim"),
];

/// The fields of an os-release file.
#[must_use]
pub fn parse_release(text: &str) -> IndexMap<String, String> {
    let fields = text.lines().filter_map(|line| line.trim().split_once('='));
    let fields = fields.filter(|(key, _)| {
        !key.is_empty()
            && key
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
    });
    fields
        .map(|(key, value)| {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

/// This system's os-release; empty when there is none.
#[must_use]
pub fn release() -> IndexMap<String, String> {
    parse_release(&fs::read_to_string("/etc/os-release").unwrap_or_default())
}

/// The family these fields name, or none.
#[must_use]
pub fn detect(release: &IndexMap<String, String>) -> Option<Family> {
    let field = |name: &str| {
        release
            .get(name)
            .map(|v| v.to_lowercase())
            .unwrap_or_default()
    };
    let ids = format!("{} {}", field("ID"), field("ID_LIKE"));
    let has = |name: &str| ids.split_whitespace().any(|id| id == name);
    if has("nixos") {
        Some(Family::Nixos)
    } else if has("arch") {
        Some(Family::Arch)
    } else if has("fedora") {
        Some(Family::Fedora)
    } else if has("debian") || has("ubuntu") {
        Some(Family::Debian)
    } else {
        None
    }
}

/// Whose package names to use here: those of Debian when it is not known.
#[must_use]
pub fn family() -> Family {
    static KNOWN: OnceLock<Family> = OnceLock::new();
    if let Some(answer) = seam::replaced("distro.family", ()) {
        return answer.unwrap_or(Family::Debian);
    }
    *KNOWN.get_or_init(|| detect(&release()).unwrap_or(Family::Debian))
}

/// The packages that bring these things, each once.
#[must_use]
pub fn packages(needs: &[&str], family: Family) -> Vec<String> {
    let mut out = Vec::new();
    for need in needs {
        let known = PACKAGES.iter().find(|(name, _)| name == need);
        let names = known.map_or(*need, |(_, names)| names[family as usize]);
        for name in names.split_whitespace() {
            let name = if name.contains('|') {
                first_known(name)
            } else {
                name.to_owned()
            };
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The names of everything `packages` knows.
pub fn needs() -> impl Iterator<Item = &'static str> {
    PACKAGES.iter().map(|(name, _)| *name)
}

/// The first of `a|b` that apt knows, or the last one.
fn first_known(names: &str) -> String {
    let names: Vec<&str> = names.split('|').collect();
    let known = names[..names.len() - 1].iter().find(|name| {
        let mut ask = Command::new("apt-cache");
        ask.args(["show", "--no-all-versions", name]);
        command::run(&mut ask, Duration::from_secs(10)).is_ok_and(|done| done.ok())
    });
    (*known.unwrap_or(&names[names.len() - 1])).to_owned()
}

/// The package with one language for tesseract.
#[must_use]
pub fn tesseract_package(language: &str, family: Family) -> String {
    match family {
        Family::Arch => format!("tesseract-data-{language}"),
        // A language of the Nix package's own tesseract.
        Family::Nixos => format!("tesseract-{language}"),
        Family::Fedora => format!("tesseract-langpack-{language}"),
        Family::Debian => format!("tesseract-ocr-{}", language.replace('_', "-")),
    }
}

/// tesseract's code for the language of a locale: `tr` is `tur`.
#[must_use]
pub fn tesseract_language(locale: &str) -> Option<&'static str> {
    let locale = locale.to_lowercase();
    LANGUAGES
        .iter()
        .find(|(name, _)| *name == locale)
        .map(|(_, code)| *code)
}

/// The command that installs these packages and does not ask again: the plan
/// has asked.
#[must_use]
pub fn install_argv(names: &[String], family: Family) -> Vec<String> {
    let start: &[&str] = match family {
        Family::Arch => &["sudo", "pacman", "-S", "--needed", "--noconfirm"],
        Family::Fedora => &["sudo", "dnf", "install", "-y"],
        Family::Debian | Family::Nixos => &["sudo", "apt-get", "install", "-y"],
    };
    start
        .iter()
        .map(|word| (*word).to_owned())
        .chain(names.iter().cloned())
        .collect()
}

/// How a person installs these things here. `raw` are names that are already
/// this distribution's, such as a tesseract language.
#[must_use]
pub fn install_command(needs: &[&str], raw: &[String], family: Family) -> String {
    let mut names = packages(needs, family);
    names.extend(
        raw.iter()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect::<Vec<_>>(),
    );
    let start = match family {
        Family::Nixos => {
            let rebuild = nixos::install_argv(&names).map(|argv| shell::join(&argv));
            return rebuild.unwrap_or_else(|| nixos::system_packages_hint(&names));
        }
        Family::Arch => "sudo pacman -S --needed",
        Family::Fedora => "sudo dnf install",
        Family::Debian => "sudo apt install",
    };
    format!("{start} {}", names.join(" "))
}

/// `install_command` for this system.
#[must_use]
pub fn how_to_install(need: &str) -> String {
    install_command(&[need], &[], family())
}
