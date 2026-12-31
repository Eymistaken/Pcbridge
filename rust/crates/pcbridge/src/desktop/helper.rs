//! One native helper for one grant.
//!
//! A helper binds the grant that it reads when it starts and never another, and
//! every `desktop_unlock` writes a new one. A helper kept beyond that refuses
//! everything (measured), so a request under another grant gets a new helper.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::errors::{Category, Code, Error, Result};
use super::lease::Token;
use super::provider::{Grants, Helper};
use crate::config::Config;
use crate::native::{self, Client, Settings};
use crate::{paths, seam};

pub type Create = Box<dyn Fn() -> Result<Arc<dyn Helper>> + Send + Sync>;

/// How a helper for this config is made.
#[must_use]
pub fn create(cfg: &Config) -> Create {
    let (native, state) = (cfg.native.clone(), cfg.state_dir.clone());
    Box::new(move || {
        let binary = native::discover(&native)?;
        Ok(Arc::new(Client::new(Settings::new(
            binary,
            state.clone(),
            paths::session_dir(),
        ))))
    })
}

/// Whether there is a helper, without starting one.
pub fn ready(cfg: &Config) -> std::result::Result<(), String> {
    if let Some(Ok(why)) = seam::replaced::<Option<String>>("helper.ready", ()) {
        return why.map_or(Ok(()), Err);
    }
    native::discover(&cfg.native)
        .map(drop)
        .map_err(|error| error.message)
}

/// The grant of a request, or why there is none.
pub fn token(gate: &dyn Grants, what: &str, backend: &str) -> Result<Token> {
    gate.token().ok_or_else(|| {
        Error::new(
            Code::GrantRequired,
            Category::Safety,
            format!("no desktop grant: {what} without a grant id"),
        )
        .action("Open the desktop grant with desktop_unlock and try again.")
        .backend(backend)
    })
}

type Held = Option<(Option<Token>, Arc<dyn Helper>)>;

pub struct Bound {
    create: Create,
    held: Mutex<Held>,
}

impl Bound {
    #[must_use]
    pub fn new(create: Create) -> Self {
        Self {
            create,
            held: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The helper that lives now, if any.
    #[must_use]
    pub fn live(&self) -> Option<Arc<dyn Helper>> {
        self.held().as_ref().map(|(_, helper)| Arc::clone(helper))
    }

    /// The one of this grant, if it lives.
    #[must_use]
    pub fn of(&self, token: &Token) -> Option<Arc<dyn Helper>> {
        let held = self.held();
        let (bound, helper) = held.as_ref()?;
        (bound.as_ref() == Some(token)).then(|| Arc::clone(helper))
    }

    /// The one of this grant. One of another grant is stopped first, after
    /// `retire` had a last word with it.
    pub fn for_grant(
        &self,
        token: &Token,
        retire: impl FnOnce(&dyn Helper),
    ) -> Result<Arc<dyn Helper>> {
        let mut held = self.held();
        let other = held.take_if(|(bound, _)| bound.as_ref().is_some_and(|bound| bound != token));
        if let Some((_, old)) = other {
            retire(&*old);
            old.close();
        }
        let helper = match held.take() {
            Some((_, helper)) => helper,
            None => (self.create)()?,
        };
        *held = Some((Some(token.clone()), Arc::clone(&helper)));
        Ok(helper)
    }

    pub fn close(&self) {
        let old = self.held().take();
        if let Some((_, helper)) = old {
            helper.close();
        }
    }
}
