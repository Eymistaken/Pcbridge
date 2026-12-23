//! NixOS: pcbridge built by Nix, and the one part that only configuration.nix
//! can do.
//!
//! install.sh builds the release's `pcbridge-vX.Y.Z.nix` into a Nix profile of
//! its own and keeps the file for the next rebuild. The programs and the units
//! lead into that profile, whose path stays the same.
//!
//! /dev/uinput comes from configuration.nix. After a yes, `add_uinput` saves the
//! old file in pcbridge's own folder, puts one module into `imports` and
//! rebuilds; the old file comes back when that fails.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::executables::which;
use crate::{command, install, paths, seam};

/// Where a test can put other files.
struct Places {
    configuration: PathBuf,
    /// NixOS links every udev rule here on a switch.
    rule: PathBuf,
    module: PathBuf,
}

fn places() -> Places {
    let place = |name: &str, usual: &str| -> PathBuf {
        let given = seam::replaced(&format!("nixos.{name}"), ());
        given.and_then(Result::ok).unwrap_or_else(|| usual.into())
    };
    Places {
        configuration: place("configuration", "/etc/nixos/configuration.nix"),
        rule: place("rule", "/etc/udev/rules.d/60-pcbridge-uinput.rules"),
        module: place("module", "/sys/module/uinput"),
    }
}

/// The same rule as in the packages: `uaccess` gives the user at the machine
/// access at once, without a group or a new login (measured).
pub const SNIPPET: &str = r#"# pcbridge: /dev/uinput for the virtual keyboard and pointer
boot.kernelModules = [ "uinput" ];
services.udev.packages = [
  (pkgs.writeTextDir "lib/udev/rules.d/60-pcbridge-uinput.rules"
    ''KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"'')
];"#;

pub const MERGE_NOTE: &str = "If configuration.nix already sets boot.kernelModules or services.udev.packages, add these \
     values to that list instead: Nix refuses the same option twice in one file.";

/// The same as a module in `imports`: Nix merges the lists of two modules, so it
/// fits a file that has either option.
const MODULE: &str = r#"# Added by pcbridge: /dev/uinput for its virtual keyboard and pointer
({ pkgs, ... }: {
  boot.kernelModules = [ "uinput" ];
  services.udev.packages = [
    (pkgs.writeTextDir "lib/udev/rules.d/60-pcbridge-uinput.rules"
      ''KERNEL=="uinput", GROUP="input", MODE="0660", TAG+="uaccess"'')
  ];
})"#;

/// As root and in one go: a rebuild can take longer than sudo remembers the
/// password, and the old file has to come back when the rule did not arrive.
/// Nothing happens when the file changed while sudo waited.
const REBUILD: &str = r#"trap : INT TERM HUP; cmp -s -- "$2" "$3" || exit 1; cp -- "$1" "$2" && nixos-rebuild switch; code=$?; if [ -e "$4" ]; then udevadm trigger --settle --name-match=uinput; else cp -- "$3" "$2"; fi; exit $code"#;

#[must_use]
pub fn profile() -> PathBuf {
    let given = seam::replaced("nixos.profile", ());
    given
        .and_then(Result::ok)
        .unwrap_or_else(|| paths::data_home().join("nix/profile"))
}

/// The file that the profile was built from.
#[must_use]
pub fn nix_file() -> PathBuf {
    let given = seam::replaced("nixos.nix_file", ());
    given
        .and_then(Result::ok)
        .unwrap_or_else(|| paths::data_home().join("nix/pcbridge.nix"))
}

/// Builds `file` into pcbridge's profile, in the place of what is there.
#[must_use]
pub fn profile_argv(file: &Path, languages: &str) -> Vec<String> {
    let (profile, file) = (profile().display().to_string(), file.display().to_string());
    let argv = [
        "nix-env",
        "-p",
        &profile,
        "-f",
        &file,
        "-i",
        "--argstr",
        "ocrLanguages",
        languages,
    ];
    argv.map(String::from).into()
}

/// The languages of the tesseract on PATH.
#[must_use]
pub fn installed_languages() -> Vec<String> {
    if let Some(answer) = seam::replaced("nixos.installed_languages", ()) {
        return answer.unwrap_or_default();
    }
    if which("tesseract", None).is_none() {
        return Vec::new();
    }
    let said = output(&["tesseract", "--list-langs"], 10);
    let names = said.lines().skip(1).map(str::trim);
    names
        .filter(|name| !name.is_empty() && *name != "osd")
        .map(String::from)
        .collect()
}

/// The languages a rebuild keeps, with these: `eng+tur`.
#[must_use]
pub fn languages(more: &[String]) -> String {
    let mut all = vec!["eng".to_owned()];
    for language in installed_languages()
        .into_iter()
        .chain(more.iter().cloned())
    {
        if !all.contains(&language) {
            all.push(language);
        }
    }
    all.join("+")
}

/// The rebuild that adds these languages for tesseract, `tesseract-tur`. None
/// for anything else and where there is no profile: the rest comes with the
/// package.
#[must_use]
pub fn install_argv(names: &[String]) -> Option<Vec<String>> {
    let more: Option<Vec<String>> = names
        .iter()
        .map(|name| Some(name.strip_prefix("tesseract-")?.to_owned()))
        .collect();
    let more = more.filter(|more| !more.is_empty())?;
    let ours = install::kind() == install::Kind::Nix && nix_file().is_file();
    ours.then(|| profile_argv(&nix_file(), &languages(&more)))
}

/// The lines for configuration.nix that bring these packages.
#[must_use]
pub fn system_packages_hint(names: &[String]) -> String {
    let (languages, mut items): (Vec<&String>, Vec<&String>) = names
        .iter()
        .partition(|name| name.starts_with("tesseract-"));
    let tesseract;
    if !languages.is_empty() {
        let mut quoted = vec!["\"eng\"".to_owned()];
        for language in languages {
            let language = format!("\"{}\"", &language["tesseract-".len()..]);
            if !quoted.contains(&language) {
                quoted.push(language);
            }
        }
        tesseract = format!(
            "(tesseract.override {{ enableLanguages = [ {} ]; }})",
            quoted.join(" ")
        );
        items.push(&tesseract);
    }
    let items: Vec<&str> = items.into_iter().map(String::as_str).collect();
    format!(
        "add to {}: environment.systemPackages = with pkgs; [ {} ]; then run: sudo nixos-rebuild \
         switch",
        places().configuration.display(),
        items.join(" ")
    )
}

/// A word, a sign or a string (as `"`) of Nix code.
struct Word<'a> {
    text: &'a str,
    at: usize,
    /// How many brackets are open around it.
    depth: usize,
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

const OPEN_COMMENT: &str = "a comment in it never ends";
const OPEN_BRACKET: &str = "its brackets do not match";

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip(&mut self, count: usize) {
        for _ in 0..count {
            self.at += self.rest().chars().next().map_or(0, char::len_utf8);
        }
    }

    /// Past the string that starts here.
    fn string(&mut self) -> Result<(), &'static str> {
        let indented = self.rest().starts_with("''");
        let quote = if indented { "''" } else { "\"" };
        self.at += quote.len();
        while !self.rest().is_empty() {
            let rest = self.rest();
            if !indented && rest.starts_with('\\') {
                self.skip(2);
            } else if indented && (rest.starts_with("'''") || rest.starts_with("''$")) {
                self.at += 3;
            } else if indented && rest.starts_with("''\\") {
                self.at += 3;
                self.skip(1);
            } else if rest.starts_with(quote) {
                self.at += quote.len();
                return Ok(());
            } else if rest.starts_with("${") {
                self.at += 2;
                self.code(true)?;
            } else if rest.starts_with("$$") {
                self.at += 2;
            } else {
                self.skip(1);
            }
        }
        Err("a string in it never ends")
    }

    /// The words up to the end, or up to the `}` that ends a `${`. Comments are
    /// left out.
    fn code(&mut self, inside_string: bool) -> Result<Vec<Word<'a>>, &'static str> {
        let mut words = Vec::new();
        let mut depth = 0;
        while let Some(first) = self.rest().chars().next() {
            let (rest, at) = (self.rest(), self.at);
            let is_word = |c: char| c.is_alphanumeric() || "_'-".contains(c);
            if first.is_whitespace() {
                self.skip(1);
                continue;
            }
            if first == '#' {
                self.at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if let Some(comment) = rest.strip_prefix("/*") {
                self.at += 2 + comment.find("*/").ok_or(OPEN_COMMENT)? + 2;
                continue;
            }
            if first == '"' || rest.starts_with("''") {
                words.push(Word {
                    text: "\"",
                    at,
                    depth,
                });
                self.string()?;
                continue;
            }
            if first.is_alphabetic() || first == '_' {
                let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                words.push(Word {
                    text: &rest[..end],
                    at,
                    depth,
                });
                self.at += end;
                continue;
            }
            if ")]}".contains(first) {
                if depth == 0 {
                    self.at += 1;
                    return if inside_string {
                        Ok(words)
                    } else {
                        Err(OPEN_BRACKET)
                    };
                }
                depth -= 1;
            }
            words.push(Word {
                text: &rest[..first.len_utf8()],
                at,
                depth,
            });
            if "([{".contains(first) {
                depth += 1;
            }
            self.skip(1);
        }
        if depth > 0 || inside_string {
            Err(OPEN_BRACKET)
        } else {
            Ok(words)
        }
    }
}

fn module(indent: &str, newline: &str) -> String {
    MODULE
        .lines()
        .map(|line| format!("{indent}{line}{newline}"))
        .collect()
}

/// This configuration.nix with pcbridge's module in its `imports`; the same
/// text when the rule is there already. Only a file of the usual shape is
/// changed: one `{ ... }` of settings at the end, with `imports` as a plain list
/// or without it.
pub fn with_uinput(text: &str) -> Result<String, String> {
    let words = Reader { text, at: 0 }.code(false)?;
    let rule = "lib/udev/rules.d/60-pcbridge-uinput.rules";
    let has_rule = |word: &Word| word.text == "\"" && text[word.at + 1..].starts_with(rule);
    if words.iter().any(has_rule) {
        return Ok(text.into());
    }
    let body = words
        .iter()
        .rposition(|word| word.text == "{" && word.depth == 0);
    let ends = words.last().is_some_and(|word| word.text == "}");
    let body = body
        .filter(|_| ends)
        .ok_or("it does not end with a { ... } of settings")?;
    let before = words[..body]
        .iter()
        .rev()
        .map(|word| word.text)
        .find(|word| *word != "rec");
    if before.is_some_and(|word| ![":", "in", ";"].contains(&word)) {
        return Err("its settings are part of a larger expression".into());
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    for i in body + 1..words.len() {
        let starts = ["{", ";"].contains(&words[i - 1].text);
        if words[i].text != "imports" || words[i].depth != 1 || !starts {
            continue;
        }
        let list: Vec<&str> = words[i + 1..]
            .iter()
            .take(2)
            .map(|word| word.text)
            .collect();
        if list != ["=", "["] {
            return Err("its imports is not a plain list".into());
        }
        let mut ends = words[i + 3..]
            .iter()
            .filter(|word| word.text == "]" && word.depth == 1);
        let end = ends.next().ok_or(OPEN_BRACKET)?.at;
        let line = &text[text[..end].rfind('\n').map_or(0, |at| at + 1)..end];
        let indent = &line[..line.len() - line.trim_start().len()];
        let head = text[..end].trim_end_matches([' ', '\t']);
        let new = module(&format!("{indent}  "), newline);
        return Ok(if head.ends_with('\n') {
            // The ] has a line of its own.
            format!("{head}{new}{}", &text[head.len()..])
        } else {
            format!("{head}{newline}{new}{indent}{}", &text[end..])
        });
    }
    let (head, rest) = text.split_at(words[body].at + 1);
    let rest = rest.strip_prefix(newline).unwrap_or(rest);
    let new = module("    ", newline);
    Ok(format!(
        "{head}{newline}  imports = [{newline}{new}  ];{newline}{rest}"
    ))
}

fn output(argv: &[&str], seconds: u64) -> String {
    let mut command = Command::new(argv[0]);
    let done = command::run(command.args(&argv[1..]), Duration::from_secs(seconds));
    done.map_or_else(|_| String::new(), |done| done.out().trim().to_owned())
}

/// `26.05.4142.a1b2c3d` is a channel's version. A flake has the date there, and
/// pinned sources say `pre-git`.
fn is_channel(version: &str) -> bool {
    let pattern = regex::Regex::new(r"^\d\d\.\d\d(\.|pre|beta)\d{1,7}\.[0-9a-f]+\b");
    pattern.is_ok_and(|pattern| pattern.is_match(version))
}

/// The file that `nixos-rebuild switch` builds this system from. A system built
/// from a flake somewhere else often still has the installer's file, and a
/// switch would replace the whole system with it.
pub fn built_from() -> Result<PathBuf, String> {
    let path = places().configuration;
    let shown = path.display();
    if !path.is_file() {
        return Err(format!("there is no {shown}"));
    }
    let version = output(&["nixos-version"], 30);
    let flake = path
        .parent()
        .is_some_and(|folder| folder.join("flake.nix").is_file());
    if !is_channel(&version) && !flake {
        let version = version.split_whitespace().next().unwrap_or("unknown");
        return Err(format!(
            "this system does not seem to be built from {shown} (its version is {version})"
        ));
    }
    let used = env::var("NIXOS_CONFIG")
        .ok()
        .filter(|used| !used.is_empty());
    let used =
        used.unwrap_or_else(|| output(&["nix-instantiate", "--find-file", "nixos-config"], 30));
    let real = paths::resolve(&path);
    if !used.is_empty() && paths::resolve(Path::new(&used)) != real {
        return Err(format!("this system is built from {used}"));
    }
    if real.starts_with("/nix/store") {
        return Err("it is a link into the Nix store".into());
    }
    Ok(real)
}

/// configuration.nix, its text, and the text with pcbridge's module; or why a
/// person has to do it.
pub fn planned_uinput() -> Result<(PathBuf, String, String), String> {
    if places().rule.exists() {
        return Err(uinput_state().1);
    }
    let path = built_from()?;
    let old = fs::read_to_string(&path).map_err(|error| format!("it cannot be read: {error}"))?;
    let new = with_uinput(&old)?;
    Ok((path, old, new))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The file is as it was; its copy is of no use.
    Unchanged,
    /// The new file is there.
    Changed,
}

/// Adds the module and rebuilds: whether it works now, and what to say. `save`
/// makes the copy, in pcbridge's own folder and never in /etc/nixos; `sudo` runs
/// a command as root; `keep` hears what became of the copy.
pub fn add_uinput(
    save: &mut dyn FnMut(&Path) -> io::Result<PathBuf>,
    sudo: &mut dyn FnMut(&[String]) -> bool,
    keep: &mut dyn FnMut(Outcome),
) -> (bool, String) {
    let places = places();
    let file = places.configuration.display();
    let untouched = |why: String| (false, format!("{file} was not changed: {why}"));
    let (path, old, new) = match planned_uinput() {
        Ok(planned) => planned,
        Err(why) => return untouched(why),
    };
    let folder = match private_folder() {
        Ok(folder) => folder,
        Err(error) => return untouched(error.to_string()),
    };
    let changed = folder.join("configuration.nix");
    let result = (|| {
        fs::write(&changed, &new).map_err(|error| error.to_string())?;
        let mut parse = Command::new("nix-instantiate");
        let parsed = command::run(parse.arg("--parse").arg(&changed), Duration::from_secs(60))
            .map_err(|error| error.to_string())?;
        if !parsed.ok() {
            let said = parsed.err();
            let why = said.lines().map(str::trim).find(|line| !line.is_empty());
            let why = why.unwrap_or_default();
            return Err(format!("Nix cannot read the result. {why}")
                .trim_end()
                .to_owned());
        }
        let saved = save(&path).map_err(|error| error.to_string())?;
        let mut argv: Vec<String> = ["sudo", "sh", "-c", REBUILD, "sh"].map(String::from).into();
        let files = [&changed, &path, &saved, &places.rule];
        argv.extend(files.map(|file| file.display().to_string()));
        Ok(sudo(&argv))
    })();
    let _ = fs::remove_dir_all(&folder);
    let done = match result {
        Ok(done) => done,
        Err(why) => return untouched(why),
    };
    let now = fs::read_to_string(&path).unwrap_or_default();
    if new != old && now == new {
        keep(Outcome::Changed);
    } else {
        keep(Outcome::Unchanged);
        if now == old && old != new {
            return (
                false,
                format!("the change did not take effect; {file} is as it was"),
            );
        }
        if now != old {
            let text = "changed in the meantime, so pcbridge left it alone; try again";
            return (false, format!("{file} {text}"));
        }
    }
    let (works, why) = uinput_state();
    (
        works,
        if works || done {
            why
        } else {
            format!("the rebuild reported a problem: {why}")
        },
    )
}

fn private_folder() -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let folder = env::temp_dir().join(format!("pcbridge-nixos-{}", crate::text::hex(&random)));
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
}

/// How to get /dev/uinput here, in one line for `doctor`.
#[must_use]
pub fn uinput_hint() -> String {
    let lines = SNIPPET
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::trim);
    format!(
        "pcbridge doctor --fix  (adds it to {} after a backup, and rebuilds); by hand: add {} then \
         run: sudo nixos-rebuild switch",
        places().configuration.display(),
        lines.collect::<Vec<_>>().join(" ")
    )
}

/// Whether /dev/uinput can be used, and what is still missing.
#[must_use]
pub fn uinput_state() -> (bool, String) {
    if let Some(answer) = seam::replaced("nixos.uinput_state", ()) {
        return answer.unwrap_or_default();
    }
    let places = places();
    let access = rustix::fs::Access::READ_OK | rustix::fs::Access::WRITE_OK;
    let writable = seam::replaced("nixos.writable", ()).and_then(Result::ok);
    let writable = writable.unwrap_or_else(|| rustix::fs::access("/dev/uinput", access).is_ok());
    if writable {
        return (true, "/dev/uinput is writable by this user".into());
    }
    let missing = if !places.rule.exists() {
        format!(
            "the udev rule is not active yet: add the lines to {}, then run sudo nixos-rebuild \
             switch",
            places.configuration.display()
        )
    } else if !places.module.exists() {
        "the rule is active but the uinput module is not loaded: run sudo modprobe uinput, or \
         reboot"
            .into()
    } else {
        "the rule is active but /dev/uinput is still not writable: log out and in again, so the \
         seat gives this session access"
            .into()
    };
    (false, missing)
}
