use std::path::PathBuf;

use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect, WindowId};
use runeshot_domain::{CountdownDuration, RecordingStateMachine, StartMode};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OperationId(u64);

impl OperationId {
    pub const fn get(self) -> u64 {
        self.0
    }

    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }
}

macro_rules! opaque_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn get(self) -> u64 {
                self.0
            }
        }
    };
}

opaque_id!(CaptureAssetId);
opaque_id!(ExportArtifactId);
opaque_id!(RecordingOutputId);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InventorySnapshot {
    pub generation: u64,
    pub displays: Vec<DisplayId>,
    pub windows: Vec<WindowId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SnapshotRequest {
    VirtualDesktop,
    Target(CaptureTarget),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StillSource {
    pub asset: CaptureAssetId,
    /// `None` means the platform capture already exactly matches its window/display target.
    pub crop: Option<PhysicalRect>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveRequest {
    pub suggested_name: String,
}

impl SaveRequest {
    pub fn new(suggested_name: impl Into<String>) -> Self {
        Self {
            suggested_name: suggested_name.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExportAction {
    Copy,
    Save(SaveRequest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExportPhase {
    Rendering,
    Delivering(ExportArtifactId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportingState {
    pub operation: OperationId,
    pub source: StillSource,
    pub action: ExportAction,
    pub phase: ExportPhase,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingRequest {
    pub target: CaptureTarget,
    pub start_mode: StartMode,
}

impl RecordingRequest {
    /// Recording starts immediately unless the caller explicitly replaces the start mode.
    pub fn new(target: CaptureTarget) -> Self {
        Self {
            target,
            start_mode: StartMode::Instant,
        }
    }

    #[must_use]
    pub fn with_countdown(mut self, duration: CountdownDuration) -> Self {
        self.start_mode = StartMode::Countdown(duration);
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingWorkflow {
    pub operation: OperationId,
    pub request: RecordingRequest,
    pub preparing: bool,
    pub machine: RecordingStateMachine,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkflowFailureKind {
    Inventory,
    Capture,
    Export,
    Clipboard,
    Save,
    Recording,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkflowFailure {
    pub kind: WorkflowFailureKind,
    pub message: String,
}

impl WorkflowFailure {
    pub fn new(kind: WorkflowFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RetryPlan {
    Snapshot(SnapshotRequest),
    Export {
        source: StillSource,
        action: ExportAction,
    },
    Recording(RecordingRequest),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ErrorState {
    pub failure: WorkflowFailure,
    pub retry: Option<RetryPlan>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowState {
    Idle,
    Snapshotting {
        operation: OperationId,
        request: SnapshotRequest,
    },
    Selecting {
        asset: CaptureAssetId,
        bounds: PhysicalRect,
        selection: PhysicalRect,
    },
    QuickComplete(StillSource),
    Editing(StillSource),
    Exporting(ExportingState),
    Recording(RecordingWorkflow),
    Error(ErrorState),
}

impl WorkflowState {
    pub const fn kind(&self) -> WorkflowStateKind {
        match self {
            Self::Idle => WorkflowStateKind::Idle,
            Self::Snapshotting { .. } => WorkflowStateKind::Snapshotting,
            Self::Selecting { .. } => WorkflowStateKind::Selecting,
            Self::QuickComplete(_) => WorkflowStateKind::QuickComplete,
            Self::Editing(_) => WorkflowStateKind::Editing,
            Self::Exporting(_) => WorkflowStateKind::Exporting,
            Self::Recording(_) => WorkflowStateKind::Recording,
            Self::Error(_) => WorkflowStateKind::Error,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkflowStateKind {
    Idle,
    Snapshotting,
    Selecting,
    QuickComplete,
    Editing,
    Exporting,
    Recording,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    RefreshInventory,
    NewRegionCapture,
    NewWindowCapture(WindowId),
    NewDisplayCapture(DisplayId),
    UpdateSelection(PhysicalRect),
    ConfirmSelection,
    Cancel,
    Copy,
    Save(SaveRequest),
    OpenEditor,
    StartRecording(RecordingRequest),
    PauseRecording,
    ResumeRecording,
    StopRecording,
    Retry,
    Reset,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowEvent {
    InventoryReady {
        operation: OperationId,
        inventory: InventorySnapshot,
    },
    InventoryFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
    SnapshotReady {
        operation: OperationId,
        asset: CaptureAssetId,
        bounds: PhysicalRect,
    },
    SnapshotFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
    ExportReady {
        operation: OperationId,
        artifact: ExportArtifactId,
    },
    ExportFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
    ClipboardWritten {
        operation: OperationId,
    },
    ClipboardFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
    FileSaved {
        operation: OperationId,
        path: PathBuf,
    },
    SaveFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
    RecordingPrepared {
        operation: OperationId,
    },
    CountdownElapsed {
        operation: OperationId,
    },
    RecordingFinalized {
        operation: OperationId,
        output: RecordingOutputId,
    },
    RecordingFailed {
        operation: OperationId,
        failure: WorkflowFailure,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiEffect {
    ShowEditor(StillSource),
    CaptureCompleted(StillSource),
    Saved(PathBuf),
    RecordingCompleted(RecordingOutputId),
    ShowError(WorkflowFailure),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    RefreshInventory {
        operation: OperationId,
    },
    CaptureSnapshot {
        operation: OperationId,
        request: SnapshotRequest,
    },
    CancelCapture {
        operation: OperationId,
    },
    RenderExport {
        operation: OperationId,
        source: StillSource,
    },
    CancelExport {
        operation: OperationId,
    },
    WriteClipboard {
        operation: OperationId,
        artifact: ExportArtifactId,
    },
    SaveArtifact {
        operation: OperationId,
        artifact: ExportArtifactId,
        request: SaveRequest,
    },
    PrepareRecording {
        operation: OperationId,
        request: RecordingRequest,
    },
    StartCountdown {
        operation: OperationId,
        duration: CountdownDuration,
    },
    CancelCountdown {
        operation: OperationId,
    },
    StartRecording {
        operation: OperationId,
    },
    PauseRecording {
        operation: OperationId,
    },
    ResumeRecording {
        operation: OperationId,
    },
    FinalizeRecording {
        operation: OperationId,
    },
    CancelRecording {
        operation: OperationId,
    },
    Ui(UiEffect),
}
