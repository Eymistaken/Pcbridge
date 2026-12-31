//! Asks KWin about its windows, and to focus one, through a script that KWin
//! runs once (KDE Plasma).
//!
//! `pcbridge-native kwin` reads one request and writes one answer, both JSON:
//!
//! ```text
//! {"cmd": "activate", "target": "kate"} -> {"ok": true, "activated": true, "app": ..., "title": ...}
//! {"cmd": "focused"} -> {"ok": true, "found": true, "app": ..., "title": ..., "geometry": [x, y, w, h]}
//! ```
//!
//! KWin runs what `org.kde.KWin /Scripting loadScript` gives it, and the script
//! answers with `callDBus` to a name that this process owns meanwhile. That
//! takes 1 to 5 ms and needs no permission (measured on Plasma 6.7.5). The script
//! reads the list of windows and sets the active one; it finds a window by the
//! same rules as the GNOME extension (`windowcontrol.js`).

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};
use zbus::blocking::{Connection, connection};

const SCRIPT: &str = include_str!("kwin_script.js");
const LONGEST_TARGET: usize = 200;
const TIMEOUT: Duration = Duration::from_secs(3);

struct Reply(Sender<String>);

#[zbus::interface(name = "io.github.eymistaken.Pcbridge.KWin")]
impl Reply {
    fn reply(&self, answer: String) {
        let _ = self.0.send(answer);
    }
}

/// The script with this request in it, as data: whatever the target is, it stays
/// a string.
#[must_use]
pub fn script(request: &Value, name: &str) -> String {
    let target = request["target"].as_str().unwrap_or_default();
    let target: String = target.chars().take(LONGEST_TARGET + 1).collect();
    let safe = json!({ "cmd": request["cmd"], "target": target });
    // U+2028 is a line break in older JavaScript.
    let safe = safe
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    SCRIPT.replace("NAME", name).replacen("REQUEST", &safe, 1)
}

fn call(
    kwin: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> zbus::Result<zbus::Message> {
    kwin.call_method(Some("org.kde.KWin"), path, Some(interface), method, body)
}

fn ask(request: &Value) -> Result<Value, String> {
    let failed = |error: zbus::Error| format!("KWin scripting: {error}");
    let (sender, answers) = channel();
    let name = format!("io.github.eymistaken.Pcbridge.KWin.p{}", std::process::id());
    let connection = connection::Builder::session()
        .and_then(|builder| builder.method_timeout(TIMEOUT).name(name.as_str()))
        .and_then(|builder| builder.serve_at("/", Reply(sender)))
        .and_then(connection::Builder::build)
        .map_err(failed)?;
    let mut file = tempfile().map_err(|error| error.to_string())?;
    file.1
        .write_all(script(request, &name).as_bytes())
        .map_err(|error| error.to_string())?;
    let scripting = "org.kde.kwin.Scripting";
    let run = || {
        let load = (file.0.display().to_string(), &name);
        let loaded = call(&connection, "/Scripting", scripting, "loadScript", &load);
        let number: i32 = loaded
            .and_then(|reply| reply.body().deserialize())
            .map_err(failed)?;
        if number < 0 {
            return Err("KWin did not load the script".into());
        }
        let place = format!("/Scripting/Script{number}");
        call(&connection, &place, "org.kde.kwin.Script", "run", &()).map_err(failed)?;
        let answer = answers.recv_timeout(Duration::from_secs(2));
        let answer = answer.map_err(|_| "KWin's script did not answer".to_owned())?;
        serde_json::from_str(&answer).map_err(|_| "KWin's script answered with no JSON".to_owned())
    };
    let answer = run();
    let _ = call(
        &connection,
        "/Scripting",
        scripting,
        "unloadScript",
        &(&name,),
    );
    let _ = fs::remove_file(&file.0);
    answer
}

/// A new file that only this user can read: KWin runs what is in it.
fn tempfile() -> io::Result<(std::path::PathBuf, fs::File)> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let folder = std::env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty());
    let folder = folder.map_or_else(std::env::temp_dir, Into::into);
    let path = folder.join(format!("pcbridge-kwin-{}.js", std::process::id()));
    let _ = fs::remove_file(&path);
    let mut options = fs::OpenOptions::new();
    let file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    Ok((path, file))
}

/// Answers the one request on the standard input.
pub fn run() -> io::Result<()> {
    let mut request = String::new();
    io::stdin().take(1 << 16).read_to_string(&mut request)?;
    let answer = serde_json::from_str(&request)
        .map_err(|error| format!("bad request: {error}"))
        .and_then(|request| ask(&request));
    let answer = answer.unwrap_or_else(|error| json!({ "ok": false, "error": error }));
    writeln!(io::stdout(), "{answer}")
}
