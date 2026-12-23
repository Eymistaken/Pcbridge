//! What can go wrong with the desktop: a code that never changes its name, and
//! a text for a person.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Safety,
    Permission,
    Capability,
    Capture,
    Coordinate,
    Accessibility,
    Execution,
    Ipc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    DesktopDisabled,
    GrantRequired,
    GrantExpired,
    Revoked,
    ScreenLocked,
    LockStateUnknown,
    UserActive,
    ActivityUnknown,
    RateLimited,

    PermissionRequired,
    PermissionDenied,
    DeviceNotGranted,

    Unsupported,
    BackendUnavailable,
    DependencyMissing,

    FrameTimeout,
    StaleFrame,
    FrameFormatUnsupported,
    FrameTooLarge,
    DisplayChanged,
    DisplayMappingUnknown,
    /// The picture was taken and did not reach the client whole.
    ImageDeliveryFailed,

    ShotNotFound,
    ShotInvalid,
    ShotStale,
    AmbiguousCoordinate,

    PasswordField,
    ConfirmationRequired,

    TargetMismatch,
    ElementStale,
    ElementAmbiguous,
    ActionUnsupported,
    /// The field was written and holds another text than was sent.
    TextMismatch,

    Timeout,
    Cancelled,
    ExecutionUnknown,
    Busy,

    RecordingActive,
    RecordingNotFound,
    RecordingLimit,
    RecordingFiles,
    BufferNotOpen,
    /// The screen history no longer holds this frame.
    FrameGone,

    NativeNotFound,
    ProtocolMismatch,
    NativeCrashed,
    InvalidFrame,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub category: Category,
    pub retryable: bool,
    pub suggested_action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_state: Option<String>,
}

impl Error {
    /// One that trying again does not help.
    #[must_use]
    pub fn new(code: Code, category: Category, message: impl Into<String>) -> Box<Self> {
        Box::new(Self {
            code,
            message: message.into(),
            category,
            retryable: false,
            suggested_action: String::new(),
            permission_scope: None,
            backend: None,
            execution_state: None,
        })
    }

    /// What the safety gate refuses, in its scope.
    #[must_use]
    pub fn safety(code: Code, message: impl Into<String>) -> Box<Self> {
        Self::new(code, Category::Safety, message).scope("pcbridge.desktop")
    }

    #[must_use]
    pub fn retry(mut self: Box<Self>) -> Box<Self> {
        self.retryable = true;
        self
    }

    /// What to do about it.
    #[must_use]
    pub fn action(mut self: Box<Self>, action: impl Into<String>) -> Box<Self> {
        self.suggested_action = action.into();
        self
    }

    #[must_use]
    pub fn scope(mut self: Box<Self>, scope: &str) -> Box<Self> {
        self.permission_scope = Some(scope.into());
        self
    }

    #[must_use]
    pub fn backend(mut self: Box<Self>, backend: &str) -> Box<Self> {
        self.backend = Some(backend.into());
        self
    }

    #[must_use]
    pub fn state(mut self: Box<Self>, state: &str) -> Box<Self> {
        self.execution_state = Some(state.into());
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Box<Error>>;
