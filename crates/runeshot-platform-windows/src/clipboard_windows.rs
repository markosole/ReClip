//! Win32 clipboard ownership boundary.
//!
//! Both global allocations are movable and remain crate-owned until the exact
//! `SetClipboardData` call succeeds. A successful call transfers ownership to
//! Windows and suppresses `GlobalFree`; every earlier or failed path frees the
//! allocation. The clipboard owner is a private message-only system window,
//! destroyed only after the clipboard is closed. No HWND/HGLOBAL escapes.

use std::ptr;

use windows::Win32::Foundation::{GetLastError, HANDLE, HGLOBAL, SetLastError, WIN32_ERROR};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Free, w};

use super::{ClipboardError, ClipboardErrorKind, PreparedClipboardImage};

const CF_DIBV5: u32 = 17;

pub(super) fn publish(prepared: &PreparedClipboardImage) -> Result<(), ClipboardError> {
    let png_format = register_png_format()?;
    let mut dib = ClipboardAllocation::copy_from(&prepared.dibv5, "allocate CF_DIBV5")?;
    let mut png = ClipboardAllocation::copy_from(&prepared.png, "allocate PNG clipboard data")?;
    let owner = ClipboardOwnerWindow::create()?;
    let mut clipboard = ClipboardGuard::open(owner.handle)?;
    // SAFETY: this thread owns the open clipboard through `clipboard`; both
    // payloads have already been encoded and allocated.
    unsafe { EmptyClipboard() }
        .map_err(|error| platform_error("empty clipboard", error.to_string()))?;

    if let Err(error) = dib.transfer(CF_DIBV5) {
        return Err(ClipboardError::new(
            ClipboardErrorKind::PartialPublication,
            "publish CF_DIBV5 clipboard representation",
            format!("clipboard was emptied but DIBV5 transfer failed: {error}"),
        ));
    }
    if let Err(error) = png.transfer(png_format) {
        return Err(ClipboardError::new(
            ClipboardErrorKind::PartialPublication,
            "publish PNG clipboard representation",
            format!("CF_DIBV5 was published but PNG transfer failed: {error}"),
        ));
    }
    clipboard.close().map_err(|error| {
        ClipboardError::new(
            ClipboardErrorKind::PartialPublication,
            "close clipboard after image publication",
            error,
        )
    })
}

fn register_png_format() -> Result<u32, ClipboardError> {
    // SAFETY: the static wide string is NUL-terminated and valid for the call.
    let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if format == 0 {
        Err(platform_error(
            "register PNG clipboard format",
            last_error_message(),
        ))
    } else {
        Ok(format)
    }
}

struct ClipboardOwnerWindow {
    handle: windows::Win32::Foundation::HWND,
}

impl ClipboardOwnerWindow {
    fn create() -> Result<Self, ClipboardError> {
        // SAFETY: `STATIC` is a process-independent system class. The window is
        // message-only, never shown, and destroyed on this same thread.
        let handle = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("RuneShot Clipboard Owner"),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map_err(|error| platform_error("create clipboard owner window", error.to_string()))?;
        Ok(Self { handle })
    }
}

impl Drop for ClipboardOwnerWindow {
    fn drop(&mut self) {
        // SAFETY: this instance exclusively owns a live HWND created above.
        let _ = unsafe { DestroyWindow(self.handle) };
    }
}

struct ClipboardGuard {
    open: bool,
}

impl ClipboardGuard {
    fn open(owner: windows::Win32::Foundation::HWND) -> Result<Self, ClipboardError> {
        // SAFETY: `owner` is the live window retained by the caller and this
        // guard balances every successful call with CloseClipboard.
        unsafe { OpenClipboard(Some(owner)) }.map_err(|error| {
            ClipboardError::new(
                ClipboardErrorKind::ClipboardBusy,
                "open clipboard",
                error.to_string(),
            )
        })?;
        Ok(Self { open: true })
    }

    fn close(&mut self) -> Result<(), String> {
        // SAFETY: `open` proves this thread successfully opened the clipboard.
        unsafe { CloseClipboard() }.map_err(|error| error.to_string())?;
        self.open = false;
        Ok(())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        if self.open {
            // SAFETY: best-effort balance for an earlier successful open. A
            // failure is not actionable from Drop and the OS releases on exit.
            let _ = unsafe { CloseClipboard() };
        }
    }
}

struct ClipboardAllocation {
    handle: Option<HGLOBAL>,
}

impl ClipboardAllocation {
    fn copy_from(bytes: &[u8], operation: &'static str) -> Result<Self, ClipboardError> {
        // SAFETY: size is the exact nonzero payload length; GMEM_MOVEABLE is
        // mandated for clipboard-owned memory.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
            .map_err(|error| platform_error(operation, error.to_string()))?;
        let allocation = Self {
            handle: Some(handle),
        };
        // SAFETY: allocation is live and owned; GlobalLock yields a writable
        // span of at least the requested size until GlobalUnlock.
        let destination = unsafe { GlobalLock(handle) }.cast::<u8>();
        if destination.is_null() {
            return Err(platform_error(operation, last_error_message()));
        }
        // SAFETY: source and destination are valid for exactly `bytes.len()`
        // bytes and cannot overlap because destination is a new global block.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), destination, bytes.len()) };
        unlock_global(handle).map_err(|message| platform_error(operation, message))?;
        Ok(allocation)
    }

    fn transfer(&mut self, format: u32) -> Result<(), String> {
        let Some(handle) = self.handle else {
            return Err("allocation ownership was already transferred".to_owned());
        };
        // SAFETY: the clipboard is open and empty on this thread, the HGLOBAL
        // is movable and unlocked, and remains owned here if the call fails.
        unsafe { SetClipboardData(format, Some(HANDLE(handle.0))) }
            .map_err(|error| error.to_string())?;
        self.handle = None;
        Ok(())
    }
}

impl Drop for ClipboardAllocation {
    fn drop(&mut self) {
        if let Some(mut handle) = self.handle.take() {
            // SAFETY: this path is reachable only before successful ownership
            // transfer to SetClipboardData, so the HGLOBAL is still ours.
            unsafe { handle.free() };
        }
    }
}

fn unlock_global(handle: HGLOBAL) -> Result<(), String> {
    // GlobalUnlock legitimately returns FALSE when the final lock is released;
    // ERROR_SUCCESS distinguishes that state from failure.
    // SAFETY: `handle` has exactly one successful lock owned by this function's
    // caller. Last-error is thread-local and inspected immediately.
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let result = unsafe { GlobalUnlock(handle) };
    let last_error = unsafe { GetLastError() };
    if result.is_ok() || last_error.0 == 0 {
        Ok(())
    } else {
        Err(format!(
            "GlobalUnlock failed with Win32 error {}",
            last_error.0
        ))
    }
}

fn platform_error(operation: &'static str, message: impl Into<String>) -> ClipboardError {
    ClipboardError::new(ClipboardErrorKind::PlatformFailure, operation, message)
}

fn last_error_message() -> String {
    std::io::Error::last_os_error().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_allocation_round_trip_is_non_destructive() {
        ClipboardAllocation::copy_from(&[1, 2, 3, 4], "test global allocation")
            .expect("allocation, lock, copy, and unlock should succeed");
    }
}
