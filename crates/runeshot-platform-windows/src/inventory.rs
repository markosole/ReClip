//! Safe, snapshot-scoped inventory of Windows capture targets.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::sync::{Mutex, MutexGuard};

use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect, WindowId};

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "inventory_windows.rs"]
mod native;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DisplayRotation {
    #[default]
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DisplayColorMode {
    Sdr,
    Hdr,
    #[default]
    Unknown,
}

/// Display metadata suitable for UI and capture-target selection.
///
/// IDs are opaque inventory tokens, not native `HMONITOR` values. A display ID
/// remains stable while its device name remains present in one provider.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: DisplayId,
    pub device_name: String,
    pub bounds: PhysicalRect,
    pub work_area: Option<PhysicalRect>,
    pub scale_factor: f64,
    pub is_primary: bool,
    pub rotation: DisplayRotation,
    pub color_mode: DisplayColorMode,
}

impl DisplayInfo {
    pub fn is_valid(&self) -> bool {
        self.scale_factor.is_finite() && self.scale_factor > 0.0
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum WindowState {
    #[default]
    Normal,
    Minimized,
    Cloaked,
}

/// Classification bits used to filter the top-level window inventory.
#[must_use]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct WindowFlags(u8);

impl WindowFlags {
    const VISIBLE: u8 = 1 << 0;
    const TOOL: u8 = 1 << 1;
    const SHELL: u8 = 1 << 2;
    const OWN_PROCESS: u8 = 1 << 3;

    pub const fn with_visible(self, value: bool) -> Self {
        self.with(Self::VISIBLE, value)
    }

    pub const fn with_tool_window(self, value: bool) -> Self {
        self.with(Self::TOOL, value)
    }

    pub const fn with_shell_window(self, value: bool) -> Self {
        self.with(Self::SHELL, value)
    }

    pub const fn with_own_process(self, value: bool) -> Self {
        self.with(Self::OWN_PROCESS, value)
    }

    pub const fn is_visible(self) -> bool {
        self.0 & Self::VISIBLE != 0
    }

    pub const fn is_tool_window(self) -> bool {
        self.0 & Self::TOOL != 0
    }

    pub const fn is_shell_window(self) -> bool {
        self.0 & Self::SHELL != 0
    }

    pub const fn is_own_process(self) -> bool {
        self.0 & Self::OWN_PROCESS != 0
    }

    fn is_capture_candidate(self) -> bool {
        self.is_visible()
            && !self.is_tool_window()
            && !self.is_shell_window()
            && !self.is_own_process()
    }

    const fn with(self, flag: u8, value: bool) -> Self {
        if value {
            Self(self.0 | flag)
        } else {
            Self(self.0 & !flag)
        }
    }
}

/// Window metadata suitable for a window picker.
///
/// IDs are opaque snapshot tokens, not native `HWND` values. A window ID is
/// stable while the same native handle/process pair remains present in one
/// provider. Resolvers are deliberately snapshot-scoped so stale IDs cannot be
/// resolved against a later desktop generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowInfo {
    pub id: WindowId,
    pub title: String,
    pub class_name: String,
    pub process_id: u32,
    pub bounds: PhysicalRect,
    pub client_bounds: Option<PhysicalRect>,
    pub state: WindowState,
    pub flags: WindowFlags,
}

impl WindowInfo {
    /// Whether the window should be offered as a normal capture target.
    pub fn is_capture_candidate(&self) -> bool {
        self.flags.is_capture_candidate()
            && matches!(self.state, WindowState::Normal)
            && !self.title.trim().is_empty()
    }
}

/// An atomic display/window inventory generation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowsInventory {
    pub generation: u64,
    pub displays: Vec<DisplayInfo>,
    pub windows: Vec<WindowInfo>,
}

impl WindowsInventory {
    pub const fn new(
        generation: u64,
        displays: Vec<DisplayInfo>,
        windows: Vec<WindowInfo>,
    ) -> Self {
        Self {
            generation,
            displays,
            windows,
        }
    }
}

/// Produces inventories and preserves opaque IDs across refreshes.
#[derive(Debug, Default)]
pub struct WindowsInventoryProvider {
    state: Mutex<ProviderState>,
}

impl WindowsInventoryProvider {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enumerates the current desktop without changing process or window state.
    pub fn snapshot(&self) -> Result<WindowsInventorySnapshot, WindowsInventoryError> {
        let native = enumerate_native(false)?;
        lock(&self.state).integrate(native)
    }

    /// Enumerates displays and eligible capture windows, skipping metadata queries for other HWNDs.
    pub fn capture_snapshot(&self) -> Result<WindowsInventorySnapshot, WindowsInventoryError> {
        let native = enumerate_native(true)?;
        lock(&self.state).integrate(native)
    }
}

#[cfg(windows)]
pub use native::current_process_has_visible_window;

/// Reports whether Windows has more than one active desktop monitor.
pub fn has_multiple_displays() -> bool {
    #[cfg(windows)]
    {
        native::has_multiple_displays()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Inventory data plus a resolver valid only for this generation.
#[derive(Clone, Debug)]
pub struct WindowsInventorySnapshot {
    inventory: WindowsInventory,
    targets: NativeTargets,
}

impl WindowsInventorySnapshot {
    pub const fn inventory(&self) -> &WindowsInventory {
        &self.inventory
    }

    pub fn into_inventory(self) -> WindowsInventory {
        self.inventory
    }

    /// Reports whether the target has a native identity in this snapshot.
    /// Regions are intrinsically resolvable because they do not wrap a handle.
    pub fn can_resolve(&self, target: &CaptureTarget) -> bool {
        match target {
            CaptureTarget::Display(id) => self.targets.displays.contains_key(id),
            CaptureTarget::Window(id) => self.targets.windows.contains_key(id),
            CaptureTarget::Region(_) => true,
            _ => false,
        }
    }

    #[cfg(windows)]
    pub(crate) fn display_identity(&self, id: DisplayId) -> Option<DisplayNativeIdentity> {
        self.targets.displays.get(&id).cloned()
    }

    #[cfg(windows)]
    pub(crate) fn window_handle(&self, id: WindowId) -> Option<WindowNativeIdentity> {
        self.targets.windows.get(&id).copied()
    }
}

/// Inventory acquisition failure without a leaked Win32 error/handle type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsInventoryError {
    operation: &'static str,
    message: String,
}

impl WindowsInventoryError {
    pub(crate) fn new(operation: &'static str, message: impl Into<String>) -> Self {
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

impl Display for WindowsInventoryError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} failed: {}", self.operation, self.message)
    }
}

impl Error for WindowsInventoryError {}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct WindowKey {
    raw: isize,
    process_id: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowNativeIdentity {
    pub(crate) raw: isize,
    pub(crate) process_id: u32,
    pub(crate) thread_id: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DisplayNativeIdentity {
    pub(crate) raw: isize,
    pub(crate) device_name: String,
    pub(crate) bounds: PhysicalRect,
}

#[derive(Clone, Debug, Default)]
struct NativeTargets {
    displays: HashMap<DisplayId, DisplayNativeIdentity>,
    windows: HashMap<WindowId, WindowNativeIdentity>,
}

#[derive(Debug)]
struct DisplayDraft {
    key: String,
    handle: isize,
    device_name: String,
    bounds: PhysicalRect,
    work_area: Option<PhysicalRect>,
    scale_factor: f64,
    is_primary: bool,
    rotation: DisplayRotation,
    color_mode: DisplayColorMode,
}

#[derive(Debug)]
struct WindowDraft {
    key: WindowKey,
    thread_id: u32,
    title: String,
    class_name: String,
    bounds: PhysicalRect,
    client_bounds: Option<PhysicalRect>,
    state: WindowState,
    flags: WindowFlags,
}

#[derive(Debug, Default)]
struct NativeSnapshot {
    displays: Vec<DisplayDraft>,
    windows: Vec<WindowDraft>,
}

#[derive(Debug)]
struct ProviderState {
    generation: u64,
    next_display_id: u64,
    next_window_id: u64,
    display_ids: HashMap<String, DisplayId>,
    window_ids: HashMap<WindowKey, WindowId>,
}

impl Default for ProviderState {
    fn default() -> Self {
        Self {
            generation: 0,
            next_display_id: 1,
            next_window_id: 1,
            display_ids: HashMap::new(),
            window_ids: HashMap::new(),
        }
    }
}

impl ProviderState {
    fn integrate(
        &mut self,
        native: NativeSnapshot,
    ) -> Result<WindowsInventorySnapshot, WindowsInventoryError> {
        let generation = self.generation.checked_add(1).ok_or_else(|| {
            WindowsInventoryError::new("assign inventory generation", "counter overflow")
        })?;

        let display_keys = native
            .displays
            .iter()
            .map(|display| display.key.clone())
            .collect::<HashSet<_>>();
        let window_keys = native
            .windows
            .iter()
            .map(|window| window.key)
            .collect::<HashSet<_>>();
        self.display_ids.retain(|key, _| display_keys.contains(key));
        self.window_ids.retain(|key, _| window_keys.contains(key));

        let mut displays = Vec::with_capacity(native.displays.len());
        let mut windows = Vec::with_capacity(native.windows.len());
        let mut targets = NativeTargets::default();

        for draft in native.displays {
            let id = if let Some(id) = self.display_ids.get(&draft.key).copied() {
                id
            } else {
                let id = DisplayId::new(self.next_display_id);
                self.next_display_id = self.next_display_id.checked_add(1).ok_or_else(|| {
                    WindowsInventoryError::new("assign display identity", "counter overflow")
                })?;
                self.display_ids.insert(draft.key, id);
                id
            };
            targets.displays.insert(
                id,
                DisplayNativeIdentity {
                    raw: draft.handle,
                    device_name: draft.device_name.clone(),
                    bounds: draft.bounds,
                },
            );
            displays.push(DisplayInfo {
                id,
                device_name: draft.device_name,
                bounds: draft.bounds,
                work_area: draft.work_area,
                scale_factor: draft.scale_factor,
                is_primary: draft.is_primary,
                rotation: draft.rotation,
                color_mode: draft.color_mode,
            });
        }

        for draft in native.windows {
            let id = if let Some(id) = self.window_ids.get(&draft.key).copied() {
                id
            } else {
                let id = WindowId::new(self.next_window_id);
                self.next_window_id = self.next_window_id.checked_add(1).ok_or_else(|| {
                    WindowsInventoryError::new("assign window identity", "counter overflow")
                })?;
                self.window_ids.insert(draft.key, id);
                id
            };
            targets.windows.insert(
                id,
                WindowNativeIdentity {
                    raw: draft.key.raw,
                    process_id: draft.key.process_id,
                    thread_id: draft.thread_id,
                },
            );
            windows.push(WindowInfo {
                id,
                title: draft.title,
                class_name: draft.class_name,
                process_id: draft.key.process_id,
                bounds: draft.bounds,
                client_bounds: draft.client_bounds,
                state: draft.state,
                flags: draft.flags,
            });
        }

        self.generation = generation;
        Ok(WindowsInventorySnapshot {
            inventory: WindowsInventory::new(generation, displays, windows),
            targets,
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(windows)]
fn enumerate_native(
    capture_candidates_only: bool,
) -> Result<NativeSnapshot, WindowsInventoryError> {
    native::enumerate(capture_candidates_only)
}

#[cfg(not(windows))]
fn enumerate_native(
    _capture_candidates_only: bool,
) -> Result<NativeSnapshot, WindowsInventoryError> {
    Err(WindowsInventoryError::new(
        "enumerate Windows inventory",
        "the crate was not compiled for Windows",
    ))
}

#[cfg(test)]
mod tests {
    use runeshot_capture::{CaptureTarget, PhysicalRect};

    use super::{
        DisplayColorMode, DisplayDraft, DisplayRotation, NativeSnapshot, ProviderState,
        WindowDraft, WindowFlags, WindowKey, WindowState,
    };

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect {
        PhysicalRect::new(x, y, width, height).expect("test rectangle has area")
    }

    fn snapshot(window_raw: isize) -> NativeSnapshot {
        NativeSnapshot {
            displays: vec![DisplayDraft {
                key: r"\\.\DISPLAY1".to_owned(),
                handle: 11,
                device_name: r"\\.\DISPLAY1".to_owned(),
                bounds: rect(-1920, 0, 1920, 1080),
                work_area: Some(rect(-1920, 0, 1920, 1040)),
                scale_factor: 1.25,
                is_primary: false,
                rotation: DisplayRotation::Landscape,
                color_mode: DisplayColorMode::Unknown,
            }],
            windows: vec![WindowDraft {
                key: WindowKey {
                    raw: window_raw,
                    process_id: 42,
                },
                thread_id: 7,
                title: "Editor".to_owned(),
                class_name: "EditorWindow".to_owned(),
                bounds: rect(-1800, 100, 800, 600),
                client_bounds: Some(rect(-1792, 132, 784, 560)),
                state: WindowState::Normal,
                flags: WindowFlags::default().with_visible(true),
            }],
        }
    }

    #[test]
    fn ids_stay_stable_while_native_identities_are_present() {
        let mut provider = ProviderState::default();
        let first = provider.integrate(snapshot(100)).unwrap();
        let second = provider.integrate(snapshot(100)).unwrap();

        assert_eq!(
            first.inventory.displays[0].id,
            second.inventory.displays[0].id
        );
        assert_eq!(
            first.inventory.windows[0].id,
            second.inventory.windows[0].id
        );
        assert_eq!(second.inventory.generation, 2);
    }

    #[test]
    fn reused_window_handle_gets_a_new_id_after_an_observed_gap() {
        let mut provider = ProviderState::default();
        let first = provider.integrate(snapshot(100)).unwrap();
        provider.integrate(NativeSnapshot::default()).unwrap();
        let third = provider.integrate(snapshot(100)).unwrap();

        assert_ne!(first.inventory.windows[0].id, third.inventory.windows[0].id);
    }

    #[test]
    fn resolver_is_scoped_to_one_snapshot() {
        let mut provider = ProviderState::default();
        let first = provider.integrate(snapshot(100)).unwrap();
        let display = first.inventory.displays[0].id;
        let window = first.inventory.windows[0].id;

        assert!(first.can_resolve(&CaptureTarget::Display(display)));
        assert!(first.can_resolve(&CaptureTarget::Window(window)));
        assert!(first.can_resolve(&CaptureTarget::Region(rect(0, 0, 1, 1))));

        let empty = provider.integrate(NativeSnapshot::default()).unwrap();
        assert!(!empty.can_resolve(&CaptureTarget::Display(display)));
        assert!(!empty.can_resolve(&CaptureTarget::Window(window)));
    }

    #[cfg(windows)]
    #[test]
    fn display_resolver_preserves_identity_for_live_revalidation() {
        let mut provider = ProviderState::default();
        let snapshot = provider.integrate(snapshot(100)).unwrap();
        let display = &snapshot.inventory.displays[0];
        let identity = snapshot
            .display_identity(display.id)
            .expect("display identity belongs to this snapshot");

        assert_eq!(identity.raw, 11);
        assert_eq!(identity.device_name, display.device_name);
        assert_eq!(identity.bounds, display.bounds);
    }

    #[test]
    fn capture_candidate_filters_non_user_windows() {
        let mut provider = ProviderState::default();
        let snapshot = provider.integrate(snapshot(100)).unwrap();
        let mut window = snapshot.inventory.windows[0].clone();
        assert!(window.is_capture_candidate());

        window.flags = WindowFlags::default();
        assert!(!window.is_capture_candidate(), "invisible");
        window.flags = WindowFlags::default()
            .with_visible(true)
            .with_tool_window(true);
        assert!(!window.is_capture_candidate(), "tool window");
        window.flags = WindowFlags::default()
            .with_visible(true)
            .with_shell_window(true);
        assert!(!window.is_capture_candidate(), "shell window");
        window.flags = WindowFlags::default()
            .with_visible(true)
            .with_own_process(true);
        assert!(!window.is_capture_candidate(), "own process");
        window.flags = WindowFlags::default().with_visible(true);
        window.state = WindowState::Minimized;
        assert!(!window.is_capture_candidate(), "minimized");
        window.state = WindowState::Cloaked;
        assert!(!window.is_capture_candidate(), "cloaked");
        window.state = WindowState::Normal;
        window.title.clear();
        assert!(!window.is_capture_candidate(), "untitled");
    }

    #[cfg(windows)]
    #[test]
    fn native_inventory_is_coherent_on_the_current_desktop() {
        let provider = super::WindowsInventoryProvider::new();
        let snapshot = provider
            .snapshot()
            .expect("native inventory should enumerate");
        let inventory = snapshot.inventory();

        assert!(
            !inventory.displays.is_empty(),
            "a live Windows desktop must expose at least one monitor"
        );
        assert!(inventory.displays.iter().all(super::DisplayInfo::is_valid));
        assert!(
            inventory
                .displays
                .iter()
                .all(|display| snapshot.can_resolve(&CaptureTarget::Display(display.id)))
        );
        assert!(
            inventory
                .windows
                .iter()
                .all(|window| snapshot.can_resolve(&CaptureTarget::Window(window.id)))
        );

        let capture_snapshot = provider
            .capture_snapshot()
            .expect("capture inventory should enumerate");
        assert!(
            !capture_snapshot.inventory().displays.is_empty(),
            "capture inventory must include the live displays"
        );
        assert!(capture_snapshot.inventory().windows.iter().all(|window| {
            window.is_capture_candidate()
                && capture_snapshot.can_resolve(&CaptureTarget::Window(window.id))
        }));
    }
}
