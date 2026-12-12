use std::error::Error;
use std::fmt::{self, Display, Formatter};

/// Tri-state support result. `Unknown` is used when a `WinRT` probe is
/// unavailable or when a Win32 capability would require unsafe symbol probing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CapabilitySupport {
    Supported,
    Unsupported,
    Unknown,
}

impl CapabilitySupport {
    pub const fn from_bool(value: bool) -> Self {
        if value {
            Self::Supported
        } else {
            Self::Unsupported
        }
    }

    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// Runtime-tested capture capabilities without exposing `WinRT` or `Win32` types.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsCaptureCapabilities {
    pub compiled_for_windows: bool,
    pub graphics_capture: CapabilitySupport,
    pub desktop_capture_interop: CapabilitySupport,
    pub free_threaded_frame_pool: CapabilitySupport,
    pub cursor_capture_toggle: CapabilitySupport,
    pub borderless_capture: CapabilitySupport,
    pub secondary_windows: CapabilitySupport,
    pub minimum_update_interval: CapabilitySupport,
    pub dirty_regions: CapabilitySupport,
    /// `WDA_EXCLUDEFROMCAPTURE` is Win32-only. It remains `Unknown` until the
    /// platform implementation has a verified safe wrapper for symbol probing.
    pub self_window_exclusion: CapabilitySupport,
}

impl WindowsCaptureCapabilities {
    /// Probes capabilities exposed through safe Windows Runtime metadata.
    ///
    /// The function does not acquire a capture target, request consent, or
    /// create a D3D device. A probe that cannot be queried is reported as
    /// [`CapabilitySupport::Unknown`] rather than guessed from an OS version.
    pub fn probe() -> Result<Self, WindowsProbeError> {
        probe_platform()
    }

    #[cfg(not(windows))]
    const fn unsupported_platform() -> Self {
        Self {
            compiled_for_windows: false,
            graphics_capture: CapabilitySupport::Unsupported,
            desktop_capture_interop: CapabilitySupport::Unsupported,
            free_threaded_frame_pool: CapabilitySupport::Unsupported,
            cursor_capture_toggle: CapabilitySupport::Unsupported,
            borderless_capture: CapabilitySupport::Unsupported,
            secondary_windows: CapabilitySupport::Unsupported,
            minimum_update_interval: CapabilitySupport::Unsupported,
            dirty_regions: CapabilitySupport::Unsupported,
            self_window_exclusion: CapabilitySupport::Unsupported,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsProbeError {
    operation: &'static str,
    message: String,
}

impl WindowsProbeError {
    fn new(operation: &'static str, message: impl Into<String>) -> Self {
        Self {
            operation,
            message: message.into(),
        }
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for WindowsProbeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} failed: {}", self.operation, self.message)
    }
}

impl Error for WindowsProbeError {}

#[cfg(not(windows))]
fn probe_platform() -> Result<WindowsCaptureCapabilities, WindowsProbeError> {
    Ok(WindowsCaptureCapabilities::unsupported_platform())
}

#[cfg(windows)]
fn probe_platform() -> Result<WindowsCaptureCapabilities, WindowsProbeError> {
    std::thread::Builder::new()
        .name("runeshot-capability-probe".to_owned())
        .spawn(probe_windows_runtime)
        .map_err(|error| WindowsProbeError::new("spawn capability probe", error.to_string()))?
        .join()
        .map_err(|_| WindowsProbeError::new("join capability probe", "probe thread panicked"))
}

#[cfg(windows)]
fn probe_windows_runtime() -> WindowsCaptureCapabilities {
    use windows::Foundation::Metadata::ApiInformation;
    use windows::Graphics::Capture::GraphicsCaptureSession;
    use windows::core::HSTRING;

    const SESSION: &str = "Windows.Graphics.Capture.GraphicsCaptureSession";
    const FRAME_POOL: &str = "Windows.Graphics.Capture.Direct3D11CaptureFramePool";
    const UNIVERSAL_CONTRACT: &str = "Windows.Foundation.UniversalApiContract";

    fn type_present(type_name: &str) -> CapabilitySupport {
        ApiInformation::IsTypePresent(&HSTRING::from(type_name))
            .map_or(CapabilitySupport::Unknown, CapabilitySupport::from_bool)
    }

    fn method_present(type_name: &str, method: &str) -> CapabilitySupport {
        ApiInformation::IsMethodPresent(&HSTRING::from(type_name), &HSTRING::from(method))
            .map_or(CapabilitySupport::Unknown, CapabilitySupport::from_bool)
    }

    fn property_present(type_name: &str, property: &str) -> CapabilitySupport {
        ApiInformation::IsPropertyPresent(&HSTRING::from(type_name), &HSTRING::from(property))
            .map_or(CapabilitySupport::Unknown, CapabilitySupport::from_bool)
    }

    let session_type = type_present(SESSION);
    let graphics_capture = if session_type.is_supported() {
        GraphicsCaptureSession::IsSupported()
            .map_or(CapabilitySupport::Unknown, CapabilitySupport::from_bool)
    } else {
        session_type
    };

    let desktop_capture_interop = if graphics_capture.is_supported() {
        ApiInformation::IsApiContractPresentByMajor(&HSTRING::from(UNIVERSAL_CONTRACT), 8)
            .map_or(CapabilitySupport::Unknown, CapabilitySupport::from_bool)
    } else {
        graphics_capture
    };

    WindowsCaptureCapabilities {
        compiled_for_windows: true,
        graphics_capture,
        desktop_capture_interop,
        free_threaded_frame_pool: method_present(FRAME_POOL, "CreateFreeThreaded"),
        cursor_capture_toggle: property_present(SESSION, "IsCursorCaptureEnabled"),
        borderless_capture: property_present(SESSION, "IsBorderRequired"),
        secondary_windows: property_present(SESSION, "IncludeSecondaryWindows"),
        minimum_update_interval: property_present(SESSION, "MinUpdateInterval"),
        dirty_regions: property_present(SESSION, "DirtyRegionMode"),
        self_window_exclusion: CapabilitySupport::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::WindowsCaptureCapabilities;

    #[test]
    fn capability_probe_is_safe_to_call() {
        let result = WindowsCaptureCapabilities::probe();
        assert!(result.is_ok(), "capability probe failed: {result:?}");
    }
}
