//! Validated recording workflow state.

use core::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Longest supported countdown. Longer delays are almost certainly configuration errors.
pub const MAX_COUNTDOWN_MILLISECONDS: u32 = 60_000;

/// A non-zero, bounded countdown duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct CountdownDuration(u32);

impl CountdownDuration {
    /// Creates a countdown between 1 ms and 60 seconds.
    pub fn new(milliseconds: u32) -> Result<Self, InvalidCountdownDuration> {
        if milliseconds == 0 || milliseconds > MAX_COUNTDOWN_MILLISECONDS {
            return Err(InvalidCountdownDuration { milliseconds });
        }
        Ok(Self(milliseconds))
    }

    /// Returns the duration in milliseconds.
    pub const fn milliseconds(self) -> u32 {
        self.0
    }
}

impl From<CountdownDuration> for u32 {
    fn from(value: CountdownDuration) -> Self {
        value.0
    }
}

impl TryFrom<u32> for CountdownDuration {
    type Error = InvalidCountdownDuration;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Error returned for zero or unreasonably long countdowns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("countdown duration {milliseconds} ms must be between 1 and 60000 ms")]
pub struct InvalidCountdownDuration {
    milliseconds: u32,
}

/// Whether recording begins immediately or after a validated countdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartMode {
    Instant,
    Countdown(CountdownDuration),
}

/// Stable categories suitable for logging and telemetry without an error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingFailureCode {
    Capture,
    Encoder,
    Audio,
    Output,
    Unknown,
}

/// A recording error retained by the terminal `Failed` state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingFailure {
    code: RecordingFailureCode,
    message: String,
}

impl RecordingFailure {
    /// Constructs a recording failure with a human-readable diagnostic message.
    pub fn new(code: RecordingFailureCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Returns the stable error category.
    pub const fn code(&self) -> RecordingFailureCode {
        self.code
    }

    /// Returns the diagnostic message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Recording workflow state, including terminal outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingState {
    Ready,
    Countdown { duration: CountdownDuration },
    Recording,
    Paused,
    Finalizing,
    Completed,
    Cancelled,
    Failed(RecordingFailure),
}

impl RecordingState {
    /// Returns a payload-free discriminator for transition checks and UI binding.
    pub const fn kind(&self) -> RecordingStateKind {
        match self {
            Self::Ready => RecordingStateKind::Ready,
            Self::Countdown { .. } => RecordingStateKind::Countdown,
            Self::Recording => RecordingStateKind::Recording,
            Self::Paused => RecordingStateKind::Paused,
            Self::Finalizing => RecordingStateKind::Finalizing,
            Self::Completed => RecordingStateKind::Completed,
            Self::Cancelled => RecordingStateKind::Cancelled,
            Self::Failed(_) => RecordingStateKind::Failed,
        }
    }

    /// Returns whether this is a terminal state.
    pub const fn is_terminal(&self) -> bool {
        matches!(
            Self::kind(self),
            RecordingStateKind::Completed
                | RecordingStateKind::Cancelled
                | RecordingStateKind::Failed
        )
    }
}

/// Payload-free recording state discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingStateKind {
    Ready,
    Countdown,
    Recording,
    Paused,
    Finalizing,
    Completed,
    Cancelled,
    Failed,
}

/// Requested recording state transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingAction {
    Start(StartMode),
    CountdownElapsed,
    Pause,
    Resume,
    Stop,
    Finalize,
    Cancel,
    Fail(RecordingFailure),
    Reset,
}

impl RecordingAction {
    const fn name(&self) -> &'static str {
        match self {
            Self::Start(_) => "start",
            Self::CountdownElapsed => "countdown_elapsed",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Stop => "stop",
            Self::Finalize => "finalize",
            Self::Cancel => "cancel",
            Self::Fail(_) => "fail",
            Self::Reset => "reset",
        }
    }
}

/// A successful state transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingTransition {
    pub from: RecordingStateKind,
    pub to: RecordingStateKind,
}

/// An invalid state/action pair. Applying it leaves the state unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("recording action `{action}` is invalid while in state {state:?}")]
pub struct RecordingTransitionError {
    pub state: RecordingStateKind,
    pub action: &'static str,
}

/// Owns and validates the complete recording workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingStateMachine {
    state: RecordingState,
}

impl Default for RecordingStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl RecordingStateMachine {
    /// Creates a recorder ready to start.
    pub const fn new() -> Self {
        Self {
            state: RecordingState::Ready,
        }
    }

    /// Returns the current state.
    pub const fn state(&self) -> &RecordingState {
        &self.state
    }

    /// Applies a validated transition, leaving state unchanged on error.
    pub fn apply(
        &mut self,
        action: RecordingAction,
    ) -> Result<RecordingTransition, RecordingTransitionError> {
        let from = self.state.kind();
        let action_name = action.name();
        let next = match (from, action) {
            (RecordingStateKind::Ready, RecordingAction::Start(StartMode::Instant))
            | (RecordingStateKind::Countdown, RecordingAction::CountdownElapsed) => {
                RecordingState::Recording
            }
            (RecordingStateKind::Ready, RecordingAction::Start(StartMode::Countdown(duration))) => {
                RecordingState::Countdown { duration }
            }
            (RecordingStateKind::Recording, RecordingAction::Pause) => RecordingState::Paused,
            (RecordingStateKind::Paused, RecordingAction::Resume) => RecordingState::Recording,
            (RecordingStateKind::Recording | RecordingStateKind::Paused, RecordingAction::Stop) => {
                RecordingState::Finalizing
            }
            (RecordingStateKind::Finalizing, RecordingAction::Finalize) => {
                RecordingState::Completed
            }
            (
                RecordingStateKind::Ready
                | RecordingStateKind::Countdown
                | RecordingStateKind::Recording
                | RecordingStateKind::Paused
                | RecordingStateKind::Finalizing,
                RecordingAction::Cancel,
            ) => RecordingState::Cancelled,
            (
                RecordingStateKind::Ready
                | RecordingStateKind::Countdown
                | RecordingStateKind::Recording
                | RecordingStateKind::Paused
                | RecordingStateKind::Finalizing,
                RecordingAction::Fail(failure),
            ) => RecordingState::Failed(failure),
            (
                RecordingStateKind::Completed
                | RecordingStateKind::Cancelled
                | RecordingStateKind::Failed,
                RecordingAction::Reset,
            ) => RecordingState::Ready,
            (state, _) => {
                return Err(RecordingTransitionError {
                    state,
                    action: action_name,
                });
            }
        };

        let to = next.kind();
        self.state = next;
        Ok(RecordingTransition { from, to })
    }
}

impl fmt::Display for RecordingStateKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}
