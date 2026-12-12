//! A one-shot copy of visible desktop pixels into a top-down BGRA bitmap.

use std::ffi::c_void;
use std::mem::size_of;

use runeshot_capture::{DisplayId, PhysicalRect};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HMONITOR, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::core::Error as WindowsError;

use super::{
    CapturedImage, StillCaptureError, StillCaptureErrorKind, invalid_frame,
    native::validate_monitor_identity, validate_bgra_layout,
};
use crate::WindowsInventorySnapshot;

pub(super) fn flush_composition() -> Result<(), StillCaptureError> {
    // SAFETY: DwmFlush takes no handles or pointers.
    unsafe { DwmFlush() }.map_err(|error| platform_error("wait for desktop composition", &error))
}

pub(super) fn capture(
    snapshot: &WindowsInventorySnapshot,
    display: DisplayId,
    rect: PhysicalRect,
) -> Result<CapturedImage, StillCaptureError> {
    let identity = snapshot.display_identity(display).ok_or_else(|| {
        StillCaptureError::new(
            StillCaptureErrorKind::TargetNotFound,
            "resolve display target",
            "display ID does not belong to this inventory snapshot",
        )
    })?;
    if !contains(identity.bounds, rect) {
        return Err(StillCaptureError::new(
            StillCaptureErrorKind::InvalidRequest,
            "copy desktop pixels",
            "the requested rectangle must be inside the selected display",
        ));
    }
    let _dpi = PhysicalPixels::enter()?;
    validate_monitor_identity(
        HMONITOR(identity.raw as *mut c_void),
        &identity.device_name,
        identity.bounds,
    )?;
    copy_pixels(rect)
}

fn contains(display: PhysicalRect, rect: PhysicalRect) -> bool {
    rect.x() >= display.x()
        && rect.y() >= display.y()
        && i64::from(rect.x()) + i64::from(rect.size().width())
            <= i64::from(display.x()) + i64::from(display.size().width())
        && i64::from(rect.y()) + i64::from(rect.size().height())
            <= i64::from(display.y()) + i64::from(display.size().height())
}

fn copy_pixels(rect: PhysicalRect) -> Result<CapturedImage, StillCaptureError> {
    let size = rect.size();
    let width = i32::try_from(size.width())
        .map_err(|_| invalid_frame("display width exceeds GDI range"))?;
    let height = i32::try_from(size.height())
        .map_err(|_| invalid_frame("display height exceeds GDI range"))?;
    let pitch = size
        .width()
        .checked_mul(4)
        .ok_or_else(|| invalid_frame("desktop row size overflow"))?;
    let layout = validate_bgra_layout(size, pitch)?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).expect("fixed header fits u32"),
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a null HWND requests the desktop DC for the current thread.
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err(platform_error(
            "open desktop device context",
            &WindowsError::from_thread(),
        ));
    }
    let screen = ScreenDc(screen);
    let mut bits = std::ptr::null_mut();
    // SAFETY: the header describes a 32-bit top-down DIB and `bits` is a valid out pointer.
    let bitmap = unsafe {
        CreateDIBSection(
            Some(screen.0),
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        )
    }
    .map(Bitmap)
    .map_err(|error| platform_error("create screenshot bitmap", &error))?;
    if bits.is_null() {
        return Err(invalid_frame(
            "GDI returned a screenshot bitmap without pixel storage",
        ));
    }
    // SAFETY: the screen DC is live for the call. The memory DC drops before its selected bitmap.
    let memory = unsafe { CreateCompatibleDC(Some(screen.0)) };
    if memory.is_invalid() {
        return Err(platform_error(
            "create screenshot device context",
            &WindowsError::from_thread(),
        ));
    }
    let memory = MemoryDc(memory);
    // SAFETY: both handles are owned by this thread. The DIB matches the copy dimensions.
    let selection = unsafe { SelectObject(memory.0, bitmap.0.into()) };
    if selection.is_invalid() {
        return Err(platform_error(
            "select screenshot bitmap",
            &WindowsError::from_thread(),
        ));
    }
    // SAFETY: both DCs are live, and the destination spans exactly the allocated bitmap.
    unsafe {
        BitBlt(
            memory.0,
            0,
            0,
            width,
            height,
            Some(screen.0),
            rect.x(),
            rect.y(),
            SRCCOPY | CAPTUREBLT,
        )
    }
    .map_err(|error| platform_error("copy desktop pixels", &error))?;
    // SAFETY: flush queued GDI work on this thread before reading the DIB bits.
    if !unsafe { GdiFlush() }.as_bool() {
        return Err(platform_error(
            "flush screenshot bitmap",
            &WindowsError::from_thread(),
        ));
    }
    // SAFETY: GDI owns and has filled this validated byte range. The DIB is still alive.
    let pixels = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), layout.total_bytes) };
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(pixels.len())
        .map_err(|error| invalid_frame(error.to_string()))?;
    bytes.extend_from_slice(pixels);
    // BI_RGB defines only the RGB channels of the desktop copy.
    for alpha in bytes.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    Ok(CapturedImage::bgra8(size, pitch, bytes))
}

fn platform_error(operation: &'static str, error: &WindowsError) -> StillCaptureError {
    StillCaptureError::new(
        StillCaptureErrorKind::PlatformFailure,
        operation,
        error.to_string(),
    )
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: this thread obtained the live desktop DC with GetDC(None).
        unsafe { ReleaseDC(None, self.0) };
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: this DC came from CreateCompatibleDC and drops before its bitmap.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: the bitmap is owned and the selecting DC has already been deleted.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    fn enter() -> Result<Self, StillCaptureError> {
        // SAFETY: this changes only the calling thread to the documented per-monitor context.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // The valid DPI-unaware context is -1. This API signals failure with NULL.
        if previous.0.is_null() {
            return Err(platform_error(
                "use physical pixels for screenshot",
                &WindowsError::from_thread(),
            ));
        }
        Ok(Self(previous))
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        // SAFETY: this restores the context obtained on this thread by enter().
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}
