//! One broker-owned recording session. Capture, encoding and file publication stay on the
//! Windows recording worker. The broker advances the domain state from acknowledged backend
//! transitions and only wakes periodically while a recording session exists.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use runeshot_app::{
    RecordingCodec, RecordingEncoder, RecordingFrameRate, RecordingPreferences, RecordingQuality,
};
use runeshot_capture::{CaptureTarget, PhysicalRect};
use runeshot_domain::{
    CountdownDuration, RecordingAction, RecordingFailure, RecordingFailureCode, RecordingSessionId,
    RecordingStateKind, RecordingStateMachine, StartMode,
};
#[cfg(windows)]
use runeshot_platform_windows::WindowsRecordingOutline;
use runeshot_platform_windows::{
    RecordingAudioStatus, RecordingCodec as PlatformCodec, RecordingEncoder as PlatformEncoder,
    RecordingFps, RecordingQuality as PlatformQuality, WindowsInventorySnapshot, WindowsRecording,
    WindowsRecordingConfig, WindowsRecordingStatus,
};
use runeshot_ui::recording_controller::{
    AudioControl, AudioControls, ControllerStatus, RecordingIntent,
};

const CONTROLLER_TIMEOUT: Duration = Duration::from_secs(2);
const TRANSITION_POLL: Duration = Duration::from_millis(50);
const ELAPSED_POLL: Duration = Duration::from_millis(200);

struct RecordingRequest {
    snapshot: WindowsInventorySnapshot,
    target: CaptureTarget,
    destination: PathBuf,
    config: WindowsRecordingConfig,
    #[cfg(windows)]
    outline_bounds: PhysicalRect,
}

enum Backend {
    Waiting(Box<RecordingRequest>),
    Active(WindowsRecording),
}

pub(crate) enum ControllerAvailability {
    Pending,
    CaptureExcluded,
    Unavailable(String),
}

pub(crate) enum RecordingUpdate {
    Controller(ControllerStatus, AudioControls),
    Finished { path: PathBuf, auto_saved: bool },
    Cancelled,
    Failed(String),
}

pub(crate) struct RecordingSession {
    pub(crate) id: RecordingSessionId,
    pub(crate) capture_display: rune::DisplayTarget,
    backend: Option<Backend>,
    lifecycle: RecordingStateMachine,
    countdown: Option<CountdownDuration>,
    countdown_deadline: Option<Instant>,
    controller_deadline: Instant,
    next_poll: Instant,
    last_status: ControllerStatus,
    audio: AudioControls,
    auto_saved: bool,
    #[cfg(windows)]
    outline: Option<WindowsRecordingOutline>,
    in_flight: Option<RecordingIntent>,
}

impl RecordingSession {
    pub(crate) fn new(
        snapshot: WindowsInventorySnapshot,
        target: CaptureTarget,
        outline_bounds: PhysicalRect,
        capture_display: rune::DisplayTarget,
        countdown_seconds: u8,
        preferences: &RecordingPreferences,
        now: Instant,
    ) -> Result<Self, String> {
        let id = RecordingSessionId::new();
        let countdown = match countdown_seconds {
            0 => None,
            3 | 5 => Some(
                CountdownDuration::new(u32::from(countdown_seconds) * 1_000)
                    .expect("fixed countdown durations are valid"),
            ),
            _ => return Err("Choose an Off, 3 second, or 5 second recording countdown.".to_owned()),
        };
        #[cfg(not(windows))]
        let _ = outline_bounds;
        let request = RecordingRequest {
            snapshot,
            target,
            destination: recording_path(preferences)?,
            config: recording_config(preferences).with_countdown(
                countdown.map_or(Duration::ZERO, |value| {
                    Duration::from_millis(u64::from(value.milliseconds()))
                }),
            ),
            #[cfg(windows)]
            outline_bounds,
        };
        Ok(Self {
            id,
            capture_display,
            backend: Some(Backend::Waiting(Box::new(request))),
            lifecycle: RecordingStateMachine::new(),
            countdown,
            countdown_deadline: None,
            controller_deadline: now + CONTROLLER_TIMEOUT,
            next_poll: now,
            last_status: ControllerStatus::Starting,
            audio: AudioControls::default(),
            auto_saved: preferences.auto_save,
            #[cfg(windows)]
            outline: None,
            in_flight: None,
        })
    }

    pub(crate) fn time_until_poll(&self, now: Instant) -> Duration {
        self.next_poll.saturating_duration_since(now)
    }

    pub(crate) fn waiting_for_controller(&self) -> bool {
        matches!(self.backend, Some(Backend::Waiting(_)))
    }

    pub(crate) fn request(
        &mut self,
        id: RecordingSessionId,
        intent: RecordingIntent,
        now: Instant,
    ) -> Result<(), String> {
        if id != self.id || self.in_flight == Some(RecordingIntent::Cancel) {
            return Ok(());
        }
        let state = self.lifecycle.state().kind();
        if self.lifecycle.state().is_terminal() || state == RecordingStateKind::Finalizing {
            return Ok(());
        }
        let result = match self.backend.as_ref() {
            Some(Backend::Active(backend)) => match intent {
                RecordingIntent::MuteMicrophone(muted) => {
                    backend
                        .set_mic_muted(muted)
                        .map_err(|error| error.to_string())?;
                    self.next_poll = now;
                    return Ok(());
                }
                RecordingIntent::MuteSystemSound(muted) => {
                    backend
                        .set_system_muted(muted)
                        .map_err(|error| error.to_string())?;
                    self.next_poll = now;
                    return Ok(());
                }
                RecordingIntent::Pause
                    if state == RecordingStateKind::Recording && self.in_flight.is_none() =>
                {
                    backend.pause()
                }
                RecordingIntent::Resume
                    if state == RecordingStateKind::Paused && self.in_flight.is_none() =>
                {
                    backend.resume()
                }
                RecordingIntent::Stop
                    if matches!(
                        state,
                        RecordingStateKind::Recording | RecordingStateKind::Paused
                    ) =>
                {
                    backend.stop()
                }
                RecordingIntent::Cancel => backend.cancel(),
                _ => return Ok(()),
            },
            Some(Backend::Waiting(_)) if intent == RecordingIntent::Cancel => {
                self.backend = None;
                self.in_flight = Some(intent);
                self.next_poll = now;
                return Ok(());
            }
            _ => return Ok(()),
        };
        result.map_err(|error| error.to_string())?;
        self.in_flight = Some(intent);
        if intent == RecordingIntent::Stop {
            self.transition(RecordingAction::Stop);
        }
        #[cfg(windows)]
        if matches!(intent, RecordingIntent::Stop | RecordingIntent::Cancel) {
            self.outline = None;
        }
        self.next_poll = now;
        Ok(())
    }

    pub(crate) fn poll(
        &mut self,
        now: Instant,
        controller: ControllerAvailability,
    ) -> Option<RecordingUpdate> {
        if now < self.next_poll {
            return None;
        }
        self.next_poll = now + TRANSITION_POLL;
        #[cfg(windows)]
        if let Some(outline) = &mut self.outline
            && let Err(error) = outline.refresh()
        {
            eprintln!("ReClip recording outline could not be updated: {error}");
            self.outline = None;
        }
        match self.backend.as_ref() {
            Some(Backend::Waiting(_)) => self.poll_controller(now, controller),
            Some(Backend::Active(backend)) => {
                let status = backend.status();
                let audio = backend.audio_status();
                let controls = if matches!(status, WindowsRecordingStatus::Starting)
                    && !audio.microphone_available
                    && !audio.system_sound_available
                {
                    AudioControls::default()
                } else {
                    audio_controls(audio)
                };
                self.poll_backend_with_audio(now, status, controls)
            }
            None => {
                self.transition(RecordingAction::Cancel);
                Some(RecordingUpdate::Cancelled)
            }
        }
    }

    fn poll_controller(
        &mut self,
        now: Instant,
        controller: ControllerAvailability,
    ) -> Option<RecordingUpdate> {
        match controller {
            ControllerAvailability::CaptureExcluded => {}
            ControllerAvailability::Pending if now < self.controller_deadline => return None,
            ControllerAvailability::Pending => {
                return Some(
                    self.fail("Timed out waiting for capture exclusion on the recording controls."),
                );
            }
            ControllerAvailability::Unavailable(message) => return Some(self.fail(message)),
        }
        let Some(Backend::Waiting(request)) = self.backend.take() else {
            unreachable!("the controller only starts a waiting recording");
        };
        #[cfg(windows)]
        let outline = WindowsRecordingOutline::show(
            &request.snapshot,
            &request.target,
            request.outline_bounds,
        );
        let started = WindowsRecording::start(
            &request.snapshot,
            &request.target,
            request.destination,
            request.config,
        );
        match started {
            Ok(backend) => {
                #[cfg(windows)]
                match outline {
                    Ok(outline) => self.outline = Some(outline),
                    Err(error) => {
                        eprintln!("ReClip could not show the recording outline: {error}");
                    }
                }
                self.backend = Some(Backend::Active(backend));
                if let Some(countdown) = self.countdown {
                    self.transition(RecordingAction::Start(StartMode::Countdown(countdown)));
                    self.countdown_deadline =
                        Some(now + Duration::from_millis(u64::from(countdown.milliseconds())));
                }
                self.poll_backend_with_audio(now, WindowsRecordingStatus::Starting, self.audio)
            }
            Err(error) => Some(self.fail(error.to_string())),
        }
    }

    fn poll_backend_with_audio(
        &mut self,
        now: Instant,
        status: WindowsRecordingStatus,
        audio: AudioControls,
    ) -> Option<RecordingUpdate> {
        let status = match status {
            WindowsRecordingStatus::Finished { path } => {
                self.transition(RecordingAction::Finalize);
                return Some(RecordingUpdate::Finished {
                    path,
                    auto_saved: self.auto_saved,
                });
            }
            WindowsRecordingStatus::Cancelled => {
                self.transition(RecordingAction::Cancel);
                return Some(RecordingUpdate::Cancelled);
            }
            WindowsRecordingStatus::Failed(error) => return Some(self.fail(error.to_string())),
            _ if self.in_flight == Some(RecordingIntent::Cancel) => return None,
            _ if self.lifecycle.state().kind() == RecordingStateKind::Finalizing => {
                ControllerStatus::Finalizing
            }
            WindowsRecordingStatus::Starting => self.starting_status(now),
            WindowsRecordingStatus::Recording { elapsed } => {
                match self.lifecycle.state().kind() {
                    RecordingStateKind::Ready => {
                        self.transition(RecordingAction::Start(StartMode::Instant));
                    }
                    RecordingStateKind::Countdown => {
                        self.transition(RecordingAction::CountdownElapsed);
                    }
                    RecordingStateKind::Paused => {
                        self.transition(RecordingAction::Resume);
                        self.in_flight = None;
                    }
                    _ => {}
                }
                ControllerStatus::Recording {
                    elapsed: Duration::from_secs(elapsed.as_secs()),
                }
            }
            WindowsRecordingStatus::Paused { elapsed } => {
                if self.lifecycle.state().kind() == RecordingStateKind::Recording {
                    self.transition(RecordingAction::Pause);
                    self.in_flight = None;
                }
                ControllerStatus::Paused {
                    elapsed: Duration::from_secs(elapsed.as_secs()),
                }
            }
            WindowsRecordingStatus::Finalizing => {
                self.transition(RecordingAction::Stop);
                ControllerStatus::Finalizing
            }
        };
        if self.in_flight.is_none()
            && matches!(
                status,
                ControllerStatus::Recording { .. } | ControllerStatus::Paused { .. }
            )
        {
            self.next_poll = now + ELAPSED_POLL;
        }
        if self.last_status == status && self.audio == audio {
            return None;
        }
        self.last_status = status;
        self.audio = audio;
        Some(RecordingUpdate::Controller(status, audio))
    }

    fn starting_status(&self, now: Instant) -> ControllerStatus {
        let remaining = self.countdown_deadline.map_or(Duration::ZERO, |deadline| {
            deadline.saturating_duration_since(now)
        });
        let remaining_secs = u8::try_from(remaining.as_millis().div_ceil(1_000))
            .expect("recording countdown fits u8 seconds");
        if remaining_secs == 0 {
            ControllerStatus::Starting
        } else {
            ControllerStatus::Countdown { remaining_secs }
        }
    }

    fn transition(&mut self, action: RecordingAction) {
        // Backend acks can skip intermediate states between polls. The domain machine remains
        // authoritative for deciding which commands are valid and for rejecting stale actions.
        let _missed_ack = self.lifecycle.apply(action);
    }

    fn fail(&mut self, message: impl Into<String>) -> RecordingUpdate {
        let message = message.into();
        self.transition(RecordingAction::Fail(RecordingFailure::new(
            RecordingFailureCode::Unknown,
            message.clone(),
        )));
        RecordingUpdate::Failed(message)
    }
}

pub(crate) fn video_output_folder(folder: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(folder) = folder {
        return Ok(folder.to_path_buf());
    }
    let profile = crate::verification::output_profile()
        .ok_or_else(|| "Could not locate your Videos folder for the recording.".to_owned())?;
    Ok(profile.join("Videos").join("ReClip"))
}

pub(crate) fn recording_work_folder(preferences: &RecordingPreferences) -> Result<PathBuf, String> {
    if preferences.auto_save {
        video_output_folder(preferences.folder.as_deref())
    } else {
        Ok(std::env::temp_dir()
            .join("ReClip")
            .join("PendingRecordings"))
    }
}

fn recording_path(preferences: &RecordingPreferences) -> Result<PathBuf, String> {
    let folder = recording_work_folder(preferences)?;
    // A rapid restart or a clock adjustment can revisit the same centisecond.
    for _ in 0..16 {
        let path = folder.join(format!(
            "{}.mp4",
            runeshot_platform_windows::recording_stem()?
        ));
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(path);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("Could not allocate a unique recording name. Please try again.".to_owned())
}

fn recording_config(preferences: &RecordingPreferences) -> WindowsRecordingConfig {
    WindowsRecordingConfig::default()
        .with_audio(preferences.microphone, preferences.system_sound)
        .with_microphone_device(preferences.microphone_device.clone())
        .with_fps(match preferences.fps {
            RecordingFrameRate::Fps30 => RecordingFps::Fps30,
            RecordingFrameRate::Fps60 => RecordingFps::Fps60,
        })
        .with_codec(match preferences.codec {
            RecordingCodec::H264 => PlatformCodec::H264,
            RecordingCodec::Hevc => PlatformCodec::Hevc,
        })
        .with_encoder(match preferences.encoder {
            RecordingEncoder::Hardware => PlatformEncoder::Hardware,
            RecordingEncoder::Software => PlatformEncoder::Software,
        })
        .with_quality(match preferences.quality {
            RecordingQuality::Balanced => PlatformQuality::Balanced,
            RecordingQuality::High => PlatformQuality::High,
            RecordingQuality::Compact => PlatformQuality::Compact,
        })
}

fn audio_controls(status: RecordingAudioStatus) -> AudioControls {
    let control = |available, muted| match (available, muted) {
        (false, _) => AudioControl::Unavailable,
        (true, true) => AudioControl::Muted,
        (true, false) => AudioControl::Enabled,
    };
    AudioControls {
        microphone: control(status.microphone_available, status.microphone_muted),
        system_sound: control(status.system_sound_available, status.system_muted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulated_session(now: Instant) -> RecordingSession {
        RecordingSession {
            id: RecordingSessionId::new(),
            capture_display: rune::DisplayTarget::Primary,
            backend: None,
            lifecycle: RecordingStateMachine::new(),
            countdown: None,
            countdown_deadline: None,
            controller_deadline: now + CONTROLLER_TIMEOUT,
            next_poll: now,
            last_status: ControllerStatus::Starting,
            audio: AudioControls::default(),
            auto_saved: true,
            #[cfg(windows)]
            outline: None,
            in_flight: None,
        }
    }

    impl RecordingSession {
        fn poll_backend(
            &mut self,
            now: Instant,
            status: WindowsRecordingStatus,
        ) -> Option<RecordingUpdate> {
            self.poll_backend_with_audio(now, status, AudioControls::default())
        }
    }

    #[test]
    fn reports_recording_after_first_frame_and_elapsed_at_display_precision() {
        let now = Instant::now();
        let mut active = simulated_session(now);
        assert!(
            active
                .poll_backend(now, WindowsRecordingStatus::Starting)
                .is_none()
        );
        assert_eq!(active.lifecycle.state().kind(), RecordingStateKind::Ready);
        let first_frame = active.poll_backend(
            now,
            WindowsRecordingStatus::Recording {
                elapsed: Duration::from_millis(25),
            },
        );
        assert!(matches!(
            first_frame,
            Some(RecordingUpdate::Controller(ControllerStatus::Recording { elapsed }, _))
                if elapsed.is_zero()
        ));
        assert_eq!(
            active.lifecycle.state().kind(),
            RecordingStateKind::Recording
        );
        assert!(
            active
                .poll_backend(
                    now,
                    WindowsRecordingStatus::Recording {
                        elapsed: Duration::from_millis(999)
                    },
                )
                .is_none()
        );
    }

    #[test]
    fn preserves_typed_pause_and_resume_acknowledgements() {
        let now = Instant::now();
        let mut active = simulated_session(now);
        let elapsed = Duration::from_secs(8);
        let _started = active.poll_backend(now, WindowsRecordingStatus::Recording { elapsed });
        active.in_flight = Some(RecordingIntent::Pause);
        assert!(
            active
                .poll_backend(now, WindowsRecordingStatus::Recording { elapsed })
                .is_none()
        );
        assert_eq!(active.in_flight, Some(RecordingIntent::Pause));
        assert!(matches!(
            active.poll_backend(now, WindowsRecordingStatus::Paused { elapsed }),
            Some(RecordingUpdate::Controller(
                ControllerStatus::Paused { .. },
                _
            ))
        ));
        assert_eq!(active.lifecycle.state().kind(), RecordingStateKind::Paused);
        assert_eq!(active.in_flight, None);
        active.in_flight = Some(RecordingIntent::Resume);
        assert!(matches!(
            active.poll_backend(now, WindowsRecordingStatus::Recording { elapsed }),
            Some(RecordingUpdate::Controller(
                ControllerStatus::Recording { .. },
                _
            ))
        ));
        assert_eq!(
            active.lifecycle.state().kind(),
            RecordingStateKind::Recording
        );
        assert_eq!(active.in_flight, None);
    }

    #[test]
    fn shows_finalizing_until_the_backend_has_published_the_path() {
        let now = Instant::now();
        let mut active = simulated_session(now);
        let elapsed = Duration::from_secs(8);
        let _started = active.poll_backend(now, WindowsRecordingStatus::Recording { elapsed });
        active.transition(RecordingAction::Stop);
        assert!(matches!(
            active.poll_backend(now, WindowsRecordingStatus::Recording { elapsed }),
            Some(RecordingUpdate::Controller(ControllerStatus::Finalizing, _))
        ));
        let path = PathBuf::from("recording.mp4");
        assert!(matches!(
            active.poll_backend(now, WindowsRecordingStatus::Finished { path: path.clone() }),
            Some(RecordingUpdate::Finished { path: actual, auto_saved: true }) if actual == path
        ));
        assert_eq!(
            active.lifecycle.state().kind(),
            RecordingStateKind::Completed
        );
    }

    #[test]
    fn countdown_transitions_from_starting_only_after_a_frame() {
        let now = Instant::now();
        let mut active = simulated_session(now);
        active.transition(RecordingAction::Start(StartMode::Countdown(
            CountdownDuration::new(3_000).unwrap(),
        )));
        active.countdown_deadline = Some(now + Duration::from_secs(3));
        assert_eq!(
            active.starting_status(now),
            ControllerStatus::Countdown { remaining_secs: 3 }
        );
        assert_eq!(
            active.starting_status(now + Duration::from_secs(3)),
            ControllerStatus::Starting
        );
        assert_eq!(
            active.lifecycle.state().kind(),
            RecordingStateKind::Countdown
        );
        let _started = active.poll_backend(
            now,
            WindowsRecordingStatus::Recording {
                elapsed: Duration::ZERO,
            },
        );
        assert_eq!(
            active.lifecycle.state().kind(),
            RecordingStateKind::Recording
        );
    }

    #[test]
    fn audio_updates_repaint_even_when_elapsed_seconds_are_unchanged() {
        let now = Instant::now();
        let mut active = simulated_session(now);
        let status = WindowsRecordingStatus::Recording {
            elapsed: Duration::from_millis(250),
        };
        active.in_flight = Some(RecordingIntent::Pause);
        let first = audio_controls(RecordingAudioStatus {
            microphone_available: true,
            system_sound_available: false,
            microphone_muted: false,
            system_muted: true,
        });
        let changed = AudioControls {
            microphone: AudioControl::Muted,
            ..first
        };
        assert!(matches!(first.system_sound, AudioControl::Unavailable));
        assert!(
            matches!(active.poll_backend_with_audio(now, status.clone(), first), Some(RecordingUpdate::Controller(_, audio)) if audio == first)
        );
        assert!(
            matches!(active.poll_backend_with_audio(now, status.clone(), changed), Some(RecordingUpdate::Controller(_, audio)) if audio == changed)
        );
        assert!(
            active
                .poll_backend_with_audio(now, status, changed)
                .is_none()
        );
        assert_eq!(active.in_flight, Some(RecordingIntent::Pause));
    }

    #[cfg(windows)]
    #[test]
    fn recording_preferences_configure_capture_and_keep_pending_output_out_of_autosave() {
        let folder = std::env::temp_dir().join("custom-recordings");
        let mut preferences = RecordingPreferences {
            auto_save: true,
            folder: Some(folder.clone()),
            microphone: true,
            microphone_device: Some("test-mic-id".to_owned()),
            system_sound: false,
            fps: RecordingFrameRate::Fps60,
            codec: RecordingCodec::Hevc,
            encoder: RecordingEncoder::Software,
            quality: RecordingQuality::Compact,
        };
        let manual = WindowsRecordingConfig::default()
            .with_audio(true, false)
            .with_microphone_device(Some("test-mic-id".to_owned()))
            .with_fps(RecordingFps::Fps60)
            .with_codec(PlatformCodec::Hevc)
            .with_encoder(PlatformEncoder::Software)
            .with_quality(PlatformQuality::Compact);
        assert_eq!(recording_config(&preferences), manual);
        assert_eq!(
            recording_path(&preferences).unwrap().parent(),
            Some(folder.as_path())
        );
        preferences.auto_save = false;
        let path = recording_path(&preferences).unwrap();
        assert_eq!(
            path.parent().unwrap().file_name().unwrap(),
            "PendingRecordings"
        );
        let parts: Vec<_> = path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .split('-')
            .collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "ReClip");
        for part in &parts[1..] {
            assert_eq!(part.len(), 8);
            assert!(part.bytes().all(|byte| byte.is_ascii_digit()));
        }
        assert_eq!(path.extension().unwrap(), "mp4");
    }
}
