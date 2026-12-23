//! Display table transports: Mutter `GetCurrentState` and KScreen.
//!
//! This module owns nothing but the wire: it asks `org.gnome.Mutter.DisplayConfig`
//! (GNOME) or `kscreen-doctor -j` (KDE Plasma) for the current state, turns the
//! reply into the neutral `DisplayState`, and hands it to
//! `pcbridge_core::display::resolve`. Every rule -- which mode counts,
//! when the axes swap, how the table is ordered, how the topology id is built --
//! lives in core so that the Python host and this backend cannot drift apart.
//!
//! On GNOME the cache is invalidated by Mutter's own `MonitorsChanged` signal
//! rather than by a timer, so a monitor that is plugged in mid-session is picked
//! up on the next snapshot instead of up to a cache lifetime later. KScreen has
//! no such signal on this path; its table is kept for `KSCREEN_CACHE`, the same
//! two seconds the Python host keeps it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::{StreamExt, future};
use pcbridge_core::display::{
    DisplayError, DisplayState, LayoutMode, LogicalMonitor, Monitor, PhysicalMonitor,
};
use pcbridge_core::display::{DisplayMode, resolve, topology_id};
pub use pcbridge_core::display::{hyprland_state, kscreen_state};
use serde_json::Value;
use zbus::proxy::SignalStream;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, Proxy, connection::Builder};

use super::desktop::{DesktopKind, hyprland_socket};
use super::hyprland::{ReadQuery, query};

const DESTINATION: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const INTERFACE: &str = "org.gnome.Mutter.DisplayConfig";
/// Same ceiling as the desktop-state observations: a hung compositor must not
/// hold a protected request open.
const METHOD_TIMEOUT: Duration = Duration::from_millis(200);
/// How long a KScreen table is reused (`kscreen-doctor -j` takes 18-32 ms).
const KSCREEN_CACHE: Duration = Duration::from_secs(2);

type Props = HashMap<String, OwnedValue>;
/// `(id, width, height, refresh, preferred_scale, supported_scales, props)`
type WireMode = (String, i32, i32, f64, f64, Vec<f64>, Props);
/// `(connector, vendor, product, serial)`
type WireIdentity = (String, String, String, String);
/// `(identity, modes, props)`
type WireMonitor = (WireIdentity, Vec<WireMode>, Props);
/// `(x, y, scale, transform, primary, monitors, props)`
type WireLogical = (i32, i32, f64, u32, bool, Vec<WireIdentity>, Props);
/// `(serial, monitors, logical monitors, properties)`
type WireState = (u32, Vec<WireMonitor>, Vec<WireLogical>, Props);

/// A resolved table plus the identity callers compare against.
#[derive(Debug, Clone)]
pub struct DisplaySnapshot {
    pub monitors: Vec<Monitor>,
    pub topology_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("display config unavailable: {0}")]
    Transport(#[from] zbus::Error),
    #[error("KScreen unavailable: {0}")]
    KScreen(String),
    #[error("Hyprland display IPC unavailable: {0}")]
    Hyprland(String),
    #[error("X11 display unavailable: {0}")]
    X11(String),
    #[error(transparent)]
    Mapping(#[from] DisplayError),
}

fn prop_bool(props: &Props, key: &str) -> bool {
    props
        .get(key)
        .and_then(|value| bool::try_from(value.clone()).ok())
        .unwrap_or(false)
}

fn prop_string(props: &Props, key: &str) -> String {
    props
        .get(key)
        .and_then(|value| String::try_from(value.clone()).ok())
        .unwrap_or_default()
}

fn prop_u32(props: &Props, key: &str) -> Option<u32> {
    props
        .get(key)
        .and_then(|value| u32::try_from(value.clone()).ok())
}

/// Wire reply to the neutral state. No rules here on purpose.
fn to_state(wire: WireState) -> DisplayState {
    let (_serial, monitors, logical, props) = wire;
    // 2 = physical (MetaLogicalMonitorLayoutMode); 1 and a missing property
    // are the logical mode.
    let layout_mode = match prop_u32(&props, "layout-mode") {
        Some(2) => LayoutMode::Physical,
        _ => LayoutMode::Logical,
    };
    DisplayState {
        layout_mode,
        primary_is_focus: false,
        physical: monitors
            .into_iter()
            .map(|(identity, modes, props)| {
                let (connector, vendor, product, serial) = identity;
                let display_name = prop_string(&props, "display-name");
                PhysicalMonitor {
                    connector,
                    vendor,
                    product,
                    serial,
                    display_name,
                    modes: modes
                        .into_iter()
                        .map(
                            |(_id, width, height, _refresh, _pref, _scales, mode_props)| {
                                DisplayMode {
                                    width: width.max(0) as u32,
                                    height: height.max(0) as u32,
                                    is_current: prop_bool(&mode_props, "is-current"),
                                }
                            },
                        )
                        .collect(),
                }
            })
            .collect(),
        logical: logical
            .into_iter()
            .map(
                |(x, y, scale, transform, primary, members, _props)| LogicalMonitor {
                    x,
                    y,
                    scale,
                    transform,
                    primary,
                    connectors: members
                        .into_iter()
                        .map(|(connector, ..)| connector)
                        .collect(),
                },
            )
            .collect(),
    }
}

fn read_kscreen() -> Result<DisplayState, SnapshotError> {
    let output = Command::new("kscreen-doctor")
        .arg("-j")
        .output()
        .map_err(|error| SnapshotError::KScreen(format!("kscreen-doctor did not run: {error}")))?;
    if !output.status.success() {
        return Err(SnapshotError::KScreen(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let data: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| SnapshotError::KScreen(format!("unreadable JSON: {error}")))?;
    kscreen_state(&data).map_err(SnapshotError::KScreen)
}

fn read_hyprland(socket_path: &Path) -> Result<DisplayState, SnapshotError> {
    let data = query(socket_path, ReadQuery::Monitors).map_err(SnapshotError::Hyprland)?;
    hyprland_state(&data).map_err(SnapshotError::Hyprland)
}

enum Source {
    Mutter {
        connection: Connection,
        changes: Box<Mutex<SignalStream<'static>>>,
    },
    KScreen,
    Hyprland(PathBuf),
    /// RandR, read fresh on every snapshot: one round trip of about a
    /// millisecond, so no layout change can hide behind a cache.
    X11(Box<super::x11::X11>),
}

/// Reads the display table and keeps it fresh (GNOME: `MonitorsChanged`;
/// Plasma: a short cache).
///
/// `Debug` is hand written: the signal stream is not `Debug`, and printing a
/// live D-Bus connection would be noise rather than information.
pub struct DisplayReader {
    source: Source,
    cached: Mutex<Option<(Instant, DisplaySnapshot)>>,
}

impl std::fmt::Debug for DisplayReader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DisplayReader")
            .field("kscreen", &matches!(self.source, Source::KScreen))
            .field("cached", &self.cached_snapshot().is_some())
            .finish_non_exhaustive()
    }
}

impl DisplayReader {
    /// The reader for this session's desktop.
    pub fn connect() -> Result<Self, zbus::Error> {
        match DesktopKind::detect() {
            DesktopKind::Kde => Ok(Self {
                source: Source::KScreen,
                cached: Mutex::new(None),
            }),
            DesktopKind::Gnome => Self::connect_mutter(),
            DesktopKind::Hyprland => Ok(Self {
                source: Source::Hyprland(hyprland_socket().ok_or_else(|| {
                    zbus::Error::Failure("Hyprland session socket unavailable".into())
                })?),
                cached: Mutex::new(None),
            }),
            DesktopKind::Cinnamon | DesktopKind::Xfce => Ok(Self {
                source: Source::X11(Box::new(
                    super::x11::X11::connect()
                        .map_err(|error| zbus::Error::Failure(error.to_string()))?,
                )),
                cached: Mutex::new(None),
            }),
            DesktopKind::Unknown => Err(zbus::Error::Failure(
                "desktop display backend unavailable".into(),
            )),
        }
    }

    pub fn connect_mutter() -> Result<Self, zbus::Error> {
        let connection =
            zbus::block_on(Builder::session()?.method_timeout(METHOD_TIMEOUT).build())?;
        let proxy = zbus::block_on(Proxy::new(&connection, DESTINATION, PATH, INTERFACE))?;
        let changes = zbus::block_on(proxy.receive_signal("MonitorsChanged"))?;
        Ok(Self {
            source: Source::Mutter {
                connection,
                changes: Box::new(Mutex::new(changes)),
            },
            cached: Mutex::new(None),
        })
    }

    /// Drain pending `MonitorsChanged` signals; true when the layout moved.
    /// KScreen: true once the cached table is older than `KSCREEN_CACHE`.
    fn layout_changed(&self) -> bool {
        let changes = match &self.source {
            Source::Mutter { changes, .. } => changes,
            Source::X11(_) => return true,
            Source::KScreen | Source::Hyprland(_) => {
                return self
                    .cached
                    .lock()
                    .ok()
                    .and_then(|cached| cached.as_ref().map(|(at, _)| at.elapsed()))
                    .is_some_and(|age| age >= KSCREEN_CACHE);
            }
        };
        let mut stream = match changes.lock() {
            Ok(stream) => stream,
            Err(poisoned) => poisoned.into_inner(),
        };
        // Bekleyen sinyalleri bloklamadan bosalt: `or` once ilk gelecegi
        // yokluyor, yani sinyal varsa hemen doner; yoksa sifir sureli zamanlayici
        // kazanir. Ayni kalip `desktop_state.rs`te de kullaniliyor.
        let mut changed = false;
        loop {
            let pending = zbus::block_on(future::or(
                async { stream.next().await.map(|_| ()) },
                async {
                    Timer::after(Duration::ZERO).await;
                    None
                },
            ));
            if pending.is_none() {
                break;
            }
            changed = true;
        }
        changed
    }

    /// The current table, refused rather than guessed when it cannot be mapped.
    pub fn snapshot(&self) -> Result<DisplaySnapshot, SnapshotError> {
        if self.layout_changed() {
            self.invalidate();
        } else if let Some(cached) = self.cached_snapshot() {
            return Ok(cached);
        }

        let state = match &self.source {
            Source::Mutter { connection, .. } => {
                let wire: WireState = zbus::block_on(async {
                    let proxy = Proxy::new(connection, DESTINATION, PATH, INTERFACE).await?;
                    proxy.call("GetCurrentState", &()).await
                })?;
                to_state(wire)
            }
            Source::KScreen => read_kscreen()?,
            Source::Hyprland(socket) => read_hyprland(socket)?,
            Source::X11(x11) => x11
                .display_state()
                .map_err(|error| SnapshotError::X11(error.to_string()))?,
        };

        let monitors = resolve(&state)?;
        let snapshot = DisplaySnapshot {
            topology_id: topology_id(&monitors),
            monitors,
        };
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some((Instant::now(), snapshot.clone()));
        }
        Ok(snapshot)
    }

    fn cached_snapshot(&self) -> Option<DisplaySnapshot> {
        self.cached
            .lock()
            .ok()
            .and_then(|cached| cached.as_ref().map(|(_, snapshot)| snapshot.clone()))
    }

    pub fn invalidate(&self) {
        if let Ok(mut cached) = self.cached.lock() {
            *cached = None;
        }
    }
}
