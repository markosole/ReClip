//! Native output for the recording preview's Save and Accept Trim actions.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "video_preview/output.rs"]
mod output;

#[derive(Debug)]
pub struct RecordingThumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes the first frame of a finalized recording without starting playback.
pub fn recording_thumbnail(
    path: &Path,
    max_size: (u32, u32),
) -> Result<RecordingThumbnail, String> {
    #[cfg(windows)]
    {
        output::thumbnail(path, max_size)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, max_size);
        Err("Recording thumbnails require Windows".to_owned())
    }
}

/// Copies a finished recording through a sibling staging file before publishing it.
pub fn save_recording_copy(source: &Path, destination: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        output::copy(source, destination).map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = (source, destination);
        Err("Saving recordings requires Windows".to_owned())
    }
}

/// Renders a precise time selection and returns an owned, finalized MP4 path. An omitted
/// destination keeps the result private to the caller in the source's folder.
pub fn trim_recording(
    source: &Path,
    range: Range<Duration>,
    destination: Option<&Path>,
) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let ticks = |time: Duration| u64::try_from(time.as_nanos() / 100).map_err(output::message);
        let mut result =
            output::render_range(source, ticks(range.start)?..ticks(range.end)?, destination)?;
        result.preserve();
        Ok(result.path().to_path_buf())
    }
    #[cfg(not(windows))]
    {
        let _ = (source, range, destination);
        Err("Trimming recordings requires Windows".to_owned())
    }
}

/// Local calendar date and clock time with centisecond precision for display filenames.
pub fn recording_stem() -> Result<String, String> {
    #[cfg(windows)]
    {
        Ok(output::recording_stem())
    }
    #[cfg(not(windows))]
    Err("Recording requires Windows".to_owned())
}

pub fn copy_video_to_clipboard(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.set().file_list(&[path]))
            .map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Copying a recording requires Windows".to_owned())
    }
}

pub fn reveal_recording(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let path = std::path::absolute(path).map_err(output::message)?;
        if !path.is_file() {
            return Err("The recording is no longer at this location".to_owned());
        }
        let mut selection = std::ffi::OsString::from("/select,\"");
        selection.push(path);
        selection.push("\"");
        std::process::Command::new("explorer.exe")
            .raw_arg(selection)
            .spawn()
            .map(|_| ())
            .map_err(output::message)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Locating a recording requires Windows".to_owned())
    }
}
