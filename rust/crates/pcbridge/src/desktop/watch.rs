//! Closes what a grant opened as soon as that grant ends, without waiting for
//! the next action.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::json;

use super::lease::Token;
use super::provider::SharedGrants;

pub type Cleanup = Arc<dyn Fn() + Send + Sync>;

pub struct Watch {
    gate: SharedGrants,
    cleanup: Cleanup,
    token: Arc<Mutex<Option<Token>>>,
    started: AtomicBool,
    stop: Arc<AtomicBool>,
}

impl Watch {
    #[must_use]
    pub fn new(gate: SharedGrants, cleanup: Cleanup) -> Self {
        Self {
            gate,
            cleanup,
            token: Arc::default(),
            started: AtomicBool::new(false),
            stop: Arc::default(),
        }
    }

    /// From now on the resources belong to this grant.
    pub fn track(&self, token: Option<Token>) {
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) = token;
        if self.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let (gate, cleanup) = (Arc::clone(&self.gate), Arc::clone(&self.cleanup));
        let (token, stop) = (Arc::clone(&self.token), Arc::clone(&self.stop));
        thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(100));
                // Held during the cleanup: a new call must not open anything
                // while the old grant's things are being closed.
                let mut held = token.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(token) = held.clone() else {
                    continue;
                };
                let Err(error) = gate.check_resources(&token) else {
                    continue;
                };
                *held = None;
                cleanup();
                gate.audit(
                    "desktop_resource_guard_closed",
                    json!({
                        "grant_id": token.grant_id, "revoke_epoch": token.revoke_epoch,
                        "reason": error.code,
                    }),
                );
            }
        });
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
