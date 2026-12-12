use std::error::Error;
use std::fmt::{self, Display, Formatter};

/// Broad, portable classes of capture failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum CaptureErrorKind {
    InvalidRequest,
    Unsupported,
    BackendUnavailable,
    PermissionDenied,
    TargetNotFound,
    TargetClosed,
    Cancelled,
    DeviceLost,
    Platform,
    Internal,
}

/// An error that can cross the platform-backend boundary without exposing
/// native handles or error types.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureError {
    kind: CaptureErrorKind,
    operation: &'static str,
    message: String,
}

impl CaptureError {
    pub fn new(
        kind: CaptureErrorKind,
        operation: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            operation,
            message: message.into(),
        }
    }

    pub const fn kind(&self) -> CaptureErrorKind {
        self.kind
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for CaptureError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} failed ({:?}): {}",
            self.operation, self.kind, self.message
        )
    }
}

impl Error for CaptureError {}
