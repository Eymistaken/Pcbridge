//! Time that a test can put its own in the place of.

use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use crate::cancel;
use crate::desktop::errors::Result;
use crate::seam;

/// Seconds that only go forward.
#[must_use]
pub fn monotonic() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let given = seam::replaced("clock.monotonic", ()).and_then(std::result::Result::ok);
    given.unwrap_or_else(|| START.get_or_init(Instant::now).elapsed().as_secs_f64())
}

/// Waits, and ends early when the call is cancelled.
pub fn sleep(seconds: f64) -> Result<()> {
    if seam::replaced::<()>("clock.sleep", (seconds,)).is_some() {
        return cancel::check();
    }
    let end = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
    loop {
        cancel::check()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(50)));
    }
}
