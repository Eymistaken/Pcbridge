//! What the native helper answers for Cinnamon and Xfce. pcbridge itself has no
//! X11 code: each question starts one helper, asks it and stops it.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value as Json, json};

use super::lease::Store;
use crate::config::{self, Config, NativeSpec};
use crate::jobs::now;
use crate::native::{self, Client, Settings};
use crate::paths;

static PLACE: Mutex<Option<(NativeSpec, PathBuf)>> = Mutex::new(None);

/// Use this config for the questions to come; without it the default file is
/// read, as the commands do.
pub fn configure(cfg: &Config) {
    let mut place = PLACE.lock().unwrap_or_else(PoisonError::into_inner);
    *place = Some((cfg.native.clone(), cfg.state_dir.clone()));
}

fn place() -> Option<(NativeSpec, PathBuf)> {
    let mut place = PLACE.lock().unwrap_or_else(PoisonError::into_inner);
    if place.is_none() {
        *place = config::load(None, false)
            .ok()
            .map(|cfg| (cfg.native, cfg.state_dir));
    }
    place.clone()
}

/// The native helper of this config, when there is one.
#[must_use]
pub fn helper() -> Option<PathBuf> {
    native::discover(&place()?.0).ok()
}

/// The answer; none without a helper, a grant or an answer. A title is content
/// of the screen, so `granted` questions carry the open grant and are not
/// asked without one.
#[must_use]
pub fn ask(method: &str, mut params: Json, granted: bool) -> Option<Json> {
    let (native, state) = place()?;
    if granted {
        let token = Store::new(&state).read().token(now())?;
        params["grant_id"] = token.grant_id.into();
        params["revoke_epoch"] = token.revoke_epoch.into();
    }
    let failed = |error: Box<super::errors::Error>| log::info!("x11: {method}: {}", error.message);
    let binary = native::discover(&native).map_err(failed).ok()?;
    let mut settings = Settings::new(binary, state, paths::session_dir());
    settings.timeout = Duration::from_secs(3);
    let client = Client::new(settings);
    let reply = client.request(method, params).map_err(failed).ok()?;
    Some(reply.result).filter(Json::is_object)
}

/// `{found, app, title, geometry}` of the active window.
#[must_use]
pub fn focused() -> Option<Json> {
    ask("window.focused", json!({}), true)
}

/// `{activated, ambiguous, found, app, title}` after asking for `target`.
#[must_use]
pub fn activate(target: &str) -> Option<Json> {
    ask("window.activate", json!({ "target": target }), true)
}
