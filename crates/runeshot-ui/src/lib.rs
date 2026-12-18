//! Rune-powered application shell for `ReClip`.
//!
//! The shell deliberately owns only presentation state. Capture, encoding, persistence and
//! platform services are injected by the application layer in later milestones.

#![forbid(unsafe_code)]

use rune::tok::type_;
use rune::{
    Align, AppSpec, Color, Cursor, Cx, Drag, El, HelpLook, Key, KeyEvent, Phase, Pixels,
    ScrollSpec, Side, SurfaceFit, SystemContrast, TextStyle, Transition, Tx, WheelEvent, col, el,
    row, text,
};
use runeshot_app::{
    DocumentInspectorSection, DocumentInspectorTab, DocumentOperationToken, DocumentRuntime,
    DocumentRuntimeSummary, DocumentTool, ExportArtifactId, PreferenceChange, ThemePreference,
};
use runeshot_domain::{
    DipPoint, DipRect, Direction, DocumentId, DocumentPoint, DocumentPx, DocumentRect,
    ResizeConstraints, Selection, SelectionHandle, Size, Vector,
};
use runeshot_editor::{CanvasTransform, CanvasZoom, DipDelta};
use std::rc::Rc;
use std::sync::mpsc::Sender;

mod annotation_tools;
pub mod capture_preview;
mod color_sampler;
mod eraser_pointer;
pub mod icons;
mod ink;
mod object_editing;
mod object_snap;
pub mod overlay_spike;
pub mod recording_controller;
mod responsive;
pub mod selector;
mod settings;
mod style_inspector;
pub mod tokens;
pub mod video_preview;

pub use runeshot_app::{DrawingToolBehavior, EditorWorkspaceMode, UserPreferences};
pub use settings::{MicrophoneOption, SettingsIntent, SettingsOutput, UpdateStatus};

use icons::{Icon, icon};
use responsive::{
    EXPERT_BAR_HEIGHT, EXPERT_RAIL_WIDTH, PANEL_GAP, ResponsiveLayout, STANDARD_BAR_HEIGHT,
    STATUS_BAR_HEIGHT, WidthTier, inspector_max, inspector_min,
};
use tokens::{ContrastMode, Tokens};

const CANVAS_WIDTH: f64 = 920.0;
const CANVAS_HEIGHT: f64 = 518.0;
const CANVAS_CORNER_RADIUS: f32 = 10.0;
const MIN_SELECTION_WIDTH: f64 = 48.0;
const MIN_SELECTION_HEIGHT: f64 = 32.0;
const HANDLE_SIZE: f32 = 12.0;
const NODE_CHROME_STROKE: f32 = 2.0;
const NODE_HANDLE_SIZE: f32 = 8.0;
const NODE_HIT_TOLERANCE_DIPS: f64 = 6.0;
// Rune reports scroll motion in normalized layout points after applying the platform's wheel
// setting. CanvasTransform deliberately accepts conventional Windows 120-unit wheel deltas. The
// explicit adapter keeps the two contracts separate: the usual Windows 100-point step becomes one
// 120-unit zoom notch, while precision-device motion remains continuous and OS wheel sensitivity
// still applies.
const RUNE_SCROLL_POINTS_PER_ZOOM_NOTCH: f64 = 100.0;
const CANVAS_KEYBOARD_PAN_STEP: f64 = 24.0;
const CANVAS_KEYBOARD_PAN_FAST_STEP: f64 = 96.0;
const CANVAS_KEYBOARD_ZOOM_DELTA: f64 = 120.0;
const CHECKER_TARGET_CELL_DIPS: f32 = 16.0;
const MAX_CHECKER_ALTERNATE_CELLS: usize = 96;
const MAX_CHECKER_GRID_CELLS: u16 = 192;
const FALLBACK_CAPTURE_SURFACE_FIT: SurfaceFit = SurfaceFit::Fit;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn resolve(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Dark => true,
            Self::Light => false,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorkspaceState {
    Empty,
    Capturing,
    #[default]
    Editing,
}

impl WorkspaceState {
    const fn label(self) -> &'static str {
        match self {
            Self::Empty => "No capture open",
            Self::Capturing => "Capturing",
            Self::Editing => "Editing capture",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureIntent {
    Begin {
        capture_mode: CaptureMode,
        selection_mode: SelectionMode,
        countdown_enabled: bool,
    },
    ConfirmSelection,
    CancelSelection,
    ShowHelp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorIntent {
    SelectTool(EditorTool),
    Copy,
    Save,
    Export(runeshot_app::ImageFormat),
    Share,
    Undo,
    Redo,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiIntent {
    Capture(CaptureIntent),
    Editor(EditorIntent),
    Document {
        document_id: DocumentId,
        intent: EditorIntent,
    },
    Overlay(overlay_spike::OverlayIntent),
    Recording {
        session_id: runeshot_domain::RecordingSessionId,
        intent: recording_controller::RecordingIntent,
    },
    CapturePreview {
        id: capture_preview::PreviewId,
        action: capture_preview::PreviewAction,
    },
    VideoPreview {
        window_id: u64,
        action: video_preview::PreviewAction,
    },
    VideoPreviewReady,
    SetCaptureMode(CaptureMode),
    SetSelectionMode(SelectionMode),
    SetTheme(ThemeMode),
    Preference(PreferenceChange),
    OpenPreferences {
        document_id: Option<DocumentId>,
    },
    Settings(SettingsIntent),
    DocumentRuntimeChanged {
        document_id: DocumentId,
        summary: DocumentRuntimeSummary,
        preview_current: bool,
    },
    DocumentRenderReady,
    CaptureAutosaveReady(DocumentOperationToken),
    DocumentRenderDecision {
        document_id: DocumentId,
        artifact_id: ExportArtifactId,
        token: DocumentOperationToken,
        accepted: bool,
    },
    DocumentWindowReady,
    Quit,
}

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    high_contrast: bool,
    bg: Color,
    bar: Color,
    surface: Color,
    surface_hover: Color,
    canvas_bg: Color,
    transparency_base: Color,
    transparency_alternate: Color,
    border: Color,
    text: Color,
    control_text: Color,
    muted: Color,
    accent: Color,
    accent_hover: Color,
    accent_soft: Color,
    accent_text: Color,
    border_strong: Color,
    disabled: Color,
    active_mark: Color,
    warning: Color,
    shadow: Color,
    text_scale: f32,
    show_secondary: bool,
}

fn scaled_text(mut style: TextStyle, scale: f32) -> TextStyle {
    let scale = scale.clamp(1.0, 2.0);
    style.size *= scale;
    style.tracking *= scale;
    if style.line_height > 0.0 {
        style.line_height *= scale;
    }
    style
}

impl Palette {
    #[cfg(test)]
    fn for_dark(dark: bool) -> Self {
        Self::for_mode(dark, false)
    }

    #[cfg(test)]
    fn for_mode(dark: bool, high_contrast: bool) -> Self {
        Self::for_environment(dark, high_contrast, None, 1.0)
    }

    fn for_environment(
        dark: bool,
        high_contrast: bool,
        system_contrast: Option<SystemContrast>,
        text_scale: f32,
    ) -> Self {
        let tokens = Tokens::resolve_system(
            dark,
            if high_contrast {
                ContrastMode::High
            } else {
                ContrastMode::Normal
            },
            system_contrast,
        );
        let text_scale = text_scale.clamp(1.0, 2.0);
        Self {
            dark: tokens.dark,
            high_contrast: tokens.high_contrast,
            bg: tokens.app_bg,
            bar: tokens.bar_bg,
            surface: tokens.surface_1,
            surface_hover: tokens.surface_2,
            canvas_bg: tokens.canvas_gutter,
            transparency_base: tokens.transparency_base,
            transparency_alternate: tokens.transparency_alternate,
            border: tokens.border_subtle,
            text: tokens.text_primary,
            control_text: tokens.button_text,
            muted: if tokens.high_contrast {
                tokens.button_text
            } else {
                tokens.text_secondary
            },
            accent: tokens.accent,
            accent_hover: tokens.accent_hover,
            accent_soft: tokens.selection,
            accent_text: tokens.selection_text,
            border_strong: tokens.border_strong,
            disabled: tokens.text_disabled,
            active_mark: tokens.active_mark,
            warning: tokens.warning,
            shadow: tokens.shadow,
            text_scale,
            show_secondary: text_scale < 1.5,
        }
    }

    fn body(self) -> TextStyle {
        scaled_text(type_::BODY, self.text_scale)
    }

    fn label(self) -> TextStyle {
        scaled_text(type_::LABEL, self.text_scale)
    }

    fn heading(self) -> TextStyle {
        scaled_text(type_::TITLE, self.text_scale)
    }

    fn title(self) -> TextStyle {
        scaled_text(TextStyle::new(14.0, 600.0), self.text_scale)
    }

    fn text_on_accent(self) -> Color {
        tokens::text_on_accent(self.dark, self.high_contrast, self.accent_text)
    }
}

fn row_height(minimum: f32, style: TextStyle, padding: f32) -> f32 {
    minimum.max(style.line_px() + padding)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CaptureMode {
    #[default]
    Image,
    Video,
}

impl CaptureMode {
    fn label(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::Video => "Video",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectionMode {
    #[default]
    Region,
    Window,
    Fullscreen,
}

impl SelectionMode {
    fn label(self) -> &'static str {
        match self {
            Self::Region => "Region",
            Self::Window => "Window",
            Self::Fullscreen => "Full screen",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EditorTool {
    Select,
    Pan,
    #[default]
    Pen,
    Highlighter,
    Line,
    Arrow,
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Text,
    Blur,
    Pixelate,
    Redact,
    Step,
    Crop,
    Eraser,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InspectorTab {
    #[default]
    Style,
    Layers,
    History,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorMenu {
    Shapes,
    Effects,
    MoreTools,
    Export,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditorOverlayState {
    pub surface: EditorMenu,
    pub invoker_key: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectorDrawerState {
    pub invoker_key: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SnapFlag {
    Pixels,
    Grid,
    Guides,
    Bounds,
    Centers,
    Endpoints,
    EqualSpacing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentStoryState {
    Normal,
    Hover,
    Pressed,
    Selected,
    Disabled,
    Focused,
    Mixed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectionOutcome {
    #[default]
    Editing,
    Confirmed,
    Cancelled,
}

impl EditorTool {
    fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Pan => "Pan",
            Self::Pen => "Pen",
            Self::Highlighter => "Highlighter",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Rectangle => "Rectangle",
            Self::RoundedRectangle => "Rounded rectangle",
            Self::Ellipse => "Ellipse",
            Self::Text => "Text",
            Self::Blur => "Blur",
            Self::Pixelate => "Pixelate",
            Self::Redact => "Secure redaction",
            Self::Step => "Numbered step",
            Self::Crop => "Crop",
            Self::Eraser => "Eraser",
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Select => Icon::Select,
            Self::Pan => Icon::Pan,
            Self::Pen => Icon::Pen,
            Self::Highlighter => Icon::Highlighter,
            Self::Line => Icon::Line,
            Self::Arrow => Icon::Arrow,
            Self::Rectangle => Icon::Rectangle,
            Self::RoundedRectangle => Icon::RoundedRectangle,
            Self::Ellipse => Icon::Ellipse,
            Self::Text => Icon::Text,
            Self::Blur => Icon::Blur,
            Self::Pixelate => Icon::Pixelate,
            Self::Redact => Icon::Redact,
            Self::Step => Icon::Step,
            Self::Crop => Icon::Crop,
            Self::Eraser => Icon::Eraser,
        }
    }
}

impl From<DocumentTool> for EditorTool {
    fn from(value: DocumentTool) -> Self {
        match value {
            DocumentTool::Select => Self::Select,
            DocumentTool::Pan => Self::Pan,
            DocumentTool::Pen => Self::Pen,
            DocumentTool::Highlighter => Self::Highlighter,
            DocumentTool::Line => Self::Line,
            DocumentTool::Arrow => Self::Arrow,
            DocumentTool::Rectangle => Self::Rectangle,
            DocumentTool::RoundedRectangle => Self::RoundedRectangle,
            DocumentTool::Ellipse => Self::Ellipse,
            DocumentTool::Text => Self::Text,
            DocumentTool::Blur => Self::Blur,
            DocumentTool::Pixelate => Self::Pixelate,
            DocumentTool::Redact => Self::Redact,
            DocumentTool::Step => Self::Step,
            DocumentTool::Crop => Self::Crop,
            DocumentTool::Eraser => Self::Eraser,
        }
    }
}

impl From<EditorTool> for DocumentTool {
    fn from(value: EditorTool) -> Self {
        match value {
            EditorTool::Select => Self::Select,
            EditorTool::Pan => Self::Pan,
            EditorTool::Pen => Self::Pen,
            EditorTool::Highlighter => Self::Highlighter,
            EditorTool::Line => Self::Line,
            EditorTool::Arrow => Self::Arrow,
            EditorTool::Rectangle => Self::Rectangle,
            EditorTool::RoundedRectangle => Self::RoundedRectangle,
            EditorTool::Ellipse => Self::Ellipse,
            EditorTool::Text => Self::Text,
            EditorTool::Blur => Self::Blur,
            EditorTool::Pixelate => Self::Pixelate,
            EditorTool::Redact => Self::Redact,
            EditorTool::Step => Self::Step,
            EditorTool::Crop => Self::Crop,
            EditorTool::Eraser => Self::Eraser,
        }
    }
}

impl From<DocumentInspectorTab> for InspectorTab {
    fn from(value: DocumentInspectorTab) -> Self {
        match value {
            DocumentInspectorTab::Style => Self::Style,
            DocumentInspectorTab::Layers => Self::Layers,
            DocumentInspectorTab::History => Self::History,
        }
    }
}

impl From<InspectorTab> for DocumentInspectorTab {
    fn from(value: InspectorTab) -> Self {
        match value {
            InspectorTab::Style => Self::Style,
            InspectorTab::Layers => Self::Layers,
            InspectorTab::History => Self::History,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CanvasFocusRestore {
    inspector_collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CanvasPointerStatus {
    x: f64,
    y: f64,
}

#[derive(Clone, Debug)]
struct CanvasPanDrag {
    origin: CanvasTransform,
    last_totals: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CapturePrompt {
    Choose,
    SaveRequested,
}

/// Only the newest edit needs to be written. The host retains this slot through editor close.
#[derive(Clone, Debug, Default)]
pub struct AutosaveEdits(
    std::sync::Arc<std::sync::Mutex<Option<runeshot_app::DocumentRenderSnapshot>>>,
);

impl AutosaveEdits {
    fn replace(&self, snapshot: runeshot_app::DocumentRenderSnapshot) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(snapshot);
    }

    pub fn take_through(
        &self,
        through: Option<runeshot_app::DocumentGeneration>,
    ) -> Option<runeshot_app::DocumentRenderSnapshot> {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let (Some(limit), Some(snapshot)) = (through, slot.as_ref())
            && snapshot.token().generation > limit
        {
            return None;
        }
        slot.take()
    }
}

struct LauncherSettingsResize(Box<dyn FnMut(bool)>);

impl std::fmt::Debug for LauncherSettingsResize {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LauncherSettingsResize")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct State {
    pub document_id: Option<DocumentId>,
    pub document_title: String,
    pub theme_mode: ThemeMode,
    system_dark: std::cell::Cell<bool>,
    pub workspace: WorkspaceState,
    pub capture_mode: CaptureMode,
    pub selection_mode: SelectionMode,
    pub active_tool: EditorTool,
    last_shape: Option<EditorTool>,
    last_effect: Option<EditorTool>,
    pub workspace_mode: EditorWorkspaceMode,
    pub canvas_focus: bool,
    pub high_contrast: bool,
    pub inspector_tab: InspectorTab,
    pub inspector_collapsed: bool,
    pub editor_overlay: Option<EditorOverlayState>,
    pub inspector_drawer: Option<InspectorDrawerState>,
    pub dirty: bool,
    pub pan_x: f64,
    pub pan_y: f64,
    pub snap: runeshot_app::SnapPreferences,
    pub component_story: Option<ComponentStoryState>,
    pub countdown_enabled: bool,
    recording_available: bool,
    native_eraser_cursor_enabled: bool,
    pub capture_requests: u32,
    pub undo_depth: u32,
    pub zoom_percent: u16,
    pub status: &'static str,
    pub selection: Selection<DocumentPx>,
    pub selection_outcome: SelectionOutcome,
    pub active_handle: Option<SelectionHandle>,
    pub last_capture_intent: Option<CaptureIntent>,
    pub last_editor_intent: Option<EditorIntent>,
    pub help_visible: bool,
    pub stroke_width: u8,
    brush_inspector: style_inspector::BrushInspector,
    color_sampler: color_sampler::ColorSampler,
    pub captured_pixels: Option<Pixels>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    capture_prompt: Option<CapturePrompt>,
    autosave_edits: Option<AutosaveEdits>,
    settings_page: settings::SettingsPage,
    settings_palette_editor: Option<settings::PaletteEditor>,
    settings_return_focus: Option<&'static str>,
    settings_smoothing_preview: Option<u8>,
    settings_preview_duration: Option<u8>,
    settings_shortcut_draft: Option<rune::Shortcut>,
    settings_shortcut_recording: bool,
    settings_open: bool,
    launcher_settings_resize: Option<LauncherSettingsResize>,
    settings_multiple_displays: bool,
    export_dialog_open: bool,
    settings_preferences: UserPreferences,
    settings_microphones: Option<Result<Vec<MicrophoneOption>, String>>,
    settings_microphone_picker_open: bool,
    settings_status: Option<String>,
    installed_version: &'static str,
    update_status: Option<UpdateStatus>,
    preview_warning_active: bool,
    document_runtime: Option<DocumentRuntime>,
    intent_sender: Option<Sender<UiIntent>>,
    drag_origin: Option<Selection<DocumentPx>>,
    inspector_drag_origin: Option<f64>,
    canvas_focus_restore: Option<CanvasFocusRestore>,
    canvas_pointer_viewport: Option<DipPoint>,
    canvas_pointer_status: Option<CanvasPointerStatus>,
    canvas_pointer_text: rune::LiveText,
    canvas_space_pan_held: bool,
    canvas_pan_drag: Option<CanvasPanDrag>,
    // Smart mode's automatic Select can yield the next blank press to this tool.
    resume_annotation_tool: Option<EditorTool>,
    object_drag: Option<object_editing::ObjectDrag>,
    committed_transform_preview:
        Option<(DocumentOperationToken, annotation_tools::TransformPreview)>,
    snap_targets: std::cell::RefCell<Option<object_snap::Targets>>,
    shape_guides: std::cell::Cell<[Option<f64>; 2]>,
    transform_input: Option<object_editing::TransformInput>,
    annotations: annotation_tools::AnnotationTools,
    ink: ink::InkState,
    inspector_uses_drawer: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            document_id: None,
            document_title: "Untitled capture".to_owned(),
            theme_mode: ThemeMode::System,
            system_dark: std::cell::Cell::new(false),
            workspace: WorkspaceState::Editing,
            capture_mode: CaptureMode::Image,
            selection_mode: SelectionMode::Region,
            active_tool: EditorTool::default(),
            last_shape: None,
            last_effect: None,
            workspace_mode: EditorWorkspaceMode::Standard,
            canvas_focus: false,
            high_contrast: false,
            inspector_tab: InspectorTab::Style,
            inspector_collapsed: false,
            editor_overlay: None,
            inspector_drawer: None,
            dirty: false,
            pan_x: 0.0,
            pan_y: 0.0,
            snap: runeshot_app::SnapPreferences::default(),
            component_story: None,
            countdown_enabled: false,
            recording_available: false,
            native_eraser_cursor_enabled: false,
            capture_requests: 0,
            undo_depth: 3,
            zoom_percent: 100,
            status: "Ready",
            selection: default_selection(),
            selection_outcome: SelectionOutcome::Editing,
            active_handle: None,
            last_capture_intent: None,
            last_editor_intent: None,
            help_visible: false,
            stroke_width: 3,
            brush_inspector: style_inspector::BrushInspector::default(),
            color_sampler: color_sampler::ColorSampler::default(),
            captured_pixels: None,
            status_message: None,
            error_message: None,
            capture_prompt: None,
            autosave_edits: None,
            settings_page: settings::SettingsPage::Screenshots,
            settings_palette_editor: None,
            settings_return_focus: None,
            settings_smoothing_preview: None,
            settings_preview_duration: None,
            settings_shortcut_draft: None,
            settings_shortcut_recording: false,
            settings_open: false,
            launcher_settings_resize: None,
            settings_multiple_displays: false,
            export_dialog_open: false,
            settings_preferences: UserPreferences::default(),
            settings_microphones: None,
            settings_microphone_picker_open: false,
            settings_status: None,
            installed_version: env!("CARGO_PKG_VERSION"),
            update_status: None,
            preview_warning_active: false,
            document_runtime: None,
            intent_sender: None,
            drag_origin: None,
            inspector_drag_origin: None,
            canvas_focus_restore: None,
            canvas_pointer_viewport: None,
            canvas_pointer_status: None,
            canvas_pointer_text: rune::LiveText::new(""),
            canvas_space_pan_held: false,
            canvas_pan_drag: None,
            resume_annotation_tool: None,
            object_drag: None,
            committed_transform_preview: None,
            snap_targets: std::cell::RefCell::default(),
            shape_guides: std::cell::Cell::default(),
            transform_input: None,
            annotations: annotation_tools::AnnotationTools::default(),
            ink: ink::InkState::default(),
            inspector_uses_drawer: false,
        }
    }
}

fn selection_bounds() -> DocumentRect {
    DocumentRect::from_xywh(0.0, 0.0, CANVAS_WIDTH, CANVAS_HEIGHT)
        .expect("fixed canvas bounds are valid")
}

fn default_selection() -> Selection<DocumentPx> {
    Selection::new(
        DocumentRect::from_xywh(205.0, 76.0, 480.0, 266.0)
            .expect("fixed default selection is valid"),
        selection_bounds(),
        Size::new(MIN_SELECTION_WIDTH, MIN_SELECTION_HEIGHT)
            .expect("fixed minimum selection size is valid"),
    )
    .expect("fixed default selection lies within its canvas")
}

#[allow(clippy::cast_possible_truncation)]
fn ui_scalar(value: f64) -> f32 {
    debug_assert!(value.is_finite() && value.abs() <= f64::from(f32::MAX));
    value as f32
}

fn rune_scroll_points_to_wheel_delta(points: f64) -> f64 {
    points * 120.0 / RUNE_SCROLL_POINTS_PER_ZOOM_NOTCH
}

impl State {
    /// Builds the empty state used by the tray-hosted application before the first capture.
    ///
    /// `Default` intentionally remains the populated editor story used by Rune's playground and
    /// visual snapshots. Production must not present that fixture as if it were a real capture.
    #[must_use]
    pub fn production() -> Self {
        Self {
            workspace: WorkspaceState::Empty,
            undo_depth: 0,
            status: "Ready for a new capture",
            captured_pixels: None,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_intent_sender(sender: Sender<UiIntent>) -> Self {
        let mut state = Self::production();
        state.intent_sender = Some(sender);
        state
    }

    #[must_use]
    pub fn with_document_intent_sender(document_id: DocumentId, sender: Sender<UiIntent>) -> Self {
        let mut state = Self::production();
        state.document_id = Some(document_id);
        state.intent_sender = Some(sender);
        state
    }

    /// Builds a live editor state around the document's single mutable runtime owner.
    #[must_use]
    pub fn with_document_runtime(runtime: DocumentRuntime, sender: Sender<UiIntent>) -> Self {
        let mut state = Self::production();
        state.remember_group_tool(runtime.view().active_tool().into());
        state.document_id = Some(runtime.id());
        state.document_runtime = Some(runtime);
        state.intent_sender = Some(sender);
        state
    }

    #[must_use]
    pub const fn document_runtime(&self) -> Option<&DocumentRuntime> {
        self.document_runtime.as_ref()
    }

    fn active_editor_tool(&self) -> EditorTool {
        self.document_runtime
            .as_ref()
            .map_or(self.active_tool, |runtime| {
                runtime.view().active_tool().into()
            })
    }

    fn canvas_focus_enabled(&self) -> bool {
        self.document_runtime
            .as_ref()
            .map_or(self.canvas_focus, |runtime| runtime.view().canvas_focus())
    }

    fn inspector_tab_value(&self) -> InspectorTab {
        self.document_runtime
            .as_ref()
            .map_or(self.inspector_tab, |runtime| {
                runtime.view().inspector().active_tab().into()
            })
    }

    fn inspector_is_collapsed(&self) -> bool {
        self.document_runtime
            .as_ref()
            .map_or(self.inspector_collapsed, |runtime| {
                runtime.view().inspector().is_collapsed()
            })
    }

    fn set_inspector_collapsed(&mut self, collapsed: bool) {
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime.view_mut().inspector_mut().set_collapsed(collapsed);
        } else {
            self.inspector_collapsed = collapsed;
        }
    }

    fn inspector_width(&self) -> f64 {
        self.document_runtime.as_ref().map_or_else(
            || {
                if self.workspace_mode == EditorWorkspaceMode::Expert {
                    288.0
                } else {
                    272.0
                }
            },
            |runtime| runtime.view().inspector().width(self.workspace_mode),
        )
    }

    fn set_inspector_width(&mut self, width: f64) {
        let mode = self.workspace_mode;
        let Some(runtime) = self.document_runtime.as_mut() else {
            return;
        };
        if runtime
            .view_mut()
            .inspector_mut()
            .set_width(mode, width)
            .is_err()
        {
            self.preview_warning_active = false;
            self.status_message = Some("Inspector width update was rejected".to_owned());
        }
    }

    fn resize_inspector_by(&mut self, delta: f64) {
        self.set_inspector_width(self.inspector_width() + delta);
    }

    fn resize_inspector_to_limit(&mut self, maximum: bool) {
        let width = if maximum {
            inspector_max(self.workspace_mode)
        } else {
            inspector_min(self.workspace_mode)
        };
        self.set_inspector_width(width);
    }

    fn drag_inspector_splitter(&mut self, drag: &mut Drag, tx: &mut Tx) {
        match drag.phase {
            Phase::Down => self.inspector_drag_origin = Some(self.inspector_width()),
            Phase::Move => {
                tx.instant();
                let origin = self
                    .inspector_drag_origin
                    .unwrap_or_else(|| self.inspector_width());
                self.set_inspector_width(origin - f64::from(drag.dx));
            }
            Phase::Up => {
                if drag.cancelled()
                    && let Some(origin) = self.inspector_drag_origin
                {
                    self.set_inspector_width(origin);
                }
                self.inspector_drag_origin = None;
            }
        }
    }

    fn editor_is_dirty(&self) -> bool {
        self.document_runtime
            .as_ref()
            .map_or(self.dirty, DocumentRuntime::is_dirty)
    }

    fn undo_count(&self) -> usize {
        self.document_runtime.as_ref().map_or(
            usize::try_from(self.undo_depth).unwrap_or(usize::MAX),
            |runtime| runtime.editor().stats().undo_commands,
        )
    }

    fn redo_count(&self) -> usize {
        self.document_runtime
            .as_ref()
            .map_or(0, |runtime| runtime.editor().stats().redo_commands)
    }

    fn undo(&mut self) {
        self.cancel_canvas_drafts();
        self.remember_committed_preview();
        if let Some(runtime) = self.document_runtime.as_mut() {
            let before = runtime.editor().revision();
            match runtime.undo() {
                Ok(_) => {
                    self.committed_transform_preview = None;
                    let summary = runtime.summary();
                    self.restore_badge_sequence(before, true);
                    self.set_status("Undo complete");
                    self.restore_committed_preview();
                    self.refresh_eraser_hover();
                    self.send_document_runtime_summary(summary);
                }
                Err(error) => {
                    self.preview_warning_active = false;
                    self.status_message = Some(format!("Undo failed: {error}"));
                }
            }
        } else {
            self.emit_editor(EditorIntent::Undo, "Undo requested");
        }
    }

    fn redo(&mut self) {
        self.cancel_canvas_drafts();
        self.remember_committed_preview();
        if let Some(runtime) = self.document_runtime.as_mut() {
            match runtime.redo() {
                Ok(_) => {
                    self.committed_transform_preview = None;
                    let summary = runtime.summary();
                    let after = runtime.editor().revision();
                    self.restore_badge_sequence(after, false);
                    self.set_status("Redo complete");
                    self.restore_committed_preview();
                    self.refresh_eraser_hover();
                    self.send_document_runtime_summary(summary);
                }
                Err(error) => {
                    self.preview_warning_active = false;
                    self.status_message = Some(format!("Redo failed: {error}"));
                }
            }
        } else {
            self.emit_editor(EditorIntent::Redo, "Redo requested");
        }
    }

    fn zoom_label(&self) -> String {
        self.document_runtime.as_ref().map_or_else(
            || format!("{}%", self.zoom_percent),
            |runtime| match runtime.view().canvas().zoom() {
                CanvasZoom::Fit => "Fit".to_owned(),
                CanvasZoom::Manual(_) => {
                    format!("{:.0}%", runtime.view().canvas().physical_zoom() * 100.0)
                }
            },
        )
    }

    fn set_fit(&mut self) {
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime.view_mut().canvas_mut().set_fit();
        } else {
            self.zoom_percent = 100;
        }
        self.status = "Canvas fit to window";
        self.refresh_canvas_pointer_status();
    }

    fn set_actual_pixels(&mut self) {
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime.view_mut().canvas_mut().set_actual_pixels();
        } else {
            self.zoom_percent = 100;
        }
        self.status = "Canvas set to 100%";
        self.refresh_canvas_pointer_status();
    }

    fn zoom_canvas_by_step(&mut self, zoom_in: bool) -> bool {
        let Some(runtime) = self.document_runtime.as_mut() else {
            return false;
        };
        let viewport = runtime.view().canvas().viewport();
        let Ok(anchor) = DipPoint::new(
            viewport.left() + viewport.size().width() / 2.0,
            viewport.top() + viewport.size().height() / 2.0,
        ) else {
            return false;
        };
        let delta = if zoom_in {
            CANVAS_KEYBOARD_ZOOM_DELTA
        } else {
            -CANVAS_KEYBOARD_ZOOM_DELTA
        };
        if let Err(error) = runtime.view_mut().canvas_mut().zoom_by_wheel(delta, anchor) {
            self.preview_warning_active = false;
            self.status_message = Some(format!("Canvas zoom failed: {error}"));
            return true;
        }
        self.status = if zoom_in {
            "Canvas zoomed in"
        } else {
            "Canvas zoomed out"
        };
        self.refresh_canvas_pointer_status();
        true
    }

    fn pan_canvas_by(&mut self, dx: f64, dy: f64) -> bool {
        let Some(runtime) = self.document_runtime.as_mut() else {
            return false;
        };
        let result =
            DipDelta::new(dx, dy).and_then(|delta| runtime.view_mut().canvas_mut().pan_by(delta));
        if let Err(error) = result {
            self.preview_warning_active = false;
            self.status_message = Some(format!("Canvas pan failed: {error}"));
        } else {
            self.status = "Canvas panned";
        }
        self.refresh_canvas_pointer_status();
        true
    }

    fn canvas_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.key == Key::Escape && self.cancel_color_sampling() {
            self.set_status("Color sampling cancelled");
            tx.instant();
            return true;
        }
        if self.annotation_key(event, tx) {
            return true;
        }
        if self.object_key(event, tx) {
            return true;
        }
        if event.key == Key::Escape && self.cancel_canvas_drafts() {
            self.refresh_eraser_hover();
            tx.instant();
            return true;
        }
        let handled = match event.key {
            Key::Command('0') => {
                self.set_fit();
                true
            }
            Key::Command('1') => {
                self.set_actual_pixels();
                true
            }
            Key::Command('+' | '=') => self.zoom_canvas_by_step(true),
            Key::Command('-' | '_') => self.zoom_canvas_by_step(false),
            Key::Left | Key::Right | Key::Up | Key::Down if !event.mods.cmd => {
                let step = if event.mods.shift {
                    CANVAS_KEYBOARD_PAN_FAST_STEP
                } else {
                    CANVAS_KEYBOARD_PAN_STEP
                };
                let (dx, dy) = match event.key {
                    Key::Left => (-step, 0.0),
                    Key::Right => (step, 0.0),
                    Key::Up => (0.0, -step),
                    Key::Down => (0.0, step),
                    _ => unreachable!("the guarded key is an arrow"),
                };
                self.pan_canvas_by(dx, dy)
            }
            Key::Text(ref value) if value == " " && !event.mods.cmd => {
                if tx.key_repeat() || self.canvas_space_pan_held {
                    return true;
                }
                self.canvas_space_pan_held = true;
                self.status = "Hold Space and drag to pan";
                true
            }
            Key::Escape if self.canvas_space_pan_held || self.canvas_pan_drag.is_some() => {
                self.cancel_canvas_space_pan();
                true
            }
            _ => false,
        };
        if handled {
            tx.instant();
        }
        handled
    }

    fn canvas_key_up(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.key != Key::Text(" ".to_owned()) || !self.canvas_space_pan_held {
            return false;
        }
        self.canvas_space_pan_held = false;
        self.status = if self.canvas_pan_drag.is_some() {
            "Canvas pan in progress"
        } else {
            "Canvas pan ready"
        };
        self.refresh_eraser_hover();
        tx.instant();
        true
    }

    fn cancel_canvas_space_pan(&mut self) {
        let was_active = self.canvas_space_pan_held || self.canvas_pan_drag.is_some();
        self.canvas_space_pan_held = false;
        if let Some(drag) = self.canvas_pan_drag.take()
            && let Some(runtime) = self.document_runtime.as_mut()
        {
            *runtime.view_mut().canvas_mut() = drag.origin;
            self.refresh_canvas_pointer_status();
        }
        if was_active {
            self.status = "Canvas pan cancelled";
        }
    }

    fn canvas_local_to_viewport(&self, local: DipPoint) -> Option<DipPoint> {
        let canvas = self.document_runtime.as_ref()?.view().canvas();
        let viewport = canvas.viewport();
        DipPoint::new(viewport.left() + local.x(), viewport.top() + local.y()).ok()
    }

    fn canvas_pointer_status_at_viewport(
        &self,
        viewport_point: DipPoint,
    ) -> Option<CanvasPointerStatus> {
        let runtime = self.document_runtime.as_ref()?;
        let canvas = runtime.view().canvas();
        let document_point = canvas.viewport_to_document(viewport_point);
        let bounds = runtime.canvas_bounds();
        if document_point.x() < bounds.left()
            || document_point.y() < bounds.top()
            || document_point.x() >= bounds.right()
            || document_point.y() >= bounds.bottom()
        {
            return None;
        }
        Some(CanvasPointerStatus {
            x: (document_point.x() - bounds.left()).floor(),
            y: (document_point.y() - bounds.top()).floor(),
        })
    }

    fn refresh_canvas_pointer_status(&mut self) {
        let status = self
            .canvas_pointer_viewport
            .and_then(|point| self.canvas_pointer_status_at_viewport(point));
        self.publish_canvas_pointer_status(status);
        self.refresh_eraser_hover();
    }

    /// Only entering or leaving the image changes the status bar's layout.
    fn publish_canvas_pointer_status(&mut self, status: Option<CanvasPointerStatus>) -> bool {
        let old = self.canvas_pointer_status;
        if old != status {
            self.canvas_pointer_status = status;
            if let Some(point) = status {
                self.canvas_pointer_text
                    .set(format!("x {:.0} · y {:.0} px", point.x, point.y));
            }
        }
        old.is_some() != status.is_some()
    }

    fn update_canvas_pointer(&mut self, x: f32, y: f32, tx: &mut Tx) {
        let Ok(viewport_point) = DipPoint::new(f64::from(x), f64::from(y)) else {
            self.clear_canvas_pointer(tx);
            return;
        };
        let previous_sample = self.color_sample_region_at_pointer();
        let sampler_changed = self.update_color_sampler_modifier(tx.mods().ctrl);
        let next_status = self.canvas_pointer_status_at_viewport(viewport_point);
        let hover_changed = self.update_eraser_hover(viewport_point, tx.mods().ctrl);
        self.canvas_pointer_viewport = Some(viewport_point);
        let status_visibility_changed = self.publish_canvas_pointer_status(next_status);
        if status_visibility_changed
            || hover_changed
            || sampler_changed
            || previous_sample != self.color_sample_region_at_pointer()
        {
            tx.instant();
        } else {
            tx.live_only();
        }
    }

    fn clear_canvas_pointer(&mut self, tx: &mut Tx) {
        self.ink.clear_hover();
        if self.canvas_pointer_viewport.is_none() && self.canvas_pointer_status.is_none() {
            tx.live_only();
            return;
        }
        self.canvas_pointer_viewport = None;
        self.canvas_pointer_status = None;
        tx.instant();
    }

    fn canvas_pointer_status_slot(&self, palette: &Palette) -> Option<El> {
        self.canvas_pointer_status?;
        let size = self.document_runtime()?.view().canvas().document_size();
        let placeholder = format!(
            "x {:.0} · y {:.0} px",
            size.width() - 1.,
            size.height() - 1.
        );
        Some(
            text(placeholder)
                .key("canvas-pointer-status")
                .live_text(&self.canvas_pointer_text)
                .font(palette.label())
                .color(palette.control_text),
        )
    }

    fn handle_canvas_wheel(&mut self, event: WheelEvent, tx: &mut Tx) -> bool {
        if self.document_runtime.is_none() {
            return false;
        }
        let Ok(local) = DipPoint::new(f64::from(event.x), f64::from(event.y)) else {
            return false;
        };
        let Some(anchor) = self.canvas_local_to_viewport(local) else {
            return false;
        };
        let plain_fit = !event.mods.cmd
            && matches!(
                self.document_runtime
                    .as_ref()
                    .expect("live canvas was checked")
                    .view()
                    .canvas()
                    .zoom(),
                CanvasZoom::Fit
            );
        let result = {
            let canvas = self
                .document_runtime
                .as_mut()
                .expect("live canvas was checked")
                .view_mut()
                .canvas_mut();
            if event.mods.cmd {
                let points = if event.dy.abs() >= event.dx.abs() {
                    event.dy
                } else {
                    event.dx
                };
                canvas.zoom_by_wheel(rune_scroll_points_to_wheel_delta(f64::from(points)), anchor)
            } else {
                DipDelta::new(f64::from(event.dx), f64::from(event.dy))
                    .and_then(|delta| canvas.pan_by(delta))
            }
        };
        if let Err(error) = result {
            self.preview_warning_active = false;
            self.status_message = Some(format!("Canvas view update failed: {error}"));
        } else if (event.dx != 0.0 || event.dy != 0.0) && !plain_fit {
            self.status = if event.mods.cmd {
                "Canvas zoom adjusted"
            } else {
                "Canvas panned"
            };
        }
        self.canvas_pointer_viewport = Some(anchor);
        self.refresh_canvas_pointer_status();
        tx.instant();
        true
    }

    fn handle_canvas_drag(&mut self, drag: &mut Drag, tx: &mut Tx, layout: ResponsiveLayout) {
        let tool = self.active_editor_tool();
        if self.canvas_pan_drag.is_some()
            || tool == EditorTool::Pan
            || (self.canvas_space_pan_held && drag.phase == Phase::Down)
        {
            self.pan_canvas_drag(drag, tx);
        } else if self.handle_color_sample_drag(drag, tx) {
            // Sampling owns the press until release, even if Ctrl is released first.
        } else if drag.phase == Phase::Down && self.text_is_editing() {
            self.finish_text();
            tx.focus("capture-canvas", false);
            tx.instant();
        } else {
            if tool == EditorTool::Select {
                self.handle_object_drag(drag, tx, layout);
                if self.active_editor_tool() == EditorTool::Select {
                    return;
                }
            }
            let Some(point) = self.drag_document_point(drag) else {
                return;
            };
            if drag.phase == Phase::Down {
                tx.focus("capture-canvas", false);
            }
            match self.active_editor_tool() {
                EditorTool::Pen | EditorTool::Highlighter | EditorTool::Eraser => {
                    self.ink_drag(drag, point, tx);
                }
                _ => {
                    self.annotation_drag(drag, point, tx);
                }
            }
        }
    }

    fn edit_text_on_double_press(&mut self, tx: &mut Tx) {
        if self.active_editor_tool() != EditorTool::Select
            || self.canvas_space_pan_held
            || self.color_sampling_active()
            || tx.mods().shift
        {
            return;
        }
        let Some(press) = tx.press_point() else {
            return;
        };
        let Ok(local) = DipPoint::new(f64::from(press.x), f64::from(press.y)) else {
            return;
        };
        if let Some(viewport) = self.canvas_local_to_viewport(local)
            && let Some(runtime) = self.document_runtime()
        {
            let point = runtime.view().canvas().viewport_to_document(viewport);
            self.edit_canvas_text(point, tx);
        }
    }

    fn pan_canvas_drag(&mut self, drag: &Drag, tx: &mut Tx) {
        match drag.phase {
            Phase::Down => {
                tx.focus("capture-canvas", false);
                if self.canvas_pan_drag.is_none()
                    && let Some(runtime) = self.document_runtime.as_ref()
                {
                    self.canvas_pan_drag = Some(CanvasPanDrag {
                        origin: runtime.view().canvas().clone(),
                        last_totals: (0.0, 0.0),
                    });
                }
                tx.instant();
            }
            Phase::Move => {
                let Some(active) = self.canvas_pan_drag.as_mut() else {
                    return;
                };
                let (last_x, last_y) = active.last_totals;
                let dx = drag.dx - last_x;
                let dy = drag.dy - last_y;
                active.last_totals = (drag.dx, drag.dy);
                self.pan_canvas_by(f64::from(dx), f64::from(dy));
                tx.instant();
            }
            Phase::Up => {
                if drag.cancelled() {
                    self.cancel_canvas_space_pan();
                } else {
                    if let Some(active) = self.canvas_pan_drag.as_ref() {
                        let (last_x, last_y) = active.last_totals;
                        self.pan_canvas_by(
                            f64::from(drag.dx - last_x),
                            f64::from(drag.dy - last_y),
                        );
                    }
                    self.canvas_pan_drag = None;
                }
                tx.instant();
            }
        }
    }

    fn uses_legacy_capture_selection(&self) -> bool {
        self.workspace == WorkspaceState::Editing
            && self.document_runtime.is_none()
            && self.captured_pixels.is_none()
    }

    fn update_canvas_viewport(&mut self, rect: [f32; 4], dpi_scale: f64) {
        let Some(runtime) = self.document_runtime.as_mut() else {
            return;
        };
        if rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        let Ok(viewport) = DipRect::from_xywh(
            f64::from(rect[0]),
            f64::from(rect[1]),
            f64::from(rect[2]),
            f64::from(rect[3]),
        ) else {
            return;
        };
        if runtime
            .view_mut()
            .canvas_mut()
            .set_viewport_and_dpi(viewport, dpi_scale)
            .is_err()
        {
            self.preview_warning_active = false;
            self.status_message = Some("Canvas viewport update was rejected".to_owned());
        }
        self.refresh_canvas_pointer_status();
    }

    fn rendered_document_rect(&self) -> Option<[f32; 4]> {
        let canvas = self.document_runtime.as_ref()?.view().canvas();
        if self.crop_preview_pixels().is_none()
            && let Some(crop) = self.ink.published_crop
        {
            return Some(ink::screen_rect(canvas, crop));
        }
        if self.crop_preview_pixels().is_none()
            && let Some(runtime) = &self.document_runtime
            && runtime.canvas_bounds() != runtime.editor().document().crop()
        {
            return Some(ink::screen_rect(canvas, runtime.editor().document().crop()));
        }
        let viewport = canvas.viewport();
        let rendered = canvas.rendered_document_rect();
        Some([
            ui_scalar(rendered.left() - viewport.left()),
            ui_scalar(rendered.top() - viewport.top()),
            ui_scalar(rendered.size().width()),
            ui_scalar(rendered.size().height()),
        ])
    }

    fn canvas_viewport_size(&self) -> Option<[f32; 2]> {
        let canvas = self.document_runtime.as_ref()?.view().canvas();
        let viewport = canvas.viewport();
        Some([
            ui_scalar(viewport.size().width()),
            ui_scalar(viewport.size().height()),
        ])
    }

    pub fn attach_intent_sender(&mut self, sender: Sender<UiIntent>) {
        self.intent_sender = Some(sender);
    }

    /// Exposes recording controls when a desktop host supplies a real recording pipeline.
    #[must_use]
    pub fn with_recording_available(mut self) -> Self {
        self.recording_available = true;
        self
    }

    pub fn detach_intent_sender(&mut self) {
        self.intent_sender = None;
    }

    /// Applies an immutable broker-owned snapshot without touching the document or history.
    pub fn apply_preferences(&mut self, preferences: &UserPreferences) {
        self.settings_preferences = preferences.clone();
        if preferences.editor.drawing_tool_behavior != DrawingToolBehavior::Smart {
            self.resume_annotation_tool = None;
        }
        self.theme_mode = match preferences.appearance.theme {
            ThemePreference::System => ThemeMode::System,
            ThemePreference::Dark => ThemeMode::Dark,
            ThemePreference::Light => ThemeMode::Light,
        };
        self.workspace_mode = preferences.editor.workspace_mode;
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime
                .view_mut()
                .set_brush(false, preferences.editor.pen.brush());
            runtime
                .view_mut()
                .set_canvas_focus(preferences.editor.canvas_focus_on_open);
        } else {
            self.canvas_focus = preferences.editor.canvas_focus_on_open;
        }
        self.snap = preferences.editor.snap.clone();
        self.capture_mode = match preferences.capture.default_media {
            runeshot_app::CaptureMediaPreference::Image => CaptureMode::Image,
            runeshot_app::CaptureMediaPreference::Video => CaptureMode::Video,
        };
        self.selection_mode = match preferences.capture.default_target {
            runeshot_app::CaptureTargetPreference::Region => SelectionMode::Region,
            runeshot_app::CaptureTargetPreference::Window => SelectionMode::Window,
            runeshot_app::CaptureTargetPreference::Display
            | runeshot_app::CaptureTargetPreference::FullDesktop => SelectionMode::Fullscreen,
        };
    }

    /// Synchronizes app settings without resetting per-window editor or capture interaction state.
    pub fn sync_settings_preferences(&mut self, preferences: &UserPreferences) {
        if preferences.editor.drawing_tool_behavior != DrawingToolBehavior::Smart {
            self.resume_annotation_tool = None;
        }
        self.snap = preferences.editor.snap.clone();
        let previous = &self.settings_preferences.editor.pen;
        let pen = &preferences.editor.pen;
        if (previous.color, previous.width, previous.opacity) != (pen.color, pen.width, pen.opacity)
            && let Some(runtime) = self.document_runtime.as_mut()
        {
            runtime.view_mut().set_brush(false, pen.brush());
        }
        if preferences.capture.default_media != self.settings_preferences.capture.default_media {
            self.capture_mode = match preferences.capture.default_media {
                runeshot_app::CaptureMediaPreference::Image => CaptureMode::Image,
                runeshot_app::CaptureMediaPreference::Video => CaptureMode::Video,
            };
        }
        if preferences.capture.default_target != self.settings_preferences.capture.default_target {
            self.selection_mode = match preferences.capture.default_target {
                runeshot_app::CaptureTargetPreference::Region => SelectionMode::Region,
                runeshot_app::CaptureTargetPreference::Window => SelectionMode::Window,
                runeshot_app::CaptureTargetPreference::Display
                | runeshot_app::CaptureTargetPreference::FullDesktop => SelectionMode::Fullscreen,
            };
        }
        self.settings_preferences = preferences.clone();
    }

    pub fn set_launcher_settings_resize(&mut self, mut resize: impl FnMut(bool) + 'static) {
        // A tray request can open Settings before Rune creates (or recreates) the window.
        if self.settings_open {
            resize(true);
        }
        self.launcher_settings_resize = Some(LauncherSettingsResize(Box::new(resize)));
    }

    pub fn restore_launcher_window_size(&mut self) {
        if let Some(resize) = &mut self.launcher_settings_resize {
            (resize.0)(false);
        }
    }

    pub fn show_app_settings(&mut self) {
        self.dismiss_transient_surfaces();
        self.settings_return_focus = None;
        self.settings_smoothing_preview = None;
        self.settings_preview_duration = None;
        self.clear_shortcut_recording();
        self.settings_open = true;
        if let Some(resize) = &mut self.launcher_settings_resize {
            (resize.0)(true);
        }
        self.request_settings_devices();
    }

    fn request_settings_devices(&mut self) {
        self.send_intent(UiIntent::Settings(SettingsIntent::ListDevices {
            document_id: self.document_id,
        }));
    }

    pub fn set_settings_multiple_displays(&mut self, multiple: bool) {
        self.settings_multiple_displays = multiple;
    }

    pub fn set_settings_microphones(&mut self, microphones: Result<Vec<MicrophoneOption>, String>) {
        self.settings_microphones = Some(microphones);
    }

    pub fn set_settings_status(&mut self, message: Option<String>) {
        self.settings_status = message;
    }

    pub fn set_installed_version(&mut self, version: &'static str) {
        self.installed_version = version;
    }

    pub fn set_update_status(&mut self, status: UpdateStatus) {
        self.update_status = Some(status);
    }

    fn close_app_settings(&mut self, tx: &mut Tx) {
        self.settings_open = false;
        self.restore_launcher_window_size();
        self.settings_microphone_picker_open = false;
        self.settings_palette_editor = None;
        self.settings_smoothing_preview = None;
        self.settings_preview_duration = None;
        self.clear_shortcut_recording();
        tx.focus(
            self.settings_return_focus.take().unwrap_or("app-settings"),
            true,
        );
    }

    fn change_app_setting(&mut self, change: PreferenceChange) {
        let mut preferences = self.settings_preferences.clone();
        if !preferences.apply(change.clone()) {
            return;
        }
        match &change {
            PreferenceChange::SetTheme(theme) => {
                self.theme_mode = match theme {
                    ThemePreference::System => ThemeMode::System,
                    ThemePreference::Dark => ThemeMode::Dark,
                    ThemePreference::Light => ThemeMode::Light,
                };
            }
            PreferenceChange::SetWorkspaceMode(mode) => self.set_workspace_mode(*mode),
            _ => {}
        }
        self.sync_settings_preferences(&preferences);
        self.send_intent(UiIntent::Preference(change));
    }

    fn request_settings_folder(&self, output: SettingsOutput) {
        self.send_intent(UiIntent::Settings(SettingsIntent::ChooseFolder {
            output,
            document_id: self.document_id,
        }));
    }

    fn open_settings_folder(&self, output: SettingsOutput) {
        self.send_intent(UiIntent::Settings(SettingsIntent::OpenFolder {
            output,
            document_id: self.document_id,
        }));
    }

    /// Broker broadcast hook. Relayout changes only presentation state.
    pub fn set_workspace_mode(&mut self, mode: EditorWorkspaceMode) {
        self.dismiss_editor_overlay();
        self.workspace_mode = mode;
        self.status = match mode {
            EditorWorkspaceMode::Standard => "Standard workspace",
            EditorWorkspaceMode::Expert => "Expert workspace",
        };
    }

    pub fn show_preferences(&mut self) {
        self.show_app_settings();
    }

    fn open_editor_overlay(&mut self, surface: EditorMenu, invoker_key: impl Into<String>) {
        self.dismiss_inspector_drawer();
        self.editor_overlay = Some(EditorOverlayState {
            surface,
            invoker_key: invoker_key.into(),
        });
    }

    fn dismiss_editor_overlay(&mut self) {
        self.editor_overlay = None;
    }

    fn editor_overlay_surface_is_open(&self, surface: EditorMenu) -> bool {
        self.editor_overlay
            .as_ref()
            .is_some_and(|overlay| overlay.surface == surface)
    }

    fn open_inspector_drawer(&mut self, invoker_key: impl Into<String>) {
        self.dismiss_editor_overlay();
        self.inspector_drawer = Some(InspectorDrawerState {
            invoker_key: invoker_key.into(),
        });
        self.status = "Inspector drawer opened";
    }

    fn dismiss_inspector_drawer(&mut self) {
        self.inspector_drawer = None;
    }

    fn inspector_drawer_is_open(&self) -> bool {
        self.inspector_drawer.is_some()
    }

    fn toggle_inspector_for_layout(&mut self, layout: ResponsiveLayout, invoker_key: &'static str) {
        if matches!(layout.width_tier, WidthTier::Overlay) {
            if self.inspector_drawer_is_open() {
                self.dismiss_inspector_drawer();
            } else {
                self.open_inspector_drawer(invoker_key);
            }
        } else {
            self.set_inspector_collapsed(!self.inspector_is_collapsed());
        }
    }

    fn inspector_toggle_key(&self) -> &'static str {
        match self.workspace_mode {
            EditorWorkspaceMode::Standard => "toggle-inspector",
            EditorWorkspaceMode::Expert => "expert-toggle-inspector",
        }
    }

    fn focus_docked_inspector(&self, tx: &mut Tx) {
        let key = if self.inspector_is_collapsed() || self.canvas_focus_enabled() {
            "capture-canvas"
        } else {
            match self.inspector_tab_value() {
                InspectorTab::Style => "tab-style",
                InspectorTab::Layers => "tab-layers",
                InspectorTab::History => "tab-history",
            }
        };
        tx.focus(key, true);
    }

    fn toggle_inspector_from_keyboard(&mut self) {
        if self.inspector_drawer_is_open() {
            self.dismiss_inspector_drawer();
        } else if self.inspector_uses_drawer && !self.canvas_focus_enabled() {
            self.open_inspector_drawer(self.inspector_toggle_key());
        } else {
            self.set_inspector_collapsed(!self.inspector_is_collapsed());
        }
    }

    fn dismiss_transient_surfaces(&mut self) {
        self.cancel_canvas_drafts();
        self.dismiss_editor_overlay();
        self.dismiss_inspector_drawer();
        self.cancel_canvas_space_pan();
    }

    fn remember_group_tool(&mut self, tool: EditorTool) {
        match tool {
            EditorTool::Line
            | EditorTool::Rectangle
            | EditorTool::RoundedRectangle
            | EditorTool::Ellipse => {
                self.last_shape = Some(tool);
            }
            EditorTool::Blur | EditorTool::Pixelate | EditorTool::Redact => {
                self.last_effect = Some(tool);
            }
            _ => {}
        }
    }

    fn activate_tool(&mut self, tool: EditorTool) {
        self.finish_text();
        self.cancel_canvas_drafts();
        self.cancel_canvas_space_pan();
        self.resume_annotation_tool = None;
        self.remember_group_tool(tool);
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime.view_mut().set_active_tool(tool.into());
        } else {
            self.active_tool = tool;
        }
        self.status = "Tool selected";
        if tool == EditorTool::Crop {
            self.begin_crop_view();
        } else if tool == EditorTool::Eraser {
            self.refresh_eraser_hover();
        }
    }

    fn toggle_canvas_focus(&mut self) -> bool {
        let enabled = !self.canvas_focus_enabled();
        if enabled {
            self.dismiss_transient_surfaces();
            self.canvas_focus_restore = Some(CanvasFocusRestore {
                inspector_collapsed: self.inspector_is_collapsed(),
            });
        }
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime.view_mut().set_canvas_focus(enabled);
        } else {
            self.canvas_focus = enabled;
        }
        if !enabled && let Some(restore) = self.canvas_focus_restore.take() {
            self.set_inspector_collapsed(restore.inspector_collapsed);
        }
        self.status = if enabled {
            "Canvas focus enabled"
        } else {
            "Workspace chrome restored"
        };
        enabled
    }

    fn select_inspector_tab(&mut self, tab: InspectorTab) {
        if let Some(runtime) = self.document_runtime.as_mut() {
            runtime
                .view_mut()
                .inspector_mut()
                .set_active_tab(tab.into());
        } else {
            self.inspector_tab = tab;
        }
        self.set_inspector_collapsed(false);
    }

    fn inspector_section_is_collapsed(&self, section: DocumentInspectorSection) -> bool {
        self.document_runtime
            .as_ref()
            .is_some_and(|runtime| runtime.view().inspector().is_section_collapsed(section))
    }

    fn toggle_inspector_section(&mut self, section: DocumentInspectorSection) {
        let Some(runtime) = self.document_runtime.as_mut() else {
            return;
        };
        let collapsed = runtime.view_mut().inspector_mut().toggle_section(section);
        self.status = if collapsed {
            "Inspector section collapsed"
        } else {
            "Inspector section expanded"
        };
    }

    fn toggle_snap(&mut self, flag: SnapFlag) {
        let value = match flag {
            SnapFlag::Pixels => &mut self.snap.pixels,
            SnapFlag::Grid => &mut self.snap.grid,
            SnapFlag::Guides => &mut self.snap.guides,
            SnapFlag::Bounds => &mut self.snap.bounds,
            SnapFlag::Centers => &mut self.snap.centers,
            SnapFlag::Endpoints => &mut self.snap.endpoints,
            SnapFlag::EqualSpacing => &mut self.snap.equal_spacing,
        };
        *value = !*value;
        self.change_app_setting(PreferenceChange::SetSnap(self.snap.clone()));
        self.status = "Snapping preference changed";
    }

    fn send_intent(&self, intent: UiIntent) {
        if let Some(sender) = &self.intent_sender {
            let _disconnected = sender.send(intent);
        }
    }

    pub fn enable_capture_autosave(&mut self, edits: AutosaveEdits) {
        self.autosave_edits = Some(edits);
    }

    pub fn document_output_snapshot(
        &self,
        runtime: &DocumentRuntime,
    ) -> runeshot_app::DocumentRenderSnapshot {
        runtime
            .render_snapshot()
            .with_canvas_fill(canvas_fill(self.theme_mode.resolve(self.system_dark.get())))
    }

    fn send_document_runtime_summary(&self, summary: DocumentRuntimeSummary) {
        if let (Some(edits), Some(runtime)) = (&self.autosave_edits, &self.document_runtime) {
            edits.replace(self.document_output_snapshot(runtime));
        }
        self.send_intent(UiIntent::DocumentRuntimeChanged {
            document_id: summary.token().document_id,
            preview_current: self.has_current_document_preview(summary.token()),
            summary,
        });
    }

    /// Completes a successful atomic save without allowing stale work to clear newer edits.
    /// The returned summary must be mirrored by the document broker.
    pub fn complete_document_save(
        &mut self,
        token: DocumentOperationToken,
        saved_status: String,
    ) -> Option<DocumentRuntimeSummary> {
        let runtime = self.document_runtime.as_mut()?;
        let saved_current = runtime.mark_saved(token);
        let summary = runtime.summary();
        self.set_status(if saved_current {
            saved_status
        } else {
            format!("{saved_status}; newer edits remain unsaved")
        });
        if saved_current && self.capture_prompt == Some(CapturePrompt::SaveRequested) {
            self.capture_prompt = None;
            self.start_capture(CaptureMode::Image);
        }
        Some(summary)
    }

    /// Releases the document's Rune pixel reference and informs the resident broker.
    pub fn notify_document_closed(&mut self) {
        let Some(document_id) = self.document_id else {
            return;
        };
        self.captured_pixels = None;
        self.ink = ink::InkState::default();
        self.document_runtime = None;
        self.canvas_pointer_viewport = None;
        self.canvas_pointer_status = None;
        self.dismiss_transient_surfaces();
        self.send_intent(UiIntent::Document {
            document_id,
            intent: EditorIntent::Close,
        });
    }

    pub fn set_document_title(&mut self, title: impl Into<String>) {
        self.document_title = title.into();
    }

    pub fn show_launcher(&mut self) {
        self.settings_open = false;
        self.restore_launcher_window_size();
        self.settings_microphone_picker_open = false;
        self.show_empty();
    }

    pub fn show_empty(&mut self) {
        self.dismiss_transient_surfaces();
        self.canvas_pointer_viewport = None;
        self.canvas_pointer_status = None;
        self.workspace = WorkspaceState::Empty;
        self.status = "Ready for a new capture";
    }

    pub fn show_capturing(&mut self) {
        self.dismiss_transient_surfaces();
        self.canvas_pointer_viewport = None;
        self.canvas_pointer_status = None;
        self.workspace = WorkspaceState::Capturing;
        self.status = "Capture in progress";
    }

    pub fn show_editor(&mut self) {
        self.dismiss_transient_surfaces();
        self.workspace = WorkspaceState::Editing;
        self.status = "Capture ready to annotate";
    }

    pub fn set_capture_pixels(&mut self, pixels: Pixels) {
        self.captured_pixels = Some(pixels);
        self.reset_capture_preview();
        self.error_message = None;
        self.show_editor();
    }

    pub fn clear_capture_pixels(&mut self) {
        self.captured_pixels = None;
        self.ink = ink::InkState::default();
        self.show_empty();
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.preview_warning_active = false;
        self.status_message = Some(message.into());
        self.error_message = None;
    }

    pub fn begin_image_export(&mut self) -> Option<runeshot_app::DocumentRenderSnapshot> {
        if self.export_dialog_open {
            return None;
        }
        let snapshot = self.document_output_snapshot(self.document_runtime()?);
        self.export_dialog_open = true;
        Some(snapshot)
    }

    pub fn finish_image_export(&mut self, message: impl Into<String>) {
        self.export_dialog_open = false;
        self.set_status(message);
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.preview_warning_active = false;
        let message = message.into();
        self.status_message = Some(format!("Capture failed: {message}"));
        self.error_message = Some(message);
        self.dismiss_editor_overlay();
        if self.document_id.is_none() {
            self.workspace = WorkspaceState::Empty;
        }
    }

    /// Applies or clears a renderer warning without erasing newer unrelated status ownership.
    pub fn apply_preview_warning(&mut self, warning: Option<String>) {
        match warning {
            Some(warning) => {
                self.status_message = Some(warning);
                self.error_message = None;
                self.preview_warning_active = true;
            }
            None if self.preview_warning_active => {
                self.status_message = None;
                self.preview_warning_active = false;
            }
            None => {}
        }
    }

    pub fn clear_error(&mut self) {
        self.error_message = None;
    }

    fn status_text(&self) -> &str {
        self.status_message.as_deref().unwrap_or(self.status)
    }

    pub fn take_capture_intent(&mut self) -> Option<CaptureIntent> {
        self.last_capture_intent.take()
    }

    pub fn take_editor_intent(&mut self) -> Option<EditorIntent> {
        self.last_editor_intent.take()
    }

    pub fn new_screenshot(&mut self) {
        if self.document_id.is_some() && self.editor_is_dirty() {
            self.capture_prompt = Some(CapturePrompt::Choose);
        } else {
            self.start_capture(CaptureMode::Image);
        }
    }

    fn new_recording(&mut self) {
        if self.recording_available {
            self.start_capture(CaptureMode::Video);
        }
    }

    pub fn begin_capture(&mut self) {
        self.start_capture(self.capture_mode);
    }

    fn start_capture(&mut self, mode: CaptureMode) {
        self.capture_requests = self.capture_requests.saturating_add(1);
        self.settings_open = false;
        self.restore_launcher_window_size();
        self.dismiss_editor_overlay();
        let intent = CaptureIntent::Begin {
            capture_mode: mode,
            selection_mode: self.selection_mode,
            countdown_enabled: self.countdown_enabled,
        };
        self.last_capture_intent = Some(intent);
        self.send_intent(UiIntent::Capture(intent));
        self.status = if mode == CaptureMode::Video {
            "Recording requested"
        } else {
            self.selection_outcome = SelectionOutcome::Editing;
            self.drag_origin = None;
            "Capture overlay requested"
        };
        self.preview_warning_active = false;
        self.status_message = None;
        self.error_message = None;
    }

    fn emit_editor(&mut self, intent: EditorIntent, status: &'static str) {
        self.last_editor_intent = Some(intent);
        if let Some(document_id) = self.document_id {
            self.send_intent(UiIntent::Document {
                document_id,
                intent,
            });
        } else {
            self.send_intent(UiIntent::Editor(intent));
        }
        self.status = status;
    }

    fn emit_capture(&mut self, intent: CaptureIntent, status: &'static str) {
        self.last_capture_intent = Some(intent);
        self.send_intent(UiIntent::Capture(intent));
        self.status = status;
    }

    fn reset_selection(&mut self) {
        self.selection = default_selection();
        self.selection_outcome = SelectionOutcome::Editing;
        self.active_handle = None;
        self.drag_origin = None;
        self.status = "Adjust the capture region";
    }

    fn begin_selection_gesture(&mut self, handle: Option<SelectionHandle>) {
        self.drag_origin = Some(self.selection);
        self.active_handle = handle;
        self.selection_outcome = SelectionOutcome::Editing;
    }

    fn drag_selection(&mut self, drag: &Drag) {
        if drag.phase == Phase::Down {
            self.begin_selection_gesture(None);
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        if drag.phase == Phase::Up && drag.cancelled() {
            self.selection = origin;
            self.status = "Selection move cancelled";
        } else {
            let mut next = origin;
            let delta = Vector::new(f64::from(drag.dx), f64::from(drag.dy))
                .expect("Rune drag coordinates are finite");
            next.move_by(delta);
            self.selection = next;
            self.status = "Capture region moved";
        }
        if drag.phase == Phase::Up {
            self.drag_origin = None;
        }
    }

    fn drag_handle(&mut self, handle: SelectionHandle, drag: &Drag, tx: &Tx) {
        if drag.phase == Phase::Down {
            self.begin_selection_gesture(Some(handle));
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        if drag.phase == Phase::Up && drag.cancelled() {
            self.selection = origin;
            self.status = "Selection resize cancelled";
        } else {
            let mut next = origin;
            let delta = Vector::new(f64::from(drag.dx), f64::from(drag.dy))
                .expect("Rune drag coordinates are finite");
            let mods = tx.mods();
            next.resize_by(
                handle,
                delta,
                ResizeConstraints {
                    lock_aspect: mods.shift,
                    from_center: mods.alt,
                },
            );
            self.selection = next;
            self.status = "Capture region resized";
        }
        if drag.phase == Phase::Up {
            self.drag_origin = None;
        }
    }

    fn nudge_selection(&mut self, event: &KeyEvent) -> bool {
        let direction = match event.key {
            Key::Left => Direction::Left,
            Key::Right => Direction::Right,
            Key::Up => Direction::Up,
            Key::Down => Direction::Down,
            _ => return false,
        };
        let amount = if event.mods.shift { 10.0 } else { 1.0 };
        let changed = if event.mods.alt {
            self.selection
                .nudge_handle(
                    self.active_handle.unwrap_or(SelectionHandle::SouthEast),
                    direction,
                    amount,
                    ResizeConstraints::default(),
                )
                .expect("fixed nudge amount is valid")
        } else {
            self.selection
                .nudge(direction, amount)
                .expect("fixed nudge amount is valid")
        };
        if changed {
            self.selection_outcome = SelectionOutcome::Editing;
            self.status = if event.mods.alt {
                "Capture region resized with keyboard"
            } else {
                "Capture region moved with keyboard"
            };
        }
        true
    }

    fn selection_key(&mut self, event: &KeyEvent) -> bool {
        match event.key {
            Key::Enter => {
                self.selection_outcome = SelectionOutcome::Confirmed;
                self.emit_capture(CaptureIntent::ConfirmSelection, "Capture region confirmed");
                true
            }
            Key::Escape => {
                self.selection_outcome = SelectionOutcome::Cancelled;
                self.emit_capture(CaptureIntent::CancelSelection, "Capture cancelled");
                true
            }
            _ => self.nudge_selection(event),
        }
    }

    fn handle_key(&mut self, handle: SelectionHandle, event: &KeyEvent) -> bool {
        let direction = match event.key {
            Key::Left => Direction::Left,
            Key::Right => Direction::Right,
            Key::Up => Direction::Up,
            Key::Down => Direction::Down,
            Key::Enter | Key::Escape => return self.selection_key(event),
            _ => return false,
        };
        let amount = if event.mods.shift { 10.0 } else { 1.0 };
        self.active_handle = Some(handle);
        let changed = self
            .selection
            .nudge_handle(
                handle,
                direction,
                amount,
                ResizeConstraints {
                    // Shift is the documented ten-pixel keyboard step. Aspect locking is a
                    // pointer-drag modifier; combining both here would make Alt+Shift+Arrow
                    // unexpectedly resize the companion axis.
                    lock_aspect: false,
                    from_center: event.mods.alt,
                },
            )
            .expect("fixed nudge amount is valid");
        if changed {
            self.selection_outcome = SelectionOutcome::Editing;
            self.status = "Resize handle adjusted with keyboard";
        }
        true
    }
}

fn separator(palette: &Palette, height: f32) -> El {
    el().w(1.0)
        .h(height)
        .fill(palette.border.alpha(0.65))
        .a11y_hidden()
}

fn decorative_shadow(element: El, palette: &Palette, y: f32, blur: f32) -> El {
    if palette.high_contrast {
        element
    } else {
        element.shadow(y, blur, palette.shadow)
    }
}

#[derive(Clone, Copy)]
struct IconButtonState {
    selected: bool,
    checked: Option<bool>,
}

impl IconButtonState {
    const fn command(selected: bool) -> Self {
        Self {
            selected,
            checked: None,
        }
    }

    const fn toggle(selected: bool) -> Self {
        Self {
            selected,
            checked: Some(selected),
        }
    }
}

fn rune_icon_button(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    icon_kind: Icon,
    state: IconButtonState,
    enabled: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    rune_icon_control(palette, key, label, icon_kind, state, enabled).on_press(on_press)
}

fn rune_icon_control(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    icon_kind: Icon,
    state: IconButtonState,
    enabled: bool,
) -> El {
    let IconButtonState { selected, checked } = state;
    let ink = if enabled {
        if selected {
            palette.accent_text
        } else if palette.high_contrast {
            palette.control_text
        } else {
            palette.muted
        }
    } else {
        palette.disabled
    };
    let button = col()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(enabled)
        .focus_selected(selected)
        .cursor(Cursor::Pointer)
        .size(34.0, 34.0)
        .center()
        .radius(6.0)
        .fill(if selected {
            palette.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if selected {
                palette.border_strong
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(palette.surface_hover)
        .press(palette.accent_soft)
        .disabled(!enabled)
        .child(icon(icon_kind, ink))
        .child(
            el().w(18.0)
                .h(2.0)
                .radius(1.0)
                .fill(if selected {
                    palette.active_mark
                } else {
                    Color::TRANSPARENT
                })
                .a11y_hidden(),
        );
    let button = match checked {
        Some(checked) => button.checked(checked),
        None => button,
    };
    match key {
        "new-capture-editor" | "expert-new-capture" => {
            button.shortcut_hint("Ctrl+N").help_keys(["Ctrl", "N"])
        }
        "copy" | "expert-copy" => button.shortcut_hint("Ctrl+C").help_keys(["Ctrl", "C"]),
        "save" | "expert-save" => button.shortcut_hint("Ctrl+S").help_keys(["Ctrl", "S"]),
        "app-settings" => button.no_focus_ring(),
        "fit-canvas" => button.shortcut_hint("Ctrl+0").help_keys(["Ctrl", "0"]),
        "zoom-in" => button.shortcut_hint("Ctrl++").help_keys(["Ctrl", "+"]),
        "zoom-out" => button.shortcut_hint("Ctrl+-").help_keys(["Ctrl", "-"]),
        _ => button,
    }
}

#[derive(Clone, Copy)]
struct SplitButtonState {
    selected: bool,
    checked: Option<bool>,
    menu_open: bool,
}

type SplitMenuHandler = Rc<dyn Fn(&mut State, String)>;

impl SplitButtonState {
    const fn selectable(selected: bool, menu_open: bool) -> Self {
        Self {
            selected,
            checked: Some(selected),
            menu_open,
        }
    }
}

fn split_button(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    (primary_label, icon_kind): (&'static str, Icon),
    state: SplitButtonState,
    on_primary: impl Fn(&mut State) + 'static,
    on_menu: impl Fn(&mut State, String) + 'static,
) -> El {
    let primary_key = format!("{key}-primary");
    let menu_key = format!("{key}-menu");
    let on_menu: SplitMenuHandler = Rc::new(on_menu);
    let primary_alt_menu = Rc::clone(&on_menu);
    let primary_invoker = primary_key.clone();
    // Rune paints borders inside the box without reserving layout space for them.
    let border_width = 1.0;
    let inner_radius = 6.0 - border_width;
    let primary = row()
        .key(primary_key)
        .role("button")
        .label(primary_label)
        .help(primary_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(38.0 - border_width)
        .h_full()
        .corners([inner_radius, 0.0, 0.0, inner_radius])
        .focus_ring(2.0, -2.0, palette.accent)
        .center()
        .fill(if state.selected {
            palette.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .hover(palette.surface_hover)
        .child(icon(icon_kind, palette.control_text))
        .on_press(on_primary)
        .on_key(move |s: &mut State, event, _| {
            if event.key == Key::Down && event.mods.alt {
                primary_alt_menu(s, primary_invoker.clone());
                true
            } else {
                false
            }
        });
    let primary = match state.checked {
        Some(checked) => primary.checked(checked),
        None => primary,
    };
    row()
        .key(key)
        .role("group")
        .label(format!("{label} split button"))
        .size(58.0, 33.0)
        .padding(border_width)
        .radius(6.0)
        .clip_rounded(6.0)
        .border(
            border_width,
            if state.selected {
                palette.border_strong
            } else {
                palette.border
            },
        )
        .child(primary)
        .child({
            let menu_click = Rc::clone(&on_menu);
            let menu_alt = Rc::clone(&on_menu);
            let click_invoker = menu_key.clone();
            let alt_invoker = menu_key.clone();
            col()
                .key(menu_key)
                .role("button")
                .label(format!("Open {label} menu"))
                .help(format!("Open {label} menu"))
                .expanded(state.menu_open)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w(20.0 - border_width)
                .h_full()
                .corners([0.0, inner_radius, inner_radius, 0.0])
                .focus_ring(2.0, -2.0, palette.accent)
                .center()
                .hover(palette.surface_hover)
                .child(
                    icon(
                        Icon::ChevronDown,
                        if palette.high_contrast {
                            palette.control_text
                        } else {
                            palette.muted
                        },
                    )
                    .size(12.0, 12.0),
                )
                .on_press(move |s| menu_click(s, click_invoker.clone()))
                .on_key(move |s: &mut State, event, _| {
                    if event.key == Key::Down && event.mods.alt {
                        menu_alt(s, alt_invoker.clone());
                        true
                    } else {
                        false
                    }
                })
        })
}

fn menu_row(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    icon_kind: Icon,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    menu_item(palette, key, label, icon_kind, true).on_press(on_press)
}

fn menu_item(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    icon_kind: Icon,
    enabled: bool,
) -> El {
    row()
        .key(key)
        .transition(Transition::none())
        .role("menuitem")
        .label(label)
        .help(label)
        .focusable(enabled)
        .disabled(!enabled)
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .w_full()
        .h(row_height(34.0, palette.label(), 12.0))
        .px(9.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .hover(palette.surface_hover)
        .child(icon(
            icon_kind,
            if enabled {
                palette.muted
            } else {
                palette.disabled
            },
        ))
        .child(text(label).font(palette.label()).color(if enabled {
            palette.control_text
        } else {
            palette.disabled
        }))
}

fn rune_field(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    value: &str,
    mixed: bool,
) -> El {
    col()
        .key(key)
        .role("textbox")
        .label(label)
        .description(if mixed {
            "Mixed values; editing is unavailable"
        } else {
            "Read-only value; editing is unavailable"
        })
        .disabled(true)
        .w_full()
        .gap(4.0)
        .child(text(label).font(palette.label()).color(palette.disabled))
        .child(
            row()
                .w_full()
                .h(row_height(32.0, palette.body(), 8.0))
                .px(9.0)
                .center_y()
                .radius(6.0)
                .fill(palette.surface)
                .border(1.0, palette.border)
                .child(
                    text(if mixed { "Mixed" } else { value })
                        .font(palette.body())
                        .color(palette.disabled),
                ),
        )
}

fn rune_slider(palette: &Palette, key: &'static str, label: &'static str, value: u8) -> El {
    col()
        .key(key)
        .role("slider")
        .label(label)
        .description(format!("{value} percent; editing is unavailable"))
        .disabled(true)
        .w_full()
        .gap(5.0)
        .child(property_row(palette, label, format!("{value}%")))
        .child(
            el().w_full()
                .h(4.0)
                .radius(2.0)
                .fill(palette.accent_soft)
                .child(
                    el().w_frac(f32::from(value) / 100.0)
                        .h(4.0)
                        .radius(2.0)
                        .fill(palette.accent),
                ),
        )
}

fn inspector_section(
    palette: &Palette,
    key: &'static str,
    title: &'static str,
    summary: impl Into<String>,
    section: DocumentInspectorSection,
    collapsed: bool,
    body: El,
) -> El {
    let summary = summary.into();
    let mut heading = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(title)
            .font(palette.heading())
            .color(palette.control_text),
    );
    let mut min_height = palette.heading().line_px() + 8.0;
    let mut header = row()
        .key(format!("{key}-header"))
        .role("button")
        .label(format!("{title} inspector section"))
        .help(if collapsed {
            format!("Expand {title} inspector section")
        } else {
            format!("Collapse {title} inspector section")
        })
        .expanded(!collapsed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .px(4.0)
        .gap(PANEL_GAP)
        .center_y()
        .radius(6.0)
        .hover(palette.surface_hover)
        .child(
            icon(Icon::ChevronDown, palette.control_text)
                .rotate(if collapsed {
                    -std::f32::consts::FRAC_PI_2
                } else {
                    0.0
                })
                .instant_changes()
                .a11y_hidden(),
        );
    if !summary.is_empty() {
        header = header.description(summary.clone());
        heading = heading.child(
            text(summary)
                .key(format!("{key}-summary"))
                .font(palette.label())
                .color(palette.muted),
        );
        min_height += palette.label().line_px();
    }
    let header = header
        .min_h(min_height)
        .child(heading)
        .on_press(move |state: &mut State| state.toggle_inspector_section(section));
    let section = col()
        .key(key)
        .role("group")
        .label(title)
        .w_full()
        .gap(PANEL_GAP)
        .padding(PANEL_GAP)
        .radius(8.0)
        .fill(palette.surface)
        .border(1.0, palette.border)
        .child(header);
    if collapsed {
        section
    } else {
        section.child(col().key(format!("{key}-body")).w_full().child(body))
    }
}

fn layer_row(palette: &Palette, key: &'static str, label: &'static str, selected: bool) -> El {
    row()
        .key(key)
        .role("option")
        .label(label)
        .checked(selected)
        .focusable(true)
        .w_full()
        .h(row_height(36.0, palette.label(), 10.0))
        .px(7.0)
        .gap(7.0)
        .center_y()
        .radius(6.0)
        .fill(if selected {
            palette.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(
            if selected { 2.0 } else { 1.0 },
            if selected {
                palette.border_strong
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(palette.surface_hover)
        .child(icon(
            Icon::Visible,
            if selected {
                palette.accent_text
            } else {
                palette.muted
            },
        ))
        .child(icon(
            Icon::Arrow,
            if selected {
                palette.accent_text
            } else {
                palette.control_text
            },
        ))
        .child(text(label).font(palette.label()).color(if selected {
            palette.accent_text
        } else {
            palette.control_text
        }))
        .child(el().grow(1.0))
        .child(icon(
            Icon::Unlocked,
            if selected {
                palette.accent_text
            } else {
                palette.muted
            },
        ))
}

fn rune_tooltip(control: El, text: &'static str) -> El {
    control.help(text)
}

fn rune_tabs(palette: &Palette, active: InspectorTab) -> El {
    let tab = |key: &'static str, label: &'static str, value: InspectorTab, icon_kind: Icon| {
        let selected = active == value;
        rune_tooltip(
            row()
                .key(key)
                .role("tab")
                .label(label)
                .checked(selected)
                .focusable(true)
                .focus_selected(selected)
                .h(34.0)
                .px(8.0)
                .gap(5.0)
                .center_y()
                .radius(6.0)
                .fill(if selected {
                    palette.accent_soft
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    if selected { 2.0 } else { 1.0 },
                    if selected {
                        palette.border_strong
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(palette.surface_hover)
                .child(icon(
                    icon_kind,
                    if selected {
                        palette.accent_text
                    } else {
                        palette.muted
                    },
                ))
                .children(palette.show_secondary.then(|| {
                    text(label).font(palette.label()).color(if selected {
                        palette.accent_text
                    } else {
                        palette.muted
                    })
                }))
                .on_press(move |s: &mut State| s.select_inspector_tab(value)),
            label,
        )
    };
    row()
        .key("inspector-tabs")
        .role("tablist")
        .label("Inspector tabs")
        .w_full()
        .h(38.0)
        .gap(2.0)
        .child(tab("tab-style", "Style", InspectorTab::Style, Icon::Style))
        .child(tab(
            "tab-layers",
            "Layers",
            InspectorTab::Layers,
            Icon::Layers,
        ))
        .child(tab(
            "tab-history",
            "History",
            InspectorTab::History,
            Icon::History,
        ))
}

fn snap_toggle(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    enabled: bool,
    flag: SnapFlag,
    icon_kind: Icon,
) -> El {
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .help(label)
        .checked(enabled)
        .focusable(true)
        .w_full()
        .h(row_height(32.0, palette.label(), 8.0))
        .px(7.0)
        .gap(7.0)
        .center_y()
        .radius(6.0)
        .fill(if enabled {
            palette.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(
            if enabled { 2.0 } else { 1.0 },
            if enabled {
                palette.border_strong
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(palette.surface_hover)
        .child(icon(
            icon_kind,
            if enabled {
                palette.accent_text
            } else {
                palette.muted
            },
        ))
        .child(text(label).font(palette.label()).color(if enabled {
            palette.accent_text
        } else {
            palette.control_text
        }))
        .child(el().grow(1.0))
        .child(
            el().size(14.0, 14.0)
                .center()
                .radius(4.0)
                .border(1.0, palette.border_strong)
                .fill(if enabled {
                    palette.accent
                } else {
                    Color::TRANSPARENT
                })
                .children(
                    enabled.then(|| icon(Icon::Confirm, palette.accent_text).size(12.0, 12.0)),
                )
                .a11y_hidden(),
        )
        .on_press(move |s: &mut State| s.toggle_snap(flag))
}

fn selection_segment(
    palette: &Palette,
    state: &State,
    mode: SelectionMode,
    key: &'static str,
    icon_kind: Icon,
) -> El {
    let selected = state.selection_mode == mode;
    let visible = match mode {
        SelectionMode::Region => "Region",
        SelectionMode::Window => "Window",
        SelectionMode::Fullscreen => "Display",
    };
    let ink = if selected {
        palette.accent_text
    } else {
        palette.muted
    };
    row()
        .key(key)
        .role("radio")
        .label(mode.label())
        .checked(selected)
        .focusable(true)
        .focus_selected(selected)
        .cursor(Cursor::Pointer)
        .min_h(40.0)
        .px(12.0)
        .gap(8.0)
        .center()
        .radius(7.0)
        .fill(if selected {
            palette.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(
            if selected { 2.0 } else { 1.0 },
            if selected {
                palette.border
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(palette.surface_hover)
        .child(icon(icon_kind, ink))
        .child(text(visible).font(palette.label()).color(ink).a11y_hidden())
        .on_press(move |s: &mut State| {
            s.selection_mode = mode;
            s.send_intent(UiIntent::SetSelectionMode(mode));
            s.status = match mode {
                SelectionMode::Region => "Region selection enabled",
                SelectionMode::Window => "Window selection enabled",
                SelectionMode::Fullscreen => "Full-screen selection enabled",
            };
        })
}

fn launcher_action(
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    glyph: Icon,
    primary: bool,
) -> El {
    let ink = if primary {
        palette.text_on_accent()
    } else {
        palette.control_text
    };
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(48.0)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .fill(if primary {
            palette.accent
        } else {
            palette.surface
        })
        .hover(if primary {
            palette.accent.mix(ink, 0.12)
        } else {
            palette.surface_hover
        })
        .child(icon(glyph, ink))
        .child(text(label).font(palette.title()).color(ink))
}

fn landing(state: &State, palette: &Palette) -> El {
    col()
        .key("empty-state")
        .role("group")
        .label("Capture menu")
        .w_full()
        .max_w(480.0)
        .gap(8.0)
        .padding(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Capture")
                        .role("heading")
                        .font(palette.heading())
                        .color(palette.text),
                )
                .child(el().grow(1.0))
                .child(settings::entry_button(palette)),
        )
        .child(
            row()
                .key("capture-controls")
                .role("radiogroup")
                .label("Capture area")
                .gap(3.0)
                .child(selection_segment(
                    palette,
                    state,
                    SelectionMode::Region,
                    "selection-region",
                    Icon::Region,
                ))
                .child(selection_segment(
                    palette,
                    state,
                    SelectionMode::Window,
                    "selection-window",
                    Icon::Window,
                ))
                .child(selection_segment(
                    palette,
                    state,
                    SelectionMode::Fullscreen,
                    "selection-fullscreen",
                    Icon::Display,
                )),
        )
        .child(
            launcher_action(palette, "new-capture", "New screenshot", Icon::Photo, true)
                .shortcut_hint("Ctrl+N")
                .on_press(State::new_screenshot),
        )
        .child(
            launcher_action(
                palette,
                "new-recording",
                "New recording",
                Icon::ScreenRec,
                false,
            )
            .disabled(!state.recording_available)
            .focusable(state.recording_available)
            .on_press(State::new_recording),
        )
}

fn inspector_toggle(
    state: &State,
    palette: &Palette,
    key: &'static str,
    layout: ResponsiveLayout,
) -> El {
    let drawer = matches!(layout.width_tier, WidthTier::Overlay);
    let open = if drawer {
        state.inspector_drawer_is_open()
    } else {
        !state.inspector_is_collapsed()
    };
    rune_icon_button(
        palette,
        key,
        if open {
            "Close inspector"
        } else {
            "Open inspector"
        },
        Icon::Collapse,
        IconButtonState::command(false),
        true,
        move |s| s.toggle_inspector_for_layout(layout, key),
    )
    .checked(open)
    .help("Toggle inspector")
    .help_keys(["F4"])
    .shortcut_hint("F4")
}

fn editor_capture_actions(
    state: &State,
    palette: &Palette,
    screenshot_key: &'static str,
) -> [El; 2] {
    [
        rune_icon_button(
            palette,
            screenshot_key,
            "New capture",
            Icon::Photo,
            IconButtonState::command(false),
            true,
            State::new_screenshot,
        ),
        rune_icon_button(
            palette,
            "new-recording-editor",
            "New recording",
            Icon::ScreenRec,
            IconButtonState::command(false),
            state.recording_available,
            State::new_recording,
        ),
    ]
}

fn editor_menu_button(
    state: &State,
    palette: &Palette,
    key: &'static str,
    label: &'static str,
    icon: Icon,
    menu: EditorMenu,
) -> El {
    let open = state.editor_overlay_surface_is_open(menu);
    rune_icon_button(
        palette,
        key,
        label,
        icon,
        IconButtonState::command(open),
        true,
        move |s| s.open_editor_overlay(menu, key),
    )
    .expanded(open)
    .on_key(move |s: &mut State, event, _| {
        if event.key == Key::Down && event.mods.alt {
            s.open_editor_overlay(menu, key);
            true
        } else {
            false
        }
    })
}

fn editor_tool_button(state: &State, palette: &Palette, key: &'static str, tool: EditorTool) -> El {
    rune_icon_button(
        palette,
        key,
        tool.label(),
        tool.icon(),
        IconButtonState::toggle(state.active_editor_tool() == tool),
        true,
        move |s| s.activate_tool(tool),
    )
}

#[allow(clippy::too_many_lines)]
fn editor_toolbar(state: &State, palette: &Palette, layout: ResponsiveLayout) -> El {
    let tool = |mode, key| editor_tool_button(state, palette, key, mode);

    let tool_group = |key, label, menu, group_icon, last: Option<EditorTool>, default_tool| {
        let tool = last.unwrap_or(default_tool);
        let face = last.map_or((label, group_icon), |chosen| {
            (chosen.label(), chosen.icon())
        });
        split_button(
            palette,
            key,
            label,
            face,
            SplitButtonState::selectable(
                state.active_editor_tool() == tool,
                state.editor_overlay_surface_is_open(menu),
            ),
            move |s| s.activate_tool(tool),
            move |s, invoker| s.open_editor_overlay(menu, invoker),
        )
    };

    row()
        .key("editor-toolbar")
        .role("toolbar")
        .label("Annotation and output commands")
        .w_full()
        .h(STANDARD_BAR_HEIGHT)
        .px(if matches!(layout.width_tier, WidthTier::Full) {
            12.0
        } else {
            8.0
        })
        .gap(if matches!(layout.width_tier, WidthTier::Overlay) {
            2.0
        } else {
            4.0
        })
        .center_y()
        .fill(palette.surface)
        .border_sides([0.0, 0.0, 1.0, 0.0], palette.border)
        .children(editor_capture_actions(state, palette, "new-capture-editor"))
        .child(separator(palette, 24.0))
        .child(tool(EditorTool::Select, "tool-select"))
        .child(tool(EditorTool::Pan, "tool-pan"))
        .child(tool(EditorTool::Pen, "tool-pen"))
        .child(tool(EditorTool::Eraser, "tool-eraser"))
        .child(tool(EditorTool::Highlighter, "tool-highlighter"))
        .child(tool(EditorTool::Arrow, "tool-arrow"))
        .child(tool_group(
            "shapes-split",
            "Shapes",
            EditorMenu::Shapes,
            Icon::Shape,
            state.last_shape,
            EditorTool::Rectangle,
        ))
        .child(tool(EditorTool::Text, "tool-text"))
        .child(tool_group(
            "effects-split",
            "Effects",
            EditorMenu::Effects,
            Icon::Effects,
            state.last_effect,
            EditorTool::Blur,
        ))
        .child(tool(EditorTool::Step, "tool-step"))
        .child(tool(EditorTool::Crop, "tool-crop"))
        .child(separator(palette, 24.0))
        .child(rune_icon_button(
            palette,
            "undo",
            "Undo",
            Icon::Undo,
            IconButtonState::command(false),
            state.undo_count() > 0,
            State::undo,
        ))
        .child(rune_icon_button(
            palette,
            "redo",
            if state.redo_count() > 0 {
                "Redo"
            } else {
                "Redo unavailable"
            },
            Icon::Redo,
            IconButtonState::command(false),
            state.redo_count() > 0,
            State::redo,
        ))
        .child(el().grow(1.0))
        .child(rune_icon_button(
            palette,
            "copy",
            "Copy image",
            Icon::Copy,
            IconButtonState::command(false),
            true,
            |s| s.emit_editor(EditorIntent::Copy, "Copy requested"),
        ))
        .child(rune_icon_button(
            palette,
            "save",
            "Save image",
            Icon::Save,
            IconButtonState::command(false),
            true,
            |s| s.emit_editor(EditorIntent::Save, "Save requested"),
        ))
        .child(editor_menu_button(
            state,
            palette,
            "more-tools",
            "More tools",
            Icon::More,
            EditorMenu::MoreTools,
        ))
        .child(inspector_toggle(state, palette, "toggle-inspector", layout))
        .child(rune_icon_button(
            palette,
            "app-settings",
            "Settings",
            Icon::Preferences,
            IconButtonState::command(false),
            true,
            State::show_app_settings,
        ))
}

fn export_menu_items(palette: &Palette) -> [El; 2] {
    use runeshot_app::ImageFormat::{Jpeg, Png};
    [
        ("export-png", "Export PNG…", Png, "Choose a PNG destination"),
        (
            "export-jpeg",
            "Export JPEG…",
            Jpeg,
            "Choose a JPEG destination",
        ),
    ]
    .map(|(key, label, format, status)| {
        menu_row(palette, key, label, Icon::Save, move |s| {
            s.dismiss_editor_overlay();
            s.emit_editor(EditorIntent::Export(format), status);
        })
    })
}

#[allow(clippy::too_many_lines)]
fn editor_menu_surface(overlay: &EditorOverlayState, palette: &Palette) -> El {
    let mut rows = col()
        .key("editor-menu-rows")
        .transition(Transition::none())
        .w_full()
        .gap(2.0);
    rows = match overlay.surface {
        EditorMenu::Shapes => rows
            .child(
                menu_row(palette, "menu-line", "Line", Icon::Line, |s| {
                    s.activate_tool(EditorTool::Line);
                    s.dismiss_editor_overlay();
                })
                .autofocus(),
            )
            .child(menu_row(
                palette,
                "menu-rectangle",
                "Rectangle",
                Icon::Rectangle,
                |s| {
                    s.activate_tool(EditorTool::Rectangle);
                    s.dismiss_editor_overlay();
                },
            ))
            .child(menu_row(
                palette,
                "menu-rounded-rectangle",
                "Rounded rectangle",
                Icon::RoundedRectangle,
                |s| {
                    s.activate_tool(EditorTool::RoundedRectangle);
                    s.dismiss_editor_overlay();
                },
            ))
            .child(menu_row(
                palette,
                "menu-ellipse",
                "Ellipse",
                Icon::Ellipse,
                |s| {
                    s.activate_tool(EditorTool::Ellipse);
                    s.dismiss_editor_overlay();
                },
            )),
        EditorMenu::Effects => rows
            .child(
                menu_row(palette, "menu-blur", "Blur", Icon::Blur, |s| {
                    s.activate_tool(EditorTool::Blur);
                    s.dismiss_editor_overlay();
                })
                .autofocus(),
            )
            .child(menu_row(
                palette,
                "menu-pixelate",
                "Pixelate",
                Icon::Pixelate,
                |s| {
                    s.activate_tool(EditorTool::Pixelate);
                    s.dismiss_editor_overlay();
                },
            ))
            .child(menu_row(
                palette,
                "menu-redact",
                "Secure redaction",
                Icon::Redact,
                |s| {
                    s.activate_tool(EditorTool::Redact);
                    s.dismiss_editor_overlay();
                },
            )),
        EditorMenu::Export => {
            let [png, jpeg] = export_menu_items(palette);
            rows.child(png.autofocus()).child(jpeg)
        }
        EditorMenu::MoreTools => rows
            .child(
                menu_row(palette, "menu-pen", "Pen", Icon::Pen, |s| {
                    s.activate_tool(EditorTool::Pen);
                    s.dismiss_editor_overlay();
                })
                .autofocus(),
            )
            .child(menu_row(
                palette,
                "menu-eraser",
                "Eraser",
                Icon::Eraser,
                |s| {
                    s.activate_tool(EditorTool::Eraser);
                    s.dismiss_editor_overlay();
                },
            ))
            .child(menu_row(palette, "menu-pan", "Pan", Icon::Pan, |s| {
                s.activate_tool(EditorTool::Pan);
                s.dismiss_editor_overlay();
            }))
            .children(export_menu_items(palette))
            .child(menu_row(
                palette,
                "more-shapes",
                "Shapes",
                Icon::Shape,
                |s| {
                    s.open_editor_overlay(EditorMenu::Shapes, "more-tools");
                },
            ))
            .child(menu_row(
                palette,
                "more-effects",
                "Effects",
                Icon::Effects,
                |s| {
                    s.open_editor_overlay(EditorMenu::Effects, "more-tools");
                },
            ))
            .children(
                [
                    ("more-select", EditorTool::Select),
                    ("more-highlighter", EditorTool::Highlighter),
                    ("more-arrow", EditorTool::Arrow),
                    ("more-text", EditorTool::Text),
                    ("more-step", EditorTool::Step),
                    ("more-crop", EditorTool::Crop),
                ]
                .into_iter()
                .map(|(key, tool)| {
                    menu_row(palette, key, tool.label(), tool.icon(), move |s| {
                        s.activate_tool(tool);
                        s.dismiss_editor_overlay();
                    })
                }),
            )
            .child(
                text("Coming soon")
                    .font(palette.label())
                    .color(palette.muted)
                    .px(9.0),
            )
            .child(menu_item(
                palette,
                "menu-pin",
                "Pin to screen",
                Icon::Pin,
                false,
            ))
            .child(menu_item(
                palette,
                "menu-frame",
                "Add frame",
                Icon::Frame,
                false,
            )),
    };
    let menu = col()
        .key("editor-menu")
        .focusable(overlay.surface == EditorMenu::MoreTools)
        .transition(Transition::none())
        .role("menu")
        .label(match overlay.surface {
            EditorMenu::Shapes => "Shapes menu",
            EditorMenu::Effects => "Effects menu",
            EditorMenu::MoreTools => "More tools menu",
            EditorMenu::Export => "Export menu",
        })
        .focus_group()
        .w(232.0)
        .min_h(0.0)
        .padding(6.0)
        .radius(12.0)
        .fill(palette.surface)
        .border(1.0, palette.border_strong)
        .child(
            col()
                .key("editor-menu-scroll")
                .transition(Transition::none())
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows),
        );
    decorative_shadow(menu, palette, 0.0, 12.0)
}

#[allow(clippy::too_many_lines)]
fn preview_document(palette: &Palette) -> El {
    let sidebar = col()
        .w(150.0)
        .h_full()
        .padding(18.0)
        .gap(13.0)
        .fill(palette.bar)
        .child(
            text("RUNE LIBRARY")
                .font(palette.label())
                .color(palette.accent),
        )
        .child(el().w_full().h(9.0).radius(4.5).fill(palette.accent_soft))
        .child(
            el().w(94.0)
                .h(8.0)
                .radius(4.0)
                .fill(palette.muted.alpha(0.30)),
        )
        .child(
            el().w(106.0)
                .h(8.0)
                .radius(4.0)
                .fill(palette.muted.alpha(0.24)),
        )
        .child(
            el().w(82.0)
                .h(8.0)
                .radius(4.0)
                .fill(palette.muted.alpha(0.20)),
        )
        .child(el().grow(1.0))
        .child(
            text("9 captures")
                .font(palette.label())
                .color(palette.muted),
        );

    let header = row()
        .w_full()
        .h(48.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(palette.surface)
        .child(
            text("Fast capture, clear context")
                .font(palette.title())
                .color(palette.control_text),
        )
        .child(el().grow(1.0))
        .child(el().w(74.0).h(22.0).radius(6.0).fill(palette.accent_soft));

    let card = |w: f32, title: &'static str| {
        col()
            .w(w)
            .h(178.0)
            .padding(16.0)
            .gap(12.0)
            .radius(11.0)
            .fill(palette.surface)
            .border(1.0, palette.border)
            .child(
                text(title)
                    .font(palette.title())
                    .color(palette.control_text),
            )
            .child(
                el().w_full()
                    .h(8.0)
                    .radius(4.0)
                    .fill(palette.muted.alpha(0.25)),
            )
            .child(
                el().w_frac(0.78)
                    .h(8.0)
                    .radius(4.0)
                    .fill(palette.muted.alpha(0.19)),
            )
            .child(
                el().w_frac(0.88)
                    .h(8.0)
                    .radius(4.0)
                    .fill(palette.muted.alpha(0.19)),
            )
            .child(el().grow(1.0))
            .child(el().w(82.0).h(24.0).radius(7.0).fill(palette.accent_soft))
    };

    let main = col()
        .grow(1.0)
        .h_full()
        .fill(palette.bg)
        .child(header)
        .child(
            col()
                .grow(1.0)
                .padding(22.0)
                .gap(18.0)
                .child(
                    text("Capture workflow")
                        .font(palette.title())
                        .color(palette.text),
                )
                .child(
                    row()
                        .gap(16.0)
                        .child(card(214.0, "Capture instantly"))
                        .child(card(214.0, "Annotate precisely"))
                        .child(card(214.0, "Share anywhere")),
                ),
        );

    row().w_full().h_full().child(sidebar).child(main)
}

fn handle_name(handle: SelectionHandle) -> &'static str {
    match handle {
        SelectionHandle::NorthWest => "North-west resize handle",
        SelectionHandle::North => "North resize handle",
        SelectionHandle::NorthEast => "North-east resize handle",
        SelectionHandle::East => "East resize handle",
        SelectionHandle::SouthEast => "South-east resize handle",
        SelectionHandle::South => "South resize handle",
        SelectionHandle::SouthWest => "South-west resize handle",
        SelectionHandle::West => "West resize handle",
    }
}

fn handle_key_name(handle: SelectionHandle) -> &'static str {
    match handle {
        SelectionHandle::NorthWest => "handle-north-west",
        SelectionHandle::North => "handle-north",
        SelectionHandle::NorthEast => "handle-north-east",
        SelectionHandle::East => "handle-east",
        SelectionHandle::SouthEast => "handle-south-east",
        SelectionHandle::South => "handle-south",
        SelectionHandle::SouthWest => "handle-south-west",
        SelectionHandle::West => "handle-west",
    }
}

fn handle_cursor(handle: SelectionHandle) -> Cursor {
    match handle {
        SelectionHandle::North | SelectionHandle::South => Cursor::ResizeRow,
        SelectionHandle::East | SelectionHandle::West => Cursor::ResizeColumn,
        _ => Cursor::Move,
    }
}

fn handle_position(handle: SelectionHandle, width: f32, height: f32) -> (f32, f32) {
    let half = HANDLE_SIZE / 2.0;
    match handle {
        SelectionHandle::NorthWest => (-half, -half),
        SelectionHandle::North => (width / 2.0 - half, -half),
        SelectionHandle::NorthEast => (width - half, -half),
        SelectionHandle::East => (width - half, height / 2.0 - half),
        SelectionHandle::SouthEast => (width - half, height - half),
        SelectionHandle::South => (width / 2.0 - half, height - half),
        SelectionHandle::SouthWest => (-half, height - half),
        SelectionHandle::West => (-half, height / 2.0 - half),
    }
}

fn resize_handle(
    state: &State,
    palette: &Palette,
    handle: SelectionHandle,
    width: f32,
    height: f32,
) -> El {
    let (x, y) = handle_position(handle, width, height);
    let selected = state.active_handle == Some(handle);
    el().key(handle_key_name(handle))
        .role("button")
        .label(handle_name(handle))
        .focusable(true)
        .focus_selected(selected)
        .absolute(x, y)
        .size(HANDLE_SIZE, HANDLE_SIZE)
        .radius(3.0)
        .fill(if selected {
            palette.accent_text
        } else {
            palette.accent
        })
        .border(if selected { 2.0 } else { 1.0 }, palette.border_strong)
        .cursor(handle_cursor(handle))
        .on_press(move |s: &mut State| {
            s.active_handle = Some(handle);
            s.selection_outcome = SelectionOutcome::Editing;
            s.status = "Resize handle selected";
        })
        .on_key(move |s: &mut State, event, _| s.handle_key(handle, event))
        .on_drag(move |s: &mut State, drag, tx| s.drag_handle(handle, drag, tx))
}

fn selection_dim(state: &State, palette: &Palette) -> El {
    let rect = state.selection.rect();
    let left = ui_scalar(rect.left());
    let top = ui_scalar(rect.top());
    let width = ui_scalar(rect.size().width());
    let height = ui_scalar(rect.size().height());
    let right = ui_scalar(rect.right());
    let bottom = ui_scalar(rect.bottom());
    let shade = palette.bg.alpha(0.46);

    el().key("selection-dim")
        .w_full()
        .h_full()
        .a11y_hidden()
        .child(
            el().absolute(0.0, 0.0)
                .size(ui_scalar(CANVAS_WIDTH), top)
                .fill(shade),
        )
        .child(
            el().absolute(0.0, bottom)
                .size(ui_scalar(CANVAS_WIDTH), ui_scalar(CANVAS_HEIGHT) - bottom)
                .fill(shade),
        )
        .child(el().absolute(0.0, top).size(left, height).fill(shade))
        .child(
            el().absolute(right, top)
                .size(ui_scalar(CANVAS_WIDTH) - right, height)
                .fill(shade),
        )
        .child(
            el().absolute(left, top)
                .size(width, height)
                .border(1.0, palette.accent.alpha(0.35)),
        )
}

fn selection_overlay(state: &State, palette: &Palette) -> El {
    let rect = state.selection.rect();
    let width = ui_scalar(rect.size().width());
    let height = ui_scalar(rect.size().height());
    let size_label = format!("{:.0} × {:.0}", rect.size().width(), rect.size().height());
    let outcome_label = match state.selection_outcome {
        SelectionOutcome::Editing => "Editable screenshot region",
        SelectionOutcome::Confirmed => "Confirmed screenshot region",
        SelectionOutcome::Cancelled => "Cancelled screenshot region",
    };
    let handles = [
        SelectionHandle::NorthWest,
        SelectionHandle::North,
        SelectionHandle::NorthEast,
        SelectionHandle::East,
        SelectionHandle::SouthEast,
        SelectionHandle::South,
        SelectionHandle::SouthWest,
        SelectionHandle::West,
    ];
    let selection = el()
        .key("selection-preview")
        .role("group")
        .label(outcome_label)
        .focusable(true)
        .absolute(ui_scalar(rect.left()), ui_scalar(rect.top()))
        .size(width, height)
        .border(
            2.0,
            if state.selection_outcome == SelectionOutcome::Cancelled {
                palette.active_mark
            } else {
                palette.accent
            },
        );
    let mut selection = decorative_shadow(selection, palette, 0.0, 18.0)
        .cursor(Cursor::Move)
        .on_key(|s: &mut State, event, _| s.selection_key(event))
        .on_double_press(|s: &mut State| {
            s.selection_outcome = SelectionOutcome::Confirmed;
            s.emit_capture(CaptureIntent::ConfirmSelection, "Capture region confirmed");
        })
        .on_drag(|s: &mut State, drag, _| s.drag_selection(drag))
        .child(
            row()
                .key("selection-size")
                .role("status")
                .label(format!("Selection size {size_label} pixels"))
                .absolute(12.0, 12.0)
                .h(24.0)
                .px(8.0)
                .center_y()
                .radius(6.0)
                .fill(palette.bar.alpha(0.92))
                .child(
                    text(size_label)
                        .font(palette.label())
                        .color(palette.control_text),
                ),
        );
    for handle in handles {
        selection = selection.child(resize_handle(state, palette, handle, width, height));
    }
    selection
}

fn property_row(palette: &Palette, label: &'static str, value: impl Into<String>) -> El {
    let value = value.into();
    if palette.show_secondary {
        row()
            .w_full()
            .h(row_height(28.0, palette.label(), 6.0))
            .center_y()
            .child(text(label).font(palette.label()).color(palette.muted))
            .child(el().grow(1.0))
            .child(
                text(value)
                    .font(palette.label())
                    .color(palette.control_text),
            )
    } else {
        col()
            .w_full()
            .min_h(palette.label().line_px() * 2.0 + 4.0)
            .gap(4.0)
            .child(text(label).font(palette.label()).color(palette.muted))
            .child(
                text(value)
                    .font(palette.label())
                    .color(palette.control_text),
            )
    }
}

fn selection_actions(state: &State, palette: &Palette) -> El {
    let outcome = match state.selection_outcome {
        SelectionOutcome::Editing => "Editing region",
        SelectionOutcome::Confirmed => "Region confirmed",
        SelectionOutcome::Cancelled => "Capture cancelled",
    };
    row()
        .key("selection-actions")
        .role("group")
        .label(outcome)
        .padding(4.0)
        .gap(4.0)
        .radius(8.0)
        .fill(palette.bar)
        .border(1.0, palette.border)
        .pin(None, Some(8.0), Some(8.0), None)
        .raise()
        .child(rune_icon_button(
            palette,
            "confirm-selection",
            "Confirm region",
            Icon::Confirm,
            IconButtonState::command(false),
            true,
            |s| {
                s.selection_outcome = SelectionOutcome::Confirmed;
                s.emit_capture(CaptureIntent::ConfirmSelection, "Capture region confirmed");
            },
        ))
        .child(rune_icon_button(
            palette,
            "cancel-selection",
            "Cancel capture",
            Icon::Cancel,
            IconButtonState::command(false),
            true,
            |s| {
                s.selection_outcome = SelectionOutcome::Cancelled;
                s.emit_capture(CaptureIntent::CancelSelection, "Capture cancelled");
            },
        ))
        .child(rune_icon_button(
            palette,
            "reset-selection",
            "Reset region",
            Icon::Reset,
            IconButtonState::command(false),
            true,
            State::reset_selection,
        ))
}

fn inspector_tool_summary(state: &State, palette: &Palette) -> El {
    text(style_inspector::target_label(state))
        .w_full()
        .padding(PANEL_GAP)
        .radius(8.0)
        .fill(palette.surface)
        .font(palette.heading())
        .color(palette.control_text)
}
fn help_toggle(palette: &Palette) -> El {
    row()
        .key("help-selection")
        .role("button")
        .label("Show selection keyboard help")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(row_height(34.0, palette.label(), 8.0))
        .px(9.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .fill(palette.surface)
        .hover(palette.surface_hover)
        .child(
            text("?")
                .font(palette.title())
                .color(palette.accent)
                .a11y_hidden(),
        )
        .child(
            text("Keyboard help")
                .font(palette.label())
                .color(palette.control_text),
        )
        .on_press(|s: &mut State| {
            s.help_visible = !s.help_visible;
            s.emit_capture(CaptureIntent::ShowHelp, "Keyboard help toggled");
        })
}

fn keyboard_help(palette: &Palette) -> El {
    col()
        .key("keyboard-help")
        .role("note")
        .label("Arrow keys move. Shift moves ten pixels. Alt plus arrows resizes. Enter confirms. Escape cancels.")
        .w_full()
        .padding(9.0)
        .radius(7.0)
        .fill(palette.accent_soft)
        .child(
            text("Arrows move · Shift ×10\nAlt resizes · Enter confirms")
                .font(palette.label())
                .color(palette.accent_text),
        )
}

#[allow(clippy::too_many_lines)]
fn inspector(state: &State, palette: &Palette, width: f32) -> El {
    let rect = state.selection.rect();
    let geometry = format!(
        "{:.0}, {:.0}  ·  {:.0} × {:.0}",
        rect.left(),
        rect.top(),
        rect.size().width(),
        rect.size().height()
    );
    let captured_size = state
        .captured_pixels
        .as_ref()
        .map(Pixels::size)
        .filter(|&(width, height)| width > 0 && height > 0);
    let image_size = captured_size.map_or_else(
        || geometry.clone(),
        |(width, height)| format!("{width} × {height} px"),
    );
    let snap_enabled = [
        state.snap.pixels,
        state.snap.grid,
        state.snap.guides,
        state.snap.bounds,
        state.snap.centers,
        state.snap.endpoints,
        state.snap.equal_spacing,
    ]
    .into_iter()
    .filter(|enabled| *enabled)
    .count();
    let style = col()
        .key("style-inspector")
        .role("tabpanel")
        .label("Style inspector")
        .w_full()
        .gap(PANEL_GAP)
        .child(inspector_tool_summary(state, palette))
        .child(style_inspector::appearance(state, palette))
        .child(inspector_section(
            palette,
            "transform-section",
            "Transform",
            format!("{image_size} · {}", state.zoom_label()),
            DocumentInspectorSection::Transform,
            state.inspector_section_is_collapsed(DocumentInspectorSection::Transform),
            col()
                .w_full()
                .gap(PANEL_GAP)
                .child(object_editing::transform_fields(
                    state,
                    palette,
                    &image_size,
                ))
                .child(property_row(palette, "Zoom", state.zoom_label())),
        ));
    let style = if state.workspace_mode == EditorWorkspaceMode::Expert {
        style.child(inspector_section(
            palette,
            "snap-section",
            "Snap",
            format!("{snap_enabled} of 7 targets enabled"),
            DocumentInspectorSection::Snap,
            state.inspector_section_is_collapsed(DocumentInspectorSection::Snap),
            col()
                .w_full()
                .gap(3.0)
                .child(snap_toggle(
                    palette,
                    "snap-pixels",
                    "Document pixels",
                    state.snap.pixels,
                    SnapFlag::Pixels,
                    Icon::Grid,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-grid",
                    "Grid",
                    state.snap.grid,
                    SnapFlag::Grid,
                    Icon::Grid,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-guides",
                    "Guides",
                    state.snap.guides,
                    SnapFlag::Guides,
                    Icon::Guides,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-bounds",
                    "Object bounds",
                    state.snap.bounds,
                    SnapFlag::Bounds,
                    Icon::Rectangle,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-centers",
                    "Centers",
                    state.snap.centers,
                    SnapFlag::Centers,
                    Icon::Align,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-endpoints",
                    "Endpoints",
                    state.snap.endpoints,
                    SnapFlag::Endpoints,
                    Icon::Line,
                ))
                .child(snap_toggle(
                    palette,
                    "snap-spacing",
                    "Equal spacing",
                    state.snap.equal_spacing,
                    SnapFlag::EqualSpacing,
                    Icon::More,
                )),
        ))
    } else {
        style
    };
    let layers = col()
        .key("layers-inspector")
        .role("tabpanel")
        .label("Layers inspector")
        .w_full()
        .gap(PANEL_GAP)
        .child(inspector_section(
            palette,
            "layers-section",
            "Layers",
            style_inspector::layer_summary(state),
            DocumentInspectorSection::Layers,
            state.inspector_section_is_collapsed(DocumentInspectorSection::Layers),
            style_inspector::layers(state, palette),
        ))
        .child(inspector_section(
            palette,
            "arrange-section",
            "Arrange",
            if state
                .document_runtime()
                .is_some_and(|rt| !rt.view().selected_nodes().is_empty())
            {
                "Selection actions"
            } else {
                "No editable objects selected"
            },
            DocumentInspectorSection::Arrange,
            state.inspector_section_is_collapsed(DocumentInspectorSection::Arrange),
            object_editing::arrange_controls(state, palette),
        ));
    let history = col()
        .key("history-inspector")
        .role("tabpanel")
        .label("History inspector")
        .w_full()
        .gap(PANEL_GAP)
        .child(inspector_section(
            palette,
            "history-section",
            "History",
            format!("{} undo · {} redo", state.undo_count(), state.redo_count()),
            DocumentInspectorSection::History,
            state.inspector_section_is_collapsed(DocumentInspectorSection::History),
            style_inspector::history(state, palette),
        ));
    let mut body = match state.inspector_tab_value() {
        InspectorTab::Style => style,
        InspectorTab::Layers => layers,
        InspectorTab::History => history,
    };
    if captured_size.is_none() {
        body = body.child(help_toggle(palette));
        if state.help_visible {
            body = body.child(keyboard_help(palette));
        }
    }
    col()
        .key("annotation-inspector")
        .role("complementary")
        .label("Annotation inspector")
        .w(width)
        .min_w(width)
        .max_w(width)
        .h_full()
        .padding(PANEL_GAP)
        .gap(PANEL_GAP)
        .fill(palette.bar)
        .border_sides([0.0, 0.0, 0.0, 1.0], palette.border)
        .child(rune_tabs(palette, state.inspector_tab_value()))
        .child(
            col()
                .key("inspector-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
}

fn expert_tool_rail(state: &State, palette: &Palette) -> El {
    let tool = |key, tool| editor_tool_button(state, palette, key, tool);
    let target = state.current_palette_color_target();
    let sampler = rune_icon_control(
        palette,
        "rail-eyedropper",
        "Pick color from canvas",
        Icon::Eyedropper,
        IconButtonState::toggle(target.is_some() && state.color_sampler.armed == target),
        target.is_some(),
    )
    .help(if target.is_some() {
        "Pick color from canvas (2 × 2 image pixels)"
    } else {
        "Select a tool or annotation with a color to sample"
    })
    .on_press_tx(move |s: &mut State, tx| {
        if let Some(target) = target {
            s.arm_color_sampling(target, tx);
        }
    });
    let groups = [
        (
            "Selection and framing",
            vec![
                tool("rail-select", EditorTool::Select),
                tool("rail-pan", EditorTool::Pan),
                tool("rail-crop", EditorTool::Crop),
            ],
        ),
        (
            "Drawing and color",
            vec![
                tool("rail-pen", EditorTool::Pen),
                tool("rail-highlighter", EditorTool::Highlighter),
                tool("rail-eraser", EditorTool::Eraser),
                sampler,
            ],
        ),
        (
            "Shapes",
            vec![
                tool("rail-line", EditorTool::Line),
                tool("rail-arrow", EditorTool::Arrow),
                tool("rail-rectangle", EditorTool::Rectangle),
                tool("rail-rounded-rectangle", EditorTool::RoundedRectangle),
                tool("rail-ellipse", EditorTool::Ellipse),
            ],
        ),
        (
            "Labels",
            vec![
                tool("rail-text", EditorTool::Text),
                tool("rail-step", EditorTool::Step),
            ],
        ),
        (
            "Effects",
            vec![
                tool("rail-blur", EditorTool::Blur),
                tool("rail-pixelate", EditorTool::Pixelate),
                tool("rail-redact", EditorTool::Redact),
            ],
        ),
    ];
    let mut rail = col()
        .key("expert-tool-rail")
        .role("toolbar")
        .label("Expert annotation tools")
        .w(EXPERT_RAIL_WIDTH)
        .min_w(EXPERT_RAIL_WIDTH)
        .max_w(EXPERT_RAIL_WIDTH)
        .h_full()
        .padding(4.0)
        .gap(2.0)
        .fill(palette.bar)
        .border_sides([0.0, 1.0, 0.0, 0.0], palette.border);
    for (index, (label, tools)) in groups.into_iter().enumerate() {
        if index != 0 {
            rail = rail.child(el().w_full().h(1.0).fill(palette.border).a11y_hidden());
        }
        rail = rail.child(
            row()
                .role("group")
                .label(label)
                .w_full()
                .gap(2.0)
                .flex_wrap()
                .children(tools),
        );
    }
    rail
}

fn expert_global_bar(state: &State, palette: &Palette, layout: ResponsiveLayout) -> El {
    let mut bar = row()
        .key("expert-global-bar")
        .role("toolbar")
        .label("Expert global and output commands")
        .w_full()
        .h(EXPERT_BAR_HEIGHT)
        .px(12.0)
        .gap(4.0)
        .center_y()
        .fill(palette.surface)
        .border_sides([0.0, 0.0, 1.0, 0.0], palette.border)
        .children(editor_capture_actions(state, palette, "expert-new-capture"));
    if !matches!(layout.width_tier, WidthTier::Overlay) && palette.show_secondary {
        bar = bar.child(separator(palette, 22.0)).child(
            text(&state.document_title)
                .font(palette.title())
                .color(palette.control_text)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
        bar = bar.child(if state.editor_is_dirty() {
            text("Modified")
                .font(palette.label())
                .color(palette.active_mark)
        } else {
            text("Saved").font(palette.label()).color(palette.muted)
        });
    }
    bar.child(el().grow(1.0))
        .child(rune_icon_button(
            palette,
            "expert-undo",
            "Undo",
            Icon::Undo,
            IconButtonState::command(false),
            state.undo_count() > 0,
            State::undo,
        ))
        .child(rune_icon_button(
            palette,
            "expert-redo",
            if state.redo_count() > 0 {
                "Redo"
            } else {
                "Redo unavailable"
            },
            Icon::Redo,
            IconButtonState::command(false),
            state.redo_count() > 0,
            State::redo,
        ))
        .child(separator(palette, 22.0))
        .child(rune_icon_button(
            palette,
            "expert-copy",
            "Copy image",
            Icon::Copy,
            IconButtonState::command(false),
            true,
            |s| s.emit_editor(EditorIntent::Copy, "Copy requested"),
        ))
        .child(rune_icon_button(
            palette,
            "expert-save",
            "Save image",
            Icon::Save,
            IconButtonState::command(false),
            true,
            |s| s.emit_editor(EditorIntent::Save, "Save requested"),
        ))
        .child(editor_menu_button(
            state,
            palette,
            "expert-export",
            "Export",
            Icon::Export,
            EditorMenu::Export,
        ))
        .child(inspector_toggle(
            state,
            palette,
            "expert-toggle-inspector",
            layout,
        ))
        .child(rune_icon_button(
            palette,
            "app-settings",
            "Settings",
            Icon::Preferences,
            IconButtonState::command(false),
            true,
            State::show_app_settings,
        ))
}

fn component_story(story: ComponentStoryState, palette: &Palette) -> El {
    let selected = story == ComponentStoryState::Selected;
    let disabled = story == ComponentStoryState::Disabled;
    let mixed = story == ComponentStoryState::Mixed;
    let sample_fill = match story {
        ComponentStoryState::Hover => palette.surface_hover,
        ComponentStoryState::Pressed => palette.accent_soft,
        ComponentStoryState::Focused => palette.surface,
        _ => Color::TRANSPARENT,
    };
    col()
        .key("component-story")
        .role("main")
        .label(format!("Rune controls {story:?} story"))
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(14.0)
        .fill(palette.bg)
        .child(
            text(format!("Rune controls · {story:?}"))
                .font(palette.title())
                .color(palette.text),
        )
        .child(
            row()
                .key("story-icon-buttons")
                .gap(6.0)
                .fill(sample_fill)
                .child(rune_icon_button(
                    palette,
                    "story-normal",
                    "Normal icon button",
                    Icon::Pen,
                    IconButtonState::toggle(selected),
                    !disabled,
                    |_| {},
                ))
                .child(split_button(
                    palette,
                    "story-split",
                    "Split menu",
                    ("Split menu", Icon::Shape),
                    SplitButtonState::selectable(selected, false),
                    |_| {},
                    |_, _| {},
                )),
        )
        .child(rune_tabs(
            palette,
            if selected {
                InspectorTab::Layers
            } else {
                InspectorTab::Style
            },
        ))
        .child(inspector_section(
            palette,
            "story-section",
            "Inspector section",
            "Reusable disclosure summary",
            DocumentInspectorSection::Appearance,
            false,
            col()
                .w_full()
                .gap(10.0)
                .child(rune_field(
                    palette,
                    "story-field",
                    "Field",
                    if mixed { "Mixed" } else { "12 px" },
                    mixed,
                ))
                .child(rune_slider(palette, "story-slider", "Slider", 64))
                .child(layer_row(palette, "story-layer", "Layer row", selected)),
        ))
        .child(menu_row(
            palette,
            "story-menu-row",
            "Menu row",
            Icon::Export,
            |_| {},
        ))
        .child(rune_tooltip(
            text("Tooltip target")
                .font(palette.label())
                .color(palette.text),
            "Reusable tooltip",
        ))
}

fn inspector_splitter(state: &State) -> El {
    let width = state.inspector_width();
    let mode = state.workspace_mode;
    el().key("inspector-splitter")
        .role("separator")
        .label("Resize inspector")
        .w(PANEL_GAP)
        .h_full()
        .focusable(true)
        .cursor(Cursor::ResizeColumn)
        .range_value(width, inspector_min(mode), inspector_max(mode))
        .range_step(8.0)
        .a11y_orientation(rune::accesskit::Orientation::Vertical)
        .on_drag(State::drag_inspector_splitter)
        .on_step(|s: &mut State, steps, _| s.resize_inspector_by(f64::from(steps) * 8.0))
        .on_step_limit(|s: &mut State, maximum, _| s.resize_inspector_to_limit(maximum))
        .on_key(|s: &mut State, event, _| {
            if !event.mods.shift {
                return false;
            }
            let delta = match event.key {
                Key::Left | Key::Down => -32.0,
                Key::Right | Key::Up => 32.0,
                _ => return false,
            };
            s.resize_inspector_by(delta);
            true
        })
}

fn selected_node_handles(node_key: &str, width: f32, height: f32, palette: &Palette) -> Vec<El> {
    let half = NODE_HANDLE_SIZE / 2.0;
    let positions = [
        ("nw", -half, -half),
        ("n", width / 2.0 - half, -half),
        ("ne", width - half, -half),
        ("e", width - half, height / 2.0 - half),
        ("se", width - half, height - half),
        ("s", width / 2.0 - half, height - half),
        ("sw", -half, height - half),
        ("w", -half, height / 2.0 - half),
    ];
    let offset = object_editing::ROTATION_HANDLE_OFFSET;
    let rotate = el()
        .key(format!("selected-node-handle-{node_key}-rotate"))
        .absolute(width / 2.0 - half, -offset - half)
        .size(NODE_HANDLE_SIZE, NODE_HANDLE_SIZE)
        .radius(half)
        .fill(palette.control_text)
        .border(2.0, palette.accent)
        .a11y_hidden();
    positions
        .into_iter()
        .map(|(edge, x, y)| {
            el().key(format!("selected-node-handle-{node_key}-{edge}"))
                .absolute(x, y)
                .size(NODE_HANDLE_SIZE, NODE_HANDLE_SIZE)
                .radius(2.0)
                .fill(palette.control_text)
                .border(2.0, palette.accent)
                .a11y_hidden()
        })
        .chain([
            el().absolute(width / 2.0 - 0.5, -offset)
                .size(1.0, offset)
                .fill(palette.accent),
            rotate,
        ])
        .collect()
}

fn selected_node_chrome(state: &State, palette: &Palette) -> Option<El> {
    let runtime = state.document_runtime()?;
    let canvas = runtime.view().canvas();
    let viewport = canvas.viewport();
    let document = runtime.editor().document();
    let mut layer = el()
        .key("selection-chrome-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden();
    let mut has_selection = false;
    let displayed_selection = state.preview_selection(runtime.view().selected_nodes());
    let free_transform =
        object_editing::selection_allows_free_transform(state, document, displayed_selection);
    if !free_transform && displayed_selection.len() == 1 {
        return None;
    }
    let mut group_bounds = None::<DocumentRect>;
    for node_id in displayed_selection {
        if !document.object_visible(*node_id) {
            continue;
        }
        let Some(bounds) = state.object_preview_bounds(document, *node_id) else {
            continue;
        };
        if document.can_edit_object(*node_id) {
            group_bounds = Some(group_bounds.map_or(bounds, |group| {
                DocumentRect::from_edges(
                    group.left().min(bounds.left()),
                    group.top().min(bounds.top()),
                    group.right().max(bounds.right()),
                    group.bottom().max(bounds.bottom()),
                )
                .expect("ordered bounds")
            }));
        }
        let box_dips = canvas.document_rect_to_viewport(bounds);
        let left = ui_scalar(box_dips.left() - viewport.left());
        let top = ui_scalar(box_dips.top() - viewport.top());
        let width = ui_scalar(box_dips.size().width());
        let height = ui_scalar(box_dips.size().height());
        let node_key = node_id.as_uuid().to_string();
        let mut frame = el()
            .key(format!("selected-node-chrome-{node_key}"))
            .absolute(left, top)
            .size(width, height)
            .instant_changes()
            .border(NODE_CHROME_STROKE, palette.accent)
            .a11y_hidden();
        if displayed_selection.len() == 1 && document.can_edit_object(*node_id) {
            for handle in selected_node_handles(&node_key, width, height, palette) {
                frame = frame.child(handle);
            }
        }
        layer = layer.child(frame);
        has_selection = true;
    }
    if displayed_selection.len() > 1
        && free_transform
        && let Some(bounds) = group_bounds
    {
        let frame = canvas.document_rect_to_viewport(bounds);
        let width = ui_scalar(frame.size().width());
        let height = ui_scalar(frame.size().height());
        layer = layer.child(
            el().key("selection-group-bounds")
                .absolute(
                    ui_scalar(frame.left() - viewport.left()),
                    ui_scalar(frame.top() - viewport.top()),
                )
                .size(width, height)
                .instant_changes()
                .border(1.0, palette.accent)
                .a11y_hidden()
                .children(selected_node_handles("multi", width, height, palette)),
        );
    }
    has_selection.then_some(layer)
}

fn checker_grid(width: f32, height: f32) -> (u16, u16) {
    let mut best = (1, 2);
    let mut best_score = f32::INFINITY;
    for columns in 1..=MAX_CHECKER_GRID_CELLS {
        for rows in 1..=MAX_CHECKER_GRID_CELLS / columns {
            if columns * rows < 2 {
                continue;
            }
            let cell_width = width / f32::from(columns);
            let cell_height = height / f32::from(rows);
            let score = (cell_width - CHECKER_TARGET_CELL_DIPS).abs()
                + (cell_height - CHECKER_TARGET_CELL_DIPS).abs();
            if score < best_score {
                best = (columns, rows);
                best_score = score;
            }
        }
    }
    best
}

fn transparency_checkerboard(rect: [f32; 4], palette: &Palette) -> Option<El> {
    let [left, top, width, height] = rect;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (columns, rows) = checker_grid(width, height);
    let cell_width = width / f32::from(columns);
    let cell_height = height / f32::from(rows);
    let mut alternate_count = 0;
    let mut board = el()
        .key("transparency-checkerboard")
        .role("none")
        .absolute(left, top)
        .size(width, height)
        .instant_changes()
        .fill(palette.transparency_base)
        .clip_rounded(0.0)
        .a11y_hidden();
    for row_index in 0..rows {
        for column_index in 0..columns {
            if (row_index + column_index) % 2 == 0 {
                continue;
            }
            let x = f32::from(column_index) * cell_width;
            let y = f32::from(row_index) * cell_height;
            let cell = el()
                .key(format!(
                    "transparency-checker-cell-{row_index}-{column_index}"
                ))
                .role("none")
                .absolute(x, y)
                .size(
                    if column_index + 1 == columns {
                        width - x
                    } else {
                        cell_width
                    },
                    if row_index + 1 == rows {
                        height - y
                    } else {
                        cell_height
                    },
                )
                .fill(palette.transparency_alternate)
                .a11y_hidden();
            board = board.child(cell);
            alternate_count += 1;
        }
    }
    debug_assert!(alternate_count <= MAX_CHECKER_ALTERNATE_CELLS);
    Some(board)
}

fn pixel_paint_scale(width: f32, height: f32, viewport_width: f32, viewport_height: f32) -> f32 {
    let required = (width / viewport_width)
        .max(height / viewport_height)
        .max(1.0);
    let mut scale = 1.0;
    while scale < required {
        scale *= 2.0;
    }
    scale
}

fn canvas_pixels(
    image: El,
    pixels: &Pixels,
    rect: Option<[f32; 4]>,
    viewport: Option<[f32; 2]>,
) -> El {
    let (Some([left, top, width, height]), Some([vw, vh])) = (rect, viewport) else {
        return image
            .w_full()
            .h_full()
            .pixels_fit(pixels, FALLBACK_CAPTURE_SURFACE_FIT);
    };
    // Rune clamps oversized pixel layout boxes to their parent. Use a power-of-two paint
    // scale to bound the layout size and preserve the canvas transform's target rectangle.
    let paint_scale = pixel_paint_scale(width, height, vw, vh);
    let w = width / paint_scale;
    let h = height / paint_scale;
    image
        .absolute(left, top)
        .size(w, h)
        .min_w(w)
        .max_w(w)
        .min_h(h)
        .max_h(h)
        .origin(0.0, 0.0)
        .scale(paint_scale)
        .child(
            el().key("captured-pixel-surface")
                .role("none")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(pixels, SurfaceFit::Fill)
                .a11y_hidden(),
        )
}

fn canvas_fill(dark: bool) -> runeshot_export::Rgb8 {
    if dark {
        runeshot_export::DARK_CANVAS_FILL
    } else {
        runeshot_export::LIGHT_CANVAS_FILL
    }
}

fn canvas_margin_layer(
    canvas: &CanvasTransform,
    bounds: DocumentRect,
    crop: DocumentRect,
    palette: &Palette,
) -> impl Iterator<Item = El> {
    let fill = canvas_fill(palette.dark);
    let color = tokens::annotation_color(
        runeshot_editor::Rgba::new(
            f32::from(fill.red) / 255.0,
            f32::from(fill.green) / 255.0,
            f32::from(fill.blue) / 255.0,
            1.0,
        )
        .expect("byte components are normalized"),
    );
    runeshot_export::canvas_margins(bounds, crop)
        .enumerate()
        .filter_map(move |(index, margin)| {
            let margin = margin.intersection(canvas.viewport_document_rect())?;
            let [x, y, w, h] = ink::screen_rect(canvas, margin);
            Some(
                el().key(format!("canvas-margin-{index}"))
                    .absolute(x, y)
                    .size(w, h)
                    .fill(color)
                    .instant_changes()
                    .a11y_hidden(),
            )
        })
}

fn transform_preview_layer(state: &State, palette: &Palette) -> Option<El> {
    let preview = state
        .text_underlay()
        .or_else(|| state.transform_preview())?;
    let runtime = state.document_runtime()?;
    let canvas = runtime.view().canvas();
    let crop = runtime.editor().document().crop();
    let rect = ink::screen_rect(canvas, preview.raster_bounds);
    let bounds = state.live_text_bounds(runtime, preview.vector_bounds(preview.raster_bounds));
    let image = canvas_pixels(
        el().key("transform-preview-pixels")
            .instant_changes()
            .a11y_hidden(),
        &preview.pixels,
        Some(rect),
        state.canvas_viewport_size(),
    );
    Some(
        el().key("transform-preview")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(palette.canvas_bg)
            .live_opacity(&preview.ready)
            .instant_changes()
            .a11y_hidden()
            .children(canvas_margin_layer(canvas, bounds, crop, palette))
            .children(transparency_checkerboard(
                ink::screen_rect(canvas, crop),
                palette,
            ))
            .child(image)
            .children(preview.vector_overlay(canvas, bounds)),
    )
}

#[allow(clippy::too_many_lines)]
fn editing_workspace(
    state: &State,
    palette: &Palette,
    dpi_scale: f64,
    layout: ResponsiveLayout,
) -> El {
    if let Some(story) = state.component_story {
        return component_story(story, palette);
    }
    let has_real_capture = state.captured_pixels.is_some();
    let rendered_document_rect = state.rendered_document_rect();
    let canvas_viewport_size = state.canvas_viewport_size();
    let capture_content = state
        .crop_preview_pixels()
        .or(state.captured_pixels.as_ref())
        .map_or_else(
            || preview_document(palette),
            |pixels| {
                canvas_pixels(
                    el().key("captured-pixels")
                        .role("img")
                        .label("Captured screenshot pixels")
                        .instant_changes(),
                    pixels,
                    rendered_document_rect,
                    canvas_viewport_size,
                )
            },
        );
    let layout_probe = el()
        .key(format!(
            "capture-canvas-layout-{:016x}",
            dpi_scale.to_bits()
        ))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .on_layout(move |s: &mut State, rect| s.update_canvas_viewport(rect, dpi_scale));
    let native_eraser = state.native_eraser_cursor(dpi_scale);
    let canvas = el()
        .key("capture-canvas")
        .role("canvas")
        .label(if has_real_capture {
            "Captured screenshot preview"
        } else {
            "Screenshot preview with adjustable selection"
        })
        .description(
            "Canvas. Ctrl+0 fits the image, Ctrl+1 shows actual pixels, and Space-drag pans the view.",
        )
        .focusable(true)
        .focus_ring(2.0, -2.0, palette.accent)
        // Let the canvas finish inline editing before it dispatches another gesture.
        .preserve_focus_on_press(state.text_is_editing())
        .grow(1.0)
        .min_w(0.0)
        .w_full()
        .h_full()
        .radius(CANVAS_CORNER_RADIUS)
        .clip_rounded(CANVAS_CORNER_RADIUS)
        .cursor(if state.active_editor_tool()==EditorTool::Pan || state.canvas_space_pan_held || state.canvas_pan_drag.is_some() {
            Cursor::Grab
        } else if state.color_sampling_active() {
            Cursor::Crosshair
        } else if state.active_editor_tool() == EditorTool::Eraser && state.ink.has_brush_cursor() {
            native_eraser.unwrap_or(Cursor::Hidden)
        } else {
            Cursor::Default
        })
        .on_key(State::canvas_key)
        .on_key_up(State::canvas_key_up)
        .on_wheel(State::handle_canvas_wheel)
        .on_pointer_move_local(|s: &mut State, point, tx| {
            s.update_canvas_pointer(point.window_x, point.window_y, tx);
        })
        .on_hover_change(|s: &mut State, inside, tx| {
            if !inside {
                s.clear_canvas_pointer(tx);
            }
        })
        .on_drag(move |s: &mut State, drag, tx| s.handle_canvas_drag(drag, tx, layout));
    let mut canvas = canvas.child(layout_probe);
    if state.active_editor_tool() == EditorTool::Select {
        canvas = canvas.on_double_press_tx(State::edit_text_on_double_press);
    }
    if let Some(runtime) = state.document_runtime() {
        let transform = runtime.view().canvas();
        let crop = runtime.editor().document().crop();
        let bounds = state.live_canvas_bounds(runtime);
        if state.crop_preview_pixels().is_none() {
            canvas = canvas.children(canvas_margin_layer(transform, bounds, crop, palette));
        }
    }
    if has_real_capture {
        let checkerboard_rect = if state.crop_preview_pixels().is_none() {
            state
                .document_runtime()
                .filter(|runtime| {
                    runtime.canvas_bounds() != runtime.editor().document().crop()
                        || state.ink.published_crop.is_some_and(|published| {
                            published != runtime.editor().document().crop()
                        })
                })
                .map(|runtime| {
                    ink::screen_rect(runtime.view().canvas(), runtime.editor().document().crop())
                })
                .or(rendered_document_rect)
        } else {
            rendered_document_rect
        };
        canvas = canvas
            .children(checkerboard_rect.and_then(|rect| transparency_checkerboard(rect, palette)));
    }
    canvas = canvas.child(capture_content);
    if let Some(ink) = state.ink_overlay(palette) {
        canvas = canvas.child(ink);
    }
    canvas = canvas.children(state.ink_margin_overlay());
    if let Some(overlay) = state.annotation_overlay(palette) {
        canvas = canvas.child(overlay);
    }
    if let Some(preview) = transform_preview_layer(state, palette) {
        canvas = canvas.child(preview);
    }
    if let Some(input) = state.annotation_text_input(palette) {
        canvas = canvas.child(input);
    }
    if !state.color_sampling_active()
        && !state.text_is_editing()
        && let Some(chrome) = selected_node_chrome(state, palette)
    {
        canvas = canvas.child(chrome);
    }
    if let Some(marquee) = object_editing::marquee_overlay(state, palette) {
        canvas = canvas.child(marquee);
    }
    if native_eraser.is_none()
        && let Some(cursor) = state.eraser_cursor()
    {
        canvas = canvas.child(cursor);
    }
    if !state.color_sampling_active()
        && let Some(endpoints) = object_editing::endpoint_overlay(state, palette)
    {
        canvas = canvas.child(endpoints);
    }
    canvas = canvas.child(
        el().key("color-sample-overlay")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .a11y_hidden()
            .instant_changes()
            .children(state.color_sample_reticle()),
    );
    if !has_real_capture {
        canvas = canvas
            .child(selection_dim(state, palette))
            .child(selection_overlay(state, palette))
            .child(selection_actions(state, palette));
    }
    // Reserve the frame stroke outside the clipped viewport. The viewport is also
    // the input and layout surface, so Fit and pointer coordinates share its bounds.
    let canvas_frame = decorative_shadow(
        col()
            .key("capture-canvas-frame")
            .w_full()
            .h_full()
            .radius(CANVAS_CORNER_RADIUS)
            .fill(palette.canvas_bg)
            .border(1.0, palette.border)
            .border_layout()
            .child(canvas),
        palette,
        0.0,
        24.0,
    );
    let docked_width = if state.canvas_focus_enabled() || state.inspector_is_collapsed() {
        None
    } else {
        layout.docked_inspector_width(state.workspace_mode, state.inspector_width())
    };
    let show_splitter = docked_width.is_some() && layout.shows_adjustable_splitter();
    let center = col()
        .key("canvas-column")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .py(PANEL_GAP)
        .pl(PANEL_GAP)
        .pr(if show_splitter { 0.0 } else { PANEL_GAP })
        .child(canvas_frame);
    let mut workspace = row()
        .key("editing-workspace")
        .role("group")
        .label("Screenshot editing workspace")
        .w_full()
        .h_full()
        .min_h(0.0)
        .center()
        .fill(palette.bg);
    if state.workspace_mode == EditorWorkspaceMode::Expert && !state.canvas_focus_enabled() {
        workspace = workspace.child(expert_tool_rail(state, palette));
    }
    workspace = workspace.child(center);
    if let Some(width) = docked_width {
        workspace = workspace
            .children(show_splitter.then(|| inspector_splitter(state)))
            .child(inspector(state, palette, width));
    }
    workspace
}

fn stage(state: &State, palette: &Palette, dpi_scale: f64, layout: ResponsiveLayout) -> El {
    let content = match state.workspace {
        WorkspaceState::Editing => editing_workspace(state, palette, dpi_scale, layout),
        WorkspaceState::Empty | WorkspaceState::Capturing => landing(state, palette),
    };
    col()
        .key("workspace")
        .role("main")
        .label(state.workspace.label())
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(if state.workspace == WorkspaceState::Editing {
            0.0
        } else {
            layout.launcher_padding()
        })
        .center()
        .fill(palette.bg)
        .child(content)
}

fn capture_status_bar(state: &State, palette: &Palette) -> El {
    state.status_message.as_deref().map_or_else(el, |message| {
        row()
            .key("status-bar")
            .role("status")
            .w_full()
            .max_h(50.0)
            .px(12.0)
            .py(4.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .fill(palette.bar)
            .child(
                text(message)
                    .font(palette.label())
                    .color(palette.muted)
                    .wrap(),
            )
    })
}

fn status_bar(state: &State, palette: &Palette, layout: ResponsiveLayout) -> El {
    let status = state.status_text();
    let show_secondary = !matches!(layout.width_tier, WidthTier::Overlay) && palette.show_secondary;
    row()
        .key("status-bar")
        .role("status")
        .label(status)
        .w_full()
        .h(STATUS_BAR_HEIGHT)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .fill(palette.bar)
        .border_sides([1.0, 0.0, 0.0, 0.0], palette.border)
        .child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(palette.accent)
                .a11y_hidden(),
        )
        .child(text(status).font(palette.label()).color(palette.muted))
        .child(el().grow(1.0))
        .children(
            show_secondary
                .then(|| state.canvas_pointer_status_slot(palette))
                .flatten(),
        )
        .children(show_secondary.then(|| {
            text(format!(
                "{} · {}",
                state.capture_mode.label(),
                state.selection_mode.label()
            ))
            .font(palette.label())
            .color(palette.muted)
        }))
        .child(separator(palette, 18.0))
        .children(show_secondary.then(|| {
            text(state.zoom_label())
                .font(palette.label())
                .color(palette.muted)
        }))
        .child(
            rune_icon_button(
                palette,
                "zoom-out",
                "Zoom out",
                Icon::ZoomOut,
                IconButtonState::command(false),
                state.document_runtime().is_some(),
                |s| {
                    s.zoom_canvas_by_step(false);
                },
            )
            .size(32.0, 32.0),
        )
        .child(
            rune_icon_button(
                palette,
                "zoom-in",
                "Zoom in",
                Icon::ZoomIn,
                IconButtonState::command(false),
                state.document_runtime().is_some(),
                |s| {
                    s.zoom_canvas_by_step(true);
                },
            )
            .size(32.0, 32.0),
        )
        .child(
            rune_icon_button(
                palette,
                "fit-canvas",
                "Fit canvas",
                Icon::Fit,
                IconButtonState::command(false),
                state.document_runtime().is_some(),
                State::set_fit,
            )
            .checked(matches!(
                state
                    .document_runtime()
                    .map(|runtime| runtime.view().canvas().zoom()),
                Some(CanvasZoom::Fit)
            ))
            .size(32.0, 32.0),
        )
}

fn editor_overlay_invoker_is_visible(state: &State, invoker_key: &str) -> bool {
    if state.workspace != WorkspaceState::Editing || state.canvas_focus_enabled() {
        return false;
    }
    match invoker_key {
        "shapes-split-menu"
        | "shapes-split-primary"
        | "effects-split-menu"
        | "effects-split-primary"
        | "more-tools" => state.workspace_mode == EditorWorkspaceMode::Standard,
        "expert-export" => state.workspace_mode == EditorWorkspaceMode::Expert,
        _ => false,
    }
}

fn inspector_drawer_invoker_is_visible(
    state: &State,
    layout: ResponsiveLayout,
    invoker_key: &str,
) -> bool {
    if state.workspace != WorkspaceState::Editing
        || state.canvas_focus_enabled()
        || !matches!(layout.width_tier, WidthTier::Overlay)
    {
        return false;
    }
    match invoker_key {
        "capture-canvas" => true,
        "toggle-inspector" => state.workspace_mode == EditorWorkspaceMode::Standard,
        "expert-toggle-inspector" => state.workspace_mode == EditorWorkspaceMode::Expert,
        _ => false,
    }
}

fn save_capture_dialog(state: &State, palette: &Palette, prompt: CapturePrompt) -> El {
    el().instant_changes()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.45))
        .child(
            col()
                .key("save-capture-prompt")
                .role("dialog")
                .label("Save changes?")
                .w(340.0)
                .padding(16.0)
                .gap(8.0)
                .radius(10.0)
                .fill(palette.bar)
                .border(1.0, palette.border)
                .child(
                    text("Save changes before capturing?")
                        .font(palette.heading())
                        .color(palette.text),
                )
                .child(
                    text("This editor will stay open.")
                        .font(palette.body())
                        .color(palette.muted),
                )
                .children(
                    (prompt == CapturePrompt::SaveRequested)
                        .then(|| text(state.status_text()).wrap().color(palette.muted)),
                )
                .child(
                    launcher_action(
                        palette,
                        "capture-save",
                        "Save and capture",
                        Icon::Save,
                        true,
                    )
                    .autofocus()
                    .on_press(|s: &mut State| {
                        s.capture_prompt = Some(CapturePrompt::SaveRequested);
                        s.set_status("Saving image...");
                        s.emit_editor(EditorIntent::Save, "Saving image");
                    }),
                )
                .child(
                    launcher_action(
                        palette,
                        "capture-continue",
                        "Continue without saving",
                        Icon::Photo,
                        false,
                    )
                    .on_press(|s: &mut State| {
                        s.capture_prompt = None;
                        s.start_capture(CaptureMode::Image);
                    }),
                )
                .child(
                    launcher_action(palette, "capture-cancel", "Cancel", Icon::Cancel, false)
                        .on_press(|s: &mut State| s.capture_prompt = None),
                ),
        )
        .modal(true, |s: &mut State| s.capture_prompt = None)
        .raise()
}

fn editor_overlay_host(base: El, state: &State, palette: &Palette, layout: ResponsiveLayout) -> El {
    let mut host = el()
        .key("editor-overlay-host")
        .role("none")
        .w_full()
        .h_full()
        .child(base.w_full().h_full())
        .on_window_focus(|s: &mut State, focused, _| {
            if !focused {
                s.dismiss_transient_surfaces();
            }
        });
    if let Some(prompt) = state.capture_prompt {
        return host.child(save_capture_dialog(state, palette, prompt));
    }
    if let Some(drawer) = state.inspector_drawer.as_ref() {
        if !inspector_drawer_invoker_is_visible(state, layout, &drawer.invoker_key) {
            let expected = drawer.clone();
            let fallback = if state.workspace == WorkspaceState::Editing {
                "capture-canvas"
            } else {
                "app-settings"
            };
            return host.child(
                el().key("inspector-drawer-missing-invoker")
                    .size(0.0, 0.0)
                    .on_layout_tx(move |s: &mut State, _, tx| {
                        if s.inspector_drawer.as_ref() == Some(&expected) {
                            s.dismiss_inspector_drawer();
                            tx.focus(fallback, true);
                        }
                    }),
            );
        }
        let scrim = el()
            .key("inspector-drawer-scrim")
            .role("none")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .on_background_press(State::dismiss_inspector_drawer);
        let width = layout.drawer_width(state.workspace_mode, state.inspector_width());
        let toolbar_height = match state.workspace_mode {
            EditorWorkspaceMode::Standard => STANDARD_BAR_HEIGHT,
            EditorWorkspaceMode::Expert => EXPERT_BAR_HEIGHT,
        };
        let invoker_key = drawer.invoker_key.clone();
        let surface = decorative_shadow(
            el().key("inspector-drawer")
                .role("dialog")
                .label("Annotation inspector drawer")
                .w(width)
                .pin(
                    None,
                    Some(toolbar_height),
                    Some(0.0),
                    Some(STATUS_BAR_HEIGHT),
                )
                .fill(palette.bar)
                .child(inspector(state, palette, width)),
            palette,
            -12.0,
            20.0,
        )
        .on_key(move |s: &mut State, event, tx| app_root_key(s, event, tx, layout))
        .focus_return(invoker_key)
        .modal(true, State::dismiss_inspector_drawer)
        .raise();
        return host.child(scrim).child(surface);
    }
    let Some(overlay) = state.editor_overlay.as_ref() else {
        return host;
    };
    if !editor_overlay_invoker_is_visible(state, &overlay.invoker_key) {
        let expected = overlay.clone();
        return host.child(
            el().key("editor-overlay-missing-invoker")
                .size(0.0, 0.0)
                .on_layout(move |s: &mut State, _| {
                    if s.editor_overlay.as_ref() == Some(&expected) {
                        s.dismiss_editor_overlay();
                    }
                }),
        );
    }
    let scrim = el()
        .key("editor-overlay-scrim")
        .role("none")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(State::dismiss_editor_overlay);
    let invoker_key = overlay.invoker_key.clone();
    let surface = editor_menu_surface(overlay, palette)
        .focus_return(invoker_key.clone())
        .modal(true, State::dismiss_editor_overlay)
        .anchored_fit(invoker_key, Side::Bottom, Align::Start, 4.0)
        .raise();
    host = host.child(scrim).child(surface);
    host
}

pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    state.system_dark.set(cx.system_dark());
    let palette = Palette::for_environment(
        state.theme_mode.resolve(cx.system_dark()),
        state.high_contrast || cx.system_increased_contrast(),
        cx.system_contrast(),
        cx.system_text_scale(),
    );
    cx.foreground(palette.text);
    cx.caption_color(palette.text);
    cx.focus_ring(2.0, 2.0, palette.accent);
    cx.help_look(
        HelpLook::system(palette.dark)
            .fill(palette.surface)
            .ink(palette.control_text)
            .ring(1.0, palette.accent)
            .radius(if palette.high_contrast { 0.0 } else { 5.0 })
            .font(palette.label())
            .delay(0.45)
            .on_focus(true),
    );
    cx.web_focus();
    let dpi_scale = f64::from(cx.env().scale);
    let client = cx.layout_size("app").unwrap_or([1280.0, 840.0]);
    if state.settings_open {
        return settings::screen(state, &palette, client[0]);
    }
    let layout = ResponsiveLayout::new(client);
    let mut app = col()
        .key("app")
        .role("application")
        .label("ReClip screen capture editor")
        // Rune routes Tab through the focused control before the AppSpec handler. Keep this
        // narrow ancestor handler so canvas focus wins over ordinary focus traversal without
        // stealing Enter, Escape, or any other control-owned key.
        .on_key(move |s: &mut State, event, tx| app_root_key(s, event, tx, layout))
        .on_key_up(State::canvas_key_up)
        .on_layout_tx(move |s: &mut State, _, tx| {
            let uses_drawer = matches!(layout.width_tier, WidthTier::Overlay);
            if s.inspector_uses_drawer == uses_drawer {
                tx.live_only();
                return;
            }
            s.inspector_uses_drawer = uses_drawer;
            if !uses_drawer {
                s.dismiss_inspector_drawer();
            }
        })
        .w_full()
        .h_full()
        .fill(palette.bg);
    if let Some(banner) = settings::update_banner(state, &palette) {
        app = app.child(banner);
    }
    if state.workspace == WorkspaceState::Editing && !state.canvas_focus_enabled() {
        app = app.child(match state.workspace_mode {
            EditorWorkspaceMode::Standard => editor_toolbar(state, &palette, layout),
            EditorWorkspaceMode::Expert => expert_global_bar(state, &palette, layout),
        });
    }
    let footer = if state.workspace == WorkspaceState::Editing {
        status_bar(state, &palette, layout)
    } else {
        capture_status_bar(state, &palette)
    };
    let base = app
        .child(stage(state, &palette, dpi_scale, layout))
        .child(footer);
    editor_overlay_host(base, state, &palette, layout)
}

fn video_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.capture_mode = CaptureMode::Video;
    state.active_tool = EditorTool::Arrow;
    state.status = "Video capture ready";
}

fn video_countdown_scene(state: &mut State) {
    video_scene(state);
    state.countdown_enabled = true;
    state.status = "Video countdown enabled";
}

fn annotate_scene(state: &mut State) {
    state.active_tool = EditorTool::Arrow;
    state.status = "Arrow tool selected";
}

fn region_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.reset_selection();
}

fn empty_scene(state: &mut State) {
    state.show_empty();
}

fn settings_scene(state: &mut State) {
    state.show_empty();
    state.set_update_status(UpdateStatus::Current);
    state.show_app_settings();
}

fn capturing_scene(state: &mut State) {
    state.show_capturing();
}

fn light_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.theme_mode = ThemeMode::Light;
    state.status = "Light appearance";
}

fn dark_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.theme_mode = ThemeMode::Dark;
    state.status = "Dark appearance";
}

fn standard_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.workspace_mode = EditorWorkspaceMode::Standard;
}

// A real editable document for repeatable pointer, inspector and screenshot checks
// on machines where Windows Graphics Capture is unavailable.
pub fn verification_ink_surface() -> runeshot_export::PixelSurface {
    verification_surface(960, 540)
}

fn verification_surface(width: u32, height: u32) -> runeshot_export::PixelSurface {
    use runeshot_export::{PixelFormat, PixelSurface, Rgba8};
    let mut source = PixelSurface::new(
        width,
        height,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 244,
            green: 246,
            blue: 250,
            alpha: 255,
        },
    )
    .expect("fixture dimensions are valid");
    for y in (32..height).step_by(32) {
        for x in (32..width).step_by(32) {
            source
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: 159,
                        green: 171,
                        blue: 191,
                        alpha: 255,
                    },
                )
                .expect("grid point lies on the image");
        }
    }
    source
}

/// The native performance harness opens a populated document through the regular window broker.
pub fn verification_stress_document() -> DocumentRuntime {
    use runeshot_editor::{
        EditCommand, HistoryMerge, Node, NodeId, NodeKind, NodeLocation, Rgba, StrokeNode,
        StrokeSample, StrokeStyle,
    };

    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        verification_surface(3840, 2160),
        DipRect::from_xywh(0.0, 0.0, 1.0, 1.0).expect("valid verification viewport"),
        1.0,
    )
    .expect("valid verification document");
    let style = StrokeStyle::new(Rgba::new(0.20, 0.45, 0.90, 1.0).unwrap(), 3.0).unwrap();
    let mut commands = Vec::with_capacity(500);
    for index in 0u16..500 {
        let x = f64::from(index % 30) * 121.0;
        let y = f64::from(index / 30) * 125.0;
        let samples = [(x, y), (x + 86.0, y + 66.0)]
            .into_iter()
            .map(|(x, y)| {
                StrokeSample::new(DocumentPoint::new(x, y).unwrap(), 1.0, 0.0, 0.0, 0).unwrap()
            })
            .collect();
        commands.push(EditCommand::Insert {
            location: NodeLocation {
                parent: None,
                index: usize::from(index),
            },
            node: Node::new(
                NodeId::new(),
                NodeKind::Stroke(StrokeNode {
                    samples,
                    style: style.clone(),
                }),
            ),
        });
    }
    runtime
        .execute(EditCommand::Batch { commands }, HistoryMerge::Never)
        .expect("valid verification strokes");
    runtime
}

fn ink_fixture_scene(state: &mut State) {
    let source = verification_ink_surface();
    let pixels = Pixels::new();
    pixels.set(source.width(), source.height(), source.bytes().to_vec());
    let runtime = DocumentRuntime::new(
        DocumentId::new(),
        source,
        DipRect::from_xywh(0.0, 0.0, 960.0, 540.0).expect("valid viewport"),
        1.0,
    )
    .expect("valid test document");
    let (sender, _) = std::sync::mpsc::channel();
    *state = State::with_document_runtime(runtime, sender);
    state.set_document_title("Annotation test");
    state.set_capture_pixels(pixels);
    state.activate_tool(EditorTool::Pen);
}
fn expert_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.workspace_mode = EditorWorkspaceMode::Expert;
}
fn expert_light_scene(state: &mut State) {
    light_scene(state);
    state.workspace_mode = EditorWorkspaceMode::Expert;
    state.status = "Expert light appearance";
}
fn expert_high_contrast_scene(state: &mut State) {
    expert_scene(state);
    state.high_contrast = true;
    state.status = "Expert high contrast";
}
fn canvas_focus_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.canvas_focus = true;
}
fn high_contrast_scene(state: &mut State) {
    state.workspace = WorkspaceState::Editing;
    state.high_contrast = true;
}
fn story_normal(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Normal);
}
fn story_hover(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Hover);
}
fn story_pressed(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Pressed);
}
fn story_selected(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Selected);
}
fn story_disabled(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Disabled);
}
fn story_focused(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Focused);
}
fn story_mixed(state: &mut State) {
    state.component_story = Some(ComponentStoryState::Mixed);
}

fn moved_selection_scene(state: &mut State) {
    state
        .selection
        .move_by(Vector::new(92.0, 54.0).expect("fixed scene movement is finite"));
    state.status = "Capture region moved";
}

fn resized_selection_scene(state: &mut State) {
    state.selection.resize_by(
        SelectionHandle::SouthEast,
        Vector::new(120.0, 84.0).expect("fixed scene resize is finite"),
        ResizeConstraints::default(),
    );
    state.active_handle = Some(SelectionHandle::SouthEast);
    state.status = "Capture region resized";
}

fn app_root_key(
    state: &mut State,
    event: &KeyEvent,
    tx: &mut Tx,
    layout: ResponsiveLayout,
) -> bool {
    match event.key {
        Key::Escape if state.cancel_style_slider() => {
            tx.instant();
            true
        }
        Key::Tab
            if state.workspace == WorkspaceState::Editing
                && !tx.focus_within("annotation-inspector") =>
        {
            if state.toggle_canvas_focus() {
                tx.focus("capture-canvas", true);
            }
            true
        }
        Key::Function(4) if state.workspace == WorkspaceState::Editing => {
            state.toggle_inspector_for_layout(layout, state.inspector_toggle_key());
            if layout.width_tier != WidthTier::Overlay {
                state.focus_docked_inspector(tx);
            }
            true
        }
        _ => false,
    }
}

fn app_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if state.capture_prompt.is_some() {
        if event.key == Key::Escape {
            state.capture_prompt = None;
        }
        return true;
    }
    if state.settings_open {
        return settings::key(state, event, tx);
    }
    match event.key {
        Key::Command('n') => {
            state.new_screenshot();
            true
        }
        Key::Command('c') if state.workspace == WorkspaceState::Editing => {
            state.emit_editor(EditorIntent::Copy, "Copy requested");
            true
        }
        Key::Command('s') if state.workspace == WorkspaceState::Editing => {
            state.emit_editor(EditorIntent::Save, "Save requested");
            true
        }
        Key::Command('0') if state.workspace == WorkspaceState::Editing => {
            state.set_fit();
            true
        }
        Key::Command('1') if state.workspace == WorkspaceState::Editing => {
            state.set_actual_pixels();
            true
        }
        Key::Command('+' | '=') if state.workspace == WorkspaceState::Editing => {
            state.zoom_canvas_by_step(true)
        }
        Key::Command('-' | '_') if state.workspace == WorkspaceState::Editing => {
            state.zoom_canvas_by_step(false)
        }
        Key::Tab
            if state.workspace == WorkspaceState::Editing
                && !tx.focus_within("annotation-inspector") =>
        {
            if state.toggle_canvas_focus() {
                tx.focus("capture-canvas", true);
            }
            true
        }
        Key::Function(4) if state.workspace == WorkspaceState::Editing => {
            state.toggle_inspector_from_keyboard();
            if !state.inspector_uses_drawer {
                state.focus_docked_inspector(tx);
            }
            true
        }
        Key::Command('z') if state.workspace == WorkspaceState::Editing => {
            if state.undo_count() > 0 {
                state.undo();
            }
            true
        }
        Key::Command('y') if state.workspace == WorkspaceState::Editing => {
            if state.redo_count() > 0 {
                state.redo();
            }
            true
        }
        Key::Text(ref value) if state.workspace == WorkspaceState::Editing && value.len() == 1 => {
            let tool = match value.as_bytes()[0].to_ascii_lowercase() {
                b'v' => EditorTool::Select,
                b'p' => EditorTool::Pen,
                b'e' => EditorTool::Eraser,
                b'h' => EditorTool::Highlighter,
                b'l' => EditorTool::Line,
                b'a' => EditorTool::Arrow,
                b's' => state.last_shape.unwrap_or(EditorTool::Rectangle),
                b't' => EditorTool::Text,
                b'1' => EditorTool::Step,
                b'c' => EditorTool::Crop,
                b'?' => {
                    state.help_visible = !state.help_visible;
                    state.emit_capture(CaptureIntent::ShowHelp, "Keyboard help toggled");
                    return true;
                }
                _ => return false,
            };
            state.activate_tool(tool);
            true
        }
        Key::Text(ref text) if text == "?" => {
            state.help_visible = !state.help_visible;
            state.emit_capture(CaptureIntent::ShowHelp, "Keyboard help toggled");
            true
        }
        Key::Escape if state.workspace == WorkspaceState::Capturing => {
            state.workspace = WorkspaceState::Empty;
            state.emit_capture(CaptureIntent::CancelSelection, "Capture cancelled");
            true
        }
        _ if state.uses_legacy_capture_selection() => state.selection_key(event),
        _ => false,
    }
}

type Scene = (&'static str, fn(&mut State));

static SCENES: &[Scene] = &[
    ("empty", empty_scene),
    ("settings", settings_scene),
    ("capturing", capturing_scene),
    ("editor-dark", dark_scene),
    ("editor-light", light_scene),
    ("standard", standard_scene),
    ("ink-fixture", ink_fixture_scene),
    ("expert", expert_scene),
    ("expert-light", expert_light_scene),
    ("expert-high-contrast", expert_high_contrast_scene),
    ("canvas-focus", canvas_focus_scene),
    ("high-contrast", high_contrast_scene),
    ("components-normal", story_normal),
    ("components-hover", story_hover),
    ("components-pressed", story_pressed),
    ("components-selected", story_selected),
    ("components-disabled", story_disabled),
    ("components-focused", story_focused),
    ("components-mixed", story_mixed),
    ("region", region_scene),
    ("selection-moved", moved_selection_scene),
    ("selection-resized", resized_selection_scene),
    ("video", video_scene),
    ("video-countdown", video_countdown_scene),
    ("annotate", annotate_scene),
];

pub fn launcher_spec() -> AppSpec<State> {
    AppSpec {
        size: (400.0, 300.0),
        min_size: Some((400.0, 300.0)),
        init: State::production,
        ..app_spec()
    }
}

pub const SETTINGS_LAUNCHER_MIN_SIZE: (u16, u16) = (800, 560);

pub fn app_spec() -> AppSpec<State> {
    AppSpec {
        scenes: SCENES,
        on_key: Some(app_key),
        min_size: Some((responsive::MIN_CLIENT_WIDTH, responsive::MIN_CLIENT_HEIGHT)),
        ..AppSpec::new("ReClip", (1280.0, 840.0), State::default, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{
        DipDelta, EditCommand, HistoryMerge, LineNode, Node, NodeId, NodeKind, NodeLocation, Rgba,
        StrokeStyle,
    };
    use runeshot_export::{PixelFormat, PixelSurface, Rgba8};
    use std::{
        sync::{Weak, mpsc},
        time::{Duration, Instant},
    };

    fn runtime() -> Runtime<State> {
        runtime_with(State::default(), true)
    }

    fn runtime_with(state: State, system_dark: bool) -> Runtime<State> {
        runtime_at(state, system_dark, (1280.0, 840.0), 1.0)
    }

    fn runtime_at(state: State, system_dark: bool, size: (f32, f32), scale: f32) -> Runtime<State> {
        let mut runtime = Runtime::new(state, view, size, Env::new(system_dark, scale));
        runtime.on_key = Some(app_key);
        runtime.frame(0.0);
        runtime
    }

    fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing keyed element: {key}"))
    }

    fn text_element(runtime: &Runtime<State>, value: &str) -> rune::ElementInfo {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.text.as_deref() == Some(value))
            .unwrap_or_else(|| panic!("missing text element: {value}"))
    }

    fn checked_state(runtime: &Runtime<State>, key: &str) -> Option<String> {
        runtime
            .accessibility_tree()
            .nodes
            .iter()
            .find(|(_, node)| node.author_id() == Some(key))
            .and_then(|(_, node)| node.toggled())
            .map(|state| format!("{state:?}"))
    }

    fn assert_checked(runtime: &Runtime<State>, key: &str, expected: Option<&str>) {
        assert_eq!(checked_state(runtime, key).as_deref(), expected, "{key}");
    }

    fn click(runtime: &mut Runtime<State>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("missing keyed control: {key}"));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
    }

    fn settle(runtime: &mut Runtime<State>) {
        for _ in 0..180 {
            if !runtime.frame(1.0 / 60.0) {
                assert!(!runtime.frame(1.0 / 60.0));
                return;
            }
        }
        panic!("runtime did not reach an idle frame");
    }

    fn close_document_and_assert_background_release(
        runtime: &mut Runtime<State>,
        background: &Weak<PixelSurface>,
    ) {
        let started = Instant::now();
        runtime.state.notify_document_closed();
        let mut idle_turns = 0;
        for _ in 0..4 {
            if background.upgrade().is_none() {
                break;
            }
            if !runtime.frame(1.0 / 60.0) {
                idle_turns += 1;
            }
            assert!(idle_turns <= 2, "background outlived two idle turns");
        }
        assert!(background.upgrade().is_none());
        settle(runtime);
        assert!(started.elapsed() < Duration::from_secs(2));
        for _ in 0..3 {
            assert!(!runtime.frame(1.0 / 60.0), "closed runtime stayed active");
        }
    }

    fn assert_near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 0.02,
            "expected {expected}, got {actual}"
        );
    }

    fn assert_checkerboard_contract(runtime: &Runtime<State>, palette: &Palette) {
        let board = element(runtime, "transparency-checkerboard");
        let captured = element(runtime, "captured-pixels");
        let canvas = element(runtime, "capture-canvas");
        let frame = element(runtime, "capture-canvas-frame");
        let [left, top, right, bottom] = frame.inset;
        assert!(frame.inset.into_iter().all(|side| side > 0.0));
        assert!(canvas.clips);
        for (actual, expected) in canvas.rect.into_iter().zip([
            frame.rect[0] + left,
            frame.rect[1] + top,
            frame.rect[2] - left - right,
            frame.rect[3] - top - bottom,
        ]) {
            assert_near(f64::from(actual), f64::from(expected));
        }
        assert_eq!(board.role, "none");
        assert_eq!(board.rect, captured.rect);
        assert_eq!(board.visible, captured.visible);
        assert_eq!(board.fill, palette.transparency_base);
        assert_eq!(captured.fill, Color::TRANSPARENT);
        assert!(board.visible[0] >= canvas.rect[0] - 0.02);
        assert!(board.visible[1] >= canvas.rect[1] - 0.02);
        assert!(board.visible[0] + board.visible[2] <= canvas.rect[0] + canvas.rect[2] + 0.02);
        assert!(board.visible[1] + board.visible[3] <= canvas.rect[1] + canvas.rect[3] + 0.02);

        let elements = runtime.elements();
        let cells = elements
            .iter()
            .filter(|element| {
                element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("transparency-checker-cell-"))
            })
            .collect::<Vec<_>>();
        assert!(!cells.is_empty());
        assert!(cells.len() <= MAX_CHECKER_ALTERNATE_CELLS);
        for cell in cells {
            assert_eq!(cell.role, "none");
            assert_eq!(cell.fill, palette.transparency_alternate);
            assert!(cell.rect[0] >= board.rect[0] - 0.02);
            assert!(cell.rect[1] >= board.rect[1] - 0.02);
            assert!(cell.rect[0] + cell.rect[2] <= board.rect[0] + board.rect[2] + 0.02);
            assert!(cell.rect[1] + cell.rect[3] <= board.rect[1] + board.rect[3] + 0.02);
        }
        let board_index = elements
            .iter()
            .position(|element| element.key.as_deref() == Some("transparency-checkerboard"))
            .expect("checkerboard exists");
        let captured_index = elements
            .iter()
            .position(|element| element.key.as_deref() == Some("captured-pixels"))
            .expect("captured pixels exist");
        assert!(board_index < captured_index);
        assert!(
            runtime
                .accessibility_tree()
                .nodes
                .iter()
                .all(|(_, node)| node.author_id() != Some("transparency-checkerboard"))
        );
    }

    fn live_document_state() -> State {
        live_document_state_with_size(1_600, 900)
    }

    #[test]
    fn pen_defaults_and_shared_width_sync_without_mutating_content_or_highlighter_color() {
        let mut first = live_document_state();
        let mut other = live_document_state();
        let generation = other.document_runtime().unwrap().generation();
        let mut marker = other.drawing_style(EditorTool::Highlighter);
        other.activate_tool(EditorTool::Pan);
        first.change_app_setting(PreferenceChange::SetPenWidth(14));
        marker.0.width = 14.0;
        first.change_app_setting(PreferenceChange::SetPenColor([40, 55, 80]));
        first.change_app_setting(PreferenceChange::SetPenOpacity(62));
        first.change_app_setting(PreferenceChange::SetPenSmoothing(40));
        let snapshot = first.settings_preferences.clone();
        other.sync_settings_preferences(&snapshot);
        let mut next = live_document_state();
        next.apply_preferences(&snapshot);
        for state in [&first, &other, &next] {
            assert_eq!(
                state.drawing_style(EditorTool::Pen),
                snapshot.editor.pen.brush()
            );
            assert_eq!(state.settings_preferences.editor.pen.smoothing, 40);
            assert_eq!(state.drawing_style(EditorTool::Highlighter), marker);
        }
        assert_eq!(other.active_editor_tool(), EditorTool::Pan);
        assert_eq!(generation, other.document_runtime().unwrap().generation());
    }

    #[test]
    fn explicit_pan_restores_the_view_on_tool_switch_and_escape() {
        let mut state = live_document_state();
        state.activate_tool(EditorTool::Pan);
        let mut ui = runtime_at(state, true, (1280.0, 720.0), 1.5);
        settle(&mut ui);
        let rt = ui.state.document_runtime().unwrap();
        let start = rt.view().canvas().center_document_point();
        let revision = rt.generation();
        let (x, y) = ui.find("capture-canvas").unwrap();
        for switch_tool in [false, true] {
            ui.pointer_down(x, y);
            ui.pointer_move(x + 65.0, y + 10.0);
            ui.frame(0.0);
            assert_ne!(
                ui.state
                    .document_runtime()
                    .unwrap()
                    .view()
                    .canvas()
                    .center_document_point(),
                start
            );
            if switch_tool {
                ui.update(|s, _| s.activate_tool(EditorTool::Pen));
            } else {
                ui.key(KeyEvent::from(Key::Escape));
            }
            ui.pointer_up(x + 65.0, y + 10.0);
            ui.frame(0.0);
            let rt = ui.state.document_runtime().unwrap();
            assert_eq!(rt.view().canvas().center_document_point(), start);
            assert_eq!(rt.generation(), revision);
        }
        assert_eq!(ui.state.active_editor_tool(), EditorTool::Pen);
    }

    #[test]
    fn numeric_transform_validates_input_and_restores_canvas_focus() {
        let mut state = live_document_state();
        state.change_app_setting(PreferenceChange::SetEveryShapeFreeTransform(true));
        state.activate_tool(EditorTool::Select);
        let inspector = state
            .document_runtime
            .as_mut()
            .unwrap()
            .view_mut()
            .inspector_mut();
        inspector.set_active_tab(DocumentInspectorTab::Style);
        inspector.set_collapsed(false);
        let mut ui = runtime_at(state, true, (1500.0, 940.0), 1.0);
        settle(&mut ui);
        let rt = ui.state.document_runtime().unwrap();
        let id = *rt.view().selected_nodes().first().unwrap();
        let old = rt.editor().document().world_bounds(id).unwrap();
        let revision = rt.generation();
        assert!(ui.find("transform-section-body").is_none());
        click(&mut ui, "transform-section-header");
        settle(&mut ui);
        ui.update(|_, tx| tx.focus("transform-Width", true));
        ui.frame(0.0);
        for value in ["-4", "150"] {
            ui.key(KeyEvent::from(Key::Command('a')));
            ui.key(KeyEvent::from(Key::Text(value.into())));
            ui.key(KeyEvent::from(Key::Enter));
            ui.frame(0.0);
            if value == "-4" {
                assert_eq!(ui.state.document_runtime().unwrap().generation(), revision);
                assert!(element(&ui, "transform-Width").focused);
            }
        }
        assert!(element(&ui, "capture-canvas").focused);
        let new = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .world_bounds(id)
            .unwrap();
        assert_near(new.left(), old.left());
        assert_near(new.size().width(), 150.0);
        ui.update(|s, _| s.undo());
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .world_bounds(id)
                .unwrap(),
            old
        );
        let ends = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .world_endpoints(id)
            .unwrap();
        ui.update(|_, tx| tx.focus("transform-EndX", true));
        ui.frame(0.0);
        ui.key(KeyEvent::from(Key::Command('a')));
        ui.key(KeyEvent::from(Key::Text("462".into())));
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.0);
        let next = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .world_endpoints(id)
            .unwrap();
        assert_eq!(ends[0], next[0]);
        assert_near(next[1].x(), 462.0);
        assert_near(next[1].y(), ends[1].y());
    }

    #[test]
    fn canvas_text_shows_line_breaks_and_reopens_in_place() {
        let mut ui = runtime_at(
            live_document_state_with_size(400, 240),
            true,
            (1600., 900.),
            1.5,
        );
        settle(&mut ui);
        let initial_undo_count = ui.state.undo_count();
        let initial_node_count = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes()
            .len();
        click(&mut ui, "tool-text");
        let (x, y) = ui.find("capture-canvas").unwrap();
        let click_at = |ui: &mut Runtime<State>, x, y| {
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.);
        };
        let input = "annotation-text-input";
        click_at(&mut ui, x, y);
        assert!(element(&ui, input).focused);
        ui.key(KeyEvent::from(Key::Text("First".into())));
        ui.frame(0.);
        let first = element(&ui, input).rect;
        assert!((first[0] - x).abs() <= 1. && (first[1] - y).abs() <= 1.);

        let mut newline = KeyEvent::from(Key::Enter);
        newline.mods.shift = true;
        ui.key(newline);
        ui.frame(0.);
        let second = element(&ui, input).rect;
        let line_height = second[3] - first[3];
        assert!(line_height >= 0.75 * first[3], "{first:?} -> {second:?}");
        ui.key(KeyEvent::from(Key::Text("Second".into())));
        ui.frame(0.);
        assert_eq!(ui.state.undo_count(), initial_undo_count);
        assert!(
            ui.text_offset_at(input, first[0] + 1., first[1] + 1.5 * line_height) >= Some(6),
            "the second line is editable before confirmation"
        );

        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.);
        assert!(ui.find(input).is_none());
        let runtime = ui.state.document_runtime().unwrap();
        let nodes = runtime.editor().document().nodes();
        assert_eq!(nodes.len(), initial_node_count + 1);
        let node = nodes.last().unwrap();
        let NodeKind::Text(text) = node.kind() else {
            panic!("expected text");
        };
        assert_eq!(text.text, "First\nSecond");
        let id = node.id();
        let origin = runtime.view().canvas().document_to_viewport(
            DocumentPoint::new(text.bounds.left(), text.bounds.top()).unwrap(),
        );
        assert!((origin.x() - f64::from(x)).abs() <= 1.);
        assert!((origin.y() - f64::from(y)).abs() <= 1.);

        click_at(&mut ui, x + 8., y + 8.);
        assert!(
            ui.find(input).is_none(),
            "a single Select click just selects"
        );
        click_at(&mut ui, x + 8., y + 8.);
        assert!(element(&ui, input).focused);
        ui.key(KeyEvent::from(Key::Escape));
        ui.frame(0.);
        assert!(ui.find(input).is_none());
        assert_eq!(ui.state.undo_count(), initial_undo_count + 1);

        click(&mut ui, "tool-text");
        click_at(&mut ui, x + 8., y + 8.);
        assert!(element(&ui, input).focused);
        let mut select_all = KeyEvent::from(Key::Command('a'));
        select_all.mods.cmd = true;
        ui.key(select_all);
        ui.key(KeyEvent::from(Key::Text("Revised".into())));
        ui.frame(0.);
        click_at(&mut ui, x + 200., y + 110.);
        assert!(ui.find(input).is_none());
        let nodes = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes();
        assert_eq!(nodes.len(), initial_node_count + 1);
        let node = nodes.last().unwrap();
        assert_eq!(node.id(), id);
        let NodeKind::Text(text) = node.kind() else {
            panic!("expected edited text");
        };
        assert_eq!(text.text, "Revised");
        assert_eq!(ui.state.undo_count(), initial_undo_count + 2);

        click_at(&mut ui, x + 120., y + 50.);
        assert!(element(&ui, input).focused, "Smart mode resumes Text");
    }

    #[test]
    fn drawn_text_stays_in_its_box_and_can_reflow_from_the_edit_handle() {
        let mut state = live_document_state_with_size(400, 240);
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        let mut ui = runtime_at(state, true, (1600., 900.), 1.5);
        settle(&mut ui);
        let input = "annotation-text-input";
        click(&mut ui, "tool-text");
        let (x, y) = ui.find("capture-canvas").unwrap();
        let start = (x - 120.0, y - 100.0);
        let end = (x + 60.0, y - 25.0);
        ui.pointer_down(start.0, start.1);
        ui.pointer_move(end.0, end.1);
        ui.pointer_up(end.0, end.1);
        ui.frame(0.0);
        let initial_box = element(&ui, input).rect;
        assert!(element(&ui, input).focused);
        let value = "Packing several lines of editable text into a fixed annotation box.";
        ui.key(KeyEvent::from(Key::Text(value.into())));
        ui.frame(0.0);
        assert_eq!(element(&ui, input).rect, initial_box);

        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.0);
        let (id, original) = {
            let runtime = ui.state.document_runtime().unwrap();
            let node = runtime.editor().document().nodes().last().unwrap();
            let NodeKind::Text(text) = node.kind() else {
                panic!("expected text");
            };
            assert!(!text.auto_width);
            assert_eq!(text.layout, runeshot_editor::TextLayout::Fitted);
            assert_eq!(text.text, value);
            (node.id(), text.bounds)
        };
        let undo_count = ui.state.undo_count();
        click(&mut ui, "edit-annotation-text");
        assert!(element(&ui, input).focused);
        let underlay = ui.state.text_underlay().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while underlay.ready.get() < 1.0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(underlay.ready.get(), 1.0);
        ui.frame(0.0);
        let (x, y) = ui.find("annotation-text-resize").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_move(x + 48.0, y + 24.0);
        ui.frame(0.0);
        let enlarged_box = element(&ui, input).rect;
        assert_near(f64::from(enlarged_box[2] - initial_box[2]), 48.0);
        assert_near(f64::from(enlarged_box[3] - initial_box[3]), 24.0);
        assert!(element(&ui, input).focused);
        assert_eq!(ui.state.undo_count(), undo_count);
        ui.pointer_up(x + 48.0, y + 24.0);
        ui.frame(0.0);
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.0);
        assert!(ui.find(input).is_none());
        assert_eq!(ui.state.undo_count(), undo_count + 1);
        let runtime = ui.state.document_runtime().unwrap();
        let node = runtime.editor().document().node(id).unwrap();
        let NodeKind::Text(text) = node.kind() else {
            panic!("expected text");
        };
        assert_eq!(text.bounds.left(), original.left());
        assert_eq!(text.bounds.top(), original.top());
        assert!(text.bounds.right() > original.right() && text.bounds.bottom() > original.bottom());
        assert_eq!(text.text, value);
    }

    #[test]
    fn proportional_text_resize_uses_the_configured_pixel_step_even_with_grid_snap() {
        let mut state = live_document_state_with_size(400, 240);
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        state.snap.grid = true;
        let mut ui = runtime_at(state, true, (1600., 900.), 1.5);
        settle(&mut ui);
        click(&mut ui, "tool-text");
        click(&mut ui, "capture-canvas");
        ui.key(KeyEvent::from(Key::Text("One-pixel sizing".into())));
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.0);
        let runtime = ui.state.document_runtime().unwrap();
        let document = runtime.editor().document();
        let id = document.nodes().last().unwrap().id();
        let before = document.world_bounds(id).unwrap();
        let dip = ui_scalar(runtime.view().canvas().dip_scale());
        let handle = format!("selected-node-handle-{}-e", id.as_uuid());
        ui.physical_input(rune::PhysicalInput::Modifiers(rune::Mods {
            shift: true,
            ..Default::default()
        }));
        ui.frame(0.0);
        let resize = |ui: &mut Runtime<State>, width_increase: f32| {
            let (x, y) = ui.find(&handle).unwrap();
            let new_x = x + width_increase * dip;
            ui.pointer_down(x, y);
            ui.pointer_move(new_x, y);
            ui.pointer_up(new_x, y);
            ui.frame(0.0);
        };
        resize(&mut ui, 1.0);
        let runtime = ui.state.document_runtime().unwrap();
        let resized = runtime.editor().document().world_bounds(id).unwrap();
        assert_near(resized.size().width(), before.size().width() + 1.0);

        ui.physical_input(rune::PhysicalInput::Modifiers(rune::Mods::default()));
        ui.update(|_, tx| tx.focus("annotation-Shift resize step-plus", true));
        ui.frame(0.0);
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.0);
        assert_near(ui.state.text_shift_resize_step(), 2.0);
        ui.physical_input(rune::PhysicalInput::Modifiers(rune::Mods {
            shift: true,
            ..Default::default()
        }));
        ui.frame(0.0);
        resize(&mut ui, 2.0);
        let runtime = ui.state.document_runtime().unwrap();
        let resized = runtime.editor().document().world_bounds(id).unwrap();
        assert_near(resized.size().width(), before.size().width() + 3.0);
        assert_near(
            resized.size().height(),
            before.size().height() * resized.size().width() / before.size().width(),
        );
    }

    #[test]
    fn annotation_tools_pointer_workflow_creates_every_drawable_and_applies_crop() {
        let mut ui = runtime_at(
            live_document_state_with_size(400, 240),
            true,
            (1600., 900.),
            1.5,
        );
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::Function(4)));
        settle(&mut ui);
        click(&mut ui, "tab-style");
        let (x, y) = ui.find("capture-canvas").unwrap();
        for (tool, menu, command) in [
            (EditorTool::Line, Some("shapes-split-menu"), "menu-line"),
            (EditorTool::Arrow, None, "tool-arrow"),
            (
                EditorTool::Rectangle,
                Some("shapes-split-menu"),
                "menu-rectangle",
            ),
            (
                EditorTool::RoundedRectangle,
                Some("shapes-split-menu"),
                "menu-rounded-rectangle",
            ),
            (
                EditorTool::Ellipse,
                Some("shapes-split-menu"),
                "menu-ellipse",
            ),
            (EditorTool::Step, None, "tool-step"),
            (EditorTool::Blur, Some("effects-split-menu"), "menu-blur"),
            (
                EditorTool::Pixelate,
                Some("effects-split-menu"),
                "menu-pixelate",
            ),
            (
                EditorTool::Redact,
                Some("effects-split-menu"),
                "menu-redact",
            ),
            (EditorTool::Text, None, "tool-text"),
        ] {
            if let Some(menu) = menu {
                click(&mut ui, menu);
            }
            click(&mut ui, command);
            assert_eq!(ui.state.active_editor_tool(), tool);
            let expected = ui.state.undo_count() + 1;
            ui.pointer_down(x - 30., y - 15.);
            ui.pointer_move(x + 26., y + 19.);
            ui.frame(0.);
            assert!(
                ui.find("annotation-draft").is_some(),
                "{tool:?} missing draft"
            );
            ui.pointer_up(x + 26., y + 19.);
            ui.frame(0.);
            if tool == EditorTool::Text {
                assert!(ui.find("annotation-text-input").is_some());
                ui.key(KeyEvent::from(Key::Text("Rune".into())));
                ui.key(KeyEvent::from(Key::Enter));
                ui.frame(0.);
            }
            assert_eq!(
                ui.state.undo_count(),
                expected,
                "{tool:?} did not commit: {:?}",
                ui.state.error_message
            );
            let runtime = ui.state.document_runtime().unwrap();
            let new_node = runtime.editor().document().nodes().last().unwrap();
            assert_eq!(
                runtime.view().selected_nodes(),
                &[new_node.id()].into_iter().collect()
            );
            assert_eq!(ui.state.active_editor_tool(), EditorTool::Select);
            let node_key = new_node.id().as_uuid().to_string();
            if matches!(tool, EditorTool::Line | EditorTool::Arrow) {
                assert!(ui.find("selected-endpoint-start").is_some());
                assert!(ui.find("selected-endpoint-end").is_some());
                assert!(
                    ui.find(&format!("selected-node-chrome-{node_key}"))
                        .is_none()
                );
            } else {
                assert!(
                    ui.find(&format!("selected-node-handle-{node_key}-se"))
                        .is_some()
                );
            }
            let rendered = runeshot_export::flatten_document(
                runtime.background().surface(),
                runtime.editor().document(),
            )
            .unwrap();
            assert!(
                rendered.notices.is_empty(),
                "{tool:?} incomplete output: {:?}",
                rendered.notices
            );
        }
        click(&mut ui, "tool-crop");
        settle(&mut ui);
        for key in ["crop-rotate-left", "crop-rotate-right", "crop-reset"] {
            let control = element(&ui, key);
            assert_eq!(control.rect[2..], [30.0, 30.0]);
            assert!(control.focusable && control.help.is_some());
        }
        for aspect in ["1:1", "16:9", "4:3", "Free"] {
            click(&mut ui, "crop-aspect");
            settle(&mut ui);
            let label = format!("Crop aspect ratio: {aspect}");
            assert_eq!(
                element(&ui, "crop-aspect").label.as_deref(),
                Some(label.as_str())
            );
        }
        let original = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .crop();
        ui.pointer_down(x - 60., y - 30.);
        ui.pointer_move(x + 60., y + 30.);
        ui.pointer_up(x + 60., y + 30.);
        settle(&mut ui);
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .crop(),
            original
        );
        click(&mut ui, "crop-apply");
        let committed = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .crop();
        assert!(
            committed.size().width() < original.size().width(),
            "Crop Apply: document={committed:?}, original={original:?}, status={}, error={:?}",
            ui.state.status,
            ui.state.error_message
        );
        click(&mut ui, "undo");
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .crop(),
            original
        );
        click(&mut ui, "crop-rotate-right");
        settle(&mut ui);
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .view()
                .canvas()
                .quarter_turns(),
            1
        );
        click(&mut ui, "crop-cancel");
        settle(&mut ui);
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .view()
                .canvas()
                .quarter_turns(),
            0
        );
        click(&mut ui, "crop-rotate-left");
        settle(&mut ui);
        click(&mut ui, "crop-apply");
        let doc = ui.state.document_runtime().unwrap();
        assert_eq!(doc.editor().document().quarter_turns(), 3);
        let rotated =
            runeshot_export::flatten_document(doc.background().surface(), doc.editor().document())
                .unwrap();
        assert_eq!(
            (rotated.surface.width(), rotated.surface.height()),
            (240, 400)
        );
    }

    #[test]
    fn smart_drawing_reuses_pixelate_and_selects_existing_annotations() {
        let mut state = live_document_state_with_size(400, 240);
        state.activate_tool(EditorTool::Pixelate);
        state.set_fit();
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        let canvas = ui.state.document_runtime().unwrap().view().canvas().clone();
        let at = |x, y| {
            let point = canvas.document_to_viewport(DocumentPoint::new(x, y).unwrap());
            (ui_scalar(point.x()), ui_scalar(point.y()))
        };
        let drag = |ui: &mut Runtime<State>, (x, y), (end_x, end_y)| {
            ui.pointer_down(x, y);
            ui.pointer_move(end_x, end_y);
            ui.pointer_up(end_x, end_y);
            ui.frame(0.);
        };
        let initial_undo_count = ui.state.undo_count();
        drag(&mut ui, at(30., 30.), at(120., 95.));
        assert_eq!(ui.state.active_editor_tool(), EditorTool::Select);
        let first = *ui
            .state
            .document_runtime()
            .unwrap()
            .view()
            .selected_nodes()
            .first()
            .unwrap();

        drag(&mut ui, at(180., 110.), at(270., 175.));
        assert_eq!(ui.state.active_editor_tool(), EditorTool::Select);
        assert_eq!(ui.state.undo_count(), initial_undo_count + 2);
        let (x, y) = at(75., 60.);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.);
        let runtime = ui.state.document_runtime().unwrap();
        assert_eq!(
            runtime.view().selected_nodes(),
            &[first].into_iter().collect()
        );
        let before = runtime.editor().document().world_bounds(first).unwrap();
        drag(&mut ui, at(75., 60.), at(94., 78.));
        let runtime = ui.state.document_runtime().unwrap();
        assert!(
            runtime
                .editor()
                .document()
                .world_bounds(first)
                .unwrap()
                .left()
                > before.left()
        );
        assert_eq!(ui.state.undo_count(), initial_undo_count + 3);

        ui.state.activate_tool(EditorTool::Select);
        ui.frame(0.);
        drag(&mut ui, at(300., 115.), at(340., 150.));
        assert_eq!(ui.state.active_editor_tool(), EditorTool::Select);
        assert_eq!(ui.state.undo_count(), initial_undo_count + 3);
    }

    #[test]
    fn drawing_tool_settings_control_repeating_and_overlapping_annotations() {
        for (setting, behavior, expected_commits) in [
            ("settings-drawing-keep", DrawingToolBehavior::KeepDrawing, 2),
            (
                "settings-drawing-select",
                DrawingToolBehavior::SwitchToSelect,
                1,
            ),
        ] {
            let mut state = live_document_state_with_size(400, 240);
            state.set_fit();
            state.show_app_settings();
            let mut ui = runtime_with(state, true);
            settle(&mut ui);
            click(&mut ui, "settings-appearance");
            assert_checked(&ui, "settings-drawing-smart", Some("True"));
            click(&mut ui, setting);
            assert_checked(&ui, setting, Some("True"));
            assert_eq!(
                ui.state.settings_preferences.editor.drawing_tool_behavior,
                behavior
            );
            click(&mut ui, "settings-back");
            ui.state.activate_tool(EditorTool::Redact);
            ui.frame(0.);
            settle(&mut ui);
            let canvas = ui.state.document_runtime().unwrap().view().canvas().clone();
            let at = |x, y| {
                let point = canvas.document_to_viewport(DocumentPoint::new(x, y).unwrap());
                (ui_scalar(point.x()), ui_scalar(point.y()))
            };
            let node_count = |ui: &Runtime<State>| {
                ui.state
                    .document_runtime()
                    .unwrap()
                    .editor()
                    .document()
                    .nodes()
                    .len()
            };
            let initial_count = node_count(&ui);
            for (start, end) in [
                (at(30., 30.), at(120., 95.)),
                (at(75., 60.), at(150., 135.)),
            ] {
                ui.pointer_down(start.0, start.1);
                ui.pointer_move(end.0, end.1);
                ui.pointer_up(end.0, end.1);
                ui.frame(0.);
            }
            assert_eq!(node_count(&ui), initial_count + expected_commits);
            assert_eq!(
                ui.state.active_editor_tool(),
                if behavior == DrawingToolBehavior::KeepDrawing {
                    EditorTool::Redact
                } else {
                    EditorTool::Select
                },
            );
        }
    }

    #[test]
    fn export_holds_one_revision_and_leaves_the_document_savepoint_untouched() {
        let mut state = live_document_state();
        let revision = state.document_runtime().unwrap().editor().revision();
        let snapshot = state.begin_image_export().unwrap();
        assert!(state.begin_image_export().is_none());
        assert_eq!(
            snapshot.token(),
            state.document_runtime().unwrap().operation_token()
        );
        state.finish_image_export("Export cancelled");
        assert!(state.document_runtime().unwrap().is_dirty());
        assert_eq!(
            state.document_runtime().unwrap().editor().revision(),
            revision
        );
        assert!(state.begin_image_export().is_some());
    }

    #[test]
    fn selected_objects_nudge_duplicate_and_delete_from_the_focused_canvas() {
        let mut state = live_document_state();
        state.activate_tool(EditorTool::Select);
        let mut ui = runtime_at(state, true, (1280.0, 720.0), 1.5);
        settle(&mut ui);
        ui.update(|_, tx| tx.focus("capture-canvas", true));
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        let id = *rt.view().selected_nodes().first().unwrap();
        let bounds = rt.editor().document().world_bounds(id).unwrap();
        let zoom = rt.view().canvas().dip_scale();
        ui.key(KeyEvent::from(Key::Right));
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        assert_near(
            rt.editor().document().world_bounds(id).unwrap().left(),
            bounds.left() + 1.0,
        );
        ui.key(KeyEvent::from(Key::Command('d')));
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        let copy = *rt.view().selected_nodes().first().unwrap();
        assert_ne!(id, copy);
        assert_near(
            rt.editor().document().world_bounds(copy).unwrap().left(),
            bounds.left() + 1.0 + 8.0 / zoom,
        );
        ui.key(KeyEvent::from(Key::Delete));
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        assert!(rt.editor().document().node(copy).is_none());
        assert!(rt.editor().document().node(id).is_some());
        ui.update(|s, _| s.undo());
        assert!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .node(copy)
                .is_some()
        );
    }

    #[test]
    fn select_marquee_cancel_and_endpoint_drag_use_real_canvas_coordinates() {
        let mut state = live_document_state();
        state.activate_tool(EditorTool::Select);
        state.set_fit();
        let mut ui = runtime_at(state, true, (1440.0, 900.0), 1.5);
        settle(&mut ui);
        let rt = ui.state.document_runtime().unwrap();
        let id = *rt.view().selected_nodes().first().unwrap();
        let original = rt.editor().document().world_endpoints(id).unwrap();
        let point = |ui: &Runtime<State>, p| {
            let p = ui
                .state
                .document_runtime()
                .unwrap()
                .view()
                .canvas()
                .document_to_viewport(p);
            (ui_scalar(p.x()), ui_scalar(p.y()))
        };
        let (x, y) = point(&ui, original[1]);
        let revision = rt.editor().revision();
        ui.pointer_down(x, y);
        ui.pointer_move(x + 30.0, y + 20.0);
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        assert_eq!(rt.editor().revision(), revision);
        assert_eq!(
            rt.editor().document().world_endpoints(id).unwrap(),
            original
        );
        assert_ne!(ui.find("selected-endpoint-end").unwrap(), (x, y));
        assert!(ui.find("transform-preview-vector").is_some());
        let preview = ui.state.transform_preview().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while preview.ready.get() < 1.0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(preview.ready.get(), 1.0);
        assert_eq!(&preview.pixels.rgba()[..4], &[18, 52, 86, 255]);
        ui.pointer_up(x + 30.0, y + 20.0);
        ui.frame(0.0);
        let rt = ui.state.document_runtime().unwrap();
        let changed = rt.editor().document().world_endpoints(id).unwrap();
        assert_eq!(changed[0], original[0]);
        assert_ne!(changed[1], original[1]);
        ui.update(|s, _| s.undo());
        let a = point(&ui, DocumentPoint::new(50.0, 60.0).unwrap());
        let b = point(&ui, DocumentPoint::new(720.0, 620.0).unwrap());
        ui.pointer_down(a.0, a.1);
        ui.pointer_move(b.0, b.1);
        ui.frame(0.0);
        assert!(ui.find("annotation-selection-marquee").is_some());
        ui.key(KeyEvent::from(Key::Escape));
        ui.pointer_up(b.0, b.1);
        ui.frame(0.0);
        assert_eq!(
            ui.state.document_runtime().unwrap().view().selected_nodes(),
            &[id].into_iter().collect()
        );
        ui.update(|s, _| {
            s.document_runtime
                .as_mut()
                .unwrap()
                .view_mut()
                .set_selected_nodes([])
        });
        ui.pointer_down(a.0, a.1);
        ui.pointer_move(b.0, b.1);
        ui.pointer_up(b.0, b.1);
        ui.frame(0.0);
        assert_eq!(
            ui.state.document_runtime().unwrap().view().selected_nodes(),
            &[id].into_iter().collect()
        );
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .world_endpoints(id)
                .unwrap(),
            original
        );
    }

    #[test]
    fn resizing_a_shape_beneath_another_layer_previews_the_final_pixels_before_release() {
        let mut state = live_document_state_with_size(600, 450);
        state.activate_tool(EditorTool::Select);
        state.set_fit();
        let bounds = DocumentRect::from_xywh(50.0, 65.0, 115.0, 70.0).unwrap();
        let id = NodeId::new();
        let node = Node::new(
            id,
            NodeKind::Rectangle(runeshot_editor::ShapeNode {
                bounds,
                style: runeshot_editor::FillStyle {
                    fill: Some(Rgba::new(1.0, 0.25, 0.0, 0.6).unwrap()),
                    stroke: None,
                    corner_radius: 0.0,
                    corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
                },
            }),
        );
        let rt = state.document_runtime.as_mut().unwrap();
        rt.execute(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 0,
                },
                node,
            },
            HistoryMerge::Never,
        )
        .unwrap();
        rt.view_mut().set_selected_nodes([id]);
        let revision = rt.editor().revision();
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        let (x, y) = ui
            .find(&format!("selected-node-handle-{}-se", id.as_uuid()))
            .unwrap();
        let end = (x + 42.0, y + 34.0);
        for cancel in [true, false] {
            ui.pointer_down(x, y);
            ui.pointer_move(end.0, end.1);
            ui.frame(0.0);
            let rt = ui.state.document_runtime().unwrap();
            assert_eq!(rt.editor().revision(), revision);
            assert_eq!(rt.editor().document().world_bounds(id).unwrap(), bounds);
            assert!(ui.find("transform-preview-pixels").is_some());
            assert!(ui.find("transform-preview-vector").is_none());
            let preview = ui.state.transform_preview().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while preview.ready.get() < 1.0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(preview.ready.get(), 1.0);
            let pixels = preview.pixels.rgba();
            if cancel {
                ui.key(KeyEvent::from(Key::Escape));
            }
            ui.pointer_up(end.0, end.1);
            ui.frame(0.0);
            let rt = ui.state.document_runtime().unwrap();
            if cancel {
                assert!(ui.state.transform_preview().is_none());
                assert_eq!(rt.editor().revision(), revision);
            } else {
                let doc = rt.editor().document();
                let resized = doc.world_bounds(id).unwrap();
                assert!(resized.right() > bounds.right() && resized.bottom() > bounds.bottom());
                let committed = runeshot_export::flatten_document(rt.background().surface(), doc)
                    .unwrap()
                    .surface;
                assert_eq!(pixels, committed.bytes());
            }
        }
    }

    #[test]
    fn numbered_steps_apply_manual_seeds_and_undo_redo_the_sequence() {
        let mut state = live_document_state();
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        state.activate_tool(EditorTool::Step);
        state.set_fit();
        let mut ui = runtime_with(state, true);
        settle(&mut ui);

        let next_is = |ui: &Runtime<State>, number: &str| {
            assert_eq!(
                element(ui, "step-next-number").text.as_deref(),
                Some(number)
            );
            assert_eq!(
                element(ui, "step-badge-preview").label.as_deref(),
                Some(format!("Badge preview {number}").as_str())
            );
        };
        let enter_number = |ui: &mut Runtime<State>, number: &str| {
            click(ui, "step-next-number");
            ui.key(KeyEvent::from(Key::Command('a')));
            ui.key(KeyEvent::from(Key::Text(number.into())));
            settle(ui);
        };
        let badges = |ui: &Runtime<State>| {
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()
                .iter()
                .filter_map(|node| match node.kind() {
                    NodeKind::StepBadge(badge) => Some((node.id(), badge.number)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        next_is(&ui, "1");
        let number_field = element(&ui, "step-next-number").rect;
        assert_eq!(element(&ui, "step-sequence-reset").rect[1], number_field[1]);
        assert_eq!(element(&ui, "step-renumber").rect[1], number_field[1]);
        assert!(number_field[1] > element(&ui, "annotation-Size-plus").rect[1]);
        text_element(&ui, "Size  32 px");
        let history = ui.state.undo_count();
        enter_number(&mut ui, "0");
        ui.key(KeyEvent::from(Key::Enter));
        settle(&mut ui);
        assert!(element(&ui, "step-next-number").focused);
        text_element(&ui, "Enter a whole number from 1 to 4,294,967,295.");
        ui.key(KeyEvent::from(Key::Escape));
        settle(&mut ui);
        next_is(&ui, "1");

        enter_number(&mut ui, "12");
        next_is(&ui, "12");
        ui.key(KeyEvent::from(Key::Enter));
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), history);
        click(&mut ui, "capture-canvas");
        settle(&mut ui);
        let first = badges(&ui)[0];
        assert_eq!(first.1, 12);
        click(&mut ui, "tool-step");
        settle(&mut ui);
        next_is(&ui, "13");
        for _ in 0..2 {
            ui.key(KeyEvent::from(Key::Command('z')));
            settle(&mut ui);
            assert!(badges(&ui).is_empty());
            next_is(&ui, "12");
            ui.key(KeyEvent::from(Key::Command('y')));
            settle(&mut ui);
            assert_eq!(badges(&ui), vec![first]);
            next_is(&ui, "13");
        }

        enter_number(&mut ui, "4");
        click(&mut ui, "capture-canvas");
        settle(&mut ui);
        let second = badges(&ui)[1];
        assert_eq!(badges(&ui), vec![first, (second.0, 4)]);

        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Select);
            s.document_runtime
                .as_mut()
                .unwrap()
                .view_mut()
                .set_selected_nodes([second.0]);
            tx.focus("capture-canvas", true);
            tx.instant();
        });
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::Delete));
        settle(&mut ui);
        assert_eq!(badges(&ui), vec![first]);
        ui.key(KeyEvent::from(Key::Text("1".into())));
        settle(&mut ui);
        next_is(&ui, "5");
        ui.key(KeyEvent::from(Key::Command('z')));
        settle(&mut ui);
        assert_eq!(badges(&ui), vec![first, second]);
        next_is(&ui, "5");

        click(&mut ui, "step-renumber");
        settle(&mut ui);
        assert_eq!(badges(&ui), vec![(first.0, 1), (second.0, 2)]);
        next_is(&ui, "3");
        ui.key(KeyEvent::from(Key::Command('z')));
        settle(&mut ui);
        assert_eq!(badges(&ui), vec![first, second]);
        next_is(&ui, "5");
    }

    #[test]
    fn step_previews_while_held_and_uses_its_release_position() {
        let mut state = live_document_state_with_size(400, 240);
        state.activate_tool(EditorTool::Step);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        let (x, y) = ui.find("capture-canvas").unwrap();
        let before = ui.state.undo_count();
        let expected = ui
            .state
            .document_runtime()
            .unwrap()
            .view()
            .canvas()
            .viewport_to_document(DipPoint::new(f64::from(x + 40.), f64::from(y + 25.)).unwrap());
        ui.pointer_down(x, y);
        ui.frame(0.);
        assert!(ui.find("annotation-draft").is_some());
        ui.pointer_move(x + 40., y + 25.);
        ui.frame(0.);
        assert!(ui.find("annotation-draft").is_some());
        assert_eq!(ui.state.undo_count(), before);
        ui.pointer_up(x + 40., y + 25.);
        ui.frame(0.);
        let nodes = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes();
        let NodeKind::StepBadge(badge) = nodes.last().unwrap().kind() else {
            panic!("expected the released badge");
        };
        assert_near(badge.center.x(), expected.x());
        assert_near(badge.center.y(), expected.y());
        assert_eq!(badge.number, 1);
        assert_eq!(ui.state.undo_count(), before + 1);
        assert!(ui.find("annotation-draft").is_none());
        ui.pointer_down(x, y);
        ui.key(KeyEvent::from(Key::Escape));
        ui.pointer_up(x, y);
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), before + 1);
        ui.pointer_down(x, y);
        ui.pointer_move(0., 0.);
        ui.pointer_up(0., 0.);
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), before + 1);
    }

    #[test]
    fn canvas_sampler_keeps_one_slot_and_ctrl_click_sets_the_next_redaction_color() {
        use runeshot_export::{PixelFormat, PixelSurface, Rgba8};

        let plain = Rgba8 {
            red: 16,
            green: 32,
            blue: 48,
            alpha: 255,
        };
        let mut surface = PixelSurface::new(96, 60, PixelFormat::Rgba8, plain).unwrap();
        for (x, y, red) in [(20, 20, 20), (21, 20, 60), (20, 21, 100), (21, 21, 140)] {
            surface
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red,
                        green: 120,
                        blue: 160,
                        alpha: 255,
                    },
                )
                .unwrap();
        }
        let pixels = Pixels::new();
        pixels.set(surface.width(), surface.height(), surface.bytes().to_vec());
        let runtime = DocumentRuntime::new(
            DocumentId::new(),
            surface,
            DipRect::from_xywh(0., 0., 960., 540.).unwrap(),
            1.,
        )
        .unwrap();
        let mut state = State::with_document_runtime(runtime, mpsc::channel().0);
        state.set_capture_pixels(pixels);
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        state.activate_tool(EditorTool::Pen);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        let window_point = |ui: &Runtime<State>, x, y| {
            let point = ui
                .state
                .document_runtime()
                .unwrap()
                .view()
                .canvas()
                .document_to_viewport(DocumentPoint::new(x, y).unwrap());
            (point.x() as f32, point.y() as f32)
        };
        let palette = ui.state.settings_preferences.editor.pen.palette.clone();
        let (x, y) = window_point(&ui, 21., 21.);
        click(&mut ui, "sample-canvas-color");
        ui.pointer_move(x, y);
        ui.frame(0.);
        assert!(ui.find("color-sample-reticle").is_some());
        ui.key(KeyEvent::from(Key::Escape));
        settle(&mut ui);
        assert!(!ui.state.color_sampling_active());
        assert_eq!(ui.state.settings_preferences.editor.pen.sampled_color, None);
        ui.update(|s, _| s.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut ui);
        let (x, y) = window_point(&ui, 21., 21.);
        click(&mut ui, "rail-eyedropper");
        assert_checked(&ui, "rail-eyedropper", Some("True"));
        assert_eq!(ui.state.active_editor_tool(), EditorTool::Pen);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        settle(&mut ui);
        assert_checked(&ui, "rail-eyedropper", Some("False"));
        assert_eq!(ui.state.undo_count(), 0);
        assert_eq!(
            ui.state.settings_preferences.editor.pen.sampled_color,
            Some([80, 120, 160])
        );
        assert_eq!(
            ui.state.settings_preferences.editor.pen.color,
            [80, 120, 160]
        );
        assert_checked(&ui, "sampled-color-swatch", Some("True"));

        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Redact);
            tx.instant();
        });
        settle(&mut ui);
        let modifiers = |ui: &mut Runtime<State>, held| {
            let mods = rune::Mods {
                ctrl: held,
                cmd: held,
                ..Default::default()
            };
            ui.physical_input(rune::PhysicalInput::Modifiers(mods));
            ui.update(|s, tx| s.canvas_modifiers_changed(mods, tx));
            ui.frame(0.);
        };
        let (plain_x, plain_y) = window_point(&ui, 60., 25.);
        ui.pointer_move(plain_x, plain_y);
        ui.frame(0.);
        modifiers(&mut ui, true);
        assert!(ui.find("color-sample-reticle").is_some());
        ui.pointer_down(plain_x, plain_y);
        ui.frame(0.);
        modifiers(&mut ui, false);
        ui.pointer_up(plain_x, plain_y);
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), 0);
        assert_eq!(
            ui.state.settings_preferences.editor.pen.sampled_color,
            Some([16, 32, 48])
        );
        let (start_x, start_y) = window_point(&ui, 10., 10.);
        let (end_x, end_y) = window_point(&ui, 35., 32.);
        ui.pointer_down(start_x, start_y);
        ui.pointer_move(end_x, end_y);
        ui.pointer_up(end_x, end_y);
        settle(&mut ui);
        let nodes = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes();
        let NodeKind::SecureRedaction(redaction) = nodes.last().unwrap().kind() else {
            panic!("expected Secure Redaction");
        };
        assert_eq!(redaction.fill, style_inspector::rgb([16, 32, 48]));
        modifiers(&mut ui, true);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        modifiers(&mut ui, false);
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), 1);
        assert_eq!(
            ui.state.settings_preferences.editor.pen.sampled_color,
            Some([16, 32, 48])
        );
        assert_eq!(ui.state.settings_preferences.editor.pen.palette, palette);

        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Pen);
            tx.instant();
        });
        settle(&mut ui);
        click(&mut ui, "sampled-color-swatch");
        assert_eq!(ui.state.settings_preferences.editor.pen.color, [16, 32, 48]);
    }

    #[test]
    fn drawing_tools_share_palette_and_remember_selected_width_edits() {
        use runeshot_editor::{ArrowHead, LineCap, StrokePattern};

        let mut state = live_document_state_with_size(400, 240);
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        state.activate_tool(EditorTool::Arrow);
        let mut ui = runtime_at(state, true, (1280., 900.), 1.0);
        settle(&mut ui);

        let type_into = |ui: &mut Runtime<State>, key, value: &str| {
            click(ui, key);
            ui.key(KeyEvent::from(Key::Command('a')));
            ui.key(KeyEvent::from(Key::Text(value.into())));
            ui.frame(0.);
        };
        let enter_width = |ui: &mut Runtime<State>, value| {
            type_into(ui, "width-field", value);
            ui.key(KeyEvent::from(Key::Enter));
            settle(ui);
        };
        let activate = |ui: &mut Runtime<State>, tool| {
            ui.update(|s, tx| {
                s.activate_tool(tool);
                tx.instant();
            });
            settle(ui);
        };

        click(&mut ui, "add-pen-color");
        settle(&mut ui);
        type_into(&mut ui, "settings-color-hex", "#008080");
        click(&mut ui, "settings-color-save");
        settle(&mut ui);
        assert_checked(&ui, "swatch-10", Some("True"));
        enter_width(&mut ui, "19");
        for key in [
            "stroke-dot",
            "cap-square",
            "start-head-circle",
            "end-head-open",
        ] {
            click(&mut ui, key);
            assert_checked(&ui, key, Some("True"));
        }
        let (x, y) = ui.find("capture-canvas").unwrap();
        ui.pointer_down(x - 70., y - 20.);
        ui.pointer_move(x + 65., y + 20.);
        ui.pointer_up(x + 65., y + 20.);
        settle(&mut ui);
        let first_arrow = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes()
            .last()
            .unwrap();
        let id = first_arrow.id();
        let NodeKind::Arrow(arrow) = first_arrow.kind() else {
            panic!("expected Arrow")
        };
        assert_eq!(arrow.line.style.width, 19.);
        assert_eq!(arrow.line.style.color.green(), 128.0 / 255.0);
        assert_eq!(arrow.line.style.pattern, StrokePattern::Dot);
        assert_eq!(arrow.line.style.cap, LineCap::Square);
        assert_eq!(
            (arrow.start_head, arrow.end_head),
            (ArrowHead::Circle, ArrowHead::Open)
        );
        assert_eq!(arrow.head_size, 76.);

        click(&mut ui, "manage-pen-colors");
        settle(&mut ui);
        click(&mut ui, "settings-color-edit-10");
        settle(&mut ui);
        type_into(&mut ui, "settings-color-name", "Teal");
        type_into(&mut ui, "settings-color-hex", "#007C7C");
        click(&mut ui, "settings-color-save");
        settle(&mut ui);
        click(&mut ui, "settings-back");
        settle(&mut ui);

        activate(&mut ui, EditorTool::Pen);
        assert_eq!(element(&ui, "width-field").text.as_deref(), Some("19"));
        assert_eq!(element(&ui, "swatch-10").label.as_deref(), Some("Teal"));
        click(&mut ui, "swatch-10");
        assert_eq!(
            ui.state.drawing_style(EditorTool::Pen).0.color.green(),
            124.0 / 255.0
        );
        ui.update(|_, tx| tx.focus("stroke-controls", true));
        ui.key(KeyEvent::from(Key::Right));
        settle(&mut ui);
        for tool in [
            EditorTool::Highlighter,
            EditorTool::Line,
            EditorTool::Ellipse,
        ] {
            activate(&mut ui, tool);
            assert_eq!(element(&ui, "width-field").text.as_deref(), Some("20"));
            assert!(ui.find("swatch-10").is_some());
        }

        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Select);
            s.document_runtime
                .as_mut()
                .unwrap()
                .view_mut()
                .set_selected_nodes([id]);
            tx.instant();
        });
        settle(&mut ui);
        assert_eq!(element(&ui, "width-field").text.as_deref(), Some("19"));
        enter_width(&mut ui, "23");
        let edited = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .node(id)
            .unwrap();
        let NodeKind::Arrow(arrow) = edited.kind() else {
            panic!("expected Arrow")
        };
        assert_eq!(arrow.line.style.width, 23.);
        assert_eq!(arrow.line.style.color.green(), 128.0 / 255.0);
        assert_eq!(ui.state.drawing_width(), 23.);
        activate(&mut ui, EditorTool::Ellipse);
        let (x, y) = ui.find("capture-canvas").unwrap();
        ui.pointer_down(x + 25., y - 70.);
        ui.pointer_move(x + 105., y - 15.);
        ui.pointer_up(x + 105., y - 15.);
        settle(&mut ui);
        let nodes = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes();
        let NodeKind::Ellipse(ellipse) = nodes.last().unwrap().kind() else {
            panic!("expected a new ellipse");
        };
        assert_eq!(ellipse.style.stroke.as_ref().unwrap().width, 23.);
    }

    #[test]
    fn fill_and_number_color_roles_use_the_shared_palette() {
        let mut state = live_document_state_with_size(400, 240);
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        state.activate_tool(EditorTool::Rectangle);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        click(&mut ui, "annotation-fill");
        settle(&mut ui);
        click(&mut ui, "palette-alternate");
        click(&mut ui, "swatch-red");
        let (x, y) = ui.find("capture-canvas").unwrap();
        ui.pointer_down(x - 70., y - 40.);
        ui.pointer_move(x + 65., y + 20.);
        ui.pointer_up(x + 65., y + 20.);
        settle(&mut ui);
        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Step);
            tx.instant();
        });
        settle(&mut ui);
        click(&mut ui, "palette-alternate");
        click(&mut ui, "swatch-amber");
        click(&mut ui, "capture-canvas");
        let nodes = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes();
        let NodeKind::Rectangle(shape) = nodes[nodes.len() - 2].kind() else {
            panic!("expected Rectangle")
        };
        assert_eq!(shape.style.fill.unwrap().red(), 1.);
        assert_eq!(
            shape.style.stroke.as_ref().unwrap().color.red(),
            79.0 / 255.0
        );
        let NodeKind::StepBadge(badge) = nodes.last().unwrap().kind() else {
            panic!("expected Badge")
        };
        assert_eq!(badge.text_color.red(), 243.0 / 255.0);
        assert_eq!(badge.fill.red(), 79.0 / 255.0);
    }

    #[test]
    fn capture_shortcut_records_a_physical_chord_and_waits_for_save() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut state = State::with_intent_sender(sender);
        state.show_app_settings();
        state.settings_page = settings::SettingsPage::Defaults;
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        click(&mut ui, "settings-capture-shortcut");
        let mods = rune::Mods {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        ui.physical_input(rune::PhysicalInput::Key {
            key: rune::PhysicalKeyCode::F8,
            mods,
            pressed: true,
            repeat: false,
        });
        settle(&mut ui);
        assert_eq!(
            ui.state
                .settings_shortcut_draft
                .as_ref()
                .unwrap()
                .to_string(),
            "ctrl+alt+f8"
        );
        assert!(!receiver.try_iter().any(|intent| matches!(
            intent,
            UiIntent::Settings(SettingsIntent::SaveCaptureShortcut { .. })
        )));
        click(&mut ui, "settings-capture-shortcut-save");
        assert!(receiver.try_iter().any(|intent| matches!(intent,
            UiIntent::Settings(SettingsIntent::SaveCaptureShortcut { document_id: None, shortcut })
                if shortcut == "ctrl+alt+f8")));
        assert_eq!(
            ui.state.settings_preferences.capture.shortcut,
            runeshot_app::DEFAULT_CAPTURE_SHORTCUT
        );
    }

    #[test]
    fn brush_inspector_controls_commit_defaults_and_selected_style_separately() {
        let mut state = live_document_state_with_size(120, 80);
        let runtime = state.document_runtime.as_mut().unwrap();
        runtime
            .view_mut()
            .inspector_mut()
            .set_active_tab(DocumentInspectorTab::Style);
        runtime.view_mut().inspector_mut().set_collapsed(false);
        state.activate_tool(EditorTool::Pen);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        let edits = ui.state.undo_count();
        assert!(ui.find("appearance-section-summary").is_none());
        assert!(ui.find("color-field").is_none());
        assert!(ui.find("settings-pen-smoothing").is_none());
        let [color_x, _, color_w, _] = element(&ui, "color-swatches").rect;
        for (field, slider) in [
            ("width-field", "stroke-controls"),
            ("opacity-field", "opacity-slider"),
        ] {
            let [field_x, _, field_w, _] = element(&ui, field).rect;
            let [slider_x, _, slider_w, _] = element(&ui, slider).rect;
            assert_eq!(slider_x, color_x);
            assert_eq!(slider_w, color_w);
            assert_eq!(field_x + field_w, color_x + color_w);
        }
        click(&mut ui, "swatch-red");
        assert_eq!(ui.state.drawing_style(EditorTool::Pen).0.color.red(), 1.0);
        click(&mut ui, "add-pen-color");
        settle(&mut ui);
        assert!(element(&ui, "settings-color-hex").focused);
        ui.key(KeyEvent::from(Key::Escape));
        settle(&mut ui);
        assert!(!ui.state.settings_open);
        assert!(element(&ui, "add-pen-color").focused);
        click(&mut ui, "add-pen-color");
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::Command('a')));
        ui.key(KeyEvent::from(Key::Text("#008080".into())));
        click(&mut ui, "settings-color-save");
        settle(&mut ui);
        assert!(!ui.state.settings_open);
        assert!(element(&ui, "add-pen-color").focused);
        assert_eq!(element(&ui, "swatch-10").label.as_deref(), Some("#008080"));
        for (field, value) in [("width-field", "9"), ("opacity-field", "45")] {
            click(&mut ui, field);
            ui.key(KeyEvent::from(Key::Command('a')));
            ui.key(KeyEvent::from(Key::Text(value.into())));
            ui.key(KeyEvent::from(Key::Enter));
            settle(&mut ui);
        }
        let (style, opacity) = ui.state.drawing_style(EditorTool::Pen);
        assert_eq!(style.color.green(), 128.0 / 255.0);
        assert_eq!(style.width, 9.0);
        assert_eq!(opacity.get(), 0.45);
        assert_eq!(ui.state.undo_count(), edits);
        click(&mut ui, "capture-canvas");
        assert_eq!(ui.state.undo_count(), edits + 1);
        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Select);
            let r = s.document_runtime.as_mut().unwrap();
            let stroke = r.editor().document().nodes().last().unwrap().id();
            r.view_mut().set_selected_nodes([stroke]);
            tx.instant()
        });
        settle(&mut ui);
        click(&mut ui, "swatch-amber");
        assert_eq!(ui.state.undo_count(), edits + 2);
        ui.state.undo();
        assert_eq!(ui.state.drawing_style(EditorTool::Pen).0.width, 9.0);
        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Eraser);
            tx.instant()
        });
        settle(&mut ui);
        assert!(ui.find("color-swatches").is_none());
        text_element(&ui, "Drag to erase ink. Ctrl+click removes a whole object.");
    }

    #[test]
    fn rectangle_corner_radius_placement_defaults_to_both_and_is_editable() {
        use runeshot_editor::CornerRadiusPlacement;

        let mut state = live_document_state_with_size(600, 450);
        state.activate_tool(EditorTool::RoundedRectangle);
        state.select_inspector_tab(InspectorTab::Style);
        state.set_inspector_collapsed(false);
        state.set_fit();
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        assert_checked(&ui, "corner-radius-both", Some("True"));
        let at = |x, y| {
            let runtime = ui.state.document_runtime().unwrap();
            let point = runtime
                .view()
                .canvas()
                .document_to_viewport(DocumentPoint::new(x, y).unwrap());
            (ui_scalar(point.x()), ui_scalar(point.y()))
        };
        let (x, y) = at(185.0, 65.0);
        let (end_x, end_y) = at(380.0, 140.0);
        ui.pointer_down(x, y);
        ui.pointer_move(end_x, end_y);
        ui.pointer_up(end_x, end_y);
        settle(&mut ui);
        let placement = |ui: &Runtime<State>| {
            let runtime = ui.state.document_runtime().unwrap();
            let id = *runtime.view().selected_nodes().first().unwrap();
            let NodeKind::Rectangle(shape) = runtime.editor().document().node(id).unwrap().kind()
            else {
                panic!("expected a selected rectangle");
            };
            shape.style.corner_radius_placement
        };
        assert_eq!(placement(&ui), CornerRadiusPlacement::Both);
        for (key, expected) in [
            ("corner-radius-outside", CornerRadiusPlacement::Outside),
            ("corner-radius-inside", CornerRadiusPlacement::Inside),
        ] {
            click(&mut ui, key);
            assert_checked(&ui, key, Some("True"));
            assert_eq!(placement(&ui), expected);
        }
        ui.state.undo();
        assert_eq!(placement(&ui), CornerRadiusPlacement::Outside);
        click(&mut ui, "corner-radius-both");
        assert_eq!(placement(&ui), CornerRadiusPlacement::Both);
    }

    #[test]
    fn stroke_slider_repaints_on_drag_and_commits_only_on_release() {
        for covered in [false, true] {
            let mut state = live_document_state_with_size(600, 450);
            state.activate_tool(EditorTool::Select);
            state.select_inspector_tab(InspectorTab::Style);
            state.set_inspector_collapsed(false);
            state.set_fit();
            let runtime = state.document_runtime.as_mut().unwrap();
            if covered {
                let id = NodeId::new();
                runtime
                    .execute(
                        EditCommand::Insert {
                            location: NodeLocation {
                                parent: None,
                                index: 0,
                            },
                            node: Node::new(
                                id,
                                NodeKind::Rectangle(runeshot_editor::ShapeNode {
                                    bounds: DocumentRect::from_xywh(100.0, 170.0, 240.0, 130.0)
                                        .unwrap(),
                                    style: runeshot_editor::FillStyle {
                                        fill: None,
                                        stroke: Some(
                                            StrokeStyle::new(
                                                Rgba::new(1.0, 0.6, 0.0, 0.8).unwrap(),
                                                4.0,
                                            )
                                            .unwrap(),
                                        ),
                                        corner_radius: 0.0,
                                        corner_radius_placement:
                                            runeshot_editor::CornerRadiusPlacement::Both,
                                    },
                                }),
                            ),
                        },
                        HistoryMerge::Never,
                    )
                    .unwrap();
                runtime.view_mut().set_selected_nodes([id]);
            }
            let id = *runtime.view().selected_nodes().first().unwrap();
            let outer = runtime.editor().document().world_bounds(id).unwrap();
            let mut ui = runtime_with(state, true);
            settle(&mut ui);
            let revision = ui.state.document_runtime().unwrap().editor().revision();
            let history = ui.state.undo_count();
            let [x, y, w, h] = element(&ui, "stroke-controls").rect;
            let y = y + h / 2.0;
            let at = |width: u8| x + 5.0 + (w - 10.0) * (f32::from(width) - 1.0) / 63.0;
            let width = |ui: &Runtime<State>| {
                let doc = ui.state.document_runtime().unwrap().editor().document();
                match doc.node(id).unwrap().kind() {
                    NodeKind::Rectangle(shape) => shape.style.stroke.as_ref().unwrap().width,
                    NodeKind::Line(line) => line.style.width,
                    _ => panic!("expected a line or rectangle"),
                }
            };
            let sample = |ui: &Runtime<State>, previous: &[u8]| {
                let preview = ui.state.live_style_preview().unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    let pixels = preview.pixels.rgba();
                    if preview.ready.get() == 1.0 && pixels != previous {
                        return pixels;
                    }
                    assert!(Instant::now() < deadline, "style preview did not repaint");
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            for cancel in [true, false] {
                ui.pointer_down(at(4), y);
                ui.pointer_move(at(24), y);
                ui.frame(0.0);
                let narrow = sample(&ui, &[]);
                let first = ui.state.live_style_preview().unwrap().vector_bounds(outer);
                ui.pointer_move(at(48), y);
                ui.frame(0.0);
                assert_near(width(&ui), 4.0);
                assert_eq!(
                    ui.state.document_runtime().unwrap().editor().revision(),
                    revision
                );
                assert_eq!(ui.state.undo_count(), history);
                assert_eq!(ui.find("transform-preview-vector").is_some(), !covered);
                let held = if covered {
                    sample(&ui, &narrow)
                } else {
                    let wider = ui.state.live_style_preview().unwrap().vector_bounds(outer);
                    assert!(wider.size().height() > first.size().height());
                    narrow
                };
                if cancel {
                    ui.key(KeyEvent::from(Key::Escape));
                }
                ui.pointer_up(at(48), y);
                ui.frame(0.0);
                assert!(ui.state.live_style_preview().is_none());
                if cancel {
                    assert!(ui.state.transform_preview().is_none());
                    assert_near(width(&ui), 4.0);
                    assert_eq!(ui.state.undo_count(), history);
                } else {
                    assert!(ui.state.transform_preview().is_some());
                    assert_near(width(&ui), 48.0);
                    assert_eq!(ui.state.undo_count(), history + 1);
                    if covered {
                        let runtime = ui.state.document_runtime().unwrap();
                        let committed = runeshot_export::flatten_document(
                            runtime.background().surface(),
                            runtime.editor().document(),
                        )
                        .unwrap()
                        .surface;
                        assert_eq!(held, committed.bytes());
                    }
                    ui.state.undo();
                    assert_near(width(&ui), 4.0);
                }
            }
        }
    }

    #[test]
    fn brush_inspector_compact_drawer_uses_saved_palette_smoothing_and_eraser_size() {
        let mut state = live_document_state();
        state.activate_tool(EditorTool::Pen);
        state.select_inspector_tab(InspectorTab::Style);
        for i in 0..4 {
            state
                .settings_preferences
                .editor
                .pen
                .palette
                .push(runeshot_app::PenSwatch::new(
                    format!("Custom {i}"),
                    [1, 2, i],
                ));
        }
        let mut ui = runtime_at(state, true, (800.0, 600.0), 1.0);
        settle(&mut ui);
        let canvas = element(&ui, "capture-canvas").rect;
        let history = ui.state.undo_count();
        ui.key(KeyEvent::from(Key::Function(4)));
        settle(&mut ui);
        assert!(ui.find("swatch-13").is_none());
        click(&mut ui, "expand-brush-colors");
        settle(&mut ui);
        assert_eq!(
            element(&ui, "expand-brush-colors").help.as_deref(),
            Some("Show fewer colors")
        );
        click(&mut ui, "swatch-13");
        assert_eq!(ui.state.settings_preferences.editor.pen.color, [1, 2, 3]);
        assert_eq!(element(&ui, "capture-canvas").rect, canvas);
        assert_eq!(ui.state.drawing_smoothing(EditorTool::Pen), 100);
        assert_eq!(ui.state.drawing_smoothing(EditorTool::Highlighter), 0);
        click(&mut ui, "manage-pen-colors");
        assert!(ui.state.settings_open);
        assert_eq!(ui.state.settings_page, settings::SettingsPage::Colors);
        settle(&mut ui);
        click(&mut ui, "settings-appearance");
        settle(&mut ui);
        ui.update(|_, tx| tx.focus("settings-pen-smoothing", true));
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::Home));
        settle(&mut ui);
        assert_eq!(ui.state.drawing_smoothing(EditorTool::Pen), 0);
        ui.key(KeyEvent::from(Key::Right));
        settle(&mut ui);
        assert_eq!(ui.state.settings_preferences.editor.pen.smoothing, 1);
        ui.key(KeyEvent::from(Key::Escape));
        settle(&mut ui);
        assert!(element(&ui, "manage-pen-colors").focused);
        assert!(ui.find("settings-pen-smoothing").is_none());
        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Eraser);
            tx.instant();
        });
        settle(&mut ui);
        assert!(ui.find("color-swatches").is_none());
        ui.update(|_, tx| tx.focus("eraser-diameter-slider", true));
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::End));
        settle(&mut ui);
        assert_eq!(ui.state.eraser_diameter(), 128.0);
        assert_eq!(ui.state.undo_count(), history);
    }

    #[test]
    fn layers_follow_undo_and_redo_on_the_first_committed_frame() {
        let mut state = live_document_state_with_size(400, 300);
        state.activate_tool(EditorTool::Pen);
        state.select_inspector_tab(InspectorTab::Layers);
        state.set_inspector_collapsed(false);
        let mut ui = runtime_at(state, true, (1280.0, 780.0), 1.0);
        settle(&mut ui);
        click(&mut ui, "capture-canvas");
        let layer = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes()
            .last()
            .unwrap()
            .id();
        let row = format!("layer-{}", layer.as_uuid());
        click(&mut ui, &format!("layer-name-{}", layer.as_uuid()));
        settle(&mut ui);
        assert_eq!(element(&ui, &row).opacity, 1.0);
        ui.key(KeyEvent::from(Key::Command('z')));
        ui.frame(0.0);
        assert!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .node(layer)
                .is_none()
        );
        assert!(
            ui.state
                .document_runtime()
                .unwrap()
                .view()
                .selected_nodes()
                .is_empty()
        );
        assert!(
            !ui.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(&row) && el.opacity > 0.0)
        );
        click(&mut ui, "redo");
        let restored = element(&ui, &row);
        assert!(!restored.exiting);
        assert_eq!(restored.opacity, 1.0);
    }

    #[test]
    fn history_pages_stay_bounded_and_return_to_the_current_edit() {
        use runeshot_editor::EditCommand;

        let mut state = live_document_state_with_size(400, 300);
        state.select_inspector_tab(InspectorTab::History);
        state.set_inspector_collapsed(false);
        for _ in 0..18 {
            let before = state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()[0]
                .clone();
            let mut after = before.clone();
            after.meta_mut().visible = !before.meta().visible;
            assert!(state.commit_annotation(
                EditCommand::Replace {
                    id: before.id(),
                    before,
                    after
                },
                "Toggle visibility"
            ));
        }
        let mut ui = runtime_at(state, true, (1280.0, 780.0), 1.0);
        settle(&mut ui);
        let visible_entries = |ui: &Runtime<State>| {
            ui.elements()
                .into_iter()
                .filter(|el| {
                    !el.exiting
                        && el
                            .key
                            .as_ref()
                            .is_some_and(|key| key.starts_with("history-entry-"))
                })
                .count()
        };
        assert_eq!(visible_entries(&ui), 8);
        text_element(&ui, "Current");
        click(&mut ui, "history-page-Next");
        assert!(ui.find("history-entry-8").is_some());
        assert_eq!(visible_entries(&ui), 8);
        click(&mut ui, "history-undo");
        assert!(ui.find("history-entry-0").is_some());
        assert!(ui.find("history-entry-8").is_none());
        text_element(&ui, "Current");
        text_element(&ui, "Undone");
        for _ in 0..ui.state.undo_count() {
            ui.key(KeyEvent::from(Key::Command('z')));
            ui.frame(0.0);
        }
        assert_eq!(ui.state.undo_count(), 0);
        text_element(&ui, "Before these edits");
        assert!(visible_entries(&ui) <= 8);
        click(&mut ui, "history-redo");
        text_element(&ui, "Current");
        assert_eq!(ui.state.undo_count(), 1);
    }

    #[test]
    fn brush_inspector_layer_rename_and_reorder_follow_history() {
        let mut state = live_document_state_with_size(400, 300);
        let r = state.document_runtime.as_mut().unwrap();
        r.view_mut().inspector_mut().set_collapsed(false);
        r.view_mut().canvas_mut().set_fit();
        let lower = r.editor().document().nodes()[0].id();
        state.activate_tool(EditorTool::Pen);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        click(&mut ui, "capture-canvas");
        let upper = ui
            .state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .nodes()
            .last()
            .unwrap()
            .id();
        assert_ne!(upper, lower);
        click(&mut ui, "tab-layers");
        let row = format!("layer-name-{}", upper.as_uuid());
        click(&mut ui, &row);
        ui.update(|_, tx| tx.focus(row.clone(), true));
        settle(&mut ui);
        ui.key(KeyEvent::from(Key::Function(2)));
        settle(&mut ui);
        click(&mut ui, "layer-rename");
        ui.key(KeyEvent::from(Key::Command('a')));
        ui.key(KeyEvent::from(Key::Text("Review mark".into())));
        ui.key(KeyEvent::from(Key::Enter));
        settle(&mut ui);
        let r = ui.state.document_runtime().unwrap();
        assert_eq!(
            r.editor()
                .document()
                .node(upper)
                .unwrap()
                .meta()
                .accessibility_label
                .as_deref(),
            Some("Review mark")
        );
        let handle = format!("layer-drag-{}", upper.as_uuid());
        let dragged = format!("layer-{}", upper.as_uuid());
        let target = format!("layer-{}", lower.as_uuid());
        let regular = element(&ui, &dragged).fill;
        let regular_text = element(&ui, &row).text_color.unwrap();
        let initial_undo_count = ui.state.undo_count();
        let (x, y) = ui.find(&handle).unwrap();
        ui.pointer_down(x, y);
        ui.frame(0.0);
        assert_eq!(element(&ui, &dragged).fill, regular_text);
        assert_eq!(element(&ui, &row).text_color, Some(regular));
        ui.pointer_move(x, y + 33.0);
        ui.frame(0.0);
        assert_eq!(
            element(&ui, &target).border_color,
            Some(Palette::for_dark(true).accent)
        );
        ui.key(KeyEvent::from(Key::Escape));
        ui.frame(0.0);
        assert_eq!(element(&ui, &dragged).fill, regular);
        assert_eq!(element(&ui, &target).border_color, Some(Color::TRANSPARENT));
        assert_eq!(ui.state.undo_count(), initial_undo_count);
        ui.pointer_down(x, y);
        ui.pointer_move(x, y + 33.0);
        ui.pointer_up(x, y + 33.0);
        settle(&mut ui);
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()[0]
                .id(),
            upper
        );
        click(&mut ui, "undo");
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()[0]
                .id(),
            lower
        );
    }

    #[test]
    fn brush_inspector_mixed_selection_commits_one_slider_edit_and_rejects_invalid_input() {
        let mut state = live_document_state_with_size(400, 300);
        let r = state.document_runtime.as_mut().unwrap();
        r.view_mut()
            .inspector_mut()
            .set_active_tab(DocumentInspectorTab::Style);
        r.view_mut().inspector_mut().set_collapsed(false);
        r.view_mut().canvas_mut().set_fit();
        state.activate_tool(EditorTool::Pen);
        let mut ui = runtime_with(state, true);
        settle(&mut ui);
        click(&mut ui, "capture-canvas");
        click(&mut ui, "swatch-red");
        click(&mut ui, "capture-canvas");
        ui.update(|s, tx| {
            s.activate_tool(EditorTool::Select);
            let r = s.document_runtime.as_mut().unwrap();
            let ids = r
                .editor()
                .document()
                .nodes()
                .iter()
                .filter(|n| matches!(n.kind(), NodeKind::Stroke(_)))
                .map(Node::id)
                .collect::<Vec<_>>();
            assert_eq!(ids.len(), 2);
            r.view_mut().set_selected_nodes(ids);
            tx.instant();
        });
        settle(&mut ui);
        let before = ui.state.undo_count();
        text_element(&ui, "Color (mixed)");
        click(&mut ui, "width-field");
        ui.key(KeyEvent::from(Key::Command('a')));
        ui.key(KeyEvent::from(Key::Text("999".into())));
        ui.key(KeyEvent::from(Key::Enter));
        settle(&mut ui);
        text_element(&ui, "Enter a whole number from 1 to 64 px.");
        ui.key(KeyEvent::from(Key::Escape));
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), before);
        let [x, y, w, h] = element(&ui, "stroke-controls").rect;
        ui.pointer_down(x + w * 0.1, y + h / 2.0);
        ui.pointer_move(x + w * 0.35, y + h / 2.0);
        assert_eq!(ui.state.undo_count(), before);
        ui.pointer_up(x + w * 0.5, y + h / 2.0);
        settle(&mut ui);
        assert_eq!(ui.state.undo_count(), before + 1);
        let widths = |s: &State| {
            s.document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()
                .iter()
                .filter_map(|n| match n.kind() {
                    NodeKind::Stroke(n) => Some(n.style.width),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let current = widths(&ui.state);
        assert_eq!(current[0], current[1]);
        assert!(current[0] > 20.0);
        ui.state.undo();
        assert_eq!(widths(&ui.state), vec![3.0, 3.0]);
    }

    #[test]
    fn toolbar_draw_erase_and_history_restore_the_same_pixels_across_layouts() {
        for (size, dpi, mode) in [
            ((1600.0, 900.0), 1.0, EditorWorkspaceMode::Standard),
            ((800.0, 600.0), 1.5, EditorWorkspaceMode::Standard),
            ((1152.0, 860.0), 2.0, EditorWorkspaceMode::Expert),
        ] {
            let mut state = live_document_state();
            state.set_workspace_mode(mode);
            state.set_fit();
            let mut ui = runtime_at(state, true, size, dpi);
            settle(&mut ui);
            let expert = mode == EditorWorkspaceMode::Expert;
            click(&mut ui, if expert { "rail-pen" } else { "tool-pen" });
            let flatten = |ui: &Runtime<State>| {
                let doc = ui.state.document_runtime().unwrap();
                runeshot_export::flatten_document(
                    doc.background().surface(),
                    doc.editor().document(),
                )
                .unwrap()
                .surface
            };
            let source = flatten(&ui);
            let (x, y) = ui.find("capture-canvas").unwrap();
            ui.pointer_down(x, y);
            ui.pointer_move(x + 16.0, y);
            ui.pointer_up(x + 16.0, y);
            ui.frame(0.0);
            let drawn = flatten(&ui);
            assert!(
                source.bytes() != drawn.bytes(),
                "Pen must change image pixels"
            );
            click(&mut ui, if expert { "rail-eraser" } else { "tool-eraser" });
            ui.pointer_move(x, y);
            ui.frame(0.0);
            assert!(ui.find("eraser-brush-cursor").is_some());
            let revision = ui.state.undo_count();
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.0);
            let partial = flatten(&ui);
            assert!(
                partial != drawn && partial != source,
                "a dab preserves the far end of the stroke"
            );
            assert_eq!(ui.state.undo_count(), revision + 1);
            ui.update(|state, _| state.undo());
            ui.frame(0.0);
            let ctrl = rune::Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            };
            ui.physical_input(rune::PhysicalInput::Modifiers(ctrl));
            // App::on_modifiers delivers this separately from pointer events on native windows.
            ui.update(|state, tx| state.canvas_modifiers_changed(ctrl, tx));
            ui.frame(0.0);
            assert!(ui.find("eraser-brush-cursor").is_none());
            assert!(ui.find("eraser-target").is_some());
            assert!(ui.find("eraser-object-cursor").is_some());
            ui.pointer_move(x, y + 30.0);
            settle(&mut ui);
            assert!(ui.find("eraser-target").is_none());
            let commits = ui.stats.commits;
            for offset in 1..=32 {
                ui.pointer_move(x + offset as f32, y + 30.0);
                ui.frame(1.0 / 120.0);
            }
            assert!(
                ui.stats.commits - commits <= 2,
                "moving the Ctrl ring should update its presentation without rebuilding on each move"
            );
            let (cx, cy) = ui.find("eraser-object-cursor").unwrap();
            assert!(
                (cx - x - 32.0).abs() < 1.1 && (cy - y - 30.0).abs() < 1.1,
                "visible Ctrl ring at {cx},{cy} must follow the pointer at {},{}",
                x + 32.0,
                y + 30.0
            );
            ui.pointer_move(x, y);
            ui.frame(0.0);
            assert!(ui.find("eraser-target").is_some());
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.0);
            ui.physical_input(rune::PhysicalInput::Modifiers(rune::Mods::default()));
            ui.update(|state, tx| state.canvas_modifiers_changed(rune::Mods::default(), tx));
            ui.frame(0.0);
            assert!(
                flatten(&ui).bytes() == source.bytes(),
                "erase must recover the source"
            );
            click(&mut ui, if expert { "expert-undo" } else { "undo" });
            assert!(
                flatten(&ui).bytes() == drawn.bytes(),
                "undo must recover the stroke"
            );
            click(&mut ui, if expert { "expert-redo" } else { "redo" });
            assert!(
                flatten(&ui).bytes() == source.bytes(),
                "redo must erase the stroke"
            );
            settle(&mut ui);
        }
    }

    #[test]
    #[ignore = "release timing probe for the 4K editor budget"]
    fn pencil_and_eraser_4k_frame_timing() {
        let mut state = live_document_state_with_size(3840, 2160);
        let doc = state.document_runtime.as_mut().unwrap();
        let style = StrokeStyle::new(Rgba::new(0.2, 0.45, 0.9, 1.0).unwrap(), 3.0).unwrap();
        for index in 1..500 {
            let x = (index % 30) as f64 * 121.0;
            let y = (index / 30) as f64 * 125.0;
            let node = Node::new(
                NodeId::new(),
                NodeKind::Stroke(runeshot_editor::StrokeNode {
                    samples: [(x, y), (x + 86.0, y + 66.0)]
                        .into_iter()
                        .map(|(x, y)| {
                            runeshot_editor::StrokeSample::new(
                                DocumentPoint::new(x, y).unwrap(),
                                1.0,
                                0.0,
                                0.0,
                                0,
                            )
                            .unwrap()
                        })
                        .collect(),
                    style: style.clone(),
                }),
            );
            doc.execute(
                EditCommand::Insert {
                    location: NodeLocation {
                        parent: None,
                        index,
                    },
                    node,
                },
                HistoryMerge::Never,
            )
            .unwrap();
        }
        let token = doc.operation_token();
        let rendered =
            runeshot_export::flatten_document(doc.background().surface(), doc.editor().document())
                .unwrap()
                .surface;
        let published = Pixels::new();
        published.set(rendered.width(), rendered.height(), rendered.into_bytes());
        state.set_document_preview_pixels(token, published);
        state.set_fit();
        let mut ui = runtime_at(state, true, (1600.0, 900.0), 1.5);
        settle(&mut ui);
        let (x, y) = ui.find("capture-canvas").unwrap();
        for tool in ["tool-pen", "tool-eraser"] {
            click(&mut ui, tool);
            ui.pointer_down(x, y);
            let mut timings = Vec::with_capacity(100);
            for sample in 1..=100 {
                let start = Instant::now();
                ui.pointer_move(
                    x + sample as f32 * 1.5,
                    y + (sample as f32 / 10.0).sin() * 16.0,
                );
                ui.frame(1.0 / 60.0);
                timings.push(start.elapsed());
            }
            ui.pointer_up(x + 150.0, y);
            settle(&mut ui);
            timings.sort_unstable();
            let p95 = timings[94].as_secs_f64() * 1000.0;
            println!("{tool}: 4K / 500 nodes, pointer dispatch + Rune CPU frame p95 {p95:.2} ms");
            assert!(
                p95 < 16.7,
                "{tool} exceeded the 16.7 ms CPU frame budget: {p95:.2} ms"
            );
        }
        let mut history_timings = Vec::with_capacity(120);
        let mut previous_token = ui.state.document_runtime().unwrap().operation_token();
        for i in 0..120 {
            let start = Instant::now();
            ui.key(KeyEvent::from(Key::Command(if i % 2 == 0 {
                'z'
            } else {
                'y'
            })));
            ui.frame(1.0 / 120.0);
            history_timings.push(start.elapsed());
            let token = ui.state.document_runtime().unwrap().operation_token();
            assert_ne!(token, previous_token);
            assert!(ui.state.has_current_document_preview(token));
            previous_token = token;
        }
        history_timings.sort_unstable();
        let history_p95 = history_timings[113].as_secs_f64() * 1000.0;
        println!(
            "Undo/Redo: 4K / 500 nodes, keyboard dispatch + Rune CPU frame p95 {history_p95:.2} ms"
        );
        assert!(history_p95 < 16.7);
        for ctrl in [false, true] {
            let mods = rune::Mods {
                ctrl,
                cmd: ctrl,
                ..Default::default()
            };
            ui.physical_input(rune::PhysicalInput::Modifiers(mods));
            ui.update(|s, tx| s.canvas_modifiers_changed(mods, tx));
            settle(&mut ui);
            let commits = ui.stats.commits;
            let mut timings = Vec::with_capacity(240);
            for i in 0..240 {
                // Follow sixteen distinct painted diagonals, picking a new object every 15 events.
                let fraction = f64::from(i % 15) / 15.;
                let point = DocumentPoint::new(
                    f64::from(6 + i / 15) * 121. + fraction * 86.,
                    750. + fraction * 66.,
                )
                .unwrap();
                let p = ui
                    .state
                    .document_runtime()
                    .unwrap()
                    .view()
                    .canvas()
                    .document_to_viewport(point);
                let start = Instant::now();
                ui.pointer_move(ui_scalar(p.x()), ui_scalar(p.y()));
                ui.frame(1. / 120.);
                timings.push(start.elapsed());
            }
            timings.sort_unstable();
            let p95 = timings[227].as_secs_f64() * 1000.;
            let key = if ctrl {
                "eraser-object-cursor"
            } else {
                "eraser-brush-cursor"
            };
            assert!(ui.find(key).is_some());
            if ctrl {
                assert!(ui.find("eraser-target").is_some());
            }
            println!(
                "{key}: 4K / 500 nodes, 240 presented hover updates p95 {p95:.2} ms, {} structural commits",
                ui.stats.commits - commits
            );
            assert!(p95 < 16.7);
        }
    }

    #[test]
    #[cfg(windows)]
    fn native_eraser_replaces_the_software_ring_only_in_opted_in_windows() {
        for native in [false, true] {
            let mut state = live_document_state_with_size(640, 480);
            if native {
                state.enable_native_eraser_cursor();
            }
            state.activate_tool(EditorTool::Eraser);
            let mut ui = runtime_with(state, true);
            ui.frame(0.0);
            let (x, y) = ui.find("capture-canvas").unwrap();
            ui.pointer_move(x, y);
            ui.frame(0.0);
            assert_eq!(ui.find("eraser-brush-cursor").is_some(), !native);
            assert_eq!(
                matches!(ui.state.native_eraser_cursor(1.0), Some(Cursor::Image(_))),
                native
            );
            assert!(ui.state.native_eraser_cursor(512.0).is_none());
        }
    }

    #[test]
    #[ignore = "cold whole-object eraser response time on a dense 4K annotation"]
    fn cold_dense_eraser_hover_and_click() {
        let mut state = live_document_state_with_size(3840, 2160);
        state.enable_broker_previews();
        let samples = (0..65536)
            .map(|i| {
                // Retrace a long, slightly wavy diagonal sixteen times.
                let walk = if (i / 4096) % 2 == 0 {
                    i % 4096
                } else {
                    4095 - i % 4096
                };
                let t = f64::from(walk) / 4095.;
                runeshot_editor::StrokeSample::new(
                    DocumentPoint::new(200. + t * 3300., 100. + t * 1900. + (t * 50.).sin() * 10.)
                        .unwrap(),
                    1.,
                    0.,
                    0.,
                    0,
                )
                .unwrap()
            })
            .collect();
        let style = state.drawing_style(EditorTool::Pen).0;
        let node = Node::new(
            NodeId::new(),
            NodeKind::Stroke(runeshot_editor::StrokeNode { samples, style }),
        );
        state.commit_annotation(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 1,
                },
                node,
            },
            "Test stroke",
        );
        state.set_fit();
        state.activate_tool(EditorTool::Eraser);
        let mut ui = runtime_at(state, true, (1600., 900.), 1.5);
        settle(&mut ui);
        let runtime = ui.state.document_runtime().unwrap();
        let p = runtime
            .view()
            .canvas()
            .document_to_viewport(DocumentPoint::new(1850., 1050. + 25f64.sin() * 10.).unwrap());
        let (x, y) = (ui_scalar(p.x()), ui_scalar(p.y()));
        let ctrl = rune::Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        };
        ui.pointer_move(x, y);
        ui.frame(0.0);
        let start = Instant::now();
        ui.physical_input(rune::PhysicalInput::Modifiers(ctrl));
        ui.update(|s, tx| s.canvas_modifiers_changed(ctrl, tx));
        ui.frame(0.);
        let cold = start.elapsed();
        assert!(ui.find("eraser-target").is_some());
        let start = Instant::now();
        ui.pointer_down(x, y);
        ui.frame(0.0);
        let down = start.elapsed();
        let start = Instant::now();
        ui.pointer_up(x, y);
        ui.frame(0.0);
        let up = start.elapsed();
        println!("4K / 65,536 samples: cold Ctrl target {cold:?}, press {down:?}, release {up:?}");
        assert_eq!(
            ui.state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()
                .len(),
            1
        );
    }

    fn live_document_state_with_size(width: u32, height: u32) -> State {
        let pixels = Pixels::new();
        pixels.set(
            width,
            height,
            vec![
                255;
                usize::try_from(width).expect("test width fits usize")
                    * usize::try_from(height).expect("test height fits usize")
                    * 4
            ],
        );
        let surface = PixelSurface::new(
            width,
            height,
            PixelFormat::Rgba8,
            Rgba8 {
                red: 18,
                green: 52,
                blue: 86,
                alpha: 255,
            },
        )
        .expect("test background is valid");
        let viewport = DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).expect("test viewport is valid");
        let mut document = DocumentRuntime::new(DocumentId::new(), surface, viewport, 1.0)
            .expect("test runtime is valid");
        let selected_node = NodeId::new();
        let line = Node::new(
            selected_node,
            NodeKind::Line(LineNode {
                start: DocumentPoint::new(120.0, 160.0).expect("line start is valid"),
                end: DocumentPoint::new(420.0, 360.0).expect("line end is valid"),
                style: StrokeStyle::new(
                    Rgba::new(0.25, 0.65, 1.0, 1.0).expect("line color is valid"),
                    4.0,
                )
                .expect("line style is valid"),
            }),
        );
        document
            .execute(
                EditCommand::Insert {
                    location: NodeLocation {
                        parent: None,
                        index: 0,
                    },
                    node: line,
                },
                HistoryMerge::Never,
            )
            .expect("semantic edit is valid");
        document.view_mut().set_selected_nodes([selected_node]);
        document.view_mut().set_active_tool(DocumentTool::Arrow);
        document
            .view_mut()
            .inspector_mut()
            .set_active_tab(DocumentInspectorTab::Layers);
        document.view_mut().inspector_mut().set_collapsed(true);
        document
            .view_mut()
            .inspector_mut()
            .set_width(EditorWorkspaceMode::Standard, 333.0)
            .expect("standard width is valid");
        document
            .view_mut()
            .inspector_mut()
            .set_width(EditorWorkspaceMode::Expert, 377.0)
            .expect("expert width is valid");
        let canvas = document.view_mut().canvas_mut();
        let anchor = canvas.viewport().center();
        canvas
            .set_manual_zoom_around(2.0, anchor)
            .expect("manual zoom is valid");
        canvas
            .pan_by(DipDelta::new(120.0, -70.0).expect("pan is finite"))
            .expect("bounded pan is valid");
        let (sender, _receiver) = mpsc::channel();
        let mut state = State::with_document_runtime(document, sender);
        state.set_capture_pixels(pixels);
        state
    }

    #[test]
    fn fit_and_actual_pixels_shortcuts_use_the_live_transform_at_every_dpi() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let generation = document.generation();
            let revision = document.editor().revision();
            let history = document.editor().stats();
            let dirty = document.is_dirty();
            let background = document.background().clone();
            let background_count = background.strong_count();

            let command = rune::Mods {
                cmd: true,
                ctrl: true,
                ..rune::Mods::default()
            };
            runtime.key(KeyEvent {
                key: Key::Command('0'),
                mods: command,
            });
            runtime.frame(0.0);
            assert_eq!(
                runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas()
                    .zoom(),
                CanvasZoom::Fit
            );

            runtime.key(KeyEvent {
                key: Key::Command('1'),
                mods: command,
            });
            runtime.frame(0.0);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let canvas = document.view().canvas();
            assert_eq!(canvas.zoom(), CanvasZoom::Manual(1.0));
            assert_near(canvas.physical_zoom(), 1.0);
            assert_near(canvas.dip_scale() * f64::from(scale), 1.0);
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert_eq!(document.is_dirty(), dirty);
            assert!(document.background().shares_allocation_with(&background));
            assert_eq!(background.strong_count(), background_count);
            settle(&mut runtime);
        }
    }

    #[test]
    fn wheel_zoom_anchor_and_bounded_pan_share_the_live_transform() {
        assert_near(rune_scroll_points_to_wheel_delta(100.0), 120.0);
        assert_near(rune_scroll_points_to_wheel_delta(-50.0), -60.0);
        for scale in [1.0_f32, 1.5, 2.0] {
            let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            let canvas_rect = element(&runtime, "capture-canvas").rect;
            let x = canvas_rect[0] + canvas_rect[2] * 0.31;
            let y = canvas_rect[1] + canvas_rect[3] * 0.43;
            let anchor = DipPoint::new(f64::from(x), f64::from(y)).expect("anchor is finite");
            let document = runtime.state.document_runtime().expect("runtime exists");
            let before_point = document.view().canvas().viewport_to_document(anchor);
            let before_zoom = document.view().canvas().physical_zoom();
            let generation = document.generation();
            let revision = document.editor().revision();
            let history = document.editor().stats();
            let background = document.background().clone();

            runtime.wheel_event(
                WheelEvent::new(0.0, 100.0)
                    .at(x, y)
                    .mods(rune::Mods {
                        cmd: true,
                        ctrl: true,
                        ..rune::Mods::default()
                    })
                    .notch(true),
            );
            runtime.frame(0.0);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let canvas = document.view().canvas();
            let after_point = canvas.viewport_to_document(anchor);
            assert_near(after_point.x(), before_point.x());
            assert_near(after_point.y(), before_point.y());
            assert_near(canvas.physical_zoom(), before_zoom * 1.1);

            let center_before_pan = canvas.center_document_point();
            runtime.wheel_event(WheelEvent::new(90.0, -70.0).at(x, y));
            runtime.frame(0.0);
            let canvas = runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas();
            assert_ne!(canvas.center_document_point(), center_before_pan);
            let bounds = canvas.scroll_bounds();
            let center = canvas.center_document_point();
            assert!(center.x() >= bounds.min_center_x && center.x() <= bounds.max_center_x);
            assert!(center.y() >= bounds.min_center_y && center.y() <= bounds.max_center_y);

            runtime.wheel_event(WheelEvent::new(1_000_000.0, -1_000_000.0).at(x, y));
            runtime.frame(0.0);
            let canvas = runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas();
            let bounds = canvas.scroll_bounds();
            assert_near(canvas.center_document_point().x(), bounds.min_center_x);
            assert_near(canvas.center_document_point().y(), bounds.max_center_y);

            runtime.key(KeyEvent {
                key: Key::Command('0'),
                mods: rune::Mods {
                    cmd: true,
                    ctrl: true,
                    ..rune::Mods::default()
                },
            });
            runtime.frame(0.0);
            let fit_center = runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas()
                .center_document_point();
            runtime.wheel_event(WheelEvent::new(80.0, -50.0).at(x, y));
            runtime.frame(0.0);
            let document = runtime.state.document_runtime().expect("runtime exists");
            assert_eq!(document.view().canvas().zoom(), CanvasZoom::Fit);
            assert_eq!(document.view().canvas().center_document_point(), fit_center);
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert!(document.background().shares_allocation_with(&background));
            settle(&mut runtime);
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn focused_canvas_keyboard_zoom_pan_and_space_drag_are_view_only() {
        for (mode, size) in [
            (EditorWorkspaceMode::Standard, (1_280.0, 720.0)),
            (EditorWorkspaceMode::Expert, (960.0, 640.0)),
        ] {
            for scale in [1.0_f32, 1.5, 2.0] {
                let mut state = live_document_state();
                state.set_workspace_mode(mode);
                let mut runtime = runtime_at(state, true, size, scale);
                settle(&mut runtime);
                runtime.update(|_, tx| tx.focus("capture-canvas", true));
                runtime.frame(0.0);
                let canvas_element = element(&runtime, "capture-canvas");
                assert_eq!(canvas_element.role, "canvas");
                assert!(canvas_element.focusable && canvas_element.focused);
                let tree = runtime.accessibility_tree();
                assert!(tree.nodes.iter().any(|(id, node)| {
                    *id == tree.focus
                        && node
                            .description()
                            .is_some_and(|value| value.contains("Ctrl+0"))
                }));
                assert!(
                    canvas_element.help.is_none(),
                    "canvas guidance belongs in its accessible description"
                );

                let document = runtime.state.document_runtime().expect("runtime exists");
                let generation = document.generation();
                let revision = document.editor().revision();
                let history = document.editor().stats();
                let dirty = document.is_dirty();
                let selected = document.view().selected_nodes().clone();
                let tool = document.view().active_tool();
                let background = document.background().clone();
                let center = document.view().canvas().center_document_point();
                let physical_zoom = document.view().canvas().physical_zoom();

                runtime.key(KeyEvent::from(Key::Command('+')));
                runtime.frame(0.0);
                let canvas = runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas();
                assert_near(canvas.physical_zoom(), physical_zoom * 1.1);
                assert_near(canvas.center_document_point().x(), center.x());
                assert_near(canvas.center_document_point().y(), center.y());

                let mut expected = canvas.clone();
                expected
                    .pan_by(DipDelta::new(CANVAS_KEYBOARD_PAN_STEP, 0.0).expect("pan is finite"))
                    .expect("pan succeeds");
                runtime.key(KeyEvent::from(Key::Right));
                runtime.frame(0.0);
                let actual = runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas();
                assert_eq!(actual.zoom(), expected.zoom());
                assert_eq!(actual.viewport(), expected.viewport());
                assert_near(
                    actual.center_document_point().x(),
                    expected.center_document_point().x(),
                );
                assert_near(
                    actual.center_document_point().y(),
                    expected.center_document_point().y(),
                );

                expected
                    .pan_by(
                        DipDelta::new(0.0, CANVAS_KEYBOARD_PAN_FAST_STEP).expect("pan is finite"),
                    )
                    .expect("pan succeeds");
                runtime.key(KeyEvent {
                    key: Key::Down,
                    mods: rune::Mods {
                        shift: true,
                        ..rune::Mods::default()
                    },
                });
                runtime.frame(0.0);
                let actual = runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas();
                assert_near(
                    actual.center_document_point().x(),
                    expected.center_document_point().x(),
                );
                assert_near(
                    actual.center_document_point().y(),
                    expected.center_document_point().y(),
                );

                runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
                runtime.frame(0.0);
                assert!(runtime.state.canvas_space_pan_held);
                let canvas_rect = element(&runtime, "capture-canvas").rect;
                let x = canvas_rect[0] + canvas_rect[2] * 0.5;
                let y = canvas_rect[1] + canvas_rect[3] * 0.5;
                runtime.pointer_down(x, y);
                runtime.pointer_move(x + 25.0, y + 15.0);
                runtime.pointer_move(x + 40.0, y + 26.0);
                runtime.pointer_up(x + 40.0, y + 26.0);
                runtime.frame(0.0);
                expected
                    .pan_by(DipDelta::new(40.0, 26.0).expect("pan is finite"))
                    .expect("pan succeeds");
                let actual = runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas();
                assert_near(
                    actual.center_document_point().x(),
                    expected.center_document_point().x(),
                );
                assert_near(
                    actual.center_document_point().y(),
                    expected.center_document_point().y(),
                );
                runtime.key_up(KeyEvent::from(Key::Text(" ".to_owned())));
                runtime.frame(0.0);
                assert!(!runtime.state.canvas_space_pan_held);

                runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
                runtime.frame(0.0);
                assert!(runtime.state.canvas_space_pan_held);
                runtime.key(KeyEvent::from(Key::Escape));
                runtime.frame(0.0);
                assert!(!runtime.state.canvas_space_pan_held);

                let before_status_zoom = runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas()
                    .physical_zoom();
                click(&mut runtime, "zoom-in");
                assert!(
                    runtime
                        .state
                        .document_runtime()
                        .expect("runtime exists")
                        .view()
                        .canvas()
                        .physical_zoom()
                        > before_status_zoom
                );
                click(&mut runtime, "zoom-out");
                click(&mut runtime, "fit-canvas");
                assert_eq!(
                    runtime
                        .state
                        .document_runtime()
                        .expect("runtime exists")
                        .view()
                        .canvas()
                        .zoom(),
                    CanvasZoom::Fit
                );
                assert_eq!(
                    element(&runtime, "zoom-in").help.as_deref(),
                    Some("Zoom in Ctrl +")
                );
                assert_eq!(
                    element(&runtime, "zoom-out").help.as_deref(),
                    Some("Zoom out Ctrl -")
                );

                let document = runtime.state.document_runtime().expect("runtime exists");
                assert_eq!(document.generation(), generation);
                assert_eq!(document.editor().revision(), revision);
                assert_eq!(document.editor().stats(), history);
                assert_eq!(document.is_dirty(), dirty);
                assert_eq!(document.view().selected_nodes(), &selected);
                assert_eq!(document.view().active_tool(), tool);
                assert!(document.background().shares_allocation_with(&background));
                assert_eq!(runtime.state.last_capture_intent, None);
                settle(&mut runtime);
            }
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn space_pan_repeat_release_and_cancellation_preserve_one_drag_origin() {
        let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        settle(&mut runtime);
        runtime.update(|_, tx| tx.focus("capture-canvas", true));
        runtime.frame(0.0);
        let canvas_rect = element(&runtime, "capture-canvas").rect;
        let x = canvas_rect[0] + canvas_rect[2] * 0.5;
        let y = canvas_rect[1] + canvas_rect[3] * 0.5;
        let space = KeyEvent::from(Key::Text(" ".to_owned()));

        let origin = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas()
            .clone();
        let mut expected = origin.clone();
        expected
            .pan_by(DipDelta::new(40.0, 24.0).expect("pan is finite"))
            .expect("pan succeeds");
        runtime.key(space.clone());
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 20.0, y + 12.0);
        runtime.repeat_key(space.clone());
        runtime.pointer_move(x + 40.0, y + 24.0);
        runtime.pointer_up(x + 40.0, y + 24.0);
        runtime.frame(0.0);
        let actual = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        assert_near(
            actual.center_document_point().x(),
            expected.center_document_point().x(),
        );
        assert_near(
            actual.center_document_point().y(),
            expected.center_document_point().y(),
        );
        assert!(runtime.state.canvas_space_pan_held);
        assert!(runtime.state.canvas_pan_drag.is_none());
        runtime.key_up(space.clone());
        runtime.frame(0.0);

        let release_origin = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas()
            .clone();
        let mut release_expected = release_origin.clone();
        release_expected
            .pan_by(DipDelta::new(-36.0, 18.0).expect("pan is finite"))
            .expect("pan succeeds");
        runtime.key(space.clone());
        runtime.pointer_down(x, y);
        runtime.pointer_move(x - 18.0, y + 9.0);
        runtime.key_up(space.clone());
        runtime.frame(0.0);
        assert!(!runtime.state.canvas_space_pan_held);
        assert!(runtime.state.canvas_pan_drag.is_some());
        runtime.pointer_move(x - 36.0, y + 18.0);
        runtime.pointer_up(x - 36.0, y + 18.0);
        runtime.frame(0.0);
        let actual = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        assert_near(
            actual.center_document_point().x(),
            release_expected.center_document_point().x(),
        );
        assert_near(
            actual.center_document_point().y(),
            release_expected.center_document_point().y(),
        );
        assert!(runtime.state.canvas_pan_drag.is_none());

        let cancel_origin = actual.clone();
        runtime.key(space.clone());
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 50.0, y - 32.0);
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert_eq!(
            runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas(),
            &cancel_origin
        );
        assert!(!runtime.state.canvas_space_pan_held);
        assert!(runtime.state.canvas_pan_drag.is_none());

        runtime.key(space);
        runtime.pointer_down(x, y);
        runtime.pointer_move(x - 44.0, y + 28.0);
        runtime.window_focus(false);
        runtime.frame(0.0);
        assert_eq!(
            runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas(),
            &cancel_origin
        );
        assert!(!runtime.state.canvas_space_pan_held);
        assert!(runtime.state.canvas_pan_drag.is_none());
        runtime.window_focus(true);
        settle(&mut runtime);
    }

    #[test]
    fn pointer_status_uses_document_coordinates_and_clears_outside() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            let canvas = runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas();
            let center = canvas.center_document_point();
            let target = DocumentPoint::new(center.x() + 11.75, center.y() - 7.25)
                .expect("target is finite");
            let viewport_point = canvas.document_to_viewport(target);
            runtime.pointer_move(ui_scalar(viewport_point.x()), ui_scalar(viewport_point.y()));
            runtime.frame(0.0);
            assert_eq!(
                runtime.state.canvas_pointer_status,
                Some(CanvasPointerStatus {
                    x: target.x().floor(),
                    y: target.y().floor(),
                })
            );
            assert!(runtime.find("canvas-pointer-status").is_some());

            runtime.set_viewport((1_600.0, 900.0), scale);
            runtime.frame(0.0);
            runtime.frame(0.0);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let remapped = document
                .view()
                .canvas()
                .viewport_to_document(viewport_point);
            let size = document.view().canvas().document_size();
            let expected = (remapped.x() >= 0.0
                && remapped.y() >= 0.0
                && remapped.x() < size.width()
                && remapped.y() < size.height())
            .then_some(CanvasPointerStatus {
                x: remapped.x().floor(),
                y: remapped.y().floor(),
            });
            assert_eq!(runtime.state.canvas_pointer_status, expected);

            runtime.update(|state, _| state.set_fit());
            runtime.frame(0.0);
            let canvas_rect = element(&runtime, "capture-canvas").rect;
            runtime.pointer_move(canvas_rect[0] + 1.0, canvas_rect[1] + 1.0);
            runtime.frame(0.0);
            assert_eq!(runtime.state.canvas_pointer_status, None);
            assert!(runtime.find("canvas-pointer-status").is_none());
            runtime.pointer_move(1.0, 1.0);
            runtime.frame(0.0);
            assert_eq!(runtime.state.canvas_pointer_status, None);
            settle(&mut runtime);
        }
    }

    #[test]
    fn pointer_coordinates_update_with_no_view_commit_during_hover() {
        let mut ui = runtime_at(live_document_state(), true, (1280., 720.), 1.);
        settle(&mut ui);
        let canvas = ui.state.document_runtime().unwrap().view().canvas();
        let center = canvas.document_to_viewport(canvas.center_document_point());
        let x = ui_scalar(center.x());
        let y = ui_scalar(center.y());
        ui.pointer_move(x, y);
        settle(&mut ui);
        let commits = ui.stats.commits;
        for distance in 1..=80 {
            ui.pointer_move(x + distance as f32, y);
            ui.frame(0.);
        }
        assert_eq!(
            ui.stats.commits - commits,
            0,
            "moving through 80 document pixels"
        );
        let point = ui.state.canvas_pointer_status.unwrap();
        let label = format!("x {:.0} · y {:.0} px", point.x, point.y);
        assert_eq!(
            element(&ui, "canvas-pointer-status").text.as_deref(),
            Some(label.as_str())
        );
    }

    #[test]
    fn pointer_status_is_secondary_metadata_but_primary_status_and_zoom_remain() {
        let mut overlay = runtime_at(live_document_state(), true, (960.0, 640.0), 1.0);
        settle(&mut overlay);
        let point = overlay
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas()
            .document_to_viewport(
                overlay
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .canvas()
                    .center_document_point(),
            );
        overlay.pointer_move(ui_scalar(point.x()), ui_scalar(point.y()));
        overlay.frame(0.0);
        assert!(overlay.state.canvas_pointer_status.is_some());
        assert!(overlay.find("canvas-pointer-status").is_none());
        assert!(overlay.find("status-bar").is_some());
        assert!(overlay.find("fit-canvas").is_some());
        assert!(element(&overlay, "zoom-out").visible[2] > 0.0);
        assert!(element(&overlay, "zoom-in").visible[2] > 0.0);

        let mut scaled = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        scaled.set_system_text_scale(2.0);
        scaled.frame(0.0);
        settle(&mut scaled);
        let canvas = scaled
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        let point = canvas.document_to_viewport(canvas.center_document_point());
        scaled.pointer_move(ui_scalar(point.x()), ui_scalar(point.y()));
        scaled.frame(0.0);
        assert!(scaled.state.canvas_pointer_status.is_some());
        assert!(scaled.find("canvas-pointer-status").is_none());
        assert!(scaled.find("status-bar").is_some());
        assert!(scaled.find("fit-canvas").is_some());
        assert!(element(&scaled, "zoom-out").visible[2] > 0.0);
        assert!(element(&scaled, "zoom-in").visible[2] > 0.0);
        settle(&mut overlay);
        settle(&mut scaled);
    }

    #[test]
    fn subpixel_pointer_motion_keeps_latest_anchor_without_rebuilding() {
        let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        settle(&mut runtime);
        let canvas = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        let center = canvas.center_document_point();
        let pixel_x = center.x().floor();
        let pixel_y = center.y().floor();
        let first_document =
            DocumentPoint::new(pixel_x + 0.2, pixel_y + 0.2).expect("point is finite");
        let second_document =
            DocumentPoint::new(pixel_x + 0.7, pixel_y + 0.7).expect("point is finite");
        let first = canvas.document_to_viewport(first_document);
        let second = canvas.document_to_viewport(second_document);
        runtime.pointer_move(ui_scalar(first.x()), ui_scalar(first.y()));
        runtime.frame(0.0);
        settle(&mut runtime);
        let displayed = runtime.state.canvas_pointer_status;
        assert_eq!(
            displayed,
            Some(CanvasPointerStatus {
                x: pixel_x,
                y: pixel_y,
            })
        );

        let second_x = ui_scalar(second.x());
        let second_y = ui_scalar(second.y());
        let exact_second =
            DipPoint::new(f64::from(second_x), f64::from(second_y)).expect("point is finite");
        let commits = runtime.stats.commits;
        runtime.pointer_move(second_x, second_y);
        assert!(!runtime.frame(0.0), "subpixel motion does not draw a frame");
        assert_eq!(runtime.stats.commits, commits, "same displayed pixel");
        assert_eq!(runtime.state.canvas_pointer_status, displayed);
        assert_eq!(runtime.state.canvas_pointer_viewport, Some(exact_second));
        assert_eq!(runtime.stats.commits, commits);

        runtime.set_viewport((1_600.0, 900.0), 1.0);
        runtime.frame(0.0);
        runtime.frame(0.0);
        let canvas = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        let remapped = canvas.viewport_to_document(exact_second);
        let expected = CanvasPointerStatus {
            x: remapped.x().floor(),
            y: remapped.y().floor(),
        };
        assert_eq!(runtime.state.canvas_pointer_status, Some(expected));
        assert_eq!(runtime.state.canvas_pointer_viewport, Some(exact_second));
        settle(&mut runtime);
    }

    #[test]
    fn selected_node_chrome_tracks_world_bounds_with_constant_dip_handles() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let mut state = live_document_state();
            state.change_app_setting(PreferenceChange::SetEveryShapeFreeTransform(true));
            let mut runtime = runtime_at(state, true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let node = *document
                .view()
                .selected_nodes()
                .iter()
                .next()
                .expect("fixture selects one node");
            let node_key = node.as_uuid().to_string();
            let bounds = document
                .editor()
                .document()
                .world_bounds(node)
                .expect("selected node has bounds");
            let canvas = document.view().canvas();
            let top_left = canvas.document_to_viewport(
                DocumentPoint::new(bounds.left(), bounds.top()).expect("bounds are finite"),
            );
            let bottom_right = canvas.document_to_viewport(
                DocumentPoint::new(bounds.right(), bounds.bottom()).expect("bounds are finite"),
            );
            let chrome = element(&runtime, &format!("selected-node-chrome-{node_key}"));
            for (actual, expected) in chrome.rect.into_iter().zip([
                ui_scalar(top_left.x()),
                ui_scalar(top_left.y()),
                ui_scalar(bottom_right.x() - top_left.x()),
                ui_scalar(bottom_right.y() - top_left.y()),
            ]) {
                assert_near(f64::from(actual), f64::from(expected));
            }
            for edge in ["nw", "n", "ne", "e", "se", "s", "sw", "w"] {
                let handle = element(&runtime, &format!("selected-node-handle-{node_key}-{edge}"));
                assert_eq!(handle.rect[2], NODE_HANDLE_SIZE);
                assert_eq!(handle.rect[3], NODE_HANDLE_SIZE);
            }
            assert_eq!(NODE_CHROME_STROKE, 2.0);
            assert!(
                !runtime
                    .accessibility_json()
                    .to_string()
                    .contains("selection-chrome-layer")
            );

            runtime.set_viewport((960.0, 640.0), scale);
            settle(&mut runtime);
            let canvas_rect = element(&runtime, "capture-canvas").rect;
            runtime.update(|state, _| {
                state
                    .document_runtime
                    .as_mut()
                    .expect("runtime exists")
                    .view_mut()
                    .canvas_mut()
                    .pan_by(DipDelta::new(100_000.0, 100_000.0).expect("pan is finite"))
                    .expect("pan succeeds");
            });
            runtime.frame(0.0);
            let chrome = element(&runtime, &format!("selected-node-chrome-{node_key}"));
            if chrome.visible[2] > 0.0 && chrome.visible[3] > 0.0 {
                assert!(chrome.visible[0] >= canvas_rect[0]);
                assert!(chrome.visible[1] >= canvas_rect[1]);
                assert!(chrome.visible[0] + chrome.visible[2] <= canvas_rect[0] + canvas_rect[2]);
                assert!(chrome.visible[1] + chrome.visible[3] <= canvas_rect[1] + canvas_rect[3]);
            }
            settle(&mut runtime);
        }
    }

    #[test]
    fn canvas_click_selection_keeps_six_dip_tolerance_and_view_invariants() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let mut state = live_document_state();
            let document = state.document_runtime.as_mut().expect("runtime exists");
            let node = *document
                .view()
                .selected_nodes()
                .iter()
                .next()
                .expect("fixture selects one node");
            document.view_mut().set_selected_nodes([]);
            document.view_mut().set_active_tool(DocumentTool::Select);
            document.view_mut().canvas_mut().set_actual_pixels();
            let mut runtime = runtime_at(state, true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            let document = runtime.state.document_runtime().expect("runtime exists");
            let generation = document.generation();
            let revision = document.editor().revision();
            let history = document.editor().stats();
            let dirty = document.is_dirty();
            let background = document.background().clone();
            let dip_scale = document.view().canvas().dip_scale();
            let midpoint = DocumentPoint::new(270.0, 260.0).expect("midpoint is finite");
            let length = 300.0_f64.hypot(200.0);
            let perpendicular = (-200.0 / length, 300.0 / length);
            let screen_line_half = 2.0 * dip_scale;
            let click_at_screen_distance = |distance: f64| {
                DocumentPoint::new(
                    midpoint.x() + perpendicular.0 * distance / dip_scale,
                    midpoint.y() + perpendicular.1 * distance / dip_scale,
                )
                .expect("click point is finite")
            };
            let inside = click_at_screen_distance(NODE_HIT_TOLERANCE_DIPS + screen_line_half - 0.5);
            assert_eq!(
                document
                    .editor()
                    .document()
                    .hit_test(inside, NODE_HIT_TOLERANCE_DIPS / dip_scale),
                Some(node)
            );
            let inside = document.view().canvas().document_to_viewport(inside);
            runtime.pointer_move(ui_scalar(inside.x()), ui_scalar(inside.y()));
            runtime.pointer_down(ui_scalar(inside.x()), ui_scalar(inside.y()));
            runtime.pointer_up(ui_scalar(inside.x()), ui_scalar(inside.y()));
            runtime.frame(0.0);
            assert_eq!(
                runtime
                    .state
                    .document_runtime()
                    .expect("runtime exists")
                    .view()
                    .selected_nodes()
                    .iter()
                    .copied()
                    .collect::<Vec<_>>(),
                [node]
            );

            let document = runtime.state.document_runtime().expect("runtime exists");
            let outside =
                click_at_screen_distance(NODE_HIT_TOLERANCE_DIPS + screen_line_half + 0.5);
            assert_eq!(
                document
                    .editor()
                    .document()
                    .hit_test(outside, NODE_HIT_TOLERANCE_DIPS / dip_scale),
                None
            );
            let outside = document.view().canvas().document_to_viewport(outside);
            runtime.pointer_move(ui_scalar(outside.x()), ui_scalar(outside.y()));
            runtime.pointer_down(ui_scalar(outside.x()), ui_scalar(outside.y()));
            runtime.pointer_up(ui_scalar(outside.x()), ui_scalar(outside.y()));
            runtime.frame(0.0);
            let document = runtime.state.document_runtime().expect("runtime exists");
            assert!(document.view().selected_nodes().is_empty());
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert_eq!(document.is_dirty(), dirty);
            assert!(document.background().shares_allocation_with(&background));
            settle(&mut runtime);
        }
    }

    #[test]
    fn live_editor_keys_do_not_fall_through_to_legacy_capture_selection() {
        let mut live = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        settle(&mut live);
        let legacy_selection = live.state.selection;
        for key in [Key::Left, Key::Right, Key::Enter, Key::Escape] {
            live.key(KeyEvent {
                key,
                mods: rune::Mods::default(),
            });
            live.frame(0.0);
        }
        assert_eq!(live.state.selection, legacy_selection);
        assert_eq!(live.state.selection_outcome, SelectionOutcome::Editing);
        assert_eq!(live.state.last_capture_intent, None);
        settle(&mut live);

        let mut legacy = runtime();
        let before = legacy.state.selection;
        legacy.key(KeyEvent {
            key: Key::Left,
            mods: rune::Mods::default(),
        });
        legacy.frame(0.0);
        assert_ne!(legacy.state.selection, before);
        legacy.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        legacy.frame(0.0);
        assert_eq!(
            legacy.state.last_capture_intent,
            Some(CaptureIntent::ConfirmSelection)
        );
        settle(&mut legacy);
    }

    #[test]
    fn video_mode_explains_when_the_host_cannot_record() {
        let mut runtime = runtime_with(State::production(), true);
        assert_eq!(runtime.state.capture_mode, CaptureMode::Image);
        assert!(!element(&runtime, "new-recording").focusable);
        click(&mut runtime, "new-recording");
        assert!(runtime.state.take_capture_intent().is_none());
    }

    #[test]
    fn recording_host_can_start_video_from_the_main_toolbar() {
        let mut runtime = runtime_with(live_document_state().with_recording_available(), true);
        let document = runtime.state.document_id;
        click(&mut runtime, "new-recording-editor");
        assert!(matches!(
            runtime.state.take_capture_intent(),
            Some(CaptureIntent::Begin {
                capture_mode: CaptureMode::Video,
                ..
            })
        ));
        assert_eq!(runtime.state.document_id, document);
        assert!(runtime.find("capture-canvas").is_some());
    }

    #[test]
    fn annotation_tool_selection_is_real_view_state() {
        let mut runtime = runtime();
        click(&mut runtime, "tool-arrow");
        assert_eq!(runtime.state.active_tool, EditorTool::Arrow);
        assert_eq!(runtime.state.status, "Tool selected");
    }

    #[test]
    fn new_capture_records_an_intent_without_platform_side_effects() {
        let mut runtime = runtime();
        click(&mut runtime, "new-capture-editor");
        assert_eq!(runtime.state.capture_requests, 1);
        assert_eq!(runtime.state.status, "Capture overlay requested");
    }

    #[test]
    fn selection_moves_and_resizes_through_pointer_gestures() {
        let mut runtime = runtime();
        let start = runtime.state.selection.rect();
        let (x, y) = runtime.find("selection-preview").expect("selection exists");
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 30.0, y + 20.0);
        runtime.pointer_up(x + 30.0, y + 20.0);
        runtime.frame(0.0);
        let moved = runtime.state.selection.rect();
        assert_eq!(moved.left(), start.left() + 30.0);
        assert_eq!(moved.top(), start.top() + 20.0);

        let (x, y) = runtime
            .find("handle-south-east")
            .expect("south-east handle exists");
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 40.0, y + 24.0);
        runtime.pointer_up(x + 40.0, y + 24.0);
        runtime.frame(0.0);
        let resized = runtime.state.selection.rect();
        assert_eq!(resized.size().width(), moved.size().width() + 40.0);
        assert_eq!(resized.size().height(), moved.size().height() + 24.0);
    }

    #[test]
    fn all_handles_are_accessible_and_keyboard_adjustable() {
        let mut runtime = runtime();
        for key in [
            "handle-north-west",
            "handle-north",
            "handle-north-east",
            "handle-east",
            "handle-south-east",
            "handle-south",
            "handle-south-west",
            "handle-west",
        ] {
            assert!(runtime.find(key).is_some(), "missing {key}");
        }

        let before = runtime.state.selection.rect();
        let (x, y) = runtime.find("selection-preview").expect("selection exists");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.selection.rect().left(), before.left() + 1.0);
    }

    #[test]
    fn alt_shift_arrow_resizes_ten_pixels_without_locking_aspect() {
        let mut runtime = runtime();
        let before = runtime.state.selection.rect();
        runtime.state.active_handle = Some(SelectionHandle::SouthEast);
        runtime.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods {
                alt: true,
                shift: true,
                ..rune::Mods::default()
            },
        });
        runtime.frame(0.0);

        let after = runtime.state.selection.rect();
        assert_eq!(after.size().width(), before.size().width() + 10.0);
        assert_eq!(after.size().height(), before.size().height());
    }

    #[test]
    fn selection_confirm_cancel_and_reset_are_explicit() {
        let mut runtime = runtime();
        click(&mut runtime, "confirm-selection");
        assert_eq!(runtime.state.selection_outcome, SelectionOutcome::Confirmed);
        click(&mut runtime, "cancel-selection");
        assert_eq!(runtime.state.selection_outcome, SelectionOutcome::Cancelled);
        click(&mut runtime, "reset-selection");
        assert_eq!(runtime.state.selection_outcome, SelectionOutcome::Editing);
        assert_eq!(runtime.state.selection, default_selection());
    }

    #[test]
    fn video_scenes_distinguish_instant_and_countdown_start() {
        let mut instant = State::default();
        video_scene(&mut instant);
        assert_eq!(instant.capture_mode, CaptureMode::Video);
        assert!(!instant.countdown_enabled);

        let mut delayed = State::default();
        video_countdown_scene(&mut delayed);
        assert!(delayed.countdown_enabled);
    }

    #[test]
    fn explicit_theme_modes_resolve_against_system_and_toggle() {
        let mut runtime = runtime_with(State::default(), false);
        assert_eq!(runtime.state.theme_mode, ThemeMode::System);
        assert_eq!(element(&runtime, "app").fill, Palette::for_dark(false).bg);

        click(&mut runtime, "app-settings");
        settle(&mut runtime);
        click(&mut runtime, "settings-appearance");
        settle(&mut runtime);
        for (key, mode, dark) in [
            ("settings-theme-dark", ThemeMode::Dark, true),
            ("settings-theme-light", ThemeMode::Light, false),
            ("settings-theme-system", ThemeMode::System, false),
        ] {
            click(&mut runtime, key);
            settle(&mut runtime);
            assert_eq!(runtime.state.theme_mode, mode);
            assert_eq!(element(&runtime, "app").fill, Palette::for_dark(dark).bg);
        }
    }

    #[test]
    fn annotation_settings_persist_and_update_other_editor_windows() {
        let mut state = live_document_state();
        state.show_app_settings();
        let mut ui = runtime_at(state, true, (1440.0, 900.0), 1.0);
        settle(&mut ui);
        click(&mut ui, "settings-appearance");
        let grid = "settings-snap-to-grid";
        let transform = "settings-every-shape-free-transform";
        for key in [grid, transform] {
            assert_checked(&ui, key, Some("False"));
            click(&mut ui, key);
            assert_checked(&ui, key, Some("True"));
        }

        let snapshot = &ui.state.settings_preferences;
        let restored = UserPreferences::decode_json(&snapshot.to_pretty_json().unwrap())
            .unwrap()
            .preferences;
        let mut other = live_document_state();
        other.activate_tool(EditorTool::Select);
        other.sync_settings_preferences(&restored);
        let doc = other.document_runtime().unwrap();
        assert!(object_editing::selection_allows_free_transform(
            &other,
            doc.editor().document(),
            doc.view().selected_nodes(),
        ));
        let p = DocumentPoint::new(23.1, 34.6).unwrap();
        let snapped = other.snap_annotation_point(p, false);
        assert_eq!(snapped, DocumentPoint::new(24.0, 32.0).unwrap());
        assert_eq!(other.snap_annotation_point(p, true), p);
        other.set_fit();
        let mut editor = runtime_with(other, true);
        settle(&mut editor);
        click(&mut editor, "tool-arrow");
        let viewport_point = |x, y| {
            let canvas = editor.state.document_runtime().unwrap().view().canvas();
            let p = canvas.document_to_viewport(DocumentPoint::new(x, y).unwrap());
            (ui_scalar(p.x()), ui_scalar(p.y()))
        };
        let start = viewport_point(39.1, 47.3);
        let end = viewport_point(189.7, 74.8);
        editor.pointer_down(start.0, start.1);
        editor.pointer_move(end.0, end.1);
        editor.pointer_up(end.0, end.1);
        editor.frame(0.0);
        let doc = editor.state.document_runtime().unwrap();
        let id = *doc.view().selected_nodes().first().unwrap();
        assert_eq!(
            doc.editor().document().world_endpoints(id).unwrap(),
            [
                DocumentPoint::new(40.0, 48.0).unwrap(),
                DocumentPoint::new(192.0, 72.0).unwrap(),
            ],
        );
        assert!(
            editor
                .find(&format!("selected-node-handle-{}-rotate", id.as_uuid()))
                .is_some()
        );

        for key in [grid, transform] {
            click(&mut ui, key);
            assert_checked(&ui, key, Some("False"));
        }
        editor.update(|state, tx| {
            state.sync_settings_preferences(&ui.state.settings_preferences);
            tx.instant();
        });
        editor.frame(0.0);
        assert!(!editor.state.snap.grid);
        assert!(
            editor
                .find(&format!("selected-node-handle-{}-rotate", id.as_uuid()))
                .is_none()
        );
        let doc = editor.state.document_runtime().unwrap();
        assert!(!object_editing::selection_allows_free_transform(
            &editor.state,
            doc.editor().document(),
            doc.view().selected_nodes(),
        ));
    }

    #[test]
    fn native_and_manual_high_contrast_use_semantic_roles_without_shadows() {
        let color = |r, g, b| Color { r, g, b, a: 1.0 };
        let system = SystemContrast {
            window: color(1.0, 1.0, 1.0),
            text: color(0.0, 0.0, 0.0),
            highlight: color(0.20, 0.55, 0.82),
            highlight_text: color(1.0, 1.0, 1.0),
            disabled: color(0.42, 0.43, 0.44),
            button: color(0.0, 0.0, 0.0),
            button_text: color(1.0, 1.0, 1.0),
            link: color(0.35, 0.80, 0.95),
        };
        let mut native = runtime();
        native.set_system_contrast(Some(system));
        native.frame(0.0);
        settle(&mut native);
        assert_eq!(element(&native, "app").fill, system.window);
        assert!(native.find("title-bar").is_none());
        assert_eq!(
            text_element(&native, "Capture workflow").text_color,
            Some(system.text)
        );
        assert_eq!(element(&native, "tool-pen").fill, system.highlight);
        assert_eq!(
            native
                .presented_pose("capture-canvas-frame")
                .expect("canvas frame pose")
                .shadows(),
            &[]
        );
        click(&mut native, "shapes-split-menu");
        assert_eq!(
            native
                .presented_pose("editor-menu")
                .expect("menu pose")
                .shadows(),
            &[]
        );
        settle(&mut native);

        let manual = runtime_with(
            State {
                high_contrast: true,
                ..State::default()
            },
            true,
        );
        assert_eq!(
            element(&manual, "app").fill,
            Palette::for_mode(true, true).bg
        );
        assert_eq!(
            manual
                .presented_pose("capture-canvas-frame")
                .expect("manual high-contrast canvas frame pose")
                .shadows(),
            &[]
        );

        let mut increased = runtime();
        increased.set_system_increased_contrast(true);
        increased.frame(0.0);
        settle(&mut increased);
        assert_eq!(
            element(&increased, "app").fill,
            Palette::for_mode(true, true).bg
        );
    }

    #[test]
    fn normal_theme_shadows_come_from_semantic_tokens() {
        for (system_dark, expected) in [
            (true, Tokens::dark().shadow),
            (false, Tokens::light().shadow),
        ] {
            let runtime = runtime_with(State::default(), system_dark);
            let pose = runtime
                .presented_pose("capture-canvas-frame")
                .expect("canvas frame pose");
            let shadows = pose.shadows();
            assert_eq!(shadows.len(), 1);
            assert_eq!(shadows[0].color, expected);
        }
    }

    #[test]
    fn drawing_beyond_the_capture_shows_live_margin_and_keeps_it_for_output() {
        let w = 640;
        let h = 200;
        let capture = PixelSurface::new(
            w,
            h,
            PixelFormat::Rgba8,
            Rgba8 {
                red: 120,
                green: 0,
                blue: 0,
                alpha: 255,
            },
        )
        .unwrap();
        let pixels = Pixels::new();
        pixels.set(w, h, capture.bytes().to_vec());
        let document = DocumentRuntime::new(
            DocumentId::new(),
            capture,
            DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
            1.0,
        )
        .unwrap();
        let mut state = State::with_document_runtime(document, mpsc::channel().0);
        state.set_capture_pixels(pixels);
        state.activate_tool(EditorTool::Rectangle);
        let mut ui = runtime_with(state, true);
        let transform = ui.state.document_runtime().unwrap().view().canvas();
        let start = transform.document_to_viewport(DocumentPoint::new(220.0, 50.0).unwrap());
        let end = transform.document_to_viewport(DocumentPoint::new(420.0, -40.0).unwrap());
        ui.pointer_down(ui_scalar(start.x()), ui_scalar(start.y()));
        ui.pointer_move(ui_scalar(end.x()), ui_scalar(end.y()));
        ui.frame(0.0);
        let draft_margin = element(&ui, "canvas-margin-0");
        assert!(draft_margin.rect[3] > 0.0);
        assert!(ui.find("annotation-draft").is_some());
        assert_eq!(
            ui.state.document_runtime().unwrap().canvas_bounds().top(),
            0.0
        );

        ui.pointer_up(ui_scalar(end.x()), ui_scalar(end.y()));
        ui.frame(0.0);
        let runtime = ui.state.document_runtime().unwrap();
        assert!(runtime.canvas_bounds().top() <= -40.0);
        assert_eq!(runtime.canvas_bounds().left(), 0.0);
        let snapshot = ui.state.document_output_snapshot(runtime);
        assert_eq!(
            snapshot.canvas_fill(),
            Some(runeshot_export::DARK_CANVAS_FILL)
        );
        let rendered = runeshot_export::flatten_canvas(
            runtime.background().surface(),
            runtime.editor().document(),
            None,
        )
        .unwrap()
        .surface;
        let pixels = Pixels::new();
        pixels.set(rendered.width(), rendered.height(), rendered.into_bytes());
        let token = runtime.operation_token();
        ui.update(move |state, _| state.set_document_preview_pixels(token, pixels));
        ui.frame(0.0);
        let board = element(&ui, "transparency-checkerboard");
        let margin = element(&ui, "canvas-margin-0");
        assert!((margin.rect[1] + margin.rect[3] - board.rect[1]).abs() < 0.1);
        let dark_fill = margin.fill;
        ui.update(|state, _| state.theme_mode = ThemeMode::Light);
        ui.frame(0.0);
        assert_ne!(element(&ui, "canvas-margin-0").fill, dark_fill);
        let runtime = ui.state.document_runtime().unwrap();
        assert_eq!(
            ui.state.document_output_snapshot(runtime).canvas_fill(),
            Some(runeshot_export::LIGHT_CANVAS_FILL)
        );
    }

    #[test]
    fn theme_and_contrast_chrome_never_tint_captured_pixels() {
        let state = live_document_state();
        let background = state
            .document_runtime()
            .expect("live document")
            .background()
            .clone();
        let generation = state
            .document_runtime()
            .expect("live document")
            .generation();
        let mut runtime = runtime_at(state, true, (1_280.0, 720.0), 1.0);
        settle(&mut runtime);
        let before = element(&runtime, "captured-pixels");
        assert_eq!(before.fill, Color::TRANSPARENT);

        runtime.update(|state, _| {
            state.theme_mode = ThemeMode::Light;
            state.high_contrast = true;
        });
        settle(&mut runtime);
        let after = element(&runtime, "captured-pixels");
        assert_eq!(after.fill, Color::TRANSPARENT);
        assert_eq!(after.rect, before.rect);
        let document = runtime.state.document_runtime().expect("live document");
        assert_eq!(document.generation(), generation);
        assert!(document.background().shares_allocation_with(&background));
    }

    #[test]
    fn transparency_checkerboard_is_bounded_to_every_document_aspect() {
        for (width, height) in [(1_600, 900), (900, 1_600), (2_400, 600), (600, 2_400)] {
            let mut state = live_document_state_with_size(width, height);
            state.set_fit();
            let document = state.document_runtime().expect("live document");
            let generation = document.generation();
            let revision = document.editor().revision();
            let history = document.editor().stats();
            let background = document.background().clone();
            let mut runtime = runtime_at(state, true, (1_280.0, 720.0), 1.0);
            settle(&mut runtime);
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));
            let board = element(&runtime, "transparency-checkerboard");
            let canvas = element(&runtime, "capture-canvas");
            let local = runtime
                .state
                .rendered_document_rect()
                .expect("rendered document rect");
            let expected = [
                canvas.rect[0] + local[0],
                canvas.rect[1] + local[1],
                local[2],
                local[3],
            ];
            for (actual, expected) in board.rect.into_iter().zip(expected) {
                assert_near(f64::from(actual), f64::from(expected));
            }
            let document = runtime.state.document_runtime().expect("live document");
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert!(document.background().shares_allocation_with(&background));
            settle(&mut runtime);
        }
    }

    #[test]
    fn transparency_checkerboard_tracks_zoom_pan_resize_and_dpi_without_model_changes() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let state = live_document_state();
            let document = state.document_runtime().expect("live document");
            let generation = document.generation();
            let revision = document.editor().revision();
            let history = document.editor().stats();
            let dirty = document.is_dirty();
            let background = document.background().clone();
            let mut runtime = runtime_at(state, true, (1_280.0, 720.0), scale);
            settle(&mut runtime);
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));

            runtime.key(KeyEvent::from(Key::Command('0')));
            runtime.frame(0.0);
            assert_eq!(
                runtime
                    .state
                    .document_runtime()
                    .expect("live document")
                    .view()
                    .canvas()
                    .zoom(),
                CanvasZoom::Fit
            );
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));

            runtime.key(KeyEvent::from(Key::Command('1')));
            runtime.frame(0.0);
            assert_eq!(
                runtime
                    .state
                    .document_runtime()
                    .expect("live document")
                    .view()
                    .canvas()
                    .zoom(),
                CanvasZoom::Manual(1.0)
            );
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));

            runtime.update(|state, _| {
                let canvas = state
                    .document_runtime
                    .as_mut()
                    .expect("live document")
                    .view_mut()
                    .canvas_mut();
                let anchor = canvas.viewport().center();
                canvas
                    .set_manual_zoom_around(4.0, anchor)
                    .expect("manual zoom succeeds");
            });
            runtime.frame(0.0);
            let before_pan = element(&runtime, "transparency-checkerboard").rect;
            runtime.update(|state, _| {
                state.pan_canvas_by(120.0, -70.0);
            });
            runtime.frame(0.0);
            assert_ne!(
                element(&runtime, "transparency-checkerboard").rect,
                before_pan
            );
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));

            runtime.set_viewport((960.0, 640.0), scale);
            settle(&mut runtime);
            assert_checkerboard_contract(&runtime, &Palette::for_dark(true));
            let document = runtime.state.document_runtime().expect("live document");
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert_eq!(document.is_dirty(), dirty);
            assert!(document.background().shares_allocation_with(&background));
            settle(&mut runtime);
        }
    }

    #[test]
    fn transparency_checkerboard_uses_semantic_theme_and_system_contrast_roles() {
        for (theme_mode, system_dark, high_contrast, expected) in [
            (ThemeMode::Dark, true, false, Palette::for_mode(true, false)),
            (
                ThemeMode::Light,
                false,
                false,
                Palette::for_mode(false, false),
            ),
            (
                ThemeMode::System,
                true,
                false,
                Palette::for_mode(true, false),
            ),
            (ThemeMode::Dark, true, true, Palette::for_mode(true, true)),
        ] {
            let mut state = live_document_state();
            state.theme_mode = theme_mode;
            state.high_contrast = high_contrast;
            let mut runtime = runtime_at(state, system_dark, (1_280.0, 720.0), 1.0);
            settle(&mut runtime);
            assert_checkerboard_contract(&runtime, &expected);
            settle(&mut runtime);
        }

        let color = |r, g, b| Color { r, g, b, a: 1.0 };
        let system = SystemContrast {
            window: color(0.06, 0.12, 0.18),
            text: color(0.94, 0.88, 0.81),
            highlight: color(0.14, 0.41, 0.68),
            highlight_text: color(1.0, 1.0, 1.0),
            disabled: color(0.44, 0.50, 0.56),
            button: color(0.25, 0.31, 0.38),
            button_text: color(0.91, 0.93, 0.95),
            link: color(0.44, 0.82, 1.0),
        };
        let mut runtime = runtime_at(live_document_state(), false, (1_280.0, 720.0), 1.0);
        runtime.set_system_contrast(Some(system));
        runtime.frame(0.0);
        settle(&mut runtime);
        let expected = Palette::for_environment(false, false, Some(system), 1.0);
        assert_checkerboard_contract(&runtime, &expected);
        settle(&mut runtime);
    }

    #[test]
    fn tooltips_use_pointer_delay_focus_immediacy_shortcuts_and_reduced_motion() {
        let mut pointer = runtime();
        let (x, y) = pointer.find("copy").expect("copy control");
        pointer.pointer_move(x, y);
        pointer.frame(1.0 / 60.0);
        pointer.frame(0.42);
        assert!(pointer.help_tooltip().is_none());
        pointer.frame(0.04);
        assert_eq!(
            pointer.help_tooltip().map(|(help, _)| help.to_owned()),
            Some("Copy image Ctrl C".to_owned())
        );
        settle(&mut pointer);
        assert_eq!(
            pointer.help_tooltip().map(|(help, _)| help.to_owned()),
            Some("Copy image Ctrl C".to_owned())
        );
        for _ in 0..3 {
            assert!(!pointer.frame(1.0 / 60.0));
            assert!(pointer.help_tooltip().is_some());
        }

        pointer.pointer_leave();
        pointer.frame(0.0);
        settle(&mut pointer);
        assert!(pointer.help_tooltip().is_none());
        for _ in 0..3 {
            assert!(!pointer.frame(1.0 / 60.0));
            assert!(pointer.help_tooltip().is_none());
        }

        let mut keyboard = runtime();
        keyboard.update(|_, tx| tx.focus("save", true));
        keyboard.frame(0.0);
        let (help, tooltip) = keyboard.help_tooltip().expect("focused help is immediate");
        assert_eq!(help, "Save image Ctrl S");
        let focused = element(&keyboard, "save").rect;
        assert!(
            tooltip[0] + tooltip[2] <= focused[0]
                || focused[0] + focused[2] <= tooltip[0]
                || tooltip[1] + tooltip[3] <= focused[1]
                || focused[1] + focused[3] <= tooltip[1]
        );
        assert_eq!(
            element(&keyboard, "fit-canvas").help.as_deref(),
            Some("Fit canvas Ctrl 0")
        );

        keyboard.set_system_reduced_motion(true);
        keyboard.frame(0.0);
        settle(&mut keyboard);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn two_hundred_percent_text_scale_preserves_primary_actions_and_fits_essential_text() {
        let mut wide = runtime_at(State::default(), true, (1_280.0, 720.0), 2.0);
        assert!(wide.find("title-bar").is_none());
        wide.set_system_text_scale(2.0);
        wide.frame(0.0);
        settle(&mut wide);
        assert!(
            !wide
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("Untitled capture"))
        );
        assert!(
            !wide
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("System appearance"))
        );
        let splitter = element(&wide, "inspector-splitter");
        assert_eq!(splitter.role, "separator");
        assert!(splitter.focusable);

        let mut compact = runtime_at(State::default(), true, (800.0, 560.0), 1.0);
        compact.set_system_text_scale(2.0);
        compact.frame(0.0);
        settle(&mut compact);
        for key in [
            "tool-pen",
            "undo",
            "redo",
            "copy",
            "save",
            "more-tools",
            "toggle-inspector",
            "app-settings",
            "zoom-out",
            "zoom-in",
            "fit-canvas",
        ] {
            let control = element(&compact, key);
            assert!(
                control.visible[2] > 0.0 && control.visible[3] > 0.0,
                "{key}"
            );
        }
        assert!(compact.find("inspector-drawer").is_none());

        click(&mut compact, "more-tools");
        assert_eq!(element(&compact, "editor-menu").role, "menu");
        assert_eq!(element(&compact, "menu-eraser").role, "menuitem");
        let menu_row = element(&compact, "menu-eraser");
        let menu_text = text_element(&compact, "Eraser");
        assert!(menu_row.rect[3] >= menu_text.rect[3]);
        assert!(menu_text.visible[3] + 0.5 >= menu_text.rect[3]);
        assert!(menu_text.rect[3] >= type_::LABEL.line_px() * 1.9);
        compact.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        compact.frame(0.0);

        let essential = element(&compact, "tool-pen");
        assert_eq!(essential.label.as_deref(), Some("Pen"));
        assert!(essential.visible[3] > 0.0);
        let status = text_element(&compact, "Ready");
        assert!(status.visible[3] + 0.5 >= status.rect[3]);
        click(&mut compact, "toggle-inspector");
        assert_eq!(element(&compact, "inspector-drawer").role, "dialog");
        assert!(element(&compact, "inspector-scroll").rect[3] > 0.0);

        compact.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut compact);
        for key in [
            "rail-select",
            "expert-undo",
            "expert-redo",
            "expert-copy",
            "expert-save",
            "expert-export",
            "expert-toggle-inspector",
            "app-settings",
            "zoom-out",
            "zoom-in",
            "fit-canvas",
        ] {
            let control = element(&compact, key);
            assert!(
                control.visible[2] > 0.0 && control.visible[3] > 0.0,
                "{key}"
            );
        }
        assert!(compact.find("inspector-drawer").is_none());
        click(&mut compact, "expert-toggle-inspector");
        assert_eq!(element(&compact, "inspector-drawer").role, "dialog");
        settle(&mut compact);
    }

    #[test]
    fn empty_capturing_and_editing_states_are_distinct() {
        let mut empty = State::default();
        empty.show_empty();
        let empty_runtime = runtime_with(empty, true);
        assert!(empty_runtime.find("empty-state").is_some());
        assert!(empty_runtime.find("capture-canvas").is_none());

        let mut capturing = State::default();
        capturing.show_capturing();
        let capturing_runtime = runtime_with(capturing, true);
        assert!(capturing_runtime.find("empty-state").is_some());

        let editing_runtime = runtime();
        assert!(editing_runtime.find("editing-workspace").is_some());
        assert!(editing_runtime.find("annotation-inspector").is_some());
    }

    #[test]
    fn landing_keeps_capture_and_settings_visible_at_the_minimum_window_size() {
        let state = State::production().with_recording_available();
        let mut runtime = runtime_at(state, true, launcher_spec().size, 1.25);
        for key in [
            "new-recording",
            "selection-region",
            "selection-window",
            "selection-fullscreen",
            "new-capture",
            "app-settings",
        ] {
            let control = element(&runtime, key);
            assert!(
                control
                    .rect
                    .into_iter()
                    .zip(control.visible)
                    .all(|(layout, visible)| (layout - visible).abs() < 0.1),
                "{key} is clipped: {:?} vs {:?}",
                control.rect,
                control.visible,
            );
        }
        assert!(runtime.find("zoom-in").is_none());
        click(&mut runtime, "selection-window");
        click(&mut runtime, "new-recording");
        assert_eq!(
            runtime.state.take_capture_intent(),
            Some(CaptureIntent::Begin {
                capture_mode: CaptureMode::Video,
                selection_mode: SelectionMode::Window,
                countdown_enabled: false,
            })
        );
    }

    include!("settings/palette_window_tests.rs");

    #[test]
    fn preview_display_setting_requires_multiple_monitors() {
        let mut state = State::production();
        state.show_app_settings();
        state.settings_page = settings::SettingsPage::Defaults;
        let mut runtime = runtime_at(state, false, (1152.0, 860.0), 1.0);
        settle(&mut runtime);
        assert!(runtime.find("settings-preview-primary-display").is_none());
        runtime.update(|state, _| state.set_settings_multiple_displays(true));
        settle(&mut runtime);
        click(&mut runtime, "settings-preview-primary-display");
        assert_eq!(
            runtime.state.settings_preferences.capture.preview_display,
            runeshot_app::CapturePreviewDisplay::Primary
        );
        runtime.update(|state, _| state.set_settings_multiple_displays(false));
        settle(&mut runtime);
        assert!(runtime.find("settings-preview-primary-display").is_none());
    }

    #[test]
    fn settings_uses_live_choices_and_preserves_focus_and_capture_state_on_close() {
        let (sender, receiver) = mpsc::channel();
        let state = State::with_intent_sender(sender).with_recording_available();
        let mut runtime = runtime_at(state, false, (800.0, 560.0), 1.0);
        click(&mut runtime, "app-settings");
        settle(&mut runtime);
        assert!(runtime.state.settings_open);
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::ListDevices { document_id: None }),
        );
        assert!(runtime.find("capture-controls").is_none());
        assert_checked(&runtime, "settings-screenshot-autosave", Some("False"));
        assert!(element(&runtime, "settings-screenshot-autosave").visible[3] > 0.0);
        click(&mut runtime, "settings-screenshot-autosave");
        assert!(runtime.state.settings_preferences.screenshot.auto_save);
        assert_checked(&runtime, "settings-screenshot-autosave", Some("True"));
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Preference(PreferenceChange::SetScreenshotAutoSave(true))
        );
        click(&mut runtime, "settings-format-jpeg");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Preference(PreferenceChange::SetImageFormat(
                runeshot_app::ImageFormat::Jpeg
            ))
        );
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("JPEG quality")
        );
        click(&mut runtime, "settings-screenshot-folder");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::ChooseFolder {
                output: SettingsOutput::Screenshot,
                document_id: None
            })
        );
        runtime.key(KeyEvent {
            key: Key::Command('n'),
            mods: rune::Mods {
                ctrl: true,
                cmd: true,
                ..rune::Mods::default()
            },
        });
        assert!(receiver.try_recv().is_err());
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert!(runtime.find("settings-scroll").is_none());
        assert!(element(&runtime, "app-settings").focused);
        assert_eq!(runtime.state.workspace, WorkspaceState::Empty);
        settle(&mut runtime);
    }

    #[test]
    fn settings_categories_stay_to_the_left_at_both_window_sizes() {
        for size in [(400.0, 300.0), (1280.0, 840.0)] {
            let mut state = State::default();
            state.show_app_settings();
            let mut runtime = runtime_at(state, true, size, 1.0);
            settle(&mut runtime);

            let back = element(&runtime, "settings-back");
            assert_eq!(back.label.as_deref(), Some("Back"));
            assert_eq!(back.rect[2], back.rect[3]);
            assert!(back.focusable);
            let [_, header_y, _, header_h] = element(&runtime, "settings-header").rect;
            let [pane_x, pane_y, _, _] = element(&runtime, "settings-scroll").rect;
            assert!((pane_y - header_y - header_h).abs() < 1.0);
            let mut previous_y = pane_y;
            for key in [
                "settings-images",
                "settings-video",
                "settings-capture",
                "settings-appearance",
                "settings-colors",
                "settings-info",
            ] {
                let tab = element(&runtime, key);
                let [x, y, w, _] = tab.rect;
                assert!(y > previous_y && x + w <= pane_x);
                assert_eq!(tab.visible, tab.rect);
                previous_y = y;
            }
            click(&mut runtime, "settings-appearance");
            assert_checked(&runtime, "settings-appearance", Some("True"));
            assert_checked(&runtime, "settings-images", Some("False"));
            runtime.update(|_, tx| tx.focus("settings-back", true));
            settle(&mut runtime);
            assert!(element(&runtime, "settings-back").focused);
            runtime.key(KeyEvent::from(Key::Enter));
            runtime.frame(0.0);
            assert!(!runtime.state.settings_open);
        }
    }

    #[test]
    fn launcher_sizes_settings_for_both_tray_and_in_app_entry() {
        let (sender, events) = mpsc::channel();
        let mut state = State::production();
        // On first tray activation the broker updates state before opening the window.
        state.show_app_settings();
        let first = sender.clone();
        state.set_launcher_settings_resize(move |open| first.send(open).unwrap());
        assert!(events.try_recv().unwrap());

        let mut runtime = runtime_at(state, true, (800.0, 560.0), 1.0);
        click(&mut runtime, "settings-back");
        assert!(!events.try_recv().unwrap());
        settle(&mut runtime);
        click(&mut runtime, "app-settings");
        assert!(events.try_recv().unwrap());
        runtime.state.show_launcher();
        assert!(!events.try_recv().unwrap());

        // The tray can also target a live launcher or recreate a closed one.
        runtime.state.show_app_settings();
        assert!(events.try_recv().unwrap());
        runtime.state.restore_launcher_window_size();
        assert!(!events.try_recv().unwrap());
        runtime
            .state
            .set_launcher_settings_resize(move |open| sender.send(open).unwrap());
        assert!(events.try_recv().unwrap());
    }

    #[test]
    fn settings_info_uses_the_pane_width_and_stays_at_the_top() {
        for (size, dark, text_scale) in [
            ((400.0, 300.0), true, 1.0),
            ((800.0, 560.0), true, 1.0),
            ((1280.0, 840.0), false, 1.0),
            ((800.0, 560.0), true, 2.0),
        ] {
            let mut state = State::default();
            state.set_update_status(UpdateStatus::Idle);
            state.show_app_settings();
            let mut runtime = runtime_at(state, dark, size, 1.0);
            runtime.set_system_text_scale(text_scale);
            settle(&mut runtime);
            click(&mut runtime, "settings-info");
            settle(&mut runtime);

            let [x, y, w, _] = element(&runtime, "settings-scroll").rect;
            let [left, top, width, _] = element(&runtime, "settings-info-content").rect;
            assert!(top >= y && top <= y + 21.0);
            assert!(left >= x && left + width <= x + w + 1.0);
            assert!(width >= (w - 50.0).min(859.0));
            let version = element(&runtime, "settings-info-version").rect;
            for status in [
                UpdateStatus::Checking,
                UpdateStatus::Unavailable,
                UpdateStatus::Available {
                    version: "1.10.0".to_owned(),
                    show_banner: true,
                },
                UpdateStatus::Current,
            ] {
                runtime.update(move |state, _| state.set_update_status(status));
                settle(&mut runtime);
                assert_eq!(element(&runtime, "settings-info-version").rect, version);
                let check = element(&runtime, "settings-check-updates").rect;
                let startup = element(&runtime, "settings-update-startup").rect;
                assert!(check[1] + check[3] <= startup[1]);
                assert!((startup[2] - width).abs() < 1.0);
            }
            if size.0 >= 800.0 && text_scale == 1.0 {
                for key in [
                    "settings-info-guides",
                    "settings-info-github",
                    "settings-info-author",
                ] {
                    let item = element(&runtime, key);
                    assert_eq!(item.visible, item.rect, "{key} at {size:?}");
                }
            }
        }
    }

    #[test]
    fn settings_info_links_work_with_and_without_update_support() {
        for status in [None, Some(UpdateStatus::Current)] {
            let mut state = State {
                update_status: status,
                ..State::default()
            };
            state.show_app_settings();
            let mut runtime = runtime_at(state, true, (800.0, 560.0), 1.0);
            click(&mut runtime, "settings-info");
            settle(&mut runtime);
            text_element(&runtime, "Help & updates");
            text_element(&runtime, concat!("ReClip ", env!("CARGO_PKG_VERSION")));
            text_element(&runtime, "Reflect DEV");
            for (key, url) in [
                ("settings-info-guides", "https://reclip.reflect.ba/guides"),
                (
                    "settings-info-github",
                    "https://github.com/markosole/ReClip",
                ),
                ("settings-info-author", "https://reflect.ba/"),
            ] {
                runtime.update(move |_, tx| tx.focus(key, true));
                settle(&mut runtime);
                runtime.key(KeyEvent::from(Key::Enter));
                runtime.frame(0.0);
                assert_eq!(runtime.take_url_requests(), [url]);
            }
        }
    }

    #[test]
    fn settings_checks_for_updates_and_keeps_download_after_banner_dismissal() {
        let (sender, intents) = mpsc::channel();
        let mut state = State::with_intent_sender(sender);
        state.set_installed_version("1.9.9");
        state.set_update_status(UpdateStatus::Idle);
        state.show_app_settings();
        let mut runtime = runtime_at(state, true, (800.0, 560.0), 1.0);
        click(&mut runtime, "settings-info");
        text_element(&runtime, "ReClip 1.9.9");
        let _ = intents.try_iter().count();

        click(&mut runtime, "settings-check-updates");
        assert_eq!(
            intents.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::CheckForUpdates { manual: true })
        );
        assert!(!element(&runtime, "settings-check-updates").focusable);

        runtime.update(|state, _| state.set_update_status(UpdateStatus::Unavailable));
        settle(&mut runtime);
        text_element(&runtime, "Unable to check for updates. Try again later.");
        assert!(element(&runtime, "settings-check-updates").focusable);
        runtime.update(|state, _| state.set_update_status(UpdateStatus::Current));
        settle(&mut runtime);
        text_element(&runtime, "You are up to date.");

        runtime.update(|state, _| {
            state.set_update_status(UpdateStatus::Available {
                version: "1.10.0".to_owned(),
                show_banner: true,
            });
        });
        settle(&mut runtime);
        text_element(&runtime, "ReClip 1.10.0 is available.");
        assert!(runtime.find("update-banner").is_none());
        assert!(runtime.find("settings-download-update").is_some());
        click(&mut runtime, "update-banner-dismiss");
        assert_eq!(
            intents.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::DismissUpdate)
        );
        assert!(runtime.find("update-banner-dismiss").is_none());
        click(&mut runtime, "settings-download-update");
        assert_eq!(
            intents.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::OpenUpdateDownload { document_id: None })
        );
        click(&mut runtime, "settings-update-startup");
        assert_eq!(
            intents.try_recv().unwrap(),
            UiIntent::Preference(PreferenceChange::SetCheckUpdatesOnStartup(false))
        );
    }

    #[test]
    fn settings_separates_video_audio_and_output_prefs_from_screenshot_prefs() {
        use runeshot_app::{RecordingCodec, RecordingEncoder, RecordingFrameRate};

        let (sender, receiver) = mpsc::channel();
        let mut state = State::with_intent_sender(sender).with_recording_available();
        state.show_app_settings();
        let mut runtime = runtime_at(state, true, (1200.0, 1600.0), 1.0);
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::ListDevices { document_id: None }),
        );
        click(&mut runtime, "settings-video");
        assert_checked(&runtime, "settings-microphone", Some("False"));
        assert_checked(&runtime, "settings-system-sound", Some("True"));
        for (key, change) in [
            (
                "settings-microphone",
                PreferenceChange::SetRecordingMicrophone(true),
            ),
            (
                "settings-system-sound",
                PreferenceChange::SetRecordingSystemSound(false),
            ),
            (
                "settings-codec-hevc",
                PreferenceChange::SetRecordingCodec(RecordingCodec::Hevc),
            ),
            (
                "settings-encoder-software",
                PreferenceChange::SetRecordingEncoder(RecordingEncoder::Software),
            ),
            (
                "settings-fps-60",
                PreferenceChange::SetRecordingFrameRate(RecordingFrameRate::Fps60),
            ),
            (
                "settings-recording-autosave",
                PreferenceChange::SetRecordingAutoSave(false),
            ),
        ] {
            click(&mut runtime, key);
            assert_eq!(receiver.try_recv().unwrap(), UiIntent::Preference(change));
        }
        click(&mut runtime, "settings-recording-folder");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::ChooseFolder {
                output: SettingsOutput::Recording,
                document_id: None
            })
        );
        assert_eq!(
            runtime.state.settings_preferences.screenshot,
            runeshot_app::ScreenshotPreferences::default()
        );
    }

    #[test]
    fn microphone_picker_persists_endpoint_ids_and_can_restore_the_system_default() {
        let (sender, receiver) = mpsc::channel();
        let mut state = State::with_intent_sender(sender).with_recording_available();
        state.show_app_settings();
        let _request = receiver.try_recv().unwrap();
        state.set_settings_microphones(Ok(vec![
            MicrophoneOption {
                id: "usb-a".to_owned(),
                name: "USB microphone".to_owned(),
            },
            MicrophoneOption {
                id: "usb-b".to_owned(),
                name: "USB microphone".to_owned(),
            },
        ]));
        let mut runtime = runtime_at(state, false, (1200.0, 1600.0), 1.0);
        click(&mut runtime, "settings-video");
        click(&mut runtime, "settings-microphone-devices");
        assert_checked(&runtime, "settings-microphone-default", Some("True"));
        click(&mut runtime, "settings-microphone-device-usb-b");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Preference(PreferenceChange::SetRecordingMicrophoneDevice(Some(
                "usb-b".to_owned()
            ))),
        );
        assert_checked(&runtime, "settings-microphone-device-usb-b", Some("True"));
        click(&mut runtime, "settings-microphone-refresh");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::ListDevices { document_id: None }),
        );
        runtime.update(|state, _| state.set_settings_microphones(Ok(Vec::new())));
        settle(&mut runtime);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Selected microphone unavailable")
        );
        assert_eq!(
            runtime
                .state
                .settings_preferences
                .recording
                .microphone_device
                .as_deref(),
            Some("usb-b")
        );
        click(&mut runtime, "settings-microphone-default");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Preference(PreferenceChange::SetRecordingMicrophoneDevice(None)),
        );
        assert_checked(&runtime, "settings-microphone-default", Some("True"));
        click(&mut runtime, "settings-windows-capture-border");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Settings(SettingsIntent::OpenCaptureBorderSettings { document_id: None }),
        );
    }

    #[test]
    fn captured_pixels_replace_the_demo_surface() {
        let pixels = Pixels::new();
        pixels.set(2, 2, vec![255; 16]);
        let mut state = State::default();
        state.set_capture_pixels(pixels);
        let runtime = runtime_with(state, true);
        assert!(runtime.find("captured-pixels").is_some());
        assert!(runtime.find("capture-canvas").is_some());
        assert_eq!(
            element(&runtime, "captured-pixels").label.as_deref(),
            Some("Captured screenshot pixels")
        );
        assert!(runtime.find("selection-overlay").is_none());
        assert!(runtime.find("selection-actions").is_none());
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Position & size")
        );
        assert_eq!(FALLBACK_CAPTURE_SURFACE_FIT, SurfaceFit::Fit);
    }

    #[test]
    fn production_state_starts_empty_without_storybook_history() {
        let state = State::production();
        assert_eq!(state.workspace, WorkspaceState::Empty);
        assert_eq!(state.undo_depth, 0);
        assert!(state.captured_pixels.is_none());
        let runtime = runtime_with(state, true);
        assert!(runtime.find("empty-state").is_some());
        assert!(runtime.find("editing-workspace").is_none());
    }

    #[test]
    fn editing_shell_has_no_placeholder_copy_and_names_unavailable_actions() {
        let runtime = runtime();
        let tree = runtime.accessibility_json().to_string();
        assert!(!tree.to_ascii_lowercase().contains("coming soon"));
        assert!(tree.contains("Redo unavailable"));
        assert!(tree.contains("disabled"));
    }

    #[test]
    fn transform_field_is_present_at_reference_width() {
        let runtime = runtime();
        let field = element(&runtime, "geometry-field");
        assert!(field.rect[2] > 0.0);
        assert!(field.rect[3] >= 32.0);
    }

    #[test]
    fn injected_sink_receives_typed_main_and_shortcut_intents() {
        let (sender, receiver) = mpsc::channel();
        let mut runtime = runtime_with(State::with_intent_sender(sender), true);
        click(&mut runtime, "selection-window");
        runtime.key(KeyEvent {
            key: Key::Command('n'),
            mods: rune::Mods {
                ctrl: true,
                cmd: true,
                ..rune::Mods::default()
            },
        });
        runtime.frame(0.0);

        assert_eq!(
            receiver.recv().expect("selection mode intent"),
            UiIntent::SetSelectionMode(SelectionMode::Window)
        );
        assert_eq!(
            receiver.recv().expect("begin capture intent"),
            UiIntent::Capture(CaptureIntent::Begin {
                capture_mode: CaptureMode::Image,
                selection_mode: SelectionMode::Window,
                countdown_enabled: false,
            })
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn document_editor_scopes_copy_and_close_to_its_stable_identity() {
        let (sender, receiver) = mpsc::channel();
        let document_id = DocumentId::new();
        let pixels = Pixels::new();
        pixels.set(2, 2, vec![255; 16]);
        let mut state = State::with_document_intent_sender(document_id, sender);
        state.set_capture_pixels(pixels);
        let mut runtime = runtime_with(state, true);

        click(&mut runtime, "copy");
        runtime.state.notify_document_closed();

        assert_eq!(
            receiver.recv().expect("scoped copy intent"),
            UiIntent::Document {
                document_id,
                intent: EditorIntent::Copy,
            }
        );
        assert_eq!(
            receiver.recv().expect("scoped close intent"),
            UiIntent::Document {
                document_id,
                intent: EditorIntent::Close,
            }
        );
        assert!(runtime.state.captured_pixels.is_none());
    }

    #[test]
    fn undo_republishes_the_exact_runtime_summary() {
        let (sender, receiver) = mpsc::channel();
        let mut state = live_document_state();
        state.attach_intent_sender(sender);
        let document_id = state.document_id.expect("live document id");
        state.undo();
        let summary = state.document_runtime().expect("runtime remains").summary();
        assert_eq!(
            receiver.recv().expect("runtime summary"),
            UiIntent::DocumentRuntimeChanged {
                document_id,
                summary,
                preview_current: state.has_current_document_preview(summary.token()),
            }
        );
    }

    #[test]
    fn save_completion_only_cleans_the_generation_that_was_published() {
        let mut current = live_document_state();
        let current_token = current
            .document_runtime()
            .expect("runtime exists")
            .operation_token();
        let clean = current
            .complete_document_save(current_token, "Saved current.png".to_owned())
            .expect("runtime summary");
        assert_eq!(clean.token(), current_token);
        assert!(!clean.is_dirty());
        assert_eq!(current.status_message.as_deref(), Some("Saved current.png"));

        let mut raced = live_document_state();
        let stale = raced
            .document_runtime()
            .expect("runtime exists")
            .operation_token();
        let runtime = raced.document_runtime.as_mut().expect("runtime exists");
        let before = runtime.editor().document().crop();
        runtime
            .execute(
                EditCommand::SetCrop {
                    before,
                    after: DocumentRect::from_xywh(10.0, 10.0, 1_500.0, 800.0)
                        .expect("test crop is valid"),
                },
                HistoryMerge::Never,
            )
            .expect("second edit is valid");
        let dirty = raced
            .complete_document_save(stale, "Saved stale.png".to_owned())
            .expect("runtime summary");
        assert!(dirty.is_dirty());
        assert_ne!(dirty.token(), stale);
        assert_eq!(
            raced.status_message.as_deref(),
            Some("Saved stale.png; newer edits remain unsaved")
        );
    }

    #[test]
    fn public_capture_status_and_error_transitions_are_headless_safe() {
        let mut state = State::default();
        state.begin_capture();
        assert_eq!(state.workspace, WorkspaceState::Editing);
        assert!(matches!(
            state.take_capture_intent(),
            Some(CaptureIntent::Begin { .. })
        ));
        state.set_status("Encoding preview");
        assert_eq!(state.status_text(), "Encoding preview");
        state.set_error("display disappeared");
        assert_eq!(state.workspace, WorkspaceState::Empty);
        assert_eq!(state.error_message.as_deref(), Some("display disappeared"));
    }

    #[test]
    fn clean_preview_clears_only_the_prior_preview_warning() {
        let mut state = State::default();
        state.apply_preview_warning(Some("Preview is partial".to_owned()));
        assert_eq!(state.status_message.as_deref(), Some("Preview is partial"));
        assert!(state.preview_warning_active);

        state.apply_preview_warning(None);
        assert_eq!(state.status_message, None);
        assert!(!state.preview_warning_active);
    }

    #[test]
    fn clean_preview_preserves_newer_unrelated_status_and_error_ownership() {
        let mut status = State::default();
        status.apply_preview_warning(Some("Preview is partial".to_owned()));
        status.set_status("Saved current.png");
        status.apply_preview_warning(None);
        assert_eq!(status.status_message.as_deref(), Some("Saved current.png"));
        assert!(!status.preview_warning_active);

        let mut error = State::default();
        error.apply_preview_warning(Some("Preview is partial".to_owned()));
        error.set_error("display disappeared");
        error.apply_preview_warning(None);
        assert_eq!(
            error.status_message.as_deref(),
            Some("Capture failed: display disappeared")
        );
        assert!(!error.preview_warning_active);
    }

    #[test]
    fn accessibility_tree_names_editor_landmarks_and_controls() {
        let runtime = runtime();
        let tree = runtime.accessibility_json().to_string();
        for label in [
            "ReClip screen capture editor",
            "Annotation and output commands",
            "Annotation inspector",
            "Screenshot preview with adjustable selection",
            "Confirm region",
            "Copy image",
            "Settings",
        ] {
            assert!(tree.contains(label), "accessibility tree missing {label}");
        }
    }

    #[test]
    fn headless_golden_layout_contract_is_stable() {
        let runtime = runtime();
        assert!(runtime.find("title-bar").is_none());
        assert_eq!(element(&runtime, "editor-toolbar").rect[3], 54.0);
        assert_eq!(element(&runtime, "status-bar").rect[3], 34.0);
        assert!(element(&runtime, "capture-canvas").rect[2] > 0.0);
        assert_eq!(element(&runtime, "annotation-inspector").rect[2], 272.0);
    }

    #[test]
    fn standard_and_expert_are_two_layouts_over_one_state() {
        let document_id = DocumentId::new();
        let pixels = Pixels::new();
        pixels.set(2, 2, vec![255; 16]);
        let mut state = State {
            document_id: Some(document_id),
            active_tool: EditorTool::Arrow,
            zoom_percent: 175,
            pan_x: -42.5,
            pan_y: 18.25,
            inspector_tab: InspectorTab::Layers,
            canvas_focus: true,
            dirty: true,
            undo_depth: 9,
            captured_pixels: Some(pixels),
            ..State::default()
        };
        let selection = state.selection;

        state.set_workspace_mode(EditorWorkspaceMode::Expert);
        assert_eq!(state.document_id, Some(document_id));
        assert_eq!(state.active_tool, EditorTool::Arrow);
        assert_eq!(state.zoom_percent, 175);
        assert_eq!((state.pan_x, state.pan_y), (-42.5, 18.25));
        assert_eq!(state.inspector_tab, InspectorTab::Layers);
        assert!(state.canvas_focus);
        assert!(state.dirty);
        assert_eq!(state.undo_depth, 9);
        assert_eq!(state.selection, selection);
        assert!(state.captured_pixels.is_some());
        state.canvas_focus = false;
        let expert = runtime_with(state, true);
        assert!(expert.find("expert-global-bar").is_some());
        assert!(expert.find("expert-tool-rail").is_some());
        assert_eq!(element(&expert, "annotation-inspector").rect[2], 288.0);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn live_document_runtime_is_the_single_editor_and_view_authority() {
        let mut state = live_document_state();
        state.set_workspace_mode(EditorWorkspaceMode::Standard);
        let mut runtime = runtime_at(state, true, (1_280.0, 720.0), 1.5);
        runtime.frame(0.0);
        runtime.frame(0.0);
        let standard_canvas = element(&runtime, "capture-canvas").rect;
        let document = runtime.state.document_runtime().expect("runtime exists");
        let canvas = document.view().canvas();
        let document_id = document.id();
        let background = document.background().clone();
        let generation = document.generation();
        let revision = document.editor().revision();
        let history = document.editor().stats();
        let dirty = document.is_dirty();
        let selected_nodes = document.view().selected_nodes().clone();
        let tool = document.view().active_tool();
        let zoom = canvas.zoom();
        let center = canvas.center_document_point();
        let inspector_tab = document.view().inspector().active_tab();
        let inspector_collapsed = document.view().inspector().is_collapsed();
        let standard_width = document
            .view()
            .inspector()
            .width(EditorWorkspaceMode::Standard);
        let expert_width = document
            .view()
            .inspector()
            .width(EditorWorkspaceMode::Expert);

        assert!(generation.get() > 0);
        assert!(revision.get() > 0);
        assert!(document.is_dirty());
        assert!(history.undo_commands > 0);
        assert_eq!(selected_nodes.len(), 1);
        let selected_node = *selected_nodes.iter().next().expect("one selected node");
        assert!(document.editor().document().node(selected_node).is_some());
        assert_eq!(tool, DocumentTool::Arrow);
        assert_eq!(zoom, CanvasZoom::Manual(2.0));
        assert_ne!(
            center,
            DocumentPoint::new(800.0, 450.0).expect("document center is valid")
        );
        assert_eq!(inspector_tab, DocumentInspectorTab::Layers);
        assert!(inspector_collapsed);
        assert_eq!(standard_width, 333.0);
        assert_eq!(expert_width, 377.0);
        assert_eq!(canvas.dpi_scale(), 1.5);
        assert_eq!(
            [
                canvas.viewport().left(),
                canvas.viewport().top(),
                canvas.viewport().size().width(),
                canvas.viewport().size().height(),
            ],
            standard_canvas.map(f64::from)
        );
        let rendered = canvas.rendered_document_rect();
        let captured = element(&runtime, "captured-pixels");
        for (actual, expected) in captured.rect.into_iter().zip([
            rendered.left(),
            rendered.top(),
            rendered.size().width(),
            rendered.size().height(),
        ]) {
            assert_near(f64::from(actual), expected);
        }
        for (actual, expected) in captured.visible.into_iter().zip(standard_canvas) {
            assert_near(f64::from(actual), f64::from(expected));
        }
        assert_ne!(captured.rect, captured.visible);
        assert!(runtime.find("capture-footer").is_none());
        assert!(runtime.find("selection-actions").is_none());

        for mode in [EditorWorkspaceMode::Expert, EditorWorkspaceMode::Standard] {
            runtime.update(|state, _| state.set_workspace_mode(mode));
            runtime.frame(0.0);
            runtime.frame(0.0);
            assert_eq!(runtime.state.workspace_mode, mode);
            let document = runtime.state.document_runtime().expect("runtime exists");
            assert_eq!(document.id(), document_id);
            assert!(document.background().shares_allocation_with(&background));
            assert_eq!(document.generation(), generation);
            assert_eq!(document.editor().revision(), revision);
            assert_eq!(document.editor().stats(), history);
            assert!(document.is_dirty());
            assert_eq!(document.view().selected_nodes(), &selected_nodes);
            assert_eq!(document.view().active_tool(), tool);
            assert_eq!(document.view().canvas().zoom(), zoom);
            assert_eq!(document.view().canvas().center_document_point(), center);
            assert_eq!(document.view().inspector().active_tab(), inspector_tab);
            assert_eq!(
                document.view().inspector().is_collapsed(),
                inspector_collapsed
            );
            assert_eq!(
                document
                    .view()
                    .inspector()
                    .width(EditorWorkspaceMode::Standard),
                standard_width
            );
            assert_eq!(
                document
                    .view()
                    .inspector()
                    .width(EditorWorkspaceMode::Expert),
                expert_width
            );
        }
        click(&mut runtime, "fit-canvas");
        let document = runtime.state.document_runtime().expect("runtime exists");
        assert_eq!(document.view().canvas().zoom(), CanvasZoom::Fit);
        assert_eq!(document.generation(), generation);
        assert_eq!(document.editor().revision(), revision);
        assert_eq!(document.editor().stats(), history);
        assert!(document.background().shares_allocation_with(&background));
        assert_eq!(document.is_dirty(), dirty);
        assert_eq!(document.view().active_tool(), tool);
        assert_eq!(document.view().inspector().active_tab(), inspector_tab);
        assert_eq!(
            document
                .view()
                .inspector()
                .width(EditorWorkspaceMode::Standard),
            standard_width
        );
        assert_eq!(
            document
                .view()
                .inspector()
                .width(EditorWorkspaceMode::Expert),
            expert_width
        );
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let settled_commits = runtime.stats.commits;
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(
            runtime.stats.commits, settled_commits,
            "layout feedback must settle without an idle commit loop"
        );
        for _ in 0..8 {
            assert!(!runtime.frame(1.0 / 60.0), "settled editor must stay idle");
        }
    }

    #[test]
    fn dpi_only_transition_updates_transform_without_changing_dip_viewport() {
        let mut runtime = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        runtime.frame(0.0);
        let before_canvas = element(&runtime, "capture-canvas").rect;
        let before_viewport = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas()
            .viewport();
        assert_eq!(
            runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .canvas()
                .dpi_scale(),
            1.0
        );

        runtime.set_viewport((1_280.0, 720.0), 2.0);
        runtime.frame(0.0);
        runtime.frame(0.0);
        runtime.frame(0.0);

        let canvas = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas();
        assert_eq!(element(&runtime, "capture-canvas").rect, before_canvas);
        assert_eq!(canvas.viewport(), before_viewport);
        assert_eq!(canvas.dpi_scale(), 2.0);
        let settled = (0..180).any(|_| !runtime.frame(1.0 / 60.0));
        assert!(settled, "DPI transition must reach an idle frame");
        for _ in 0..8 {
            assert!(!runtime.frame(1.0 / 60.0), "DPI observer must settle");
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn three_live_documents_resize_and_release_in_isolation() {
        let states = [
            live_document_state_with_size(640, 360),
            live_document_state_with_size(800, 600),
            live_document_state_with_size(1_200, 800),
        ];
        let document_ids = states.each_ref().map(|state| {
            state
                .document_runtime()
                .expect("document runtime exists")
                .id()
        });
        let tokens = states.each_ref().map(|state| {
            state
                .document_runtime()
                .expect("document runtime exists")
                .operation_token()
        });
        let backgrounds = states.each_ref().map(|state| {
            state
                .document_runtime()
                .expect("document runtime exists")
                .background()
                .downgrade()
        });
        for first in 0..states.len() {
            for second in (first + 1)..states.len() {
                let first = states[first].document_runtime().expect("runtime exists");
                let second = states[second].document_runtime().expect("runtime exists");
                assert_ne!(first.id(), second.id());
                assert_ne!(first.operation_token(), second.operation_token());
                assert!(
                    !first
                        .background()
                        .shares_allocation_with(second.background())
                );
            }
        }

        let mut runtimes = states.map(|state| runtime_at(state, true, (1_280.0, 720.0), 1.0));
        let required_sizes = [
            (800.0, 560.0),
            (960.0, 640.0),
            (1_280.0, 720.0),
            (1_600.0, 900.0),
        ];
        for active in 0..runtimes.len() {
            for size in required_sizes {
                for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
                    let before = runtimes.each_ref().map(|runtime| {
                        let document = runtime
                            .state
                            .document_runtime()
                            .expect("sibling runtime remains open");
                        (
                            document.view().canvas().viewport(),
                            document.view().canvas().dpi_scale(),
                        )
                    });
                    runtimes[active].set_viewport(size, scale);
                    settle(&mut runtimes[active]);

                    for index in 0..runtimes.len() {
                        let document = runtimes[index]
                            .state
                            .document_runtime()
                            .expect("runtime remains open during resize");
                        assert_eq!(document.id(), document_ids[index]);
                        assert_eq!(document.operation_token(), tokens[index]);
                        assert!(backgrounds[index].upgrade().is_some());
                        if index == active {
                            assert_eq!(document.view().canvas().dpi_scale(), f64::from(scale));
                        } else {
                            assert_eq!(document.view().canvas().viewport(), before[index].0);
                            assert_eq!(document.view().canvas().dpi_scale(), before[index].1);
                        }
                    }
                }
            }
        }

        close_document_and_assert_background_release(&mut runtimes[1], &backgrounds[1]);
        assert!(runtimes[1].state.document_runtime().is_none());
        assert!(backgrounds[1].upgrade().is_none());
        for index in [0, 2] {
            let document = runtimes[index]
                .state
                .document_runtime()
                .expect("sibling remains open");
            assert_eq!(document.id(), document_ids[index]);
            assert_eq!(document.operation_token(), tokens[index]);
            assert!(backgrounds[index].upgrade().is_some());
        }

        close_document_and_assert_background_release(&mut runtimes[0], &backgrounds[0]);
        assert!(backgrounds[0].upgrade().is_none());
        assert!(backgrounds[2].upgrade().is_some());
        let final_document = runtimes[2]
            .state
            .document_runtime()
            .expect("final sibling remains open");
        assert_eq!(final_document.id(), document_ids[2]);
        assert_eq!(final_document.operation_token(), tokens[2]);

        close_document_and_assert_background_release(&mut runtimes[2], &backgrounds[2]);
        assert!(
            backgrounds
                .iter()
                .all(|background| background.upgrade().is_none())
        );
    }

    #[test]
    fn closing_state_releases_runtime_background_after_broker_clone_drops() {
        let mut state = live_document_state();
        let broker_background = state
            .document_runtime()
            .expect("runtime exists")
            .background()
            .clone();
        let allocation = broker_background.downgrade();
        assert!(allocation.upgrade().is_some());

        state.notify_document_closed();
        assert!(state.document_runtime().is_none());
        assert!(state.captured_pixels.is_none());
        assert_eq!(broker_background.strong_count(), 1);
        assert!(allocation.upgrade().is_some());

        drop(broker_background);
        assert!(allocation.upgrade().is_none());
    }

    #[test]
    fn tab_canvas_focus_round_trips_without_mutating_editor_state() {
        let mut runtime = runtime();
        click(&mut runtime, "tool-arrow");
        assert!(element(&runtime, "tool-arrow").focused);
        let before = (
            runtime.state.active_tool,
            runtime.state.selection,
            runtime.state.zoom_percent,
            runtime.state.undo_depth,
        );
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.state.canvas_focus);
        assert!(runtime.find("annotation-inspector").is_none());
        assert!(runtime.find("editor-toolbar").is_none());
        assert_eq!(
            before,
            (
                runtime.state.active_tool,
                runtime.state.selection,
                runtime.state.zoom_percent,
                runtime.state.undo_depth
            )
        );
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(!runtime.state.canvas_focus);
        assert!(runtime.find("annotation-inspector").is_some());
    }

    #[test]
    fn layouts_fit_required_viewports_and_two_hundred_percent_scale() {
        for (width, height) in [
            (800.0, 560.0),
            (960.0, 640.0),
            (980.0, 560.0),
            (1_280.0, 720.0),
            (1_600.0, 900.0),
        ] {
            for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
                for mode in [EditorWorkspaceMode::Standard, EditorWorkspaceMode::Expert] {
                    let state = State {
                        workspace_mode: mode,
                        document_title: "A long screenshot filename ".repeat(20),
                        ..State::default()
                    };
                    let mut runtime = runtime_at(state, true, (width, height), scale);
                    settle(&mut runtime);
                    let frame = element(&runtime, "capture-canvas-frame");
                    assert!(
                        frame.rect[2] > 0.0 && frame.rect[3] > 0.0,
                        "{mode:?} {width}x{height}@{scale}"
                    );
                    assert!(frame.rect[0] >= 0.0 && frame.rect[1] >= 0.0);
                    if width >= 980.0 {
                        let [x, y, w, h] = element(&runtime, "annotation-inspector").rect;
                        assert_eq!(x + w, width);
                        assert_eq!(y + h, height - STATUS_BAR_HEIGHT);
                        assert_eq!(x - (frame.rect[0] + frame.rect[2]), PANEL_GAP);
                    } else {
                        assert!(runtime.find("annotation-inspector").is_none());
                        assert!(runtime.find("inspector-drawer").is_none());
                    }
                    let toolbar = if mode == EditorWorkspaceMode::Standard {
                        element(&runtime, "editor-toolbar")
                    } else {
                        element(&runtime, "expert-global-bar")
                    };
                    assert!(runtime.find("title-bar").is_none());
                    assert_eq!(element(&runtime, "status-bar").rect[3], STATUS_BAR_HEIGHT);
                    assert_eq!(
                        toolbar.rect[3],
                        if mode == EditorWorkspaceMode::Standard {
                            STANDARD_BAR_HEIGHT
                        } else {
                            EXPERT_BAR_HEIGHT
                        }
                    );
                    assert!(toolbar.rect[0] + toolbar.rect[2] <= width + 0.5);
                    assert!(toolbar.rect[1] + toolbar.rect[3] <= height + 0.5);
                    assert_eq!(frame.rect[1], toolbar.rect[3] + PANEL_GAP);
                    assert_eq!(
                        frame.rect[1] + frame.rect[3],
                        height - STATUS_BAR_HEIGHT - PANEL_GAP
                    );
                    if mode == EditorWorkspaceMode::Expert {
                        let [x, y, w, h] = element(&runtime, "expert-tool-rail").rect;
                        assert_eq!([x, y, w], [0.0, toolbar.rect[3], EXPERT_RAIL_WIDTH]);
                        assert_eq!(y + h, height - STATUS_BAR_HEIGHT);
                        assert_eq!(frame.rect[0] - w, PANEL_GAP);
                    }
                    let controls: &[&str] = if mode == EditorWorkspaceMode::Standard {
                        &[
                            "new-capture-editor",
                            "new-recording-editor",
                            "tool-select",
                            "tool-pan",
                            "tool-pen",
                            "tool-eraser",
                            "tool-highlighter",
                            "tool-arrow",
                            "shapes-split-primary",
                            "shapes-split-menu",
                            "tool-text",
                            "effects-split-primary",
                            "effects-split-menu",
                            "tool-step",
                            "tool-crop",
                            "undo",
                            "redo",
                            "copy",
                            "save",
                            "more-tools",
                            "toggle-inspector",
                            "app-settings",
                        ]
                    } else {
                        &[
                            "expert-new-capture",
                            "new-recording-editor",
                            "expert-undo",
                            "expert-redo",
                            "expert-copy",
                            "expert-save",
                            "expert-export",
                            "expert-toggle-inspector",
                            "app-settings",
                        ]
                    };
                    for &key in controls {
                        let control = element(&runtime, key);
                        assert!(
                            control.rect[0] >= toolbar.rect[0]
                                && control.rect[0] + control.rect[2]
                                    <= toolbar.rect[0] + toolbar.rect[2] + 0.5
                                && control.visible[2] >= control.rect[2] - 0.5,
                            "{mode:?} {key} clipped at {width}x{height}@{scale}"
                        );
                    }
                    if width < 980.0 {
                        let before = element(&runtime, "capture-canvas").rect;
                        let toggle = if mode == EditorWorkspaceMode::Standard {
                            "toggle-inspector"
                        } else {
                            "expert-toggle-inspector"
                        };
                        click(&mut runtime, toggle);
                        let [x, y, w, h] = element(&runtime, "annotation-inspector").rect;
                        assert_eq!(x + w, width);
                        assert_eq!(y, toolbar.rect[3]);
                        assert_eq!(y + h, height - STATUS_BAR_HEIGHT);
                        assert_eq!(element(&runtime, "capture-canvas").rect, before);
                    }
                }
            }
        }
    }

    #[test]
    fn responsive_shell_uses_exact_width_and_height_boundaries() {
        for (width, uses_drawer, dock_width, splitter) in [
            (979.0, true, 272.0, false),
            (980.0, false, 248.0, false),
            (1_279.0, false, 248.0, false),
            (1_280.0, false, 272.0, true),
        ] {
            let mut runtime = runtime_at(State::default(), true, (width, 720.0), 1.0);
            assert!(runtime.find("inspector-drawer").is_none(), "{width}");
            if uses_drawer {
                assert!(runtime.find("annotation-inspector").is_none(), "{width}");
                let before = element(&runtime, "capture-canvas").rect;
                click(&mut runtime, "toggle-inspector");
                assert_eq!(
                    element(&runtime, "annotation-inspector").rect[2],
                    dock_width,
                    "{width}"
                );
                assert_eq!(element(&runtime, "capture-canvas").rect, before);
            } else {
                assert_eq!(
                    element(&runtime, "annotation-inspector").rect[2],
                    dock_width,
                    "{width}"
                );
            }
            assert_eq!(
                runtime.find("inspector-splitter").is_some(),
                splitter,
                "{width}"
            );
            assert!(element(&runtime, "capture-canvas").rect[2] > 0.0);
        }

        for height in [559.0, 560.0, 719.0, 720.0] {
            let runtime = runtime_at(State::default(), true, (1_280.0, height), 1.0);
            assert_eq!(
                element(&runtime, "capture-canvas-frame").rect[1],
                STANDARD_BAR_HEIGHT + PANEL_GAP,
                "{height}"
            );
            assert!(element(&runtime, "capture-canvas").rect[3] > 0.0);
        }
    }

    #[test]
    fn expert_rail_keeps_all_tools_in_two_columns_when_resized() {
        let mut state = live_document_state();
        state.set_workspace_mode(EditorWorkspaceMode::Expert);
        let mut runtime = runtime_at(state, true, (1_600.0, 900.0), 1.0);
        let tools = [
            ("rail-select", EditorTool::Select),
            ("rail-pan", EditorTool::Pan),
            ("rail-pen", EditorTool::Pen),
            ("rail-highlighter", EditorTool::Highlighter),
            ("rail-arrow", EditorTool::Arrow),
            ("rail-line", EditorTool::Line),
            ("rail-rectangle", EditorTool::Rectangle),
            ("rail-rounded-rectangle", EditorTool::RoundedRectangle),
            ("rail-ellipse", EditorTool::Ellipse),
            ("rail-text", EditorTool::Text),
            ("rail-blur", EditorTool::Blur),
            ("rail-pixelate", EditorTool::Pixelate),
            ("rail-redact", EditorTool::Redact),
            ("rail-step", EditorTool::Step),
            ("rail-crop", EditorTool::Crop),
            ("rail-eraser", EditorTool::Eraser),
        ];
        for size in [(1_600.0, 900.0), (800.0, 560.0)] {
            runtime.set_viewport(size, 1.0);
            settle(&mut runtime);
            let rail = element(&runtime, "expert-tool-rail").rect;
            let left = element(&runtime, "rail-select").rect;
            let right = element(&runtime, "rail-pan").rect;
            assert!(left[0] > rail[0] && right[0] > left[0]);
            assert_eq!(left[0] - rail[0], rail[0] + rail[2] - right[0] - right[2]);
            for (key, tool) in tools {
                let control = element(&runtime, key);
                assert!(control.rect[0] == left[0] || control.rect[0] == right[0]);
                assert_eq!(control.visible, control.rect, "{key} at {size:?}");
                assert!(control.rect[1] + control.rect[3] <= rail[1] + rail[3]);
                click(&mut runtime, key);
                assert_eq!(runtime.state.active_editor_tool(), tool);
                assert_checked(&runtime, key, Some("True"));
            }
            let sampler = element(&runtime, "rail-eyedropper");
            assert_eq!(sampler.rect[0], right[0]);
            assert_eq!(sampler.visible, sampler.rect);
        }
    }

    #[test]
    fn inspector_drawer_is_out_of_flow_and_preserves_document_state() {
        let mut state = live_document_state();
        state.set_inspector_collapsed(false);
        let document = state.document_runtime().expect("runtime exists");
        let id = document.id();
        let generation = document.generation();
        let revision = document.editor().revision();
        let history = document.editor().stats();
        let background = document.background().clone();
        let dirty = document.is_dirty();
        let tool = document.view().active_tool();
        let tab = document.view().inspector().active_tab();
        let standard_width = document
            .view()
            .inspector()
            .width(EditorWorkspaceMode::Standard);
        let expert_width = document
            .view()
            .inspector()
            .width(EditorWorkspaceMode::Expert);
        let zoom = document.view().canvas().zoom();
        let center = document.view().canvas().center_document_point();
        let selected = document.view().selected_nodes().clone();
        let mut runtime = runtime_at(state, true, (960.0, 640.0), 1.0);
        settle(&mut runtime);
        let canvas = element(&runtime, "capture-canvas").rect;
        assert!(runtime.find("inspector-drawer").is_none());
        click(&mut runtime, "toggle-inspector");
        settle(&mut runtime);
        assert_eq!(element(&runtime, "inspector-drawer").role, "dialog");
        assert_eq!(
            runtime
                .state
                .inspector_drawer
                .as_ref()
                .map(|drawer| drawer.invoker_key.as_str()),
            Some("toggle-inspector")
        );
        assert_eq!(element(&runtime, "annotation-inspector").rect[2], 333.0);
        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);

        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        settle(&mut runtime);
        assert!(runtime.find("inspector-drawer").is_none());
        assert!(element(&runtime, "toggle-inspector").focused);
        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
        click(&mut runtime, "toggle-inspector");
        settle(&mut runtime);
        assert!(runtime.find("inspector-drawer").is_some());
        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);

        let document = runtime.state.document_runtime().expect("runtime exists");
        assert_eq!(document.id(), id);
        assert_eq!(document.generation(), generation);
        assert_eq!(document.editor().revision(), revision);
        assert_eq!(document.editor().stats(), history);
        assert!(document.background().shares_allocation_with(&background));
        assert_eq!(document.is_dirty(), dirty);
        assert_eq!(document.view().active_tool(), tool);
        assert_eq!(document.view().inspector().active_tab(), tab);
        assert_eq!(
            document
                .view()
                .inspector()
                .width(EditorWorkspaceMode::Standard),
            standard_width
        );
        assert_eq!(
            document
                .view()
                .inspector()
                .width(EditorWorkspaceMode::Expert),
            expert_width
        );
        assert_eq!(document.view().canvas().zoom(), zoom);
        assert_eq!(document.view().canvas().center_document_point(), center);
        assert_eq!(document.view().selected_nodes(), &selected);
    }

    #[test]
    fn splitter_pointer_keyboard_and_accessibility_preserve_per_mode_widths() {
        let mut state = live_document_state();
        state.set_inspector_collapsed(false);
        let mut runtime = runtime_at(state, true, (1_600.0, 900.0), 1.0);
        settle(&mut runtime);
        assert_eq!(element(&runtime, "inspector-splitter").rect[2], PANEL_GAP);
        assert_eq!(
            element(&runtime, "inspector-splitter").fill,
            Color::TRANSPARENT
        );
        assert!(runtime.find("inspector-splitter-line").is_none());
        assert!(element(&runtime, "inspector-splitter").focusable);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("\"role\":\"splitter\""));
        assert!(tree.contains("\"orientation\":\"vertical\""));
        assert!(tree.contains("\"range\":[333.0,248.0,360.0,8.0]"));

        let (x, y) = runtime.find("inspector-splitter").expect("splitter exists");
        runtime.pointer_down(x, y);
        runtime.pointer_move(x - 40.0, y);
        runtime.pointer_up(x - 40.0, y);
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 360.0);
        runtime.key(KeyEvent {
            key: Key::Home,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 248.0);
        runtime.key(KeyEvent {
            key: Key::End,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 360.0);
        runtime.key(KeyEvent {
            key: Key::Left,
            mods: rune::Mods {
                shift: true,
                ..rune::Mods::default()
            },
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 328.0);

        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 377.0);
        click(&mut runtime, "inspector-splitter");
        runtime.key(KeyEvent {
            key: Key::Home,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 264.0);
        runtime.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 272.0);
        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Standard));
        runtime.frame(0.0);
        assert_eq!(runtime.state.inspector_width(), 328.0);

        runtime.set_viewport((1_000.0, 720.0), 2.0);
        settle(&mut runtime);
        assert!(runtime.find("inspector-splitter").is_none());
        assert!(runtime.find("inspector-divider-line").is_none());
    }

    #[test]
    fn canvas_focus_restores_the_exact_inspector_shell_state() {
        let mut state = live_document_state();
        state.set_inspector_collapsed(false);
        let mut runtime = runtime_at(state, true, (960.0, 640.0), 1.0);
        settle(&mut runtime);
        let before_canvas = element(&runtime, "capture-canvas").rect;
        click(&mut runtime, "toggle-inspector");
        assert!(runtime.find("inspector-drawer").is_some());
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.find("inspector-drawer").is_some());
        assert!(!runtime.state.canvas_focus_enabled());
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert!(runtime.find("inspector-drawer").is_none());
        assert!(element(&runtime, "toggle-inspector").focused);
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.state.canvas_focus_enabled());
        assert!(runtime.find("inspector-drawer").is_none());
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(!runtime.state.canvas_focus_enabled());
        assert!(!runtime.state.inspector_is_collapsed());
        assert!(runtime.find("inspector-drawer").is_none());
        assert_eq!(element(&runtime, "capture-canvas").rect, before_canvas);
        settle(&mut runtime);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn inspector_sections_are_independent_accessible_and_view_only() {
        let mut state = live_document_state();
        state.set_inspector_collapsed(false);
        state.select_inspector_tab(InspectorTab::Style);
        let document = state.document_runtime().expect("runtime exists");
        let token = document.operation_token();
        let history = document.editor().stats();
        let revision = document.editor().revision();
        let dirty = document.is_dirty();
        let before_snapshot = document.render_snapshot();
        let background = document.background().clone();
        let mut runtime = runtime_at(state, true, (1_280.0, 720.0), 1.0);
        settle(&mut runtime);
        let standard_canvas = element(&runtime, "capture-canvas").rect;
        let standard_inspector = element(&runtime, "annotation-inspector").rect;

        let appearance = element(&runtime, "appearance-section-header");
        assert_eq!(appearance.role, "button");
        assert_eq!(appearance.expanded, Some(true));
        assert!(appearance.focusable);
        assert_eq!(
            appearance.help.as_deref(),
            Some("Collapse Appearance inspector section")
        );
        assert!(runtime.find("appearance-section-summary").is_some());
        assert!(runtime.find("appearance-section-body").is_some());
        click(&mut runtime, "appearance-section-header");
        assert_eq!(
            element(&runtime, "appearance-section-header").expanded,
            Some(false)
        );
        assert!(runtime.find("appearance-section-body").is_none());
        assert!(runtime.find("appearance-section-summary").is_some());
        assert!(element(&runtime, "appearance-section-header").focused);
        assert_eq!(element(&runtime, "capture-canvas").rect, standard_canvas);
        assert_eq!(
            element(&runtime, "annotation-inspector").rect,
            standard_inspector
        );
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "appearance-section-header").expanded,
            Some(true)
        );
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "appearance-section-header").expanded,
            Some(false)
        );

        runtime.update(|_, tx| tx.focus("transform-section-header", true));
        runtime.frame(0.0);
        assert!(runtime.find("transform-section-body").is_none());
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "transform-section-header").expanded,
            Some(true)
        );
        assert!(runtime.find("transform-section-body").is_some());
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "transform-section-header").expanded,
            Some(false)
        );
        assert!(runtime.find("transform-section-body").is_none());

        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut runtime);
        let expert_canvas = element(&runtime, "capture-canvas").rect;
        let expert_inspector = element(&runtime, "annotation-inspector").rect;
        click(&mut runtime, "snap-section-header");
        assert_eq!(
            element(&runtime, "snap-section-header").expanded,
            Some(false)
        );
        assert!(runtime.find("snap-section-body").is_none());
        assert_eq!(element(&runtime, "capture-canvas").rect, expert_canvas);
        assert_eq!(
            element(&runtime, "annotation-inspector").rect,
            expert_inspector
        );
        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Standard));
        settle(&mut runtime);
        assert!(runtime.find("snap-section-header").is_none());
        assert!(
            runtime
                .state
                .document_runtime()
                .expect("runtime exists")
                .view()
                .inspector()
                .is_section_collapsed(DocumentInspectorSection::Snap)
        );
        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut runtime);
        assert_eq!(
            element(&runtime, "snap-section-header").expanded,
            Some(false)
        );

        click(&mut runtime, "tab-layers");
        runtime.update(|_, tx| tx.focus("layers-section-header", true));
        runtime.frame(0.0);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "layers-section-header").expanded,
            Some(false)
        );
        runtime.update(|_, tx| tx.focus("arrange-section-header", true));
        runtime.frame(0.0);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "arrange-section-header").expanded,
            Some(false)
        );
        assert!(runtime.find("layers-section-summary").is_some());
        assert!(runtime.find("arrange-section-summary").is_some());

        click(&mut runtime, "tab-history");
        runtime.update(|_, tx| tx.focus("history-section-header", true));
        runtime.frame(0.0);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert_eq!(
            element(&runtime, "history-section-header").expanded,
            Some(false)
        );
        assert!(runtime.find("history-section-summary").is_some());

        let document = runtime.state.document_runtime().expect("runtime exists");
        for section in [
            DocumentInspectorSection::Appearance,
            DocumentInspectorSection::Transform,
            DocumentInspectorSection::Snap,
            DocumentInspectorSection::Layers,
            DocumentInspectorSection::Arrange,
            DocumentInspectorSection::History,
        ] {
            assert!(document.view().inspector().is_section_collapsed(section));
        }
        let after_snapshot = document.render_snapshot();
        assert_eq!(document.operation_token(), token);
        assert_eq!(document.editor().stats(), history);
        assert_eq!(document.editor().revision(), revision);
        assert_eq!(document.is_dirty(), dirty);
        assert!(document.background().shares_allocation_with(&background));
        assert_eq!(before_snapshot.token(), after_snapshot.token());
        assert_eq!(before_snapshot.document(), after_snapshot.document());
        assert!(
            before_snapshot
                .background()
                .shares_allocation_with(after_snapshot.background())
        );
        settle(&mut runtime);
    }

    #[test]
    fn inspector_section_state_is_shared_by_drawer_and_dock_but_isolated_by_document() {
        let mut first = live_document_state();
        first.set_inspector_collapsed(false);
        first.select_inspector_tab(InspectorTab::Style);
        let mut drawer = runtime_at(first, true, (960.0, 640.0), 1.0);
        settle(&mut drawer);
        let canvas = element(&drawer, "capture-canvas").rect;
        drawer.key(KeyEvent::from(Key::Function(4)));
        drawer.frame(0.0);
        assert!(drawer.find("inspector-drawer").is_some());
        drawer.update(|_, tx| tx.focus("appearance-section-header", true));
        drawer.frame(0.0);
        drawer.key(KeyEvent::from(Key::Enter));
        drawer.frame(0.0);
        assert_eq!(
            element(&drawer, "appearance-section-header").expanded,
            Some(false)
        );
        assert_eq!(element(&drawer, "capture-canvas").rect, canvas);
        drawer.key(KeyEvent::from(Key::Escape));
        drawer.frame(0.0);
        drawer.set_viewport((1_280.0, 720.0), 1.0);
        settle(&mut drawer);
        assert!(drawer.find("annotation-inspector").is_some());
        assert_eq!(
            element(&drawer, "appearance-section-header").expanded,
            Some(false)
        );
        assert!(drawer.find("appearance-section-body").is_none());

        click(&mut drawer, "tab-layers");
        drawer.update(|_, tx| tx.focus("layers-section-header", true));
        drawer.frame(0.0);
        drawer.key(KeyEvent::from(Key::Enter));
        drawer.frame(0.0);
        assert_eq!(
            element(&drawer, "layers-section-header").expanded,
            Some(false)
        );
        drawer.set_viewport((960.0, 640.0), 1.0);
        settle(&mut drawer);
        drawer.key(KeyEvent::from(Key::Function(4)));
        drawer.frame(0.0);
        assert_eq!(
            element(&drawer, "layers-section-header").expanded,
            Some(false)
        );
        assert!(drawer.find("layers-section-body").is_none());

        let mut second = live_document_state();
        second.set_inspector_collapsed(false);
        second.select_inspector_tab(InspectorTab::Style);
        let mut independent = runtime_at(second, true, (1_280.0, 720.0), 1.0);
        settle(&mut independent);
        assert_eq!(
            element(&independent, "appearance-section-header").expanded,
            Some(true)
        );
        click(&mut independent, "tab-layers");
        assert_eq!(
            element(&independent, "layers-section-header").expanded,
            Some(true)
        );
        settle(&mut drawer);
        settle(&mut independent);
    }

    #[test]
    fn inspector_drawer_is_modal_contextual_and_closes_safely() {
        let mut state = live_document_state();
        let selected = *state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .selected_nodes()
            .iter()
            .next()
            .expect("fixture selects one node");
        state
            .document_runtime
            .as_mut()
            .expect("runtime exists")
            .view_mut()
            .set_selected_nodes([]);
        state.activate_tool(EditorTool::Select);
        state.set_fit();
        let mut runtime = runtime_at(state, true, (960.0, 640.0), 1.0);
        settle(&mut runtime);
        let canvas = element(&runtime, "capture-canvas").rect;

        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        assert_eq!(
            runtime.state.inspector_drawer,
            Some(InspectorDrawerState {
                invoker_key: "toggle-inspector".to_owned(),
            })
        );
        assert_eq!(element(&runtime, "inspector-drawer").role, "dialog");
        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
        click(&mut runtime, "inspector-drawer-scrim");
        assert!(runtime.state.inspector_drawer.is_none());
        assert!(element(&runtime, "toggle-inspector").focused);

        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        runtime.window_focus(false);
        runtime.frame(0.0);
        assert!(runtime.state.inspector_drawer.is_none());
        runtime.window_focus(true);
        runtime.frame(0.0);
        assert!(element(&runtime, "toggle-inspector").focused);

        let target = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .canvas()
            .document_to_viewport(DocumentPoint::new(270.0, 260.0).expect("point is finite"));
        runtime.pointer_down(ui_scalar(target.x()), ui_scalar(target.y()));
        runtime.pointer_up(ui_scalar(target.x()), ui_scalar(target.y()));
        runtime.frame(0.0);
        let selection = runtime
            .state
            .document_runtime()
            .expect("runtime exists")
            .view()
            .selected_nodes();
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(&selected));
        assert_eq!(
            runtime.state.inspector_drawer,
            Some(InspectorDrawerState {
                invoker_key: "capture-canvas".to_owned(),
            })
        );
        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert!(runtime.state.inspector_drawer.is_none());
        assert!(element(&runtime, "capture-canvas").focused);

        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        assert!(runtime.state.inspector_drawer.is_some());
        runtime.set_viewport((1_000.0, 640.0), 1.0);
        runtime.frame(0.0);
        runtime.frame(0.0);
        assert!(runtime.state.inspector_drawer.is_none());

        runtime.set_viewport((960.0, 640.0), 1.0);
        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        assert_eq!(
            runtime.state.inspector_drawer,
            Some(InspectorDrawerState {
                invoker_key: "expert-toggle-inspector".to_owned(),
            })
        );
        assert_eq!(
            element(&runtime, "expert-tool-rail").rect[2],
            EXPERT_RAIL_WIDTH
        );
        assert!(element(&runtime, "capture-canvas").rect[2] > 0.0);
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
    }

    #[test]
    fn drawer_invoker_removal_and_canvas_focus_choose_safe_focus_fallbacks() {
        let mut runtime = runtime_at(live_document_state(), true, (960.0, 640.0), 1.0);
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        assert_eq!(
            runtime
                .state
                .inspector_drawer
                .as_ref()
                .map(|drawer| drawer.invoker_key.as_str()),
            Some("toggle-inspector")
        );

        runtime.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut runtime);
        assert!(runtime.state.inspector_drawer.is_none());
        assert!(element(&runtime, "capture-canvas").focused);

        runtime.key(KeyEvent::from(Key::Function(4)));
        runtime.frame(0.0);
        assert_eq!(
            runtime
                .state
                .inspector_drawer
                .as_ref()
                .map(|drawer| drawer.invoker_key.as_str()),
            Some("expert-toggle-inspector")
        );
        let tab = KeyEvent::from(Key::Tab);
        runtime.update(|state, tx| {
            assert!(app_root_key(
                state,
                &tab,
                tx,
                ResponsiveLayout::new([960.0, 640.0]),
            ));
        });
        runtime.frame(0.0);
        assert!(runtime.state.canvas_focus_enabled());
        assert!(runtime.state.inspector_drawer.is_none());
        assert!(element(&runtime, "capture-canvas").focused);
        settle(&mut runtime);
    }

    #[test]
    fn app_spec_enforces_the_supported_minimum_client_size() {
        assert_eq!(app_spec().min_size, Some((800.0, 560.0)));
    }

    #[test]
    fn editor_overlay_menus_never_participate_in_workspace_measurement() {
        for (width, height) in [(1_600.0, 900.0), (1_000.0, 700.0), (960.0, 640.0)] {
            for mode in [EditorWorkspaceMode::Standard, EditorWorkspaceMode::Expert] {
                let mut runtime = runtime_at(
                    State {
                        workspace_mode: mode,
                        ..State::default()
                    },
                    true,
                    (width, height),
                    1.0,
                );
                let canvas = element(&runtime, "capture-canvas").rect;
                let inspector = runtime
                    .find("annotation-inspector")
                    .map(|_| element(&runtime, "annotation-inspector").rect);
                {
                    let invoker = if mode == EditorWorkspaceMode::Standard {
                        "more-tools"
                    } else {
                        "expert-export"
                    };
                    click(&mut runtime, invoker);
                    assert!(runtime.find("editor-menu").is_some());
                    assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
                    assert_eq!(
                        runtime.find("annotation-inspector").map(|_| element(
                            &runtime,
                            "annotation-inspector"
                        )
                        .rect),
                        inspector
                    );
                    runtime.key(KeyEvent {
                        key: Key::Escape,
                        mods: rune::Mods::default(),
                    });
                    runtime.frame(0.0);
                    assert!(runtime.find("editor-menu").is_none());
                    assert!(element(&runtime, invoker).focused);
                    assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
                    assert_eq!(
                        runtime.find("annotation-inspector").map(|_| element(
                            &runtime,
                            "annotation-inspector"
                        )
                        .rect),
                        inspector
                    );
                }
                if mode == EditorWorkspaceMode::Standard {
                    for invoker in ["shapes-split-menu", "effects-split-menu"] {
                        click(&mut runtime, invoker);
                        assert!(runtime.find("editor-menu").is_some());
                        assert_eq!(element(&runtime, "capture-canvas").rect, canvas);
                        assert_eq!(
                            runtime.find("annotation-inspector").map(|_| element(
                                &runtime,
                                "annotation-inspector"
                            )
                            .rect),
                            inspector
                        );
                        runtime.key(KeyEvent {
                            key: Key::Escape,
                            mods: rune::Mods::default(),
                        });
                        runtime.frame(0.0);
                        assert!(runtime.find("editor-menu").is_none());
                        assert!(element(&runtime, invoker).focused);
                    }
                }
                settle(&mut runtime);
            }
        }
    }

    #[test]
    fn choosing_a_group_tool_updates_the_split_button_and_its_next_action() {
        let mut rt = runtime_at(live_document_state(), true, (1280.0, 800.0), 1.0);
        for (group, item, tool) in [
            ("effects", "menu-blur", EditorTool::Blur),
            ("shapes", "menu-line", EditorTool::Line),
            ("effects", "menu-pixelate", EditorTool::Pixelate),
            (
                "shapes",
                "menu-rounded-rectangle",
                EditorTool::RoundedRectangle,
            ),
            ("effects", "menu-redact", EditorTool::Redact),
            ("shapes", "menu-rectangle", EditorTool::Rectangle),
            ("shapes", "menu-ellipse", EditorTool::Ellipse),
        ] {
            let primary = format!("{group}-split-primary");
            click(&mut rt, &format!("{group}-split-menu"));
            click(&mut rt, item);
            assert_eq!(rt.state.active_editor_tool(), tool);
            assert_eq!(element(&rt, &primary).label.as_deref(), Some(tool.label()));
            assert_checked(&rt, &primary, Some("True"));
            click(&mut rt, "tool-pen");
            assert_checked(&rt, &primary, Some("False"));
            assert_eq!(element(&rt, &primary).label.as_deref(), Some(tool.label()));
            click(&mut rt, &primary);
            assert_eq!(rt.state.active_editor_tool(), tool);
        }
        click(&mut rt, "effects-split-primary");
        assert_eq!(rt.state.active_editor_tool(), EditorTool::Redact);
    }

    #[test]
    fn toolbar_split_highlights_stay_inside_the_visible_border() {
        let mut runtime = runtime_at(State::default(), true, (1280.0, 800.0), 1.0);
        let inset = 1.0;
        for group in ["shapes-split", "effects-split"] {
            let primary = format!("{group}-primary");
            let menu = format!("{group}-menu");
            for selected in [false, true] {
                if selected {
                    click(&mut runtime, &primary);
                    settle(&mut runtime);
                }
                assert_checked(
                    &runtime,
                    &primary,
                    Some(if selected { "True" } else { "False" }),
                );
                let [x, y, w, h] = element(&runtime, group).rect;
                assert_eq!([w, h], [58.0, 33.0]);
                let [px, py, pw, ph] = element(&runtime, &primary).rect;
                let [mx, my, mw, mh] = element(&runtime, &menu).rect;
                assert_eq!([px, py, my], [x + inset, y + inset, y + inset]);
                assert_eq!(px + pw, mx);
                assert_eq!(mx + mw, x + w - inset);
                assert_eq!([py + ph, my + mh], [y + h - inset; 2]);
            }
        }
    }

    #[test]
    fn anchored_editor_menus_flip_clamp_and_scroll_inside_the_safe_area() {
        let mut below = runtime_at(State::default(), true, (1_600.0, 900.0), 1.0);
        click(&mut below, "shapes-split-menu");
        let anchor = element(&below, "shapes-split-menu").rect;
        let menu = element(&below, "editor-menu").rect;
        assert_eq!(element(&below, "editor-menu").radius, 12.0);
        assert_eq!(menu[0], anchor[0]);
        assert!(menu[1] >= anchor[1] + anchor[3] + 4.0);
        assert_eq!(element(&below, "menu-line").rect[3], 34.0);

        let mut horizontal = runtime_at(State::default(), true, (800.0, 560.0), 1.0);
        click(&mut horizontal, "more-tools");
        let anchor = element(&horizontal, "more-tools").rect;
        let menu = element(&horizontal, "editor-menu").rect;
        assert!(
            menu[0] < anchor[0],
            "start alignment should flip at the right edge"
        );
        assert!(menu[0] >= 8.0 && menu[0] + menu[2] <= 792.0);
        assert!(menu[1] >= 8.0 && menu[1] + menu[3] <= 552.0);

        let mut vertical = runtime_at(
            State {
                inspector_collapsed: true,
                ..State::default()
            },
            true,
            (1_600.0, 100.0),
            1.0,
        );
        click(&mut vertical, "shapes-split-menu");
        vertical.frame(0.0);
        vertical.frame(0.0);
        let anchor = element(&vertical, "shapes-split-menu").rect;
        let menu = element(&vertical, "editor-menu").rect;
        let scroll = element(&vertical, "editor-menu-scroll").rect;
        let rows = element(&vertical, "editor-menu-rows").rect;
        assert!(
            menu[1] >= 8.0 && menu[1] + menu[3] <= 92.0,
            "menu {menu:?}, anchor {anchor:?}"
        );
        assert!(menu[1] >= anchor[1] + anchor[3] + 3.5);
        assert!(
            scroll[3] < rows[3],
            "too-tall menu must use its scroll viewport"
        );
    }

    #[test]
    fn editor_overlay_dismissal_and_keyboard_paths_restore_focus() {
        let mut runtime = runtime_at(State::default(), true, (1_600.0, 900.0), 1.0);
        runtime.window_focus(true);

        click(&mut runtime, "shapes-split-menu");
        assert!(element(&runtime, "menu-line").focused);
        assert_eq!(
            element(&runtime, "menu-line").label.as_deref(),
            Some("Line")
        );
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.state.editor_overlay.is_none());
        assert!(element(&runtime, "shapes-split-menu").focused);

        click(&mut runtime, "effects-split-menu");
        assert_eq!(
            element(&runtime, "menu-blur").label.as_deref(),
            Some("Blur")
        );
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(element(&runtime, "effects-split-menu").focused);

        click(&mut runtime, "shapes-split-menu");
        click(&mut runtime, "editor-overlay-scrim");
        assert!(runtime.state.editor_overlay.is_none());
        assert!(element(&runtime, "shapes-split-menu").focused);

        click(&mut runtime, "shapes-split-menu");
        click(&mut runtime, "menu-line");
        assert_eq!(runtime.state.active_editor_tool(), EditorTool::Line);
        assert!(runtime.state.editor_overlay.is_none());
        assert!(element(&runtime, "shapes-split-menu").focused);

        click(&mut runtime, "shapes-split-menu");
        runtime.window_focus(false);
        runtime.frame(0.0);
        assert!(runtime.state.editor_overlay.is_none());
        runtime.window_focus(true);
        runtime.frame(0.0);
        assert!(element(&runtime, "shapes-split-menu").focused);

        click(&mut runtime, "shapes-split-menu");
        runtime.set_viewport((800.0, 560.0), 1.0);
        settle(&mut runtime);
        assert!(runtime.find("editor-menu").is_some());
        assert!(element(&runtime, "menu-line").focused);
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert!(element(&runtime, "shapes-split-menu").focused);

        click(&mut runtime, "shapes-split-menu");
        runtime.key(KeyEvent {
            key: Key::Down,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(element(&runtime, "menu-rectangle").focused);
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.active_editor_tool(), EditorTool::Rectangle);
        assert!(runtime.state.editor_overlay.is_none());
        assert!(element(&runtime, "shapes-split-menu").focused);
    }

    #[test]
    fn alt_down_opens_editor_menus_from_the_toolbar() {
        let alt_down = KeyEvent {
            key: Key::Down,
            mods: rune::Mods {
                alt: true,
                ..rune::Mods::default()
            },
        };
        let mut standard = runtime_at(live_document_state(), true, (1_600.0, 900.0), 1.0);
        settle(&mut standard);
        for invoker in [
            "shapes-split-primary",
            "shapes-split-menu",
            "effects-split-primary",
            "effects-split-menu",
            "more-tools",
        ] {
            standard.update(|_, tx| tx.focus(invoker, true));
            standard.frame(0.0);
            standard.key(alt_down.clone());
            standard.frame(0.0);
            assert!(standard.find("editor-menu").is_some(), "{invoker}");
            assert_eq!(
                standard
                    .state
                    .editor_overlay
                    .as_ref()
                    .map(|overlay| overlay.invoker_key.as_str()),
                Some(invoker)
            );
            standard.key(KeyEvent::from(Key::Escape));
            standard.frame(0.0);
            assert!(standard.find("editor-menu").is_none(), "{invoker}");
            assert!(element(&standard, invoker).focused, "{invoker}");
        }
        settle(&mut standard);

        let mut expert = runtime_at(live_document_state(), true, (960.0, 640.0), 2.0);
        expert.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut expert);
        {
            let invoker = "expert-export";
            expert.update(|_, tx| tx.focus(invoker, true));
            expert.frame(0.0);
            expert.key(alt_down.clone());
            expert.frame(0.0);
            assert!(expert.find("editor-menu").is_some(), "{invoker}");
            assert_eq!(
                expert
                    .state
                    .editor_overlay
                    .as_ref()
                    .map(|overlay| overlay.invoker_key.as_str()),
                Some(invoker)
            );
            expert.key(KeyEvent::from(Key::Escape));
            expert.frame(0.0);
            assert!(element(&expert, invoker).focused, "{invoker}");
        }
        settle(&mut expert);
    }

    #[test]
    fn expert_toolbar_exports_png_and_jpeg_through_the_existing_editor_action() {
        let state = State {
            workspace_mode: EditorWorkspaceMode::Expert,
            ..State::default()
        };
        let mut runtime = runtime_at(state, true, (800.0, 560.0), 1.0);
        assert!(runtime.find("more-tools").is_none());
        for (key, format) in [
            ("export-png", runeshot_app::ImageFormat::Png),
            ("export-jpeg", runeshot_app::ImageFormat::Jpeg),
        ] {
            click(&mut runtime, "expert-export");
            assert!(element(&runtime, "export-png").focused);
            click(&mut runtime, key);
            assert_eq!(
                runtime.state.take_editor_intent(),
                Some(EditorIntent::Export(format))
            );
            assert!(runtime.find("editor-menu").is_none());
            assert!(element(&runtime, "expert-export").focused);
        }
    }

    #[test]
    fn icon_only_controls_have_names_tooltips_and_visible_focus_contract() {
        let mut standard = runtime();
        let tree = standard.accessibility_json().to_string();
        for label in [
            "Select",
            "Pen",
            "Highlighter",
            "Arrow",
            "Copy image",
            "Save image",
            "Settings",
            "Fit canvas",
        ] {
            assert!(
                tree.contains(label),
                "missing accessible name/tooltip for {label}"
            );
        }
        assert_eq!(
            element(&standard, "tool-select").label.as_deref(),
            Some("Select")
        );
        assert!(element(&standard, "tool-select").focusable);
        assert_checked(&standard, "tool-select", Some("False"));
        assert_checked(&standard, "tool-pen", Some("True"));
        assert_checked(&standard, "toggle-inspector", Some("True"));
        assert_checked(&standard, "shapes-split-primary", Some("False"));
        assert_checked(&standard, "effects-split-primary", Some("False"));
        assert_checked(&standard, "fit-canvas", Some("False"));
        assert_eq!(element(&standard, "zoom-out").rect[2..], [32.0, 32.0]);
        assert_eq!(element(&standard, "zoom-in").rect[2..], [32.0, 32.0]);
        assert_eq!(element(&standard, "fit-canvas").rect[2..], [32.0, 32.0]);
        for key in [
            "new-capture-editor",
            "undo",
            "redo",
            "copy",
            "save",
            "app-settings",
            "confirm-selection",
            "cancel-selection",
            "reset-selection",
            "more-tools",
        ] {
            assert_checked(&standard, key, None);
        }

        click(&mut standard, "shapes-split-primary");
        assert_checked(&standard, "shapes-split-primary", Some("True"));
        assert_checked(&standard, "tool-select", Some("False"));
        assert_checked(&standard, "effects-split-primary", Some("False"));
        click(&mut standard, "effects-split-primary");
        assert_checked(&standard, "shapes-split-primary", Some("False"));
        assert_checked(&standard, "effects-split-primary", Some("True"));

        let mut expert = runtime();
        expert.update(|state, _| state.set_workspace_mode(EditorWorkspaceMode::Expert));
        settle(&mut expert);
        assert_checked(&expert, "rail-select", Some("False"));
        assert_checked(&expert, "rail-pen", Some("True"));
        assert_checked(&expert, "expert-toggle-inspector", Some("True"));
        assert_checked(&expert, "fit-canvas", Some("False"));
        assert_eq!(
            element(&expert, "expert-toggle-inspector").fill,
            Color::TRANSPARENT
        );
        for key in [
            "expert-new-capture",
            "expert-undo",
            "expert-redo",
            "expert-copy",
            "expert-save",
            "app-settings",
            "expert-export",
        ] {
            assert_checked(&expert, key, None);
        }

        let mut live = runtime_at(live_document_state(), true, (1_280.0, 720.0), 1.0);
        settle(&mut live);
        assert_checked(&live, "fit-canvas", Some("False"));
        assert_checked(&live, "zoom-out", None);
        assert_checked(&live, "zoom-in", None);
        click(&mut live, "fit-canvas");
        assert_checked(&live, "fit-canvas", Some("True"));
        live.pointer_leave();
        settle(&mut live);
        for key in ["toggle-inspector", "fit-canvas"] {
            let control = element(&live, key);
            assert_eq!(control.fill, Color::TRANSPARENT, "{key}");
            assert_eq!(control.border_color, Some(Color::TRANSPARENT), "{key}");
        }
    }

    #[test]
    fn component_stories_cover_every_required_control_state() {
        for story in [
            ComponentStoryState::Normal,
            ComponentStoryState::Hover,
            ComponentStoryState::Pressed,
            ComponentStoryState::Selected,
            ComponentStoryState::Disabled,
            ComponentStoryState::Focused,
            ComponentStoryState::Mixed,
        ] {
            let runtime = runtime_with(
                State {
                    component_story: Some(story),
                    ..State::default()
                },
                true,
            );
            for key in [
                "story-normal",
                "story-split",
                "story-field",
                "story-slider",
                "inspector-tabs",
                "story-section",
                "story-layer",
                "story-menu-row",
            ] {
                assert!(runtime.find(key).is_some(), "{story:?} missing {key}");
            }
        }
    }

    #[test]
    fn workspace_setting_returns_focus_to_the_same_toolbar_action_after_switching_modes() {
        let mut runtime = runtime();
        for (key, mode) in [
            ("settings-workspace-expert", EditorWorkspaceMode::Expert),
            ("settings-workspace-standard", EditorWorkspaceMode::Standard),
        ] {
            settle(&mut runtime);
            click(&mut runtime, "app-settings");
            settle(&mut runtime);
            click(&mut runtime, "settings-appearance");
            settle(&mut runtime);
            click(&mut runtime, key);
            assert_eq!(runtime.state.workspace_mode, mode);
            click(&mut runtime, "settings-back");
            assert!(element(&runtime, "app-settings").focused);
        }
    }

    #[test]
    fn dirty_capture_can_cancel_continue_or_wait_for_a_successful_save() {
        let mut runtime = runtime_with(live_document_state(), true);
        let id = runtime.state.document_id;
        settle(&mut runtime);
        click(&mut runtime, "new-capture-editor");
        assert!(runtime.find("save-capture-prompt").is_some());
        settle(&mut runtime);
        click(&mut runtime, "capture-cancel");
        assert!(
            runtime.state.capture_prompt.is_none(),
            "Cancel should dismiss the prompt"
        );
        assert_eq!(runtime.state.capture_requests, 0);
        settle(&mut runtime);
        click(&mut runtime, "new-capture-editor");
        settle(&mut runtime);
        click(&mut runtime, "capture-continue");
        assert_eq!(runtime.state.capture_requests, 1);
        assert!(runtime.state.editor_is_dirty());
        settle(&mut runtime);
        click(&mut runtime, "new-capture-editor");
        settle(&mut runtime);
        click(&mut runtime, "capture-save");
        assert_eq!(runtime.state.take_editor_intent(), Some(EditorIntent::Save));
        assert_eq!(runtime.state.capture_requests, 1);
        let token = runtime.state.document_runtime().unwrap().operation_token();
        runtime.update(move |state, _| {
            state.complete_document_save(token, "Saved".to_owned());
        });
        assert_eq!(runtime.state.capture_requests, 2);
        assert_eq!(runtime.state.document_id, id);
        assert!(runtime.find("capture-canvas").is_some());
    }
}
