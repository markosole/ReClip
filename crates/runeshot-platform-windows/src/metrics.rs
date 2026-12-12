use runeshot_diagnostics::{AdapterMemorySnapshot, ProcessMetricsSnapshot};

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "metrics_windows.rs"]
mod imp;

/// Samples process counters without retaining operating-system handles beyond
/// the call.
pub fn current_process_metrics() -> ProcessMetricsSnapshot {
    #[cfg(windows)]
    {
        imp::current_process_metrics()
    }
    #[cfg(not(windows))]
    {
        ProcessMetricsSnapshot::unavailable("Windows process metrics are unavailable on this host")
    }
}

/// Queries DXGI adapter local/non-local budgets and current process usage.
///
/// DXGI factory creation can be materially more expensive than process-counter
/// sampling, so callers choose its cadence independently.
pub fn current_adapter_memory() -> Vec<AdapterMemorySnapshot> {
    #[cfg(windows)]
    {
        imp::current_adapter_memory()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Counts this process's threads through a `ToolHelp` snapshot.
///
/// This is intentionally separate from [`current_process_metrics`] because a
/// system-wide thread snapshot can perturb a latency-sensitive sample.
pub fn current_process_thread_count() -> runeshot_diagnostics::MetricValue<u32> {
    #[cfg(windows)]
    {
        imp::current_process_thread_count()
    }
    #[cfg(not(windows))]
    {
        runeshot_diagnostics::MetricValue::unavailable(
            "Windows thread metrics are unavailable on this host",
        )
    }
}

#[cfg(all(test, windows))]
mod tests {
    use runeshot_diagnostics::MetricValue;

    use super::{current_adapter_memory, current_process_metrics, current_process_thread_count};

    #[test]
    fn native_snapshot_reports_process_values() {
        let sample = current_process_metrics();
        assert!(matches!(
            sample.working_set_bytes,
            MetricValue::Available(bytes) if bytes > 0
        ));
        assert!(matches!(
            sample.handle_count,
            MetricValue::Available(count) if count > 0
        ));
    }

    #[test]
    fn native_thread_count_is_available() {
        assert!(matches!(
            current_process_thread_count(),
            MetricValue::Available(count) if count > 0
        ));
    }

    #[test]
    fn guarded_repeated_process_snapshots_release_handles() {
        if std::env::var_os("RUNESHOT_LIVE_METRICS_TEST").as_deref()
            != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        let initial = current_process_metrics();
        let MetricValue::Available(initial_handles) = initial.handle_count else {
            panic!("current-process handle count must be available")
        };
        for _ in 0..64 {
            let _count = current_process_thread_count();
        }
        let final_sample = current_process_metrics();
        let MetricValue::Available(final_handles) = final_sample.handle_count else {
            panic!("current-process handle count must remain available")
        };
        assert!(
            final_handles <= initial_handles.saturating_add(8),
            "metric sampling leaked handles: {initial_handles} -> {final_handles}"
        );
    }

    #[test]
    fn native_adapter_memory_query_is_typed() {
        let adapters = current_adapter_memory();
        assert_ne!(
            adapters.as_slice(),
            &[] as &[runeshot_diagnostics::AdapterMemorySnapshot]
        );
        assert!(
            adapters
                .iter()
                .all(|adapter| !adapter.adapter_label.is_empty())
        );
    }
}
