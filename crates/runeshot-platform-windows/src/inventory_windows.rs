//! Win32 enumeration implementation.
//!
//! # Unsafe boundary
//!
//! `EnumDisplayMonitors` and `EnumWindows` synchronously borrow stack-owned
//! callback contexts through `LPARAM`. The pointers are created immediately
//! before each call, never retained by `RuneShot`, and converted back only by the
//! matching callback on that call's thread. Every returned native rectangle is
//! copied into an owned platform-neutral value before the callback returns.

use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};

use runeshot_capture::PhysicalRect;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, DEVMODEW, DMDO_90, DMDO_180, DMDO_270, DMDO_DEFAULT, ENUM_CURRENT_SETTINGS,
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_EXSTYLE, GetClassNameW, GetClientRect, GetShellWindow,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, MONITORINFOF_PRIMARY, SM_CMONITORS,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

use super::{
    DisplayColorMode, DisplayDraft, DisplayRotation, NativeSnapshot, WindowDraft, WindowFlags,
    WindowKey, WindowState, WindowsInventoryError,
};

pub(super) fn enumerate(
    capture_candidates_only: bool,
) -> Result<NativeSnapshot, WindowsInventoryError> {
    let displays = enumerate_displays()?;
    let windows = enumerate_windows(capture_candidates_only)?;
    Ok(NativeSnapshot { displays, windows })
}

pub(super) fn has_multiple_displays() -> bool {
    // SAFETY: this is a read-only system metric with no pointer arguments.
    unsafe { GetSystemMetrics(SM_CMONITORS) > 1 }
}

/// Checks whether this process has a visible top-level window with the given title.
pub fn current_process_has_visible_window(title: &str) -> bool {
    let title = HSTRING::from(title);
    // SAFETY: Win32 returns a process ID and borrowed HWNDs. The title and output pointer
    // remain valid for each synchronous query.
    unsafe {
        let current_pid = GetCurrentProcessId();
        let mut previous = None;
        while let Ok(window) = FindWindowExW(None, previous, PCWSTR::null(), &title) {
            let mut pid = 0;
            if IsWindowVisible(window).as_bool() {
                GetWindowThreadProcessId(window, Some(&raw mut pid));
                if pid == current_pid {
                    return true;
                }
            }
            previous = Some(window);
        }
    }
    false
}

#[derive(Default)]
struct DisplayContext {
    displays: Vec<DisplayDraft>,
    callback_panicked: bool,
}

fn enumerate_displays() -> Result<Vec<DisplayDraft>, WindowsInventoryError> {
    let mut context = DisplayContext::default();
    let parameter = LPARAM((&raw mut context).cast::<c_void>() as isize);

    // SAFETY: the callback context is a unique stack allocation that remains
    // alive for this synchronous enumeration and is not retained by Win32.
    let completed =
        unsafe { EnumDisplayMonitors(None, None, Some(display_callback), parameter).as_bool() };
    if context.callback_panicked {
        return Err(WindowsInventoryError::new(
            "enumerate displays",
            "the monitor callback panicked",
        ));
    }
    if !completed {
        return Err(WindowsInventoryError::new(
            "enumerate displays",
            "EnumDisplayMonitors returned FALSE",
        ));
    }
    Ok(context.displays)
}

unsafe extern "system" fn display_callback(
    monitor: HMONITOR,
    _device_context: HDC,
    _bounds: *mut RECT,
    parameter: LPARAM,
) -> BOOL {
    // SAFETY: `enumerate_displays` passed this exact pointer for the duration
    // of the synchronous call, and Win32 invokes callbacks serially.
    let context = unsafe { &mut *(parameter.0 as *mut DisplayContext) };
    match catch_unwind(AssertUnwindSafe(|| collect_display(monitor))) {
        Ok(Some(display)) => {
            context.displays.push(display);
            BOOL(1)
        }
        Ok(None) => BOOL(1),
        Err(_) => {
            context.callback_panicked = true;
            BOOL(0)
        }
    }
}

fn collect_display(monitor: HMONITOR) -> Option<DisplayDraft> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).ok()?;
    // SAFETY: `MONITORINFOEXW` starts with `MONITORINFO` by Win32 contract,
    // and `cbSize` advertises the complete writable allocation.
    let got_info = unsafe {
        GetMonitorInfoW(
            monitor,
            (&raw mut info)
                .cast::<MONITORINFOEXW>()
                .cast::<MONITORINFO>(),
        )
        .as_bool()
    };
    if !got_info {
        return None;
    }

    let device_name = wide_string(&info.szDevice);
    let bounds = physical_rect(info.monitorInfo.rcMonitor)?;
    let work_area = physical_rect(info.monitorInfo.rcWork);
    let scale_factor = monitor_scale(monitor);
    let rotation = display_rotation(&info.szDevice);
    let key = if device_name.is_empty() {
        format!("monitor:{:x}", monitor.0 as isize)
    } else {
        device_name.to_uppercase()
    };

    Some(DisplayDraft {
        key,
        handle: monitor.0 as isize,
        device_name,
        bounds,
        work_area,
        scale_factor,
        is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        rotation,
        // Advanced-color state is a DXGI concern and is intentionally not
        // guessed from the desktop pixel format.
        color_mode: DisplayColorMode::Unknown,
    })
}

fn monitor_scale(monitor: HMONITOR) -> f64 {
    let mut dpi_x = 96_u32;
    let mut dpi_y = 96_u32;
    // SAFETY: both output pointers reference initialized writable `u32`s.
    let result =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    if result.is_err() || dpi_x == 0 || dpi_y == 0 {
        1.0
    } else {
        f64::from(dpi_x) / 96.0
    }
}

fn display_rotation(device_name: &[u16; 32]) -> DisplayRotation {
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).unwrap_or(u16::MAX),
        ..DEVMODEW::default()
    };
    // SAFETY: `device_name` is NUL-terminated by `GetMonitorInfoW`; `mode`
    // names its allocation size and remains writable for the call.
    let succeeded = unsafe {
        EnumDisplaySettingsW(
            PCWSTR(device_name.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &raw mut mode,
        )
        .as_bool()
    };
    if !succeeded {
        return DisplayRotation::Unknown;
    }

    // SAFETY: for display settings Win32 initializes the display-orientation
    // arm of the documented `DEVMODEW` union.
    let orientation = unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation };
    match orientation {
        value if value == DMDO_DEFAULT => DisplayRotation::Landscape,
        value if value == DMDO_90 => DisplayRotation::Portrait,
        value if value == DMDO_180 => DisplayRotation::LandscapeFlipped,
        value if value == DMDO_270 => DisplayRotation::PortraitFlipped,
        _ => DisplayRotation::Unknown,
    }
}

struct WindowContext {
    windows: Vec<WindowDraft>,
    own_process_id: u32,
    shell_window: isize,
    capture_candidates_only: bool,
    callback_panicked: bool,
}

fn enumerate_windows(
    capture_candidates_only: bool,
) -> Result<Vec<WindowDraft>, WindowsInventoryError> {
    // SAFETY: these calls return process-global scalar/handle values and do
    // not borrow caller memory.
    let own_process_id = unsafe { GetCurrentProcessId() };
    // SAFETY: `GetShellWindow` returns a borrowed identity; RuneShot never
    // closes, dereferences, or transfers ownership of it.
    let shell_window = unsafe { GetShellWindow() }.0 as isize;
    let mut context = WindowContext {
        windows: Vec::new(),
        own_process_id,
        shell_window,
        capture_candidates_only,
        callback_panicked: false,
    };
    let parameter = LPARAM((&raw mut context).cast::<c_void>() as isize);

    // SAFETY: the callback context remains uniquely alive for the synchronous
    // enumeration and is never retained by Win32.
    let result = unsafe { EnumWindows(Some(window_callback), parameter) };
    if context.callback_panicked {
        return Err(WindowsInventoryError::new(
            "enumerate windows",
            "the window callback panicked",
        ));
    }
    result.map_err(|error| WindowsInventoryError::new("enumerate windows", error.to_string()))?;
    Ok(context.windows)
}

unsafe extern "system" fn window_callback(window: HWND, parameter: LPARAM) -> BOOL {
    // SAFETY: `enumerate_windows` passed this exact pointer for the duration
    // of the synchronous call, and Win32 invokes callbacks serially.
    let context = unsafe { &mut *(parameter.0 as *mut WindowContext) };
    match catch_unwind(AssertUnwindSafe(|| collect_window(window, context))) {
        Ok(Some(window)) => {
            context.windows.push(window);
            BOOL(1)
        }
        Ok(None) => BOOL(1),
        Err(_) => {
            context.callback_panicked = true;
            BOOL(0)
        }
    }
}

fn collect_window(window: HWND, context: &WindowContext) -> Option<WindowDraft> {
    let mut process_id = 0_u32;
    // SAFETY: the optional output points to one writable `u32`; the returned
    // thread ID and borrowed HWND are copied as scalar identities only.
    let thread_id = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process_id)) };
    if thread_id == 0 || process_id == 0 {
        return None;
    }

    // SAFETY: the following query functions neither take ownership of the
    // borrowed HWND nor write through caller memory.
    let is_visible = unsafe { IsWindowVisible(window).as_bool() };
    // SAFETY: a zero style is a valid result; only the tool-window bit is read.
    let extended_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
    let tool_window_bit = isize::try_from(WS_EX_TOOLWINDOW.0).unwrap_or_default();
    let flags = WindowFlags::default()
        .with_visible(is_visible)
        .with_tool_window(extended_style & tool_window_bit != 0)
        .with_shell_window(window.0 as isize == context.shell_window)
        .with_own_process(process_id == context.own_process_id);
    // SAFETY: see the visibility query above.
    let is_minimized = unsafe { IsIconic(window).as_bool() };
    if context.capture_candidates_only && (!flags.is_capture_candidate() || is_minimized) {
        return None;
    }
    let title = window_title(window);
    if context.capture_candidates_only && title.trim().is_empty() {
        return None;
    }
    let is_cloaked = window_is_cloaked(window);
    if context.capture_candidates_only && is_cloaked {
        return None;
    }
    let state = if is_cloaked {
        WindowState::Cloaked
    } else if is_minimized {
        WindowState::Minimized
    } else {
        WindowState::Normal
    };

    Some(WindowDraft {
        key: WindowKey {
            raw: window.0 as isize,
            process_id,
        },
        thread_id,
        title,
        class_name: window_class(window),
        bounds: window_bounds(window)?,
        client_bounds: client_bounds(window),
        state,
        flags,
    })
}

fn window_bounds(window: HWND) -> Option<PhysicalRect> {
    let mut bounds = RECT::default();
    // SAFETY: the output points to one writable `RECT` and its size is exact.
    let extended = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut bounds).cast::<c_void>(),
            u32::try_from(size_of::<RECT>()).ok()?,
        )
    };
    if extended.is_ok()
        && let Some(rect) = physical_rect(bounds)
    {
        return Some(rect);
    }

    // SAFETY: the output points to one writable `RECT` for the duration of the
    // call; the HWND remains borrowed.
    unsafe { GetWindowRect(window, &raw mut bounds) }.ok()?;
    physical_rect(bounds)
}

fn client_bounds(window: HWND) -> Option<PhysicalRect> {
    let mut client = RECT::default();
    // SAFETY: the output points to one writable `RECT`.
    unsafe { GetClientRect(window, &raw mut client) }.ok()?;
    let mut top_left = POINT {
        x: client.left,
        y: client.top,
    };
    let mut bottom_right = POINT {
        x: client.right,
        y: client.bottom,
    };
    // SAFETY: each point is writable and the borrowed HWND remains valid only
    // for the duration of the query.
    if !unsafe { ClientToScreen(window, &raw mut top_left) }.as_bool()
        || !unsafe { ClientToScreen(window, &raw mut bottom_right) }.as_bool()
    {
        return None;
    }
    physical_rect(RECT {
        left: top_left.x,
        top: top_left.y,
        right: bottom_right.x,
        bottom: bottom_right.y,
    })
}

fn window_is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0_u32;
    // SAFETY: the output points to one writable `u32` and its size is exact.
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast::<c_void>(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        )
    }
    .is_ok()
        && cloaked != 0
}

fn window_title(window: HWND) -> String {
    // SAFETY: this is a read-only query of a borrowed HWND.
    let length = usize::try_from(unsafe { GetWindowTextLengthW(window) }.clamp(0, 32_767))
        .unwrap_or_default();
    let mut buffer = vec![0_u16; length.saturating_add(1)];
    // SAFETY: the slice is initialized, writable, and includes one NUL slot.
    let written =
        usize::try_from(unsafe { GetWindowTextW(window, &mut buffer) }.max(0)).unwrap_or_default();
    String::from_utf16_lossy(&buffer[..written.min(buffer.len())])
}

fn window_class(window: HWND) -> String {
    let mut buffer = [0_u16; 256];
    // SAFETY: the fixed slice is initialized and writable for the call.
    let written =
        usize::try_from(unsafe { GetClassNameW(window, &mut buffer) }.max(0)).unwrap_or_default();
    String::from_utf16_lossy(&buffer[..written.min(buffer.len())])
}

fn wide_string(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn physical_rect(rect: RECT) -> Option<PhysicalRect> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    PhysicalRect::new(
        rect.left,
        rect.top,
        u32::try_from(width).ok()?,
        u32::try_from(height).ok()?,
    )
}
