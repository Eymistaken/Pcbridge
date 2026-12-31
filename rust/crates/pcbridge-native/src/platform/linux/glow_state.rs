//! Fresh, process- and grant-bound evidence from the native frame owner.

use std::path::Path;

use pcbridge_core::LeaseToken;
pub use pcbridge_core::evidence::{
    FRAME_FILE as STATE_FILE, FRAME_MAX_AGE_MS as MAX_AGE_MS, FrameRecord, FrameSession, parent_pid,
};
use pcbridge_core::evidence::{read_frame, unix_ms};

/// This process's session, from the environment the daemon passed.
#[must_use]
pub fn current_session() -> Option<FrameSession> {
    let kind = super::desktop::DesktopKind::detect();
    if kind.is_x11() {
        let display = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty())?;
        Some(FrameSession::X11 { display })
    } else if kind == super::desktop::DesktopKind::Kde {
        let display = std::env::var("WAYLAND_DISPLAY").ok()?;
        (!display.is_empty()).then_some(FrameSession::Plasma { display })
    } else {
        Some(FrameSession::Wayland {
            display: std::env::var("WAYLAND_DISPLAY").ok()?,
            signature: std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?,
        })
    }
}

/// A current monitor query must agree with the outputs actually presented.
/// The trusted record is read afterward so an IPC delay cannot age its proof
/// past the freshness limit while a protected operation is being admitted.
#[must_use]
pub fn read_on_current_outputs(
    directory: &Path,
    token: &LeaseToken,
    socket: Option<&Path>,
) -> Option<FrameRecord> {
    let state = match socket {
        Some(socket) => {
            let data = super::hyprland::query(socket, super::hyprland::ReadQuery::Monitors).ok()?;
            super::display::hyprland_state(&data).ok()?
        }
        // X11: a fresh RandR read on its own connection.
        None => super::x11::X11::connect().ok()?.display_state().ok()?,
    };
    let monitors = pcbridge_core::display::resolve(&state).ok()?;
    let record = read(directory, token)?;
    record.covers_outputs(&monitors).then_some(record)
}

/// An absent, foreign, stale, dead, or replaced writer must never enable
/// invisible desktop control.
#[must_use]
pub fn read(directory: &Path, token: &LeaseToken) -> Option<FrameRecord> {
    let binary = std::env::current_exe().ok()?;
    read_frame(
        directory,
        token,
        &current_session()?,
        &binary,
        unix_ms(std::time::SystemTime::now()),
    )
}
