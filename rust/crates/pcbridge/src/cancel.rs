//! A call that its client has given up on. The server gives each call a flag;
//! work that takes a while looks at it between two steps.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::desktop::errors::{Category, Code, Error, Result};

pub type Flag = Arc<AtomicBool>;

thread_local! {
    static FLAG: RefCell<Option<Flag>> = const { RefCell::new(None) };
}

/// Until this is dropped, this thread works for the call with this flag.
#[must_use]
pub struct Entered(Option<Flag>);

impl Drop for Entered {
    fn drop(&mut self) {
        FLAG.set(self.0.take());
    }
}

pub fn enter(flag: Option<Flag>) -> Entered {
    Entered(FLAG.replace(flag))
}

/// This thread's flag, for a thread that it starts.
#[must_use]
pub fn current() -> Option<Flag> {
    FLAG.with_borrow(Clone::clone)
}

pub fn check() -> Result<()> {
    let is_cancelled = |flag: &Option<Flag>| {
        flag.as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    };
    if FLAG.with_borrow(is_cancelled) {
        return Err(Error::new(
            Code::Cancelled,
            Category::Execution,
            "The client cancelled this call; the rest was not done.",
        )
        .state("unknown"));
    }
    Ok(())
}
