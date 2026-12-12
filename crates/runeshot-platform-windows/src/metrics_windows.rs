use std::mem::size_of;

use runeshot_diagnostics::{AdapterMemorySnapshot, MetricValue, ProcessMetricsSnapshot};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, FILETIME, GetLastError, HANDLE, SetLastError,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetCurrentProcessId, GetGuiResources,
    GetProcessHandleCount, GetProcessTimes,
};
use windows::core::Interface;

pub(super) fn current_process_metrics() -> ProcessMetricsSnapshot {
    // SAFETY: GetCurrentProcess returns a borrowed pseudo-handle valid for this
    // process. Every pointer below refers to a correctly sized live local value.
    let process = unsafe { GetCurrentProcess() };
    let (working_set_bytes, private_bytes, peak_working_set_bytes) = memory(process);
    let (kernel_cpu_100ns, user_cpu_100ns) = process_times(process);
    ProcessMetricsSnapshot {
        working_set_bytes,
        private_bytes,
        peak_working_set_bytes,
        user_cpu_100ns,
        kernel_cpu_100ns,
        thread_count: MetricValue::unavailable(
            "thread count requires the separate ToolHelp sampler",
        ),
        handle_count: handle_count(process),
        gdi_objects: gui_objects(process, GR_GDIOBJECTS),
        user_objects: gui_objects(process, GR_USEROBJECTS),
        adapter_memory: Vec::new(),
    }
}

fn memory(process: HANDLE) -> (MetricValue<u64>, MetricValue<u64>, MetricValue<u64>) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(u32::MAX),
        ..PROCESS_MEMORY_COUNTERS_EX::default()
    };
    // SAFETY: `counters` is writable and its `cb` and the supplied byte count
    // identify the extended structure. The API accepts the common prefix type.
    let result = unsafe {
        K32GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    if !result.as_bool() {
        let reason = windows::core::Error::from_thread().to_string();
        return (
            MetricValue::unavailable(reason.clone()),
            MetricValue::unavailable(reason.clone()),
            MetricValue::unavailable(reason),
        );
    }
    (
        usize_metric(counters.WorkingSetSize),
        usize_metric(counters.PrivateUsage),
        usize_metric(counters.PeakWorkingSetSize),
    )
}

fn usize_metric(value: usize) -> MetricValue<u64> {
    u64::try_from(value).map_or_else(
        |_| MetricValue::unavailable("native byte count exceeds u64"),
        MetricValue::available,
    )
}

fn process_times(process: HANDLE) -> (MetricValue<u64>, MetricValue<u64>) {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: each output points to a distinct, live FILETIME value; `process`
    // is the current-process pseudo-handle.
    match unsafe {
        GetProcessTimes(
            process,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    } {
        Ok(()) => (
            MetricValue::available(filetime_100ns(kernel)),
            MetricValue::available(filetime_100ns(user)),
        ),
        Err(error) => {
            let reason = error.to_string();
            (
                MetricValue::unavailable(reason.clone()),
                MetricValue::unavailable(reason),
            )
        }
    }
}

const fn filetime_100ns(value: FILETIME) -> u64 {
    (value.dwHighDateTime as u64) << 32 | value.dwLowDateTime as u64
}

fn handle_count(process: HANDLE) -> MetricValue<u32> {
    let mut count = 0_u32;
    // SAFETY: `count` is a valid out pointer and the pseudo-handle is valid.
    match unsafe { GetProcessHandleCount(process, &raw mut count) } {
        Ok(()) => MetricValue::available(count),
        Err(error) => MetricValue::unavailable(error.to_string()),
    }
}

fn gui_objects(
    process: HANDLE,
    kind: windows::Win32::System::Threading::GET_GUI_RESOURCES_FLAGS,
) -> MetricValue<u32> {
    // SAFETY: the current-process pseudo-handle and documented selector flag
    // are valid. Clearing/checking last error distinguishes a reported failure
    // from a legitimate zero-object process when Windows provides an error.
    unsafe { SetLastError(ERROR_SUCCESS) };
    let count = unsafe { GetGuiResources(process, kind) };
    let error = unsafe { GetLastError() };
    if count == 0 && error != ERROR_SUCCESS {
        MetricValue::unavailable(format!(
            "GetGuiResources failed with Win32 error {}",
            error.0
        ))
    } else {
        MetricValue::available(count)
    }
}

pub(super) fn current_process_thread_count() -> MetricValue<u32> {
    // SAFETY: documented snapshot flags and process-id argument.
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) } {
        Ok(snapshot) => snapshot,
        Err(error) => return MetricValue::unavailable(error.to_string()),
    };
    let result = count_threads_in_snapshot(snapshot);
    // SAFETY: `snapshot` is an owned, still-open ToolHelp handle.
    let close = unsafe { CloseHandle(snapshot) };
    match (result, close) {
        (Ok(count), Ok(())) => MetricValue::available(count),
        (Err(error), _) | (_, Err(error)) => MetricValue::unavailable(error.to_string()),
    }
}

fn count_threads_in_snapshot(snapshot: HANDLE) -> windows::core::Result<u32> {
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(u32::MAX),
        ..THREADENTRY32::default()
    };
    // SAFETY: `snapshot` is a thread snapshot and `entry` has the required size.
    unsafe { Thread32First(snapshot, &raw mut entry) }?;
    // SAFETY: reads the current process identifier and has no preconditions.
    let process_id = unsafe { GetCurrentProcessId() };
    let mut count = u32::from(entry.th32OwnerProcessID == process_id);
    loop {
        // SAFETY: same invariants as Thread32First; the API advances the entry.
        if unsafe { Thread32Next(snapshot, &raw mut entry) }.is_err() {
            break;
        }
        if entry.th32OwnerProcessID == process_id {
            count = count.saturating_add(1);
        }
    }
    Ok(count)
}

pub(super) fn current_adapter_memory() -> Vec<AdapterMemorySnapshot> {
    // SAFETY: asks DXGI for a factory interface with no external pointers.
    let factory = match unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        Ok(factory) => factory,
        Err(error) => {
            return vec![unavailable_adapter(
                "DXGI adapters unavailable",
                error.to_string(),
            )];
        }
    };
    let mut result = Vec::new();
    for index in 0..32 {
        // SAFETY: adapter indices are probed until DXGI reports no entry.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        result.push(adapter_snapshot(index, &adapter));
    }
    result
}

fn adapter_snapshot(index: u32, adapter: &IDXGIAdapter1) -> AdapterMemorySnapshot {
    // SAFETY: adapter is a valid DXGI interface.
    let label = unsafe { adapter.GetDesc1() }.map_or_else(
        |_| format!("adapter-{index}"),
        |description| utf16_label(&description.Description, index),
    );
    let adapter3: IDXGIAdapter3 = match adapter.cast() {
        Ok(adapter) => adapter,
        Err(error) => return unavailable_adapter(label, error.to_string()),
    };
    let local = query_segment(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL);
    let non_local = query_segment(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL);
    AdapterMemorySnapshot {
        adapter_label: label,
        local_budget_bytes: local.as_ref().map_or_else(
            |reason| MetricValue::unavailable(reason.clone()),
            |info| MetricValue::available(info.Budget),
        ),
        local_usage_bytes: local.map_or_else(MetricValue::unavailable, |info| {
            MetricValue::available(info.CurrentUsage)
        }),
        non_local_budget_bytes: non_local.as_ref().map_or_else(
            |reason| MetricValue::unavailable(reason.clone()),
            |info| MetricValue::available(info.Budget),
        ),
        non_local_usage_bytes: non_local.map_or_else(MetricValue::unavailable, |info| {
            MetricValue::available(info.CurrentUsage)
        }),
    }
}

fn query_segment(
    adapter: &IDXGIAdapter3,
    segment: windows::Win32::Graphics::Dxgi::DXGI_MEMORY_SEGMENT_GROUP,
) -> Result<DXGI_QUERY_VIDEO_MEMORY_INFO, String> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: `info` is a valid output and node zero is the documented default
    // node for the adapter-level budget query.
    unsafe { adapter.QueryVideoMemoryInfo(0, segment, &raw mut info) }
        .map(|()| info)
        .map_err(|error| error.to_string())
}

fn unavailable_adapter(
    label: impl Into<String>,
    reason: impl Into<String>,
) -> AdapterMemorySnapshot {
    let reason = reason.into();
    let value = || MetricValue::unavailable(reason.clone());
    AdapterMemorySnapshot {
        adapter_label: label.into(),
        local_budget_bytes: value(),
        local_usage_bytes: value(),
        non_local_budget_bytes: value(),
        non_local_usage_bytes: value(),
    }
}

fn utf16_label(description: &[u16], index: u32) -> String {
    let end = description
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(description.len());
    let label = String::from_utf16_lossy(&description[..end]);
    if label.trim().is_empty() {
        format!("adapter-{index}")
    } else {
        label
    }
}
