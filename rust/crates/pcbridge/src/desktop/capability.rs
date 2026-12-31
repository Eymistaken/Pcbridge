//! What the desktop can do here, and how that is known.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use super::errors::Code;
use crate::distro;
use crate::jobs::now;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Supported,
    Unsupported,
    Unavailable,
    PermissionRequired,
    Degraded,
}

impl State {
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unsupported => "unsupported",
            Self::Unavailable => "unavailable",
            Self::PermissionRequired => "permission_required",
            Self::Degraded => "degraded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Probe,
    /// A tool tried it.
    Operation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub state: State,
    pub backend: String,
    pub scope: String,
    pub reason_code: Option<Code>,
    pub limitations: Vec<String>,
    pub observed_at: f64,
    pub evidence: Evidence,
    pub usable_now: bool,
}

impl Capability {
    #[must_use]
    pub fn new(state: State, backend: &str, scope: &str) -> Self {
        Self {
            state,
            backend: backend.into(),
            scope: scope.into(),
            reason_code: None,
            limitations: Vec::new(),
            observed_at: now(),
            evidence: Evidence::Probe,
            usable_now: matches!(state, State::Supported | State::Degraded),
        }
    }

    #[must_use]
    pub fn because(mut self, code: impl Into<Option<Code>>) -> Self {
        self.reason_code = code.into();
        self
    }

    /// Something a person has to know about it.
    #[must_use]
    pub fn note(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.limitations.push(text);
        }
        self
    }
}

/// By name: `capture.monitor`, `input.keyboard`, ...
pub type Capabilities = BTreeMap<String, Capability>;

/// What to install for one that only says that something is missing.
pub fn add_install_hints(capabilities: &mut Capabilities) {
    for (name, capability) in capabilities {
        let missing = capability.reason_code == Some(Code::DependencyMissing);
        if !missing || !capability.limitations.is_empty() {
            continue;
        }
        if name.starts_with("clipboard.") {
            let install = distro::how_to_install("wl-clipboard");
            capability
                .limitations
                .push(format!("wl-clipboard is not installed: {install}"));
        } else if name.starts_with("input.") {
            capability.limitations.push(
                "the uinput device is missing: run `pcbridge setup` (installs the udev rule and \
                 loads the module; asks for sudo)"
                    .into(),
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Authorization {
    pub desktop_enabled: bool,
    pub grant_remaining_seconds: u64,
    pub hard_remaining_seconds: u64,
    pub screen_lock_state: String,
    pub revoke_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub capabilities: Capabilities,
    /// What the last attempts showed.
    pub last_operations: Capabilities,
    pub authorization: Authorization,
}

/// Keeps what the providers said until something about them changes.
#[derive(Default)]
pub struct Registry(Mutex<Known>);

#[derive(Default)]
struct Known {
    token: Option<Json>,
    probes: Capabilities,
    operations: Capabilities,
}

impl Registry {
    pub fn snapshot(
        &self,
        token: Json,
        probe: impl FnOnce() -> Capabilities,
        authorization: Authorization,
    ) -> Snapshot {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if known.token.as_ref() != Some(&token) {
            *known = Known {
                token: Some(token),
                probes: probe(),
                operations: BTreeMap::new(),
            };
        }
        Snapshot {
            capabilities: known.probes.clone(),
            last_operations: known.operations.clone(),
            authorization,
        }
    }

    pub fn record(&self, name: &str, mut capability: Capability) {
        capability.evidence = Evidence::Operation;
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.operations.insert(name.into(), capability);
    }

    pub fn forget(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Known::default();
    }
}
