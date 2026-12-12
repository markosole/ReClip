//! Per-document editor, immutable background, view state, and generation ownership.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use runeshot_domain::{DipRect, DocumentId, DocumentRect, DocumentSize, GeometryError};
use runeshot_editor::{
    Background, CanvasTransform, CanvasTransformError, ColorProfile, Document, EditCommand,
    EditError, Editor, HistoryLimits, HistoryMerge, HistoryRevision, NodeId, Opacity, Rgba,
    StrokeStyle,
};
use runeshot_export::{PixelFormat, PixelSurface, Rgb8, SurfaceError, canvas_bounds};
use thiserror::Error;

use crate::{DEFAULT_DOCUMENT_HISTORY_BYTES, EditorWorkspaceMode};

const DEFAULT_HISTORY_COMMANDS: usize = 500;
pub const STANDARD_INSPECTOR_DEFAULT: f64 = 272.0;
pub const STANDARD_INSPECTOR_MIN: f64 = 248.0;
pub const STANDARD_INSPECTOR_MAX: f64 = 360.0;
pub const EXPERT_INSPECTOR_DEFAULT: f64 = 288.0;
pub const EXPERT_INSPECTOR_MIN: f64 = 264.0;
pub const EXPERT_INSPECTOR_MAX: f64 = 384.0;

/// The single immutable source-pixel owner for a document.
///
/// Clones share the allocation and exist only to hand read-only ownership across presentation or
/// export boundaries. Viewport changes, workspace changes, and history never clone pixel bytes.
#[derive(Clone, Debug)]
pub struct CanonicalBackground {
    surface: Arc<PixelSurface>,
}

impl CanonicalBackground {
    #[must_use]
    pub fn new(surface: PixelSurface) -> Self {
        Self {
            surface: Arc::new(surface),
        }
    }

    #[must_use]
    pub fn surface(&self) -> &PixelSurface {
        self.surface.as_ref()
    }

    #[must_use]
    pub fn shares_allocation_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.surface, &other.surface)
    }

    #[must_use]
    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.surface)
    }

    #[must_use]
    pub fn downgrade(&self) -> Weak<PixelSurface> {
        Arc::downgrade(&self.surface)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DocumentTool {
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

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DocumentInspectorTab {
    #[default]
    Style,
    Layers,
    History,
}

/// Independently collapsible inspector sections. This is document-local presentation state and
/// never participates in semantic editor history or rendered output.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DocumentInspectorSection {
    Appearance,
    Transform,
    Snap,
    Layers,
    Arrange,
    History,
}

/// View-only inspector state. It never participates in editor history.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectorViewState {
    active_tab: DocumentInspectorTab,
    collapsed: bool,
    collapsed_sections: BTreeSet<DocumentInspectorSection>,
    standard_width: f64,
    expert_width: f64,
}

impl Default for InspectorViewState {
    fn default() -> Self {
        Self {
            active_tab: DocumentInspectorTab::Style,
            collapsed: false,
            collapsed_sections: BTreeSet::from([DocumentInspectorSection::Transform]),
            standard_width: STANDARD_INSPECTOR_DEFAULT,
            expert_width: EXPERT_INSPECTOR_DEFAULT,
        }
    }
}

impl InspectorViewState {
    #[must_use]
    pub const fn active_tab(&self) -> DocumentInspectorTab {
        self.active_tab
    }

    pub fn set_active_tab(&mut self, tab: DocumentInspectorTab) {
        self.active_tab = tab;
    }

    #[must_use]
    pub const fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed;
    }

    #[must_use]
    pub fn is_section_collapsed(&self, section: DocumentInspectorSection) -> bool {
        self.collapsed_sections.contains(&section)
    }

    /// Sets one section without changing any sibling section. Returns whether state changed.
    pub fn set_section_collapsed(
        &mut self,
        section: DocumentInspectorSection,
        collapsed: bool,
    ) -> bool {
        if collapsed {
            self.collapsed_sections.insert(section)
        } else {
            self.collapsed_sections.remove(&section)
        }
    }

    /// Toggles one section and returns its new collapsed state.
    pub fn toggle_section(&mut self, section: DocumentInspectorSection) -> bool {
        let collapsed = !self.is_section_collapsed(section);
        self.set_section_collapsed(section, collapsed);
        collapsed
    }

    #[must_use]
    pub const fn width(&self, mode: EditorWorkspaceMode) -> f64 {
        match mode {
            EditorWorkspaceMode::Standard => self.standard_width,
            EditorWorkspaceMode::Expert => self.expert_width,
        }
    }

    pub fn set_width(
        &mut self,
        mode: EditorWorkspaceMode,
        width: f64,
    ) -> Result<f64, DocumentViewError> {
        if !width.is_finite() {
            return Err(DocumentViewError::NonFiniteInspectorWidth);
        }
        let clamped = match mode {
            EditorWorkspaceMode::Standard => {
                width.clamp(STANDARD_INSPECTOR_MIN, STANDARD_INSPECTOR_MAX)
            }
            EditorWorkspaceMode::Expert => width.clamp(EXPERT_INSPECTOR_MIN, EXPERT_INSPECTOR_MAX),
        };
        match mode {
            EditorWorkspaceMode::Standard => self.standard_width = clamped,
            EditorWorkspaceMode::Expert => self.expert_width = clamped,
        }
        Ok(clamped)
    }
}

/// Mutable presentation state for one document. None of it is serialized into bitmap output.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentViewState {
    pen: (StrokeStyle, Opacity),
    highlighter: (StrokeStyle, Opacity),
    canvas: CanvasTransform,
    selected_nodes: BTreeSet<NodeId>,
    selection_revision: u64,
    active_tool: DocumentTool,
    inspector: InspectorViewState,
    canvas_focus: bool,
}

impl DocumentViewState {
    #[must_use]
    pub fn new(canvas: CanvasTransform) -> Self {
        Self {
            pen: Self::initial_brush(false),
            highlighter: Self::initial_brush(true),
            canvas,
            selected_nodes: BTreeSet::new(),
            selection_revision: 0,
            active_tool: DocumentTool::default(),
            inspector: InspectorViewState::default(),
            canvas_focus: false,
        }
    }

    pub fn initial_brush(highlighter: bool) -> (StrokeStyle, Opacity) {
        let (rgb, width, opacity) = if highlighter {
            ([255, 232, 44], 16.0, 0.35)
        } else {
            ([79, 168, 255], 3.0, 1.0)
        };
        let [r, g, b] = rgb.map(|channel: u8| f32::from(channel) / 255.0);
        let color = Rgba::new(r, g, b, 1.0).expect("normalized color");
        (
            StrokeStyle::new(color, width).expect("positive width"),
            Opacity::new(opacity).expect("normalized opacity"),
        )
    }

    pub fn brush(&self, highlighter: bool) -> &(StrokeStyle, Opacity) {
        if highlighter {
            &self.highlighter
        } else {
            &self.pen
        }
    }

    pub fn set_brush(&mut self, highlighter: bool, value: (StrokeStyle, Opacity)) {
        if highlighter {
            self.highlighter = value;
        } else {
            self.pen = value;
        }
    }

    #[must_use]
    pub const fn canvas(&self) -> &CanvasTransform {
        &self.canvas
    }

    pub const fn canvas_mut(&mut self) -> &mut CanvasTransform {
        &mut self.canvas
    }

    #[must_use]
    pub fn selected_nodes(&self) -> &BTreeSet<NodeId> {
        &self.selected_nodes
    }

    pub fn set_selected_nodes(&mut self, selected_nodes: impl IntoIterator<Item = NodeId>) {
        let selected = selected_nodes.into_iter().collect();
        if self.selected_nodes != selected {
            self.selected_nodes = selected;
            self.selection_revision += 1;
        }
    }

    pub const fn selection_revision(&self) -> u64 {
        self.selection_revision
    }

    #[must_use]
    pub const fn active_tool(&self) -> DocumentTool {
        self.active_tool
    }

    pub fn set_active_tool(&mut self, active_tool: DocumentTool) {
        self.active_tool = active_tool;
    }

    #[must_use]
    pub const fn inspector(&self) -> &InspectorViewState {
        &self.inspector
    }

    pub const fn inspector_mut(&mut self) -> &mut InspectorViewState {
        &mut self.inspector
    }

    #[must_use]
    pub const fn canvas_focus(&self) -> bool {
        self.canvas_focus
    }

    pub fn set_canvas_focus(&mut self, canvas_focus: bool) {
        self.canvas_focus = canvas_focus;
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DocumentGeneration(u64);

impl DocumentGeneration {
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    fn next(self) -> Self {
        Self(
            self.0
                .checked_add(1)
                .expect("a document generation cannot exhaust u64 in one process"),
        )
    }
}

/// Identity attached to document-scoped asynchronous work and results.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DocumentOperationToken {
    pub document_id: DocumentId,
    pub generation: DocumentGeneration,
}

/// Immutable semantic input for one generation-scoped render or output operation.
///
/// The captured pixels and immutable scene nodes are shared through copy-on-write handles.
/// Mutable presentation state such as selection, zoom, pan, active
/// tool, inspector state, and canvas focus is deliberately absent.
#[derive(Clone, Debug)]
pub struct DocumentRenderSnapshot {
    token: DocumentOperationToken,
    background: CanonicalBackground,
    document: Document,
    canvas_fill: Option<Rgb8>,
}

impl DocumentRenderSnapshot {
    #[must_use]
    pub const fn token(&self) -> DocumentOperationToken {
        self.token
    }

    #[must_use]
    pub const fn background(&self) -> &CanonicalBackground {
        &self.background
    }

    #[must_use]
    pub const fn document(&self) -> &Document {
        &self.document
    }

    pub const fn canvas_fill(&self) -> Option<Rgb8> {
        self.canvas_fill
    }

    pub fn with_canvas_fill(mut self, fill: Rgb8) -> Self {
        self.canvas_fill = Some(fill);
        self
    }
}

/// Small broker-facing mirror of one document runtime's semantic state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DocumentRuntimeSummary {
    token: DocumentOperationToken,
    dirty: bool,
    retained_history_bytes: usize,
}

impl DocumentRuntimeSummary {
    #[must_use]
    pub const fn new(
        token: DocumentOperationToken,
        dirty: bool,
        retained_history_bytes: usize,
    ) -> Self {
        Self {
            token,
            dirty,
            retained_history_bytes,
        }
    }

    #[must_use]
    pub const fn token(self) -> DocumentOperationToken {
        self.token
    }

    #[must_use]
    pub const fn is_dirty(self) -> bool {
        self.dirty
    }

    #[must_use]
    pub const fn retained_history_bytes(self) -> usize {
        self.retained_history_bytes
    }
}

/// All platform-independent mutable ownership for one editor document.
#[derive(Debug)]
pub struct DocumentRuntime {
    id: DocumentId,
    background: CanonicalBackground,
    editor: Editor,
    view: DocumentViewState,
    canvas_bounds: DocumentRect,
    saved_revision: HistoryRevision,
    generation: DocumentGeneration,
}

impl DocumentRuntime {
    pub fn new(
        id: DocumentId,
        background: PixelSurface,
        viewport: DipRect,
        dpi_scale: f64,
    ) -> Result<Self, DocumentRuntimeError> {
        // Consume the capture. Matching RGBA input keeps its exact allocation; conversion drops
        // the source as soon as the one canonical RGBA allocation has been established.
        let background = background.into_format(PixelFormat::Rgba8)?;
        let document_size = DocumentSize::new(
            f64::from(background.width()),
            f64::from(background.height()),
        )?;
        let descriptor =
            Background::new(format!("capture:{id}"), document_size, ColorProfile::Srgb)?;
        let document = Document::new(descriptor, document_size)?;
        let limits = HistoryLimits::new(DEFAULT_HISTORY_COMMANDS, DEFAULT_DOCUMENT_HISTORY_BYTES)?;
        let canvas_bounds = document.crop();
        let editor = Editor::new(document, limits)?;
        let saved_revision = editor.revision();
        let canvas = CanvasTransform::new(viewport, document_size, dpi_scale)?;
        Ok(Self {
            id,
            background: CanonicalBackground::new(background),
            editor,
            view: DocumentViewState::new(canvas),
            canvas_bounds,
            saved_revision,
            generation: DocumentGeneration::default(),
        })
    }

    #[must_use]
    pub const fn id(&self) -> DocumentId {
        self.id
    }

    #[must_use]
    pub const fn background(&self) -> &CanonicalBackground {
        &self.background
    }

    #[must_use]
    pub const fn editor(&self) -> &Editor {
        &self.editor
    }

    #[must_use]
    pub const fn view(&self) -> &DocumentViewState {
        &self.view
    }

    pub const fn view_mut(&mut self) -> &mut DocumentViewState {
        &mut self.view
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.editor.revision() != self.saved_revision
    }

    #[must_use]
    pub const fn generation(&self) -> DocumentGeneration {
        self.generation
    }

    #[must_use]
    pub const fn operation_token(&self) -> DocumentOperationToken {
        DocumentOperationToken {
            document_id: self.id,
            generation: self.generation,
        }
    }

    /// The output bounds in source coordinates, including space added by annotations.
    #[must_use]
    pub const fn canvas_bounds(&self) -> DocumentRect {
        self.canvas_bounds
    }

    /// Captures the immutable background handle and semantic document at the current generation.
    /// Viewport and other presentation-only state are intentionally excluded.
    #[must_use]
    pub fn render_snapshot(&self) -> DocumentRenderSnapshot {
        DocumentRenderSnapshot {
            token: self.operation_token(),
            background: self.background.clone(),
            document: self.editor.document().clone(),
            canvas_fill: None,
        }
    }

    /// Returns the small state mirror consumed by the process-wide document registry.
    #[must_use]
    pub fn summary(&self) -> DocumentRuntimeSummary {
        DocumentRuntimeSummary::new(
            self.operation_token(),
            self.is_dirty(),
            self.editor.stats().retained_bytes,
        )
    }

    #[must_use]
    pub fn accepts(&self, token: DocumentOperationToken) -> bool {
        token.document_id == self.id && token.generation.0 == self.generation.0
    }

    pub fn execute(
        &mut self,
        command: EditCommand,
        merge: HistoryMerge,
    ) -> Result<DocumentGeneration, EditError> {
        self.editor.execute(command, merge)?;
        Ok(self.advance_generation())
    }

    pub fn undo(&mut self) -> Result<DocumentGeneration, EditError> {
        self.editor.undo()?;
        Ok(self.advance_generation())
    }

    pub fn redo(&mut self) -> Result<DocumentGeneration, EditError> {
        self.editor.redo()?;
        Ok(self.advance_generation())
    }

    /// Accepts a completed save only if it describes the runtime's current document generation.
    /// Stale or cross-document completions cannot clear newer edits.
    pub fn mark_saved(&mut self, token: DocumentOperationToken) -> bool {
        if !self.accepts(token) {
            return false;
        }
        self.saved_revision = self.editor.revision();
        true
    }

    fn advance_generation(&mut self) -> DocumentGeneration {
        let document = self.editor.document();
        let crop = document.crop();
        self.canvas_bounds = canvas_bounds(document).unwrap_or(crop);
        let source_size = document.canvas_size();
        let fit_bounds = if self.canvas_bounds == crop {
            DocumentRect::from_xywh(0.0, 0.0, source_size.width(), source_size.height())
                .expect("valid source bounds")
        } else {
            self.canvas_bounds
        };
        self.view.canvas.set_document_bounds(fit_bounds);
        self.view.canvas.set_quarter_turns(document.quarter_turns());
        let selected_count = self.view.selected_nodes.len();
        self.view
            .selected_nodes
            .retain(|id| self.editor.document().node(*id).is_some());
        if selected_count != self.view.selected_nodes.len() {
            self.view.selection_revision += 1;
        }
        self.generation = self.generation.next();
        self.generation
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DocumentViewError {
    #[error("inspector width must be finite")]
    NonFiniteInspectorWidth,
}

#[derive(Debug, Error)]
pub enum DocumentRuntimeError {
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error(transparent)]
    Document(#[from] runeshot_editor::DocumentError),
    #[error(transparent)]
    Edit(#[from] EditError),
    #[error(transparent)]
    Canvas(#[from] CanvasTransformError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use runeshot_export::Rgba8;

    const SECTIONS: [DocumentInspectorSection; 6] = [
        DocumentInspectorSection::Appearance,
        DocumentInspectorSection::Transform,
        DocumentInspectorSection::Snap,
        DocumentInspectorSection::Layers,
        DocumentInspectorSection::Arrange,
        DocumentInspectorSection::History,
    ];

    fn runtime() -> DocumentRuntime {
        DocumentRuntime::new(
            DocumentId::new(),
            PixelSurface::new(8, 6, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap(),
            DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
            1.0,
        )
        .unwrap()
    }

    #[test]
    fn inspector_sections_start_with_only_transform_collapsed() {
        let runtime = runtime();
        let inspector = runtime.view().inspector();
        for section in SECTIONS {
            assert_eq!(
                inspector.is_section_collapsed(section),
                section == DocumentInspectorSection::Transform,
            );
        }
    }

    #[test]
    fn inspector_section_set_is_idempotent_and_toggle_is_independent() {
        let mut runtime = runtime();
        let inspector = runtime.view_mut().inspector_mut();
        assert!(inspector.set_section_collapsed(DocumentInspectorSection::Appearance, true));
        assert!(!inspector.set_section_collapsed(DocumentInspectorSection::Appearance, true));
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Appearance));
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Transform));
        assert!(!inspector.toggle_section(DocumentInspectorSection::Appearance));
        assert!(!inspector.is_section_collapsed(DocumentInspectorSection::Appearance));
        assert!(!inspector.toggle_section(DocumentInspectorSection::Transform));
        assert!(!inspector.is_section_collapsed(DocumentInspectorSection::Transform));
        assert!(!inspector.set_section_collapsed(DocumentInspectorSection::Appearance, false));
    }

    #[test]
    fn section_state_is_shared_across_modes_and_hidden_snap_persists() {
        let mut runtime = runtime();
        let inspector = runtime.view_mut().inspector_mut();
        inspector.set_section_collapsed(DocumentInspectorSection::Appearance, true);
        inspector.set_section_collapsed(DocumentInspectorSection::Snap, true);
        inspector
            .set_width(EditorWorkspaceMode::Standard, 320.0)
            .unwrap();
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Appearance));
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Snap));
        assert_eq!(inspector.width(EditorWorkspaceMode::Standard), 320.0);

        inspector
            .set_width(EditorWorkspaceMode::Expert, 350.0)
            .unwrap();
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Appearance));
        assert!(inspector.is_section_collapsed(DocumentInspectorSection::Snap));
        assert_eq!(inspector.width(EditorWorkspaceMode::Expert), 350.0);
        assert_eq!(inspector.width(EditorWorkspaceMode::Standard), 320.0);
    }

    #[test]
    fn inspector_sections_are_isolated_per_document() {
        let mut first = runtime();
        let second = runtime();
        first
            .view_mut()
            .inspector_mut()
            .set_section_collapsed(DocumentInspectorSection::History, true);
        assert!(
            first
                .view()
                .inspector()
                .is_section_collapsed(DocumentInspectorSection::History)
        );
        assert!(
            !second
                .view()
                .inspector()
                .is_section_collapsed(DocumentInspectorSection::History)
        );
    }

    #[test]
    fn section_changes_are_excluded_from_pixels_snapshot_history_and_generation() {
        let mut runtime = runtime();
        let token = runtime.operation_token();
        let history = runtime.editor().stats();
        let allocation = runtime.background().surface().bytes().as_ptr();
        let before = runtime.render_snapshot();

        runtime
            .view_mut()
            .inspector_mut()
            .set_section_collapsed(DocumentInspectorSection::Arrange, true);
        runtime
            .view_mut()
            .inspector_mut()
            .toggle_section(DocumentInspectorSection::Layers);
        let after = runtime.render_snapshot();

        assert_eq!(runtime.operation_token(), token);
        assert_eq!(runtime.editor().stats(), history);
        assert!(!runtime.is_dirty());
        assert_eq!(runtime.background().surface().bytes().as_ptr(), allocation);
        assert_eq!(before.token(), after.token());
        assert_eq!(before.document(), after.document());
        assert!(
            before
                .background()
                .shares_allocation_with(after.background())
        );
    }
}
