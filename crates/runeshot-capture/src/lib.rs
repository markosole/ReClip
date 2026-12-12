//! Platform-neutral capture contracts.
//!
//! This crate deliberately does not depend on a windowing or rendering toolkit.
//! Platform backends provide their native frame payload through the associated
//! types on [`CaptureBackend`] and [`CaptureSession`].

mod backend;
mod error;
mod latest_frame;
mod model;

pub use backend::{CaptureBackend, CaptureSession};
pub use error::{CaptureError, CaptureErrorKind};
pub use latest_frame::{
    ChannelStats, LatestFrameReceiver, LatestFrameSender, ReceiveError, SendError, SendOutcome,
    latest_frame_channel,
};
pub use model::{
    CaptureFrame, CaptureIntent, CaptureRequest, CaptureTarget, CursorCapture, DisplayId,
    FrameRateLimit, FrameTimestamp, PhysicalRect, PixelFormat, PixelFormatPreference, PixelSize,
    WindowId,
};
