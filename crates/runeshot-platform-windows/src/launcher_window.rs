use std::mem::size_of;
use std::num::NonZeroIsize;

use windows::Win32::Foundation::{E_HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowPlacement, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsZoomed, MINMAXINFO, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SWP_NOZORDER, SetWindowPlacement, SetWindowPos, WINDOW_EX_STYLE, WINDOW_STYLE, WINDOWPLACEMENT,
    WM_GETMINMAXINFO, WM_NCDESTROY, WS_EX_TOOLWINDOW,
};
use windows::core::{Error, Result};

const SUBCLASS_ID: usize = 1;
const DEFAULT_DPI: u32 = 96;

/// The launcher size to restore after a visit to Settings.
#[derive(Debug)]
pub struct LauncherSettingsSize {
    client: (i32, i32),
    dpi: u32,
}

impl LauncherSettingsSize {
    /// Expands a launcher owned by the calling UI thread. The minimum uses logical pixels.
    pub fn open(handle: NonZeroIsize, min_client: (u16, u16)) -> Result<Self> {
        let hwnd = owned_window(handle)?;
        let geometry = Geometry::read(hwnd)?;
        let bounds = Bounds::read(hwnd)?;
        let (width, height) = rect_size(bounds.rect());
        let previous = Self {
            client: (width - geometry.frame.0, height - geometry.frame.1),
            dpi: geometry.dpi,
        };

        // The subclass data contains two logical dimensions and owns no pointers.
        let data = usize::from(min_client.0) | (usize::from(min_client.1) << 16);
        // SAFETY: hwnd belongs to this thread and the callback has a static lifetime.
        unsafe { SetWindowSubclass(hwnd, Some(settings_subclass), SUBCLASS_ID, data) }.ok()?;

        let (min_width, min_height) =
            geometry.minimum_outer((i32::from(min_client.0), i32::from(min_client.1)));
        let target = (width.max(min_width), height.max(min_height));
        if let Err(error) = bounds.resize(hwnd, &geometry, target) {
            remove_subclass(hwnd);
            return Err(error);
        }
        Ok(previous)
    }

    /// Releases the Settings minimum and restores the normal launcher size at the current DPI.
    pub fn restore(self, handle: NonZeroIsize) -> Result<()> {
        let hwnd = owned_window(handle)?;
        remove_subclass(hwnd);
        let geometry = Geometry::read(hwnd)?;
        let target = (
            scale(self.client.0, self.dpi, geometry.dpi) + geometry.frame.0,
            scale(self.client.1, self.dpi, geometry.dpi) + geometry.frame.1,
        );
        Bounds::read(hwnd)?.resize(hwnd, &geometry, target)
    }
}

fn owned_window(handle: NonZeroIsize) -> Result<HWND> {
    let hwnd = HWND(handle.get() as *mut _);
    // SAFETY: these queries accept an invalid HWND and write no output pointers.
    if unsafe { GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId() } {
        Ok(hwnd)
    } else {
        Err(Error::from_hresult(E_HANDLE))
    }
}

fn remove_subclass(hwnd: HWND) {
    // SAFETY: the live window belongs to the calling thread, including during WM_NCDESTROY.
    let _ = unsafe { RemoveWindowSubclass(hwnd, Some(settings_subclass), SUBCLASS_ID) };
}

unsafe extern "system" fn settings_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        remove_subclass(hwnd);
    }
    // SAFETY: forwards the parameters that the subclass procedure received from Windows.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_GETMINMAXINFO
        && let Ok(geometry) = Geometry::read(hwnd)
    {
        let width = i32::try_from(data & 0xFFFF).unwrap_or_default();
        let height = i32::try_from(data >> 16).unwrap_or_default();
        let (width, height) = geometry.minimum_outer((width, height));
        // SAFETY: WM_GETMINMAXINFO supplies a writable MINMAXINFO for this call.
        if let Some(info) = unsafe { (lparam.0 as *mut MINMAXINFO).as_mut() } {
            info.ptMinTrackSize.x = width;
            info.ptMinTrackSize.y = height;
        }
    }
    result
}

struct Geometry {
    dpi: u32,
    frame: (i32, i32),
    monitor: MONITORINFO,
    workspace_coordinates: bool,
}

impl Geometry {
    fn read(hwnd: HWND) -> Result<Self> {
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>().try_into().unwrap_or_default(),
            ..Default::default()
        };
        let mut frame = RECT::default();
        // SAFETY: queries on this thread's live window. Both output buffers are writable.
        let (dpi, extended_style) = unsafe {
            let dpi = GetDpiForWindow(hwnd);
            let dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE).cast_unsigned());
            let extended_style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE).cast_unsigned());
            let display = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(display, &raw mut monitor).ok()?;
            AdjustWindowRectExForDpi(&raw mut frame, style, false, extended_style, dpi)?;
            (dpi, extended_style)
        };
        Ok(Self {
            dpi,
            frame: rect_size(frame),
            monitor,
            workspace_coordinates: !extended_style.contains(WS_EX_TOOLWINDOW),
        })
    }

    fn minimum_outer(&self, client: (i32, i32)) -> (i32, i32) {
        let (work_width, work_height) = rect_size(self.monitor.rcWork);
        (
            (scale(client.0, DEFAULT_DPI, self.dpi) + self.frame.0).min(work_width),
            (scale(client.1, DEFAULT_DPI, self.dpi) + self.frame.1).min(work_height),
        )
    }

    fn work_area(&self, placement: bool) -> RECT {
        let mut area = self.monitor.rcWork;
        if placement && self.workspace_coordinates {
            // WINDOWPLACEMENT uses workspace coordinates on ordinary top-level windows.
            let (dx, dy) = (
                area.left - self.monitor.rcMonitor.left,
                area.top - self.monitor.rcMonitor.top,
            );
            area.left -= dx;
            area.right -= dx;
            area.top -= dy;
            area.bottom -= dy;
        }
        area
    }
}

enum Bounds {
    Normal(RECT),
    Placement(WINDOWPLACEMENT),
}

impl Bounds {
    fn read(hwnd: HWND) -> Result<Self> {
        // SAFETY: the live window belongs to this thread and the out buffers are writable.
        unsafe {
            if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                let mut placement = WINDOWPLACEMENT {
                    length: size_of::<WINDOWPLACEMENT>().try_into().unwrap_or_default(),
                    ..Default::default()
                };
                GetWindowPlacement(hwnd, &raw mut placement)?;
                Ok(Self::Placement(placement))
            } else {
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &raw mut rect)?;
                Ok(Self::Normal(rect))
            }
        }
    }

    fn rect(&self) -> RECT {
        match self {
            Self::Normal(rect) => *rect,
            Self::Placement(placement) => placement.rcNormalPosition,
        }
    }

    fn resize(self, hwnd: HWND, geometry: &Geometry, size: (i32, i32)) -> Result<()> {
        let current = self.rect();
        let area = geometry.work_area(matches!(self, Self::Placement(_)));
        let target = fitted_rect(current, size, area);
        if target == current {
            return Ok(());
        }
        // SAFETY: applies bounds to this thread's live window. Placement keeps its show state.
        unsafe {
            match self {
                Self::Normal(_) => {
                    let (width, height) = rect_size(target);
                    SetWindowPos(
                        hwnd,
                        None,
                        target.left,
                        target.top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    )
                }
                Self::Placement(mut placement) => {
                    placement.rcNormalPosition = target;
                    SetWindowPlacement(hwnd, &raw const placement)
                }
            }
        }
    }
}

fn rect_size(rect: RECT) -> (i32, i32) {
    (rect.right - rect.left, rect.bottom - rect.top)
}

fn scale(size: i32, from_dpi: u32, to_dpi: u32) -> i32 {
    let from = i64::from(from_dpi);
    let scaled = (i64::from(size) * i64::from(to_dpi) + from / 2) / from;
    i32::try_from(scaled).unwrap_or(i32::MAX)
}

fn fitted_rect(current: RECT, size: (i32, i32), area: RECT) -> RECT {
    let (area_width, area_height) = rect_size(area);
    let width = size.0.min(area_width);
    let height = size.1.min(area_height);
    let left = current.left.clamp(area.left, area.right - width);
    let top = current.top.clamp(area.top, area.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_minimum_includes_the_scaled_frame_and_fits_the_work_area() {
        let geometry = Geometry {
            dpi: 144,
            frame: (24, 57),
            monitor: MONITORINFO {
                rcWork: RECT {
                    left: -1000,
                    top: 40,
                    right: 0,
                    bottom: 740,
                },
                ..Default::default()
            },
            workspace_coordinates: true,
        };
        assert_eq!(geometry.minimum_outer((800, 560)), (1000, 700));
        assert_eq!(geometry.minimum_outer((400, 300)), (624, 507));
        assert_eq!(scale(600, 144, 120), 500);
    }

    #[test]
    fn expanded_bounds_keep_the_existing_origin_where_possible() {
        let area = RECT {
            left: -1600,
            top: 40,
            right: 0,
            bottom: 960,
        };
        let current = RECT {
            left: -950,
            top: 750,
            right: -450,
            bottom: 910,
        };
        let expanded = fitted_rect(current, (816, 598), area);
        assert_eq!(expanded.left, current.left);
        assert_eq!(expanded.bottom, area.bottom);
        assert_eq!(rect_size(expanded), (816, 598));
    }
}
