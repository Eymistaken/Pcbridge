//! The icon in the system tray of KDE Plasma, Hyprland and Xfce. The native
//! helper draws it and says one word for each click; this does what the word
//! says. GNOME and Cinnamon have an icon of pcbridge's own in the panel.

use std::env;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::apps::in_own_scope;
use super::provider::Grants;
use crate::executables::which;
use crate::{command, install, seam};

/// Terminals and what comes between them and the command. The first one that is
/// installed is used.
const TERMINALS: [(&str, &[&str]); 10] = [
    ("xdg-terminal-exec", &[]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("kitty", &[]),
    ("foot", &[]),
    ("alacritty", &["-e"]),
    ("ghostty", &["-e"]),
    ("wezterm", &["start", "--"]),
    ("gnome-terminal", &["--"]),
    ("xterm", &["-e"]),
];

/// The command in the user's terminal: `$TERMINAL`, or the first one there is.
#[must_use]
pub fn in_terminal(argv: &[String]) -> Option<Vec<String>> {
    let own = env::var("TERMINAL").unwrap_or_default();
    let name = own.rsplit('/').next().unwrap_or_default();
    let flags = TERMINALS.iter().find(|(known, _)| *known == name);
    let own = (own.as_str(), flags.map_or(&["-e"][..], |(_, flags)| *flags));
    let mut all = std::iter::once(own)
        .filter(|own| !own.0.is_empty())
        .chain(TERMINALS);
    all.find_map(|(program, flags)| {
        let program = which(program, None)?.display().to_string();
        let flags = flags.iter().map(|flag| (*flag).to_owned());
        Some(
            std::iter::once(program)
                .chain(flags)
                .chain(argv.iter().cloned())
                .collect(),
        )
    })
}

fn open_ui() -> Result<(), String> {
    if let Some(answer) = seam::replaced("tray.open", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let program = install::launcher().display().to_string();
    let argv = in_terminal(&[program]);
    let mut argv = argv.ok_or("No terminal was found. Run `pcbridge` in one.")?;
    if which("systemd-run", None).is_some() {
        // A restart of the daemon must not close this window.
        let name = argv[0].rsplit('/').next().unwrap_or_default().to_owned();
        argv = in_own_scope(&name, argv);
    }
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]).process_group(0);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn tell(text: &str) {
    if seam::replaced::<()>("tray.tell", (text,)).is_some() {
        return;
    }
    let mut notify = Command::new("notify-send");
    let done = command::run(
        notify.args(["-a", "pcbridge", "pcbridge", text]),
        Duration::from_secs(5),
    );
    if let Err(error) = done {
        log::warn!("tray: {text} (not shown: {error})");
    }
}

/// Does what one click asks for. `gate` is the daemon's own.
pub fn act(word: &str, gate: &dyn Grants) {
    let done = match word {
        "open" => open_ui(),
        "lock" => {
            gate.lock();
            Ok(())
        }
        "unlock" => gate
            .unlock(None, "opened from the tray icon", "pcbridge tray")
            .map(drop)
            .map_err(|error| error.message),
        _ => Ok(()),
    };
    if let Err(error) = done {
        log::warn!("tray: {word} failed: {error}");
        tell(&error);
    }
}
