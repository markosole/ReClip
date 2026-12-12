#![forbid(unsafe_code)]
//! Versioned, privacy-safe performance diagnostics for `RuneShot`.
//!
//! This crate contains no platform APIs. Platform adapters populate its typed
//! snapshots; hosts add monotonic markers and serialize reports as JSON/JSONL.

mod clock;
mod resize;
mod resource;
mod schema;
mod stats;

pub use clock::{MarkerError, MarkerTimeline, MonotonicClock, SystemClock};
pub use resize::{
    DipSizeMilli, PhysicalSize, RESIZE_TRACE_MAX_MARKERS, ResizeAudit, ResizeBoundary,
    ResizeExtent, ResizeMarker, ResizeMarkerKind, ResizeOutcome, ResizeStage, ResizeTrace,
    ResizeTraceSnapshot, ResizeValueError, ScaleMilli,
};
pub use resource::{
    QueueError, QueueSnapshot, QueueTracker, ResourceError, ResourceKind, ResourceLedger,
    ResourceSnapshot, ResourceUsage,
};
pub use schema::{
    AdapterMemorySnapshot, BudgetCheck, BudgetUnit, BuildMetadata, DiagnosticEvent,
    DiagnosticEventKind, DisplayMetadata, DurationPercentiles, EnvironmentMetadata, MetricValue,
    ProcessMetricsSnapshot, SCHEMA_VERSION, ScenarioKind, ScenarioReport, ScenarioSample,
    UnixMillis,
};
pub use stats::{PercentileError, duration_percentiles};
