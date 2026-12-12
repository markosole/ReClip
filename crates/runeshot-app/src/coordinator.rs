use std::path::PathBuf;

use runeshot_capture::{CaptureTarget, PhysicalRect};
use runeshot_domain::{
    RecordingAction, RecordingFailure, RecordingFailureCode, RecordingStateKind,
    RecordingStateMachine, RecordingTransitionError, StartMode,
};
use thiserror::Error;

use crate::{
    Command, Effect, ErrorState, ExportAction, ExportPhase, ExportingState, InventorySnapshot,
    OperationId, RecordingOutputId, RecordingRequest, RecordingWorkflow, RetryPlan,
    SnapshotRequest, StillSource, UiEffect, WorkflowEvent, WorkflowFailure, WorkflowState,
    WorkflowStateKind,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventOutcome {
    pub effects: Vec<Effect>,
    pub ignored_stale: bool,
}

impl EventOutcome {
    fn handled(effects: Vec<Effect>) -> Self {
        Self {
            effects,
            ignored_stale: false,
        }
    }

    const fn stale() -> Self {
        Self {
            effects: Vec::new(),
            ignored_stale: true,
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum CoordinatorError {
    #[error("command `{command}` is invalid while in state {state:?}")]
    InvalidCommand {
        state: WorkflowStateKind,
        command: &'static str,
    },
    #[error("event `{event}` is invalid while in state {state:?}")]
    InvalidEvent {
        state: WorkflowStateKind,
        event: &'static str,
    },
    #[error("selection {selection:?} is outside capture bounds {bounds:?}")]
    InvalidSelection {
        bounds: PhysicalRect,
        selection: PhysicalRect,
    },
    #[error("operation id space is exhausted")]
    OperationIdsExhausted,
    #[error(transparent)]
    RecordingTransition(#[from] RecordingTransitionError),
}

#[derive(Debug)]
pub struct Coordinator {
    state: WorkflowState,
    next_operation: u64,
    inventory_operation: Option<OperationId>,
    inventory: InventorySnapshot,
    last_region: Option<PhysicalRect>,
    last_saved_path: Option<PathBuf>,
    last_recording_output: Option<RecordingOutputId>,
}

impl Default for Coordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl Coordinator {
    pub const fn new() -> Self {
        Self {
            state: WorkflowState::Idle,
            next_operation: 1,
            inventory_operation: None,
            inventory: InventorySnapshot {
                generation: 0,
                displays: Vec::new(),
                windows: Vec::new(),
            },
            last_region: None,
            last_saved_path: None,
            last_recording_output: None,
        }
    }

    pub const fn state(&self) -> &WorkflowState {
        &self.state
    }

    pub const fn inventory(&self) -> &InventorySnapshot {
        &self.inventory
    }

    pub const fn inventory_operation(&self) -> Option<OperationId> {
        self.inventory_operation
    }

    pub const fn last_region(&self) -> Option<PhysicalRect> {
        self.last_region
    }

    pub fn last_saved_path(&self) -> Option<&PathBuf> {
        self.last_saved_path.as_ref()
    }

    pub const fn last_recording_output(&self) -> Option<RecordingOutputId> {
        self.last_recording_output
    }

    pub fn dispatch(&mut self, command: Command) -> Result<Vec<Effect>, CoordinatorError> {
        match command {
            Command::RefreshInventory => self.refresh_inventory(),
            Command::NewRegionCapture => self.start_snapshot(SnapshotRequest::VirtualDesktop),
            Command::NewWindowCapture(window) => {
                self.start_snapshot(SnapshotRequest::Target(CaptureTarget::Window(window)))
            }
            Command::NewDisplayCapture(display) => {
                self.start_snapshot(SnapshotRequest::Target(CaptureTarget::Display(display)))
            }
            Command::UpdateSelection(selection) => self.update_selection(selection),
            Command::ConfirmSelection => self.confirm_selection(),
            Command::Cancel => self.cancel(),
            Command::Copy => self.start_export(ExportAction::Copy),
            Command::Save(request) => self.start_export(ExportAction::Save(request)),
            Command::OpenEditor => self.open_editor(),
            Command::StartRecording(request) => self.start_recording(request),
            Command::PauseRecording => self.recording_action(&RecordingAction::Pause),
            Command::ResumeRecording => self.recording_action(&RecordingAction::Resume),
            Command::StopRecording => self.stop_recording(),
            Command::Retry => self.retry(),
            Command::Reset => self.reset(),
        }
    }

    pub fn handle(&mut self, event: WorkflowEvent) -> Result<EventOutcome, CoordinatorError> {
        match event {
            WorkflowEvent::InventoryReady {
                operation,
                inventory,
            } => Ok(self.inventory_ready(operation, inventory)),
            WorkflowEvent::InventoryFailed { operation, failure } => {
                Ok(self.inventory_failed(operation, failure))
            }
            WorkflowEvent::SnapshotReady {
                operation,
                asset,
                bounds,
            } => Ok(self.snapshot_ready(operation, asset, bounds)),
            WorkflowEvent::SnapshotFailed { operation, failure } => {
                Ok(self.snapshot_failed(operation, failure))
            }
            WorkflowEvent::ExportReady {
                operation,
                artifact,
            } => self.export_ready(operation, artifact),
            WorkflowEvent::ExportFailed { operation, failure } => {
                self.export_failed(operation, failure)
            }
            WorkflowEvent::ClipboardFailed { operation, failure } => {
                self.clipboard_failed(operation, failure)
            }
            WorkflowEvent::SaveFailed { operation, failure } => {
                self.save_failed(operation, failure)
            }
            WorkflowEvent::ClipboardWritten { operation } => self.clipboard_written(operation),
            WorkflowEvent::FileSaved { operation, path } => self.file_saved(operation, path),
            WorkflowEvent::RecordingPrepared { operation } => self.recording_prepared(operation),
            WorkflowEvent::CountdownElapsed { operation } => self.countdown_elapsed(operation),
            WorkflowEvent::RecordingFinalized { operation, output } => {
                self.recording_finalized(operation, output)
            }
            WorkflowEvent::RecordingFailed { operation, failure } => {
                Ok(self.recording_failed(operation, failure))
            }
        }
    }

    fn allocate_operation(&mut self) -> Result<OperationId, CoordinatorError> {
        let following = self
            .next_operation
            .checked_add(1)
            .ok_or(CoordinatorError::OperationIdsExhausted)?;
        let operation = OperationId::new(self.next_operation);
        self.next_operation = following;
        Ok(operation)
    }

    fn invalid_command(&self, command: &'static str) -> CoordinatorError {
        CoordinatorError::InvalidCommand {
            state: self.state.kind(),
            command,
        }
    }

    fn refresh_inventory(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let operation = self.allocate_operation()?;
        self.inventory_operation = Some(operation);
        Ok(vec![Effect::RefreshInventory { operation }])
    }

    fn start_snapshot(
        &mut self,
        request: SnapshotRequest,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        if !matches!(self.state, WorkflowState::Idle) {
            return Err(self.invalid_command("new_capture"));
        }
        let operation = self.allocate_operation()?;
        self.state = WorkflowState::Snapshotting {
            operation,
            request: request.clone(),
        };
        Ok(vec![Effect::CaptureSnapshot { operation, request }])
    }

    fn update_selection(
        &mut self,
        selection: PhysicalRect,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::Selecting {
            bounds,
            selection: current,
            ..
        } = &mut self.state
        else {
            return Err(self.invalid_command("update_selection"));
        };

        if !rect_contains(*bounds, selection) {
            return Err(CoordinatorError::InvalidSelection {
                bounds: *bounds,
                selection,
            });
        }
        *current = selection;
        Ok(Vec::new())
    }

    fn confirm_selection(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::Selecting {
            asset, selection, ..
        } = self.state
        else {
            return Err(self.invalid_command("confirm_selection"));
        };
        self.last_region = Some(selection);
        let source = StillSource {
            asset,
            crop: Some(selection),
        };
        self.state = WorkflowState::QuickComplete(source);
        Ok(vec![Effect::Ui(UiEffect::CaptureCompleted(source))])
    }

    fn open_editor(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::QuickComplete(source) = self.state else {
            return Err(self.invalid_command("open_editor"));
        };
        self.state = WorkflowState::Editing(source);
        Ok(vec![Effect::Ui(UiEffect::ShowEditor(source))])
    }

    fn start_export(&mut self, action: ExportAction) -> Result<Vec<Effect>, CoordinatorError> {
        let (WorkflowState::QuickComplete(source) | WorkflowState::Editing(source)) = self.state
        else {
            return Err(self.invalid_command("export"));
        };
        self.begin_export(source, action)
    }

    fn begin_export(
        &mut self,
        source: StillSource,
        action: ExportAction,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        let operation = self.allocate_operation()?;
        self.state = WorkflowState::Exporting(ExportingState {
            operation,
            source,
            action,
            phase: ExportPhase::Rendering,
        });
        Ok(vec![Effect::RenderExport { operation, source }])
    }

    fn start_recording(
        &mut self,
        request: RecordingRequest,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        if !matches!(self.state, WorkflowState::Idle) {
            return Err(self.invalid_command("start_recording"));
        }
        self.begin_recording(request)
    }

    fn begin_recording(
        &mut self,
        request: RecordingRequest,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        let operation = self.allocate_operation()?;
        self.state = WorkflowState::Recording(RecordingWorkflow {
            operation,
            request: request.clone(),
            preparing: true,
            machine: RecordingStateMachine::new(),
        });
        Ok(vec![Effect::PrepareRecording { operation, request }])
    }

    fn recording_action(
        &mut self,
        action: &RecordingAction,
    ) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return Err(self.invalid_command(action_name(action)));
        };
        if workflow.preparing {
            return Err(CoordinatorError::InvalidCommand {
                state: WorkflowStateKind::Recording,
                command: action_name(action),
            });
        }
        workflow.machine.apply(action.clone())?;
        let operation = workflow.operation;
        let effect = match action {
            RecordingAction::Pause => Effect::PauseRecording { operation },
            RecordingAction::Resume => Effect::ResumeRecording { operation },
            _ => {
                return Err(CoordinatorError::InvalidCommand {
                    state: WorkflowStateKind::Recording,
                    command: action_name(action),
                });
            }
        };
        Ok(vec![effect])
    }

    fn stop_recording(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return Err(self.invalid_command("stop_recording"));
        };
        if workflow.preparing {
            return Err(CoordinatorError::InvalidCommand {
                state: WorkflowStateKind::Recording,
                command: "stop_recording",
            });
        }
        workflow.machine.apply(RecordingAction::Stop)?;
        Ok(vec![Effect::FinalizeRecording {
            operation: workflow.operation,
        }])
    }

    fn cancel(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let effects = match &mut self.state {
            WorkflowState::Snapshotting { operation, .. } => {
                vec![Effect::CancelCapture {
                    operation: *operation,
                }]
            }
            WorkflowState::Selecting { .. }
            | WorkflowState::QuickComplete(_)
            | WorkflowState::Editing(_)
            | WorkflowState::Error(_) => Vec::new(),
            WorkflowState::Exporting(exporting) => {
                vec![Effect::CancelExport {
                    operation: exporting.operation,
                }]
            }
            WorkflowState::Recording(workflow) => {
                let mut effects = Vec::new();
                if workflow.machine.state().kind() == RecordingStateKind::Countdown {
                    effects.push(Effect::CancelCountdown {
                        operation: workflow.operation,
                    });
                }
                workflow.machine.apply(RecordingAction::Cancel)?;
                effects.push(Effect::CancelRecording {
                    operation: workflow.operation,
                });
                effects
            }
            WorkflowState::Idle => return Err(self.invalid_command("cancel")),
        };
        self.state = WorkflowState::Idle;
        Ok(effects)
    }

    fn retry(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        let WorkflowState::Error(error) = &self.state else {
            return Err(self.invalid_command("retry"));
        };
        let Some(plan) = error.retry.clone() else {
            return Err(self.invalid_command("retry"));
        };
        self.state = WorkflowState::Idle;
        match plan {
            RetryPlan::Snapshot(request) => self.start_snapshot(request),
            RetryPlan::Export { source, action } => self.begin_export(source, action),
            RetryPlan::Recording(request) => self.begin_recording(request),
        }
    }

    fn reset(&mut self) -> Result<Vec<Effect>, CoordinatorError> {
        if !matches!(self.state, WorkflowState::Error(_)) {
            return Err(self.invalid_command("reset"));
        }
        self.state = WorkflowState::Idle;
        Ok(Vec::new())
    }

    fn inventory_ready(
        &mut self,
        operation: OperationId,
        inventory: InventorySnapshot,
    ) -> EventOutcome {
        if self.inventory_operation != Some(operation) {
            return EventOutcome::stale();
        }
        self.inventory_operation = None;
        self.inventory = inventory;
        EventOutcome::handled(Vec::new())
    }

    fn inventory_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> EventOutcome {
        if self.inventory_operation != Some(operation) {
            return EventOutcome::stale();
        }
        self.inventory_operation = None;
        EventOutcome::handled(vec![Effect::Ui(UiEffect::ShowError(failure))])
    }

    fn snapshot_ready(
        &mut self,
        operation: OperationId,
        asset: crate::CaptureAssetId,
        bounds: PhysicalRect,
    ) -> EventOutcome {
        let WorkflowState::Snapshotting {
            operation: active,
            request,
        } = &self.state
        else {
            return EventOutcome::stale();
        };
        if *active != operation {
            return EventOutcome::stale();
        }

        if matches!(request, SnapshotRequest::VirtualDesktop) {
            let selection = self
                .last_region
                .filter(|region| rect_contains(bounds, *region))
                .unwrap_or_else(|| centered_selection(bounds));
            self.state = WorkflowState::Selecting {
                asset,
                bounds,
                selection,
            };
            EventOutcome::handled(Vec::new())
        } else {
            let source = StillSource { asset, crop: None };
            self.state = WorkflowState::QuickComplete(source);
            EventOutcome::handled(vec![Effect::Ui(UiEffect::CaptureCompleted(source))])
        }
    }

    fn snapshot_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> EventOutcome {
        let WorkflowState::Snapshotting {
            operation: active,
            request,
        } = &self.state
        else {
            return EventOutcome::stale();
        };
        if *active != operation {
            return EventOutcome::stale();
        }
        let retry = RetryPlan::Snapshot(request.clone());
        self.enter_error(failure, Some(retry))
    }

    fn export_ready(
        &mut self,
        operation: OperationId,
        artifact: crate::ExportArtifactId,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Exporting(exporting) = &mut self.state else {
            return Ok(EventOutcome::stale());
        };
        if exporting.operation != operation {
            return Ok(EventOutcome::stale());
        }
        if exporting.phase != ExportPhase::Rendering {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Exporting,
                event: "export_ready",
            });
        }
        exporting.phase = ExportPhase::Delivering(artifact);
        let effect = match &exporting.action {
            ExportAction::Copy => Effect::WriteClipboard {
                operation,
                artifact,
            },
            ExportAction::Save(request) => Effect::SaveArtifact {
                operation,
                artifact,
                request: request.clone(),
            },
        };
        Ok(EventOutcome::handled(vec![effect]))
    }

    fn clipboard_written(
        &mut self,
        operation: OperationId,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Exporting(exporting) = &self.state else {
            return Ok(EventOutcome::stale());
        };
        if exporting.operation != operation {
            return Ok(EventOutcome::stale());
        }
        if !matches!(
            (&exporting.action, exporting.phase),
            (ExportAction::Copy, ExportPhase::Delivering(_))
        ) {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Exporting,
                event: "clipboard_written",
            });
        }
        self.state = WorkflowState::Idle;
        Ok(EventOutcome::handled(Vec::new()))
    }

    fn file_saved(
        &mut self,
        operation: OperationId,
        path: PathBuf,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Exporting(exporting) = &self.state else {
            return Ok(EventOutcome::stale());
        };
        if exporting.operation != operation {
            return Ok(EventOutcome::stale());
        }
        if !matches!(
            (&exporting.action, exporting.phase),
            (ExportAction::Save(_), ExportPhase::Delivering(_))
        ) {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Exporting,
                event: "file_saved",
            });
        }
        self.last_saved_path = Some(path.clone());
        self.state = WorkflowState::Idle;
        Ok(EventOutcome::handled(vec![Effect::Ui(UiEffect::Saved(
            path,
        ))]))
    }

    fn export_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Exporting(exporting) = &self.state else {
            return Ok(EventOutcome::stale());
        };
        if exporting.operation != operation {
            return Ok(EventOutcome::stale());
        }
        if exporting.phase != ExportPhase::Rendering {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Exporting,
                event: "export_failed",
            });
        }
        let retry = RetryPlan::Export {
            source: exporting.source,
            action: exporting.action.clone(),
        };
        Ok(self.enter_error(failure, Some(retry)))
    }

    fn clipboard_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> Result<EventOutcome, CoordinatorError> {
        self.delivery_failed(operation, failure, ExportDeliveryKind::Clipboard)
    }

    fn save_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> Result<EventOutcome, CoordinatorError> {
        self.delivery_failed(operation, failure, ExportDeliveryKind::Save)
    }

    fn delivery_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
        kind: ExportDeliveryKind,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Exporting(exporting) = &self.state else {
            return Ok(EventOutcome::stale());
        };
        if exporting.operation != operation {
            return Ok(EventOutcome::stale());
        }
        let valid = matches!(
            (&exporting.action, exporting.phase, kind),
            (
                ExportAction::Copy,
                ExportPhase::Delivering(_),
                ExportDeliveryKind::Clipboard
            ) | (
                ExportAction::Save(_),
                ExportPhase::Delivering(_),
                ExportDeliveryKind::Save
            )
        );
        if !valid {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Exporting,
                event: kind.failure_event_name(),
            });
        }
        let retry = RetryPlan::Export {
            source: exporting.source,
            action: exporting.action.clone(),
        };
        Ok(self.enter_error(failure, Some(retry)))
    }

    fn recording_prepared(
        &mut self,
        operation: OperationId,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return Ok(EventOutcome::stale());
        };
        if workflow.operation != operation {
            return Ok(EventOutcome::stale());
        }
        if !workflow.preparing {
            return Err(CoordinatorError::InvalidEvent {
                state: WorkflowStateKind::Recording,
                event: "recording_prepared",
            });
        }
        workflow.preparing = false;
        let mode = workflow.request.start_mode;
        workflow.machine.apply(RecordingAction::Start(mode))?;
        let effect = match mode {
            StartMode::Instant => Effect::StartRecording { operation },
            StartMode::Countdown(duration) => Effect::StartCountdown {
                operation,
                duration,
            },
        };
        Ok(EventOutcome::handled(vec![effect]))
    }

    fn countdown_elapsed(
        &mut self,
        operation: OperationId,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return Ok(EventOutcome::stale());
        };
        if workflow.operation != operation {
            return Ok(EventOutcome::stale());
        }
        workflow.machine.apply(RecordingAction::CountdownElapsed)?;
        Ok(EventOutcome::handled(vec![Effect::StartRecording {
            operation,
        }]))
    }

    fn recording_finalized(
        &mut self,
        operation: OperationId,
        output: RecordingOutputId,
    ) -> Result<EventOutcome, CoordinatorError> {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return Ok(EventOutcome::stale());
        };
        if workflow.operation != operation {
            return Ok(EventOutcome::stale());
        }
        workflow.machine.apply(RecordingAction::Finalize)?;
        self.last_recording_output = Some(output);
        self.state = WorkflowState::Idle;
        Ok(EventOutcome::handled(vec![Effect::Ui(
            UiEffect::RecordingCompleted(output),
        )]))
    }

    fn recording_failed(
        &mut self,
        operation: OperationId,
        failure: WorkflowFailure,
    ) -> EventOutcome {
        let WorkflowState::Recording(workflow) = &mut self.state else {
            return EventOutcome::stale();
        };
        if workflow.operation != operation {
            return EventOutcome::stale();
        }
        let retry = RetryPlan::Recording(workflow.request.clone());
        let domain_failure =
            RecordingFailure::new(RecordingFailureCode::Unknown, failure.message.clone());
        let _transition = workflow
            .machine
            .apply(RecordingAction::Fail(domain_failure));
        self.enter_error(failure, Some(retry))
    }

    fn enter_error(&mut self, failure: WorkflowFailure, retry: Option<RetryPlan>) -> EventOutcome {
        self.state = WorkflowState::Error(ErrorState {
            failure: failure.clone(),
            retry,
        });
        EventOutcome::handled(vec![Effect::Ui(UiEffect::ShowError(failure))])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExportDeliveryKind {
    Clipboard,
    Save,
}

impl ExportDeliveryKind {
    const fn failure_event_name(self) -> &'static str {
        match self {
            Self::Clipboard => "clipboard_failed",
            Self::Save => "save_failed",
        }
    }
}

fn action_name(action: &RecordingAction) -> &'static str {
    match action {
        RecordingAction::Pause => "pause_recording",
        RecordingAction::Resume => "resume_recording",
        RecordingAction::Stop => "stop_recording",
        RecordingAction::Start(_) => "start_recording",
        RecordingAction::CountdownElapsed => "countdown_elapsed",
        RecordingAction::Finalize => "finalize_recording",
        RecordingAction::Cancel => "cancel_recording",
        RecordingAction::Fail(_) => "fail_recording",
        RecordingAction::Reset => "reset_recording",
    }
}

fn rect_contains(bounds: PhysicalRect, candidate: PhysicalRect) -> bool {
    let bounds_right = i64::from(bounds.x()) + i64::from(bounds.size().width());
    let bounds_bottom = i64::from(bounds.y()) + i64::from(bounds.size().height());
    let candidate_right = i64::from(candidate.x()) + i64::from(candidate.size().width());
    let candidate_bottom = i64::from(candidate.y()) + i64::from(candidate.size().height());
    candidate.x() >= bounds.x()
        && candidate.y() >= bounds.y()
        && candidate_right <= bounds_right
        && candidate_bottom <= bounds_bottom
}

fn centered_selection(bounds: PhysicalRect) -> PhysicalRect {
    let width = three_fifths(bounds.size().width()).max(1);
    let height = three_fifths(bounds.size().height()).max(1);
    let x_offset = i64::from((bounds.size().width() - width) / 2);
    let y_offset = i64::from((bounds.size().height() - height) / 2);
    let x = i64::from(bounds.x()) + x_offset;
    let y = i64::from(bounds.y()) + y_offset;
    let x = i32::try_from(x).unwrap_or(bounds.x());
    let y = i32::try_from(y).unwrap_or(bounds.y());
    PhysicalRect::new(x, y, width, height).unwrap_or(bounds)
}

fn three_fifths(value: u32) -> u32 {
    u32::try_from(u64::from(value) * 3 / 5).unwrap_or(value)
}
