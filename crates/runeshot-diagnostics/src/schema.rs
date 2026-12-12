use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{QueueSnapshot, ResourceSnapshot};

/// Version of the persisted report schema.
pub const SCHEMA_VERSION: u32 = 1;

/// Milliseconds since the Unix epoch. Kept as data rather than sampled here so
/// deterministic tests and privacy-sensitive hosts control wall-clock access.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixMillis(pub u64);

/// A metric that distinguishes unsupported/failed collection from a real zero.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum MetricValue<T> {
    Available(T),
    Unavailable { reason: String },
}

impl<T> MetricValue<T> {
    pub const fn available(value: T) -> Self {
        Self::Available(value)
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BuildMetadata {
    pub revision: String,
    pub profile: String,
    pub version: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplayMetadata {
    pub width_px: u32,
    pub height_px: u32,
    pub scale_milli: u32,
    pub rotation_degrees: u16,
    pub is_primary: bool,
    pub is_hdr: MetricValue<bool>,
}

/// Environment data intentionally omits host/user names, paths, window titles,
/// screen pixels, and stable hardware serial numbers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentMetadata {
    pub os_family: String,
    pub os_version: MetricValue<String>,
    pub architecture: String,
    pub logical_processors: MetricValue<u32>,
    pub gpu_name: MetricValue<String>,
    pub displays: Vec<DisplayMetadata>,
    pub build: BuildMetadata,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioKind {
    TrayIdle,
    SelectorWarm,
    SelectorCancelSoak,
    StillCapture,
    MultiDocument,
    Recording,
    DeviceLoss,
    Custom,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticEventKind {
    ScenarioStarted,
    HotkeyReceived,
    SelectorVisible,
    FirstRuneFrame,
    InputReady,
    SelectionConfirmed,
    WgcFirstFrame,
    EditorFirstFrame,
    ClipboardComplete,
    SaveComplete,
    RecordingFirstFrame,
    RecordingStopped,
    ScenarioSettled,
    ScenarioCompleted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticEvent {
    pub kind: DiagnosticEventKind,
    pub occurrence: u32,
    pub elapsed_ns: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DurationPercentiles {
    pub samples: u32,
    pub min_ns: u64,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetUnit {
    Bytes,
    Nanoseconds,
    Count,
    PartsPerMillion,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BudgetCheck {
    pub name: String,
    pub actual: u64,
    pub limit: u64,
    pub unit: BudgetUnit,
    pub passed: bool,
}

impl BudgetCheck {
    pub fn at_most(name: impl Into<String>, actual: u64, limit: u64, unit: BudgetUnit) -> Self {
        Self {
            name: name.into(),
            actual,
            limit,
            unit,
            passed: actual <= limit,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdapterMemorySnapshot {
    pub adapter_label: String,
    pub local_budget_bytes: MetricValue<u64>,
    pub local_usage_bytes: MetricValue<u64>,
    pub non_local_budget_bytes: MetricValue<u64>,
    pub non_local_usage_bytes: MetricValue<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProcessMetricsSnapshot {
    pub working_set_bytes: MetricValue<u64>,
    pub private_bytes: MetricValue<u64>,
    pub peak_working_set_bytes: MetricValue<u64>,
    pub user_cpu_100ns: MetricValue<u64>,
    pub kernel_cpu_100ns: MetricValue<u64>,
    pub thread_count: MetricValue<u32>,
    pub handle_count: MetricValue<u32>,
    pub gdi_objects: MetricValue<u32>,
    pub user_objects: MetricValue<u32>,
    pub adapter_memory: Vec<AdapterMemorySnapshot>,
}

impl ProcessMetricsSnapshot {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        let value_u64 = || MetricValue::<u64>::unavailable(reason.clone());
        let value_u32 = || MetricValue::<u32>::unavailable(reason.clone());
        Self {
            working_set_bytes: value_u64(),
            private_bytes: value_u64(),
            peak_working_set_bytes: value_u64(),
            user_cpu_100ns: value_u64(),
            kernel_cpu_100ns: value_u64(),
            thread_count: value_u32(),
            handle_count: value_u32(),
            gdi_objects: value_u32(),
            user_objects: value_u32(),
            adapter_memory: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScenarioSample {
    pub iteration: u32,
    pub events: Vec<DiagnosticEvent>,
    pub process: ProcessMetricsSnapshot,
    pub resources: ResourceSnapshot,
    pub queues: BTreeMap<String, QueueSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub schema_version: u32,
    pub captured_at_unix_ms: MetricValue<UnixMillis>,
    pub environment: EnvironmentMetadata,
    pub scenario: ScenarioKind,
    pub scenario_name: String,
    pub samples: Vec<ScenarioSample>,
    pub durations: BTreeMap<String, DurationPercentiles>,
    pub budget_checks: Vec<BudgetCheck>,
    pub passed: bool,
    pub failures: Vec<String>,
}

impl ScenarioReport {
    pub fn new(
        captured_at_unix_ms: MetricValue<UnixMillis>,
        environment: EnvironmentMetadata,
        scenario: ScenarioKind,
        scenario_name: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            captured_at_unix_ms,
            environment,
            scenario,
            scenario_name: scenario_name.into(),
            samples: Vec::new(),
            durations: BTreeMap::new(),
            budget_checks: Vec::new(),
            passed: true,
            failures: Vec::new(),
        }
    }

    pub fn fail(&mut self, reason: impl Into<String>) {
        self.passed = false;
        self.failures.push(reason.into());
    }

    pub fn record_budget_check(&mut self, check: BudgetCheck) {
        if !check.passed {
            self.fail(format!(
                "{} exceeded {:?} budget: actual {} > limit {}",
                check.name, check.unit, check.actual, check.limit
            ));
        }
        self.budget_checks.push(check);
    }

    #[cfg(feature = "json")]
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    #[cfg(feature = "json")]
    pub fn write_json_line(&self, mut writer: impl std::io::Write) -> std::io::Result<()> {
        serde_json::to_writer(&mut writer, self).map_err(std::io::Error::other)?;
        writer.write_all(b"\n")
    }
}
