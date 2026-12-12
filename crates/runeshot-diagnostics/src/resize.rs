use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

/// A non-empty physical-pixel extent sampled from the native or drawable boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct PhysicalSize {
    width: u32,
    height: u32,
}

#[derive(Debug, Deserialize)]
struct PhysicalSizeRepresentation {
    width: u32,
    height: u32,
}

impl<'de> Deserialize<'de> for PhysicalSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = PhysicalSizeRepresentation::deserialize(deserializer)?;
        Self::new(value.width, value.height).map_err(serde::de::Error::custom)
    }
}

impl PhysicalSize {
    pub fn new(width: u32, height: u32) -> Result<Self, ResizeValueError> {
        if width == 0 || height == 0 {
            return Err(ResizeValueError::ZeroDimension);
        }
        Ok(Self { width, height })
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }
}

/// A scale factor in thousandths, where `1000` is 100% and `2000` is 200%.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ScaleMilli(u32);

impl ScaleMilli {
    pub fn new(value: u32) -> Result<Self, ResizeValueError> {
        if value == 0 {
            return Err(ResizeValueError::ZeroScale);
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ScaleMilli {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u32::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

/// A device-independent extent in thousandths of a DIP.
///
/// Fixed point keeps resize traces deterministic at fractional scale factors.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DipSizeMilli {
    width: u64,
    height: u64,
}

#[derive(Debug, Deserialize)]
struct DipSizeMilliRepresentation {
    width: u64,
    height: u64,
}

impl<'de> Deserialize<'de> for DipSizeMilli {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = DipSizeMilliRepresentation::deserialize(deserializer)?;
        Self::new(value.width, value.height).map_err(serde::de::Error::custom)
    }
}

impl DipSizeMilli {
    pub fn new(width: u64, height: u64) -> Result<Self, ResizeValueError> {
        if width == 0 || height == 0 {
            return Err(ResizeValueError::ZeroDimension);
        }
        Ok(Self { width, height })
    }

    /// Converts physical pixels to DIPs, rounded to the nearest thousandth.
    pub fn from_physical(size: PhysicalSize, scale: ScaleMilli) -> Self {
        let convert = |pixels: u32| {
            let numerator = u64::from(pixels) * 1_000_000;
            (numerator + u64::from(scale.get()) / 2) / u64::from(scale.get())
        };
        Self {
            width: convert(size.width),
            height: convert(size.height),
        }
    }

    pub const fn width(self) -> u64 {
        self.width
    }

    pub const fn height(self) -> u64 {
        self.height
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ResizeValueError {
    #[error("resize dimensions must be non-zero")]
    ZeroDimension,
    #[error("resize scale must be non-zero")]
    ZeroScale,
}

/// A marker in the native-client-to-present resize path.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum ResizeMarkerKind {
    NativeClient { size: PhysicalSize },
    DpiScale { scale: ScaleMilli },
    DrawableConfigured { size: PhysicalSize },
    RuneViewport { size: DipSizeMilli },
    LayoutRoot { size: DipSizeMilli },
    RenderStarted,
    RenderFinished,
    PresentCompleted { size: PhysicalSize },
    Superseded { newer_resize_id: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResizeMarker {
    pub resize_id: u64,
    pub elapsed_ns: u64,
    pub kind: ResizeMarkerKind,
}

/// The first boundary at which a resize no longer matches its native client.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeBoundary {
    Drawable,
    RuneViewport,
    LayoutRoot,
    PresentedFrame,
}

/// The measurement stage absent from an incomplete resize generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeStage {
    NativeClient,
    DpiScale,
    DrawableConfigured,
    RuneViewport,
    LayoutRoot,
    RenderStarted,
    RenderFinished,
    PresentCompleted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum ResizeExtent {
    PhysicalPixels { size: PhysicalSize },
    DipMilli { size: DipSizeMilli },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ResizeOutcome {
    Matched,
    Superseded {
        newer_resize_id: u64,
    },
    Incomplete {
        missing: ResizeStage,
    },
    Stale {
        boundary: ResizeBoundary,
        expected: ResizeExtent,
        actual: ResizeExtent,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResizeAudit {
    pub resize_id: u64,
    pub outcome: ResizeOutcome,
    pub native_to_present_ns: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResizeTraceSnapshot {
    pub capacity: usize,
    pub dropped_markers: u64,
    pub markers: Vec<ResizeMarker>,
}

/// A bounded resize trace. A zero-capacity trace is disabled and allocates no marker storage.
#[derive(Debug, Default)]
pub struct ResizeTrace {
    capacity: usize,
    dropped_markers: u64,
    markers: VecDeque<ResizeMarker>,
}

/// Hard upper bound for retained resize markers per trace.
pub const RESIZE_TRACE_MAX_MARKERS: usize = 4_096;

impl ResizeTrace {
    pub const fn disabled() -> Self {
        Self {
            capacity: 0,
            dropped_markers: 0,
            markers: VecDeque::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.min(RESIZE_TRACE_MAX_MARKERS);
        Self {
            capacity,
            dropped_markers: 0,
            markers: VecDeque::with_capacity(capacity),
        }
    }

    /// Records one marker, returning `false` when tracing is disabled.
    pub fn record(&mut self, marker: ResizeMarker) -> bool {
        if self.capacity == 0 {
            return false;
        }
        if self.markers.len() == self.capacity {
            self.markers.pop_front();
            self.dropped_markers = self.dropped_markers.saturating_add(1);
        }
        self.markers.push_back(marker);
        true
    }

    pub fn snapshot(&self) -> ResizeTraceSnapshot {
        ResizeTraceSnapshot {
            capacity: self.capacity,
            dropped_markers: self.dropped_markers,
            markers: self.markers.iter().copied().collect(),
        }
    }

    pub fn audits(&self) -> Vec<ResizeAudit> {
        let mut builders = BTreeMap::<u64, AuditBuilder>::new();
        for marker in &self.markers {
            builders
                .entry(marker.resize_id)
                .or_default()
                .record(*marker);
        }
        builders
            .into_iter()
            .map(|(resize_id, builder)| builder.finish(resize_id))
            .collect()
    }

    pub fn matching_present_latencies_ns(&self) -> Vec<u64> {
        self.audits()
            .into_iter()
            .filter_map(|audit| {
                (audit.outcome == ResizeOutcome::Matched)
                    .then_some(audit.native_to_present_ns)
                    .flatten()
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct AuditBuilder {
    native: Option<(PhysicalSize, u64)>,
    scale: Option<ScaleMilli>,
    drawable: Option<PhysicalSize>,
    viewport: Option<DipSizeMilli>,
    root: Option<DipSizeMilli>,
    render_started: bool,
    render_finished: bool,
    presented: Option<(PhysicalSize, u64)>,
    superseded_by: Option<u64>,
}

impl AuditBuilder {
    fn record(&mut self, marker: ResizeMarker) {
        match marker.kind {
            ResizeMarkerKind::NativeClient { size } => {
                self.native = Some((size, marker.elapsed_ns));
            }
            ResizeMarkerKind::DpiScale { scale } => self.scale = Some(scale),
            ResizeMarkerKind::DrawableConfigured { size } => self.drawable = Some(size),
            ResizeMarkerKind::RuneViewport { size } => self.viewport = Some(size),
            ResizeMarkerKind::LayoutRoot { size } => self.root = Some(size),
            ResizeMarkerKind::RenderStarted => self.render_started = true,
            ResizeMarkerKind::RenderFinished => self.render_finished = true,
            ResizeMarkerKind::PresentCompleted { size } => {
                self.presented = Some((size, marker.elapsed_ns));
            }
            ResizeMarkerKind::Superseded { newer_resize_id } => {
                self.superseded_by = Some(newer_resize_id);
            }
        }
    }

    fn finish(self, resize_id: u64) -> ResizeAudit {
        let native_to_present_ns = self.presented.and_then(|(_, presented_ns)| {
            self.native
                .and_then(|(_, native_ns)| presented_ns.checked_sub(native_ns))
        });
        let outcome = self.outcome();
        ResizeAudit {
            resize_id,
            outcome,
            native_to_present_ns,
        }
    }

    fn outcome(self) -> ResizeOutcome {
        if let Some(newer_resize_id) = self.superseded_by {
            return ResizeOutcome::Superseded { newer_resize_id };
        }
        let Some((native, _)) = self.native else {
            return incomplete(ResizeStage::NativeClient);
        };
        let Some(scale) = self.scale else {
            return incomplete(ResizeStage::DpiScale);
        };
        let Some(drawable) = self.drawable else {
            return incomplete(ResizeStage::DrawableConfigured);
        };
        if drawable != native {
            return stale_physical(ResizeBoundary::Drawable, native, drawable);
        }
        let expected_dip = DipSizeMilli::from_physical(native, scale);
        let Some(viewport) = self.viewport else {
            return incomplete(ResizeStage::RuneViewport);
        };
        if viewport != expected_dip {
            return stale_dip(ResizeBoundary::RuneViewport, expected_dip, viewport);
        }
        let Some(root) = self.root else {
            return incomplete(ResizeStage::LayoutRoot);
        };
        if root != expected_dip {
            return stale_dip(ResizeBoundary::LayoutRoot, expected_dip, root);
        }
        if !self.render_started {
            return incomplete(ResizeStage::RenderStarted);
        }
        if !self.render_finished {
            return incomplete(ResizeStage::RenderFinished);
        }
        let Some((presented, _)) = self.presented else {
            return incomplete(ResizeStage::PresentCompleted);
        };
        if presented != native {
            return stale_physical(ResizeBoundary::PresentedFrame, native, presented);
        }
        ResizeOutcome::Matched
    }
}

const fn incomplete(missing: ResizeStage) -> ResizeOutcome {
    ResizeOutcome::Incomplete { missing }
}

const fn stale_physical(
    boundary: ResizeBoundary,
    expected: PhysicalSize,
    actual: PhysicalSize,
) -> ResizeOutcome {
    ResizeOutcome::Stale {
        boundary,
        expected: ResizeExtent::PhysicalPixels { size: expected },
        actual: ResizeExtent::PhysicalPixels { size: actual },
    }
}

const fn stale_dip(
    boundary: ResizeBoundary,
    expected: DipSizeMilli,
    actual: DipSizeMilli,
) -> ResizeOutcome {
    ResizeOutcome::Stale {
        boundary,
        expected: ResizeExtent::DipMilli { size: expected },
        actual: ResizeExtent::DipMilli { size: actual },
    }
}
