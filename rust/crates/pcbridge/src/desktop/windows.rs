//! Hyprland's windows, straight from the compositor: each has an identity, so
//! one can be focused without a key or a guess.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Value as Json, json};

use super::apps::{self, App};
use super::capture::{Check, Region};
use super::errors::{Category, Code, Error, Result};
use super::focused::on_monitor;
use super::hyprland::{self, FocusError};
use super::monitors;
use super::provider::Windows;
use super::tree::Window;
use crate::clock;

const BACKEND: &str = "linux.hyprland-ipc";

fn unavailable(message: impl Into<String>) -> Box<Error> {
    Error::new(Code::BackendUnavailable, Category::Capability, message)
        .retry()
        .action("Check the selected Hyprland session with pcbridge doctor.")
        .scope("os.window")
        .backend(BACKEND)
        .state("not_started")
}

fn focus_error(code: Code, message: &str) -> Box<Error> {
    let state = if code == Code::ExecutionUnknown {
        "unknown"
    } else {
        "not_started"
    };
    Error::new(code, Category::Execution, message)
        .action("Inspect window_list and use an exact window identity.")
        .scope("os.window")
        .backend(BACKEND)
        .state(state)
}

fn window(raw: &Json, active: bool) -> std::result::Result<Window, String> {
    static HEX: OnceLock<Regex> = OnceLock::new();
    let hex = HEX.get_or_init(|| Regex::new("^[0-9a-f]{1,16}$").expect("the pattern is valid"));
    if !raw.is_object() {
        return Err("Hyprland window is not an object".into());
    }
    let whole = || {
        let address = raw["address"].as_str()?.to_lowercase();
        let digits = address
            .strip_prefix("0x")
            .filter(|digits| hex.is_match(digits))?;
        let stable = raw
            .get("stableId")
            .map_or(Some(""), Json::as_str)?
            .to_lowercase();
        let pid = raw["pid"].as_i64().filter(|pid| *pid > 0)?;
        let is_whole = raw["mapped"] == true
            && digits.bytes().any(|digit| digit != b'0')
            && (stable.is_empty() || hex.is_match(&stable));
        is_whole.then_some(Window {
            app: raw["class"].as_str()?.into(),
            title: raw["title"].as_str()?.into(),
            active,
            app_pid: i32::try_from(pid).ok()?,
            reference: format!("hyprland:{address}"),
            stable_id: stable,
            ..Window::default()
        })
    };
    whole().ok_or_else(|| "Hyprland window identity is incomplete".into())
}

/// The same window as before: an address is used again within one application,
/// which the stable id shows.
fn same(a: &Window, b: &Window) -> bool {
    (&a.reference, &a.stable_id, a.app_pid, &a.app)
        == (&b.reference, &b.stable_id, b.app_pid, &b.app)
}

fn address(window: &Window) -> &str {
    window.reference.trim_start_matches("hyprland:")
}

fn focused() -> std::result::Result<Option<Window>, String> {
    let raw = hyprland::query("activewindow")?;
    if raw.as_object().is_some_and(serde_json::Map::is_empty) {
        return Ok(None);
    }
    window(&raw, true).map(Some)
}

fn list() -> std::result::Result<Vec<Window>, String> {
    let raw = hyprland::query("clients")?;
    let raw = raw.as_array().filter(|items| items.len() <= 10_000);
    let raw = raw.ok_or("Hyprland clients returned an invalid table")?;
    let mut found: Vec<Window> = Vec::new();
    for item in raw.iter().filter(|item| item["mapped"] != false) {
        let window = window(item, false)?;
        let twice = |other: &Window| {
            let stable = !other.stable_id.is_empty() && other.stable_id == window.stable_id;
            other.reference == window.reference || stable
        };
        if found.iter().any(twice) {
            return Err("Hyprland clients returned duplicate identities".into());
        }
        found.push(window);
    }
    if let Some(focused) = focused()? {
        let active = found.iter_mut().find(|window| same(window, &focused));
        let changed = "Hyprland focus changed while listing windows; retry";
        active.ok_or(changed)?.active = true;
    }
    Ok(found)
}

/// The windows of the running Hyprland. `list` and `focused` never use the
/// accessibility tree or a guessed key binding.
pub struct Hyprland;

impl Windows for Hyprland {
    fn token(&self) -> Json {
        json!(self.available().err())
    }
    fn available(&self) -> std::result::Result<(), String> {
        list().map(drop)
    }
    fn focused(&self) -> Result<(String, String)> {
        let window = focused().map_err(unavailable)?;
        Ok(window
            .map(|window| (window.app, window.title))
            .unwrap_or_default())
    }
    fn focused_identity(&self) -> Option<Result<String>> {
        let window = focused()
            .map_err(unavailable)
            .and_then(|window| window.ok_or_else(|| unavailable("Hyprland has no focused window")));
        Some(
            window
                .map(|w| json!([address(&w), w.stable_id, w.app_pid, w.app, w.title]).to_string()),
        )
    }
    fn list(&self) -> Result<Vec<Window>> {
        list().map_err(unavailable)
    }
    fn describe(&self, windows: &[Window]) -> String {
        if windows.is_empty() {
            return "No mapped Hyprland windows.".into();
        }
        let line = |window: &Window| {
            let mark = if window.active { '*' } else { ' ' };
            let (app, title) = (json!(window.app), json!(window.title));
            format!(
                "{mark} {} · {app} · {title} · pid {}",
                window.reference, window.app_pid
            )
        };
        windows.iter().map(line).collect::<Vec<_>>().join("\n")
    }
}

fn score(field: &str, query: &str) -> u8 {
    if field == query {
        3
    } else if field.starts_with(query) || field.ends_with(query) {
        2
    } else {
        u8::from(field.contains(query))
    }
}

/// Focuses the one window that `target` fits best, and makes sure of it. None
/// when no window fits. `checkpoint` is asked before each step.
pub fn activate(
    target: &str,
    app: &App,
    checkpoint: &dyn Fn() -> Result<()>,
    deadline: Option<f64>,
) -> Result<Option<Window>> {
    let query = apps::plain(target);
    if query.is_empty() || target.chars().count() > 200 {
        let message = "A window target must contain 1–200 characters";
        return Err(focus_error(Code::TargetMismatch, message));
    }
    let wanted = target.to_lowercase();
    let by_id = ["hyprland:", "address:", "stableid:"]
        .iter()
        .any(|start| wanted.starts_with(start));
    let rate = |window: &Window| {
        let is_exact = wanted == window.reference
            || wanted == format!("address:{}", address(window))
            || (!window.stable_id.is_empty() && wanted == format!("stableid:{}", window.stable_id));
        if is_exact {
            return 4;
        }
        if app
            .entry
            .as_ref()
            .is_some_and(|entry| entry.is_app(&window.app))
        {
            return 3;
        }
        if by_id {
            return 0;
        }
        let fields = [&window.app, &window.title];
        fields
            .map(|field| score(&apps::plain(field), &query))
            .into_iter()
            .max()
            .unwrap_or(0)
    };
    let windows = list().map_err(unavailable)?;
    let rated: Vec<(u8, &Window)> = windows
        .iter()
        .map(|window| (rate(window), window))
        .collect();
    let best = rated.iter().map(|(score, _)| *score).max().unwrap_or(0);
    if best == 0 {
        return Ok(None);
    }
    let mut matches = rated
        .iter()
        .filter(|(score, _)| *score == best)
        .map(|(_, window)| *window);
    let (Some(window), None) = (matches.next(), matches.next()) else {
        return Err(focus_error(
            Code::ElementAmbiguous,
            "More than one Hyprland window matches; use the exact identity from window_list",
        ));
    };
    checkpoint()?;
    if !list()
        .map_err(unavailable)?
        .iter()
        .any(|now| same(now, window))
    {
        let message = "The selected Hyprland window identity changed";
        return Err(focus_error(Code::ElementStale, message));
    }
    let unverified = |_| {
        focus_error(
            Code::ExecutionUnknown,
            "Hyprland activation could not be verified; inspect focus before retrying",
        )
    };
    let before = || {
        checkpoint()?;
        apps::check_time(deadline, 0.0, "Focusing the window")
    };
    hyprland::focus_exact(address(window), &window.stable_id, &before).map_err(
        |error| match error {
            FocusError::Refused(error) => error,
            FocusError::Failed(message) => unverified(message),
        },
    )?;
    let second = clock::monotonic() + 1.0;
    let until = deadline.map_or(second, |deadline| deadline.min(second));
    loop {
        checkpoint()?;
        if let Some(now) = focused()
            .map_err(unverified)?
            .filter(|now| same(now, window))
        {
            return Ok(Some(now));
        }
        if clock::monotonic() >= until {
            return Err(focus_error(
                Code::ExecutionUnknown,
                "Hyprland acknowledged activation but the selected window did not gain focus",
            ));
        }
        clock::sleep(0.05)?;
    }
}

/// The focused window's part of its monitor, and the check that it is still
/// there.
pub fn focused_region() -> Result<(Region, Check)> {
    let read = || {
        let raw = hyprland::query("activewindow");
        let read = raw.and_then(|raw| window(&raw, true).map(|window| (raw, window)));
        read.map_err(|_| unavailable("Hyprland focused-window capture is unavailable"))
    };
    let (raw, first) = read()?;
    let pair = |raw: &Json, name: &str| -> Option<[f64; 2]> {
        let pair: [f64; 2] = serde_json::from_value(raw[name].clone()).ok()?;
        pair.iter()
            .all(|value| value.abs() < f64::from(i32::MAX))
            .then_some(pair)
    };
    let area = pair(&raw, "at").zip(pair(&raw, "size"));
    let area = area.filter(|(_, size)| size.iter().all(|length| *length > 0.0));
    let Some((at, size)) = area else {
        return Err(unavailable(
            "Hyprland focused-window geometry is unavailable",
        ));
    };
    let table = monitors::list_now().map_err(unavailable)?;
    let region = on_monitor([at[0], at[1], size[0], size[1]], &table, true)?;
    let check = move || {
        let (raw, now) = read()?;
        if same(&now, &first) && pair(&raw, "at") == Some(at) && pair(&raw, "size") == Some(size) {
            return Ok(());
        }
        let message = "The focused window changed during capture";
        Err(Error::new(Code::TargetMismatch, Category::Safety, message)
            .retry()
            .action("Inspect the focused window and capture again.")
            .backend(BACKEND))
    };
    Ok((region, Box::new(check)))
}
