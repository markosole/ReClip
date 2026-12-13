use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ::windows::Foundation::TimeSpan;
use ::windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
    ExifOrientationMode,
};
use ::windows::Media::Editing::{
    MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision,
};
use ::windows::Media::MediaProperties::MediaEncodingProfile;
use ::windows::Media::Transcoding::TranscodeFailureReason;
use ::windows::Storage::StorageFile;
use ::windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
use ::windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use ::windows::core::{HSTRING, PCWSTR};

use super::RecordingThumbnail;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) fn recording_stem() -> String {
    // SAFETY: GetLocalTime returns an initialized SYSTEMTIME and takes no caller pointers.
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "ReClip-{:04}{:02}{:02}-{:02}{:02}{:02}{:02}",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        now.wMilliseconds / 10
    )
}

struct WinRuntime;

impl WinRuntime {
    fn start() -> Result<Self, String> {
        // SAFETY: each caller initializes its own thread and keeps the guard alive until the
        // corresponding COM / WinRT work is complete.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(message)?;
        Ok(Self)
    }
}

impl Drop for WinRuntime {
    fn drop(&mut self) {
        // SAFETY: paired with this thread's successful RoInitialize.
        unsafe { RoUninitialize() };
    }
}

#[derive(Debug)]
pub(super) struct VideoFile {
    path: PathBuf,
    durable: bool,
}

impl VideoFile {
    fn new(path: PathBuf, durable: bool) -> Self {
        Self { path, durable }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn preserve(&mut self) {
        self.durable = true;
    }
}

impl Drop for VideoFile {
    fn drop(&mut self) {
        if !self.durable {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn reserve(parent: &Path) -> io::Result<VideoFile> {
    fs::create_dir_all(parent)?;
    for _ in 0..16 {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".runeshot-preview-{}-{sequence}.mp4",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(VideoFile::new(path, false)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "could not reserve a new video output file",
    ))
}

fn verify_file(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    if file.metadata()?.len() == 0 {
        return Err(io::Error::other("the completed video file is empty"));
    }
    file.sync_all()
}

fn publish(mut prepared: VideoFile, destination: &Path) -> Result<VideoFile, String> {
    verify_file(prepared.path()).map_err(message)?;
    let source_path = wide_path(prepared.path())?;
    let destination_path = wide_path(destination)?;
    // SAFETY: both paths are live, NUL-terminated UTF-16 strings on the same volume. Omitting
    // MOVEFILE_REPLACE_EXISTING prevents overwrites if another process creates the destination.
    unsafe {
        MoveFileExW(
            PCWSTR(source_path.as_ptr()),
            PCWSTR(destination_path.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(message)?;
    prepared.preserve();
    Ok(VideoFile::new(destination.to_path_buf(), true))
}

pub(super) fn copy(source: &Path, destination: &Path) -> Result<VideoFile, String> {
    let parent = destination
        .parent()
        .ok_or("video needs a destination folder")?;
    let prepared = reserve(parent).map_err(message)?;
    fs::copy(source, prepared.path()).map_err(message)?;
    publish(prepared, destination)
}

pub(super) fn render_range(
    source: &Path,
    range: Range<u64>,
    destination: Option<&Path>,
) -> Result<VideoFile, String> {
    if range.start >= range.end {
        return Err("The trim range does not contain any video".to_owned());
    }
    let _runtime = WinRuntime::start()?;
    let parent = destination
        .unwrap_or(source)
        .parent()
        .ok_or("video needs a destination folder")?;
    let prepared = reserve(parent).map_err(message)?;
    render_trim(source, range, prepared.path())?;
    if let Some(destination) = destination {
        publish(prepared, destination)
    } else {
        verify_file(prepared.path()).map_err(message)?;
        Ok(prepared)
    }
}

fn render_trim(source: &Path, range: Range<u64>, destination: &Path) -> Result<(), String> {
    let source = open_storage_file(source)?;
    let clip = MediaClip::CreateFromFileAsync(&source)
        .and_then(|operation| operation.join())
        .map_err(message)?;
    let start = i64::try_from(range.start).map_err(message)?;
    let end = i64::try_from(range.end).map_err(message)?;
    let duration = clip.OriginalDuration().map_err(message)?.Duration;
    if start >= end.min(duration) {
        return Err("The trim range does not contain any video".to_owned());
    }
    clip.SetTrimTimeFromStart(TimeSpan { Duration: start })
        .map_err(message)?;
    clip.SetTrimTimeFromEnd(TimeSpan {
        Duration: duration.saturating_sub(end).max(0),
    })
    .map_err(message)?;

    let profile = MediaEncodingProfile::CreateFromFileAsync(&source)
        .and_then(|operation| operation.join())
        .map_err(message)?;
    let composition = MediaComposition::new().map_err(message)?;
    composition
        .Clips()
        .and_then(|clips| clips.Append(&clip))
        .map_err(message)?;
    let destination = open_storage_file(destination)?;
    let result = composition
        .RenderToFileWithProfileAsync(&destination, MediaTrimmingPreference::Precise, &profile)
        .and_then(|operation| operation.join())
        .map_err(message)?;
    if result != TranscodeFailureReason::None {
        return Err(format!(
            "Windows could not render the selected range ({result:?})"
        ));
    }
    Ok(())
}

pub(super) fn thumbnail(
    path: &Path,
    (max_width, max_height): (u32, u32),
) -> Result<RecordingThumbnail, String> {
    let _runtime = WinRuntime::start()?;
    let file = open_storage_file(path)?;
    let clip = MediaClip::CreateFromFileAsync(&file)
        .and_then(|operation| operation.join())
        .map_err(message)?;
    let video = clip.GetVideoEncodingProperties().map_err(message)?;
    let width = u64::from(video.Width().map_err(message)?);
    let height = u64::from(video.Height().map_err(message)?);
    if width == 0 || height == 0 || max_width == 0 || max_height == 0 {
        return Err("The recording thumbnail has invalid dimensions".to_owned());
    }
    let max_width = u64::from(max_width).min(width);
    let max_height = u64::from(max_height).min(height);
    let (width, height) = if width * max_height >= height * max_width {
        (max_width, (height * max_width / width).max(1))
    } else {
        ((width * max_height / height).max(1), max_height)
    };

    let composition = MediaComposition::new().map_err(message)?;
    composition
        .Clips()
        .and_then(|clips| clips.Append(&clip))
        .map_err(message)?;
    let image = composition
        .GetThumbnailAsync(
            TimeSpan { Duration: 0 },
            i32::try_from(width).map_err(message)?,
            i32::try_from(height).map_err(message)?,
            VideoFramePrecision::NearestFrame,
        )
        .and_then(|operation| operation.join())
        .map_err(message)?;
    let decoder = BitmapDecoder::CreateAsync(&image)
        .and_then(|operation| operation.join())
        .map_err(message)?;
    let transform = BitmapTransform::new().map_err(message)?;
    let rgba = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )
        .and_then(|operation| operation.join())
        .and_then(|pixels| pixels.DetachPixelData())
        .map_err(message)?;
    Ok(RecordingThumbnail {
        width: decoder.PixelWidth().map_err(message)?,
        height: decoder.PixelHeight().map_err(message)?,
        rgba: rgba.to_vec(),
    })
}

fn open_storage_file(path: &Path) -> Result<StorageFile, String> {
    let path = std::path::absolute(path).map_err(message)?;
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .and_then(|operation| operation.join())
        .map_err(message)
}

fn wide_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut path = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if path.contains(&0) {
        return Err("the video path contains an interior NUL".to_owned());
    }
    path.push(0);
    Ok(path)
}

pub(super) fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_publishes_without_overwriting_and_cleans_partial_outputs() {
        let folder = std::env::temp_dir().join(format!(
            "runeshot-preview-output-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&folder).unwrap();
        let source = folder.join("source.mp4");
        fs::write(&source, b"source sample").unwrap();
        let destination = folder.join("destination.mp4");
        fs::write(&destination, b"existing").unwrap();
        assert!(copy(&source, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        let unique = folder.join("destination-new.mp4");
        let result = copy(&source, &unique).unwrap();
        assert!(result.durable);
        drop(result);
        assert_eq!(fs::read(&unique).unwrap(), b"source sample");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        fs::remove_file(source).unwrap();
        fs::remove_file(destination).unwrap();
        fs::remove_file(unique).unwrap();
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn pending_file_is_cleaned_unless_preserved() {
        let folder = std::env::temp_dir();
        let pending = reserve(&folder).unwrap();
        let path = pending.path().to_path_buf();
        drop(pending);
        assert!(!path.exists());
        let mut pending = reserve(&folder).unwrap();
        let path = pending.path().to_path_buf();
        pending.preserve();
        drop(pending);
        assert!(path.exists());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn empty_trim_range_is_rejected_before_opening_the_source() {
        let error = render_range(Path::new("missing.mp4"), 100..100, None).unwrap_err();
        assert!(error.contains("does not contain any video"));
    }

    #[test]
    #[ignore = "requires RUNESHOT_THUMBNAIL_TEST_INPUT with a red opening shot and a blue second shot"]
    fn native_thumbnail_decodes_the_opening_frame() {
        let input = PathBuf::from(std::env::var_os("RUNESHOT_THUMBNAIL_TEST_INPUT").unwrap());
        let frame = thumbnail(&input, (96, 64)).unwrap();
        let width = frame.width as usize;
        let height = frame.height as usize;
        assert!(width > 0 && height > 0 && width <= 96 && height <= 64);
        assert_eq!(frame.rgba.len(), width * height * 4);
        let center = (height / 2 * width + width / 2) * 4;
        let [red, green, blue, alpha] = frame.rgba[center..center + 4] else {
            unreachable!();
        };
        assert!(
            red > 180 && green < 60 && blue < 60 && alpha == 255,
            "expected the red opening frame, got RGBA [{red}, {green}, {blue}, {alpha}]"
        );
    }

    #[test]
    #[ignore = "requires a native MP4 fixture specified by RUNESHOT_TRIM_TEST_INPUT"]
    fn native_precise_trim_writes_a_playable_shorter_clip() {
        let input = PathBuf::from(std::env::var_os("RUNESHOT_TRIM_TEST_INPUT").unwrap());
        let _runtime = WinRuntime::start().unwrap();
        let open = |path: &Path| {
            MediaClip::CreateFromFileAsync(&open_storage_file(path).unwrap())
                .unwrap()
                .join()
                .unwrap()
        };
        let original_ticks =
            u64::try_from(open(&input).OriginalDuration().unwrap().Duration).unwrap();
        let selection = original_ticks / 5..original_ticks * 4 / 5;
        let output = render_range(&input, selection.clone(), None).unwrap();
        let trimmed_ticks =
            u64::try_from(open(output.path()).OriginalDuration().unwrap().Duration).unwrap();
        assert!(trimmed_ticks.abs_diff(selection.end - selection.start) < 500_000);
        assert!(input.exists());
        if let Some(result) = std::env::var_os("RUNESHOT_TRIM_TEST_OUTPUT") {
            fs::copy(output.path(), result).unwrap();
        }
    }
}
