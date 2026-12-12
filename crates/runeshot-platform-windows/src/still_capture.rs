//! Owned one-shot Windows Graphics Capture results.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect, PixelFormat, PixelSize};

use crate::WindowsInventorySnapshot;

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "still_capture_windows.rs"]
pub(crate) mod native;

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "still_capture_desktop.rs"]
mod desktop_pixels;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

/// Copies a cursor-free rectangle of visible desktop pixels inside a snapshot display.
pub fn capture_desktop_rect(
    snapshot: &WindowsInventorySnapshot,
    display: DisplayId,
    rect: PhysicalRect,
) -> Result<CapturedImage, StillCaptureError> {
    #[cfg(windows)]
    return desktop_pixels::capture(snapshot, display, rect);
    #[cfg(not(windows))]
    {
        let _ = (snapshot, display, rect);
        Err(StillCaptureError::new(
            StillCaptureErrorKind::Unsupported,
            "copy desktop pixels",
            "desktop pixel copying is only available on Windows",
        ))
    }
}

/// Waits for Windows to finish composing the desktop after the selector has hidden.
pub fn flush_desktop_composition() -> Result<(), StillCaptureError> {
    #[cfg(windows)]
    return desktop_pixels::flush_composition();
    #[cfg(not(windows))]
    Ok(())
}

/// A CPU-owned, tightly packed still image.
///
/// Pixels are top-to-bottom BGRA8 with no row padding. Protected or excluded
/// content may be represented by Windows as black pixels; WGC exposes no
/// reliable signal that distinguishes those pixels from legitimate content.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedImage {
    size: PixelSize,
    pixel_format: PixelFormat,
    row_stride: u32,
    bytes: Vec<u8>,
}

impl CapturedImage {
    pub const fn size(&self) -> PixelSize {
        self.size
    }

    pub const fn pixel_format(&self) -> PixelFormat {
        self.pixel_format
    }

    pub const fn row_stride(&self) -> u32 {
        self.row_stride
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn bgra8(size: PixelSize, row_stride: u32, bytes: Vec<u8>) -> Self {
        Self {
            size,
            pixel_format: PixelFormat::Bgra8Unorm,
            row_stride,
            bytes,
        }
    }
}

/// Stable failure categories without leaking Win32, COM, or D3D types.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StillCaptureErrorKind {
    Unsupported,
    InvalidRequest,
    TargetNotFound,
    TargetClosed,
    PermissionDenied,
    TimedOut,
    DeviceLost,
    InvalidFrame,
    PlatformFailure,
    WorkerFailure,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StillCaptureError {
    kind: StillCaptureErrorKind,
    operation: &'static str,
    message: String,
}

impl StillCaptureError {
    fn new(
        kind: StillCaptureErrorKind,
        operation: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            operation,
            message: message.into(),
        }
    }

    pub const fn kind(&self) -> StillCaptureErrorKind {
        self.kind
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for StillCaptureError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} failed: {}", self.operation, self.message)
    }
}

impl Error for StillCaptureError {}

/// A synchronous still-capture facade with a bounded valid-frame wait.
///
/// Each call owns a dedicated MTA worker. The worker tears down its WGC frame
/// pool, capture session, event handlers, D3D resources, and apartment before
/// the method returns. The configured timeout bounds waiting for a valid frame;
/// it is not a hard deadline for pathological blocking Windows or D3D calls,
/// because the caller joins the worker to preserve deterministic teardown. The
/// caller never owns an apartment-affine object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowsStillCapture {
    timeout: Duration,
    cursor_visible: bool,
}

impl Default for WindowsStillCapture {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            cursor_visible: true,
        }
    }
}

impl WindowsStillCapture {
    pub fn new(timeout: Duration) -> Result<Self, StillCaptureError> {
        if timeout.is_zero() {
            return Err(StillCaptureError::new(
                StillCaptureErrorKind::InvalidRequest,
                "configure still capture",
                "timeout must be greater than zero",
            ));
        }

        Ok(Self {
            timeout,
            ..Self::default()
        })
    }

    pub const fn timeout(self) -> Duration {
        self.timeout
    }

    pub const fn cursor_visible(self) -> bool {
        self.cursor_visible
    }

    #[must_use]
    pub const fn with_cursor_visible(mut self, visible: bool) -> Self {
        self.cursor_visible = visible;
        self
    }

    /// Captures the first valid frame for a target resolved in `snapshot`.
    ///
    /// Region composition is deliberately not part of this WGC primitive;
    /// callers can capture constituent displays and crop/compose separately.
    pub fn capture(
        &self,
        snapshot: &WindowsInventorySnapshot,
        target: &CaptureTarget,
    ) -> Result<CapturedImage, StillCaptureError> {
        #[cfg(windows)]
        {
            let native_target = NativeCaptureTarget::resolve(snapshot, target)?;
            let timeout = self.timeout;
            let cursor_visible = self.cursor_visible;
            std::thread::Builder::new()
                .name("runeshot-wgc-still".to_owned())
                .spawn(move || native::capture(native_target, timeout, cursor_visible))
                .map_err(|error| {
                    StillCaptureError::new(
                        StillCaptureErrorKind::WorkerFailure,
                        "spawn WGC worker",
                        error.to_string(),
                    )
                })?
                .join()
                .map_err(|_| {
                    StillCaptureError::new(
                        StillCaptureErrorKind::WorkerFailure,
                        "join WGC worker",
                        "capture worker panicked",
                    )
                })?
        }

        #[cfg(not(windows))]
        {
            let _ = (snapshot, target);
            Err(StillCaptureError::new(
                StillCaptureErrorKind::Unsupported,
                "capture still image",
                "Windows Graphics Capture is only available on Windows",
            ))
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Debug)]
pub(crate) enum NativeCaptureTarget {
    Display {
        raw: isize,
        device_name: String,
        bounds: PhysicalRect,
    },
    Window {
        raw: isize,
        process_id: u32,
        thread_id: u32,
    },
}

#[cfg(windows)]
impl NativeCaptureTarget {
    pub(crate) fn resolve(
        snapshot: &WindowsInventorySnapshot,
        target: &CaptureTarget,
    ) -> Result<Self, StillCaptureError> {
        match target {
            CaptureTarget::Display(id) => snapshot
                .display_identity(*id)
                .map(|identity| Self::Display {
                    raw: identity.raw,
                    device_name: identity.device_name,
                    bounds: identity.bounds,
                })
                .ok_or_else(|| {
                    StillCaptureError::new(
                        StillCaptureErrorKind::TargetNotFound,
                        "resolve display target",
                        "display ID does not belong to this inventory snapshot",
                    )
                }),
            CaptureTarget::Window(id) => snapshot
                .window_handle(*id)
                .map(|identity| Self::Window {
                    raw: identity.raw,
                    process_id: identity.process_id,
                    thread_id: identity.thread_id,
                })
                .ok_or_else(|| {
                    StillCaptureError::new(
                        StillCaptureErrorKind::TargetNotFound,
                        "resolve window target",
                        "window ID does not belong to this inventory snapshot",
                    )
                }),
            CaptureTarget::Region(_) => Err(StillCaptureError::new(
                StillCaptureErrorKind::Unsupported,
                "resolve region target",
                "one-shot WGC accepts display and window targets, not composed regions",
            )),
            _ => Err(StillCaptureError::new(
                StillCaptureErrorKind::Unsupported,
                "resolve capture target",
                "capture target type is not supported by this backend",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct BgraLayout {
    row_bytes: usize,
    total_bytes: usize,
}

fn validate_bgra_layout(
    size: PixelSize,
    source_row_pitch: u32,
) -> Result<BgraLayout, StillCaptureError> {
    let row_bytes = usize::try_from(size.width())
        .ok()
        .and_then(|width| width.checked_mul(4))
        .ok_or_else(|| invalid_frame("BGRA row byte count overflows address space"))?;
    let source_row_pitch = usize::try_from(source_row_pitch)
        .map_err(|_| invalid_frame("source row pitch does not fit address space"))?;
    if source_row_pitch < row_bytes {
        return Err(invalid_frame(
            "source row pitch is shorter than one BGRA row",
        ));
    }
    let height = usize::try_from(size.height())
        .map_err(|_| invalid_frame("frame height does not fit address space"))?;
    let total_bytes = row_bytes
        .checked_mul(height)
        .ok_or_else(|| invalid_frame("BGRA frame byte count overflows address space"))?;
    let source_span = source_row_pitch
        .checked_mul(height)
        .ok_or_else(|| invalid_frame("mapped source span overflows address space"))?;
    let maximum_slice_length = usize::try_from(isize::MAX)
        .map_err(|_| invalid_frame("platform pointer range is invalid"))?;
    if row_bytes > maximum_slice_length
        || total_bytes > maximum_slice_length
        || source_span > maximum_slice_length
    {
        return Err(invalid_frame(
            "frame dimensions exceed Rust's maximum addressable slice",
        ));
    }

    Ok(BgraLayout {
        row_bytes,
        total_bytes,
    })
}

fn invalid_frame(message: impl Into<String>) -> StillCaptureError {
    StillCaptureError::new(
        StillCaptureErrorKind::InvalidFrame,
        "validate captured frame",
        message,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_configuration_bounds_the_valid_frame_wait() {
        let capture = WindowsStillCapture::default();
        assert_eq!(capture.timeout(), Duration::from_secs(2));
        assert!(capture.cursor_visible());
    }

    #[test]
    fn zero_timeout_is_rejected() {
        let error = WindowsStillCapture::new(Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), StillCaptureErrorKind::InvalidRequest);
    }

    #[test]
    fn bgra_layout_accepts_padding_but_packs_tightly() {
        let size = PixelSize::new(3, 2).expect("valid size");
        let layout = validate_bgra_layout(size, 16).expect("valid padded layout");
        assert_eq!(layout.row_bytes, 12);
        assert_eq!(layout.total_bytes, 24);
    }

    #[test]
    fn bgra_layout_rejects_short_pitch() {
        let size = PixelSize::new(3, 2).expect("valid size");
        let error = validate_bgra_layout(size, 11).unwrap_err();
        assert_eq!(error.kind(), StillCaptureErrorKind::InvalidFrame);
    }

    #[cfg(windows)]
    #[test]
    fn guarded_live_primary_monitor_capture() {
        if std::env::var_os("RUNESHOT_LIVE_WGC_TEST").as_deref() != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }

        let capabilities =
            crate::WindowsCaptureCapabilities::probe().expect("probe should complete");
        if !capabilities.graphics_capture.is_supported()
            || !capabilities.desktop_capture_interop.is_supported()
            || !capabilities.free_threaded_frame_pool.is_supported()
        {
            return;
        }

        let snapshot = crate::WindowsInventoryProvider::new()
            .snapshot()
            .expect("desktop enumeration should complete");
        let display = snapshot
            .inventory()
            .displays
            .iter()
            .find(|display| display.is_primary)
            .or_else(|| snapshot.inventory().displays.first())
            .expect("a supported interactive Windows desktop must expose a monitor");

        let capture = WindowsStillCapture::new(Duration::from_secs(5)).expect("valid timeout");
        match capture.capture(&snapshot, &CaptureTarget::Display(display.id)) {
            Ok(image) => {
                assert_ne!(image.bytes(), &[] as &[u8]);
                assert_eq!(image.pixel_format(), PixelFormat::Bgra8Unorm);
                let expected_bytes = usize::try_from(image.row_stride())
                    .expect("stride should fit")
                    .checked_mul(usize::try_from(image.size().height()).expect("height should fit"))
                    .expect("image length should fit");
                assert_eq!(image.bytes().len(), expected_bytes);
            }
            Err(error) if error.kind() == StillCaptureErrorKind::Unsupported => {}
            Err(error) => panic!("live WGC smoke test failed: {error}"),
        }
    }
}
