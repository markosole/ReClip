//! Safe Windows platform boundaries for `RuneShot`.
//!
//! Native handles remain an implementation detail of this crate. One-shot WGC
//! acquisition runs on a dedicated MTA worker and returns only owned pixels.
//! Video streaming uses a separate MTA worker and publishes finalized MP4 files.

mod capability;
#[cfg(windows)]
#[allow(unsafe_code)]
mod capture_border;
mod clipboard;
mod desktop_capture;
mod file_publish;
#[allow(unsafe_code)]
mod folder_picker;
mod inventory;
#[cfg(windows)]
#[allow(unsafe_code)]
mod launcher_window;
mod metrics;
mod recording;
#[cfg(windows)]
#[allow(unsafe_code)]
mod recording_outline;
mod still_capture;
mod video_preview;

pub use capability::{CapabilitySupport, WindowsCaptureCapabilities, WindowsProbeError};
pub use clipboard::{ClipboardError, ClipboardErrorKind, ClipboardImage, WindowsClipboard};
pub use desktop_capture::{
    DesktopCaptureError, DesktopCaptureErrorKind, FrozenDesktopSnapshot, FrozenDisplayCapture,
};
pub use file_publish::{AtomicFileError, AtomicFileErrorKind, publish_file_atomically};
pub use folder_picker::{open_output_folder, pick_image_destination, pick_output_folder};
#[cfg(windows)]
pub use inventory::current_process_has_visible_window;
pub use inventory::{
    DisplayColorMode, DisplayInfo, DisplayRotation, WindowFlags, WindowInfo, WindowState,
    WindowsInventory, WindowsInventoryError, WindowsInventoryProvider, WindowsInventorySnapshot,
    has_multiple_displays,
};
#[cfg(windows)]
pub use launcher_window::LauncherSettingsSize;
pub use metrics::{current_adapter_memory, current_process_metrics, current_process_thread_count};
pub use recording::{
    RecordingAudioStatus, RecordingCodec, RecordingEncoder, RecordingFps, RecordingMicrophone,
    RecordingQuality, WindowsRecording, WindowsRecordingConfig, WindowsRecordingError,
    WindowsRecordingStatus, open_capture_border_settings, recording_microphones,
};
#[cfg(windows)]
pub use recording_outline::WindowsRecordingOutline;
pub use still_capture::{
    CapturedImage, StillCaptureError, StillCaptureErrorKind, WindowsStillCapture,
    capture_desktop_rect, flush_desktop_composition,
};
pub use video_preview::{
    RecordingThumbnail, copy_video_to_clipboard, recording_stem, recording_thumbnail,
    reveal_recording, save_recording_copy, trim_recording,
};

pub fn play_capture_notification() {
    #[cfg(windows)]
    #[allow(unsafe_code)]
    {
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::UI::WindowsAndMessaging::MB_OK;

        // SAFETY: MB_OK is a fixed system sound identifier with no caller-owned resources.
        let _ = unsafe { MessageBeep(MB_OK) };
    }
}

/// A Per-Monitor-v2 manifest fragment for the eventual executable target.
///
/// A library cannot embed an application manifest on behalf of its consumer;
/// the binary build must embed the same XML as a linker resource.
pub const PER_MONITOR_V2_MANIFEST_XML: &str = include_str!("../assets/per-monitor-v2.manifest");
