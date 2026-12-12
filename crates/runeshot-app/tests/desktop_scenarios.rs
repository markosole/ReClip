use std::path::PathBuf;

use runeshot_app::{
    CaptureAssetId, DesktopAssetService, DesktopCaptureService, DesktopCommand, DesktopEffect,
    DesktopEffectDisposition, DesktopEvent, DesktopGeometryError, DesktopOrchestrator,
    DesktopOutputService, DesktopServiceError, DesktopState, DesktopStateKind, DesktopUiEffect,
    EditorAssetId, FrozenDesktop, FrozenDisplay, FrozenWindow, OperationId, OutputAction,
    ResolvedSelection, SaveRequest, ScreenshotTrigger, SelectionChoice, SelectionMode,
    execute_desktop_effect,
};
use runeshot_capture::{DisplayId, PhysicalRect, WindowId};

fn rect(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect {
    PhysicalRect::new(x, y, width, height).unwrap()
}

fn frozen_desktop() -> FrozenDesktop {
    FrozenDesktop::new(
        vec![
            FrozenDisplay {
                display: DisplayId::new(1),
                bounds: rect(-1_920, 0, 1_920, 1_080),
                asset: CaptureAssetId::new(11),
            },
            FrozenDisplay {
                display: DisplayId::new(2),
                bounds: rect(0, 0, 2_560, 1_440),
                asset: CaptureAssetId::new(12),
            },
        ],
        vec![FrozenWindow {
            window: WindowId::new(20),
            bounds: rect(-200, 100, 600, 400),
        }],
    )
    .unwrap()
}

fn freeze_operation(effects: &[DesktopEffect]) -> OperationId {
    let [DesktopEffect::FreezeAllDisplays { operation }] = effects else {
        panic!("expected one freeze effect");
    };
    *operation
}

fn build_operation(effects: &[DesktopEffect]) -> OperationId {
    let [DesktopEffect::BuildEditorAsset { operation, .. }] = effects else {
        panic!("expected one build effect");
    };
    *operation
}

fn copy_operation(effects: &[DesktopEffect]) -> OperationId {
    let [DesktopEffect::CopyEditorAsset { operation, .. }] = effects else {
        panic!("expected one copy effect");
    };
    *operation
}

fn save_operation(effects: &[DesktopEffect]) -> OperationId {
    let [DesktopEffect::SaveEditorAsset { operation, .. }] = effects else {
        panic!("expected one save effect");
    };
    *operation
}

fn start_selection(orchestrator: &mut DesktopOrchestrator, mode: SelectionMode) -> OperationId {
    let operation = freeze_operation(
        &orchestrator
            .dispatch(DesktopCommand::BeginScreenshot {
                trigger: ScreenshotTrigger::Hotkey,
                mode,
            })
            .unwrap(),
    );
    orchestrator
        .handle(DesktopEvent::DesktopFrozen {
            operation,
            desktop: frozen_desktop(),
        })
        .unwrap();
    operation
}

#[test]
fn cross_monitor_negative_region_builds_from_every_frozen_display() {
    let mut orchestrator = DesktopOrchestrator::new();
    start_selection(&mut orchestrator, SelectionMode::Region);
    let selection = rect(-300, 50, 800, 500);
    orchestrator
        .dispatch(DesktopCommand::UpdateSelection(SelectionChoice::Region(
            selection,
        )))
        .unwrap();
    let effects = orchestrator
        .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Copy))
        .unwrap();

    let [
        DesktopEffect::BuildEditorAsset {
            operation,
            displays,
            selection: resolved,
        },
    ] = effects.as_slice()
    else {
        panic!("expected build effect");
    };
    assert_eq!(displays.len(), 2);
    assert_eq!(resolved.bounds, selection);
    assert_eq!(
        resolved.choice,
        SelectionChoice::Region(rect(-300, 50, 800, 500))
    );

    let asset = EditorAssetId::new(30);
    let outcome = orchestrator
        .handle(DesktopEvent::EditorAssetReady {
            operation: *operation,
            asset,
        })
        .unwrap();
    assert_eq!(
        outcome.effects[0],
        DesktopEffect::ReleaseFrozenAssets(vec![CaptureAssetId::new(11), CaptureAssetId::new(12),])
    );
    let copy = copy_operation(&outcome.effects[1..]);
    let outcome = orchestrator
        .handle(DesktopEvent::Copied { operation: copy })
        .unwrap();
    assert_eq!(
        outcome.effects,
        vec![
            DesktopEffect::Ui(DesktopUiEffect::Copied(asset)),
            DesktopEffect::ReleaseEditorAsset(asset),
        ]
    );
    assert_eq!(orchestrator.state().kind(), DesktopStateKind::Idle);
}

#[test]
fn display_and_window_modes_resolve_inventory_owned_bounds() {
    let mut display = DesktopOrchestrator::new();
    start_selection(&mut display, SelectionMode::Display);
    display
        .dispatch(DesktopCommand::UpdateSelection(SelectionChoice::Display(
            DisplayId::new(2),
        )))
        .unwrap();
    let effects = display
        .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
        .unwrap();
    let [DesktopEffect::BuildEditorAsset { selection, .. }] = effects.as_slice() else {
        panic!("expected build effect");
    };
    assert_eq!(selection.bounds, rect(0, 0, 2_560, 1_440));

    let mut window = DesktopOrchestrator::new();
    start_selection(&mut window, SelectionMode::Window);
    let effects = window
        .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
        .unwrap();
    let [DesktopEffect::BuildEditorAsset { selection, .. }] = effects.as_slice() else {
        panic!("expected build effect");
    };
    assert_eq!(selection.bounds, rect(-200, 100, 600, 400));
}

#[test]
fn edit_copy_save_handoff_keeps_asset_until_editor_closes() {
    let mut orchestrator = DesktopOrchestrator::new();
    start_selection(&mut orchestrator, SelectionMode::Region);
    let build = build_operation(
        &orchestrator
            .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
            .unwrap(),
    );
    let asset = EditorAssetId::new(40);
    let outcome = orchestrator
        .handle(DesktopEvent::EditorAssetReady {
            operation: build,
            asset,
        })
        .unwrap();
    assert_eq!(
        outcome.effects.last(),
        Some(&DesktopEffect::Ui(DesktopUiEffect::ShowEditor(asset)))
    );

    let copy = copy_operation(&orchestrator.dispatch(DesktopCommand::Copy).unwrap());
    orchestrator
        .handle(DesktopEvent::Copied { operation: copy })
        .unwrap();
    assert!(matches!(orchestrator.state(), DesktopState::Editing { asset: id } if *id == asset));

    let save = save_operation(
        &orchestrator
            .dispatch(DesktopCommand::Save(SaveRequest::new("capture.png")))
            .unwrap(),
    );
    let path = PathBuf::from("captures/capture.png");
    let outcome = orchestrator
        .handle(DesktopEvent::Saved {
            operation: save,
            path: path.clone(),
        })
        .unwrap();
    assert_eq!(
        outcome.effects,
        vec![DesktopEffect::Ui(DesktopUiEffect::Saved { asset, path })]
    );
    assert!(matches!(orchestrator.state(), DesktopState::Editing { .. }));

    assert_eq!(
        orchestrator.dispatch(DesktopCommand::CloseEditor).unwrap()[0],
        DesktopEffect::ReleaseEditorAsset(asset)
    );
}

#[test]
fn new_capture_replaces_an_open_editor_asset() {
    let mut orchestrator = DesktopOrchestrator::new();
    start_selection(&mut orchestrator, SelectionMode::Region);
    let build = build_operation(
        &orchestrator
            .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
            .unwrap(),
    );
    let asset = EditorAssetId::new(41);
    orchestrator
        .handle(DesktopEvent::EditorAssetReady {
            operation: build,
            asset,
        })
        .unwrap();

    let effects = orchestrator
        .dispatch(DesktopCommand::BeginScreenshot {
            trigger: ScreenshotTrigger::NewScreenshot,
            mode: SelectionMode::Window,
        })
        .unwrap();
    let [
        DesktopEffect::ReleaseEditorAsset(released),
        DesktopEffect::FreezeAllDisplays { .. },
    ] = effects.as_slice()
    else {
        panic!("expected editor release before the replacement freeze");
    };
    assert_eq!(*released, asset);
    assert_eq!(orchestrator.state().kind(), DesktopStateKind::Freezing);
}

#[test]
fn cancellation_releases_assets_at_each_owned_phase() {
    let mut freezing = DesktopOrchestrator::new();
    let operation = freeze_operation(
        &freezing
            .dispatch(DesktopCommand::BeginScreenshot {
                trigger: ScreenshotTrigger::Tray,
                mode: SelectionMode::Region,
            })
            .unwrap(),
    );
    assert_eq!(
        freezing.dispatch(DesktopCommand::Cancel).unwrap()[0],
        DesktopEffect::CancelFreeze { operation }
    );

    let mut selecting = DesktopOrchestrator::new();
    start_selection(&mut selecting, SelectionMode::Region);
    assert_eq!(
        selecting.dispatch(DesktopCommand::Cancel).unwrap()[0],
        DesktopEffect::ReleaseFrozenAssets(vec![CaptureAssetId::new(11), CaptureAssetId::new(12),])
    );

    let mut building = DesktopOrchestrator::new();
    start_selection(&mut building, SelectionMode::Region);
    let operation = build_operation(
        &building
            .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
            .unwrap(),
    );
    let effects = building.dispatch(DesktopCommand::Cancel).unwrap();
    assert_eq!(effects[0], DesktopEffect::CancelAssetBuild { operation });
    assert!(matches!(effects[1], DesktopEffect::ReleaseFrozenAssets(_)));
    assert_eq!(building.state().kind(), DesktopStateKind::Idle);
}

#[test]
fn stale_results_cannot_replace_active_work_and_are_released() {
    let mut orchestrator = DesktopOrchestrator::new();
    let first = freeze_operation(
        &orchestrator
            .dispatch(DesktopCommand::BeginScreenshot {
                trigger: ScreenshotTrigger::Hotkey,
                mode: SelectionMode::Region,
            })
            .unwrap(),
    );
    orchestrator.dispatch(DesktopCommand::Cancel).unwrap();
    let second = freeze_operation(
        &orchestrator
            .dispatch(DesktopCommand::BeginScreenshot {
                trigger: ScreenshotTrigger::NewScreenshot,
                mode: SelectionMode::Display,
            })
            .unwrap(),
    );
    let stale = orchestrator
        .handle(DesktopEvent::DesktopFrozen {
            operation: first,
            desktop: frozen_desktop(),
        })
        .unwrap();
    assert!(stale.ignored_stale);
    assert!(matches!(
        stale.effects.as_slice(),
        [DesktopEffect::ReleaseFrozenAssets(assets)] if assets.len() == 2
    ));
    assert!(matches!(
        orchestrator.state(),
        DesktopState::Freezing { operation, .. } if *operation == second
    ));

    orchestrator
        .handle(DesktopEvent::DesktopFrozen {
            operation: second,
            desktop: frozen_desktop(),
        })
        .unwrap();
    let build = build_operation(
        &orchestrator
            .dispatch(DesktopCommand::ConfirmSelection(OutputAction::Edit))
            .unwrap(),
    );
    assert_ne!(build, second);
    let stale_asset = EditorAssetId::new(99);
    let stale = orchestrator
        .handle(DesktopEvent::EditorAssetReady {
            operation: second,
            asset: stale_asset,
        })
        .unwrap();
    assert!(stale.ignored_stale);
    assert_eq!(
        stale.effects,
        vec![DesktopEffect::ReleaseEditorAsset(stale_asset)]
    );
}

#[test]
fn frozen_desktop_rejects_ambiguous_inventory_and_keeps_only_visible_window_pixels() {
    assert_eq!(
        FrozenDesktop::new(Vec::new(), Vec::new()),
        Err(DesktopGeometryError::NoDisplays)
    );
    let display = FrozenDisplay {
        display: DisplayId::new(1),
        bounds: rect(0, 0, 100, 100),
        asset: CaptureAssetId::new(1),
    };
    assert!(matches!(
        FrozenDesktop::new(vec![display, display], Vec::new()),
        Err(DesktopGeometryError::DuplicateDisplay(_))
    ));
    let second = FrozenDisplay {
        display: DisplayId::new(2),
        bounds: rect(200, 0, 100, 100),
        asset: CaptureAssetId::new(2),
    };
    let desktop = FrozenDesktop::new(
        vec![display, second],
        vec![
            FrozenWindow {
                window: WindowId::new(1),
                bounds: rect(-10, 0, 20, 20),
            },
            FrozenWindow {
                window: WindowId::new(2),
                bounds: rect(120, 10, 20, 20),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        desktop.windows(),
        &[FrozenWindow {
            window: WindowId::new(1),
            bounds: rect(0, 0, 10, 20),
        }]
    );
}

#[derive(Default)]
struct MockServices {
    calls: Vec<String>,
}

impl DesktopCaptureService for MockServices {
    fn freeze_all_displays(&mut self, operation: OperationId) -> Result<(), DesktopServiceError> {
        self.calls.push(format!("freeze:{}", operation.get()));
        Ok(())
    }

    fn cancel_freeze(&mut self, operation: OperationId) -> Result<(), DesktopServiceError> {
        self.calls
            .push(format!("cancel-freeze:{}", operation.get()));
        Ok(())
    }

    fn release_frozen_assets(
        &mut self,
        assets: &[CaptureAssetId],
    ) -> Result<(), DesktopServiceError> {
        self.calls.push(format!("release-frozen:{}", assets.len()));
        Ok(())
    }
}

impl DesktopAssetService for MockServices {
    fn build_editor_asset(
        &mut self,
        operation: OperationId,
        displays: &[FrozenDisplay],
        _selection: ResolvedSelection,
    ) -> Result<(), DesktopServiceError> {
        self.calls
            .push(format!("build:{}:{}", operation.get(), displays.len()));
        Ok(())
    }

    fn cancel_asset_build(&mut self, operation: OperationId) -> Result<(), DesktopServiceError> {
        self.calls.push(format!("cancel-build:{}", operation.get()));
        Ok(())
    }

    fn release_editor_asset(&mut self, asset: EditorAssetId) -> Result<(), DesktopServiceError> {
        self.calls.push(format!("release-editor:{}", asset.get()));
        Ok(())
    }
}

impl DesktopOutputService for MockServices {
    fn copy_editor_asset(
        &mut self,
        operation: OperationId,
        asset: EditorAssetId,
    ) -> Result<(), DesktopServiceError> {
        self.calls
            .push(format!("copy:{}:{}", operation.get(), asset.get()));
        Ok(())
    }

    fn save_editor_asset(
        &mut self,
        operation: OperationId,
        asset: EditorAssetId,
        _request: &SaveRequest,
    ) -> Result<(), DesktopServiceError> {
        self.calls
            .push(format!("save:{}:{}", operation.get(), asset.get()));
        Ok(())
    }

    fn cancel_output(&mut self, operation: OperationId) -> Result<(), DesktopServiceError> {
        self.calls
            .push(format!("cancel-output:{}", operation.get()));
        Ok(())
    }
}

#[test]
fn service_effects_execute_without_coupling_ui_to_runtime() {
    let mut services = MockServices::default();
    let mut orchestrator = DesktopOrchestrator::new();
    let effect = orchestrator
        .dispatch(DesktopCommand::BeginScreenshot {
            trigger: ScreenshotTrigger::Tray,
            mode: SelectionMode::Region,
        })
        .unwrap()
        .remove(0);
    assert_eq!(
        execute_desktop_effect(&mut services, &effect).unwrap(),
        DesktopEffectDisposition::Service
    );
    assert_eq!(services.calls, vec!["freeze:1"]);

    assert_eq!(
        execute_desktop_effect(
            &mut services,
            &DesktopEffect::Ui(DesktopUiEffect::DismissCapture),
        )
        .unwrap(),
        DesktopEffectDisposition::Ui
    );
    assert_eq!(services.calls, vec!["freeze:1"]);
}
