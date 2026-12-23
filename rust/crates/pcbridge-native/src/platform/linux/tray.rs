//! pcbridge's system tray icon: a StatusNotifierItem with a small menu.
//!
//! It shows whether desktop control is unlocked and whether a job runs, from
//! the files the daemon keeps, and it decides nothing: a click prints one
//! word (`open`, `lock` or `unlock`) on stdout and the daemon that started
//! this process acts on it (`pcbridge/desktop/tray.py`).

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_io::Timer;
use pcbridge_core::{DesktopLease, LEASE_STATE_FILE};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy, interface};

use super::glow_state::parent_pid;
use super::idle::unix_ms;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const POLL: Duration = Duration::from_secs(1);
const SIZES: [i32; 4] = [22, 32, 44, 64];

const ROOT: i32 = 0;
const STATE: i32 = 1;
const SEPARATOR: i32 = 2;
/// Two items, one of them shown: a click means what the menu said, also when
/// the grant ended while the menu was open.
const LOCK: i32 = 3;
const UNLOCK: i32 = 4;
const OPEN: i32 = 5;
const ITEMS: [i32; 5] = [STATE, SEPARATOR, LOCK, UNLOCK, OPEN];

/// What the icon and the menu show.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct View {
    /// `[desktop] enabled`: off, nothing can be unlocked from here.
    pub control: bool,
    pub unlocked: bool,
    pub jobs: u64,
}

impl View {
    fn read(directory: &Path, control: bool) -> Self {
        let now = unix_ms(SystemTime::now()) as f64 / 1000.0;
        let jobs = std::fs::read(directory.join("status.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .and_then(|status| status["jobs_running"].as_u64())
            .unwrap_or(0);
        Self {
            control,
            unlocked: DesktopLease::read(&directory.join(LEASE_STATE_FILE))
                .is_ok_and(|lease| lease.native_token_at(now).is_some()),
            jobs,
        }
    }

    #[must_use]
    pub fn text(self) -> String {
        let mut text = String::from(match (self.unlocked, self.control) {
            (true, _) => "Desktop control is unlocked",
            (false, true) => "Desktop control is locked",
            (false, false) => "Desktop control is off",
        });
        match self.jobs {
            0 => {}
            1 => text.push_str(" · 1 job running"),
            n => text.push_str(&format!(" · {n} jobs running")),
        }
        text
    }

    /// (tile, glyph) as RGB: amber unlocked, blue working, gray otherwise.
    const fn colors(self) -> ([u8; 3], [u8; 3]) {
        if self.unlocked {
            ([0xdb, 0xb9, 0x70], [0x1b, 0x1b, 0x1b])
        } else if self.jobs > 0 {
            ([0x37, 0x63, 0xa1], [0xff, 0xff, 0xff])
        } else {
            ([0x6b, 0x6b, 0x6b], [0xff, 0xff, 0xff])
        }
    }

    /// The word the daemon gets for a click on this menu item.
    #[must_use]
    pub const fn action(self, item: i32) -> Option<&'static str> {
        match item {
            OPEN => Some("open"),
            LOCK => Some("lock"),
            UNLOCK if self.control && !self.unlocked => Some("unlock"),
            _ => None,
        }
    }

    fn properties(self, item: i32) -> HashMap<String, Value<'static>> {
        let mut out = HashMap::new();
        match item {
            ROOT => {
                out.insert("children-display".into(), Value::from("submenu"));
            }
            STATE => {
                out.insert("label".into(), Value::from(self.text()));
                out.insert("enabled".into(), Value::from(false));
            }
            SEPARATOR => {
                out.insert("type".into(), Value::from("separator"));
            }
            LOCK => {
                out.insert("label".into(), Value::from("Lock desktop control"));
                out.insert("visible".into(), Value::from(self.unlocked));
            }
            UNLOCK => {
                out.insert("label".into(), Value::from("Unlock desktop control"));
                let usable = self.action(UNLOCK).is_some();
                out.insert("visible".into(), Value::from(usable));
            }
            OPEN => {
                out.insert("label".into(), Value::from("Open pcbridge"));
            }
            _ => {}
        }
        out
    }
}

fn distance(point: (f64, f64), from: (f64, f64), to: (f64, f64)) -> f64 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let along = ((point.0 - from.0) * dx + (point.1 - from.1) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    (point.0 - from.0 - along * dx).hypot(point.1 - from.1 - along * dy)
}

/// A rounded tile with a `❯_` prompt, as ARGB32 in network byte order. A
/// tile of its own color stays readable on light and on dark panels.
#[must_use]
pub fn icon(size: i32, tile: [u8; 3], glyph: [u8; 3]) -> Vec<u8> {
    const SAMPLES: i32 = 4;
    let unit = 22.0 / f64::from(size);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut covered, mut inked) = (0, 0);
            for sample in 0..SAMPLES * SAMPLES {
                let at = |cell: i32, step: i32| {
                    (f64::from(cell) + (f64::from(step) + 0.5) / f64::from(SAMPLES)) * unit
                };
                let point = (at(x, sample % SAMPLES), at(y, sample / SAMPLES));
                // Signed distance to a square of half side 10, corners of 5.
                let (qx, qy) = ((point.0 - 11.0).abs() - 5.0, (point.1 - 11.0).abs() - 5.0);
                if qx.max(0.0).hypot(qy.max(0.0)) > 5.0 {
                    continue;
                }
                covered += 1;
                let ink = distance(point, (6.0, 7.0), (10.0, 11.0))
                    .min(distance(point, (10.0, 11.0), (6.0, 15.0)))
                    .min(distance(point, (12.0, 15.0), (16.0, 15.0)));
                inked += i32::from(ink <= 1.15);
            }
            out.push((covered * 255 / (SAMPLES * SAMPLES)) as u8);
            for channel in 0..3 {
                let (t, g) = (i32::from(tile[channel]), i32::from(glyph[channel]));
                out.push(if covered == 0 {
                    0
                } else {
                    ((t * (covered - inked) + g * inked) / covered) as u8
                });
            }
        }
    }
    out
}

type Shared = Arc<Mutex<View>>;
/// Width, height and the ARGB32 pixels.
type Pixmap = (i32, i32, Vec<u8>);

fn current(view: &Shared) -> View {
    *view
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn say(word: &str) {
    let mut out = std::io::stdout().lock();
    // A closed pipe means the daemon went away; the main loop sees that too.
    let _ = writeln!(out, "{word}").and_then(|()| out.flush());
}

struct Item(Shared);

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "pcbridge"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "pcbridge"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        let (tile, glyph) = current(&self.0).colors();
        SIZES
            .iter()
            .map(|&size| (size, size, icon(size, tile, glyph)))
            .collect()
    }
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let text = current(&self.0).text();
        (String::new(), Vec::new(), "pcbridge".into(), text)
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }

    fn activate(&self, _x: i32, _y: i32) {
        say("open");
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {}
    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Menu {
    view: Shared,
    revision: Arc<Mutex<u32>>,
}

type Node = (i32, HashMap<String, Value<'static>>, Vec<Value<'static>>);

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> (u32, Node) {
        let view = current(&self.view);
        let children = if parent == ROOT && depth != 0 {
            ITEMS
                .iter()
                .map(|&id| Value::new((id, view.properties(id), Vec::<Value<'static>>::new())))
                .collect()
        } else {
            Vec::new()
        };
        let revision = *self
            .revision
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (revision, (parent, view.properties(parent), children))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, Value<'static>>)> {
        let view = current(&self.view);
        // An empty list asks for every item.
        let ids = if ids.is_empty() { ITEMS.to_vec() } else { ids };
        ids.into_iter()
            .map(|id| (id, view.properties(id)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedValue> {
        current(&self.view)
            .properties(id)
            .remove(name)
            .and_then(|value| OwnedValue::try_from(value).ok())
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("no such property".into()))
    }

    fn event(&self, id: i32, event: &str, _data: Value<'_>, _timestamp: u32) {
        if event == "clicked"
            && let Some(word) = current(&self.view).action(id)
        {
            say(word);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event, data, timestamp) in events {
            self.event(id, &event, data.into(), timestamp);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// Show the icon until the daemon that started this process ends. The tray
/// may come up later than pcbridge and can restart, so the icon registers
/// again whenever the watcher's owner is a new one.
pub fn run(directory: &Path, control: bool) -> Result<(), String> {
    zbus::block_on(serve(directory, control)).map_err(|error| error.to_string())
}

async fn serve(directory: &Path, control: bool) -> zbus::Result<()> {
    let pid = std::process::id();
    let owner = parent_pid(pid);
    let view: Shared = Arc::new(Mutex::new(View::read(directory, control)));
    let revision = Arc::new(Mutex::new(1));
    let name = format!("org.kde.StatusNotifierItem-{pid}-1");
    let connection = zbus::connection::Builder::session()?
        .serve_at(ITEM_PATH, Item(view.clone()))?
        .serve_at(
            MENU_PATH,
            Menu {
                view: view.clone(),
                revision: revision.clone(),
            },
        )?
        .name(name.as_str())?
        .build()
        .await?;
    let bus = zbus::fdo::DBusProxy::new(&connection).await?;
    let mut registered = None;
    loop {
        if parent_pid(pid) != owner {
            return Ok(());
        }
        let watcher = bus.get_name_owner(WATCHER.try_into()?).await.ok();
        if watcher != registered && (watcher.is_none() || register(&connection, &name).await) {
            registered = watcher;
        }
        let next = View::read(directory, control);
        if next != current(&view) {
            let number = {
                let mut number = revision
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *number += 1;
                *number
            };
            *view
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
            let item = SignalEmitter::new(&connection, ITEM_PATH)?;
            Item::new_icon(&item).await?;
            Item::new_tool_tip(&item).await?;
            let menu = SignalEmitter::new(&connection, MENU_PATH)?;
            Menu::layout_updated(&menu, number, ROOT).await?;
        }
        Timer::after(POLL).await;
    }
}

async fn register(connection: &Connection, name: &str) -> bool {
    let call = async {
        Proxy::new(connection, WATCHER, "/StatusNotifierWatcher", WATCHER)
            .await?
            .call::<_, _, ()>("RegisterStatusNotifierItem", &name)
            .await
    };
    call.await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_asks_for_what_the_menu_says() {
        let locked = View {
            control: true,
            ..View::default()
        };
        let unlocked = View {
            unlocked: true,
            jobs: 2,
            ..locked
        };
        assert_eq!(locked.action(UNLOCK), Some("unlock"));
        assert_eq!(View::default().action(UNLOCK), None);
        // The menu was opened before the grant ended, or before it began.
        assert_eq!(locked.action(LOCK), Some("lock"));
        assert_eq!(unlocked.action(UNLOCK), None);
        for view in [locked, unlocked, View::default()] {
            let shown = |item| view.properties(item)["visible"] == Value::from(true);
            assert_eq!(shown(LOCK), view.unlocked);
            assert_eq!(shown(UNLOCK), view.control && !view.unlocked);
        }
        assert_eq!(locked.action(OPEN), Some("open"));
        assert_eq!(locked.action(STATE), None);
        assert_eq!(locked.text(), "Desktop control is locked");
        assert_eq!(
            unlocked.text(),
            "Desktop control is unlocked · 2 jobs running"
        );
    }

    #[test]
    fn the_icon_is_a_rounded_tile_with_ink() {
        let (tile, glyph) = View::default().colors();
        for size in SIZES {
            let pixels = icon(size, tile, glyph);
            assert_eq!(pixels.len(), (size * size * 4) as usize);
            assert_eq!(pixels[0], 0, "the corner is transparent");
            let opaque = |color: [u8; 3]| {
                pixels
                    .chunks_exact(4)
                    .any(|p| p[0] == 255 && p[1..] == color)
            };
            assert!(opaque(tile) && opaque(glyph), "{size}");
        }
    }
}
