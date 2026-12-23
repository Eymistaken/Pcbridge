//! Where a test can put its own answer in the place of the computer's: which
//! desktop this is, what the monitors are, what D-Bus says. Only a build with
//! the `test-harness` feature has it; in every other one `replaced` is `None`
//! and nothing of this is left.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::desktop::errors::Error;

/// What a test's function raised instead of an answer.
#[derive(Clone, Debug)]
pub enum Raised {
    Desktop(Box<Error>),
    Other(String),
}

impl Raised {
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::Desktop(error) => error.message,
            Self::Other(text) => text,
        }
    }
}

#[cfg(not(feature = "test-harness"))]
#[inline(always)]
pub fn replaced<T: DeserializeOwned>(_: &str, _: impl Serialize) -> Option<Result<T, Raised>> {
    None
}

#[cfg(feature = "test-harness")]
pub use harness::{HOOK, replaced};

#[cfg(feature = "test-harness")]
mod harness {
    use std::sync::OnceLock;

    use serde_json::Value as Json;

    use super::{DeserializeOwned, Raised, Serialize};

    type Hook = fn(&str, Json) -> Option<Result<Json, Raised>>;
    pub static HOOK: OnceLock<Hook> = OnceLock::new();

    pub fn replaced<T: DeserializeOwned>(
        name: &str,
        args: impl Serialize,
    ) -> Option<Result<T, Raised>> {
        let hook = HOOK.get()?;
        let answer = hook(name, serde_json::to_value(args).ok()?)?;
        Some(answer.map(|answer| {
            serde_json::from_value(answer)
                .unwrap_or_else(|error| panic!("the test's answer for {name}: {error}"))
        }))
    }
}
