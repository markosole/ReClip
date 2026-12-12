//! Desktop screenshot use-case contract shared by a Windows host and Rune UI.

use std::collections::HashSet;
use std::path::PathBuf;

use runeshot_capture::{DisplayId, PhysicalRect, WindowId};
use thiserror::Error;

use crate::{CaptureAssetId, OperationId, SaveRequest};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EditorAssetId(u64);

impl EditorAssetId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ScreenshotTrigger {
    Hotkey,
    Tray,
    NewScreenshot,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SelectionMode {
    Region,
    Window,
    Display,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SelectionChoice {
    Region(PhysicalRect),
    Window(WindowId),
    Display(DisplayId),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ResolvedSelection {
    pub choice: SelectionChoice,
    pub bounds: PhysicalRect,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputAction {
    Edit,
    Copy,
    Save(SaveRequest),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FrozenDisplay {
    pub display: DisplayId,
    pub bounds: PhysicalRect,
    pub asset: CaptureAssetId,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FrozenWindow {
    pub window: WindowId,
    pub bounds: PhysicalRect,
}

/// An immutable, simultaneous desktop snapshot. Its constructor rejects ambiguous inventory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrozenDesktop {
    displays: Vec<FrozenDisplay>,
    windows: Vec<FrozenWindow>,
    bounds: PhysicalRect,
}

impl FrozenDesktop {
    pub fn new(
        displays: Vec<FrozenDisplay>,
        windows: Vec<FrozenWindow>,
    ) -> Result<Self, DesktopGeometryError> {
        let bounds = virtual_bounds(&displays)?;
        let mut display_ids = HashSet::with_capacity(displays.len());
        let mut assets = HashSet::with_capacity(displays.len());
        for display in &displays {
            if !display_ids.insert(display.display) {
                return Err(DesktopGeometryError::DuplicateDisplay(display.display));
            }
            if !assets.insert(display.asset) {
                return Err(DesktopGeometryError::DuplicateCaptureAsset(display.asset));
            }
        }
        let mut window_ids = HashSet::with_capacity(windows.len());
        for window in &windows {
            if !window_ids.insert(window.window) {
                return Err(DesktopGeometryError::DuplicateWindow(window.window));
            }
        }
        // Windows may be partly beyond the virtual desktop or wholly inside a gap between
        // monitors. Frozen display pixels can only represent the visible intersections, so clip
        // normal partially-visible windows and omit candidates with no captured pixels.
        let windows = windows
            .into_iter()
            .filter_map(|window| {
                visible_window_bounds(window.bounds, &displays)
                    .map(|bounds| FrozenWindow { bounds, ..window })
            })
            .collect();
        Ok(Self {
            displays,
            windows,
            bounds,
        })
    }

    pub fn displays(&self) -> &[FrozenDisplay] {
        &self.displays
    }

    pub fn windows(&self) -> &[FrozenWindow] {
        &self.windows
    }

    pub const fn bounds(&self) -> PhysicalRect {
        self.bounds
    }

    fn assets(&self) -> Vec<CaptureAssetId> {
        self.displays.iter().map(|display| display.asset).collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionSession {
    pub operation: OperationId,
    pub trigger: ScreenshotTrigger,
    pub mode: SelectionMode,
    pub desktop: FrozenDesktop,
    pub choice: Option<SelectionChoice>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopState {
    Idle,
    Freezing {
        operation: OperationId,
        trigger: ScreenshotTrigger,
        mode: SelectionMode,
    },
    Selecting(SelectionSession),
    Building {
        operation: OperationId,
        desktop: FrozenDesktop,
        selection: ResolvedSelection,
        action: OutputAction,
    },
    Editing {
        asset: EditorAssetId,
    },
    Delivering {
        operation: OperationId,
        asset: EditorAssetId,
        action: OutputAction,
        return_to_editor: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopCommand {
    BeginScreenshot {
        trigger: ScreenshotTrigger,
        mode: SelectionMode,
    },
    UpdateSelection(SelectionChoice),
    ConfirmSelection(OutputAction),
    Cancel,
    Copy,
    Save(SaveRequest),
    CloseEditor,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopEvent {
    DesktopFrozen {
        operation: OperationId,
        desktop: FrozenDesktop,
    },
    FreezeFailed {
        operation: OperationId,
        message: String,
    },
    EditorAssetReady {
        operation: OperationId,
        asset: EditorAssetId,
    },
    AssetBuildFailed {
        operation: OperationId,
        message: String,
    },
    Copied {
        operation: OperationId,
    },
    Saved {
        operation: OperationId,
        path: PathBuf,
    },
    OutputFailed {
        operation: OperationId,
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopUiEffect {
    ShowSelection(SelectionSession),
    ShowEditor(EditorAssetId),
    Copied(EditorAssetId),
    Saved { asset: EditorAssetId, path: PathBuf },
    ShowError(String),
    DismissCapture,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopEffect {
    FreezeAllDisplays {
        operation: OperationId,
    },
    CancelFreeze {
        operation: OperationId,
    },
    BuildEditorAsset {
        operation: OperationId,
        displays: Vec<FrozenDisplay>,
        selection: ResolvedSelection,
    },
    CancelAssetBuild {
        operation: OperationId,
    },
    CopyEditorAsset {
        operation: OperationId,
        asset: EditorAssetId,
    },
    SaveEditorAsset {
        operation: OperationId,
        asset: EditorAssetId,
        request: SaveRequest,
    },
    CancelOutput {
        operation: OperationId,
    },
    ReleaseFrozenAssets(Vec<CaptureAssetId>),
    ReleaseEditorAsset(EditorAssetId),
    Ui(DesktopUiEffect),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DesktopOutcome {
    pub effects: Vec<DesktopEffect>,
    pub ignored_stale: bool,
}

impl DesktopOutcome {
    fn handled(effects: Vec<DesktopEffect>) -> Self {
        Self {
            effects,
            ignored_stale: false,
        }
    }

    fn stale(effects: Vec<DesktopEffect>) -> Self {
        Self {
            effects,
            ignored_stale: true,
        }
    }
}

#[derive(Debug)]
pub struct DesktopOrchestrator {
    state: DesktopState,
    next_operation: u64,
}

impl Default for DesktopOrchestrator {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopOrchestrator {
    pub const fn new() -> Self {
        Self {
            state: DesktopState::Idle,
            next_operation: 1,
        }
    }

    pub const fn state(&self) -> &DesktopState {
        &self.state
    }

    pub fn dispatch(
        &mut self,
        command: DesktopCommand,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        match command {
            DesktopCommand::BeginScreenshot { trigger, mode } => {
                self.begin_screenshot(trigger, mode)
            }
            DesktopCommand::UpdateSelection(choice) => self.update_selection(choice),
            DesktopCommand::ConfirmSelection(action) => self.confirm_selection(action),
            DesktopCommand::Cancel => self.cancel(),
            DesktopCommand::Copy => self.deliver_from_editor(OutputAction::Copy),
            DesktopCommand::Save(request) => self.deliver_from_editor(OutputAction::Save(request)),
            DesktopCommand::CloseEditor => self.close_editor(),
        }
    }

    pub fn handle(&mut self, event: DesktopEvent) -> Result<DesktopOutcome, DesktopError> {
        match event {
            DesktopEvent::DesktopFrozen { operation, desktop } => {
                Ok(self.desktop_frozen(operation, desktop))
            }
            DesktopEvent::FreezeFailed { operation, message } => {
                Ok(self.freeze_failed(operation, message))
            }
            DesktopEvent::EditorAssetReady { operation, asset } => {
                self.editor_asset_ready(operation, asset)
            }
            DesktopEvent::AssetBuildFailed { operation, message } => {
                Ok(self.asset_build_failed(operation, message))
            }
            DesktopEvent::Copied { operation } => self.output_complete(operation, None),
            DesktopEvent::Saved { operation, path } => self.output_complete(operation, Some(path)),
            DesktopEvent::OutputFailed { operation, message } => {
                Ok(self.output_failed(operation, message))
            }
        }
    }

    fn allocate_operation(&mut self) -> Result<OperationId, DesktopError> {
        let next = self
            .next_operation
            .checked_add(1)
            .ok_or(DesktopError::OperationIdsExhausted)?;
        let operation = OperationId::new(self.next_operation);
        self.next_operation = next;
        Ok(operation)
    }

    fn begin_screenshot(
        &mut self,
        trigger: ScreenshotTrigger,
        mode: SelectionMode,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        let editor_to_release = match self.state {
            DesktopState::Idle => None,
            DesktopState::Editing { asset } => Some(asset),
            _ => return Err(self.invalid_command("begin_screenshot")),
        };
        let operation = self.allocate_operation()?;
        self.state = DesktopState::Freezing {
            operation,
            trigger,
            mode,
        };
        let mut effects = Vec::with_capacity(usize::from(editor_to_release.is_some()) + 1);
        if let Some(asset) = editor_to_release {
            effects.push(DesktopEffect::ReleaseEditorAsset(asset));
        }
        effects.push(DesktopEffect::FreezeAllDisplays { operation });
        Ok(effects)
    }

    fn update_selection(
        &mut self,
        choice: SelectionChoice,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        let DesktopState::Selecting(session) = &mut self.state else {
            return Err(self.invalid_command("update_selection"));
        };
        resolve_selection(session, choice)?;
        session.choice = Some(choice);
        Ok(vec![DesktopEffect::Ui(DesktopUiEffect::ShowSelection(
            session.clone(),
        ))])
    }

    fn confirm_selection(
        &mut self,
        action: OutputAction,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        let DesktopState::Selecting(session) = &self.state else {
            return Err(self.invalid_command("confirm_selection"));
        };
        let choice = session.choice.ok_or(DesktopError::SelectionRequired)?;
        let selection = resolve_selection(session, choice)?;
        let desktop = session.desktop.clone();
        let operation = self.allocate_operation()?;
        let displays = desktop.displays.clone();
        self.state = DesktopState::Building {
            operation,
            desktop,
            selection,
            action,
        };
        Ok(vec![DesktopEffect::BuildEditorAsset {
            operation,
            displays,
            selection,
        }])
    }

    fn deliver_from_editor(
        &mut self,
        action: OutputAction,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        let DesktopState::Editing { asset } = self.state else {
            return Err(self.invalid_command("output"));
        };
        self.begin_delivery(asset, action, true)
    }

    fn begin_delivery(
        &mut self,
        asset: EditorAssetId,
        action: OutputAction,
        return_to_editor: bool,
    ) -> Result<Vec<DesktopEffect>, DesktopError> {
        let operation = self.allocate_operation()?;
        let effect = match &action {
            OutputAction::Edit => return Err(DesktopError::InvalidOutputAction),
            OutputAction::Copy => DesktopEffect::CopyEditorAsset { operation, asset },
            OutputAction::Save(request) => DesktopEffect::SaveEditorAsset {
                operation,
                asset,
                request: request.clone(),
            },
        };
        self.state = DesktopState::Delivering {
            operation,
            asset,
            action,
            return_to_editor,
        };
        Ok(vec![effect])
    }

    fn close_editor(&mut self) -> Result<Vec<DesktopEffect>, DesktopError> {
        let DesktopState::Editing { asset } = self.state else {
            return Err(self.invalid_command("close_editor"));
        };
        self.state = DesktopState::Idle;
        Ok(vec![
            DesktopEffect::ReleaseEditorAsset(asset),
            DesktopEffect::Ui(DesktopUiEffect::DismissCapture),
        ])
    }

    fn cancel(&mut self) -> Result<Vec<DesktopEffect>, DesktopError> {
        let effects = match &self.state {
            DesktopState::Idle => return Err(self.invalid_command("cancel")),
            DesktopState::Freezing { operation, .. } => {
                vec![DesktopEffect::CancelFreeze {
                    operation: *operation,
                }]
            }
            DesktopState::Selecting(session) => {
                vec![DesktopEffect::ReleaseFrozenAssets(session.desktop.assets())]
            }
            DesktopState::Building {
                operation, desktop, ..
            } => vec![
                DesktopEffect::CancelAssetBuild {
                    operation: *operation,
                },
                DesktopEffect::ReleaseFrozenAssets(desktop.assets()),
            ],
            DesktopState::Editing { asset } => {
                vec![DesktopEffect::ReleaseEditorAsset(*asset)]
            }
            DesktopState::Delivering {
                operation, asset, ..
            } => vec![
                DesktopEffect::CancelOutput {
                    operation: *operation,
                },
                DesktopEffect::ReleaseEditorAsset(*asset),
            ],
        };
        self.state = DesktopState::Idle;
        let mut effects = effects;
        effects.push(DesktopEffect::Ui(DesktopUiEffect::DismissCapture));
        Ok(effects)
    }

    fn desktop_frozen(&mut self, operation: OperationId, desktop: FrozenDesktop) -> DesktopOutcome {
        let DesktopState::Freezing {
            operation: expected,
            trigger,
            mode,
        } = self.state
        else {
            return DesktopOutcome::stale(vec![DesktopEffect::ReleaseFrozenAssets(
                desktop.assets(),
            )]);
        };
        if operation != expected {
            return DesktopOutcome::stale(vec![DesktopEffect::ReleaseFrozenAssets(
                desktop.assets(),
            )]);
        }
        let choice = default_choice(mode, &desktop);
        let session = SelectionSession {
            operation,
            trigger,
            mode,
            desktop,
            choice,
        };
        self.state = DesktopState::Selecting(session.clone());
        DesktopOutcome::handled(vec![DesktopEffect::Ui(DesktopUiEffect::ShowSelection(
            session,
        ))])
    }

    fn freeze_failed(&mut self, operation: OperationId, message: String) -> DesktopOutcome {
        if !matches!(
            self.state,
            DesktopState::Freezing {
                operation: expected,
                ..
            } if expected == operation
        ) {
            return DesktopOutcome::stale(Vec::new());
        }
        self.state = DesktopState::Idle;
        DesktopOutcome::handled(vec![DesktopEffect::Ui(DesktopUiEffect::ShowError(message))])
    }

    fn editor_asset_ready(
        &mut self,
        operation: OperationId,
        asset: EditorAssetId,
    ) -> Result<DesktopOutcome, DesktopError> {
        let DesktopState::Building {
            operation: expected,
            desktop,
            action,
            ..
        } = &self.state
        else {
            return Ok(DesktopOutcome::stale(vec![
                DesktopEffect::ReleaseEditorAsset(asset),
            ]));
        };
        if operation != *expected {
            return Ok(DesktopOutcome::stale(vec![
                DesktopEffect::ReleaseEditorAsset(asset),
            ]));
        }
        let release = DesktopEffect::ReleaseFrozenAssets(desktop.assets());
        let action = action.clone();
        if action == OutputAction::Edit {
            self.state = DesktopState::Editing { asset };
            return Ok(DesktopOutcome::handled(vec![
                release,
                DesktopEffect::Ui(DesktopUiEffect::ShowEditor(asset)),
            ]));
        }
        let mut effects = vec![release];
        effects.extend(self.begin_delivery(asset, action, false)?);
        Ok(DesktopOutcome::handled(effects))
    }

    fn asset_build_failed(&mut self, operation: OperationId, message: String) -> DesktopOutcome {
        let DesktopState::Building {
            operation: expected,
            desktop,
            ..
        } = &self.state
        else {
            return DesktopOutcome::stale(Vec::new());
        };
        if operation != *expected {
            return DesktopOutcome::stale(Vec::new());
        }
        let assets = desktop.assets();
        self.state = DesktopState::Idle;
        DesktopOutcome::handled(vec![
            DesktopEffect::ReleaseFrozenAssets(assets),
            DesktopEffect::Ui(DesktopUiEffect::ShowError(message)),
        ])
    }

    fn output_complete(
        &mut self,
        operation: OperationId,
        saved_path: Option<PathBuf>,
    ) -> Result<DesktopOutcome, DesktopError> {
        let DesktopState::Delivering {
            operation: expected,
            asset,
            action,
            return_to_editor,
        } = &self.state
        else {
            return Ok(DesktopOutcome::stale(Vec::new()));
        };
        if operation != *expected {
            return Ok(DesktopOutcome::stale(Vec::new()));
        }
        let asset = *asset;
        let return_to_editor = *return_to_editor;
        let notification = match (action, saved_path) {
            (OutputAction::Copy, None) => DesktopUiEffect::Copied(asset),
            (OutputAction::Save(_), Some(path)) => DesktopUiEffect::Saved { asset, path },
            _ => return Err(DesktopError::MismatchedOutputCompletion),
        };
        let mut effects = vec![DesktopEffect::Ui(notification)];
        if return_to_editor {
            self.state = DesktopState::Editing { asset };
        } else {
            self.state = DesktopState::Idle;
            effects.push(DesktopEffect::ReleaseEditorAsset(asset));
        }
        Ok(DesktopOutcome::handled(effects))
    }

    fn output_failed(&mut self, operation: OperationId, message: String) -> DesktopOutcome {
        let DesktopState::Delivering {
            operation: expected,
            asset,
            return_to_editor,
            ..
        } = self.state
        else {
            return DesktopOutcome::stale(Vec::new());
        };
        if operation != expected {
            return DesktopOutcome::stale(Vec::new());
        }
        let mut effects = vec![DesktopEffect::Ui(DesktopUiEffect::ShowError(message))];
        if return_to_editor {
            self.state = DesktopState::Editing { asset };
        } else {
            self.state = DesktopState::Idle;
            effects.push(DesktopEffect::ReleaseEditorAsset(asset));
        }
        DesktopOutcome::handled(effects)
    }

    fn invalid_command(&self, command: &'static str) -> DesktopError {
        DesktopError::InvalidCommand {
            state: self.state.kind(),
            command,
        }
    }
}

impl DesktopState {
    pub const fn kind(&self) -> DesktopStateKind {
        match self {
            Self::Idle => DesktopStateKind::Idle,
            Self::Freezing { .. } => DesktopStateKind::Freezing,
            Self::Selecting(_) => DesktopStateKind::Selecting,
            Self::Building { .. } => DesktopStateKind::Building,
            Self::Editing { .. } => DesktopStateKind::Editing,
            Self::Delivering { .. } => DesktopStateKind::Delivering,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopStateKind {
    Idle,
    Freezing,
    Selecting,
    Building,
    Editing,
    Delivering,
}

fn default_choice(mode: SelectionMode, desktop: &FrozenDesktop) -> Option<SelectionChoice> {
    match mode {
        SelectionMode::Region => Some(SelectionChoice::Region(desktop.bounds)),
        SelectionMode::Window => desktop
            .windows
            .first()
            .map(|window| SelectionChoice::Window(window.window)),
        SelectionMode::Display => desktop
            .displays
            .first()
            .map(|display| SelectionChoice::Display(display.display)),
    }
}

fn resolve_selection(
    session: &SelectionSession,
    choice: SelectionChoice,
) -> Result<ResolvedSelection, DesktopError> {
    let bounds = match (session.mode, choice) {
        (SelectionMode::Region, SelectionChoice::Region(bounds)) => {
            if !rect_contains(session.desktop.bounds, bounds)
                || !session
                    .desktop
                    .displays
                    .iter()
                    .any(|display| rect_intersects(display.bounds, bounds))
            {
                return Err(DesktopError::SelectionOutsideDesktop(bounds));
            }
            bounds
        }
        (SelectionMode::Window, SelectionChoice::Window(id)) => session
            .desktop
            .windows
            .iter()
            .find(|window| window.window == id)
            .map(|window| window.bounds)
            .ok_or(DesktopError::UnknownWindow(id))?,
        (SelectionMode::Display, SelectionChoice::Display(id)) => session
            .desktop
            .displays
            .iter()
            .find(|display| display.display == id)
            .map(|display| display.bounds)
            .ok_or(DesktopError::UnknownDisplay(id))?,
        _ => return Err(DesktopError::SelectionModeMismatch),
    };
    Ok(ResolvedSelection { choice, bounds })
}

fn virtual_bounds(displays: &[FrozenDisplay]) -> Result<PhysicalRect, DesktopGeometryError> {
    let first = displays.first().ok_or(DesktopGeometryError::NoDisplays)?;
    let mut left = i64::from(first.bounds.x());
    let mut top = i64::from(first.bounds.y());
    let mut right = rect_right(first.bounds);
    let mut bottom = rect_bottom(first.bounds);
    for display in &displays[1..] {
        left = left.min(i64::from(display.bounds.x()));
        top = top.min(i64::from(display.bounds.y()));
        right = right.max(rect_right(display.bounds));
        bottom = bottom.max(rect_bottom(display.bounds));
    }
    let x = i32::try_from(left).map_err(|_| DesktopGeometryError::VirtualDesktopTooLarge)?;
    let y = i32::try_from(top).map_err(|_| DesktopGeometryError::VirtualDesktopTooLarge)?;
    let width =
        u32::try_from(right - left).map_err(|_| DesktopGeometryError::VirtualDesktopTooLarge)?;
    let height =
        u32::try_from(bottom - top).map_err(|_| DesktopGeometryError::VirtualDesktopTooLarge)?;
    PhysicalRect::new(x, y, width, height).ok_or(DesktopGeometryError::VirtualDesktopTooLarge)
}

fn rect_right(rect: PhysicalRect) -> i64 {
    i64::from(rect.x()) + i64::from(rect.size().width())
}

fn rect_bottom(rect: PhysicalRect) -> i64 {
    i64::from(rect.y()) + i64::from(rect.size().height())
}

fn rect_contains(outer: PhysicalRect, inner: PhysicalRect) -> bool {
    i64::from(inner.x()) >= i64::from(outer.x())
        && i64::from(inner.y()) >= i64::from(outer.y())
        && rect_right(inner) <= rect_right(outer)
        && rect_bottom(inner) <= rect_bottom(outer)
}

fn rect_intersects(left: PhysicalRect, right: PhysicalRect) -> bool {
    i64::from(left.x()) < rect_right(right)
        && i64::from(right.x()) < rect_right(left)
        && i64::from(left.y()) < rect_bottom(right)
        && i64::from(right.y()) < rect_bottom(left)
}

fn visible_window_bounds(window: PhysicalRect, displays: &[FrozenDisplay]) -> Option<PhysicalRect> {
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

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum DesktopGeometryError {
    #[error("a frozen desktop requires at least one display")]
    NoDisplays,
    #[error("the virtual desktop cannot be represented by signed-origin physical geometry")]
    VirtualDesktopTooLarge,
    #[error("display {0:?} occurs more than once")]
    DuplicateDisplay(DisplayId),
    #[error("capture asset {0:?} occurs more than once")]
    DuplicateCaptureAsset(CaptureAssetId),
    #[error("window {0:?} occurs more than once")]
    DuplicateWindow(WindowId),
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum DesktopError {
    #[error("command `{command}` is invalid while in state {state:?}")]
    InvalidCommand {
        state: DesktopStateKind,
        command: &'static str,
    },
    #[error("select an item before confirming the capture")]
    SelectionRequired,
    #[error("the selection kind does not match the active selection mode")]
    SelectionModeMismatch,
    #[error("region {0:?} is outside the frozen desktop")]
    SelectionOutsideDesktop(PhysicalRect),
    #[error("display {0:?} was not present in the frozen snapshot")]
    UnknownDisplay(DisplayId),
    #[error("window {0:?} was not present in the frozen snapshot")]
    UnknownWindow(WindowId),
    #[error("Edit is not a clipboard or save delivery action")]
    InvalidOutputAction,
    #[error("output completion does not match the active copy/save action")]
    MismatchedOutputCompletion,
    #[error("operation id space is exhausted")]
    OperationIdsExhausted,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("desktop service failed: {message}")]
pub struct DesktopServiceError {
    pub message: String,
}

impl DesktopServiceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

pub trait DesktopCaptureService {
    fn freeze_all_displays(&mut self, operation: OperationId) -> Result<(), DesktopServiceError>;
    fn cancel_freeze(&mut self, operation: OperationId) -> Result<(), DesktopServiceError>;
    fn release_frozen_assets(
        &mut self,
        assets: &[CaptureAssetId],
    ) -> Result<(), DesktopServiceError>;
}

pub trait DesktopAssetService {
    fn build_editor_asset(
        &mut self,
        operation: OperationId,
        displays: &[FrozenDisplay],
        selection: ResolvedSelection,
    ) -> Result<(), DesktopServiceError>;
    fn cancel_asset_build(&mut self, operation: OperationId) -> Result<(), DesktopServiceError>;
    fn release_editor_asset(&mut self, asset: EditorAssetId) -> Result<(), DesktopServiceError>;
}

pub trait DesktopOutputService {
    fn copy_editor_asset(
        &mut self,
        operation: OperationId,
        asset: EditorAssetId,
    ) -> Result<(), DesktopServiceError>;
    fn save_editor_asset(
        &mut self,
        operation: OperationId,
        asset: EditorAssetId,
        request: &SaveRequest,
    ) -> Result<(), DesktopServiceError>;
    fn cancel_output(&mut self, operation: OperationId) -> Result<(), DesktopServiceError>;
}

pub trait DesktopServices:
    DesktopCaptureService + DesktopAssetService + DesktopOutputService
{
}

impl<T> DesktopServices for T where
    T: DesktopCaptureService + DesktopAssetService + DesktopOutputService
{
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopEffectDisposition {
    Service,
    Ui,
}

pub fn execute_desktop_effect<S: DesktopServices>(
    services: &mut S,
    effect: &DesktopEffect,
) -> Result<DesktopEffectDisposition, DesktopServiceError> {
    match effect {
        DesktopEffect::FreezeAllDisplays { operation } => {
            services.freeze_all_displays(*operation)?;
        }
        DesktopEffect::CancelFreeze { operation } => services.cancel_freeze(*operation)?,
        DesktopEffect::BuildEditorAsset {
            operation,
            displays,
            selection,
        } => services.build_editor_asset(*operation, displays, *selection)?,
        DesktopEffect::CancelAssetBuild { operation } => {
            services.cancel_asset_build(*operation)?;
        }
        DesktopEffect::CopyEditorAsset { operation, asset } => {
            services.copy_editor_asset(*operation, *asset)?;
        }
        DesktopEffect::SaveEditorAsset {
            operation,
            asset,
            request,
        } => services.save_editor_asset(*operation, *asset, request)?,
        DesktopEffect::CancelOutput { operation } => services.cancel_output(*operation)?,
        DesktopEffect::ReleaseFrozenAssets(assets) => {
            services.release_frozen_assets(assets)?;
        }
        DesktopEffect::ReleaseEditorAsset(asset) => services.release_editor_asset(*asset)?,
        DesktopEffect::Ui(_) => return Ok(DesktopEffectDisposition::Ui),
    }
    Ok(DesktopEffectDisposition::Service)
}
