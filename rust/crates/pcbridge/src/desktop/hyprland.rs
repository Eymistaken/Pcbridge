//! Asks this session's Hyprland, and focuses one window that was validated.

use std::process::Command;
use std::time::Duration;

use serde_json::{Value as Json, json};

use super::session::{Vars, environment, hyprland_instance};
use crate::command::{self, Done};
use crate::seam;

const LIMIT: Duration = Duration::from_secs(3);

fn ask(args: &[&str], vars: &Vars) -> std::io::Result<Done> {
    command::run(Command::new("hyprctl").args(args).envs(vars), LIMIT)
}

fn instance(vars: &Vars) -> Result<String, String> {
    let found = hyprland_instance(vars).map(|found| found.instance);
    found.ok_or_else(|| "No unambiguous Hyprland IPC instance matches this session".into())
}

fn said(command: &str, as_json: bool, vars: &Vars) -> Result<String, String> {
    let instance = instance(vars)?;
    let args = ["-i", &instance, "-j", command];
    let args = if as_json {
        args.to_vec()
    } else {
        vec!["-i", &instance, command]
    };
    let done =
        ask(&args, vars).map_err(|error| format!("Hyprland {command} query failed: {error}"))?;
    if done.ok() {
        Ok(done.out())
    } else {
        Err(format!("Hyprland {command} query exited {}", done.code))
    }
}

/// One of the questions that change nothing: `monitors`, `clients`, ...
pub fn query(command: &str) -> Result<Json, String> {
    if let Some(answer) = seam::replaced("hyprland.query", (command, true)) {
        return answer.map_err(seam::Raised::text);
    }
    let answer = said(command, true, &environment())?;
    serde_json::from_str(&answer).map_err(|_| format!("Hyprland {command} returned invalid JSON"))
}

/// A question whose answer has to be a list of objects.
pub fn list(command: &str) -> Result<Vec<Json>, String> {
    match query(command)? {
        Json::Array(items) if items.iter().all(Json::is_object) => Ok(items),
        _ => Err(format!("Hyprland {command} returned an unexpected shape")),
    }
}

/// Every key binding and the active submap, as Hyprland tells them: its fields
/// change between versions, and none is guessed.
#[must_use]
pub fn bindings() -> Json {
    if let Some(Ok(answer)) = seam::replaced("hyprland.bindings", ()) {
        return answer;
    }
    let bindings = match list("binds") {
        Ok(bindings) => bindings,
        Err(reason) => {
            return json!({
                "available": false, "active_submap": null, "bindings": [], "count": 0,
                "reason": reason,
            });
        }
    };
    let submap = match seam::replaced::<String>("hyprland.query", ("submap", false)) {
        Some(answer) => answer.map_err(seam::Raised::text),
        None => said("submap", false, &environment()),
    };
    let submap = submap.unwrap_or_default().trim().to_owned();
    json!({
        "available": true,
        "active_submap": Some(submap).filter(|submap| !submap.is_empty()),
        "count": bindings.len(),
        "bindings": bindings,
        "source": "hyprctl runtime IPC",
    })
}

/// The compositor's own word; none when it does not say.
#[must_use]
pub fn is_locked() -> Option<bool> {
    if let Some(answer) = seam::replaced("hyprland.is_locked", ()) {
        return answer.ok().flatten();
    }
    query("locked").ok()?.get("locked")?.as_bool()
}

/// The instance, and the language its configuration is in: the way to focus a
/// window depends on it and not on the version.
pub fn focus_context() -> Result<(String, String), String> {
    if let Some(answer) = seam::replaced("hyprland.focus_context", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let instance = instance(&environment())
        .map_err(|_| "No unambiguous Hyprland focus instance matches this session".to_owned())?;
    match query("status")?["configProvider"].as_str() {
        Some(mode @ ("lua" | "hyprlang")) => Ok((instance, mode.into())),
        _ => Err("Hyprland did not report a supported runtime config provider".into()),
    }
}

fn is_hex(text: &str) -> bool {
    (1..=16).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Focuses the window with this address. Nothing but a validated identity gets
/// into the command. `checkpoint` is the last look at whether it may still be
/// done.
pub fn focus_exact(
    address: &str,
    stable_id: &str,
    checkpoint: &dyn Fn() -> super::errors::Result<()>,
) -> Result<(), FocusError> {
    if let Some(answer) = seam::replaced::<Json>("hyprland.focus_exact", (address, stable_id)) {
        checkpoint().map_err(FocusError::Refused)?;
        return answer
            .map(drop)
            .map_err(|raised| FocusError::Failed(raised.text()));
    }
    let digits = address.strip_prefix("0x").filter(|digits| is_hex(digits));
    let zero = digits.is_some_and(|digits| digits.bytes().all(|byte| byte == b'0'));
    if digits.is_none() || zero || !(stable_id.is_empty() || is_hex(stable_id)) {
        return Err(FocusError::Failed(
            "Invalid exact Hyprland focus identity".into(),
        ));
    }
    let (instance, mode) = focus_context().map_err(FocusError::Failed)?;
    let window = if stable_id.is_empty() {
        format!("address:{address}")
    } else {
        format!("stableid:{stable_id}")
    };
    let mut args = vec!["-i".into(), instance, "dispatch".into()];
    if mode == "lua" {
        args.push(format!("hl.dsp.focus({{window=\"{window}\"}})"));
    } else {
        args.extend(["focuswindow".into(), format!("address:{address}")]);
    }
    checkpoint().map_err(FocusError::Refused)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = ask(&args, &Vars::new()).map_err(|_| {
        FocusError::Failed("Hyprland focus dispatch did not return an acknowledgment".into())
    })?;
    if done.ok() && done.out().trim() == "ok" {
        return Ok(());
    }
    Err(FocusError::Failed(
        "Hyprland focus dispatch was not acknowledged".into(),
    ))
}

pub enum FocusError {
    /// The grant ended meanwhile.
    Refused(Box<super::errors::Error>),
    Failed(String),
}
