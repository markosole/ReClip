//! Native recording worker. Every WGC, D3D11, and Media Foundation object is released before
//! a terminal result escapes to the caller.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, ID3D11Multithread,
};
use ::windows::Win32::Media::MediaFoundation::{
    MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
};
use ::windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
use ::windows::core::{Interface, PCWSTR};

use crate::still_capture::{
    NativeCaptureTarget,
    native::{DeviceBundle, RoApartment, create_d3d_device_with_flags},
};

use super::{
    AudioSource, Command, Crop, RecordingFrameStats, RecordingMicrophone, Shared,
    WindowsRecordingConfig, WindowsRecordingError, WindowsRecordingStatus,
};

#[path = "audio.rs"]
mod audio;
#[path = "encoder.rs"]
mod encoder;
#[cfg(test)]
#[path = "outline_test.rs"]
mod outline_test;
#[cfg(test)]
#[path = "perf_test.rs"]
mod perf_test;
#[path = "stream.rs"]
mod stream;

use audio::CaptureAudio;
use encoder::Encoder;
use stream::Stream;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(8);
const PAUSED_POLL_INTERVAL: Duration = Duration::from_millis(250);

pub(super) fn recording_microphones() -> Result<Vec<RecordingMicrophone>, WindowsRecordingError> {
    let _apartment = RoApartment::initialize().map_err(|error| {
        WindowsRecordingError::new("initialize microphone enumeration", error.to_string())
    })?;
    windows_result("list microphones", audio::recording_microphones())
}

pub(super) fn open_capture_border_settings() -> Result<(), WindowsRecordingError> {
    use ::windows::Win32::UI::Shell::ShellExecuteW;
    use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use ::windows::core::{PCWSTR, w};

    // SAFETY: this launches one fixed Windows Settings page through the shell.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:privacy-graphicscapturewithoutborder"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err(WindowsRecordingError::new(
            "open capture border settings",
            "Windows could not open Screenshot borders",
        ));
    }
    Ok(())
}

pub(super) fn record(
    shared: &Shared,
    target: NativeCaptureTarget,
    crop: Option<Crop>,
    destination: &Path,
    config: &WindowsRecordingConfig,
) -> Result<bool, WindowsRecordingError> {
    if matches!(shared.command(), Command::Cancel | Command::Stop) {
        return Ok(false);
    }
    let countdown_started = Instant::now();
    let trace = std::env::var_os("RUNESHOT_RECORDING_TRACE").is_some_and(|value| value == "1");
    trace_stage(trace, countdown_started, "worker start");
    let _apartment = RoApartment::initialize().map_err(|error| {
        WindowsRecordingError::new("initialize recording apartment", error.to_string())
    })?;
    let _foundation = Foundation::start()?;
    trace_stage(trace, countdown_started, "Media Foundation started");
    let devices = create_recording_device()?;
    trace_stage(trace, countdown_started, "D3D11 video device ready");
    let stream = Stream::prepare(target, crop, &devices, config.cursor_visible)?;
    trace_stage(trace, countdown_started, "WGC item and device prepared");
    if matches!(shared.command(), Command::Cancel | Command::Stop) {
        return Ok(false);
    }
    let output = Output::reserve(destination)?;
    let fps = config.fps.value();
    let mut audio = CaptureAudio::open(shared, config.microphone_device.as_deref());
    audio.prepare_enabled(shared);
    trace_stage(trace, countdown_started, "WASAPI endpoints checked");
    let mut encoder = match Encoder::open(
        &output.temporary,
        &devices.d3d,
        &devices.context,
        stream.crop,
        config,
        audio.has_endpoints(),
    ) {
        Err(error) if error.operation == "configure AAC track" => {
            if trace {
                eprintln!("RuneShot AAC unavailable, retrying video only: {error}");
            }
            // A Media Foundation writer cannot remove an incomplete track. It was dropped
            // with its partial MP4, so re-open the reserved output for video only.
            audio.disable(shared);
            Encoder::open(
                &output.temporary,
                &devices.d3d,
                &devices.context,
                stream.crop,
                config,
                false,
            )?
        }
        result => result?,
    };
    trace_stage(trace, countdown_started, "MP4 encoder ready");

    loop {
        if matches!(shared.command(), Command::Cancel | Command::Stop) {
            return Ok(false);
        }
        let remaining = config.countdown.saturating_sub(countdown_started.elapsed());
        if remaining.is_zero() {
            break;
        }
        shared.wait(Command::Run, remaining);
    }
    audio.prepare_enabled(shared);
    stream.start()?;
    trace_stage(trace, countdown_started, "WGC session started");

    let Some(frame_stats) = record_frames(
        shared,
        &stream,
        &devices,
        &mut encoder,
        &mut audio,
        fps,
        trace,
    )?
    else {
        return Ok(false);
    };
    shared.set_status(WindowsRecordingStatus::Finalizing);
    drop(stream);
    drop(audio);
    trace_stage(trace, countdown_started, "WGC and WASAPI closed");
    encoder.finalize()?;
    trace_stage(trace, countdown_started, "MP4 encoder finalized");
    output.publish(destination)?;
    #[cfg(test)]
    {
        shared.lock().frame_stats = frame_stats;
    }
    if trace || frame_stats.late > 0 || frame_stats.backpressure > 0 {
        eprintln!(
            "RuneShot recording submitted {} frames, skipped {} late deadlines, and dropped {} frames under backpressure",
            frame_stats.written, frame_stats.late, frame_stats.backpressure
        );
    }
    Ok(true)
}

fn create_recording_device() -> Result<DeviceBundle, WindowsRecordingError> {
    let devices = windows_result(
        "create D3D11 video device",
        create_d3d_device_with_flags(
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ),
    )?;
    let multithread = windows_result(
        "query D3D11 multithread protection",
        devices.context.cast::<ID3D11Multithread>(),
    )?;
    // SAFETY: the newly created recording device is exclusively owned at this point. Turn on
    // serialization before media workers begin accessing its shared immediate context.
    let _ = unsafe { multithread.SetMultithreadProtected(true) };
    Ok(devices)
}

fn record_frames(
    shared: &Shared,
    stream: &Stream,
    devices: &DeviceBundle,
    encoder: &mut Encoder,
    audio: &mut CaptureAudio,
    fps: u32,
    trace: bool,
) -> Result<Option<RecordingFrameStats>, WindowsRecordingError> {
    let started = Instant::now();
    let mut cadence = FrameCadence::new(fps, started);
    let mut timeline = Timeline::default();
    let mut has_pixels = false;
    let mut last_timestamp = -1;
    let mut stats = RecordingFrameStats::default();
    let mut last_sample = started;
    loop {
        match shared.command() {
            Command::Cancel => return Ok(None),
            Command::Stop if last_timestamp < 0 => return Ok(None),
            Command::Stop => break,
            Command::Pause => {
                let elapsed = timeline.pause(started.elapsed());
                audio.pause(shared, ticks(elapsed));
                shared.set_status(WindowsRecordingStatus::Paused { elapsed });
                stream.discard_waiting_frames()?;
                shared.wait(Command::Pause, PAUSED_POLL_INTERVAL);
                continue;
            }
            Command::Run => {}
        }
        if timeline.resume(started.elapsed()) {
            stream.discard_waiting_frames()?;
            cadence.next = Instant::now();
            last_sample = cadence.next;
            let elapsed = timeline.elapsed(started.elapsed());
            audio.begin(shared, audio.clock(), ticks(elapsed));
            shared.set_status(WindowsRecordingStatus::Recording { elapsed });
        }
        let now = Instant::now();
        if let Some(remaining) = cadence
            .next
            .checked_duration_since(now)
            .filter(|duration| !duration.is_zero())
        {
            shared.wait(Command::Run, remaining);
            continue;
        }
        let overdue = cadence.advance(now);
        if has_pixels {
            stats.late = stats.late.saturating_add(overdue);
        }
        if stream.copy_latest(&devices.context, encoder.source_texture())? && !has_pixels {
            has_pixels = true;
            trace_stage(trace, started, "first WGC frame copied on GPU");
        }
        if !has_pixels {
            if started.elapsed() >= FIRST_FRAME_TIMEOUT {
                // SAFETY: query the live D3D device to distinguish timeout from removal.
                windows_result("inspect recording GPU", unsafe {
                    devices.d3d.GetDeviceRemovedReason()
                })?;
                return Err(WindowsRecordingError::new(
                    "start recording",
                    "the target did not provide a frame",
                ));
            }
            continue;
        }
        let at = started.elapsed();
        let stamp = ticks(timeline.elapsed(at)).max(last_timestamp + 1);
        let initial_audio_clock = if last_timestamp < 0 {
            audio.clock()
        } else {
            None
        };
        if encoder.write(stamp, ticks(cadence.period))? {
            if last_timestamp < 0 {
                trace_stage(trace, started, "first GPU sample submitted to MF");
                audio.begin(shared, initial_audio_clock, stamp);
            }
            last_sample = Instant::now();
            timeline.begin(at);
            last_timestamp = stamp;
            stats.written += 1;
            shared.set_status(WindowsRecordingStatus::Recording {
                elapsed: timeline.elapsed(at),
            });
        } else {
            stats.backpressure = stats.backpressure.saturating_add(1);
            check_encoder_progress(devices, last_sample)?;
        }
        if last_timestamp >= 0 {
            audio.collect(shared);
            audio.write_ready(encoder, last_timestamp, false)?;
        }
    }

    let media_end = last_timestamp + ticks(cadence.period);
    audio.pause(shared, media_end);
    audio.write_ready(encoder, media_end, true)?;
    Ok(Some(stats))
}

fn check_encoder_progress(
    devices: &DeviceBundle,
    last_sample: Instant,
) -> Result<(), WindowsRecordingError> {
    // SAFETY: a device loss can also make its three remaining samples unavailable.
    windows_result("inspect recording GPU", unsafe {
        devices.d3d.GetDeviceRemovedReason()
    })?;
    if last_sample.elapsed() >= FIRST_FRAME_TIMEOUT {
        return Err(WindowsRecordingError::new(
            "record video",
            "the encoder stopped releasing frame buffers",
        ));
    }
    Ok(())
}

struct FrameCadence {
    period: Duration,
    next: Instant,
}

impl FrameCadence {
    fn new(fps: u32, started: Instant) -> Self {
        Self {
            period: Duration::from_nanos(1_000_000_000 / u64::from(fps)),
            next: started,
        }
    }

    fn advance(&mut self, now: Instant) -> u64 {
        self.next += self.period;
        if self.next > now {
            return 0;
        }
        // Skip overdue ticks instead of queuing a burst after encoder or scheduler stalls.
        let overdue = (now - self.next).as_nanos() / self.period.as_nanos() + 1;
        self.next = now + self.period;
        u64::try_from(overdue).unwrap_or(u64::MAX)
    }
}

fn trace_stage(trace: bool, origin: Instant, stage: &str) {
    if trace {
        let elapsed = origin.elapsed();
        if std::env::var_os("RUNESHOT_RECORDING_TRACE_RESOURCES").is_some_and(|value| value == "1")
        {
            let metrics = crate::current_process_metrics();
            eprintln!(
                "RuneShot recording after {elapsed:?}: {stage} (private bytes {:?})",
                metrics.private_bytes
            );
        } else {
            eprintln!("RuneShot recording after {elapsed:?}: {stage}");
        }
    }
}

fn ticks(duration: Duration) -> i64 {
    i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX - 1)
}

#[derive(Default)]
struct Timeline {
    first: Option<Duration>,
    paused_at: Option<Duration>,
    discarded: Duration,
}

impl Timeline {
    fn begin(&mut self, now: Duration) {
        self.first.get_or_insert(now);
    }

    fn elapsed(&self, now: Duration) -> Duration {
        self.paused_at
            .unwrap_or(now)
            .saturating_sub(self.first.unwrap_or(now))
            .saturating_sub(self.discarded)
    }

    fn pause(&mut self, now: Duration) -> Duration {
        self.paused_at.get_or_insert(now);
        self.elapsed(now)
    }

    fn resume(&mut self, now: Duration) -> bool {
        let Some(paused_at) = self.paused_at.take() else {
            return false;
        };
        self.discarded += now.saturating_sub(paused_at);
        true
    }
}

struct Foundation;

impl Foundation {
    fn start() -> Result<Self, WindowsRecordingError> {
        // SAFETY: startup occurs once on this recording MTA and is paired with Drop on the same
        // worker after the sink writer and all its samples have been released.
        windows_result("initialize Media Foundation", unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
        })?;
        Ok(Self)
    }
}

impl Drop for Foundation {
    fn drop(&mut self) {
        // SAFETY: matches this guard's successful call to MFStartup.
        let _ = unsafe { MFShutdown() };
    }
}

struct Output {
    temporary: PathBuf,
    published: bool,
}

impl Output {
    fn reserve(destination: &Path) -> Result<Self, WindowsRecordingError> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|error| io_error("create recording directory", &error))?;
        if destination
            .try_exists()
            .map_err(|error| io_error("check recording destination", &error))?
        {
            return Err(WindowsRecordingError::new(
                "create recording output",
                "the destination already exists",
            ));
        }
        for _ in 0..16 {
            let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let temporary = parent.join(format!(
                ".runeshot-{}-{sequence}.partial",
                std::process::id()
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
            {
                Ok(_) => {
                    return Ok(Self {
                        temporary,
                        published: false,
                    });
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error("reserve incomplete recording", &error)),
            }
        }
        Err(WindowsRecordingError::new(
            "reserve incomplete recording",
            "unable to choose a unique temporary path",
        ))
    }

    fn publish(mut self, destination: &Path) -> Result<(), WindowsRecordingError> {
        let file = OpenOptions::new()
            .write(true)
            .open(&self.temporary)
            .map_err(|error| io_error("reopen finalized MP4", &error))?;
        if file
            .metadata()
            .map_err(|error| io_error("inspect finalized MP4", &error))?
            .len()
            == 0
        {
            return Err(WindowsRecordingError::new(
                "publish recording",
                "the finalized file is empty",
            ));
        }
        file.sync_all()
            .map_err(|error| io_error("flush finalized MP4", &error))?;
        drop(file);
        let source = wide_path(&self.temporary)?;
        let destination = wide_path(destination)?;
        // SAFETY: both NUL-terminated filenames stay live and refer to sibling paths. Omitting
        // MOVEFILE_REPLACE_EXISTING prevents overwriting if another process won the name race.
        windows_result("publish recording", unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(destination.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
        })?;
        self.published = true;
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

fn wide_path(path: &Path) -> Result<Vec<u16>, WindowsRecordingError> {
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err(WindowsRecordingError::new(
            "prepare recording path",
            "the path contains an interior NUL",
        ));
    }
    wide.push(0);
    Ok(wide)
}

fn windows_result<T>(
    operation: &'static str,
    result: ::windows::core::Result<T>,
) -> Result<T, WindowsRecordingError> {
    result.map_err(|error| WindowsRecordingError::new(operation, error.to_string()))
}

fn io_error(operation: &'static str, error: &std::io::Error) -> WindowsRecordingError {
    WindowsRecordingError::new(operation, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::windows::Win32::Foundation::HWND;
    use ::windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        TranslateMessage, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use ::windows::core::{HSTRING, w};
    use runeshot_capture::{CaptureTarget, WindowId};

    use crate::{
        RecordingCodec, RecordingEncoder, WindowsInventoryProvider, WindowsInventorySnapshot,
        WindowsRecording,
    };

    #[test]
    fn media_clock_starts_at_first_frame_and_omits_pause() {
        let mut clock = Timeline::default();
        assert_eq!(clock.elapsed(Duration::from_secs(4)), Duration::ZERO);
        clock.begin(Duration::from_secs(4));
        assert_eq!(clock.pause(Duration::from_secs(6)), Duration::from_secs(2));
        assert_eq!(clock.pause(Duration::from_secs(8)), Duration::from_secs(2));
        assert!(clock.resume(Duration::from_secs(10)));
        assert_eq!(
            clock.elapsed(Duration::from_secs(11)),
            Duration::from_secs(3)
        );
    }

    #[test]
    fn cadence_counts_missed_deadlines_without_queuing_a_catchup_burst() {
        let started = Instant::now();
        let mut cadence = FrameCadence::new(60, started);
        let period = cadence.period;
        assert_eq!(cadence.advance(started), 0);
        assert_eq!(cadence.next, started + period);
        let resumed = started + period * 4;
        assert_eq!(cadence.advance(resumed), 3);
        assert_eq!(cadence.next, resumed + period);
    }

    #[test]
    fn output_cleanup_preserves_existing_destination_after_rename_race() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "runeshot-publish-test-{}-{unique}",
            std::process::id()
        ));
        let destination = directory.join("test.mp4");
        let cancelled = Output::reserve(&destination).unwrap();
        let partial = cancelled.temporary.clone();
        drop(cancelled);
        assert!(!partial.exists());
        assert!(!destination.exists());

        let output = Output::reserve(&destination).unwrap();
        let partial = output.temporary.clone();
        fs::write(&partial, b"our staged data").unwrap();
        fs::write(&destination, b"already published").unwrap();
        assert!(output.publish(&destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"already published");
        assert!(!partial.exists());
        fs::remove_file(destination).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    #[ignore = "requires a live Windows D3D11/MF video device and an explicit output directory"]
    fn native_h264_encoder_smoke() {
        native_encoder_smoke("synthetic-encoder.mp4", &WindowsRecordingConfig::default());
    }

    #[test]
    #[ignore = "requires a live Windows D3D11/MF video device and an explicit output directory"]
    fn native_software_h264_encoder_smoke() {
        native_encoder_smoke(
            "synthetic-software-encoder.mp4",
            &WindowsRecordingConfig::default().with_encoder(RecordingEncoder::Software),
        );
    }

    #[test]
    #[ignore = "requires a system with a hardware HEVC Media Foundation encoder"]
    fn native_hevc_encoder_smoke() {
        native_encoder_smoke(
            "synthetic-hevc-encoder.mp4",
            &WindowsRecordingConfig::default().with_codec(RecordingCodec::Hevc),
        );
    }

    fn native_encoder_smoke(filename: &str, config: &WindowsRecordingConfig) {
        let destination = PathBuf::from(
            std::env::var_os("RUNESHOT_RECORDING_SMOKE_DIR")
                .expect("set the smoke output directory"),
        )
        .join(filename);
        let _apartment = RoApartment::initialize().unwrap();
        let _foundation = Foundation::start().unwrap();
        let devices = create_recording_device().unwrap();
        let output = Output::reserve(&destination).unwrap();
        let crop = Crop {
            x: 0,
            y: 0,
            width: 320,
            height: 240,
        };
        let mut encoder = Encoder::open(
            &output.temporary,
            &devices.d3d,
            &devices.context,
            crop,
            config,
            true,
        )
        .unwrap();
        let mut pixels = vec![0; 320 * 240 * 4];
        let mut written = 0;
        for index in 0_u8..30 {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = [index.saturating_mul(4), 82, 248, 255];
            }
            // SAFETY: the bytes hold one tight 320 × 240 BGRA image for the owned fixture texture;
            // UpdateSubresource snapshots the supplied bytes before returning.
            unsafe {
                devices.context.UpdateSubresource(
                    encoder.source_texture(),
                    0,
                    None,
                    pixels.as_ptr().cast(),
                    320 * 4,
                    0,
                );
            };
            if encoder
                .write(i64::from(index) * 10_000_000 / 30, 10_000_000 / 30)
                .unwrap()
            {
                written += 1;
            }
            let pcm = [[1200, -1200]; 1600];
            encoder
                .write_audio(i64::from(index) * 10_000_000 / 30, 10_000_000 / 30, &pcm)
                .unwrap();
            std::thread::sleep(Duration::from_millis(34));
        }
        assert!(written >= 25, "encoder accepted only {written} samples");
        encoder.finalize().unwrap();
        output.publish(&destination).unwrap();
        assert!(destination.metadata().unwrap().len() > 1_000);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and captures only its own fixture window"]
    fn native_wgc_record_pause_resume_and_publish() {
        let destination = PathBuf::from(
            std::env::var_os("RUNESHOT_RECORDING_SMOKE_DIR")
                .expect("set the smoke output directory"),
        )
        .join("wgc-fixture.mp4");
        let (_window, snapshot, id) = owned_fixture("RuneShot recording smoke fixture");
        let recording = WindowsRecording::start(
            &snapshot,
            &CaptureTarget::Window(id),
            destination.clone(),
            WindowsRecordingConfig::default().with_audio(false, false),
        )
        .unwrap();
        wait_for(
            &recording,
            |status| matches!(status, WindowsRecordingStatus::Recording { elapsed } if *elapsed >= Duration::from_millis(600)),
        );
        recording.pause().unwrap();
        let paused = wait_for(&recording, |status| {
            matches!(status, WindowsRecordingStatus::Paused { .. })
        });
        std::thread::sleep(Duration::from_millis(750));
        assert_eq!(recording.status(), paused);
        recording.resume().unwrap();
        wait_for(
            &recording,
            |status| matches!(status, WindowsRecordingStatus::Recording { elapsed } if *elapsed >= Duration::from_millis(1200)),
        );
        recording.stop().unwrap();
        assert_eq!(
            wait_for(&recording, |status| matches!(
                status,
                WindowsRecordingStatus::Finished { .. }
            )),
            WindowsRecordingStatus::Finished {
                path: destination.clone()
            }
        );
        assert!(destination.metadata().unwrap().len() > 1_000);
    }

    #[test]
    #[ignore = "records an owned WGC window and plays a quiet stereo test tone"]
    fn native_wgc_records_a_stereo_reference_signal_to_mp4() {
        use super::audio::tests::TestTone;

        let destination = PathBuf::from(
            std::env::var_os("RUNESHOT_RECORDING_SMOKE_DIR")
                .expect("set the smoke output directory"),
        )
        .join("wgc-audio-reference.mp4");
        let (_window, snapshot, id) = owned_fixture("RuneShot audio smoke fixture");
        let _apartment = RoApartment::initialize().unwrap();
        let recorder = WindowsRecording::start(
            &snapshot,
            &CaptureTarget::Window(id),
            destination.clone(),
            WindowsRecordingConfig::default().with_audio(false, true),
        )
        .unwrap();
        wait_for(&recorder, |status| {
            matches!(status, WindowsRecordingStatus::Recording { .. })
        });
        assert!(recorder.audio_status().system_sound_available);
        let mut tone = TestTone::open();
        wait_for(&recorder, |status| {
            tone.fill();
            matches!(status, WindowsRecordingStatus::Recording { elapsed } if *elapsed >= Duration::from_secs(4))
        });
        recorder.stop().unwrap();
        drop(tone);
        assert_eq!(
            wait_for(&recorder, |status| matches!(
                status,
                WindowsRecordingStatus::Finished { .. }
            )),
            WindowsRecordingStatus::Finished {
                path: destination.clone()
            },
        );
        assert!(destination.metadata().unwrap().len() > 1_000);
    }

    fn owned_fixture(title: &str) -> (TestWindow, WindowsInventorySnapshot, WindowId) {
        // SAFETY: STATIC is a built-in class. The title lives through CreateWindowExW and tests
        // only select the owned, nonactivating window by its title and process ID.
        let handle = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                &HSTRING::from(title),
                WS_POPUP | WS_VISIBLE,
                32,
                72,
                320,
                240,
                None,
                None,
                None,
                None,
            )
        }
        .expect("create owned native smoke window");
        let window = TestWindow(handle);
        let snapshot = WindowsInventoryProvider::new().snapshot().unwrap();
        let id = snapshot
            .inventory()
            .windows
            .iter()
            .find(|window| window.title == title && window.process_id == std::process::id())
            .expect("fixture window is available in the inventory")
            .id;
        (window, snapshot, id)
    }

    pub(super) struct TestWindow(pub(super) HWND);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: this thread owns the fixture window created by the test.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    pub(super) fn wait_for(
        recording: &WindowsRecording,
        mut predicate: impl FnMut(&WindowsRecordingStatus) -> bool,
    ) -> WindowsRecordingStatus {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let mut message = MSG::default();
            // SAFETY: MSG is writable, PeekMessage reads from this test thread's queue, and both
            // dispatch calls consume a message that PeekMessage just initialized for us.
            unsafe {
                while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                }
            }
            let status = recording.status();
            if predicate(&status) {
                return status;
            }
            assert!(
                !matches!(
                    status,
                    WindowsRecordingStatus::Failed(_) | WindowsRecordingStatus::Cancelled
                ),
                "unexpected terminal status: {status:?}"
            );
            assert!(Instant::now() < deadline, "timed out at {status:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
