//! Persistent Windows screen recording, with platform resource ownership kept on one MTA worker.

use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use runeshot_capture::CaptureTarget;
#[cfg(any(windows, test))]
use runeshot_capture::PhysicalRect;

use crate::WindowsInventorySnapshot;
#[cfg(windows)]
use crate::still_capture::NativeCaptureTarget;

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "recording/timer.rs"]
mod timer;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "recording/windows.rs"]
mod windows;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingMicrophone {
    pub id: String,
    pub name: String,
}

/// Lists active Windows recording endpoints without opening an audio stream.
pub fn recording_microphones() -> Result<Vec<RecordingMicrophone>, WindowsRecordingError> {
    #[cfg(windows)]
    return windows::recording_microphones();
    #[cfg(not(windows))]
    Err(WindowsRecordingError::new(
        "list microphones",
        "Windows recording endpoints are unavailable on this platform",
    ))
}

pub fn open_capture_border_settings() -> Result<(), WindowsRecordingError> {
    #[cfg(windows)]
    return windows::open_capture_border_settings();
    #[cfg(not(windows))]
    Err(WindowsRecordingError::new(
        "open capture border settings",
        "Windows capture settings are unavailable on this platform",
    ))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingFps {
    #[default]
    Fps30,
    Fps60,
}

impl RecordingFps {
    pub const fn value(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingCodec {
    #[default]
    H264,
    Hevc,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingQuality {
    Compact,
    #[default]
    Balanced,
    High,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingEncoder {
    #[default]
    Hardware,
    Software,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct RecordingAudioStatus {
    pub microphone_available: bool,
    pub system_sound_available: bool,
    pub microphone_muted: bool,
    pub system_muted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsRecordingConfig {
    fps: RecordingFps,
    cursor_visible: bool,
    countdown: Duration,
    codec: RecordingCodec,
    quality: RecordingQuality,
    encoder: RecordingEncoder,
    microphone: bool,
    microphone_device: Option<String>,
    system_sound: bool,
}

impl Default for WindowsRecordingConfig {
    fn default() -> Self {
        Self {
            fps: RecordingFps::default(),
            cursor_visible: true,
            countdown: Duration::ZERO,
            codec: RecordingCodec::default(),
            quality: RecordingQuality::default(),
            encoder: RecordingEncoder::default(),
            microphone: false,
            microphone_device: None,
            system_sound: true,
        }
    }
}

impl WindowsRecordingConfig {
    #[must_use]
    pub fn with_microphone_device(mut self, device: Option<String>) -> Self {
        self.microphone_device = device;
        self
    }

    #[must_use]
    pub const fn with_fps(mut self, fps: RecordingFps) -> Self {
        self.fps = fps;
        self
    }

    #[must_use]
    pub const fn with_cursor_visible(mut self, visible: bool) -> Self {
        self.cursor_visible = visible;
        self
    }

    #[must_use]
    pub const fn with_countdown(mut self, duration: Duration) -> Self {
        self.countdown = duration;
        self
    }

    #[must_use]
    pub const fn with_codec(mut self, codec: RecordingCodec) -> Self {
        self.codec = codec;
        self
    }

    #[must_use]
    pub const fn with_quality(mut self, quality: RecordingQuality) -> Self {
        self.quality = quality;
        self
    }

    #[must_use]
    pub const fn with_encoder(mut self, encoder: RecordingEncoder) -> Self {
        self.encoder = encoder;
        self
    }

    #[must_use]
    pub const fn with_audio(
        mut self,
        microphone_enabled: bool,
        system_sound_enabled: bool,
    ) -> Self {
        self.microphone = microphone_enabled;
        self.system_sound = system_sound_enabled;
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WindowsRecordingStatus {
    Starting,
    Recording { elapsed: Duration },
    Paused { elapsed: Duration },
    Finalizing,
    Finished { path: PathBuf },
    Cancelled,
    Failed(WindowsRecordingError),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsRecordingError {
    operation: &'static str,
    detail: String,
}

impl WindowsRecordingError {
    fn new(operation: &'static str, detail: impl Into<String>) -> Self {
        Self {
            operation,
            detail: detail.into(),
        }
    }
}

impl Display for WindowsRecordingError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.operation, self.detail)
    }
}

impl std::error::Error for WindowsRecordingError {}

/// Controls a recording without holding an HWND, GPU resource, file handle, or worker join handle.
/// Terminal status is published after native teardown and any requested file finalization.
#[derive(Debug)]
pub struct WindowsRecording {
    shared: Arc<Shared>,
}

impl WindowsRecording {
    /// Starts a recording worker for a target from `snapshot`. Setup and finalization run off the
    /// caller thread. `destination` is a new MP4 path and is published only on successful stop.
    pub fn start(
        snapshot: &WindowsInventorySnapshot,
        target: &CaptureTarget,
        destination: PathBuf,
        config: WindowsRecordingConfig,
    ) -> Result<Self, WindowsRecordingError> {
        validate_config(&destination, &config)?;
        #[cfg(windows)]
        {
            let (native_target, region) = resolve_target(snapshot, target)?;
            let shared = Arc::new(Shared::new(&config));
            let worker = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("runeshot-recording".to_owned())
                .spawn(move || {
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        windows::record(&worker, native_target, region, &destination, &config)
                    }));
                    let status = match outcome {
                        Ok(Ok(true)) => WindowsRecordingStatus::Finished { path: destination },
                        Ok(Ok(false)) => WindowsRecordingStatus::Cancelled,
                        Ok(Err(error)) => WindowsRecordingStatus::Failed(error),
                        Err(_) => WindowsRecordingStatus::Failed(WindowsRecordingError::new(
                            "record video",
                            "recording worker exited unexpectedly",
                        )),
                    };
                    worker.set_status(status);
                })
                .map_err(|error| {
                    WindowsRecordingError::new("start recording worker", error.to_string())
                })?;
            Ok(Self { shared })
        }
        #[cfg(not(windows))]
        {
            let _ = (snapshot, target);
            Err(WindowsRecordingError::new(
                "start recording",
                "video capture needs Windows",
            ))
        }
    }

    pub fn status(&self) -> WindowsRecordingStatus {
        self.shared.lock().status.clone()
    }

    pub fn pause(&self) -> Result<(), WindowsRecordingError> {
        self.shared.request(Command::Pause)
    }

    pub fn resume(&self) -> Result<(), WindowsRecordingError> {
        self.shared.request(Command::Run)
    }

    pub fn stop(&self) -> Result<(), WindowsRecordingError> {
        self.shared.request(Command::Stop)
    }

    pub fn cancel(&self) -> Result<(), WindowsRecordingError> {
        self.shared.request(Command::Cancel)
    }

    pub fn audio_status(&self) -> RecordingAudioStatus {
        self.shared.lock().audio
    }

    pub fn set_mic_muted(&self, muted: bool) -> Result<(), WindowsRecordingError> {
        self.shared.set_muted(AudioSource::Microphone, muted)
    }

    pub fn set_system_muted(&self, muted: bool) -> Result<(), WindowsRecordingError> {
        self.shared.set_muted(AudioSource::System, muted)
    }
}

impl Drop for WindowsRecording {
    fn drop(&mut self) {
        // A stop already accepted by the worker owns finalization even if the UI disappears.
        let _ = self.cancel();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Command {
    Run,
    Pause,
    Stop,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AudioSource {
    Microphone,
    System,
}

#[derive(Debug)]
struct State {
    status: WindowsRecordingStatus,
    command: Command,
    audio: RecordingAudioStatus,
    #[cfg(windows)]
    audio_checked: [bool; 2],
    #[cfg(all(windows, test))]
    frame_stats: RecordingFrameStats,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
struct RecordingFrameStats {
    written: u64,
    late: u64,
    backpressure: u64,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    #[cfg(windows)]
    precise_wake: Option<timer::RecordingWake>,
}

impl Default for Shared {
    fn default() -> Self {
        Self::new(&WindowsRecordingConfig::default())
    }
}

impl Shared {
    fn new(config: &WindowsRecordingConfig) -> Self {
        Self {
            state: Mutex::new(State {
                status: WindowsRecordingStatus::Starting,
                command: Command::Run,
                audio: RecordingAudioStatus {
                    microphone_available: false,
                    system_sound_available: false,
                    microphone_muted: !config.microphone,
                    system_muted: !config.system_sound,
                },
                #[cfg(windows)]
                audio_checked: [false; 2],
                #[cfg(all(windows, test))]
                frame_stats: RecordingFrameStats::default(),
            }),
            wake: Condvar::new(),
            #[cfg(windows)]
            precise_wake: timer::RecordingWake::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn request(&self, command: Command) -> Result<(), WindowsRecordingError> {
        let mut state = self.lock();
        ensure_controllable(&state)?;
        if command == Command::Pause && matches!(state.status, WindowsRecordingStatus::Starting) {
            return Err(WindowsRecordingError::new(
                "pause recording",
                "the first frame has not arrived",
            ));
        }
        state.command = command;
        drop(state);
        self.notify();
        Ok(())
    }

    fn set_muted(&self, source: AudioSource, muted: bool) -> Result<(), WindowsRecordingError> {
        let mut state = self.lock();
        ensure_controllable(&state)?;
        #[cfg(windows)]
        {
            let (checked, available) = match source {
                AudioSource::Microphone => {
                    (state.audio_checked[0], state.audio.microphone_available)
                }
                AudioSource::System => (state.audio_checked[1], state.audio.system_sound_available),
            };
            if checked && !available && !muted {
                return Err(WindowsRecordingError::new(
                    "enable recording audio",
                    "the selected audio device is unavailable",
                ));
            }
        }
        match source {
            AudioSource::Microphone => state.audio.microphone_muted = muted,
            AudioSource::System => state.audio.system_muted = muted,
        }
        drop(state);
        self.notify();
        Ok(())
    }

    #[cfg(windows)]
    fn set_audio_available(&self, source: AudioSource, available: bool) {
        let mut state = self.lock();
        match source {
            AudioSource::Microphone => {
                state.audio_checked[0] = true;
                state.audio.microphone_available = available;
                state.audio.microphone_muted |= !available;
            }
            AudioSource::System => {
                state.audio_checked[1] = true;
                state.audio.system_sound_available = available;
                state.audio.system_muted |= !available;
            }
        }
    }

    #[cfg(windows)]
    fn command(&self) -> Command {
        self.lock().command
    }

    #[cfg(windows)]
    fn set_status(&self, status: WindowsRecordingStatus) {
        self.lock().status = status;
    }

    #[cfg(windows)]
    fn wait(&self, while_pending: Command, duration: Duration) {
        if let Some(waiter) = &self.precise_wake
            && (self.command() != while_pending || waiter.wait(duration))
        {
            return;
        }
        let state = self.lock();
        if state.command == while_pending {
            drop(self.wake.wait_timeout(state, duration));
        }
    }

    fn notify(&self) {
        #[cfg(windows)]
        if let Some(waiter) = &self.precise_wake {
            waiter.signal();
        }
        self.wake.notify_one();
    }
}

fn ensure_controllable(state: &State) -> Result<(), WindowsRecordingError> {
    if !matches!(
        state.status,
        WindowsRecordingStatus::Starting
            | WindowsRecordingStatus::Recording { .. }
            | WindowsRecordingStatus::Paused { .. }
    ) || matches!(state.command, Command::Cancel | Command::Stop)
    {
        return Err(WindowsRecordingError::new(
            "control recording",
            "the session is already ending",
        ));
    }
    Ok(())
}

fn validate_config(
    destination: &Path,
    config: &WindowsRecordingConfig,
) -> Result<(), WindowsRecordingError> {
    if !destination
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
    {
        return Err(WindowsRecordingError::new(
            "choose recording destination",
            "the output path must end in .mp4",
        ));
    }
    if config.countdown.subsec_nanos() != 0 || !matches!(config.countdown.as_secs(), 0 | 3 | 5) {
        return Err(WindowsRecordingError::new(
            "set recording countdown",
            "choose Off, 3 seconds, or 5 seconds",
        ));
    }
    Ok(())
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Crop {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[cfg(any(windows, test))]
impl Crop {
    fn on_display(region: PhysicalRect, display: PhysicalRect) -> Option<Self> {
        let x = u32::try_from(i64::from(region.x()) - i64::from(display.x())).ok()?;
        let y = u32::try_from(i64::from(region.y()) - i64::from(display.y())).ok()?;
        let width = region.size().width();
        let height = region.size().height();
        if x.checked_add(width)? > display.size().width()
            || y.checked_add(height)? > display.size().height()
        {
            return None;
        }
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn for_encoder(mut self) -> Result<Self, WindowsRecordingError> {
        // 4:2:0 uses 2x2 chroma samples. Crop the last odd row/column inward so the encoder
        // never reads a pixel beyond the selected rectangle.
        self.width &= !1;
        self.height &= !1;
        if !(16..=4096).contains(&self.width)
            || !(16..=4096).contains(&self.height)
            || u64::from(self.width) * u64::from(self.height) > 4096 * 2304
        {
            return Err(WindowsRecordingError::new(
                "set recording dimensions",
                "select at least 16 × 16 pixels and no more than 4096 × 2304 pixels (or portrait equivalent)",
            ));
        }
        Ok(self)
    }
}

#[cfg(windows)]
fn resolve_target(
    snapshot: &WindowsInventorySnapshot,
    target: &CaptureTarget,
) -> Result<(NativeCaptureTarget, Option<Crop>), WindowsRecordingError> {
    let (target, crop) = if let CaptureTarget::Region(region) = target {
        let (display, crop) = snapshot
            .inventory()
            .displays
            .iter()
            .find_map(|display| {
                Crop::on_display(*region, display.bounds).map(|crop| (display, crop))
            })
            .ok_or_else(|| {
                WindowsRecordingError::new(
                    "choose recording region",
                    "the entire region must be on one display",
                )
            })?;
        (
            CaptureTarget::Display(display.id),
            Some(crop.for_encoder()?),
        )
    } else {
        (target.clone(), None)
    };
    let native_target = NativeCaptureTarget::resolve(snapshot, &target).map_err(|error| {
        WindowsRecordingError::new("choose recording target", error.to_string())
    })?;
    Ok((native_target, crop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_desktop_origin_and_odd_sizes_never_expand_capture() {
        let display = PhysicalRect::new(-2000, -50, 1920, 1080).unwrap();
        let region = PhysicalRect::new(-2000, -20, 1919, 51).unwrap();
        let crop = Crop::on_display(region, display)
            .unwrap()
            .for_encoder()
            .unwrap();
        assert_eq!(
            crop,
            Crop {
                x: 0,
                y: 30,
                width: 1918,
                height: 50
            }
        );
        let cross_display = PhysicalRect::new(-100, -20, 120, 51).unwrap();
        assert!(Crop::on_display(cross_display, display).is_none());
    }

    #[test]
    fn dropping_controls_does_not_cancel_a_requested_stop() {
        let shared = Arc::new(Shared::default());
        let recording = WindowsRecording {
            shared: Arc::clone(&shared),
        };
        assert!(recording.pause().is_err());
        recording.stop().unwrap();
        drop(recording);
        assert_eq!(shared.lock().command, Command::Stop);
    }

    #[test]
    fn output_and_countdown_are_validated_before_worker_start() {
        let config = WindowsRecordingConfig::default();
        assert!(validate_config(Path::new("test.MP4"), &config).is_ok());
        assert!(validate_config(Path::new("test.txt"), &config).is_err());
        assert!(
            validate_config(
                Path::new("test.mp4"),
                &config.with_countdown(Duration::from_secs(1))
            )
            .is_err()
        );
    }

    #[test]
    fn microphone_and_system_muting_are_independent_and_stop_closes_controls() {
        let shared = Arc::new(Shared::new(&WindowsRecordingConfig::default()));
        let recording = WindowsRecording { shared };
        assert!(recording.audio_status().microphone_muted);
        assert!(!recording.audio_status().system_muted);
        recording.set_mic_muted(false).unwrap();
        assert!(!recording.audio_status().microphone_muted);
        assert!(!recording.audio_status().system_muted);
        recording.set_system_muted(true).unwrap();
        assert!(!recording.audio_status().microphone_muted);
        assert!(recording.audio_status().system_muted);
        recording.stop().unwrap();
        assert!(recording.set_system_muted(false).is_err());
        assert!(recording.set_mic_muted(true).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_devices_are_marked_muted_without_affecting_the_other_source() {
        let shared = Arc::new(Shared::new(
            &WindowsRecordingConfig::default().with_audio(true, true),
        ));
        let recording = WindowsRecording {
            shared: Arc::clone(&shared),
        };
        shared.set_audio_available(AudioSource::Microphone, false);
        shared.set_audio_available(AudioSource::System, true);
        assert!(recording.audio_status().microphone_muted);
        assert!(!recording.audio_status().microphone_available);
        assert!(recording.audio_status().system_sound_available);
        assert!(!recording.audio_status().system_muted);
        assert!(recording.set_mic_muted(false).is_err());
        assert!(recording.set_system_muted(true).is_ok());
    }
}
