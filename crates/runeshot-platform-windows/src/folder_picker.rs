//! Native folder chooser for capture output locations.

use std::path::{Path, PathBuf};

/// Shows a native folder-only dialog. The calling thread is blocked until Windows returns a
/// selection, cancellation, or an error. Call this from a dedicated dialog thread.
pub fn pick_output_folder(initial: Option<&Path>) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        native::pick(initial).map_err(|error| format!("Could not choose an output folder: {error}"))
    }
    #[cfg(not(windows))]
    {
        let _ = initial;
        Err("Choosing an output folder requires Windows".to_owned())
    }
}

pub fn open_output_folder(folder: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not open the output folder: {error}"))
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        Err("Opening the output folder requires Windows".to_owned())
    }
}

pub fn pick_image_destination(jpeg: bool) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        native::save_image(jpeg)
            .map_err(|error| format!("Could not choose an image destination: {error}"))
    }
    #[cfg(not(windows))]
    {
        let _ = jpeg;
        Err("Choosing an image destination requires Windows".to_owned())
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::{PCWSTR, w};

    struct Apartment;

    pub(super) fn save_image(jpeg: bool) -> windows::core::Result<Option<PathBuf>> {
        use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
        use windows::Win32::UI::Shell::{FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog};
        // SAFETY: the caller owns this dialog thread. All shell interfaces and their
        // allocated strings are released before the COM apartment leaves scope.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let _apartment = Apartment;
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            let (label, pattern, extension) = if jpeg {
                (w!("JPEG image"), w!("*.jpg;*.jpeg"), w!("jpg"))
            } else {
                (w!("PNG image"), w!("*.png"), w!("png"))
            };
            dialog.SetTitle(w!("Export image"))?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: label,
                pszSpec: pattern,
            }])?;
            dialog.SetDefaultExtension(extension)?;
            dialog.SetFileName(w!("ReClip"))?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_OVERWRITEPROMPT,
            )?;
            match dialog.Show(foreground_owner()) {
                Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
                result => result?,
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let result = OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.as_ptr().cast()));
            Ok(Some(PathBuf::from(result)))
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: this guard follows successful initialization on this same thread.
            unsafe { CoUninitialize() };
        }
    }

    pub(super) fn pick(initial: Option<&Path>) -> windows::core::Result<Option<PathBuf>> {
        // SAFETY: all COM objects live in this initialized STA. The result pointer is held only
        // until its shell-allocated string is copied, then freed through the COM allocator.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let _apartment = Apartment;
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(w!("Choose a ReClip save folder"))?;
            dialog.SetOkButtonLabel(w!("Choose folder"))?;
            dialog.SetOptions(
                dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
            )?;
            if let Some(path) = initial {
                let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                    PCWSTR::from_raw(wide.as_ptr()),
                    None,
                ) {
                    let _unavailable = dialog.SetFolder(&folder);
                }
            }
            match dialog.Show(foreground_owner()) {
                Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
                result => result?,
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let os_path = OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.as_ptr().cast()));
            Ok(Some(PathBuf::from(os_path)))
        }
    }

    fn foreground_owner() -> Option<HWND> {
        // SAFETY: these calls borrow a window handle and write a single process identifier.
        // A dialog is only attached to a foreground window owned by this process.
        let (window, process) = unsafe {
            let window = GetForegroundWindow();
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&raw mut process));
            (window, process)
        };
        (process == std::process::id()).then_some(window)
    }
}
