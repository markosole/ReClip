//! Win32 same-volume replacement boundary.
//!
//! Both paths name a unique sibling temporary and its destination, so Windows
//! cannot fall back to a cross-volume copy. The source file is closed and
//! durably flushed before this function is called. `MOVEFILE_WRITE_THROUGH`
//! requests that the replacement complete before the call returns.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

pub(super) fn replace(source: &Path, destination: &Path) -> Result<(), String> {
    let source = wide_path(source)?;
    let destination = wide_path(destination)?;
    // SAFETY: both vectors are NUL-terminated and remain alive for the call.
    // The paths are siblings by construction, so replacement stays on-volume.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| error.to_string())
}

fn wide_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err("path contains an interior NUL".to_owned());
    }
    wide.push(0);
    Ok(wide)
}
