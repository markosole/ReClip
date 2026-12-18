//! Rune/Windows process composition. Native capture and delivery stay out of UI/domain crates.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{
    App, AppHandle, DisplayTarget, Pixels, Shortcut, ShortcutError, ShortcutId, Tray, TrayEvent,
    TrayIcon, TrayItem, TraySpec, WindowSpec,
};
use runeshot_app::{
    CaptureFollowUp, CapturePreviewDisplay, DocumentGeneration, DocumentMetadata,
    DocumentOperationToken, DocumentRegistry, DocumentRenderSnapshot, DocumentRoute,
    DocumentRuntime, DocumentRuntimeSummary, EditorWorkspaceMode, ExportArtifactId,
    PreferenceChange, ScreenshotPreferences, ThemePreference,
};
use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect, WindowId};
use runeshot_domain::{DipRect, DocumentId, DocumentSize, RecordingSessionId};
use runeshot_export::{FlattenOutput, PixelFormat, PixelSurface};
use runeshot_platform_windows::{
    DisplayInfo, WindowsInventory, WindowsInventoryProvider, WindowsInventorySnapshot,
    WindowsStillCapture, capture_desktop_rect, flush_desktop_composition, has_multiple_displays,
    play_capture_notification, recording_thumbnail,
};
use runeshot_ui::capture_preview::{
    PreviewAction, PreviewId, PreviewState, THUMBNAIL_SIZE, configured_preview,
};
use runeshot_ui::overlay_spike::{
    FrozenWindowMetadata, OverlayDisplay, OverlayIntent, OverlayMode, OverlayState,
    shared_selection_for_displays,
};
use runeshot_ui::recording_controller::{
    ControllerState, ControllerStatus, RecordingIntent, configured_controller, controller_placement,
};
use runeshot_ui::{
    AutosaveEdits, CaptureIntent, CaptureMode, EditorIntent, SelectionMode, SettingsIntent,
    SettingsOutput, State, ThemeMode, UiIntent, UpdateStatus,
};

use crate::document_output::{
    DocumentOutputCoordinator, DocumentOutputPublisher, ImageSave, OutputCompletion,
    PendingOutputLimits, WindowsDocumentOutputPublisher, clipboard_image, preview_notice_warning,
};
use crate::preferences::{PreferenceBroker, SettingsStore};
use crate::recording::{ControllerAvailability, RecordingSession, RecordingUpdate};
use crate::updates::{self, UpdateController};
use crate::{
    CaptureSelection, DisplaySurface, DocumentRenderQueue, RenderPurpose, RenderQueueLimits,
    captured_surface_owned, compose_selection, physical_rect,
};

const INSTANCE_ID: &str = "com.runeshot.desktop";
// Reuse hidden Windows swapchains through a burst of captures, then release them at idle.
const SELECTOR_SURFACE_GRACE: Duration = if cfg!(windows) {
    Duration::from_secs(10)
} else {
    Duration::ZERO
};
const SELECTOR_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
const DOCUMENT_RENDER_MAX_ITEMS: usize = 8;
const DOCUMENT_RENDER_MAX_SEMANTIC_BYTES: usize = 8 * 1024 * 1024;
const PENDING_OUTPUT_MAX_ITEMS: usize = 8;
const PENDING_OUTPUT_MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone)]
struct OverlaySlot {
    display: OverlayDisplay,
    native_display: rune::Display,
    handle: rune::OverlayHandle<OverlayState>,
}

#[derive(Clone)]
struct RuntimeHandles {
    main: AppHandle<State>,
    overlays: Vec<OverlaySlot>,
    capture_preview: rune::OverlayHandle<PreviewState>,
    recording_controller: Option<rune::OverlayHandle<ControllerState>>,
    intent_sender: mpsc::Sender<UiIntent>,
    capture_shortcut: Option<Arc<CaptureShortcut>>,
}

struct CaptureShortcut {
    registration: Mutex<Option<ShortcutId>>,
    tray: Arc<Mutex<Option<Tray>>>,
}

fn register_capture_shortcut(
    main: &AppHandle<State>,
    shortcut: Shortcut,
) -> Result<ShortcutId, ShortcutError> {
    main.register_shortcut(shortcut, |state, _| state.begin_capture())
}

fn capture_shortcut_error(shortcut: &str, error: &ShortcutError) -> String {
    if *error == ShortcutError::Conflict {
        format!("{shortcut} is already in use. Choose another capture shortcut.")
    } else {
        format!("Could not register capture shortcut {shortcut}: {error}")
    }
}

struct CaptureSession {
    inventory: WindowsInventorySnapshot,
    capture_mode: CaptureMode,
    mode: OverlayMode,
    countdown_seconds: u8,
}

#[derive(Debug)]
struct DocumentRenderRequest {
    document_id: DocumentId,
    purpose: RenderPurpose,
    snapshot: DocumentRenderSnapshot,
    summary: DocumentRuntimeSummary,
    _staging_reservation: DocumentRenderStagingReservation,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct DocumentRenderStagingUsage {
    items: usize,
    semantic_bytes: usize,
}

#[derive(Debug)]
struct DocumentRenderStagingBudget {
    max_items: usize,
    max_semantic_bytes: usize,
    usage: Mutex<DocumentRenderStagingUsage>,
}

impl DocumentRenderStagingBudget {
    fn new(max_items: usize, max_semantic_bytes: usize) -> Self {
        assert!(max_items > 0, "staging item limit must be non-zero");
        assert!(
            max_semantic_bytes > 0,
            "staging semantic-byte limit must be non-zero"
        );
        Self {
            max_items,
            max_semantic_bytes,
            usage: Mutex::new(DocumentRenderStagingUsage::default()),
        }
    }

    fn try_reserve(
        self: &Arc<Self>,
        semantic_bytes: usize,
    ) -> Result<DocumentRenderStagingReservation, DocumentRenderStagingError> {
        let mut usage = lock(&self.usage);
        if usage.items >= self.max_items {
            return Err(DocumentRenderStagingError::ItemFull {
                queued_items: usage.items,
            });
        }
        let Some(next_bytes) = usage.semantic_bytes.checked_add(semantic_bytes) else {
            return Err(DocumentRenderStagingError::ByteFull {
                requested_semantic_bytes: semantic_bytes,
                queued_semantic_bytes: usage.semantic_bytes,
            });
        };
        if next_bytes > self.max_semantic_bytes {
            return Err(DocumentRenderStagingError::ByteFull {
                requested_semantic_bytes: semantic_bytes,
                queued_semantic_bytes: usage.semantic_bytes,
            });
        }
        usage.items += 1;
        usage.semantic_bytes = next_bytes;
        drop(usage);
        Ok(DocumentRenderStagingReservation {
            budget: Arc::clone(self),
            semantic_bytes,
        })
    }

    #[cfg(test)]
    fn usage(&self) -> DocumentRenderStagingUsage {
        *lock(&self.usage)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DocumentRenderStagingError {
    ItemFull {
        queued_items: usize,
    },
    ByteFull {
        requested_semantic_bytes: usize,
        queued_semantic_bytes: usize,
    },
}

impl DocumentRenderStagingError {
    fn status(self) -> String {
        match self {
            Self::ItemFull { queued_items } => {
                format!("Output staging is busy with {queued_items} queued items; try again")
            }
            Self::ByteFull {
                requested_semantic_bytes,
                queued_semantic_bytes,
            } => format!(
                "Output staging byte budget is full: requested {requested_semantic_bytes} bytes with {queued_semantic_bytes} bytes queued"
            ),
        }
    }
}

#[derive(Debug)]
struct DocumentRenderStagingReservation {
    budget: Arc<DocumentRenderStagingBudget>,
    semantic_bytes: usize,
}

impl Drop for DocumentRenderStagingReservation {
    fn drop(&mut self) {
        let mut usage = lock(&self.budget.usage);
        debug_assert!(usage.items > 0);
        debug_assert!(usage.semantic_bytes >= self.semantic_bytes);
        usage.items -= 1;
        usage.semantic_bytes -= self.semantic_bytes;
    }
}

struct Worker {
    handles: RuntimeHandles,
    inventory: WindowsInventoryProvider,
    capture: WindowsStillCapture,
    session: Option<CaptureSession>,
    capture_preview: Option<PendingCapturePreview>,
    recording: Option<RecordingSession>,
    recording_preview: crate::video_preview::PreviewHost,
    queued_recording_preview: Option<CompletedRecording>,
    quitting: bool,
    document_apps: HashMap<DocumentId, AppHandle<State>>,
    document_registry: DocumentRegistry,
    document_render_sender: mpsc::SyncSender<DocumentRenderRequest>,
    document_render_receiver: mpsc::Receiver<DocumentRenderRequest>,
    document_render_staging: Arc<DocumentRenderStagingBudget>,
    document_render_queue: DocumentRenderQueue,
    document_raster: crate::document_render::DocumentRasterWorker,
    document_outputs: DocumentOutputCoordinator,
    output_publisher: WindowsDocumentOutputPublisher,
    next_output_artifact: u64,
    next_document_number: u64,
    document_ready_sender: mpsc::Sender<DocumentReady>,
    document_ready_receiver: mpsc::Receiver<DocumentReady>,
    autosaved_documents: HashMap<DocumentId, CaptureAutosave>,
    active_autosave: Option<ActiveAutosave>,
    folder_dialog_open: bool,
    preferences: PreferenceBroker<SettingsStore>,
    preference_warning: Option<String>,
    updates: UpdateController,
}

struct DocumentReady {
    id: DocumentId,
    app: AppHandle<State>,
}

struct CapturedScreenshot {
    id: DocumentId,
    surface: PixelSurface,
    output: ScreenshotOutput,
}

struct ScreenshotOutput {
    status: String,
    autosave: Option<CaptureAutosave>,
}

struct CompletedRecording {
    id: RecordingSessionId,
    capture_display: DisplayTarget,
    path: PathBuf,
    auto_saved: bool,
    status: &'static str,
    follow_up: CaptureFollowUp,
}

enum PreviewCapture {
    Screenshot(CapturedScreenshot),
    Recording(CompletedRecording),
}

impl PreviewCapture {
    fn id(&self) -> PreviewId {
        match self {
            Self::Screenshot(capture) => PreviewId::Screenshot(capture.id),
            Self::Recording(capture) => PreviewId::Recording(capture.id),
        }
    }
}

struct PendingCapturePreview {
    capture: PreviewCapture,
    expires_at: Instant,
}

struct CaptureAutosave {
    output: ImageSave,
    edits: AutosaveEdits,
}

struct ActiveAutosave {
    token: DocumentOperationToken,
    job: std::thread::JoinHandle<Result<PathBuf, String>>,
}

impl ActiveAutosave {
    fn start(
        output: ImageSave,
        snapshot: DocumentRenderSnapshot,
        wake: mpsc::Sender<UiIntent>,
    ) -> std::io::Result<Self> {
        let token = snapshot.token();
        let job = std::thread::Builder::new()
            .name("runeshot-autosave".into())
            .spawn(move || {
                let result = output.publish_snapshot(&snapshot);
                let _ = wake.send(UiIntent::CaptureAutosaveReady(token));
                result
            })?;
        Ok(Self { token, job })
    }

    fn finish(self) -> Result<PathBuf, String> {
        self.job
            .join()
            .unwrap_or_else(|_| Err("autosave worker stopped".into()))
    }
}

fn load_preferences(verification: bool) -> PreferenceBroker<SettingsStore> {
    let settings = if verification {
        crate::verification::settings_path().map_or_else(SettingsStore::disabled, SettingsStore::at)
    } else {
        SettingsStore::for_current_user()
    };
    PreferenceBroker::load(settings.clone(), Instant::now()).unwrap_or_else(|error| {
        PreferenceBroker::defaults(settings, format!("Could not load settings: {error}"))
    })
}

struct LaunchFlags {
    verification: bool,
    verify_capture_flow: bool,
    annotation_fixture: bool,
}

impl LaunchFlags {
    fn take_from(args: &mut Vec<String>) -> Self {
        let verification = args.iter().any(|arg| arg == "--verification-session");
        let result = Self {
            verification,
            verify_capture_flow: args.iter().any(|arg| arg == "--verification-keep-running"),
            annotation_fixture: verification
                && args
                    .iter()
                    .any(|arg| arg == "--verification-annotation-fixture"),
        };
        args.retain(|arg| {
            !matches!(
                arg.as_str(),
                "--verification-session"
                    | "--verification-keep-running"
                    | "--verification-annotation-fixture"
            )
        });
        result
    }
}

#[cfg(windows)]
#[allow(
    clippy::default_trait_access,
    reason = "Rune does not re-export wgpu::Features"
)]
fn warm_selector_gpu() {
    rune::warm_gpu(Default::default());
}

pub fn run() {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let LaunchFlags {
        verification,
        verify_capture_flow,
        annotation_fixture,
    } = LaunchFlags::take_from(&mut args);
    if verification && let Err(error) = crate::verification::configure_output_profile() {
        eprintln!("ReClip verification profile: {error}");
        return;
    }
    if !verification && !rune::single_instance(INSTANCE_ID) {
        return;
    }

    let preferences = load_preferences(verification);
    let startup_preferences = preferences.snapshot().clone();
    let tray = Arc::new(Mutex::new(None::<Tray>));
    let tray_lifetime = tray.clone();
    rune::run_windows_with_args(rune::RunOptions::default(), args, move |displays| {
        let (intent_sender, intent_receiver) = mpsc::channel();
        let overlay_displays = displays
            .iter()
            .enumerate()
            .map(|(index, display)| OverlayDisplay::from_rune(index, display))
            .collect::<Vec<_>>();
        let shared = shared_selection_for_displays(&overlay_displays);
        let recording_available = cfg!(windows) && !displays.is_empty();

        let opens_from_tray =
            !verification || std::env::var_os("RUNESHOT_VERIFICATION_TRAY_LAUNCHER").is_some();
        let launcher = opens_from_tray || verify_capture_flow;
        let mut main = App::new(if !launcher {
            runeshot_ui::app_spec()
        } else {
            runeshot_ui::launcher_spec()
        })
        .init({
            let intent_sender = intent_sender.clone();
            let startup_preferences = startup_preferences.clone();
            move || {
                let mut state = State::with_intent_sender(intent_sender);
                if recording_available {
                    state = state.with_recording_available();
                }
                state.apply_preferences(&startup_preferences);
                state.set_installed_version(updates::INSTALLED_VERSION);
                if updates::SUPPORTED {
                    state.set_update_status(UpdateStatus::Idle);
                }
                state
            }
        });
        if opens_from_tray {
            #[cfg(windows)]
            warm_selector_gpu();
            main = main
                .windowless()
                .keep_running()
                .release_gpu_when_closed()
                .on_reopen(|state, _, _| {
                    state.begin_capture();
                    true
                });
        } else if verify_capture_flow {
            // A native capture closes the main window before showing the selector.
            main = main.keep_running();
        }
        #[cfg(windows)]
        if launcher {
            main = crate::launcher_window::configure(main);
        }
        let main_handle = main.handle();
        main_handle.set_color_scheme(native_color_scheme(startup_preferences.appearance.theme));
        let capture_shortcut = (!verification).then(|| {
            let capture = Arc::new(CaptureShortcut {
                registration: Mutex::new(None),
                tray: tray.clone(),
            });
            let capture_on_start = capture.clone();
            let app = main_handle.clone();
            let saved = startup_preferences.capture.shortcut.clone();
            main_handle.update(move |state, _| {
                let result = saved.parse::<Shortcut>().and_then(|shortcut| {
                    register_capture_shortcut(&app, shortcut.clone()).map(|id| (id, shortcut))
                });
                match result {
                    Ok((id, shortcut)) => {
                        *lock(&capture_on_start.registration) = Some(id);
                        capture_on_start.update_tray(recording_available, &shortcut);
                    }
                    Err(error) => {
                        let message = capture_shortcut_error(&saved, &error);
                        eprintln!("ReClip: {message}");
                        state.set_settings_status(Some(message));
                    }
                }
            });
            capture
        });

        let mut overlay_slots = Vec::with_capacity(displays.len());
        for (index, display) in displays.iter().enumerate() {
            let state = OverlayState::new(overlay_displays[index].clone(), shared.clone())
                .with_intent_sender(intent_sender.clone());
            let overlay_handle = main.overlay(
                runeshot_ui::overlay_spike::configured_overlay(display)
                    .release_gpu_after(SELECTOR_SURFACE_GRACE),
                state,
            );
            overlay_slots.push(OverlaySlot {
                display: overlay_displays[index].clone(),
                native_display: display.clone(),
                handle: overlay_handle,
            });
        }

        let recording_controller = recording_available.then(|| {
            main.overlay(
                configured_controller(),
                ControllerState::default().with_intent_sender(intent_sender.clone()),
            )
        });

        let capture_preview = main.overlay(
            configured_preview(),
            PreviewState::new(
                intent_sender.clone(),
                ui_theme(startup_preferences.appearance.theme),
            ),
        );

        let windows = vec![WindowSpec::from_app("runeshot-main", main).boxed()];

        let handles = RuntimeHandles {
            main: main_handle.clone(),
            overlays: overlay_slots,
            capture_preview,
            recording_controller,
            intent_sender: intent_sender.clone(),
            capture_shortcut,
        };
        spawn_worker(
            handles,
            intent_receiver,
            preferences,
            annotation_fixture,
            !verification || crate::verification::test_profile().is_some(),
        );
        if opens_from_tray {
            match create_tray(
                main_handle.clone(),
                intent_sender.clone(),
                recording_available,
            ) {
                Ok(value) => *lock(&tray) = Some(value),
                Err(error) => eprintln!("ReClip tray unavailable: {error}"),
            }
        }
        if updates::SUPPORTED && !verification && startup_preferences.check_updates_on_startup {
            main_handle.update(move |_, _| {
                let _ = intent_sender.send(UiIntent::Settings(SettingsIntent::CheckForUpdates {
                    manual: false,
                }));
            });
        }
        windows
    });
    drop(lock(&tray_lifetime).take());
    if !verification {
        rune::release_instance();
    }
}

fn create_tray(
    main: AppHandle<State>,
    intent_sender: mpsc::Sender<UiIntent>,
    recording_available: bool,
) -> Result<Tray, rune::TrayError> {
    let spec = TraySpec::new("runeshot", "ReClip", tray_icon())
        .tooltip("ReClip")
        .menu(tray_menu(recording_available, None));
    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => open_tray_menu(&main),
        TrayEvent::Menu(id) if id == "new" => {
            main.update(|state, _| {
                state.capture_mode = CaptureMode::Image;
                state.begin_capture();
            });
        }
        TrayEvent::Menu(id) if id == "record" => {
            let _disconnected = intent_sender.send(recording_request());
        }
        TrayEvent::Menu(id) if id == "open" => open_tray_menu(&main),
        TrayEvent::Menu(id) if id == "preferences" => {
            let _disconnected = intent_sender.send(UiIntent::OpenPreferences { document_id: None });
        }
        TrayEvent::Menu(id) if id == "workspace-standard" => {
            let _disconnected = intent_sender.send(UiIntent::Preference(
                PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Standard),
            ));
        }
        TrayEvent::Menu(id) if id == "workspace-expert" => {
            let _disconnected = intent_sender.send(UiIntent::Preference(
                PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Expert),
            ));
        }
        TrayEvent::Menu(id) if id == "quit" && intent_sender.send(UiIntent::Quit).is_err() => {
            main.quit();
        }
        TrayEvent::Menu(id) if id == "quit" => {}
        _ => {}
    })
}

fn open_tray_menu(main: &AppHandle<State>) {
    main.update(|state, _| state.show_launcher());
    main.open();
}

fn recording_request() -> UiIntent {
    UiIntent::Capture(CaptureIntent::Begin {
        capture_mode: CaptureMode::Video,
        selection_mode: SelectionMode::Region,
        countdown_enabled: false,
    })
}

impl CaptureShortcut {
    fn update_tray(&self, recording_available: bool, shortcut: &Shortcut) {
        if let Some(tray) = lock(&self.tray).as_ref() {
            let label = shortcut.keycaps().join("+");
            tray.set_tooltip(format!("ReClip ({label})"));
            tray.set_menu(tray_menu(recording_available, Some(&label)));
        }
    }
}

fn tray_menu(recording_available: bool, shortcut: Option<&str>) -> Vec<TrayItem> {
    let screenshot = shortcut.map_or_else(
        || "New screenshot".to_owned(),
        |label| format!("New screenshot\t{label}"),
    );
    let mut items = vec![TrayItem::action("new", screenshot)];
    if recording_available {
        items.push(TrayItem::action("record", "Record video"));
    }
    items.extend([
        TrayItem::action("open", "Open ReClip"),
        TrayItem::Separator,
        TrayItem::action("preferences", "Settings…"),
        // Both actions remain enabled after the opposite selection because Rune's current tray
        // contract is a static flat menu. The broker still treats re-selecting a mode as a no-op.
        TrayItem::action("workspace-standard", "Editor workspace: Standard"),
        TrayItem::action("workspace-expert", "Editor workspace: Expert"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ]);
    items
}

fn tray_icon() -> TrayIcon {
    const SIZE: usize = 32;
    // Straight RGBA, rendered from reclip.svg for the Windows notification area.
    const PIXELS: &[u8; SIZE * SIZE * 4] = include_bytes!("../assets/runeshot-tray.rgba");
    TrayIcon::rgba(SIZE as u32, SIZE as u32, PIXELS.to_vec())
}

fn spawn_worker(
    handles: RuntimeHandles,
    receiver: mpsc::Receiver<UiIntent>,
    preferences: PreferenceBroker<SettingsStore>,
    annotation_fixture: bool,
    clean_recording_clipboard: bool,
) {
    let error_main = handles.main.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("runeshot-desktop-workflow".to_owned())
        .spawn(move || {
            if clean_recording_clipboard
                && let Err(error) = crate::video_preview::cleanup_recording_clipboard()
            {
                eprintln!("ReClip could not clean its recording clipboard cache: {error}");
            }
            let (document_ready_sender, document_ready_receiver) = mpsc::channel();
            let (document_render_sender, document_render_receiver) =
                mpsc::sync_channel(DOCUMENT_RENDER_MAX_ITEMS);
            let document_render_staging = Arc::new(DocumentRenderStagingBudget::new(
                DOCUMENT_RENDER_MAX_ITEMS,
                DOCUMENT_RENDER_MAX_SEMANTIC_BYTES,
            ));
            let mut preferences = preferences;
            let preference_warning = preferences.take_warning();
            let wake = handles.intent_sender.clone();
            let document_raster = crate::document_render::DocumentRasterWorker::new(move || {
                let _ = wake.send(UiIntent::DocumentRenderReady);
            });
            let mut worker = Worker {
                handles,
                inventory: WindowsInventoryProvider::new(),
                capture: WindowsStillCapture::default().with_cursor_visible(false),
                session: None,
                capture_preview: None,
                recording: None,
                recording_preview: crate::video_preview::PreviewHost::default(),
                queued_recording_preview: None,
                quitting: false,
                document_apps: HashMap::new(),
                document_registry: DocumentRegistry::default(),
                document_render_sender,
                document_render_receiver,
                document_render_staging,
                document_raster,
                document_render_queue: DocumentRenderQueue::new(
                    RenderQueueLimits::new(
                        DOCUMENT_RENDER_MAX_ITEMS,
                        DOCUMENT_RENDER_MAX_SEMANTIC_BYTES,
                    )
                    .expect("fixed render queue limits are non-zero"),
                ),
                document_outputs: DocumentOutputCoordinator::new(PendingOutputLimits::new(
                    PENDING_OUTPUT_MAX_ITEMS,
                    PENDING_OUTPUT_MAX_BYTES,
                )),
                output_publisher: WindowsDocumentOutputPublisher,
                next_output_artifact: 1,
                next_document_number: 1,
                document_ready_sender,
                document_ready_receiver,
                autosaved_documents: HashMap::new(),
                active_autosave: None,
                folder_dialog_open: false,
                preferences,
                preference_warning,
                updates: UpdateController::default(),
            };
            if let Some(warning) = worker.preference_warning.clone() {
                worker
                    .handles
                    .main
                    .update(move |state, _| state.set_status(warning));
            }
            if annotation_fixture {
                let result = if std::env::var_os("RUNESHOT_VERIFICATION_STRESS_CANVAS").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                {
                    let runtime = runeshot_ui::verification_stress_document();
                    let source = runtime.background().surface();
                    eprintln!(
                        "Verification canvas {}x{} with {} root nodes",
                        source.width(),
                        source.height(),
                        runtime.editor().document().nodes().len()
                    );
                    runeshot_export::flatten_document(
                        runtime.background().surface(),
                        runtime.editor().document(),
                    )
                    .map_err(|e| e.to_string())
                    .and_then(|render| rune_pixels_owned(render.surface))
                    .and_then(|pixels| worker.open_prepared_document(runtime, pixels, None))
                } else {
                    worker.open_document(
                        DocumentId::new(),
                        runeshot_ui::verification_ink_surface(),
                        None,
                    )
                };
                if let Err(error) = result {
                    eprintln!("Could not open annotation verification document: {error}");
                }
            }
            worker.run(&receiver);
        })
    {
        let message = format!("Could not start the capture worker: {error}");
        error_main.update(move |state, _| state.set_error(message));
        eprintln!("ReClip capture worker unavailable");
    }
}

impl Worker {
    fn run(&mut self, receiver: &mpsc::Receiver<UiIntent>) {
        loop {
            let now = Instant::now();
            let timeout = self
                .preferences
                .time_until_write(now)
                .into_iter()
                .chain(
                    self.recording
                        .as_ref()
                        .map(|active| active.time_until_poll(now)),
                )
                .chain(
                    self.capture_preview
                        .as_ref()
                        .map(|preview| preview.expires_at.saturating_duration_since(now)),
                )
                .min();
            let intent = if let Some(timeout) = timeout {
                match receiver.recv_timeout(timeout) {
                    Ok(intent) => Some(intent),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match receiver.recv() {
                    Ok(intent) => Some(intent),
                    Err(_) => break,
                }
            };
            if let Some(intent) = intent {
                if matches!(intent, UiIntent::Quit) {
                    self.quitting = true;
                } else if !self.quitting || matches!(intent, UiIntent::VideoPreviewReady) {
                    self.handle(intent);
                }
            }
            let now = Instant::now();
            if self
                .capture_preview
                .as_ref()
                .is_some_and(|preview| now >= preview.expires_at)
            {
                let _ = self.take_capture_preview();
            }
            if self.quitting {
                self.cancel_recording_for_shutdown(now);
            }
            self.poll_recording(now);
            if !self.quitting
                && self.session.is_none()
                && self.recording.is_none()
                && let Some(recording) = self.queued_recording_preview.take()
            {
                self.deliver_recording_feedback(recording);
            }
            if self.quitting && self.recording.is_none() && !self.recording_preview.is_busy() {
                break;
            }
            if let Err(error) = self.preferences.flush_due(now) {
                let message = format!("ReClip settings write failed; retrying: {error}");
                self.preference_warning = Some(message.clone());
                self.broadcast_status(&message);
                eprintln!("{message}");
            }
        }
        let _ = self.take_capture_preview();
        self.drain_document_handles();
        for id in self.autosaved_documents.keys().copied().collect::<Vec<_>>() {
            self.flush_capture_edit(id, None);
        }
        if let Err(error) = self.preferences.flush_pending() {
            eprintln!("ReClip settings shutdown write failed: {error}");
        }
        let _ = self.recording_preview.close();
        if self.quitting {
            self.handles.main.quit();
        }
    }

    fn handle(&mut self, intent: UiIntent) {
        self.drain_document_handles();
        let capture_workflow = matches!(
            &intent,
            UiIntent::Capture(CaptureIntent::Begin { .. })
                | UiIntent::Overlay(OverlayIntent::Confirm { .. })
        );
        let recording_workflow = match &intent {
            UiIntent::Capture(CaptureIntent::Begin { capture_mode, .. }) => {
                *capture_mode == CaptureMode::Video
            }
            UiIntent::Overlay(OverlayIntent::Confirm { .. }) => self
                .session
                .as_ref()
                .is_some_and(|session| session.capture_mode == CaptureMode::Video),
            UiIntent::Recording { .. } => true,
            _ => false,
        };
        let source_document = match &intent {
            UiIntent::Document { document_id, .. }
            | UiIntent::DocumentRuntimeChanged { document_id, .. }
            | UiIntent::DocumentRenderDecision { document_id, .. } => Some(*document_id),
            _ => None,
        };
        let result = self.dispatch_intent(intent);
        if let Err(message) = result {
            if capture_workflow {
                self.session = None;
                self.close_overlays();
            }
            if recording_workflow {
                self.show_recording_error(message.clone());
            } else {
                self.show_error(source_document, message.clone());
            }
            eprintln!("ReClip: {message}");
        }
    }

    fn dispatch_intent(&mut self, intent: UiIntent) -> Result<(), String> {
        match intent {
            UiIntent::Capture(CaptureIntent::Begin {
                capture_mode,
                selection_mode,
                countdown_enabled,
            }) => self.begin_capture(capture_mode, selection_mode, countdown_enabled),
            UiIntent::Capture(CaptureIntent::CancelSelection) => {
                self.cancel_capture();
                Ok(())
            }
            UiIntent::Overlay(intent) => self.dispatch_overlay_intent(intent),
            UiIntent::CapturePreview { id, action } => self.handle_capture_preview(id, action),
            UiIntent::Recording { session_id, intent } => {
                self.handle_recording_intent(session_id, intent)
            }
            UiIntent::VideoPreview { window_id, action } => {
                if let Some(status) = self.recording_preview.dispatch(
                    window_id,
                    action,
                    &self.preferences.snapshot().recording,
                    &self.handles.intent_sender,
                ) {
                    self.handles
                        .main
                        .update(move |state, _| state.set_status(status));
                }
                Ok(())
            }
            UiIntent::VideoPreviewReady => {
                let theme = ui_theme(self.preferences.snapshot().appearance.theme);
                if let Some(status) = self.recording_preview.drain(theme) {
                    self.handles
                        .main
                        .update(move |state, _| state.set_status(status));
                }
                Ok(())
            }
            UiIntent::Document {
                document_id,
                intent,
            } => self.dispatch_document_intent(document_id, intent),
            UiIntent::DocumentRuntimeChanged {
                document_id,
                summary,
                preview_current,
            } => self.apply_document_runtime_summary(document_id, summary, preview_current),
            UiIntent::DocumentRenderReady => {
                self.drain_document_render_requests();
                Ok(())
            }
            UiIntent::CaptureAutosaveReady(token) => {
                if self
                    .active_autosave
                    .as_ref()
                    .is_some_and(|active| active.token == token)
                {
                    self.join_capture_autosave(token.document_id);
                    self.schedule_capture_autosave();
                }
                Ok(())
            }
            UiIntent::DocumentRenderDecision {
                document_id,
                artifact_id,
                token,
                accepted,
            } => self.complete_document_output(document_id, artifact_id, token, accepted),
            UiIntent::Editor(EditorIntent::Share) => {
                Err("Sharing is not available yet; use Copy or Save.".to_owned())
            }
            UiIntent::Editor(EditorIntent::Copy | EditorIntent::Save | EditorIntent::Export(_)) => {
                Err("The editor command is missing its document identity.".to_owned())
            }
            UiIntent::Preference(change) => {
                self.update_preferences(change);
                Ok(())
            }
            UiIntent::SetTheme(theme) => {
                let preference = match theme {
                    ThemeMode::System => ThemePreference::System,
                    ThemeMode::Dark => ThemePreference::Dark,
                    ThemeMode::Light => ThemePreference::Light,
                };
                self.update_preferences(PreferenceChange::SetTheme(preference));
                Ok(())
            }
            UiIntent::OpenPreferences { document_id } => {
                self.open_preferences(document_id);
                Ok(())
            }
            UiIntent::Settings(intent) => {
                self.handle_settings_intent(intent);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn dispatch_document_intent(
        &mut self,
        id: DocumentId,
        intent: EditorIntent,
    ) -> Result<(), String> {
        match intent {
            EditorIntent::Copy => self.request_document_render(id, RenderPurpose::Copy),
            EditorIntent::Save => self.request_document_render(id, RenderPurpose::Save),
            EditorIntent::Export(format) => self.export_image(id, format),
            EditorIntent::Close => {
                self.close_document(id);
                Ok(())
            }
            EditorIntent::Share => {
                Err("Sharing is not available yet; use Copy or Save.".to_owned())
            }
            EditorIntent::SelectTool(_) | EditorIntent::Undo | EditorIntent::Redo => Ok(()),
        }
    }

    fn dispatch_overlay_intent(&mut self, intent: OverlayIntent) -> Result<(), String> {
        match intent {
            OverlayIntent::Cancel => self.cancel_capture(),
            OverlayIntent::SetMode(mode) => {
                if let Some(session) = &mut self.session {
                    session.mode = mode;
                    for overlay in &self.handles.overlays {
                        overlay
                            .handle
                            .update(move |state, _| state.apply_mode(mode));
                    }
                }
            }
            OverlayIntent::SetMedia(capture_mode) => {
                if capture_mode == CaptureMode::Video && !self.recording_available() {
                    return Ok(());
                }
                if let Some(session) = &mut self.session {
                    session.capture_mode = capture_mode;
                    for overlay in &self.handles.overlays {
                        overlay
                            .handle
                            .update(move |state, _| state.media = capture_mode);
                    }
                }
            }
            OverlayIntent::SetRecordingCountdown(seconds) => {
                if let Some(session) = &mut self.session
                    && matches!(seconds, 0 | 3 | 5)
                {
                    session.countdown_seconds = seconds;
                    for overlay in &self.handles.overlays {
                        overlay
                            .handle
                            .update(move |state, _| state.set_recording_countdown(seconds));
                    }
                }
            }
            OverlayIntent::Confirm { rect, window_id } => {
                return self.confirm(rect, window_id.map(WindowId::new));
            }
            OverlayIntent::ShowHelp => {}
        }
        Ok(())
    }

    fn begin_capture(
        &mut self,
        capture_mode: CaptureMode,
        selection_mode: SelectionMode,
        countdown_enabled: bool,
    ) -> Result<(), String> {
        let recording_available = self.recording_available();
        if capture_mode == CaptureMode::Video && !recording_available {
            if self.recording.is_some() {
                if let Some(controller) = &self.handles.recording_controller {
                    // Explicitly choosing Record again focuses the existing controls, which
                    // also gives keyboard-only users access without activating them on show.
                    controller.request_keys();
                }
                self.show_recording_result(
                    "Recording already active. Use its controls to stop or cancel.".to_owned(),
                );
                return Ok(());
            }
            return Err("Video capture is unavailable on this desktop.".to_owned());
        }
        let countdown_seconds = if countdown_enabled { 3 } else { 0 };
        let _ = self.take_capture_preview();
        // After a long idle, prepare the renderer while the broker enumerates the desktop.
        #[cfg(windows)]
        warm_selector_gpu();
        self.handles
            .main
            .update(|state, _| state.restore_launcher_window_size());
        self.handles.main.close();
        let inventory = self
            .inventory
            .capture_snapshot()
            .map_err(|error| error.to_string())?;
        let presentations = self
            .handles
            .overlays
            .iter()
            .map(|slot| slot.display.clone())
            .collect::<Vec<_>>();
        overlay_display_order(&presentations, inventory.inventory())?;
        let mode = match selection_mode {
            SelectionMode::Region => OverlayMode::Region,
            SelectionMode::Window => OverlayMode::Window,
            SelectionMode::Fullscreen => OverlayMode::Display,
        };
        let shared = shared_selection_for_displays(&presentations);
        let frozen_windows = inventory
            .inventory()
            .windows
            .iter()
            .filter_map(|window| {
                let bounds = visible_window_bounds(window.bounds, &inventory.inventory().displays)?;
                Some(FrozenWindowMetadata::new(
                    window.id.get(),
                    window.title.clone(),
                    document_rect(bounds),
                ))
            })
            .collect::<Vec<_>>();

        for slot in &self.handles.overlays {
            let shared = shared.clone();
            let frozen_windows = frozen_windows.clone();
            slot.handle.update(move |state, _| {
                state.start_session(shared);
                state.media = capture_mode;
                state.set_recording_available(recording_available);
                state.set_recording_countdown(countdown_seconds);
                state.apply_mode(mode);
                state.set_frozen_windows(frozen_windows);
            });
            slot.handle.show();
        }
        if let Some(primary) = self.handles.overlays.first() {
            primary.handle.request_keys();
        }
        self.session = Some(CaptureSession {
            inventory,
            capture_mode,
            mode,
            countdown_seconds,
        });
        Ok(())
    }

    fn confirm(
        &mut self,
        rect: runeshot_domain::DocumentRect,
        selected_window: Option<WindowId>,
    ) -> Result<(), String> {
        let bounds = physical_rect(rect).map_err(|error| error.to_string())?;
        let session = self
            .session
            .take()
            .ok_or_else(|| "no frozen capture is awaiting confirmation".to_owned())?;
        let selection = selection_for_mode(
            session.mode,
            bounds,
            selected_window,
            session.inventory.inventory(),
        )?;
        if session.capture_mode == CaptureMode::Video {
            return self.start_recording(session.inventory, selection, session.countdown_seconds);
        }
        self.close_overlays();
        if !matches!(selection, CaptureSelection::Window(_)) {
            wait_for_desktop_after_selector()?;
        }
        let surface = match selection {
            CaptureSelection::Window(id) => {
                let image = self
                    .capture
                    .capture(&session.inventory, &CaptureTarget::Window(id))
                    .map_err(|error| error.to_string())?;
                captured_surface_owned(image).map_err(|error| error.to_string())?
            }
            CaptureSelection::Display(id) => {
                let display = session
                    .inventory
                    .inventory()
                    .displays
                    .iter()
                    .find(|display| display.id == id)
                    .ok_or_else(|| {
                        "the selected display is missing from the capture inventory".to_owned()
                    })?;
                let image = capture_desktop_rect(&session.inventory, id, display.bounds)
                    .map_err(|error| error.to_string())?;
                captured_surface_owned(image).map_err(|error| error.to_string())?
            }
            CaptureSelection::Region(bounds) => Self::capture_region(&session.inventory, bounds)?,
        };
        let capture_display = screenshot_display(selection, session.inventory.inventory())
            .and_then(|display| self.display_slot(display))
            .map_or(DisplayTarget::Primary, |slot| {
                display_target(&slot.native_display)
            });
        self.deliver_screenshot(surface, capture_display)
    }

    fn display_slot(&self, display: &DisplayInfo) -> Option<&OverlaySlot> {
        self.handles
            .overlays
            .iter()
            .find(|slot| physical_rect(slot.display.bounds()).ok() == Some(display.bounds))
    }

    fn cancel_capture(&mut self) {
        self.session = None;
        self.close_overlays();
    }

    fn close_overlays(&self) {
        let (sender, receiver) = mpsc::channel();
        let wait_for_frame = selectors_visible();
        for overlay in &self.handles.overlays {
            let frame = (wait_for_frame && overlay.handle.surface_description().is_some())
                .then(|| (overlay.handle.clone(), sender.clone()));
            overlay.handle.update(move |state, tx| {
                state.park_session();
                tx.instant();
                if let Some((handle, sender)) = frame {
                    // Take the count on Rune's event thread, after all earlier frames and
                    // before any frame can render the newly parked view.
                    let presents = handle.surface_stats().totals.presents;
                    let _ = sender.send((handle, presents));
                }
            });
        }
        drop(sender);
        let deadline = Instant::now() + SELECTOR_CLOSE_TIMEOUT;
        let mut frames = Vec::new();
        while let Ok(frame) =
            receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            frames.push(frame);
        }
        // Hide after the transparent frame reaches the swapchain. A lost or stalled surface
        // still gets a hide request once the bounded wait expires.
        while Instant::now() < deadline
            && frames.iter().any(|(handle, presents)| {
                handle.surface_stats().totals.presents == *presents
                    && handle.surface_description().is_some()
            })
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        if wait_for_frame && Instant::now() < deadline {
            // The swapchain accepted the blank frame. Give DWM a turn to consume it while
            // the window is still visible, so a rapid reopen can't reveal the old frame.
            let _ = flush_desktop_composition();
        }
        for overlay in &self.handles.overlays {
            overlay.handle.hide();
        }
    }

    fn recording_available(&self) -> bool {
        self.handles.recording_controller.is_some() && self.recording.is_none()
    }

    fn start_recording(
        &mut self,
        inventory: WindowsInventorySnapshot,
        selection: CaptureSelection,
        countdown_seconds: u8,
    ) -> Result<(), String> {
        if self.recording.is_some() {
            return Err("Stop or cancel the active recording before starting another.".to_owned());
        }
        let controller = self
            .handles
            .recording_controller
            .as_ref()
            .ok_or_else(|| "Video capture is unavailable on this desktop.".to_owned())?;
        let (target, display, region) = recording_target(selection, inventory.inventory())?;
        let display_slot = self.display_slot(display).ok_or_else(|| {
            "The recording display changed before recording could start.".to_owned()
        })?;
        let native_display = &display_slot.native_display;
        let placement = controller_placement(native_display, display.work_area.map(document_rect));
        let display = display_target(native_display);

        let recording = RecordingSession::new(
            inventory,
            target,
            region,
            display.clone(),
            countdown_seconds,
            &self.preferences.snapshot().recording,
            Instant::now(),
        )?;
        let session_id = recording.id;
        self.close_overlays();
        controller.update(move |state, _| {
            state.set_status(session_id, ControllerStatus::Starting);
        });
        controller.set_display(display);
        controller.set_placement(Some(placement));
        self.recording = Some(recording);
        controller.show();
        Ok(())
    }

    fn handle_recording_intent(
        &mut self,
        session_id: RecordingSessionId,
        intent: RecordingIntent,
    ) -> Result<(), String> {
        if let Some(active) = &mut self.recording {
            active.request(session_id, intent, Instant::now())?;
        }
        Ok(())
    }

    fn cancel_recording_for_shutdown(&mut self, now: Instant) {
        if let Some(active) = &mut self.recording
            && let Err(error) = active.request(active.id, RecordingIntent::Cancel, now)
        {
            eprintln!("ReClip could not request recording cancellation: {error}");
        }
    }

    fn controller_availability(&self) -> ControllerAvailability {
        let Some(controller) = self.handles.recording_controller.as_ref() else {
            return ControllerAvailability::Unavailable(
                "Recording controls are unavailable.".to_owned(),
            );
        };
        // A capture-exclusion result can outlive the controller HWND. Hidden selectors may
        // still have surfaces during the grace period, so check their actual visibility.
        if controller.surface_description().is_none() {
            return ControllerAvailability::Pending;
        }
        if selectors_visible() {
            return ControllerAvailability::Pending;
        }
        match controller.capture_exclusion() {
            rune::OverlaySupport::Requested | rune::OverlaySupport::Supported => {
                ControllerAvailability::CaptureExcluded
            }
            rune::OverlaySupport::Unsupported | rune::OverlaySupport::Failed => {
                ControllerAvailability::Unavailable(
                    "Windows could not exclude the recording controls from capture.".to_owned(),
                )
            }
            rune::OverlaySupport::Unknown => ControllerAvailability::Pending,
        }
    }

    fn poll_recording(&mut self, now: Instant) {
        let Some(active) = &self.recording else {
            return;
        };
        if !active.time_until_poll(now).is_zero() {
            return;
        }
        let availability = if active.waiting_for_controller() {
            self.controller_availability()
        } else {
            ControllerAvailability::Pending
        };
        let active = self
            .recording
            .as_mut()
            .expect("recording exists during poll");
        let session_id = active.id;
        let Some(update) = active.poll(now, availability) else {
            return;
        };
        if let RecordingUpdate::Controller(status, audio) = update {
            if let Some(controller) = &self.handles.recording_controller {
                controller.update_if(move |state, _| {
                    let phase_changed = state.set_status(session_id, status);
                    state.set_audio(audio) || phase_changed
                });
            }
            return;
        }

        let capture_display = active.capture_display.clone();
        self.recording = None;
        if let Some(controller) = &self.handles.recording_controller {
            controller.update(|state, _| state.clear());
            controller.hide();
        }
        if self.quitting {
            return;
        }
        if self.session.is_some() {
            for slot in &self.handles.overlays {
                slot.handle
                    .update(|state, _| state.set_recording_available(true));
            }
        }
        match update {
            RecordingUpdate::Finished { path, auto_saved } => {
                self.complete_recording(session_id, path, auto_saved, capture_display);
            }
            RecordingUpdate::Cancelled => {
                self.show_recording_result("Recording discarded".to_owned());
            }
            RecordingUpdate::Failed(message) => self.show_recording_error(message),
            RecordingUpdate::Controller(..) => unreachable!("controller updates are handled above"),
        }
    }

    fn complete_recording(
        &mut self,
        id: RecordingSessionId,
        path: PathBuf,
        auto_saved: bool,
        capture_display: DisplayTarget,
    ) {
        let preferences = &self.preferences.snapshot().capture;
        if preferences.recording_sound {
            play_capture_notification();
        }
        let status = if preferences.copy_recording {
            match crate::video_preview::copy_recording(&path, auto_saved) {
                Ok(()) => "Copied video to clipboard",
                Err(error) => {
                    eprintln!("ReClip recording clipboard copy failed: {error}");
                    "Could not copy video to clipboard"
                }
            }
        } else if auto_saved {
            "Recording saved"
        } else {
            "Recording ready"
        };
        let follow_up = preferences.recording_follow_up;
        if follow_up == CaptureFollowUp::None {
            return;
        }
        let recording = CompletedRecording {
            id,
            capture_display,
            path,
            auto_saved,
            status,
            follow_up,
        };
        if let Some(previous) = self.queued_recording_preview.replace(recording)
            && !previous.auto_saved
        {
            eprintln!("Unsaved recording retained at {}", previous.path.display());
        }
    }

    fn deliver_recording_feedback(&mut self, recording: CompletedRecording) {
        match recording.follow_up {
            CaptureFollowUp::Preview => {
                let thumbnail = match recording_thumbnail(&recording.path, THUMBNAIL_SIZE) {
                    Ok(frame) => {
                        let pixels = Pixels::new();
                        pixels.set(frame.width, frame.height, frame.rgba);
                        Some(pixels)
                    }
                    Err(error) => {
                        eprintln!("ReClip recording thumbnail failed: {error}");
                        None
                    }
                };
                let status = recording.status;
                let capture_display = recording.capture_display.clone();
                self.show_capture_preview(
                    PreviewCapture::Recording(recording),
                    thumbnail,
                    status.to_owned(),
                    capture_display,
                );
            }
            CaptureFollowUp::Editor => self.open_recording_preview(recording),
            CaptureFollowUp::None => {}
        }
    }

    fn open_recording_preview(&mut self, recording: CompletedRecording) {
        let CompletedRecording {
            path,
            auto_saved,
            status,
            ..
        } = recording;
        let mut message = if auto_saved {
            format!("{status}. Saved to {}", path.display())
        } else {
            status.to_owned()
        };
        let theme = ui_theme(self.preferences.snapshot().appearance.theme);
        if let Some(pending_file) = self.recording_preview.open(
            &self.handles.main,
            &self.handles.intent_sender,
            path,
            auto_saved,
            theme,
        ) {
            let _ = write!(
                message,
                ". Previous unsaved recording retained at {}",
                pending_file.display()
            );
        }
        self.show_recording_result(message);
    }

    fn show_recording_result(&self, message: String) {
        let selection_active = self.session.is_some();
        self.handles.main.update(move |state, _| {
            if !selection_active {
                state.show_empty();
            }
            state.set_status(message);
        });
    }

    fn show_recording_error(&self, message: String) {
        if self.session.is_some() {
            self.show_recording_result(format!("Recording failed: {message}"));
        } else {
            self.handles
                .main
                .update(move |state, _| state.set_error(message));
        }
    }

    fn capture_region(
        inventory: &WindowsInventorySnapshot,
        bounds: PhysicalRect,
    ) -> Result<PixelSurface, String> {
        let displays = inventory
            .inventory()
            .displays
            .iter()
            .filter_map(|display| {
                rect_intersection(display.bounds, bounds).map(|rect| (display.id, rect))
            })
            .collect::<Vec<_>>();
        if displays.is_empty() {
            return Err("the selected region does not intersect a display".to_owned());
        }
        let captured = std::thread::scope(|scope| {
            displays
                .into_iter()
                .map(|(id, rect)| {
                    (
                        rect,
                        scope.spawn(move || capture_desktop_rect(inventory, id, rect)),
                    )
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|(display_bounds, worker)| {
                    let image = worker
                        .join()
                        .map_err(|_| "display capture worker panicked".to_owned())?
                        .map_err(|error| error.to_string())?;
                    let surface =
                        captured_surface_owned(image).map_err(|error| error.to_string())?;
                    Ok((display_bounds, surface))
                })
                .collect::<Result<Vec<_>, String>>()
        })?;
        let borrowed = captured
            .iter()
            .map(|(display_bounds, surface)| DisplaySurface {
                bounds: *display_bounds,
                surface,
            })
            .collect::<Vec<_>>();
        compose_selection(&borrowed, bounds).map_err(|error| error.to_string())
    }

    fn deliver_screenshot(
        &mut self,
        surface: PixelSurface,
        capture_display: DisplayTarget,
    ) -> Result<(), String> {
        let preferences = self.preferences.snapshot();
        if preferences.capture.screenshot_sound {
            play_capture_notification();
        }
        let clipboard_status = if preferences.capture.copy_screenshot {
            match clipboard_image(surface.clone())
                .and_then(|image| self.output_publisher.publish_clipboard(&image))
            {
                Ok(()) => "Copied image to clipboard",
                Err(error) => {
                    eprintln!("ReClip screenshot clipboard copy failed: {error}");
                    "Could not copy image to clipboard"
                }
            }
        } else {
            "Screenshot captured"
        };
        let mut autosave = None;
        let saved = preferences.screenshot.auto_save.then(|| {
            let output = screenshot_save(&preferences.screenshot, "Screenshot")?;
            let result = output.publish(&surface);
            autosave = Some(CaptureAutosave {
                output,
                edits: AutosaveEdits::default(),
            });
            result
        });
        let (status, preview_status) = match saved {
            Some(Ok(path)) => (
                format!("{clipboard_status}. Saved {}", path.display()),
                clipboard_status,
            ),
            Some(Err(error)) => {
                eprintln!("ReClip screenshot autosave failed: {error}");
                (
                    format!("{clipboard_status}. Screenshot autosave failed: {error}"),
                    "Screenshot autosave failed",
                )
            }
            None => (clipboard_status.to_owned(), clipboard_status),
        };

        let id = DocumentId::new();
        let output = ScreenshotOutput { status, autosave };
        match preferences.capture.screenshot_follow_up {
            CaptureFollowUp::Editor => self.open_document(id, surface, Some(output)),
            CaptureFollowUp::Preview => {
                let thumbnail = screenshot_thumbnail(&surface)?;
                self.show_capture_preview(
                    PreviewCapture::Screenshot(CapturedScreenshot {
                        id,
                        surface,
                        output,
                    }),
                    Some(thumbnail),
                    preview_status.to_owned(),
                    capture_display,
                );
                Ok(())
            }
            CaptureFollowUp::None => Ok(()),
        }
    }

    fn show_capture_preview(
        &mut self,
        capture: PreviewCapture,
        thumbnail: Option<Pixels>,
        status: String,
        capture_display: DisplayTarget,
    ) {
        let id = capture.id();
        let preferences = &self.preferences.snapshot().capture;
        let duration = Duration::from_secs(u64::from(preferences.preview_seconds));
        let display = match preferences.preview_display {
            CapturePreviewDisplay::CaptureDisplay => capture_display,
            CapturePreviewDisplay::Primary => DisplayTarget::Primary,
        };
        let overlay = &self.handles.capture_preview;
        overlay.set_display(display);
        overlay.update(move |state, _| state.show(id, thumbnail, status));
        self.capture_preview = Some(PendingCapturePreview {
            capture,
            expires_at: Instant::now() + duration,
        });
        overlay.show();
    }

    fn take_capture_preview(&mut self) -> Option<PreviewCapture> {
        let preview = self.capture_preview.take()?;
        self.handles.capture_preview.hide();
        self.handles
            .capture_preview
            .update(|state, _| state.clear());
        Some(preview.capture)
    }

    fn handle_capture_preview(
        &mut self,
        id: PreviewId,
        action: PreviewAction,
    ) -> Result<(), String> {
        if self
            .capture_preview
            .as_ref()
            .is_none_or(|preview| preview.capture.id() != id)
        {
            return Ok(());
        }
        let capture = self.take_capture_preview();
        if action == PreviewAction::Open {
            match capture {
                Some(PreviewCapture::Screenshot(screenshot)) => {
                    self.open_document(screenshot.id, screenshot.surface, Some(screenshot.output))?;
                }
                Some(PreviewCapture::Recording(recording)) => {
                    self.open_recording_preview(recording)
                }
                None => {}
            }
        }
        Ok(())
    }

    fn open_document(
        &mut self,
        id: DocumentId,
        surface: PixelSurface,
        output: Option<ScreenshotOutput>,
    ) -> Result<(), String> {
        let initial_viewport = DipRect::from_xywh(0.0, 0.0, 1.0, 1.0)
            .expect("the initial document viewport is finite and non-empty");
        let runtime = DocumentRuntime::new(id, surface, initial_viewport, 1.0)
            .map_err(|error| error.to_string())?;
        let pixels = rune_pixels(runtime.background().surface())?;
        self.open_prepared_document(runtime, pixels, output)
    }

    fn open_prepared_document(
        &mut self,
        runtime: DocumentRuntime,
        pixels: Pixels,
        output: Option<ScreenshotOutput>,
    ) -> Result<(), String> {
        let document_id = runtime.id();
        let title = format!("Capture {}", self.next_document_number);
        self.next_document_number = self.next_document_number.saturating_add(1);
        let entry = self
            .document_registry
            .begin_open(document_id, DocumentMetadata::new(title.clone()))
            .map_err(|error| error.to_string())?;
        let window_key = entry.window_key().to_owned();

        let intent_sender = self.handles.intent_sender.clone();
        let ready_sender = self.document_ready_sender.clone();
        let preferences = self.preferences.snapshot().clone();
        let recording_supported = self.handles.recording_controller.is_some();
        let update_status = updates::SUPPORTED.then(|| self.updates.status());
        let (status, editor_edits) = if let Some(output) = output {
            let edits = output.autosave.map(|autosave| {
                let edits = autosave.edits.clone();
                self.autosaved_documents.insert(document_id, autosave);
                edits
            });
            (output.status, edits)
        } else {
            let status = self
                .preference_warning
                .as_deref()
                .unwrap_or("Capture ready");
            (status.to_owned(), None)
        };
        self.handles.main.update(move |_, _| {
            let state_intent_sender = intent_sender.clone();
            let editor = App::new(runeshot_ui::app_spec())
                .on_modifiers(State::canvas_modifiers_changed)
                .init(move || {
                    let mut state = State::with_document_runtime(runtime, state_intent_sender);
                    state.enable_broker_previews();
                    #[cfg(windows)]
                    state.enable_native_eraser_cursor();
                    if recording_supported {
                        state = state.with_recording_available();
                    }
                    state.apply_preferences(&preferences);
                    state.set_installed_version(updates::INSTALLED_VERSION);
                    if let Some(status) = update_status {
                        state.set_update_status(status);
                    }
                    if let Some(edits) = editor_edits {
                        state.enable_capture_autosave(edits);
                    }
                    state.set_document_title(title);
                    state.set_capture_pixels(pixels);
                    state.set_status(status);
                    state
                })
                .release_gpu_when_closed()
                .on_close(document_window_closed);
            let editor_handle = editor.handle();
            rune::open_window(WindowSpec::from_app(window_key, editor)).focus();
            let _disconnected = ready_sender.send(DocumentReady {
                id: document_id,
                app: editor_handle,
            });
            let _disconnected = intent_sender.send(UiIntent::DocumentWindowReady);
        });
        Ok(())
    }

    fn drain_document_handles(&mut self) {
        let mut initial_previews = Vec::new();
        while let Ok(DocumentReady {
            id: document_id,
            app,
        }) = self.document_ready_receiver.try_recv()
        {
            if initial_preview_required(self.document_registry.route(document_id)) {
                let preferences = self.preferences.snapshot().clone();
                let update_status = updates::SUPPORTED.then(|| self.updates.status());
                app.update(move |state, _| {
                    state.workspace_mode = preferences.editor.workspace_mode;
                    state.theme_mode = ui_theme(preferences.appearance.theme);
                    state.sync_settings_preferences(&preferences);
                    if let Some(status) = update_status {
                        state.set_update_status(status);
                    }
                });
                self.document_apps.insert(document_id, app);
                if let Err(error) = self.document_registry.mark_open(document_id) {
                    eprintln!("ReClip document open bookkeeping failed: {error}");
                } else {
                    initial_previews.push(document_id);
                }
            }
        }
        for document_id in initial_previews {
            if let Err(error) = self.request_document_render(document_id, RenderPurpose::Preview) {
                self.set_document_status(
                    document_id,
                    format!("Initial preview could not be requested: {error}"),
                );
            }
        }
    }

    fn flush_capture_edit(&mut self, id: DocumentId, through: Option<DocumentGeneration>) {
        self.join_capture_autosave(id);
        let Some(capture) = self.autosaved_documents.get(&id) else {
            return;
        };
        let Some(snapshot) = capture.edits.take_through(through) else {
            return;
        };
        let token = snapshot.token();
        let saved = capture.output.publish_snapshot(&snapshot);
        self.capture_autosave_completed(token, saved);
    }

    fn schedule_capture_autosave(&mut self) {
        if self.active_autosave.is_some() {
            return;
        }
        let Some((snapshot, output)) = self.autosaved_documents.iter().find_map(|(id, capture)| {
            let generation = self.document_registry.current_generation(*id)?;
            Some((
                capture.edits.take_through(Some(generation))?,
                capture.output.clone(),
            ))
        }) else {
            return;
        };
        let token = snapshot.token();
        let wake = self.handles.intent_sender.clone();
        match ActiveAutosave::start(output.clone(), snapshot.clone(), wake) {
            Ok(job) => self.active_autosave = Some(job),
            Err(_) => self.capture_autosave_completed(token, output.publish_snapshot(&snapshot)),
        }
    }

    fn join_capture_autosave(&mut self, id: DocumentId) {
        if self
            .active_autosave
            .as_ref()
            .is_some_and(|job| job.token.document_id == id)
            && let Some(job) = self.active_autosave.take()
        {
            self.capture_autosave_completed(job.token, job.finish());
        }
    }

    fn capture_autosave_completed(
        &self,
        token: DocumentOperationToken,
        saved: Result<PathBuf, String>,
    ) {
        let id = token.document_id;
        match saved {
            Ok(path) => {
                if self.document_registry.accepts(token)
                    && let Some(app) = self.document_apps.get(&id)
                {
                    let sender = self.handles.intent_sender.clone();
                    app.update(move |state, _| {
                        if let Some(summary) =
                            state.complete_document_save(token, format!("Saved {}", path.display()))
                        {
                            let _ = sender.send(UiIntent::DocumentRuntimeChanged {
                                document_id: id,
                                summary,
                                preview_current: state.has_current_document_preview(token),
                            });
                        }
                    });
                }
            }
            Err(error) => {
                self.set_document_status(id, format!("Screenshot autosave failed: {error}"));
            }
        }
    }

    fn apply_document_runtime_summary(
        &mut self,
        document_id: DocumentId,
        summary: DocumentRuntimeSummary,
        preview_current: bool,
    ) -> Result<(), String> {
        let previous = self.document_registry.current_generation(document_id);
        let preview_required = summary_advances_generation(previous, summary);
        self.document_registry
            .apply_runtime_summary(document_id, summary)
            .map_err(|error| error.to_string())?;
        if preview_required {
            self.document_render_queue
                .discard_stale_previews(summary.token());
        }
        if preview_required
            && !preview_current
            && let Err(error) = self.request_document_render(document_id, RenderPurpose::Preview)
        {
            self.set_document_status(
                document_id,
                format!("Live preview could not be requested: {error}"),
            );
        }
        self.schedule_capture_autosave();
        Ok(())
    }

    fn close_document(&mut self, document_id: DocumentId) {
        self.flush_capture_edit(document_id, None);
        self.autosaved_documents.remove(&document_id);
        self.schedule_capture_autosave();
        self.document_registry.begin_close(document_id);
        self.document_render_queue.cancel_document(document_id);
        self.document_outputs.cancel_document(document_id);
        self.drain_document_render_requests();
        self.document_apps.remove(&document_id);
        if let Err(error) = self.document_registry.finish_close(document_id) {
            eprintln!("ReClip document close bookkeeping failed: {error}");
        }
    }

    fn export_image(
        &self,
        id: DocumentId,
        format: runeshot_app::ImageFormat,
    ) -> Result<(), String> {
        let app = self
            .document_apps
            .get(&id)
            .ok_or_else(|| format!("Document {id} has closed"))?;
        let completion = app.clone();
        let mut settings = self.preferences.snapshot().screenshot.clone();
        settings.format = format;
        app.update(move |state, _| {
            let Some(snapshot) = state.begin_image_export() else {
                return;
            };
            let result = std::thread::Builder::new()
                .name("runeshot-image-export".into())
                .spawn(move || {
                    let jpeg = format == runeshot_app::ImageFormat::Jpeg;
                    let result =
                        runeshot_platform_windows::pick_image_destination(jpeg).and_then(|path| {
                            let Some(path) = path else {
                                return Ok("Export cancelled".to_owned());
                            };
                            let extension =
                                path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
                            if !(extension.eq_ignore_ascii_case(format.extension())
                                || jpeg && extension.eq_ignore_ascii_case("jpeg"))
                            {
                                return Err(format!(
                                    "Choose a file ending in .{}",
                                    format.extension()
                                ));
                            }
                            let saved =
                                ImageSave::new(path, &settings).publish_snapshot(&snapshot)?;
                            Ok(format!("Exported {}", saved.display()))
                        });
                    completion.update(move |state, _| {
                        state.finish_image_export(
                            result.unwrap_or_else(|error| format!("Export failed: {error}")),
                        );
                    });
                });
            if let Err(error) = result {
                state.finish_image_export(format!("Could not open the export dialog: {error}"));
            }
        });
        Ok(())
    }

    fn request_document_render(
        &mut self,
        document_id: DocumentId,
        purpose: RenderPurpose,
    ) -> Result<(), String> {
        if self.document_registry.route(document_id) != DocumentRoute::Open {
            return Err(format!("document {document_id} is not open"));
        }
        let app = self
            .document_apps
            .get(&document_id)
            .ok_or_else(|| format!("document {document_id} has no editor state"))?
            .clone();
        let render_sender = self.document_render_sender.clone();
        let staging_budget = Arc::clone(&self.document_render_staging);
        let wake_sender = self.handles.intent_sender.clone();
        app.update(move |state, _| {
            let Some(runtime) = state
                .document_runtime()
                .filter(|runtime| runtime.id() == document_id)
            else {
                state.set_status("Document output was cancelled because the editor closed");
                return;
            };
            if purpose == RenderPurpose::Preview
                && state.has_current_document_preview(runtime.operation_token())
            {
                return;
            }
            let snapshot = state.document_output_snapshot(runtime);
            // Retain immutable scene handles. Avoid serializing every stroke sample on the
            // UI thread; the broker independently enforces its serialized queue budget.
            let semantic_bytes = snapshot.document().retained_semantic_bytes();
            let staging_reservation = match staging_budget.try_reserve(semantic_bytes) {
                Ok(reservation) => reservation,
                Err(error) => {
                    state.set_status(error.status());
                    return;
                }
            };
            let request = DocumentRenderRequest {
                document_id,
                purpose,
                snapshot,
                summary: runtime.summary(),
                _staging_reservation: staging_reservation,
            };
            match render_sender.try_send(request) {
                Ok(()) => {
                    let _disconnected = wake_sender.send(UiIntent::DocumentRenderReady);
                }
                Err(mpsc::TrySendError::Full(_)) => {
                    state.set_status("Output queue is busy; try again");
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    state.set_status("Output service is unavailable");
                }
            }
        });
        Ok(())
    }

    fn drain_document_render_requests(&mut self) {
        while let Ok(request) = self.document_render_receiver.try_recv() {
            let DocumentRenderRequest {
                document_id,
                purpose,
                snapshot,
                summary,
                _staging_reservation: staging_reservation,
            } = request;
            drop(staging_reservation);
            let token = snapshot.token();
            if token.document_id != document_id || summary.token() != token {
                self.set_document_status(
                    document_id,
                    "Rejected mismatched document output request",
                );
                continue;
            }
            if let Err(error) = self
                .document_registry
                .apply_runtime_summary(document_id, summary)
            {
                if purpose == RenderPurpose::Preview {
                    continue;
                }
                self.set_document_status(
                    document_id,
                    format!("Document output became stale: {error}"),
                );
                continue;
            }
            if let Err(error) = self.document_render_queue.enqueue(snapshot, purpose) {
                self.set_document_status(document_id, format!("Output queue is busy: {error}"));
            }
        }
        while let Some(result) = self.document_raster.poll(&mut self.document_render_queue) {
            self.handle_document_render_result(result);
        }
    }

    fn handle_document_render_result(&mut self, result: crate::DocumentRenderResult) {
        let token = result.token();
        if result.purpose() == RenderPurpose::Preview {
            if !self.document_registry.accepts(token) {
                return;
            }
            let output = match result.into_output() {
                Ok(output) => output,
                Err(error) => {
                    self.set_document_status(
                        token.document_id,
                        format!("Preview render failed: {error}"),
                    );
                    return;
                }
            };
            if let Some(app) = self.document_apps.get(&token.document_id).cloned() {
                app.update(move |state, _| {
                    let Some(runtime) = state
                        .document_runtime()
                        .filter(|runtime| runtime.id() == token.document_id)
                    else {
                        return;
                    };
                    let current = runtime.accepts(token);
                    let doc = runtime.editor().document();
                    let document_size =
                        oriented_crop_size(runtime.canvas_bounds().size(), doc.quarter_turns());
                    match prepare_preview(current, document_size, output, rune_pixels_owned) {
                        PreparedPreview::Stale => {}
                        PreparedPreview::Rejected(message) => state.set_status(message),
                        PreparedPreview::Ready { pixels, warning } => {
                            state.set_document_preview_pixels(token, pixels);
                            state.apply_preview_warning(warning);
                        }
                    }
                });
            }
            return;
        }

        let artifact_id = ExportArtifactId::new(self.next_output_artifact);
        let Some(next_artifact) = self.next_output_artifact.checked_add(1) else {
            self.set_document_status(
                token.document_id,
                "Document output identifiers were exhausted",
            );
            return;
        };
        self.next_output_artifact = next_artifact;
        let save_destination = (result.purpose() == RenderPurpose::Save)
            .then(|| match self.autosaved_documents.get(&token.document_id) {
                Some(capture) => Ok(capture.output.clone()),
                None => screenshot_save(&self.preferences.snapshot().screenshot, "Screenshot"),
            })
            .transpose();
        let save_destination = match save_destination {
            Ok(destination) => destination,
            Err(error) => {
                self.set_document_status(
                    token.document_id,
                    format!("Could not choose a save destination: {error}"),
                );
                return;
            }
        };
        if let Err(error) =
            self.document_outputs
                .insert_result(artifact_id, result, save_destination)
        {
            self.set_document_status(token.document_id, format!("Output queue is busy: {error}"));
            return;
        }
        let Some(app) = self.document_apps.get(&token.document_id) else {
            self.document_outputs.cancel_document(token.document_id);
            return;
        };
        let app = app.clone();
        let intent_sender = self.handles.intent_sender.clone();
        app.update(move |state, _| {
            let accepted = state
                .document_runtime()
                .is_some_and(|runtime| runtime.accepts(token));
            let _disconnected = intent_sender.send(UiIntent::DocumentRenderDecision {
                document_id: token.document_id,
                artifact_id,
                token,
                accepted,
            });
        });
    }

    fn complete_document_output(
        &mut self,
        document_id: DocumentId,
        artifact_id: ExportArtifactId,
        token: DocumentOperationToken,
        accepted: bool,
    ) -> Result<(), String> {
        // Serialize publication to the same capture destination even when explicit Save
        // overlaps a background autosave. A prior generation must never win that race.
        if accepted
            && self.document_registry.accepts(token)
            && self.document_outputs.pending_save(artifact_id, token)
        {
            self.join_capture_autosave(document_id);
        }
        let completion = self.document_outputs.complete(
            artifact_id,
            document_id,
            token,
            accepted,
            &self.document_registry,
            &mut self.output_publisher,
        );
        self.schedule_capture_autosave();
        match completion {
            OutputCompletion::Copied { .. } => {
                self.set_document_status(document_id, "Copied image to clipboard");
                Ok(())
            }
            OutputCompletion::Saved { token, destination } => {
                let Some(app) = self.document_apps.get(&document_id).cloned() else {
                    return Ok(());
                };
                let intent_sender = self.handles.intent_sender.clone();
                let status = format!("Saved {}", destination.display());
                app.update(move |state, _| {
                    if let Some(summary) = state.complete_document_save(token, status) {
                        let _disconnected = intent_sender.send(UiIntent::DocumentRuntimeChanged {
                            document_id,
                            summary,
                            preview_current: state.has_current_document_preview(token),
                        });
                    }
                });
                Ok(())
            }
            OutputCompletion::Failed(error) => {
                self.set_document_status(document_id, format!("Output failed: {error}"));
                Ok(())
            }
            OutputCompletion::Discarded | OutputCompletion::Missing => Ok(()),
            OutputCompletion::Mismatch => {
                Err("document output authorization did not match pending work".to_owned())
            }
        }
    }

    fn set_document_status(&self, document_id: DocumentId, message: impl Into<String>) {
        if let Some(app) = self.document_apps.get(&document_id) {
            let message = message.into();
            app.update(move |state, _| state.set_status(message));
        }
    }

    fn show_error(&mut self, source: Option<DocumentId>, message: String) {
        self.drain_document_handles();
        let fallback = self.document_registry.ids().last();
        let target = document_error_target(&self.document_apps, source, fallback);
        if let Some(app) = target {
            app.update(move |state, _| state.set_error(message));
        } else {
            self.handles
                .main
                .update(move |state, _| state.set_error(message));
        }
    }

    fn broadcast_status(&self, message: &str) {
        self.handles.main.update({
            let message = message.to_owned();
            move |state, _| state.set_status(message)
        });
        for app in self.document_apps.values() {
            app.update({
                let message = message.to_owned();
                move |state, _| state.set_status(message)
            });
        }
    }

    fn update_preferences(&mut self, change: PreferenceChange) {
        let workspace_mode = match &change {
            PreferenceChange::SetWorkspaceMode(mode) => Some(*mode),
            _ => None,
        };
        let theme = match &change {
            PreferenceChange::SetTheme(theme) => Some(*theme),
            _ => None,
        };
        // Editors apply palette changes immediately. If another window already
        // changed the same swatch, send back its authoritative version.
        let palette_edit = matches!(
            &change,
            PreferenceChange::AddPenSwatch(_)
                | PreferenceChange::EditPenSwatch { .. }
                | PreferenceChange::RemovePenSwatch(_)
        );
        if !self.preferences.apply(change, Instant::now()) && !palette_edit {
            return;
        }
        if let Some(mode) = workspace_mode {
            apply_workspace_mode_to_targets(
                mode,
                std::iter::once(&self.handles.main).chain(self.document_apps.values()),
                |app, mode| app.update(move |state, _| state.set_workspace_mode(mode)),
            );
        }
        if let Some(theme) = theme {
            let mode = ui_theme(theme);
            self.handles
                .main
                .set_color_scheme(native_color_scheme(theme));
            self.recording_preview.set_theme(mode);
            self.handles
                .capture_preview
                .update(move |state, _| state.set_theme(mode));
            self.handles
                .main
                .update(move |state, _| state.theme_mode = mode);
            for app in self.document_apps.values() {
                app.update(move |state, _| state.theme_mode = mode);
            }
        }
        let preferences = self.preferences.snapshot();
        for app in std::iter::once(&self.handles.main).chain(self.document_apps.values()) {
            let preferences = preferences.clone();
            app.update(move |state, _| state.sync_settings_preferences(&preferences));
        }
    }

    fn open_preferences(&self, document_id: Option<DocumentId>) {
        if let Some(app) = self.settings_app(document_id) {
            app.update(|state, _| state.show_app_settings());
            app.open();
        }
    }

    fn settings_app(&self, document_id: Option<DocumentId>) -> Option<&AppHandle<State>> {
        document_id.map_or(Some(&self.handles.main), |id| self.document_apps.get(&id))
    }

    fn settings_status(&self, document_id: Option<DocumentId>, message: String) {
        if let Some(app) = self.settings_app(document_id) {
            app.update(move |state, _| state.set_settings_status(Some(message)));
        }
    }

    fn save_capture_shortcut(&mut self, value: &str) -> Result<String, String> {
        let capture = self
            .handles
            .capture_shortcut
            .as_ref()
            .ok_or_else(|| "Global shortcuts are unavailable in this session.".to_owned())?;
        let shortcut = value
            .parse::<Shortcut>()
            .map_err(|error| capture_shortcut_error(value, &error))?;
        let canonical = shortcut.to_string();
        let label = shortcut.keycaps().join("+");
        let current = &self.preferences.snapshot().capture.shortcut;
        let changed = *current != canonical;
        let previous = *lock(&capture.registration);
        if previous.is_none() || current.parse::<Shortcut>().ok().as_ref() != Some(&shortcut) {
            // Claim the new chord before releasing the old one, so a conflict leaves
            // the active shortcut and saved preference intact.
            let id = register_capture_shortcut(&self.handles.main, shortcut.clone())
                .map_err(|error| capture_shortcut_error(&label, &error))?;
            if let Some(previous) = previous
                && let Err(error) = self.handles.main.unregister_shortcut(previous)
            {
                let _ = self.handles.main.unregister_shortcut(id);
                return Err(format!(
                    "Could not release the previous capture shortcut: {error}"
                ));
            }
            *lock(&capture.registration) = Some(id);
            capture.update_tray(self.handles.recording_controller.is_some(), &shortcut);
        }
        self.update_preferences(PreferenceChange::SetCaptureShortcut(canonical));
        match self.preferences.flush_pending() {
            Ok(false) if changed => Err(format!(
                "{label} is active for this session. Settings are read-only."
            )),
            Ok(_) => Ok(format!("Capture shortcut saved: {label}")),
            Err(error) => Err(format!(
                "{label} is active. Could not save the capture shortcut: {error}"
            )),
        }
    }

    fn sync_update_status(&self) {
        for app in std::iter::once(&self.handles.main).chain(self.document_apps.values()) {
            let status = self.updates.status();
            app.update(move |state, _| state.set_update_status(status));
        }
    }

    fn check_for_updates(&mut self, manual: bool) {
        if !updates::SUPPORTED || !self.updates.begin(manual) {
            return;
        }
        self.sync_update_status();
        let sender = self.handles.intent_sender.clone();
        if std::thread::Builder::new()
            .name("reclip-update-check".to_owned())
            .spawn(move || {
                let body = updates::fetch_manifest();
                let _ = sender.send(UiIntent::Settings(SettingsIntent::UpdateManifestFetched(
                    body,
                )));
            })
            .is_err()
        {
            self.updates.finish(None);
            self.sync_update_status();
        }
    }

    fn handle_settings_intent(&mut self, intent: SettingsIntent) {
        match intent {
            SettingsIntent::CheckForUpdates { manual } => self.check_for_updates(manual),
            SettingsIntent::UpdateManifestFetched(body) => {
                self.updates.finish(body.as_deref());
                self.sync_update_status();
            }
            SettingsIntent::DismissUpdate => {
                self.updates.dismiss();
                self.sync_update_status();
            }
            SettingsIntent::OpenUpdateDownload { document_id } => {
                if let Some(url) = self.updates.download_url()
                    && let Some(app) = self.settings_app(document_id)
                {
                    app.update(move |state, tx| {
                        if let Err(error) = tx.open_url(&url) {
                            state.set_settings_status(Some(format!(
                                "Could not open the download: {error}"
                            )));
                        }
                    });
                }
            }
            SettingsIntent::SaveCaptureShortcut {
                document_id,
                shortcut,
            } => {
                let result = self.save_capture_shortcut(&shortcut);
                self.settings_status(document_id, result.unwrap_or_else(|error| error));
            }
            SettingsIntent::OpenCaptureBorderSettings { document_id } => {
                if let Err(error) = runeshot_platform_windows::open_capture_border_settings() {
                    self.settings_status(document_id, error.to_string());
                }
            }
            SettingsIntent::ListDevices { document_id } => {
                if let Some(app) = self.settings_app(document_id) {
                    let multiple_displays = has_multiple_displays();
                    let devices = runeshot_platform_windows::recording_microphones()
                        .map(|devices| {
                            devices
                                .into_iter()
                                .map(|device| runeshot_ui::MicrophoneOption {
                                    id: device.id,
                                    name: device.name,
                                })
                                .collect()
                        })
                        .map_err(|error| error.to_string());
                    app.update(move |state, _| {
                        state.set_settings_multiple_displays(multiple_displays);
                        state.set_settings_microphones(devices);
                    });
                }
            }
            SettingsIntent::ChooseFolder {
                output,
                document_id,
            } => self.pick_settings_folder(output, document_id),
            SettingsIntent::OpenFolder {
                output,
                document_id,
            } => self.open_settings_folder(output, document_id),
            SettingsIntent::FolderChosen {
                output,
                document_id,
                result,
            } => {
                self.folder_dialog_open = false;
                if let Some(app) = self.settings_app(document_id) {
                    app.update(|state, _| state.set_settings_status(None));
                }
                match result {
                    Ok(Some(folder)) => self.update_preferences(match output {
                        SettingsOutput::Screenshot => {
                            PreferenceChange::SetScreenshotFolder(Some(folder))
                        }
                        SettingsOutput::Recording => {
                            PreferenceChange::SetRecordingFolder(Some(folder))
                        }
                    }),
                    Ok(None) => {}
                    Err(error) => self.settings_status(document_id, error),
                }
            }
            SettingsIntent::FolderOpened {
                document_id,
                result,
            } => {
                self.folder_dialog_open = false;
                if let Some(app) = self.settings_app(document_id) {
                    app.update(move |state, _| state.set_settings_status(result.err()));
                }
            }
        }
    }

    fn pick_settings_folder(&mut self, output: SettingsOutput, document_id: Option<DocumentId>) {
        if self.folder_dialog_open {
            self.settings_status(document_id, "A folder chooser is already open".to_owned());
            return;
        }
        let initial = self.settings_folder(output).ok();
        let sender = self.handles.intent_sender.clone();
        match std::thread::Builder::new()
            .name("runeshot-output-folder-dialog".to_owned())
            .spawn(move || {
                let result = runeshot_platform_windows::pick_output_folder(initial.as_deref());
                let _disconnected = sender.send(UiIntent::Settings(SettingsIntent::FolderChosen {
                    output,
                    document_id,
                    result,
                }));
            }) {
            Ok(_) => {
                self.folder_dialog_open = true;
                self.settings_status(
                    document_id,
                    "Choose a folder in the Windows dialog".to_owned(),
                );
            }
            Err(error) => self.settings_status(
                document_id,
                format!("Could not open the folder chooser: {error}"),
            ),
        }
    }

    fn open_settings_folder(&mut self, output: SettingsOutput, document_id: Option<DocumentId>) {
        if self.folder_dialog_open {
            return;
        }
        let folder = match self.settings_folder(output) {
            Ok(folder) => folder,
            Err(error) => return self.settings_status(document_id, error),
        };
        let sender = self.handles.intent_sender.clone();
        match std::thread::Builder::new()
            .name("runeshot-open-output-folder".to_owned())
            .spawn(move || {
                let result = std::fs::create_dir_all(&folder)
                    .map_err(|error| format!("Could not create {}: {error}", folder.display()))
                    .and_then(|()| runeshot_platform_windows::open_output_folder(&folder));
                let _disconnected = sender.send(UiIntent::Settings(SettingsIntent::FolderOpened {
                    document_id,
                    result,
                }));
            }) {
            Ok(_) => {
                self.folder_dialog_open = true;
                self.settings_status(document_id, "Opening the output folder".to_owned());
            }
            Err(error) => self.settings_status(
                document_id,
                format!("Could not open the output folder: {error}"),
            ),
        }
    }

    fn settings_folder(&self, output: SettingsOutput) -> Result<PathBuf, String> {
        let preferences = self.preferences.snapshot();
        let (folder, library) = match output {
            SettingsOutput::Screenshot => (&preferences.screenshot.folder, "Pictures"),
            SettingsOutput::Recording => (&preferences.recording.folder, "Videos"),
        };
        match folder {
            Some(folder) if folder.is_absolute() => Ok(folder.clone()),
            Some(_) => Err("The output folder must be an absolute path".to_owned()),
            None => default_output_folder(library),
        }
    }
}

fn document_window_closed(state: &mut State, _: &mut rune::Tx) {
    state.notify_document_closed();
}

fn selectors_visible() -> bool {
    #[cfg(windows)]
    return runeshot_platform_windows::current_process_has_visible_window(
        runeshot_ui::overlay_spike::SELECTOR_WINDOW_TITLE,
    );
    #[cfg(not(windows))]
    false
}

fn wait_for_desktop_after_selector() -> Result<(), String> {
    let deadline = Instant::now() + SELECTOR_CLOSE_TIMEOUT;
    while selectors_visible() {
        if Instant::now() >= deadline {
            return Err("The screenshot selector did not hide in time.".to_owned());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    flush_desktop_composition().map_err(|error| error.to_string())
}

#[cfg(test)]
fn apply_error_state(state: &mut State, message: String, restore_editor: bool) {
    state.set_error(message);
    if restore_editor {
        state.show_editor();
    }
}

fn overlay_display_order(
    overlays: &[OverlayDisplay],
    inventory: &WindowsInventory,
) -> Result<Vec<DisplayId>, String> {
    const TOPOLOGY_CHANGED: &str = "Display topology changed while ReClip was running. Restart ReClip to capture the current monitor layout.";
    if overlays.len() != inventory.displays.len() {
        return Err(TOPOLOGY_CHANGED.to_owned());
    }
    let mut order = Vec::with_capacity(overlays.len());
    for overlay in overlays {
        let bounds = physical_rect(overlay.bounds()).map_err(|_| TOPOLOGY_CHANGED.to_owned())?;
        let Some(display) = inventory
            .displays
            .iter()
            .find(|display| display.bounds == bounds)
        else {
            return Err(TOPOLOGY_CHANGED.to_owned());
        };
        if order.contains(&display.id) || (display.scale_factor - overlay.scale).abs() > 0.001 {
            return Err(TOPOLOGY_CHANGED.to_owned());
        }
        order.push(display.id);
    }
    Ok(order)
}

fn visible_window_bounds(window: PhysicalRect, displays: &[DisplayInfo]) -> Option<PhysicalRect> {
    let mut intersections = displays
        .iter()
        .filter_map(|display| rect_intersection(window, display.bounds));
    let first = intersections.next()?;
    let (mut left, mut top) = (i64::from(first.x()), i64::from(first.y()));
    let (mut right, mut bottom) = (rect_right(first), rect_bottom(first));
    for intersection in intersections {
        left = left.min(i64::from(intersection.x()));
        top = top.min(i64::from(intersection.y()));
        right = right.max(rect_right(intersection));
        bottom = bottom.max(rect_bottom(intersection));
    }
    PhysicalRect::new(
        i32::try_from(left).ok()?,
        i32::try_from(top).ok()?,
        u32::try_from(right - left).ok()?,
        u32::try_from(bottom - top).ok()?,
    )
}

fn rect_intersection(left: PhysicalRect, right: PhysicalRect) -> Option<PhysicalRect> {
    let x = i64::from(left.x()).max(i64::from(right.x()));
    let y = i64::from(left.y()).max(i64::from(right.y()));
    let right_edge = rect_right(left).min(rect_right(right));
    let bottom_edge = rect_bottom(left).min(rect_bottom(right));
    if x >= right_edge || y >= bottom_edge {
        return None;
    }
    PhysicalRect::new(
        i32::try_from(x).ok()?,
        i32::try_from(y).ok()?,
        u32::try_from(right_edge - x).ok()?,
        u32::try_from(bottom_edge - y).ok()?,
    )
}

fn rect_right(rect: PhysicalRect) -> i64 {
    i64::from(rect.x()) + i64::from(rect.size().width())
}

fn rect_bottom(rect: PhysicalRect) -> i64 {
    i64::from(rect.y()) + i64::from(rect.size().height())
}

fn selection_for_mode(
    mode: OverlayMode,
    bounds: PhysicalRect,
    selected_window: Option<WindowId>,
    inventory: &runeshot_platform_windows::WindowsInventory,
) -> Result<CaptureSelection, String> {
    let center_x = i64::from(bounds.x()) + i64::from(bounds.size().width()) / 2;
    let center_y = i64::from(bounds.y()) + i64::from(bounds.size().height()) / 2;
    let contains_center = |candidate: PhysicalRect| {
        center_x >= i64::from(candidate.x())
            && center_y >= i64::from(candidate.y())
            && center_x < i64::from(candidate.x()) + i64::from(candidate.size().width())
            && center_y < i64::from(candidate.y()) + i64::from(candidate.size().height())
    };
    match mode {
        OverlayMode::Region | OverlayMode::FullDesktop => Ok(CaptureSelection::Region(bounds)),
        OverlayMode::Window => {
            let selected_window = selected_window
                .ok_or_else(|| "select a window before confirming the capture".to_owned())?;
            inventory
                .windows
                .iter()
                .find(|window| window.id == selected_window && window.is_capture_candidate())
                .map(|window| CaptureSelection::Window(window.id))
                .ok_or_else(|| "the selected window is no longer captureable".to_owned())
        }
        OverlayMode::Display => inventory
            .displays
            .iter()
            .find(|display| contains_center(display.bounds))
            .map(|display| CaptureSelection::Display(display.id))
            .ok_or_else(|| "no display contains the selected point".to_owned()),
    }
}

fn display_target(display: &rune::Display) -> DisplayTarget {
    display
        .id
        .clone()
        .map_or(DisplayTarget::Primary, DisplayTarget::Id)
}

fn screenshot_display(
    selection: CaptureSelection,
    inventory: &WindowsInventory,
) -> Option<&DisplayInfo> {
    if let CaptureSelection::Display(id) = selection {
        return inventory.displays.iter().find(|display| display.id == id);
    }
    let bounds = crate::resolve_selection(selection, inventory).ok()?;
    display_with_largest_overlap(bounds, &inventory.displays)
}

fn display_with_largest_overlap(
    bounds: PhysicalRect,
    displays: &[DisplayInfo],
) -> Option<&DisplayInfo> {
    displays
        .iter()
        .filter_map(|display| {
            let overlap = rect_intersection(display.bounds, bounds)?.size();
            let area = u64::from(overlap.width()) * u64::from(overlap.height());
            Some((area, display.is_primary, display))
        })
        .max_by_key(|&(area, primary, _)| (area, primary))
        .map(|(_, _, display)| display)
}

fn recording_target(
    selection: CaptureSelection,
    inventory: &WindowsInventory,
) -> Result<(CaptureTarget, &DisplayInfo, PhysicalRect), String> {
    match selection {
        CaptureSelection::Region(region) => {
            let first = inventory
                .displays
                .iter()
                .find(|display| rect_intersection(display.bounds, region) == Some(region))
                .ok_or_else(|| "Video regions must fit on one display. Select a smaller region or choose Display.".to_owned())?;
            Ok((CaptureTarget::Region(region), first, region))
        }
        CaptureSelection::Display(id) => {
            let display = inventory
                .displays
                .iter()
                .find(|display| display.id == id)
                .ok_or_else(|| "The selected display is no longer available.".to_owned())?;
            Ok((CaptureTarget::Display(id), display, display.bounds))
        }
        CaptureSelection::Window(id) => {
            let window = inventory
                .windows
                .iter()
                .find(|window| window.id == id && window.is_capture_candidate())
                .ok_or_else(|| "The selected window is no longer available.".to_owned())?;
            let display = display_with_largest_overlap(window.bounds, &inventory.displays)
                .ok_or_else(|| "The selected window is outside the current displays.".to_owned())?;
            Ok((CaptureTarget::Window(id), display, window.bounds))
        }
    }
}

const fn native_color_scheme(theme: ThemePreference) -> rune::ColorScheme {
    match theme {
        ThemePreference::System => rune::ColorScheme::System,
        ThemePreference::Light => rune::ColorScheme::Light,
        ThemePreference::Dark => rune::ColorScheme::Dark,
    }
}

const fn ui_theme(theme: ThemePreference) -> ThemeMode {
    match theme {
        ThemePreference::System => ThemeMode::System,
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    }
}

fn initial_preview_required(route: DocumentRoute) -> bool {
    route == DocumentRoute::Opening
}

fn summary_advances_generation(
    previous: Option<DocumentGeneration>,
    summary: DocumentRuntimeSummary,
) -> bool {
    previous.is_some_and(|generation| summary.token().generation > generation)
}

fn oriented_crop_size(size: DocumentSize, quarter_turns: u8) -> DocumentSize {
    if quarter_turns % 2 == 1 {
        DocumentSize::new(size.height(), size.width()).expect("a rotated valid size is valid")
    } else {
        size
    }
}

enum PreparedPreview<T> {
    Stale,
    Rejected(String),
    Ready { pixels: T, warning: Option<String> },
}

fn prepare_preview<T>(
    current: bool,
    document_size: DocumentSize,
    output: FlattenOutput,
    convert: impl FnOnce(PixelSurface) -> Result<T, String>,
) -> PreparedPreview<T> {
    if !current {
        return PreparedPreview::Stale;
    }
    if (f64::from(output.surface.width()) - document_size.width()).abs() > f64::EPSILON
        || (f64::from(output.surface.height()) - document_size.height()).abs() > f64::EPSILON
    {
        return PreparedPreview::Rejected(format!(
            "Preview kept prior pixels because rendered output is {}x{}, but the document crop expects {:.0}x{:.0}",
            output.surface.width(),
            output.surface.height(),
            document_size.width(),
            document_size.height(),
        ));
    }
    let warning = preview_notice_warning(&output.notices);
    match convert(output.surface) {
        Ok(pixels) => PreparedPreview::Ready { pixels, warning },
        Err(error) => PreparedPreview::Rejected(format!("Preview conversion failed: {error}")),
    }
}

fn rune_pixels(surface: &PixelSurface) -> Result<Pixels, String> {
    let surface = surface
        .to_format(PixelFormat::Rgba8)
        .map_err(|error| error.to_string())?;
    let width = surface.width();
    let height = surface.height();
    let pixels = Pixels::new();
    pixels.set(width, height, surface.into_bytes());
    Ok(pixels)
}

fn screenshot_thumbnail(surface: &PixelSurface) -> Result<Pixels, String> {
    let (source_width, source_height) = (u64::from(surface.width()), u64::from(surface.height()));
    let (max_width, max_height) = (u64::from(THUMBNAIL_SIZE.0), u64::from(THUMBNAIL_SIZE.1));
    let (width, height) = if source_width <= max_width && source_height <= max_height {
        (source_width, source_height)
    } else if source_width * max_height >= source_height * max_width {
        (max_width, (source_height * max_width / source_width).max(1))
    } else {
        (
            (source_width * max_height / source_height).max(1),
            max_height,
        )
    };

    let capacity = usize::try_from(width * height * 4).expect("thumbnail size is bounded");
    let mut bytes = Vec::with_capacity(capacity);
    for y in 0..height {
        let source_y = u32::try_from((2 * y + 1) * source_height / (2 * height))
            .expect("sample lies within the source height");
        for x in 0..width {
            let source_x = u32::try_from((2 * x + 1) * source_width / (2 * width))
                .expect("sample lies within the source width");
            let pixel = surface
                .pixel(source_x, source_y)
                .map_err(|error| error.to_string())?;
            bytes.extend_from_slice(&[pixel.red, pixel.green, pixel.blue, pixel.alpha]);
        }
    }
    let pixels = Pixels::new();
    pixels.set(
        u32::try_from(width).expect("thumbnail width is bounded"),
        u32::try_from(height).expect("thumbnail height is bounded"),
        bytes,
    );
    Ok(pixels)
}

fn rune_pixels_owned(surface: PixelSurface) -> Result<Pixels, String> {
    let (width, height, bytes) = rgba_bytes_owned(surface)?;
    let pixels = Pixels::new();
    pixels.set(width, height, bytes);
    Ok(pixels)
}

fn rgba_bytes_owned(surface: PixelSurface) -> Result<(u32, u32, Vec<u8>), String> {
    let surface = surface
        .into_format(PixelFormat::Rgba8)
        .map_err(|error| error.to_string())?;
    let width = surface.width();
    let height = surface.height();
    Ok((width, height, surface.into_bytes()))
}

fn document_rect(rect: PhysicalRect) -> runeshot_domain::DocumentRect {
    runeshot_domain::DocumentRect::from_xywh(
        f64::from(rect.x()),
        f64::from(rect.y()),
        f64::from(rect.size().width()),
        f64::from(rect.size().height()),
    )
    .expect("validated physical capture bounds are finite and non-empty")
}

fn default_output_folder(library: &str) -> Result<PathBuf, String> {
    let base = match crate::verification::output_profile() {
        Some(profile) => profile,
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    Ok(base.join(library).join("ReClip"))
}

fn screenshot_save(preferences: &ScreenshotPreferences, source: &str) -> Result<ImageSave, String> {
    let folder = match &preferences.folder {
        Some(folder) if folder.is_absolute() => folder.clone(),
        Some(_) => return Err("The screenshot folder must be an absolute path".to_owned()),
        None => default_output_folder("Pictures")?,
    };
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis();
    let file = folder.join(format!(
        "ReClip-{source}-{millis}-{}.{}",
        DocumentId::new(),
        preferences.format.extension()
    ));
    Ok(ImageSave::new(file, preferences))
}

fn document_error_target<T>(
    documents: &HashMap<DocumentId, T>,
    source: Option<DocumentId>,
    fallback: Option<DocumentId>,
) -> Option<&T> {
    let target = match source {
        Some(source) => source,
        None => fallback?,
    };
    documents.get(&target)
}

/// Applies one already-accepted workspace mode to exactly the supplied window targets. The
/// caller owns target selection: preference broadcasts pass the main and all current documents.
fn apply_workspace_mode_to_targets<'a, T: 'a>(
    mode: EditorWorkspaceMode,
    targets: impl IntoIterator<Item = &'a T>,
    mut apply: impl FnMut(&'a T, EditorWorkspaceMode),
) {
    for target in targets {
        apply(target, mode);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    use runeshot_app::DocumentTool;
    use runeshot_capture::{DisplayId, WindowId};
    use runeshot_editor::{EditCommand, HistoryMerge};
    use runeshot_export::{RenderNotice, Rgba8};
    use runeshot_platform_windows::{
        DisplayColorMode, DisplayInfo, DisplayRotation, WindowFlags, WindowInfo, WindowState,
        WindowsInventory,
    };

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect {
        PhysicalRect::new(x, y, width, height).unwrap()
    }

    #[test]
    fn screenshot_thumbnail_preserves_pixel_channels_and_fits_its_bounds() {
        let surface = PixelSurface::from_bytes(
            2,
            1,
            12,
            PixelFormat::Bgra8,
            vec![30, 20, 10, 40, 70, 60, 50, 80, 0, 0, 0, 0],
        )
        .unwrap();
        let thumbnail = screenshot_thumbnail(&surface).unwrap();
        assert_eq!(thumbnail.size(), (2, 1));
        assert_eq!(thumbnail.rgba(), [10, 20, 30, 40, 50, 60, 70, 80]);

        let surface =
            PixelSurface::new(1_200, 400, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
        assert_eq!(screenshot_thumbnail(&surface).unwrap().size(), (576, 192));
    }

    #[test]
    fn screenshot_save_uses_the_configured_folder_and_format_for_each_unique_output() {
        let folder = std::env::temp_dir().join("runeshot-output-config");
        let mut settings = ScreenshotPreferences {
            folder: Some(folder.clone()),
            format: runeshot_app::ImageFormat::Jpeg,
            ..ScreenshotPreferences::default()
        };
        let original = screenshot_save(&settings, "Original").unwrap();
        let edited = screenshot_save(&settings, "Screenshot").unwrap();
        assert_eq!(original.destination.parent(), Some(folder.as_path()));
        assert_eq!(edited.destination.parent(), Some(folder.as_path()));
        assert_ne!(original.destination, edited.destination);
        assert_eq!(edited.destination.extension().unwrap(), "jpg");
        assert_ne!(
            edited.destination,
            screenshot_save(&settings, "Screenshot")
                .unwrap()
                .destination
        );
        settings.folder = Some(PathBuf::from("relative/path"));
        assert!(screenshot_save(&settings, "Original").is_err());
        settings.folder = None;
        settings.format = runeshot_app::ImageFormat::Png;
        let default = screenshot_save(&settings, "Original").unwrap();
        assert!(
            default
                .destination
                .parent()
                .unwrap()
                .ends_with("Pictures/ReClip")
        );
        assert_eq!(default.destination.extension().unwrap(), "png");
    }

    #[cfg(windows)]
    #[test]
    fn screenshot_autosave_publishes_the_original_atomically_and_reports_folder_errors() {
        let document_id = DocumentId::new();
        let folder = std::env::temp_dir().join(format!("runeshot-autosave-{document_id}"));
        let mut document = preview_runtime();
        let output = screenshot_save(
            &ScreenshotPreferences {
                folder: Some(folder.clone()),
                ..ScreenshotPreferences::default()
            },
            "Screenshot",
        )
        .unwrap();
        let saved_path = output.publish(document.background().surface()).unwrap();
        let original = std::fs::read(&saved_path).unwrap();
        set_crop(
            &mut document,
            runeshot_domain::DocumentRect::from_xywh(0.0, 0.0, 2.0, 3.0).unwrap(),
        );
        let token = document.operation_token();
        let (wake, ready) = mpsc::channel();
        let job = ActiveAutosave::start(output.clone(), document.render_snapshot(), wake).unwrap();
        document.undo().unwrap();
        assert_eq!(
            ready.recv_timeout(Duration::from_secs(5)).unwrap(),
            UiIntent::CaptureAutosaveReady(token)
        );
        assert_eq!(job.finish().unwrap(), saved_path);
        assert!(!document.accepts(token));
        assert_ne!(std::fs::read(&saved_path).unwrap(), original);
        assert_eq!(
            output
                .publish_snapshot(&document.render_snapshot())
                .unwrap(),
            saved_path
        );
        assert_eq!(std::fs::read(&saved_path).unwrap(), original);
        assert!(std::fs::read(&saved_path).unwrap().starts_with(b"\x89PNG"));
        let invalid = ImageSave::new(
            saved_path.join("nested.png"),
            &ScreenshotPreferences::default(),
        );
        assert!(invalid.publish(document.background().surface()).is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_file(saved_path).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    fn staging_runtime() -> DocumentRuntime {
        DocumentRuntime::new(
            DocumentId::new(),
            PixelSurface::new(
                2,
                2,
                PixelFormat::Rgba8,
                runeshot_export::Rgba8::TRANSPARENT,
            )
            .unwrap(),
            DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
            1.0,
        )
        .unwrap()
    }

    fn preview_runtime() -> DocumentRuntime {
        DocumentRuntime::new(
            DocumentId::new(),
            PixelSurface::new(4, 4, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap(),
            DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
            1.0,
        )
        .unwrap()
    }

    fn set_crop(runtime: &mut DocumentRuntime, rect: runeshot_domain::DocumentRect) {
        runtime
            .execute(
                EditCommand::SetCrop {
                    before: runtime.editor().document().crop(),
                    after: rect,
                },
                HistoryMerge::Never,
            )
            .unwrap();
    }

    fn open_registry(runtime: &DocumentRuntime) -> DocumentRegistry {
        let mut registry = DocumentRegistry::default();
        registry
            .begin_open(runtime.id(), DocumentMetadata::new("Preview"))
            .unwrap();
        registry.mark_open(runtime.id()).unwrap();
        registry
    }

    fn preview_output(width: u32, height: u32, notices: Vec<RenderNotice>) -> FlattenOutput {
        FlattenOutput {
            surface: PixelSurface::new(width, height, PixelFormat::Rgba8, Rgba8::TRANSPARENT)
                .unwrap(),
            notices,
        }
    }

    fn staging_request(
        runtime: &DocumentRuntime,
        budget: &Arc<DocumentRenderStagingBudget>,
    ) -> DocumentRenderRequest {
        let snapshot = runtime.render_snapshot();
        let semantic_bytes = snapshot.document().retained_semantic_bytes();
        DocumentRenderRequest {
            document_id: runtime.id(),
            purpose: RenderPurpose::Copy,
            snapshot,
            summary: runtime.summary(),
            _staging_reservation: budget.try_reserve(semantic_bytes).unwrap(),
        }
    }

    fn inventory() -> WindowsInventory {
        WindowsInventory::new(
            1,
            vec![
                DisplayInfo {
                    id: DisplayId::new(1),
                    device_name: "left".to_owned(),
                    bounds: rect(-1_920, 0, 1_920, 1_080),
                    work_area: None,
                    scale_factor: 1.0,
                    is_primary: false,
                    rotation: DisplayRotation::Landscape,
                    color_mode: DisplayColorMode::Sdr,
                },
                DisplayInfo {
                    id: DisplayId::new(2),
                    device_name: "primary".to_owned(),
                    bounds: rect(0, 0, 2_560, 1_440),
                    work_area: None,
                    scale_factor: 1.0,
                    is_primary: true,
                    rotation: DisplayRotation::Landscape,
                    color_mode: DisplayColorMode::Sdr,
                },
            ],
            vec![WindowInfo {
                id: WindowId::new(10),
                title: "Editor".to_owned(),
                class_name: "EditorWindow".to_owned(),
                process_id: 4,
                bounds: rect(-200, 100, 800, 600),
                client_bounds: None,
                state: WindowState::Normal,
                flags: WindowFlags::default().with_visible(true),
            }],
        )
    }

    #[test]
    fn selection_modes_resolve_against_the_frozen_inventory() {
        let inventory = inventory();
        assert_eq!(
            selection_for_mode(
                OverlayMode::Region,
                rect(-50, 20, 100, 50),
                None,
                &inventory
            )
            .unwrap(),
            CaptureSelection::Region(rect(-50, 20, 100, 50))
        );
        assert_eq!(
            selection_for_mode(
                OverlayMode::Window,
                rect(0, 200, 10, 10),
                Some(WindowId::new(10)),
                &inventory
            )
            .unwrap(),
            CaptureSelection::Window(WindowId::new(10))
        );
        assert_eq!(
            selection_for_mode(
                OverlayMode::Display,
                rect(-100, 20, 10, 10),
                None,
                &inventory
            )
            .unwrap(),
            CaptureSelection::Display(DisplayId::new(1))
        );
    }

    #[test]
    fn screenshot_preview_uses_the_captured_display_and_largest_overlap() {
        let inventory = inventory();
        let left = DisplayId::new(1);
        let primary = DisplayId::new(2);
        for (selection, expected) in [
            (CaptureSelection::Display(left), left),
            (CaptureSelection::Window(WindowId::new(10)), primary),
            (CaptureSelection::Region(rect(-200, 100, 250, 50)), left),
            (CaptureSelection::Region(rect(-50, 100, 100, 50)), primary),
        ] {
            assert_eq!(
                screenshot_display(selection, &inventory).unwrap().id,
                expected
            );
        }
    }

    #[test]
    fn recording_region_uses_the_containing_display_and_rejects_a_seam() {
        let inventory = inventory();
        let region = rect(-720, 30, 400, 600);
        let (target, display, bounds) =
            recording_target(CaptureSelection::Region(region), &inventory).unwrap();
        assert_eq!(target, CaptureTarget::Region(region));
        assert_eq!(display.id, DisplayId::new(1));
        assert_eq!(bounds, region);

        let crosses_displays = CaptureSelection::Region(rect(-50, 20, 100, 50));
        let failure = recording_target(crosses_displays, &inventory).unwrap_err();
        assert!(failure.contains("one display"));
        assert_eq!(
            selection_for_mode(
                OverlayMode::Region,
                rect(-50, 20, 100, 50),
                None,
                &inventory
            )
            .unwrap(),
            crosses_displays
        );
    }

    #[test]
    fn recording_window_keeps_identity_and_places_controls_on_largest_overlap() {
        let inventory = inventory();
        let id = WindowId::new(10);
        let (target, display, bounds) =
            recording_target(CaptureSelection::Window(id), &inventory).unwrap();
        assert_eq!(target, CaptureTarget::Window(id));
        assert_eq!(display.id, DisplayId::new(2));
        assert_eq!(bounds, inventory.windows[0].bounds);
        assert!(recording_target(CaptureSelection::Window(WindowId::new(99)), &inventory).is_err());

        let id = DisplayId::new(1);
        let (target, display, bounds) =
            recording_target(CaptureSelection::Display(id), &inventory).unwrap();
        assert_eq!(target, CaptureTarget::Display(id));
        assert_eq!(display.id, id);
        assert_eq!(bounds, inventory.displays[0].bounds);
    }

    #[test]
    fn overlapping_windows_resolve_the_exact_selected_identity() {
        let mut inventory = inventory();
        inventory.windows.push(WindowInfo {
            id: WindowId::new(11),
            title: "Overlapping".to_owned(),
            class_name: "OverlayWindow".to_owned(),
            process_id: 5,
            bounds: rect(-100, 150, 700, 500),
            client_bounds: None,
            state: WindowState::Normal,
            flags: WindowFlags::default().with_visible(true),
        });
        let selection = selection_for_mode(
            OverlayMode::Window,
            rect(-50, 200, 300, 200),
            Some(WindowId::new(11)),
            &inventory,
        )
        .unwrap();
        assert_eq!(selection, CaptureSelection::Window(WindowId::new(11)));
        assert!(
            selection_for_mode(
                OverlayMode::Window,
                rect(-50, 200, 300, 200),
                None,
                &inventory,
            )
            .is_err()
        );
    }

    #[test]
    fn visible_window_candidates_are_clipped_and_gap_only_windows_are_omitted() {
        let displays = vec![
            display_info(1, 0, 0, 100, 100, true),
            display_info(2, 200, 0, 100, 100, false),
        ];
        assert_eq!(
            visible_window_bounds(rect(-20, 10, 60, 40), &displays),
            Some(rect(0, 10, 40, 40))
        );
        assert_eq!(
            visible_window_bounds(rect(120, 10, 40, 40), &displays),
            None
        );
        assert_eq!(
            visible_window_bounds(rect(80, 10, 140, 40), &displays),
            Some(rect(80, 10, 140, 40))
        );
    }

    #[test]
    fn stale_overlay_topology_is_rejected_without_index_fallback() {
        let inventory = inventory();
        let overlays = inventory
            .displays
            .iter()
            .enumerate()
            .map(|(index, display)| OverlayDisplay {
                index,
                label: display.device_name.clone(),
                x: f64::from(display.bounds.x()),
                y: f64::from(display.bounds.y()),
                width: f64::from(display.bounds.size().width()),
                height: f64::from(display.bounds.size().height()),
                scale: display.scale_factor,
                primary: display.is_primary,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            overlay_display_order(&overlays, &inventory).unwrap(),
            vec![DisplayId::new(1), DisplayId::new(2)]
        );
        let mut changed = overlays;
        changed[0].x += 1.0;
        assert!(overlay_display_order(&changed, &inventory).is_err());
        assert!(overlay_display_order(&changed[1..], &inventory).is_err());
    }

    #[test]
    fn replacement_capture_errors_keep_the_retained_editor_visible() {
        let mut state = State::default();
        state.show_capturing();
        apply_error_state(&mut state, "capture failed".to_owned(), true);
        assert_eq!(state.workspace, runeshot_ui::WorkspaceState::Editing);
        assert_eq!(state.error_message.as_deref(), Some("capture failed"));
        assert_eq!(
            state.status_message.as_deref(),
            Some("Capture failed: capture failed")
        );
    }

    fn display_info(
        id: u64,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        is_primary: bool,
    ) -> DisplayInfo {
        DisplayInfo {
            id: DisplayId::new(id),
            device_name: format!("display-{id}"),
            bounds: rect(x, y, width, height),
            work_area: None,
            scale_factor: 1.0,
            is_primary,
            rotation: DisplayRotation::Landscape,
            color_mode: DisplayColorMode::Sdr,
        }
    }

    #[test]
    fn tray_icon_is_a_complete_rgba_square() {
        let icon = tray_icon();
        let _ = icon;
        // Tray validates the private buffer on construction; pure icon generation must not panic.
    }

    #[test]
    fn tray_keeps_both_workspace_directions_available() {
        let menu = tray_menu(true, Some("Ctrl+Alt+S"));
        for expected in ["workspace-standard", "workspace-expert"] {
            assert!(menu.iter().any(|item| matches!(
                item,
                TrayItem::Action { id, enabled: true, .. } if id == expected
            )));
        }
    }

    #[test]
    fn tray_recording_action_requires_a_controller_and_opens_a_video_region() {
        let has_video = |available| {
            tray_menu(available, None).iter().any(
                |item| matches!(item, TrayItem::Action { id, enabled: true, .. } if id == "record"),
            )
        };
        assert!(has_video(true));
        assert!(!has_video(false));
        assert_eq!(
            recording_request(),
            UiIntent::Capture(CaptureIntent::Begin {
                capture_mode: CaptureMode::Video,
                selection_mode: SelectionMode::Region,
                countdown_enabled: false,
            })
        );
    }

    #[test]
    fn semantic_generation_advance_requests_exactly_one_preview() {
        let mut runtime = preview_runtime();
        let mut registry = open_registry(&runtime);
        set_crop(
            &mut runtime,
            runeshot_domain::DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
        );
        let summary = runtime.summary();
        let mut previews = 0;
        if summary_advances_generation(registry.current_generation(runtime.id()), summary) {
            previews += 1;
        }
        registry
            .apply_runtime_summary(runtime.id(), summary)
            .unwrap();
        if summary_advances_generation(registry.current_generation(runtime.id()), summary) {
            previews += 1;
        }
        assert_eq!(previews, 1);
    }

    #[test]
    fn same_generation_save_completion_never_requests_preview() {
        let mut runtime = preview_runtime();
        let mut registry = open_registry(&runtime);
        set_crop(
            &mut runtime,
            runeshot_domain::DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
        );
        registry
            .apply_runtime_summary(runtime.id(), runtime.summary())
            .unwrap();
        let token = runtime.operation_token();
        assert!(runtime.mark_saved(token));
        let clean = runtime.summary();
        assert!(!clean.is_dirty());
        assert!(!summary_advances_generation(
            registry.current_generation(runtime.id()),
            clean
        ));
        registry.apply_runtime_summary(runtime.id(), clean).unwrap();
    }

    #[test]
    fn initial_open_requests_preview_only_during_opening_transition() {
        let runtime = preview_runtime();
        let mut registry = DocumentRegistry::default();
        registry
            .begin_open(runtime.id(), DocumentMetadata::new("Preview"))
            .unwrap();
        assert!(initial_preview_required(registry.route(runtime.id())));
        registry.mark_open(runtime.id()).unwrap();
        assert!(!initial_preview_required(registry.route(runtime.id())));
    }

    #[test]
    fn rapid_preview_generations_keep_only_the_latest_snapshot() {
        let mut runtime = preview_runtime();
        let first = runtime.render_snapshot();
        set_crop(
            &mut runtime,
            runeshot_domain::DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
        );
        let second = runtime.render_snapshot();
        set_crop(
            &mut runtime,
            runeshot_domain::DocumentRect::from_xywh(0.0, 0.0, 4.0, 4.0).unwrap(),
        );
        let latest = runtime.render_snapshot();
        let latest_token = latest.token();
        let mut queue = DocumentRenderQueue::new(
            RenderQueueLimits::new(4, DOCUMENT_RENDER_MAX_SEMANTIC_BYTES).unwrap(),
        );
        queue.enqueue(first, RenderPurpose::Preview).unwrap();
        queue.enqueue(second, RenderPurpose::Preview).unwrap();
        queue.enqueue(latest, RenderPurpose::Preview).unwrap();
        assert_eq!(queue.metrics().queued_items, 1);
        assert_eq!(queue.process_next().unwrap().token(), latest_token);
    }

    #[test]
    fn raster_worker_wakes_broker_and_only_renders_latest_waiting_preview() {
        let (wake, ready) = mpsc::channel();
        let mut raster = crate::document_render::DocumentRasterWorker::new(move || {
            let _ = wake.send(());
        });
        let mut queue = DocumentRenderQueue::new(
            RenderQueueLimits::new(4, DOCUMENT_RENDER_MAX_SEMANTIC_BYTES).unwrap(),
        );
        let mut runtime = preview_runtime();
        let initial = runtime.operation_token();
        queue
            .enqueue(runtime.render_snapshot(), RenderPurpose::Preview)
            .unwrap();
        assert!(raster.poll(&mut queue).is_none());
        for size in [2., 3.] {
            set_crop(
                &mut runtime,
                runeshot_domain::DocumentRect::from_xywh(0., 0., size, size).unwrap(),
            );
            queue
                .enqueue(runtime.render_snapshot(), RenderPurpose::Preview)
                .unwrap();
        }
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(raster.poll(&mut queue).unwrap().token(), initial);
        assert!(!runtime.accepts(initial));
        assert!(raster.poll(&mut queue).is_none());
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let latest = raster.poll(&mut queue).unwrap();
        assert!(runtime.accepts(latest.token()));
        assert_eq!(latest.into_output().unwrap().surface.width(), 3);
        assert_eq!(queue.metrics().processed, 2);
    }

    #[test]
    fn warm_generation_invalidates_only_older_previews_for_its_document() {
        let mut first = preview_runtime();
        let sibling = preview_runtime();
        let mut queue = DocumentRenderQueue::new(
            RenderQueueLimits::new(4, DOCUMENT_RENDER_MAX_SEMANTIC_BYTES).unwrap(),
        );
        queue
            .enqueue(first.render_snapshot(), RenderPurpose::Preview)
            .unwrap();
        queue
            .enqueue(first.render_snapshot(), RenderPurpose::Copy)
            .unwrap();
        queue
            .enqueue(sibling.render_snapshot(), RenderPurpose::Preview)
            .unwrap();
        set_crop(
            &mut first,
            runeshot_domain::DocumentRect::from_xywh(0., 0., 3., 3.).unwrap(),
        );
        queue.discard_stale_previews(first.operation_token());
        assert_eq!(queue.metrics().superseded, 1);
        assert_eq!(queue.process_next().unwrap().purpose(), RenderPurpose::Copy);
        assert_eq!(
            queue.process_next().unwrap().token(),
            sibling.operation_token()
        );
        assert!(queue.process_next().is_none());
    }

    #[test]
    fn view_only_changes_never_request_preview() {
        let mut runtime = preview_runtime();
        let registry = open_registry(&runtime);
        runtime.view_mut().set_active_tool(DocumentTool::Pan);
        runtime
            .view_mut()
            .canvas_mut()
            .set_viewport(DipRect::from_xywh(0.0, 0.0, 1_280.0, 720.0).unwrap())
            .unwrap();
        assert!(!summary_advances_generation(
            registry.current_generation(runtime.id()),
            runtime.summary()
        ));
    }

    #[test]
    fn stale_preview_never_calls_converter_or_replaces_pixels() {
        let conversions = Cell::new(0);
        let prepared = prepare_preview(
            false,
            DocumentSize::new(2.0, 2.0).unwrap(),
            preview_output(2, 2, Vec::new()),
            |_| {
                conversions.set(conversions.get() + 1);
                Ok(())
            },
        );
        assert!(matches!(prepared, PreparedPreview::Stale));
        assert_eq!(conversions.get(), 0);
    }

    #[test]
    fn current_preview_consumes_matching_rgba_without_duplicate() {
        let surface = PixelSurface::new(2, 2, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
        let allocation = surface.bytes().as_ptr();
        let output = FlattenOutput {
            surface,
            notices: Vec::new(),
        };
        let prepared = prepare_preview(
            true,
            DocumentSize::new(2.0, 2.0).unwrap(),
            output,
            rgba_bytes_owned,
        );
        let PreparedPreview::Ready {
            pixels: (width, height, bytes),
            warning,
        } = prepared
        else {
            panic!("current preview should convert");
        };
        assert_eq!((width, height), (2, 2));
        assert_eq!(bytes.as_ptr(), allocation);
        assert_eq!(warning, None);
    }

    #[test]
    fn mismatched_crop_dimensions_keep_prior_pixels_and_skip_conversion() {
        let conversions = Cell::new(0);
        let prepared = prepare_preview(
            true,
            DocumentSize::new(4.0, 4.0).unwrap(),
            preview_output(2, 2, Vec::new()),
            |_| {
                conversions.set(conversions.get() + 1);
                Ok(())
            },
        );
        let PreparedPreview::Rejected(message) = prepared else {
            panic!("mismatched preview should be rejected");
        };
        assert!(message.contains("kept prior pixels"));
        assert_eq!(conversions.get(), 0);
    }

    #[test]
    fn quarter_turn_preview_accepts_the_rotated_crop_dimensions() {
        let size = DocumentSize::new(3.0, 2.0).unwrap();
        for turns in 0..4 {
            let expected = oriented_crop_size(size, turns);
            let output = if turns % 2 == 1 {
                preview_output(2, 3, vec![])
            } else {
                preview_output(3, 2, vec![])
            };
            assert!(matches!(
                prepare_preview(true, expected, output, Ok),
                PreparedPreview::Ready { .. }
            ));
        }
    }

    #[test]
    fn current_partial_preview_applies_with_deduplicated_warning() {
        let notice = RenderNotice {
            node_id: runeshot_editor::NodeId::new(),
            feature: "cosmetic blur",
        };
        let prepared = prepare_preview(
            true,
            DocumentSize::new(2.0, 2.0).unwrap(),
            preview_output(2, 2, vec![notice.clone(), notice]),
            |_| Ok(()),
        );
        let PreparedPreview::Ready { warning, .. } = prepared else {
            panic!("partial preview should remain visible");
        };
        assert_eq!(
            warning.as_deref(),
            Some("Preview is partial; renderer omitted: cosmetic blur")
        );
    }

    #[test]
    fn snapshot_staging_item_budget_is_independent_and_nonblocking() {
        let budget = Arc::new(DocumentRenderStagingBudget::new(1, usize::MAX));
        let runtime = staging_runtime();
        let semantic_bytes = runtime
            .render_snapshot()
            .document()
            .retained_semantic_bytes();
        let (sender, receiver) = mpsc::sync_channel(2);
        sender.try_send(staging_request(&runtime, &budget)).unwrap();
        assert_eq!(
            budget.usage(),
            DocumentRenderStagingUsage {
                items: 1,
                semantic_bytes,
            }
        );

        assert!(matches!(
            budget.try_reserve(semantic_bytes),
            Err(DocumentRenderStagingError::ItemFull { queued_items: 1 })
        ));
        assert_eq!(budget.usage().items, 1);
        drop(receiver.recv().unwrap());
        assert_eq!(budget.usage(), DocumentRenderStagingUsage::default());

        drop(receiver);
        assert!(matches!(
            sender.try_send(staging_request(&runtime, &budget)),
            Err(mpsc::TrySendError::Disconnected(_))
        ));
        assert_eq!(budget.usage(), DocumentRenderStagingUsage::default());
    }

    #[test]
    fn snapshot_staging_channel_full_releases_the_rejected_reservation() {
        let budget = Arc::new(DocumentRenderStagingBudget::new(2, usize::MAX));
        let runtime = staging_runtime();
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.try_send(staging_request(&runtime, &budget)).unwrap();
        assert!(matches!(
            sender.try_send(staging_request(&runtime, &budget)),
            Err(mpsc::TrySendError::Full(_))
        ));
        assert_eq!(budget.usage().items, 1);
        drop(receiver);
        assert_eq!(budget.usage(), DocumentRenderStagingUsage::default());
    }

    #[test]
    fn snapshot_staging_semantic_byte_limit_excludes_background_pixels() {
        let runtime = staging_runtime();
        let snapshot = runtime.render_snapshot();
        let background_count = runtime.background().strong_count();
        let semantic_bytes = snapshot.document().retained_semantic_bytes();
        assert_eq!(runtime.background().strong_count(), background_count);
        let budget = Arc::new(DocumentRenderStagingBudget::new(2, semantic_bytes));
        let reservation = budget.try_reserve(semantic_bytes).unwrap();

        assert!(matches!(
            budget.try_reserve(semantic_bytes),
            Err(DocumentRenderStagingError::ByteFull {
                requested_semantic_bytes,
                queued_semantic_bytes,
            }) if requested_semantic_bytes == semantic_bytes
                && queued_semantic_bytes == semantic_bytes
        ));
        assert_eq!(budget.usage().items, 1);
        drop(reservation);
        assert_eq!(budget.usage(), DocumentRenderStagingUsage::default());
        assert_eq!(runtime.background().strong_count(), background_count);
    }

    #[test]
    fn accepted_workspace_mode_reaches_main_current_documents_and_a_late_ready_document() {
        struct Target {
            mode: Cell<EditorWorkspaceMode>,
            applications: Cell<u32>,
        }
        impl Target {
            fn new() -> Self {
                Self {
                    mode: Cell::new(EditorWorkspaceMode::Standard),
                    applications: Cell::new(0),
                }
            }

            fn apply(&self, mode: EditorWorkspaceMode) {
                self.mode.set(mode);
                self.applications.set(self.applications.get() + 1);
            }
        }

        let main = Target::new();
        let first_document = Target::new();
        let second_document = Target::new();
        let latest = EditorWorkspaceMode::Expert;
        apply_workspace_mode_to_targets(
            latest,
            std::iter::once(&main).chain([&first_document, &second_document]),
            Target::apply,
        );
        for target in [&main, &first_document, &second_document] {
            assert_eq!(target.mode.get(), latest);
            assert_eq!(
                target.applications.get(),
                1,
                "one accepted change applies once"
            );
        }

        // The document was created from the earlier Standard snapshot, then became ready after
        // the accepted change. Ready-handle adoption applies the broker's latest snapshot once.
        let late_document = Target::new();
        apply_workspace_mode_to_targets(latest, std::iter::once(&late_document), Target::apply);
        assert_eq!(late_document.mode.get(), latest);
        assert_eq!(late_document.applications.get(), 1);
    }

    #[test]
    fn closed_document_error_never_falls_back_to_an_open_sibling() {
        let closed = DocumentId::new();
        let sibling = DocumentId::new();
        let documents = HashMap::from([(sibling, "sibling")]);
        assert_eq!(
            document_error_target(&documents, Some(closed), Some(sibling)),
            None
        );
        assert_eq!(
            document_error_target(&documents, None, Some(sibling)),
            Some(&"sibling")
        );
    }
}
