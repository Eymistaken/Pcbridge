//! The monitors, and the one coordinate space.
//!
//! A desktop coordinate is always one of the canvas that spans all monitors:
//! its top left is (0, 0). The compositor's own numbers may be negative, so
//! the table is moved once, when it is read (`pcbridge_core::display`).
//! Monitors are numbered from the left, not with the primary one first.

use std::env;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pcbridge_core::display::{
    self, DisplayMode, DisplayState, LayoutMode, LogicalMonitor, PhysicalMonitor,
};
pub use pcbridge_core::display::{Monitor, canvas_size, platform_origin};
use regex::Regex;
use serde_json::{Value as Json, json};

use super::session::{Kind, kind};
use super::{hyprland, x11};
use crate::command;
use crate::seam;

type Table = Result<Vec<Monitor>, String>;

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let done = command::run(Command::new(program).args(args), Duration::from_secs(10))
        .map_err(|error| format!("{program}: {error}"))?;
    if done.ok() {
        return Ok(done.out());
    }
    let said = done.err().trim().to_owned();
    Err(if said.is_empty() {
        format!("{program} failed")
    } else {
        said
    })
}

fn table(state: &DisplayState) -> Table {
    display::resolve(state).map_err(|error| error.to_string())
}

/// `{"type": ..., "data": ...}`, the way busctl writes a property.
fn property<'a>(properties: &'a Json, name: &str) -> &'a Json {
    &properties[name]["data"]
}

/// The reply of Mutter's `GetCurrentState`: (serial, monitors, logical
/// monitors, properties). A monitor is [[connector, vendor, product, serial],
/// modes, properties], a mode [id, width, height, rate, scale, scales,
/// properties], and a logical monitor [x, y, scale, transform, primary,
/// [[connector, ...]], properties].
pub fn mutter_state(data: &Json) -> Result<DisplayState, String> {
    let text = |value: &Json| value.as_str().unwrap_or_default().to_owned();
    let layout_mode = match property(&data[3], "layout-mode") {
        Json::Null => LayoutMode::Logical,
        mode if mode == 1 => LayoutMode::Logical,
        mode if mode == 2 => LayoutMode::Physical,
        mode => return Err(format!("unknown Mutter layout mode {mode}")),
    };
    let list = |value: &Json| value.as_array().cloned().unwrap_or_default();
    let physical = list(&data[1]).into_iter().map(|monitor| {
        let name = text(property(&monitor[2], "display-name"));
        let product = text(&monitor[0][2]);
        PhysicalMonitor {
            connector: text(&monitor[0][0]),
            vendor: text(&monitor[0][1]),
            serial: text(&monitor[0][3]),
            display_name: if name.is_empty() {
                product.clone()
            } else {
                name
            },
            product,
            modes: list(&monitor[1])
                .iter()
                .map(|mode| DisplayMode {
                    width: mode[1].as_u64().unwrap_or(0) as u32,
                    height: mode[2].as_u64().unwrap_or(0) as u32,
                    is_current: property(&mode[6], "is-current") == true,
                })
                .collect(),
        }
    });
    let logical = list(&data[2])
        .iter()
        .map(|monitor| LogicalMonitor {
            x: monitor[0].as_i64().unwrap_or(0) as i32,
            y: monitor[1].as_i64().unwrap_or(0) as i32,
            scale: monitor[2].as_f64().unwrap_or(0.0),
            transform: monitor[3].as_u64().unwrap_or(0) as u32,
            primary: monitor[4] == true,
            connectors: list(&monitor[5])
                .iter()
                .map(|connector| text(&connector[0]))
                .collect(),
        })
        .collect();
    Ok(DisplayState {
        layout_mode,
        physical: physical.collect(),
        logical,
        primary_is_focus: false,
    })
}

fn from_mutter() -> Table {
    if let Some(answer) = seam::replaced("monitors.from_mutter", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let name = "org.gnome.Mutter.DisplayConfig";
    let place = "/org/gnome/Mutter/DisplayConfig";
    let args = [
        "--user",
        "--json=short",
        "call",
        name,
        place,
        name,
        "GetCurrentState",
    ];
    let reply: Json =
        serde_json::from_str(&output("busctl", &args)?).map_err(|error| error.to_string())?;
    table(&mutter_state(&reply["data"])?)
}

fn from_kscreen() -> Table {
    if let Some(answer) = seam::replaced("monitors.from_kscreen", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let reply = output("kscreen-doctor", &["-j"])?;
    let reply: Json = serde_json::from_str(&reply).map_err(|error| error.to_string())?;
    table(&display::kscreen_state(&reply)?)
}

fn from_hyprland() -> Table {
    if let Some(answer) = seam::replaced("hyprland.monitors", ()) {
        let monitors: Vec<Json> = answer.map_err(seam::Raised::text)?;
        return table(&display::hyprland_state(&monitors.into())?);
    }
    table(&display::hyprland_state(
        &hyprland::list("monitors")?.into(),
    )?)
}

/// What Xwayland says, when the compositor does not answer. It does not know
/// the scale (1 is given, and a picture of another size is then refused), the
/// rotation or the serial number.
fn from_xrandr() -> Table {
    if let Some(answer) = seam::replaced("monitors.from_xrandr", ()) {
        return answer.map_err(seam::Raised::text);
    }
    parse_xrandr(&output("xrandr", &["--listmonitors"])?)
}

pub fn parse_xrandr(text: &str) -> Table {
    let line = Regex::new(r"^\s*\d+:\s+\+(\*)?(\S+)\s+(\d+)/\d+x(\d+)/\d+\+(\d+)\+(\d+)")
        .expect("the pattern is valid");
    let mut state = DisplayState::default();
    for found in text.lines().filter_map(|text| line.captures(text)) {
        let number = |i: usize| found[i].parse::<u32>().unwrap_or(0);
        let connector = found[2].to_owned();
        state.physical.push(PhysicalMonitor {
            connector: connector.clone(),
            vendor: String::new(),
            product: String::new(),
            serial: String::new(),
            display_name: String::new(),
            modes: vec![DisplayMode {
                width: number(3),
                height: number(4),
                is_current: true,
            }],
        });
        state.logical.push(LogicalMonitor {
            x: number(5) as i32,
            y: number(6) as i32,
            scale: 1.0,
            transform: 0,
            primary: found.get(1).is_some(),
            connectors: vec![connector],
        });
    }
    if state.logical.is_empty() {
        return Err("xrandr --listmonitors returned nothing".into());
    }
    table(&state)
}

/// The table of the native helper's RandR reader, as it numbers it.
pub fn from_native(reply: Option<&Json>) -> Table {
    let monitors = reply.and_then(|reply| reply["monitors"].as_array());
    let monitors = monitors.filter(|monitors| !monitors.is_empty());
    let monitors = monitors
        .ok_or("The native helper did not report the X11 monitor table.")?
        .iter();
    let monitor = |raw: &Json| -> Option<Monitor> {
        let number = |key: &str| raw[key].as_i64();
        let text = |key: &str| raw[key].as_str().unwrap_or_default().to_owned();
        let (x, y) = (number("x")? as i32, number("y")? as i32);
        Some(Monitor {
            index: number("index")? as u32,
            connector: raw["connector"].as_str()?.into(),
            x,
            y,
            width: number("width")? as u32,
            height: number("height")? as u32,
            scale: raw["scale"].as_f64()?,
            primary: raw["primary"].as_bool()?,
            primary_is_focus: raw["primary_is_focus"] == true,
            name: text("name"),
            transform: number("transform").unwrap_or(0) as u32,
            serial: text("serial"),
            platform_x: x,
            platform_y: y,
            physical_layout: raw["pixel_ratio"].as_f64() == Some(1.0),
        })
    };
    let table: Option<Vec<Monitor>> = monitors.map(monitor).collect();
    table.ok_or_else(|| "The native helper's monitor table is unreadable.".into())
}

/// Read again after two seconds, so a monitor that was plugged in is seen.
type Kept = Option<(Instant, [String; 3], Vec<Monitor>)>;
static KEPT: Mutex<Kept> = Mutex::new(None);

fn kept_as() -> [String; 3] {
    let own = |name: &str| env::var(name).unwrap_or_default();
    [
        kind().id().into(),
        own("HYPRLAND_INSTANCE_SIGNATURE"),
        own("WAYLAND_DISPLAY"),
    ]
}

/// The monitors from the left. One table does for two seconds.
pub fn list() -> Table {
    let same = kept_as();
    if let Ok(Some((at, kept, monitors))) = KEPT.lock().as_deref()
        && *kept == same
        && at.elapsed() < Duration::from_secs(2)
    {
        return Ok(monitors.clone());
    }
    list_now()
}

/// The monitors as they are at this moment.
pub fn list_now() -> Table {
    if let Some(answer) = seam::replaced("monitors.list", ()) {
        return answer.map_err(seam::Raised::text);
    }
    let kind = kind();
    let compositor = || match kind {
        Kind::Kde => (from_kscreen(), "KScreen"),
        _ => (from_mutter(), "Mutter"),
    };
    let monitors = match kind {
        Kind::Unknown => return Err("Monitor discovery is unavailable for unknown.".into()),
        Kind::Hyprland => from_hyprland()?,
        kind if kind.is_x11() => {
            from_native(x11::ask("display.snapshot", json!({}), false).as_ref())?
        }
        _ => match compositor() {
            (Ok(monitors), _) => monitors,
            (Err(error), name) => from_xrandr().map_err(|_| {
                format!(
                    "The monitor table could not be read. {name}: {error}. The xrandr fallback \
                     failed too."
                )
            })?,
        },
    };
    if let Ok(mut kept) = KEPT.lock() {
        *kept = Some((Instant::now(), kept_as(), monitors.clone()));
    }
    Ok(monitors)
}

/// What this layout is called: the same as in the native helper, which refuses
/// a request made for another one.
#[must_use]
pub fn topology_id(monitors: &[Monitor]) -> String {
    let given = seam::replaced("monitors.topology_id", ()).and_then(Result::ok);
    given.unwrap_or_else(|| display::topology_id(monitors))
}

pub fn forget() {
    if let Ok(mut kept) = KEPT.lock() {
        *kept = None;
    }
}

/// The primary monitor, or the first.
#[must_use]
pub fn primary(monitors: &[Monitor]) -> Option<&Monitor> {
    monitors
        .iter()
        .find(|monitor| monitor.primary)
        .or_else(|| monitors.first())
}

fn numbers(monitors: &[Monitor], names: bool) -> String {
    let shown = monitors.iter().map(|monitor| match names {
        true => format!("{}/{}", monitor.index, monitor.connector),
        false => monitor.index.to_string(),
    });
    shown.collect::<Vec<_>>().join(", ")
}

/// The monitor that `1`, `DP-1` or `primary` means.
pub fn find<'a>(spec: &str, monitors: &'a [Monitor]) -> Result<&'a Monitor, String> {
    let key = spec.trim().to_lowercase();
    let none = || "There is no monitor.".to_owned();
    if ["", "primary", "birincil"].contains(&key.as_str()) {
        return primary(monitors).ok_or_else(none);
    }
    if let Ok(number) = key.parse::<i64>() {
        let found = monitors
            .iter()
            .find(|monitor| i64::from(monitor.index) == number);
        return found.ok_or_else(|| {
            format!(
                "There is no monitor {number}. Valid: {}",
                numbers(monitors, false)
            )
        });
    }
    let found = monitors
        .iter()
        .find(|monitor| monitor.connector.to_lowercase() == key);
    found.ok_or_else(|| {
        format!(
            "Monitor '{spec}' not found. Valid: {}",
            numbers(monitors, true)
        )
    })
}

/// The monitor a point of the canvas is on.
#[must_use]
pub fn at(x: i32, y: i32, monitors: &[Monitor]) -> Option<&Monitor> {
    monitors.iter().find(|monitor| {
        let inside = |at: i32, start: i32, size: u32| (start..start + size as i32).contains(&at);
        inside(x, monitor.x, monitor.width) && inside(y, monitor.y, monitor.height)
    })
}

#[must_use]
pub fn describe_one(monitor: &Monitor) -> String {
    let star = match (monitor.primary, monitor.primary_is_focus) {
        (true, true) => " (focused)",
        (true, false) => " (primary)",
        _ => "",
    };
    // In Mutter's physical layout the scale only makes the interface larger.
    let unit = if monitor.pixel_ratio() == monitor.scale {
        ""
    } else {
        " (UI only; sizes are pixels)"
    };
    format!(
        "{}: {}{star} · {}x{} @ ({}, {}) · scale {}{unit}",
        monitor.index,
        monitor.connector,
        monitor.width,
        monitor.height,
        monitor.x,
        monitor.y,
        monitor.scale
    )
}

/// The monitors for a person or a model.
#[must_use]
pub fn describe() -> String {
    let monitors = match list() {
        Ok(monitors) => monitors,
        Err(error) => return format!("The monitor table could not be read: {error}"),
    };
    let (width, height) = canvas_size(&monitors);
    let mut lines = vec![format!(
        "canvas: {width}x{height} · {} monitor(s), numbered by position (left to right, then top \
         to bottom)",
        monitors.len()
    )];
    lines.extend(
        monitors
            .iter()
            .map(|monitor| format!("  {}", describe_one(monitor))),
    );
    if let Some(first) = primary(&monitors) {
        let caption = match kind() {
            Kind::Kde => "primary monitor (where Plasma puts its panel by default)",
            Kind::Gnome => "primary monitor (GNOME panel menus and the Super overview)",
            Kind::Hyprland if first.primary => "default monitor (Hyprland focused output)",
            Kind::Hyprland => "default monitor (Hyprland fallback; no focused output reported)",
            _ => "default monitor",
        };
        lines.push(format!("  {caption}: {}/{}", first.index, first.connector));
    }
    lines.join("\n")
}
