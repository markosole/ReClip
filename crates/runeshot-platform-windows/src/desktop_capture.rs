//! Owned multi-display desktop acquisition.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::time::{Duration, Instant};

use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect};

use crate::{
    CapturedImage, DisplayColorMode, DisplayInfo, DisplayRotation, StillCaptureError,
    WindowsInventorySnapshot, WindowsStillCapture,
};

/// One display image and the frozen inventory metadata needed for composition.
#[derive(Clone, Debug, PartialEq)]
pub struct FrozenDisplayCapture {
    pub id: DisplayId,
    pub device_name: String,
    pub bounds: PhysicalRect,
    pub work_area: Option<PhysicalRect>,
    pub scale_factor: f64,
    pub is_primary: bool,
    pub rotation: DisplayRotation,
    pub color_mode: DisplayColorMode,
    pub image: CapturedImage,
}

impl FrozenDisplayCapture {
    /// Physical-pixel offset of this display within the snapshot's virtual bounds.
    pub fn composition_offset(&self, virtual_bounds: PhysicalRect) -> Option<(u32, u32)> {
        let x = i64::from(self.bounds.x()) - i64::from(virtual_bounds.x());
        let y = i64::from(self.bounds.y()) - i64::from(virtual_bounds.y());
        Some((u32::try_from(x).ok()?, u32::try_from(y).ok()?))
    }
}

/// A handle-free desktop capture tied to one inventory generation.
///
/// All monitor captures begin on parallel workers to minimize cross-monitor
/// skew. WGC does not offer a multi-monitor atomic frame primitive, so
/// `acquisition_span` is an upper bound on observable acquisition skew rather
/// than a claim that the pixels came from one hardware timestamp.
#[derive(Clone, Debug, PartialEq)]
pub struct FrozenDesktopSnapshot {
    generation: u64,
    virtual_bounds: PhysicalRect,
    acquisition_span: Duration,
    displays: Vec<FrozenDisplayCapture>,
}

impl FrozenDesktopSnapshot {
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn virtual_bounds(&self) -> PhysicalRect {
        self.virtual_bounds
    }

    pub const fn acquisition_span(&self) -> Duration {
        self.acquisition_span
    }

    pub fn displays(&self) -> &[FrozenDisplayCapture] {
        &self.displays
    }

    pub fn into_displays(self) -> Vec<FrozenDisplayCapture> {
        self.displays
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DesktopCaptureErrorKind {
    EmptyInventory,
    InvalidBounds,
    DisplayCapture,
    WorkerFailure,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DesktopCaptureError {
    kind: DesktopCaptureErrorKind,
    display_id: Option<DisplayId>,
    operation: &'static str,
    message: String,
    source: Option<StillCaptureError>,
}

impl DesktopCaptureError {
    fn new(
        kind: DesktopCaptureErrorKind,
        display_id: Option<DisplayId>,
        operation: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            display_id,
            operation,
            message: message.into(),
            source: None,
        }
    }

    fn display_capture(display_id: DisplayId, source: StillCaptureError) -> Self {
        Self {
            kind: DesktopCaptureErrorKind::DisplayCapture,
            display_id: Some(display_id),
            operation: "capture display for desktop snapshot",
            message: source.to_string(),
            source: Some(source),
        }
    }

    pub const fn kind(&self) -> DesktopCaptureErrorKind {
        self.kind
    }

    pub const fn display_id(&self) -> Option<DisplayId> {
        self.display_id
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for DesktopCaptureError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        if let Some(display_id) = self.display_id {
            write!(
                formatter,
                "{} failed for display {}: {}",
                self.operation,
                display_id.get(),
                self.message
            )
        } else {
            write!(formatter, "{} failed: {}", self.operation, self.message)
        }
    }
}

impl Error for DesktopCaptureError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

impl WindowsStillCapture {
    /// Captures every display in one inventory generation into owned images.
    pub fn capture_desktop(
        &self,
        snapshot: &WindowsInventorySnapshot,
    ) -> Result<FrozenDesktopSnapshot, DesktopCaptureError> {
        let displays = &snapshot.inventory().displays;
        let virtual_bounds = union_bounds(displays)?;
        let started = Instant::now();
        let results = std::thread::scope(|scope| {
            displays
                .iter()
                .map(|display| {
                    let target = CaptureTarget::Display(display.id);
                    (
                        display,
                        scope.spawn(move || self.capture(snapshot, &target)),
                    )
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|(display, worker)| {
                    worker
                        .join()
                        .map_err(|_| {
                            DesktopCaptureError::new(
                                DesktopCaptureErrorKind::WorkerFailure,
                                Some(display.id),
                                "join display capture worker",
                                "display capture worker panicked",
                            )
                        })?
                        .map(|image| frozen_display(display, image))
                        .map_err(|error| DesktopCaptureError::display_capture(display.id, error))
                })
                .collect::<Result<Vec<_>, _>>()
        })?;

        Ok(FrozenDesktopSnapshot {
            generation: snapshot.inventory().generation,
            virtual_bounds,
            acquisition_span: started.elapsed(),
            displays: results,
        })
    }
}

fn frozen_display(display: &DisplayInfo, image: CapturedImage) -> FrozenDisplayCapture {
    FrozenDisplayCapture {
        id: display.id,
        device_name: display.device_name.clone(),
        bounds: display.bounds,
        work_area: display.work_area,
        scale_factor: display.scale_factor,
        is_primary: display.is_primary,
        rotation: display.rotation,
        color_mode: display.color_mode,
        image,
    }
}

fn union_bounds(displays: &[DisplayInfo]) -> Result<PhysicalRect, DesktopCaptureError> {
    let Some(first) = displays.first() else {
        return Err(DesktopCaptureError::new(
            DesktopCaptureErrorKind::EmptyInventory,
            None,
            "calculate virtual desktop bounds",
            "inventory contains no displays",
        ));
    };
    let mut left = i64::from(first.bounds.x());
    let mut top = i64::from(first.bounds.y());
    let mut right = left + i64::from(first.bounds.size().width());
    let mut bottom = top + i64::from(first.bounds.size().height());
    for display in &displays[1..] {
        let x = i64::from(display.bounds.x());
        let y = i64::from(display.bounds.y());
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + i64::from(display.bounds.size().width()));
        bottom = bottom.max(y + i64::from(display.bounds.size().height()));
    }
    let x = i32::try_from(left).map_err(|_| invalid_bounds("left edge exceeds i32"))?;
    let y = i32::try_from(top).map_err(|_| invalid_bounds("top edge exceeds i32"))?;
    let width = u32::try_from(right - left)
        .map_err(|_| invalid_bounds("virtual desktop width exceeds u32"))?;
    let height = u32::try_from(bottom - top)
        .map_err(|_| invalid_bounds("virtual desktop height exceeds u32"))?;
    PhysicalRect::new(x, y, width, height)
        .ok_or_else(|| invalid_bounds("virtual desktop bounds are empty"))
}

fn invalid_bounds(message: impl Into<String>) -> DesktopCaptureError {
    DesktopCaptureError::new(
        DesktopCaptureErrorKind::InvalidBounds,
        None,
        "calculate virtual desktop bounds",
        message,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DisplayColorMode, DisplayRotation};
    #[cfg(windows)]
    use crate::{WindowsCaptureCapabilities, WindowsInventoryProvider};

    fn display(id: u64, x: i32, y: i32, width: u32, height: u32) -> DisplayInfo {
        DisplayInfo {
            id: DisplayId::new(id),
            device_name: format!(r"\\.\DISPLAY{id}"),
            bounds: PhysicalRect::new(x, y, width, height).expect("valid bounds"),
            work_area: None,
            scale_factor: 1.0,
            is_primary: id == 1,
            rotation: DisplayRotation::Landscape,
            color_mode: DisplayColorMode::Unknown,
        }
    }

    #[test]
    fn virtual_bounds_preserve_negative_desktop_coordinates() {
        let displays = [
            display(1, 0, 0, 1920, 1080),
            display(2, -1280, -200, 1280, 1024),
            display(3, 1920, 100, 1600, 900),
        ];
        let bounds = union_bounds(&displays).expect("valid union");
        assert_eq!(bounds.x(), -1280);
        assert_eq!(bounds.y(), -200);
        assert_eq!(bounds.size().width(), 4800);
        assert_eq!(bounds.size().height(), 1280);
    }

    #[test]
    fn empty_inventory_is_typed() {
        let error = union_bounds(&[]).unwrap_err();
        assert_eq!(error.kind(), DesktopCaptureErrorKind::EmptyInventory);
    }

    #[cfg(windows)]
    #[test]
    fn guarded_live_multi_display_capture() {
        if std::env::var_os("RUNESHOT_LIVE_WGC_TEST").as_deref() != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        let capabilities = WindowsCaptureCapabilities::probe().expect("probe should complete");
        if !capabilities.graphics_capture.is_supported()
            || !capabilities.desktop_capture_interop.is_supported()
            || !capabilities.free_threaded_frame_pool.is_supported()
        {
            return;
        }
        let snapshot = WindowsInventoryProvider::new()
            .snapshot()
            .expect("inventory should complete");
        assert!(
            !snapshot.inventory().displays.is_empty(),
            "a supported live desktop must enumerate at least one display"
        );
        let desktop = WindowsStillCapture::default()
            .capture_desktop(&snapshot)
            .expect("supported live desktop capture must acquire every display");
        assert_eq!(
            desktop.displays().len(),
            snapshot.inventory().displays.len()
        );
        for display in desktop.displays() {
            assert!(
                display
                    .composition_offset(desktop.virtual_bounds())
                    .is_some()
            );
            assert_ne!(display.image.bytes(), &[] as &[u8]);
        }
    }
}
