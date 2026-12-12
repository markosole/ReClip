use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use runeshot_diagnostics::{
    BudgetCheck, BudgetUnit, BuildMetadata, DiagnosticEventKind, DisplayMetadata,
    EnvironmentMetadata, MarkerTimeline, MetricValue, MonotonicClock, ProcessMetricsSnapshot,
    QueueTracker, ResourceKind, ResourceLedger, ScenarioKind, ScenarioReport, ScenarioSample,
    UnixMillis, duration_percentiles,
};

#[derive(Clone)]
struct FakeClock(Rc<Cell<u64>>);

impl MonotonicClock for FakeClock {
    fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.0.get())
    }
}

fn environment() -> EnvironmentMetadata {
    EnvironmentMetadata {
        os_family: "Windows".to_owned(),
        os_version: MetricValue::unavailable("not sampled in test"),
        architecture: "x86_64".to_owned(),
        logical_processors: MetricValue::available(16),
        gpu_name: MetricValue::available("Reference GPU".to_owned()),
        displays: vec![DisplayMetadata {
            width_px: 3840,
            height_px: 2160,
            scale_milli: 1500,
            rotation_degrees: 0,
            is_primary: true,
            is_hdr: MetricValue::available(false),
        }],
        build: BuildMetadata {
            revision: "abc123".to_owned(),
            profile: "release".to_owned(),
            version: "0.1.0".to_owned(),
        },
    }
}

#[test]
fn timeline_uses_injected_monotonic_clock_and_occurrences() {
    let now = Rc::new(Cell::new(5));
    let mut timeline = MarkerTimeline::new(FakeClock(now.clone()));
    let first = timeline.mark(DiagnosticEventKind::SelectorVisible).unwrap();
    now.set(12);
    let second = timeline.mark(DiagnosticEventKind::SelectorVisible).unwrap();

    assert_eq!(first.elapsed_ns, 5);
    assert_eq!(first.occurrence, 1);
    assert_eq!(second.elapsed_ns, 12);
    assert_eq!(second.occurrence, 2);
}

#[test]
fn nearest_rank_percentiles_are_deterministic() {
    let samples = (1..=100).collect::<Vec<u64>>();
    let summary = duration_percentiles(&samples).unwrap();
    assert_eq!(summary.min_ns, 1);
    assert_eq!(summary.p50_ns, 50);
    assert_eq!(summary.p95_ns, 95);
    assert_eq!(summary.p99_ns, 99);
    assert_eq!(summary.max_ns, 100);
}

#[test]
fn resource_ledger_tracks_current_and_peak_without_underflow() {
    let mut ledger = ResourceLedger::default();
    ledger
        .acquire(ResourceKind::DocumentBackground, 1_000, 1)
        .unwrap();
    ledger.acquire(ResourceKind::GpuTexture, 2_000, 1).unwrap();
    ledger.release(ResourceKind::GpuTexture, 2_000, 1).unwrap();

    let snapshot = ledger.snapshot().unwrap();
    assert_eq!(snapshot.current_bytes, 1_000);
    assert_eq!(snapshot.peak_bytes, 3_000);
    assert!(ledger.release(ResourceKind::GpuTexture, 1, 0).is_err());
    assert_eq!(ledger.snapshot().unwrap(), snapshot);
}

#[test]
fn queue_tracker_never_exceeds_capacity() {
    let mut queue = QueueTracker::new(2).unwrap();
    queue.push().unwrap();
    queue.push().unwrap();
    assert!(queue.push().is_err());
    queue.drop_item().unwrap();
    queue.pop().unwrap();
    assert_eq!(queue.snapshot().capacity, 2);
    assert_eq!(queue.snapshot().high_watermark, 2);
    assert_eq!(queue.snapshot().dropped, 1);
}

#[test]
fn report_round_trips_and_jsonl_is_one_record() {
    let mut report = ScenarioReport::new(
        MetricValue::available(UnixMillis(1_700_000_000_000)),
        environment(),
        ScenarioKind::SelectorWarm,
        "selector-warm",
    );
    report.samples.push(ScenarioSample {
        iteration: 1,
        events: Vec::new(),
        process: ProcessMetricsSnapshot::unavailable("fixture"),
        resources: ResourceLedger::default().snapshot().unwrap(),
        queues: BTreeMap::new(),
    });
    report.durations.insert(
        "hotkey_to_toolbar".to_owned(),
        duration_percentiles(&[10, 20, 30]).unwrap(),
    );
    report.record_budget_check(BudgetCheck::at_most(
        "hotkey p95",
        151_000_000,
        150_000_000,
        BudgetUnit::Nanoseconds,
    ));
    assert!(!report.passed);
    assert_eq!(report.failures.len(), 1);

    let json = report.to_json().unwrap();
    let decoded: ScenarioReport = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, report);
    assert_eq!(decoded.schema_version, 1);

    let mut line = Vec::new();
    report.write_json_line(&mut line).unwrap();
    assert!(line.ends_with(b"\n"));
    let value: ScenarioReport = serde_json::from_slice(&line).unwrap();
    assert_eq!(value, report);
}

#[test]
fn environment_schema_contains_no_personal_identity_fields() {
    let value = serde_json::to_value(environment()).unwrap();
    let object = value.as_object().unwrap();
    for forbidden in ["username", "hostname", "path", "window_title", "serial"] {
        assert!(!object.contains_key(forbidden));
    }
}
