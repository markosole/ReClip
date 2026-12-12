use std::path::PathBuf;

use runeshot_app::{
    CaptureAssetId, CapturePort, ClipboardPort, ClockPort, Command, Coordinator, CoordinatorError,
    Effect, EffectDisposition, ExportArtifactId, ExportPhase, ExportPort, InventoryPort,
    InventorySnapshot, OperationId, PortError, RecordingOutputId, RecordingRequest, SavePort,
    SaveRequest, SnapshotRequest, UiEffect, WorkflowEvent, WorkflowFailure, WorkflowFailureKind,
    WorkflowState, WorkflowStateKind, execute_effect,
};
use runeshot_capture::{CaptureTarget, DisplayId, PhysicalRect, WindowId};
use runeshot_domain::{CountdownDuration, RecordingStateKind, StartMode};

fn rect(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect {
    PhysicalRect::new(x, y, width, height).expect("test rectangles are non-empty")
}

fn capture_operation(effects: &[Effect]) -> OperationId {
    let [Effect::CaptureSnapshot { operation, .. }] = effects else {
        panic!("expected one capture effect, got {effects:?}");
    };
    *operation
}

fn export_operation(effects: &[Effect]) -> OperationId {
    let [Effect::RenderExport { operation, .. }] = effects else {
        panic!("expected one export effect, got {effects:?}");
    };
    *operation
}

fn recording_operation(effects: &[Effect]) -> OperationId {
    let [Effect::PrepareRecording { operation, .. }] = effects else {
        panic!("expected one prepare effect, got {effects:?}");
    };
    *operation
}

fn capture_region(coordinator: &mut Coordinator, bounds: PhysicalRect) -> OperationId {
    let effects = coordinator
        .dispatch(Command::NewRegionCapture)
        .expect("idle accepts capture");
    let operation = capture_operation(&effects);
    coordinator
        .handle(WorkflowEvent::SnapshotReady {
            operation,
            asset: CaptureAssetId::new(10),
            bounds,
        })
        .expect("active snapshot completes");
    operation
}

fn capture_window(coordinator: &mut Coordinator) {
    let effects = coordinator
        .dispatch(Command::NewWindowCapture(WindowId::new(7)))
        .expect("idle accepts window capture");
    let operation = capture_operation(&effects);
    coordinator
        .handle(WorkflowEvent::SnapshotReady {
            operation,
            asset: CaptureAssetId::new(11),
            bounds: rect(0, 0, 800, 600),
        })
        .expect("active window snapshot completes");
}

#[test]
fn successful_region_capture_quick_copy_flow() {
    let mut coordinator = Coordinator::new();
    capture_region(&mut coordinator, rect(-200, -100, 1200, 800));
    let moved = rect(50, 60, 420, 240);

    assert_eq!(
        coordinator
            .dispatch(Command::UpdateSelection(moved))
            .expect("selection is inside bounds"),
        Vec::new()
    );
    let effects = coordinator
        .dispatch(Command::ConfirmSelection)
        .expect("selection can be confirmed");
    assert!(matches!(
        effects.as_slice(),
        [Effect::Ui(UiEffect::CaptureCompleted(source))] if source.crop == Some(moved)
    ));
    assert_eq!(coordinator.last_region(), Some(moved));

    let effects = coordinator
        .dispatch(Command::Copy)
        .expect("quick completion can copy");
    let operation = export_operation(&effects);
    let outcome = coordinator
        .handle(WorkflowEvent::ExportReady {
            operation,
            artifact: ExportArtifactId::new(12),
        })
        .expect("render completes");
    assert_eq!(
        outcome.effects,
        vec![Effect::WriteClipboard {
            operation,
            artifact: ExportArtifactId::new(12),
        }]
    );
    coordinator
        .handle(WorkflowEvent::ClipboardWritten { operation })
        .expect("clipboard delivery completes");
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);
}

#[test]
fn successful_edit_then_save_flow() {
    let mut coordinator = Coordinator::new();
    capture_window(&mut coordinator);
    let source = match coordinator.state() {
        WorkflowState::QuickComplete(source) => *source,
        other => panic!("expected quick completion, got {other:?}"),
    };

    let effects = coordinator
        .dispatch(Command::OpenEditor)
        .expect("captured image opens in editor");
    assert_eq!(effects, vec![Effect::Ui(UiEffect::ShowEditor(source))]);
    assert_eq!(coordinator.state(), &WorkflowState::Editing(source));

    let save = SaveRequest::new("capture.png");
    let effects = coordinator
        .dispatch(Command::Save(save.clone()))
        .expect("edited image can be saved");
    let operation = export_operation(&effects);
    coordinator
        .handle(WorkflowEvent::ExportReady {
            operation,
            artifact: ExportArtifactId::new(20),
        })
        .expect("editor render completes");
    let path = PathBuf::from("C:/captures/capture.png");
    let outcome = coordinator
        .handle(WorkflowEvent::FileSaved {
            operation,
            path: path.clone(),
        })
        .expect("save completes");
    assert_eq!(
        outcome.effects,
        vec![Effect::Ui(UiEffect::Saved(path.clone()))]
    );
    assert_eq!(coordinator.last_saved_path(), Some(&path));
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);
}

#[test]
fn confirmed_region_is_reused_but_cancelled_reposition_is_not() {
    let mut coordinator = Coordinator::new();
    let bounds = rect(0, 0, 1920, 1080);
    let confirmed = rect(100, 120, 640, 360);
    capture_region(&mut coordinator, bounds);
    coordinator
        .dispatch(Command::UpdateSelection(confirmed))
        .expect("selection moves");
    coordinator
        .dispatch(Command::ConfirmSelection)
        .expect("selection confirms");
    coordinator
        .dispatch(Command::Cancel)
        .expect("quick completion cancels");

    capture_region(&mut coordinator, bounds);
    let WorkflowState::Selecting { selection, .. } = coordinator.state() else {
        panic!("expected selection state");
    };
    assert_eq!(*selection, confirmed);
    coordinator
        .dispatch(Command::UpdateSelection(rect(300, 300, 500, 300)))
        .expect("temporary reposition is valid");
    coordinator
        .dispatch(Command::Cancel)
        .expect("selection cancels");
    assert_eq!(coordinator.last_region(), Some(confirmed));
}

#[test]
fn stale_async_completion_cannot_replace_new_operation() {
    let mut coordinator = Coordinator::new();
    let first = capture_operation(
        &coordinator
            .dispatch(Command::NewRegionCapture)
            .expect("first capture starts"),
    );
    coordinator
        .dispatch(Command::Cancel)
        .expect("first capture cancels");
    let second = capture_operation(
        &coordinator
            .dispatch(Command::NewDisplayCapture(DisplayId::new(2)))
            .expect("second capture starts"),
    );

    let outcome = coordinator
        .handle(WorkflowEvent::SnapshotReady {
            operation: first,
            asset: CaptureAssetId::new(99),
            bounds: rect(0, 0, 100, 100),
        })
        .expect("stale events are benign");
    assert!(outcome.ignored_stale);
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Snapshotting { operation, .. } if *operation == second
    ));
}

#[test]
fn capture_and_export_failures_are_recoverable() {
    let mut coordinator = Coordinator::new();
    let effects = coordinator
        .dispatch(Command::NewRegionCapture)
        .expect("capture starts");
    let failed_operation = capture_operation(&effects);
    coordinator
        .handle(WorkflowEvent::SnapshotFailed {
            operation: failed_operation,
            failure: WorkflowFailure::new(WorkflowFailureKind::Capture, "access denied"),
        })
        .expect("failure becomes recoverable error");
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Error);
    let retried_operation = capture_operation(
        &coordinator
            .dispatch(Command::Retry)
            .expect("capture retry starts"),
    );
    assert_ne!(failed_operation, retried_operation);
    coordinator
        .handle(WorkflowEvent::SnapshotReady {
            operation: retried_operation,
            asset: CaptureAssetId::new(30),
            bounds: rect(0, 0, 1000, 800),
        })
        .expect("retry succeeds");
    coordinator
        .dispatch(Command::ConfirmSelection)
        .expect("default selection confirms");
    let failed_export_operation =
        export_operation(&coordinator.dispatch(Command::Copy).expect("export starts"));
    coordinator
        .handle(WorkflowEvent::ExportFailed {
            operation: failed_export_operation,
            failure: WorkflowFailure::new(WorkflowFailureKind::Export, "renderer unavailable"),
        })
        .expect("export failure is recoverable");
    let retry_effects = coordinator
        .dispatch(Command::Retry)
        .expect("export retry starts");
    assert_ne!(failed_export_operation, export_operation(&retry_effects));
}

#[test]
fn cancellation_recovers_idle_without_losing_last_region() {
    let mut coordinator = Coordinator::new();
    let bounds = rect(0, 0, 1280, 720);
    let remembered = rect(20, 30, 400, 300);
    capture_region(&mut coordinator, bounds);
    coordinator
        .dispatch(Command::UpdateSelection(remembered))
        .expect("selection changes");
    coordinator
        .dispatch(Command::ConfirmSelection)
        .expect("selection confirms");
    coordinator
        .dispatch(Command::Cancel)
        .expect("preview cancels");

    let effects = coordinator
        .dispatch(Command::NewRegionCapture)
        .expect("capture starts");
    let operation = capture_operation(&effects);
    assert_eq!(
        coordinator
            .dispatch(Command::Cancel)
            .expect("capture cancels"),
        vec![Effect::CancelCapture { operation }]
    );
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);
    assert_eq!(coordinator.last_region(), Some(remembered));
}

#[test]
fn recording_is_instant_by_default_and_supports_pause_and_finalize() {
    let mut coordinator = Coordinator::new();
    let request = RecordingRequest::new(CaptureTarget::Display(DisplayId::new(1)));
    assert_eq!(request.start_mode, StartMode::Instant);
    let operation = recording_operation(
        &coordinator
            .dispatch(Command::StartRecording(request))
            .expect("recording prepares"),
    );
    let outcome = coordinator
        .handle(WorkflowEvent::RecordingPrepared { operation })
        .expect("prepared recording starts immediately");
    assert_eq!(outcome.effects, vec![Effect::StartRecording { operation }]);
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Recording(workflow)
            if workflow.machine.state().kind() == RecordingStateKind::Recording
    ));
    coordinator
        .dispatch(Command::PauseRecording)
        .expect("active recording pauses");
    coordinator
        .dispatch(Command::ResumeRecording)
        .expect("paused recording resumes");
    assert_eq!(
        coordinator
            .dispatch(Command::StopRecording)
            .expect("recording finalizes"),
        vec![Effect::FinalizeRecording { operation }]
    );
    let output = RecordingOutputId::new(40);
    coordinator
        .handle(WorkflowEvent::RecordingFinalized { operation, output })
        .expect("finalization completes");
    assert_eq!(coordinator.last_recording_output(), Some(output));
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);
}

#[test]
fn explicit_countdown_waits_and_can_be_cancelled() {
    let mut coordinator = Coordinator::new();
    let duration = CountdownDuration::new(3_000).expect("three seconds is valid");
    let request =
        RecordingRequest::new(CaptureTarget::Window(WindowId::new(5))).with_countdown(duration);
    let operation = recording_operation(
        &coordinator
            .dispatch(Command::StartRecording(request))
            .expect("countdown recording prepares"),
    );
    let outcome = coordinator
        .handle(WorkflowEvent::RecordingPrepared { operation })
        .expect("preparation starts countdown");
    assert_eq!(
        outcome.effects,
        vec![Effect::StartCountdown {
            operation,
            duration,
        }]
    );
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Recording(workflow)
            if workflow.machine.state().kind() == RecordingStateKind::Countdown
    ));
    assert_eq!(
        coordinator
            .dispatch(Command::Cancel)
            .expect("countdown recording cancels"),
        vec![
            Effect::CancelCountdown { operation },
            Effect::CancelRecording { operation },
        ]
    );
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);
}

#[test]
fn countdown_elapsed_starts_recording() {
    let mut coordinator = Coordinator::new();
    let duration = CountdownDuration::new(500).expect("duration is valid");
    let operation = recording_operation(
        &coordinator
            .dispatch(Command::StartRecording(
                RecordingRequest::new(CaptureTarget::Display(DisplayId::new(3)))
                    .with_countdown(duration),
            ))
            .expect("recording prepares"),
    );
    coordinator
        .handle(WorkflowEvent::RecordingPrepared { operation })
        .expect("countdown starts");
    let outcome = coordinator
        .handle(WorkflowEvent::CountdownElapsed { operation })
        .expect("elapsed countdown starts capture");
    assert_eq!(outcome.effects, vec![Effect::StartRecording { operation }]);
}

#[test]
fn invalid_transitions_leave_state_unchanged() {
    let mut coordinator = Coordinator::new();
    let error = coordinator
        .dispatch(Command::Copy)
        .expect_err("idle cannot export");
    assert!(matches!(
        error,
        CoordinatorError::InvalidCommand {
            state: WorkflowStateKind::Idle,
            ..
        }
    ));
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Idle);

    let operation = recording_operation(
        &coordinator
            .dispatch(Command::StartRecording(RecordingRequest::new(
                CaptureTarget::Display(DisplayId::new(1)),
            )))
            .expect("recording prepares"),
    );
    coordinator
        .handle(WorkflowEvent::RecordingPrepared { operation })
        .expect("recording starts");
    coordinator
        .dispatch(Command::PauseRecording)
        .expect("recording pauses");
    let error = coordinator
        .dispatch(Command::PauseRecording)
        .expect_err("paused recording cannot pause again");
    assert!(matches!(error, CoordinatorError::RecordingTransition(_)));
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Recording(workflow)
            if workflow.machine.state().kind() == RecordingStateKind::Paused
    ));
}

#[test]
fn inventory_refresh_is_independent_and_stale_safe() {
    let mut coordinator = Coordinator::new();
    let first_effects = coordinator
        .dispatch(Command::RefreshInventory)
        .expect("refresh starts");
    let [Effect::RefreshInventory { operation: first }] = first_effects.as_slice() else {
        panic!("expected refresh effect");
    };
    let first = *first;
    let second_effects = coordinator
        .dispatch(Command::RefreshInventory)
        .expect("new refresh supersedes old");
    let [Effect::RefreshInventory { operation: second }] = second_effects.as_slice() else {
        panic!("expected refresh effect");
    };
    let second = *second;
    let stale = coordinator
        .handle(WorkflowEvent::InventoryReady {
            operation: first,
            inventory: InventorySnapshot::default(),
        })
        .expect("old inventory is ignored");
    assert!(stale.ignored_stale);
    let inventory = InventorySnapshot {
        generation: 2,
        displays: vec![DisplayId::new(1)],
        windows: vec![WindowId::new(2)],
    };
    coordinator
        .handle(WorkflowEvent::InventoryReady {
            operation: second,
            inventory: inventory.clone(),
        })
        .expect("current inventory applies");
    assert_eq!(coordinator.inventory(), &inventory);
}

#[derive(Debug, Default)]
struct MockPorts {
    calls: Vec<String>,
}

impl InventoryPort for MockPorts {
    fn refresh_inventory(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("inventory:{}", operation.get()));
        Ok(())
    }
}

impl CapturePort for MockPorts {
    fn capture_snapshot(
        &mut self,
        operation: OperationId,
        _request: &SnapshotRequest,
    ) -> Result<(), PortError> {
        self.calls.push(format!("snapshot:{}", operation.get()));
        Ok(())
    }

    fn cancel_capture(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("cancel:{}", operation.get()));
        Ok(())
    }

    fn prepare_recording(
        &mut self,
        operation: OperationId,
        _request: &RecordingRequest,
    ) -> Result<(), PortError> {
        self.calls.push(format!("prepare:{}", operation.get()));
        Ok(())
    }

    fn start_recording(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("start:{}", operation.get()));
        Ok(())
    }

    fn pause_recording(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("pause:{}", operation.get()));
        Ok(())
    }

    fn resume_recording(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("resume:{}", operation.get()));
        Ok(())
    }

    fn finalize_recording(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls.push(format!("finish:{}", operation.get()));
        Ok(())
    }

    fn cancel_recording(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls
            .push(format!("cancel-recording:{}", operation.get()));
        Ok(())
    }
}

impl ExportPort for MockPorts {
    fn render_export(
        &mut self,
        operation: OperationId,
        _source: runeshot_app::StillSource,
    ) -> Result<(), PortError> {
        self.calls.push(format!("render:{}", operation.get()));
        Ok(())
    }

    fn cancel_export(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls
            .push(format!("cancel-export:{}", operation.get()));
        Ok(())
    }
}

impl ClipboardPort for MockPorts {
    fn write_clipboard(
        &mut self,
        operation: OperationId,
        _artifact: ExportArtifactId,
    ) -> Result<(), PortError> {
        self.calls.push(format!("clipboard:{}", operation.get()));
        Ok(())
    }
}

impl SavePort for MockPorts {
    fn save_artifact(
        &mut self,
        operation: OperationId,
        _artifact: ExportArtifactId,
        _request: &SaveRequest,
    ) -> Result<(), PortError> {
        self.calls.push(format!("save:{}", operation.get()));
        Ok(())
    }
}

impl ClockPort for MockPorts {
    fn start_countdown(
        &mut self,
        operation: OperationId,
        _duration: CountdownDuration,
    ) -> Result<(), PortError> {
        self.calls.push(format!("countdown:{}", operation.get()));
        Ok(())
    }

    fn cancel_countdown(&mut self, operation: OperationId) -> Result<(), PortError> {
        self.calls
            .push(format!("cancel-countdown:{}", operation.get()));
        Ok(())
    }
}

#[test]
fn effects_execute_through_deterministic_ports_while_ui_stays_local() {
    let mut ports = MockPorts::default();
    let mut coordinator = Coordinator::new();
    let effects = coordinator
        .dispatch(Command::NewDisplayCapture(DisplayId::new(8)))
        .expect("capture starts");
    let disposition = execute_effect(&mut ports, &effects[0]).expect("mock accepts effect");
    assert_eq!(disposition, EffectDisposition::Service);
    assert_eq!(ports.calls, vec!["snapshot:1"]);

    let disposition = execute_effect(
        &mut ports,
        &Effect::Ui(UiEffect::ShowError(WorkflowFailure::new(
            WorkflowFailureKind::Capture,
            "test",
        ))),
    )
    .expect("UI effects do not invoke services");
    assert_eq!(disposition, EffectDisposition::Ui);
    assert_eq!(ports.calls, vec!["snapshot:1"]);
}

#[test]
fn export_phase_identifies_async_boundary() {
    let mut coordinator = Coordinator::new();
    capture_window(&mut coordinator);
    let effects = coordinator.dispatch(Command::Copy).expect("copy starts");
    let operation = export_operation(&effects);
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Exporting(exporting) if exporting.phase == ExportPhase::Rendering
    ));
    coordinator
        .handle(WorkflowEvent::ExportReady {
            operation,
            artifact: ExportArtifactId::new(50),
        })
        .expect("render completes");
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Exporting(exporting)
            if exporting.phase == ExportPhase::Delivering(ExportArtifactId::new(50))
    ));
}

#[test]
fn export_failures_validate_phase_and_delivery_kind_without_mutating_state() {
    let failure = || WorkflowFailure::new(WorkflowFailureKind::Export, "injected failure");
    let mut coordinator = Coordinator::new();
    capture_window(&mut coordinator);
    let operation = export_operation(&coordinator.dispatch(Command::Copy).expect("copy starts"));

    let rendering = coordinator.state().clone();
    let error = coordinator
        .handle(WorkflowEvent::ClipboardFailed {
            operation,
            failure: failure(),
        })
        .expect_err("clipboard cannot fail before delivery starts");
    assert!(matches!(
        error,
        CoordinatorError::InvalidEvent {
            event: "clipboard_failed",
            ..
        }
    ));
    assert_eq!(coordinator.state(), &rendering);

    coordinator
        .handle(WorkflowEvent::ExportReady {
            operation,
            artifact: ExportArtifactId::new(61),
        })
        .expect("render completes");
    let copy_delivery = coordinator.state().clone();
    let error = coordinator
        .handle(WorkflowEvent::ExportFailed {
            operation,
            failure: failure(),
        })
        .expect_err("renderer cannot fail after delivery starts");
    assert!(matches!(
        error,
        CoordinatorError::InvalidEvent {
            event: "export_failed",
            ..
        }
    ));
    assert_eq!(coordinator.state(), &copy_delivery);
    let error = coordinator
        .handle(WorkflowEvent::SaveFailed {
            operation,
            failure: failure(),
        })
        .expect_err("save failures do not belong to copy delivery");
    assert!(matches!(
        error,
        CoordinatorError::InvalidEvent {
            event: "save_failed",
            ..
        }
    ));
    assert_eq!(coordinator.state(), &copy_delivery);
    coordinator
        .handle(WorkflowEvent::ClipboardFailed {
            operation,
            failure: failure(),
        })
        .expect("matching clipboard failure is recoverable");
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Error);

    coordinator.dispatch(Command::Reset).expect("error resets");
    capture_window(&mut coordinator);
    let operation = export_operation(
        &coordinator
            .dispatch(Command::Save(SaveRequest::new("capture.png")))
            .expect("save starts"),
    );
    coordinator
        .handle(WorkflowEvent::ExportReady {
            operation,
            artifact: ExportArtifactId::new(62),
        })
        .expect("save render completes");
    let save_delivery = coordinator.state().clone();
    let error = coordinator
        .handle(WorkflowEvent::ClipboardFailed {
            operation,
            failure: failure(),
        })
        .expect_err("clipboard failures do not belong to save delivery");
    assert!(matches!(
        error,
        CoordinatorError::InvalidEvent {
            event: "clipboard_failed",
            ..
        }
    ));
    assert_eq!(coordinator.state(), &save_delivery);
    coordinator
        .handle(WorkflowEvent::SaveFailed {
            operation,
            failure: failure(),
        })
        .expect("matching save failure is recoverable");
    assert_eq!(coordinator.state().kind(), WorkflowStateKind::Error);
}

#[test]
fn default_selection_is_overflow_safe_for_maximal_valid_bounds() {
    let mut coordinator = Coordinator::new();
    let bounds = rect(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
    let effects = coordinator
        .dispatch(Command::NewRegionCapture)
        .expect("region capture starts");
    let operation = capture_operation(&effects);
    coordinator
        .handle(WorkflowEvent::SnapshotReady {
            operation,
            asset: CaptureAssetId::new(70),
            bounds,
        })
        .expect("maximal bounds produce a selection");

    let expected_size =
        u32::try_from(u64::from(u32::MAX) * 3 / 5).expect("three fifths of u32::MAX fits u32");
    let offset = i64::from((u32::MAX - expected_size) / 2);
    let expected_origin = i32::try_from(i64::from(i32::MIN) + offset)
        .expect("centered maximal rectangle origin fits i32");
    assert!(matches!(
        coordinator.state(),
        WorkflowState::Selecting { selection, .. }
            if *selection == rect(expected_origin, expected_origin, expected_size, expected_size)
    ));
}
