//! Testable application workflows connecting capture, selection, editing, and output ports.

#![forbid(unsafe_code)]

mod coordinator;
mod desktop;
mod document_runtime;
mod documents;
mod model;
mod ports;
mod preferences;

pub use coordinator::{Coordinator, CoordinatorError, EventOutcome};
pub use desktop::{
    DesktopAssetService, DesktopCaptureService, DesktopCommand, DesktopEffect,
    DesktopEffectDisposition, DesktopError, DesktopEvent, DesktopGeometryError,
    DesktopOrchestrator, DesktopOutcome, DesktopOutputService, DesktopServiceError,
    DesktopServices, DesktopState, DesktopStateKind, DesktopUiEffect, EditorAssetId, FrozenDesktop,
    FrozenDisplay, FrozenWindow, OutputAction, ResolvedSelection, ScreenshotTrigger,
    SelectionChoice, SelectionMode, SelectionSession, execute_desktop_effect,
};
pub use document_runtime::{
    CanonicalBackground, DocumentGeneration, DocumentInspectorSection, DocumentInspectorTab,
    DocumentOperationToken, DocumentRenderSnapshot, DocumentRuntime, DocumentRuntimeError,
    DocumentRuntimeSummary, DocumentTool, DocumentViewError, DocumentViewState,
    EXPERT_INSPECTOR_DEFAULT, EXPERT_INSPECTOR_MAX, EXPERT_INSPECTOR_MIN, InspectorViewState,
    STANDARD_INSPECTOR_DEFAULT, STANDARD_INSPECTOR_MAX, STANDARD_INSPECTOR_MIN,
};
pub use documents::{
    DEFAULT_DOCUMENT_HISTORY_BYTES, DEFAULT_GLOBAL_HISTORY_BYTES, DesktopMessage, DocumentEntry,
    DocumentLifecycle, DocumentMetadata, DocumentRegistry, DocumentResourceUsage, DocumentRoute,
    ExclusiveSessionGate, GateAcquire, GateRelease, HistoryBudgetPolicy, HistoryBudgetPolicyError,
    MessageSource, RecordingGate, RegistryChange, RegistryError, SelectorGate, document_window_key,
};
pub use model::{
    CaptureAssetId, Command, Effect, ErrorState, ExportAction, ExportArtifactId, ExportPhase,
    ExportingState, InventorySnapshot, OperationId, RecordingOutputId, RecordingRequest,
    RecordingWorkflow, RetryPlan, SaveRequest, SnapshotRequest, StillSource, UiEffect,
    WorkflowEvent, WorkflowFailure, WorkflowFailureKind, WorkflowState, WorkflowStateKind,
};
pub use ports::{
    CapturePort, ClipboardPort, ClockPort, EffectDisposition, ExportPort, InventoryPort, PortError,
    Ports, SavePort, execute_effect,
};
pub use preferences::{
    AppearancePreferences, CAPTURE_PREVIEW_MAX_SECONDS, CAPTURE_PREVIEW_MIN_SECONDS,
    CaptureFollowUp, CaptureMediaPreference, CapturePreferences, CapturePreviewDisplay,
    CaptureTargetPreference, DEFAULT_CAPTURE_SHORTCUT, DecodedPreferences, DrawingToolBehavior,
    EditorPreferences, EditorWorkspaceMode, ImageCompression, ImageFormat,
    MAX_PEN_SWATCH_NAME_CHARS, MAX_PEN_SWATCHES, PenPreferences, PenSwatch, PreferenceChange,
    PreferencesDecodeError, RecordingCodec, RecordingEncoder, RecordingFrameRate,
    RecordingPreferences, RecordingQuality, ScreenshotPreferences, SnapPreferences,
    ThemePreference, USER_PREFERENCES_SCHEMA_VERSION, UserPreferences,
};
