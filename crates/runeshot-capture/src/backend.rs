use std::fmt::Debug;

use crate::{CaptureError, CaptureFrame, CaptureRequest, LatestFrameReceiver};

/// A platform capture backend.
pub trait CaptureBackend: Debug + Send + Sync + 'static {
    type FramePayload: Debug + Send + 'static;
    type Session: CaptureSession<FramePayload = Self::FramePayload>;

    fn start(&self, request: CaptureRequest) -> Result<Self::Session, CaptureError>;
}

/// A running capture and its bounded stream of newest frames.
pub trait CaptureSession: Debug + Send + 'static {
    type FramePayload: Debug + Send + 'static;

    fn frames(&mut self) -> &mut LatestFrameReceiver<CaptureFrame<Self::FramePayload>>;

    /// Requests prompt cancellation. Implementations must be idempotent.
    fn cancel(&self);

    /// Stops capture and releases platform resources.
    fn stop(&mut self) -> Result<(), CaptureError>;
}
