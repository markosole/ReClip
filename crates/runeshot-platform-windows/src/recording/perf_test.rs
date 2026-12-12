//! Opt-in release measurement of the live 1080p60 worker against an owned fixture window.

use std::{env, fs, process, thread};

use ::windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use ::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use ::windows::core::w;
use runeshot_capture::CaptureTarget;
use runeshot_diagnostics::{MetricValue, ProcessMetricsSnapshot};
use serde_json::json;

use super::tests::{TestWindow, wait_for};
use super::*;
use crate::{
    RecordingFps, WindowsInventoryProvider, WindowsInventorySnapshot, WindowsRecording,
    current_adapter_memory, current_process_metrics, current_process_thread_count,
};

const MIB: u64 = 1024 * 1024;
const TITLE: &str = "RuneShot 1080p60 performance fixture";

#[test]
#[ignore = "opt-in release benchmark with an owned 1080p window on an interactive Windows desktop"]
fn native_wgc_1080p60_performance() {
    let directory = PathBuf::from(
        env::var_os("RUNESHOT_RECORDING_SMOKE_DIR").expect("set the benchmark output directory"),
    );
    let length = Duration::from_secs(
        env::var("RUNESHOT_RECORDING_BENCH_SECONDS")
            .ok()
            .map_or(300, |value| {
                value.parse().expect("valid benchmark duration")
            }),
    );
    assert!((2..=1800).contains(&length.as_secs()));
    let destination = directory.join("1080p60-fixture.mp4");
    let inventory = WindowsInventoryProvider::new();
    let window = create_fixture();
    let snapshot = inventory.snapshot().unwrap();
    let window_id = snapshot
        .inventory()
        .windows
        .iter()
        .find(|window| window.title == TITLE && window.process_id == process::id())
        .expect("discover test window")
        .id;
    let target = CaptureTarget::Window(window_id);
    let warm = env::var_os("RUNESHOT_RECORDING_BENCH_WARM").is_some_and(|value| value == "1");
    if warm {
        warmup(&snapshot, &target, directory.join("1080p60-warmup.mp4"));
    }
    let baseline = process_sample();
    let started = Instant::now();
    let recording = record_fixture(&snapshot, &target, destination.clone());
    wait_for(&recording, |status| {
        matches!(status, WindowsRecordingStatus::Recording { .. })
    });
    let first_frame = started.elapsed();
    let active = sample_active(length);
    let stopping = Instant::now();
    recording.stop().unwrap();
    let stop_request = stopping.elapsed();
    wait_for(&recording, |status| {
        matches!(status, WindowsRecordingStatus::Finished { .. })
    });
    let finish = stopping.elapsed();
    let stats = recording.shared.lock().frame_stats;
    drop(recording);
    drop(window);
    thread::sleep(Duration::from_secs(2));
    let settled = process_sample();
    thread::sleep(Duration::from_secs(8));
    let settled_10s = process_sample();

    let dropped = stats.late + stats.backpressure;
    let total = stats.written + dropped;
    let drop_ppm = dropped.saturating_mul(1_000_000) / total.max(1);
    let private_increase = peak_delta(&active, &baseline, |point| number(&point.private_bytes));
    let gpu_increase = peak_delta(&active, &baseline, local_bytes);
    let displays = snapshot.inventory().displays.iter().map(|display| {
        json!({"width": display.bounds.size().width(), "height": display.bounds.size().height(), "scale": display.scale_factor, "color": format!("{:?}", display.color_mode)})
    }).collect::<Vec<_>>();
    let report = json!({
        "scenario": "record-1080p60-owned-window",
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "revision": env::var("RUNESHOT_RECORDING_REVISION").ok(),
        "duration_s": length.as_secs(),
        "warmed": warm,
        "logical_cpus": thread::available_parallelism().ok().map(std::num::NonZero::get),
        "cpu": env::var("PROCESSOR_IDENTIFIER").ok(),
        "os": env::var("RUNESHOT_RECORDING_OS").ok(),
        "displays": displays,
        "first_frame_observed_ms": first_frame.as_millis(),
        "stop_request_us": stop_request.as_micros(),
        "finalization_ms": finish.as_millis(),
        "video_frames_written": stats.written,
        "video_late_deadlines": stats.late,
        "video_backpressure_drops": stats.backpressure,
        "wgc_buffers": 2,
        "gpu_video_encoder_samples": 3,
        "software_video_samples": 0,
        "max_audio_queue_frames": audio::RING_FRAMES,
        "gates": {
            "drop_ppm": { "actual": drop_ppm, "limit_exclusive": 1000, "passed": drop_ppm < 1000 },
            "private_bytes": { "actual": private_increase, "limit_exclusive": 64 * MIB, "passed": private_increase < 64 * MIB },
            "local_gpu_bytes": { "actual": gpu_increase, "limit_exclusive": 128 * MIB, "passed": gpu_increase < 128 * MIB }
        },
        "baseline": baseline,
        "active": active,
        "settled_2s": settled,
        "settled_10s": settled_10s
    });
    fs::write(
        directory.join("1080p60-report.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert!(destination.is_file());
    assert!(stats.written > 0);
}

fn sample_active(length: Duration) -> Vec<ProcessMetricsSnapshot> {
    let mut active = Vec::new();
    let deadline = Instant::now() + length;
    let sample_interval = Duration::from_secs(1);
    while Instant::now() < deadline {
        active.push(process_sample());
        thread::sleep(sample_interval.min(deadline.saturating_duration_since(Instant::now())));
    }
    active
}

fn peak_delta(
    active: &[ProcessMetricsSnapshot],
    baseline: &ProcessMetricsSnapshot,
    measure: impl Fn(&ProcessMetricsSnapshot) -> u64,
) -> u64 {
    active
        .iter()
        .map(&measure)
        .max()
        .unwrap_or_default()
        .saturating_sub(measure(baseline))
}

fn warmup(snapshot: &WindowsInventorySnapshot, target: &CaptureTarget, path: PathBuf) {
    let recording = record_fixture(snapshot, target, path);
    wait_for(
        &recording,
        |status| matches!(status, WindowsRecordingStatus::Recording { elapsed } if *elapsed >= Duration::from_secs(2)),
    );
    recording.stop().unwrap();
    wait_for(&recording, |status| {
        matches!(status, WindowsRecordingStatus::Finished { .. })
    });
    drop(recording);
    thread::sleep(Duration::from_secs(2));
}

fn record_fixture(
    snapshot: &WindowsInventorySnapshot,
    target: &CaptureTarget,
    destination: PathBuf,
) -> WindowsRecording {
    WindowsRecording::start(
        snapshot,
        target,
        destination,
        WindowsRecordingConfig::default()
            .with_fps(RecordingFps::Fps60)
            .with_audio(false, false),
    )
    .unwrap()
}

fn create_fixture() -> TestWindow {
    // SAFETY: this dedicated test thread changes only its own DPI context and creates an inert,
    // owned window whose client pixels are the only video source. Restore the context immediately.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let created = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("RuneShot 1080p60 performance fixture"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            1920,
            1080,
            None,
            None,
            None,
            None,
        );
        if !previous.is_invalid() {
            let _ = SetThreadDpiAwarenessContext(previous);
        }
        TestWindow(created.expect("create 1080p test window"))
    }
}

fn process_sample() -> ProcessMetricsSnapshot {
    let mut point = current_process_metrics();
    point.thread_count = current_process_thread_count();
    point.adapter_memory = current_adapter_memory();
    point
}

fn number(metric: &MetricValue<u64>) -> u64 {
    if let MetricValue::Available(value) = metric {
        *value
    } else {
        0
    }
}

fn local_bytes(sample: &ProcessMetricsSnapshot) -> u64 {
    sample
        .adapter_memory
        .iter()
        .map(|adapter| number(&adapter.local_usage_bytes))
        .sum()
}
