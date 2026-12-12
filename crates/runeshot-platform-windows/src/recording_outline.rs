//! Capture-excluded, input-transparent perimeter. The four GDI backing surfaces are only as
//! wide as the dots, so even a full-display recording adds no full-frame surface.

use std::sync::OnceLock;

use runeshot_capture::{CaptureTarget, PhysicalRect};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetStockObject,
    HBRUSH, PAINTSTRUCT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, GetWindowDisplayAffinity, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST,
    IsIconic, IsWindowVisible, LWA_COLORKEY, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_PAINT, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Error, PCWSTR, Result as WinResult, w};

use crate::WindowsInventorySnapshot;
use crate::inventory::WindowNativeIdentity;

const CLASS: PCWSTR = w!("RuneShot.RecordingOutline");
const DOT: i32 = 2;
const STEP: usize = 6;
const RED: COLORREF = COLORREF(0x0045_45ef);

/// A broker-thread-owned recording outline. Each strip requests capture exclusion before it can
/// become visible. If any strip fails, the entire outline is discarded.
#[derive(Debug)]
pub struct WindowsRecordingOutline {
    strips: [Strip; 4],
    bounds: Option<PhysicalRect>,
    window: Option<WindowNativeIdentity>,
}

impl WindowsRecordingOutline {
    pub fn show(
        snapshot: &WindowsInventorySnapshot,
        target: &CaptureTarget,
        bounds: PhysicalRect,
    ) -> Result<Self, String> {
        let instance = register_class().map_err(|error| error.to_string())?;
        let window = match target {
            CaptureTarget::Window(id) => snapshot.window_handle(*id),
            _ => None,
        };
        let mut outline = Self {
            strips: [
                Strip::new(instance).map_err(|error| error.to_string())?,
                Strip::new(instance).map_err(|error| error.to_string())?,
                Strip::new(instance).map_err(|error| error.to_string())?,
                Strip::new(instance).map_err(|error| error.to_string())?,
            ],
            bounds: None,
            window,
        };
        let bounds = window.map_or(Some(bounds), window_bounds);
        outline
            .set_bounds(bounds)
            .map_err(|error| error.to_string())?;
        Ok(outline)
    }

    /// Moves with a captured window. A stationary target has no repaint or allocation work.
    pub fn refresh(&mut self) -> Result<(), String> {
        if let Some(window) = self.window {
            self.set_bounds(window_bounds(window))
                .map_err(|error| error.to_string())?;
        }
        for strip in &self.strips {
            strip.dispatch_pending();
        }
        Ok(())
    }

    fn set_bounds(&mut self, bounds: Option<PhysicalRect>) -> WinResult<()> {
        if self.bounds == bounds {
            return Ok(());
        }
        if let Some(rects) = bounds.and_then(perimeter) {
            for (strip, rect) in self.strips.iter().zip(rects) {
                strip.show(rect)?;
            }
        } else {
            for strip in &self.strips {
                // SAFETY: Every strip is a live window owned by the current thread.
                let _ = unsafe { ShowWindow(strip.0, SW_HIDE) };
            }
        }
        self.bounds = bounds;
        Ok(())
    }
}

fn perimeter(bounds: PhysicalRect) -> Option<[[i32; 4]; 4]> {
    let x = bounds.x();
    let y = bounds.y();
    let width = i32::try_from(bounds.size().width()).ok()?;
    let height = i32::try_from(bounds.size().height()).ok()?;
    let middle = height - DOT * 2;
    if width <= DOT * 2 || middle <= 0 {
        return None;
    }
    Some([
        [x, y, width, DOT],
        [x, y.checked_add(height - DOT)?, width, DOT],
        [x, y.checked_add(DOT)?, DOT, middle],
        [
            x.checked_add(width - DOT)?,
            y.checked_add(DOT)?,
            DOT,
            middle,
        ],
    ])
}

fn register_class() -> WinResult<HINSTANCE> {
    static REGISTRATION: OnceLock<WinResult<()>> = OnceLock::new();
    // SAFETY: A null module name requests the current executable module. The class is registered
    // once per process and its callback needs no per-window data.
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
    REGISTRATION
        .get_or_init(|| {
            let class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(strip_proc),
                hInstance: instance,
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            };
            // SAFETY: The class name is static and class lives through the call.
            if unsafe { RegisterClassW(&raw const class) } == 0 {
                Err(Error::from_thread())
            } else {
                Ok(())
            }
        })
        .clone()?;
    Ok(instance)
}

#[derive(Debug)]
struct Strip(HWND);

impl Strip {
    fn new(instance: HINSTANCE) -> WinResult<Self> {
        // SAFETY: This creates a hidden top-level window on the broker's thread. Its callback
        // receives OS-owned HWNDs and takes no pointer through lpParam.
        unsafe {
            let strip = Self(CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                CLASS,
                w!("RuneShot recording outline"),
                WS_POPUP,
                0,
                0,
                DOT,
                DOT,
                None,
                None,
                Some(instance),
                None,
            )?);
            SetLayeredWindowAttributes(strip.0, COLORREF(0), 0, LWA_COLORKEY)?;
            SetWindowDisplayAffinity(strip.0, WDA_EXCLUDEFROMCAPTURE)?;
            let mut affinity = 0;
            GetWindowDisplayAffinity(strip.0, &raw mut affinity)?;
            if affinity != WDA_EXCLUDEFROMCAPTURE.0 {
                return Err(Error::new(
                    windows::Win32::Foundation::E_FAIL,
                    "Capture exclusion is unavailable",
                ));
            }
            Ok(strip)
        }
    }

    fn show(&self, [x, y, width, height]: [i32; 4]) -> WinResult<()> {
        // SAFETY: The HWND belongs to the current thread. Position and size are native pixels.
        unsafe {
            SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            let _ = UpdateWindow(self.0);
        }
        Ok(())
    }

    fn dispatch_pending(&self) {
        let mut message = MSG::default();
        // SAFETY: Read and dispatch only messages addressed to this thread-owned HWND.
        unsafe {
            while PeekMessageW(&raw mut message, Some(self.0), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&raw const message);
            }
        }
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        // SAFETY: Strip owns the HWND and is destroyed on the thread that created it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

fn window_bounds(window: WindowNativeIdentity) -> Option<PhysicalRect> {
    let hwnd = HWND(window.raw as *mut _);
    let mut process = 0;
    let mut rect = RECT::default();
    // SAFETY: The HWND is queried, never retained by any of these calls. Output values are local
    // and the saved process/thread identity is checked before using the result.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, Some(&raw mut process));
        if thread != window.thread_id
            || process != window.process_id
            || IsIconic(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
        {
            return None;
        }
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            u32::try_from(size_of::<RECT>()).expect("RECT fits in u32"),
        )
        .is_err()
        {
            GetWindowRect(hwnd, &raw mut rect).ok()?;
        }
    }
    PhysicalRect::new(
        rect.left,
        rect.top,
        u32::try_from(rect.right.checked_sub(rect.left)?).ok()?,
        u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?,
    )
}

extern "system" fn strip_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: Win32 supplies the parameters to this registered callback. Paint resources are
    // paired within this call and all rectangle pointers refer to local values.
    unsafe {
        if message != WM_PAINT {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &raw mut paint);
        let mut rect = RECT::default();
        if !dc.is_invalid() && GetClientRect(hwnd, &raw mut rect).is_ok() {
            FillRect(dc, &raw const rect, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            let red = CreateSolidBrush(RED);
            if !red.is_invalid() {
                let horizontal = rect.bottom == DOT;
                let length = if horizontal { rect.right } else { rect.bottom };
                for start in (0..length).step_by(STEP) {
                    let end = (start + DOT).min(length);
                    let dot = if horizontal {
                        RECT {
                            left: start,
                            right: end,
                            top: 0,
                            bottom: DOT,
                        }
                    } else {
                        RECT {
                            left: 0,
                            right: DOT,
                            top: start,
                            bottom: end,
                        }
                    };
                    FillRect(dc, &raw const dot, red);
                }
                let _ = DeleteObject(red.into());
            }
        }
        let _ = EndPaint(hwnd, &raw const paint);
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perimeter_stays_inside_negative_origin_regions_without_a_full_size_surface() {
        let bounds = PhysicalRect::new(-1920, -330, 1920, 1080).unwrap();
        let strips = perimeter(bounds).unwrap();
        assert_eq!(
            strips,
            [
                [-1920, -330, 1920, 2],
                [-1920, 748, 1920, 2],
                [-1920, -328, 2, 1076],
                [-2, -328, 2, 1076]
            ]
        );
        assert_eq!(
            strips.into_iter().map(|[_, _, w, h]| w * h).sum::<i32>(),
            11_984
        );
        assert!(perimeter(PhysicalRect::new(0, 0, 3, 3).unwrap()).is_none());
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop with DWM"]
    fn native_strips_request_verified_capture_exclusion() {
        let strip = Strip::new(register_class().unwrap()).unwrap();
        strip.show([50, 50, 320, DOT]).unwrap();
        strip.dispatch_pending();
        // SAFETY: The strip is still owned by the current test thread.
        assert!(unsafe { IsWindowVisible(strip.0) }.as_bool());
    }
}
