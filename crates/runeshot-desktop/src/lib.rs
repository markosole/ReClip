//! Windows desktop composition root for `ReClip`.
//!
//! This crate is the only layer allowed to connect Rune presentation intents
//! to the safe Windows platform facade and the still-capture workflow.

#![forbid(unsafe_code)]

mod document_output;
mod document_render;
mod host;
#[cfg(windows)]
mod launcher_window;
mod pixels;
mod preferences;
mod recording;
mod updates;
mod verification;
mod video_preview;

pub use document_render::{
    CancelledRenderWork, DocumentRenderQueue, DocumentRenderResult, RenderEnqueueOutcome,
    RenderPurpose, RenderQueueError, RenderQueueLimits, RenderQueueMetrics,
    snapshot_semantic_bytes,
};

pub use pixels::{
    CaptureSelection, DisplaySurface, PixelWorkflowError, captured_surface, captured_surface_owned,
    compose_frozen_selection, compose_selection, physical_rect, resolve_selection,
};

/// Starts the current Rune application shell.
///
/// Tray, shortcut, capture-worker, and overlay wiring are added here so the
/// UI and application crates remain independent of raw Windows APIs.
pub fn run() {
    host::run();
}
