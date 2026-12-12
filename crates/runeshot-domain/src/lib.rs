//! Platform-independent domain types for `RuneShot`.

pub mod geometry;
pub mod identity;
pub mod recording;
pub mod selection;

pub use geometry::{
    CoordinateUnit, DesktopPoint, DesktopPx, DesktopRect, DesktopSize, Dip, DipPoint, DipRect,
    DipSize, DocumentPoint, DocumentPx, DocumentRect, DocumentSize, GeometryError, Point,
    PointRounding, Rect, RectRounding, Scale, Size, Vector,
};
pub use identity::{CaptureSessionId, DocumentId, RecordingSessionId};
pub use recording::{
    CountdownDuration, InvalidCountdownDuration, RecordingAction, RecordingFailure,
    RecordingFailureCode, RecordingState, RecordingStateKind, RecordingStateMachine,
    RecordingTransition, RecordingTransitionError, StartMode,
};
pub use selection::{Direction, ResizeConstraints, Selection, SelectionError, SelectionHandle};
