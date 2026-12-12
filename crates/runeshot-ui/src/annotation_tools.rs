//! Document-space creation gestures for geometric annotations, crop and labels.
use super::*;
use crate::object_snap::GRID_SPACING;
use crate::style_inspector::ColorRole;
use crate::tokens::annotation_color as ink;
use runeshot_app::DocumentViewState;
use runeshot_editor::{
    ArrowHead, ArrowNode, BlurNode, CornerRadiusPlacement, EditCommand, EffectRegion, FillStyle,
    LineCap, LineNode, Node, NodeId, NodeKind, NodeLocation, Opacity, PixelateNode, Rgba,
    SecureRedactionNode, ShapeNode, StepBadgeNode, StrokePattern, StrokeStyle, TextAlign,
    TextLayout, TextNode,
};

const MAX_ARROW_HEAD_SIZE: f64 = 256.;

fn rgb(bytes: [u8; 3]) -> Rgba {
    let [r, g, b] = bytes.map(|v| f32::from(v) / 255.0);
    Rgba::new(r, g, b, 1.0).expect("byte components are normalized")
}

#[derive(Clone, Debug)]
struct Options {
    color: Rgba,
    fill: Option<Rgba>,
    width: f64,
    opacity: f32,
    radius: f64,
    corner_radius_placement: CornerRadiusPlacement,
    cap: LineCap,
    pattern: StrokePattern,
    start_head: ArrowHead,
    end_head: ArrowHead,
    head_size: f64,
    font_size: f64,
    font_family: String,
    line_height: f64,
    text_shift_resize_step: f64,
    bold: bool,
    italic: bool,
    align: TextAlign,
    text_color: Rgba,
    badge_number: u32,
}
impl Options {
    fn for_tool(tool: EditorTool) -> Self {
        Self {
            color: if tool == EditorTool::Redact {
                rgb([0, 0, 0])
            } else {
                DocumentViewState::initial_brush(false).0.color
            },
            fill: None,
            width: 3.,
            opacity: 1.,
            radius: match tool {
                EditorTool::Step => 16.,
                EditorTool::Pixelate => 12.,
                EditorTool::RoundedRectangle | EditorTool::Blur => 8.,
                _ => 0.,
            },
            corner_radius_placement: CornerRadiusPlacement::Both,
            cap: LineCap::Round,
            pattern: StrokePattern::Solid,
            start_head: ArrowHead::None,
            end_head: if tool == EditorTool::Arrow {
                ArrowHead::Triangle
            } else {
                ArrowHead::None
            },
            head_size: 12.,
            font_size: 20.,
            font_family: "Segoe UI".into(),
            line_height: 1.2,
            text_shift_resize_step: 1.0,
            bold: false,
            italic: false,
            align: TextAlign::Start,
            text_color: rgb([255, 255, 255]),
            badge_number: 1,
        }
    }
    fn stroke(&self) -> StrokeStyle {
        let mut stroke = StrokeStyle::new(self.color, self.width).expect("validated width");
        stroke.cap = self.cap;
        stroke.pattern = self.pattern;
        stroke
    }

    fn palette_alternate(&self, tool: EditorTool) -> Option<(ColorRole, Rgba)> {
        if tool == EditorTool::Step {
            Some((ColorRole::Number, self.text_color))
        } else {
            self.fill.map(|fill| (ColorRole::Fill, fill))
        }
    }

    fn set_stroke_width(&mut self, width: f64) {
        self.head_size = (self.head_size * width / self.width).clamp(1., MAX_ARROW_HEAD_SIZE);
        self.width = width;
    }
}

fn has_palette(tool: EditorTool) -> bool {
    !matches!(
        tool,
        EditorTool::Crop | EditorTool::Pixelate | EditorTool::Blur
    )
}

#[derive(Clone, Copy, Debug)]
enum CropDrag {
    Create,
    Move(DocumentRect),
    Resize { rect: DocumentRect, x: i8, y: i8 },
}

#[derive(Clone, Debug)]
struct Draft {
    tool: EditorTool,
    start: DocumentPoint,
    end: DocumentPoint,
    options: Options,
    number: u32,
    shift: bool,
    alt: bool,
    grid: bool,
    crop_drag: CropDrag,
}

fn point(x: f64, y: f64) -> DocumentPoint {
    DocumentPoint::new(x, y).expect("finite image coordinates")
}
fn clamp_point(p: DocumentPoint, rect: DocumentRect) -> DocumentPoint {
    point(
        p.x().clamp(rect.left(), rect.right()),
        p.y().clamp(rect.top(), rect.bottom()),
    )
}
fn bounds(a: DocumentPoint, b: DocumentPoint) -> Option<DocumentRect> {
    let w = (a.x() - b.x()).abs();
    let h = (a.y() - b.y()).abs();
    if w < 0.01 || h < 0.01 {
        return None;
    }
    DocumentRect::from_xywh(a.x().min(b.x()), a.y().min(b.y()), w, h).ok()
}
impl Draft {
    fn endpoints(&self) -> (DocumentPoint, DocumentPoint) {
        let (mut dx, mut dy) = (self.end.x() - self.start.x(), self.end.y() - self.start.y());
        if self.shift && matches!(self.tool, EditorTool::Line | EditorTool::Arrow) {
            let increment = std::f64::consts::FRAC_PI_4;
            let angle = (dy.atan2(dx) / increment).round() * increment;
            let len = dx.hypot(dy);
            let (sin, cos) = angle.sin_cos();
            if self.grid {
                let (x, y) = (cos.round(), sin.round());
                let step = (len / x.hypot(y) / GRID_SPACING).round() * GRID_SPACING;
                dx = step * x;
                dy = step * y;
            } else {
                dx = len * cos;
                dy = len * sin;
            }
        } else if self.shift
            && matches!(
                self.tool,
                EditorTool::Rectangle
                    | EditorTool::RoundedRectangle
                    | EditorTool::Ellipse
                    | EditorTool::Crop
            )
        {
            let length = dx.abs().max(dy.abs());
            dx = length.copysign(dx);
            dy = length.copysign(dy);
        }
        let start = if self.alt {
            point(self.start.x() - dx, self.start.y() - dy)
        } else {
            self.start
        };
        (start, point(self.start.x() + dx, self.start.y() + dy))
    }
    fn crop(&self, area: DocumentRect, aspect: Option<f64>) -> Option<DocumentRect> {
        let dx = self.end.x() - self.start.x();
        let dy = self.end.y() - self.start.y();
        let (a, b) = match self.crop_drag {
            CropDrag::Create => self.endpoints(),
            CropDrag::Move(r) => {
                let x = (r.left() + dx).clamp(area.left(), area.right() - r.size().width());
                let y = (r.top() + dy).clamp(area.top(), area.bottom() - r.size().height());
                return DocumentRect::from_xywh(
                    x.round(),
                    y.round(),
                    r.size().width(),
                    r.size().height(),
                )
                .ok();
            }
            CropDrag::Resize { rect: r, x, y } => {
                let anchor = point(
                    if x == 1 { r.left() } else { r.right() },
                    if y == 1 { r.top() } else { r.bottom() },
                );
                let end = point(
                    if x == 0 { r.left() } else { self.end.x() },
                    if y == 0 { r.top() } else { self.end.y() },
                );
                (anchor, end)
            }
        };
        let a = clamp_point(a, area);
        let mut b = clamp_point(b, area);
        if let Some(ratio) = aspect {
            let (dx, dy) = (b.x() - a.x(), b.y() - a.y());
            let h = dy.abs().min(dx.abs() / ratio);
            b = point(a.x() + (h * ratio).copysign(dx), a.y() + h.copysign(dy));
        }
        bounds(
            point(a.x().round(), a.y().round()),
            point(b.x().round(), b.y().round()),
        )
    }
    fn node(&self, area: DocumentRect) -> Option<Node> {
        let o = &self.options;
        let (a, b) = self.endpoints();
        let region = || bounds(a, b)?.intersection(area);
        let kind = match self.tool {
            EditorTool::Line | EditorTool::Arrow => {
                if (a.x() - b.x()).hypot(a.y() - b.y()) < 0.01 {
                    return None;
                }
                let line = LineNode {
                    start: a,
                    end: b,
                    style: o.stroke(),
                };
                if self.tool == EditorTool::Arrow
                    || o.start_head != ArrowHead::None
                    || o.end_head != ArrowHead::None
                {
                    NodeKind::Arrow(ArrowNode {
                        line,
                        start_head: o.start_head,
                        end_head: o.end_head,
                        head_size: o.head_size,
                    })
                } else {
                    NodeKind::Line(line)
                }
            }
            EditorTool::Rectangle | EditorTool::RoundedRectangle | EditorTool::Ellipse => {
                let bounds = bounds(a, b)?;
                let shape = ShapeNode {
                    bounds,
                    style: FillStyle {
                        corner_radius_placement: o.corner_radius_placement,
                        fill: o.fill,
                        stroke: Some(o.stroke()),
                        corner_radius: o
                            .radius
                            .min(bounds.size().width().min(bounds.size().height()) * 0.5),
                    },
                };
                if self.tool == EditorTool::Ellipse {
                    NodeKind::Ellipse(shape)
                } else {
                    NodeKind::Rectangle(shape)
                }
            }
            EditorTool::Step => {
                if !area.contains_point(self.end) {
                    return None;
                }
                NodeKind::StepBadge(StepBadgeNode {
                    center: self.end,
                    radius: o.radius,
                    number: self.number,
                    fill: o.color,
                    text_color: o.text_color,
                })
            }
            EditorTool::Blur => NodeKind::Blur(BlurNode {
                region: EffectRegion { bounds: region()? },
                radius: o.radius,
            }),
            EditorTool::Pixelate => NodeKind::Pixelate(PixelateNode {
                region: EffectRegion { bounds: region()? },
                block_size: o.radius,
            }),
            EditorTool::Redact => NodeKind::SecureRedaction(SecureRedactionNode {
                region: EffectRegion { bounds: region()? },
                fill: o.color,
            }),
            _ => return None,
        };
        let mut node = Node::new(NodeId::new(), kind);
        node.meta_mut().opacity = Opacity::new(if self.tool == EditorTool::Redact {
            1.
        } else {
            o.opacity
        })
        .ok()?;
        Some(node)
    }
}

pub(super) fn supports(tool: EditorTool) -> bool {
    matches!(
        tool,
        EditorTool::Line
            | EditorTool::Arrow
            | EditorTool::Rectangle
            | EditorTool::RoundedRectangle
            | EditorTool::Ellipse
            | EditorTool::Step
            | EditorTool::Text
            | EditorTool::Crop
            | EditorTool::Blur
            | EditorTool::Pixelate
            | EditorTool::Redact
    )
}

fn uses_stroke(tool: EditorTool) -> bool {
    matches!(
        tool,
        EditorTool::Line
            | EditorTool::Arrow
            | EditorTool::Rectangle
            | EditorTool::RoundedRectangle
            | EditorTool::Ellipse
    )
}

#[derive(Debug, Default)]
pub(super) struct AnnotationTools {
    owner: Option<DocumentId>,
    choices: Vec<(EditorTool, Options)>,
    draft: Option<Draft>,
    pending_crop: Option<DocumentRect>,
    crop_inputs: [Option<rune::TextEdit>; 4],
    pending_turns: Option<u8>,
    rotated_preview: Option<Pixels>,
    aspect: Option<f64>,
    number_sequence: number_sequence::NumberSequence,
    text_bounds: Option<DocumentRect>,
    editing_node: Option<NodeId>,
    text_auto: bool,
    text_options: Option<Options>,
    text_edit: rune::TextEdit,
    text_underlay: Option<TransformPreview>,
    text_resize: Option<TextResizeDrag>,
    worker: Option<effect_preview::Worker>,
    effect_snapshot: Option<std::sync::Arc<runeshot_app::DocumentRenderSnapshot>>,
    effect_tile: Option<(DocumentRect, Pixels)>,
    pending_previews: preview::PendingPreviews,
}

#[derive(Debug)]
struct TextResizeDrag {
    original: DocumentRect,
    displayed: DocumentRect,
    auto_width: bool,
}

impl AnnotationTools {
    fn options(&self, tool: EditorTool) -> Options {
        self.choices
            .iter()
            .find(|(key, _)| *key == tool)
            .map_or_else(|| Options::for_tool(tool), |(_, o)| o.clone())
    }
    fn options_mut(&mut self, tool: EditorTool) -> &mut Options {
        let i = self
            .choices
            .iter()
            .position(|(key, _)| *key == tool)
            .unwrap_or_else(|| {
                self.choices.push((tool, Options::for_tool(tool)));
                self.choices.len() - 1
            });
        &mut self.choices[i].1
    }
}

fn crop_target(p: DocumentPoint, r: Option<DocumentRect>, tolerance: f64) -> CropDrag {
    let Some(r) = r else { return CropDrag::Create };
    let axis = |v: f64, lo: f64, hi: f64| {
        if (v - lo).abs().min((v - hi).abs()) <= tolerance {
            if (v - lo).abs() < (v - hi).abs() {
                -1
            } else {
                1
            }
        } else {
            0
        }
    };
    if p.x() < r.left() - tolerance
        || p.x() > r.right() + tolerance
        || p.y() < r.top() - tolerance
        || p.y() > r.bottom() + tolerance
    {
        return CropDrag::Create;
    }
    let x = axis(p.x(), r.left(), r.right());
    let y = axis(p.y(), r.top(), r.bottom());
    if x != 0 || y != 0 {
        CropDrag::Resize { rect: r, x, y }
    } else {
        CropDrag::Move(r)
    }
}

impl State {
    fn snaps_annotation(&self, tool: EditorTool) -> bool {
        uses_stroke(tool) || (self.snap.grid && tool != EditorTool::Crop)
    }

    fn drawing_annotation_options(&self, tool: EditorTool) -> Options {
        let mut options = self.annotations.options(tool);
        if uses_stroke(tool) {
            options.set_stroke_width(self.drawing_width());
        }
        options
    }

    pub(crate) fn annotation_drawing_with_snap(&self) -> bool {
        self.annotations
            .draft
            .as_ref()
            .is_some_and(|d| !d.alt && self.snaps_annotation(d.tool))
    }
    fn prepare_annotations(&mut self) {
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        if self.annotations.owner != Some(runtime.id()) {
            self.annotations = AnnotationTools {
                owner: Some(runtime.id()),
                number_sequence: number_sequence::NumberSequence::from_document(
                    runtime.editor().document(),
                ),
                ..Default::default()
            };
        }
    }
    fn insert_annotation_node(&mut self, node: Node, label: &'static str) -> bool {
        let Some(runtime) = self.document_runtime() else {
            return false;
        };
        let location = NodeLocation {
            parent: None,
            index: runtime.editor().document().nodes().len(),
        };
        let before = runtime.editor().revision();
        let id = node.id();
        let paths = runeshot_export::annotation_paths(&node).ok().flatten();
        if !self.commit_annotation(EditCommand::Insert { location, node }, label) {
            return false;
        }
        let tool = self.active_editor_tool();
        let behavior = self.settings_preferences.editor.drawing_tool_behavior;
        self.resume_annotation_tool =
            (behavior == DrawingToolBehavior::Smart && supports(tool) && tool != EditorTool::Crop)
                .then_some(tool);
        let runtime = self.document_runtime.as_mut().expect("committed document");
        if behavior == DrawingToolBehavior::KeepDrawing {
            runtime.view_mut().set_selected_nodes([]);
        } else {
            runtime.view_mut().set_selected_nodes([id]);
            runtime.view_mut().set_active_tool(DocumentTool::Select);
        }
        if let Some(paths) = paths {
            let after = runtime.editor().revision();
            self.annotations.pending_previews.push(before, after, paths);
        }
        true
    }

    pub(super) fn clear_annotation_previews(&mut self) {
        self.annotations.pending_previews = preview::PendingPreviews::default();
    }
    pub(super) fn cancel_annotation_drag(&mut self) -> bool {
        let had = self.annotations.draft.take().is_some()
            | self.annotations.pending_crop.take().is_some()
            | self.annotations.text_bounds.take().is_some();
        self.restore_crop_orientation();
        self.annotations.text_options = None;
        self.annotations.text_underlay = None;
        self.annotations.text_resize = None;
        self.annotations.effect_snapshot = None;
        self.annotations.effect_tile = None;
        self.annotations.editing_node = None;
        if had {
            self.annotations.text_edit = rune::TextEdit::default();
        }
        had
    }
    fn apply_crop_box(&mut self) -> bool {
        let Some(after) = self.annotations.pending_crop.take() else {
            return false;
        };
        let Some(runtime) = self.document_runtime() else {
            return false;
        };
        let before = runtime.editor().document().crop();
        let original = runtime.editor().document().quarter_turns();
        let turns = self.annotations.pending_turns.unwrap_or(original);
        self.restore_crop_orientation();
        if turns != original {
            return self.commit_annotation(
                EditCommand::SetCropOrientation {
                    before: (before, original),
                    after: (after, turns),
                },
                "Crop and rotation applied",
            );
        }
        before != after
            && self.commit_annotation(EditCommand::SetCrop { before, after }, "Crop applied")
    }
    fn restore_crop_orientation(&mut self) {
        self.annotations.crop_inputs = Default::default();
        if self.annotations.pending_turns.take().is_some()
            && let Some(r) = self.document_runtime.as_mut()
        {
            let turns = r.editor().document().quarter_turns();
            r.view_mut().canvas_mut().set_quarter_turns(turns);
        }
        self.annotations.rotated_preview = None;
    }
    fn rotate_crop(&mut self, clockwise: bool) {
        self.prepare_annotations();
        let Some(runtime) = self.document_runtime.as_ref() else {
            return;
        };
        let crop = runtime.editor().document().crop();
        let original = runtime.editor().document().quarter_turns();
        let turns = (self.annotations.pending_turns.unwrap_or(original)
            + if clockwise { 1 } else { 3 })
            % 4;
        self.annotations.pending_crop.get_or_insert(crop);
        self.annotations.pending_turns = Some(turns);
        self.request_crop_preview(turns);
        if let Some(r) = self.document_runtime.as_mut() {
            r.view_mut().canvas_mut().set_quarter_turns(turns);
        }
    }
    pub(crate) fn crop_preview_pixels(&self) -> Option<&Pixels> {
        self.annotations.rotated_preview.as_ref()
    }
    pub(crate) fn begin_crop_view(&mut self) {
        self.prepare_annotations();
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let doc = runtime.editor().document();
        let area = DocumentRect::from_xywh(
            0.,
            0.,
            doc.canvas_size().width(),
            doc.canvas_size().height(),
        )
        .expect("valid canvas");
        let (crop, turns) = (doc.crop(), doc.quarter_turns());
        if crop != area {
            self.annotations.pending_crop = Some(crop);
            self.request_crop_preview(turns);
        }
    }
    pub(super) fn finish_text(&mut self) -> bool {
        let Some(bounds) = self.annotations.text_bounds.take() else {
            return false;
        };
        let Some(o) = self.annotations.text_options.take() else {
            return false;
        };
        let editing_node = self.annotations.editing_node.take();
        self.annotations.text_underlay = None;
        self.annotations.text_resize = None;
        let mut edit = std::mem::take(&mut self.annotations.text_edit);
        let text = std::mem::take(&mut edit.text);
        if text.trim().is_empty() {
            return false;
        }
        let style = o.text_style();
        let auto_width = self.annotations.text_auto;
        let Ok(metrics) = runeshot_export::text_box_metrics(
            &text,
            &style,
            (!auto_width).then_some(bounds.size()),
        ) else {
            self.set_error("Unable to lay out annotation text");
            return false;
        };
        let bounds = if auto_width {
            DocumentRect::from_xywh(
                bounds.left(),
                bounds.top(),
                metrics.width.ceil().max(1.0),
                metrics.height.ceil().max(1.0),
            )
            .expect("valid layout")
        } else {
            bounds
        };
        let text = TextNode {
            bounds,
            text,
            style,
            auto_width,
            layout: TextLayout::Fitted,
        };
        if let Some(id) = editing_node {
            let Some(before) = self
                .document_runtime()
                .and_then(|r| r.editor().document().node(id))
                .cloned()
            else {
                return false;
            };
            if matches!(before.kind(), NodeKind::Text(original)
                if original.text == text.text && original.style == text.style
                    && original.auto_width == auto_width
                    && (auto_width || original.bounds == text.bounds))
            {
                return false;
            }
            let mut after = before.clone();
            *after.kind_mut() = NodeKind::Text(text);
            return self
                .commit_annotation(EditCommand::Replace { id, before, after }, "Text edited");
        }
        let mut node = Node::new(NodeId::new(), NodeKind::Text(text));
        node.meta_mut().opacity = Opacity::new(o.opacity).expect("validated opacity");
        self.insert_annotation_node(node, "Text added")
    }
    pub(super) fn text_is_editing(&self) -> bool {
        self.annotations.text_bounds.is_some()
            && self
                .document_runtime()
                .is_some_and(|runtime| self.annotations.owner == Some(runtime.id()))
    }

    pub(super) fn text_shift_resize_step(&self) -> f64 {
        self.annotations
            .options(EditorTool::Text)
            .text_shift_resize_step
    }

    fn set_text_shift_resize_step(&mut self, step: f64) {
        self.prepare_annotations();
        self.annotations
            .options_mut(EditorTool::Text)
            .text_shift_resize_step = step.clamp(1.0, 10.0);
    }

    pub(super) fn text_underlay(&self) -> Option<&TransformPreview> {
        self.annotations
            .text_underlay
            .as_ref()
            .filter(|_| self.text_is_editing())
    }

    pub(super) fn edit_canvas_text(&mut self, point: DocumentPoint, tx: &mut Tx) -> bool {
        let Some(runtime) = self.document_runtime() else {
            return false;
        };
        let document = runtime.editor().document();
        let tolerance = NODE_HIT_TOLERANCE_DIPS / runtime.view().canvas().dip_scale();
        if !runtime.canvas_bounds().contains_point(point) {
            return false;
        }
        let Some(id) = document
            .eraser_hits_in(point, point, tolerance, runtime.canvas_bounds())
            .first()
            .copied()
        else {
            return false;
        };
        if !self.begin_text_edit(id) {
            return false;
        }
        let opened_with_text_tool = self.active_editor_tool() == EditorTool::Text;
        let behavior = self.settings_preferences.editor.drawing_tool_behavior;
        if opened_with_text_tool && behavior == DrawingToolBehavior::Smart {
            self.resume_annotation_tool = Some(EditorTool::Text);
        }
        let view = self
            .document_runtime
            .as_mut()
            .expect("editing an existing document")
            .view_mut();
        if opened_with_text_tool && behavior == DrawingToolBehavior::KeepDrawing {
            view.set_selected_nodes([]);
        } else {
            view.set_selected_nodes([id]);
            view.set_active_tool(DocumentTool::Select);
        }
        tx.focus("annotation-text-input", true);
        tx.instant();
        true
    }

    pub(super) fn annotation_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let handled = match event.key {
            Key::Enter if self.annotations.pending_crop.is_some() => {
                self.apply_crop_box();
                true
            }
            Key::Escape => self.cancel_annotation_drag(),
            _ => false,
        };
        if handled {
            tx.instant()
        }
        handled
    }
    pub(super) fn annotation_drag(&mut self, drag: &Drag, p: DocumentPoint, tx: &mut Tx) -> bool {
        let tool = self.active_editor_tool();
        if !supports(tool) {
            return false;
        }
        self.prepare_annotations();
        let Some(runtime) = self.document_runtime() else {
            return false;
        };
        let doc = runtime.editor().document();
        let can_expand = runeshot_export::canvas_can_expand(doc);
        let area = if tool == EditorTool::Crop {
            DocumentRect::from_xywh(
                0.,
                0.,
                doc.canvas_size().width(),
                doc.canvas_size().height(),
            )
            .expect("valid document dimensions")
        } else if matches!(
            tool,
            EditorTool::Blur | EditorTool::Pixelate | EditorTool::Redact
        ) {
            doc.crop()
        } else if can_expand {
            runtime.view().canvas().viewport_document_rect()
        } else {
            runtime.canvas_bounds()
        };
        let tolerance = NODE_HIT_TOLERANCE_DIPS / runtime.view().canvas().dip_scale();
        if drag.cancelled()
            || (tool == EditorTool::Step
                && drag.phase == Phase::Up
                && (!(0. ..drag.w).contains(&drag.x) || !(0. ..drag.h).contains(&drag.y)))
        {
            self.annotations.draft = None;
            tx.instant();
            return true;
        }
        let mods = tx.mods();
        let pointer = p;
        let started_inside = area.contains_point(pointer);
        let p = if self.snaps_annotation(tool) {
            self.snap_annotation_point(p, mods.alt)
        } else {
            p
        };
        match drag.phase {
            Phase::Down => {
                if !started_inside {
                    return true;
                }
                let p = clamp_point(p, area);
                self.annotations.effect_snapshot =
                    if matches!(tool, EditorTool::Blur | EditorTool::Pixelate) {
                        self.document_runtime()
                            .map(|r| std::sync::Arc::new(r.render_snapshot()))
                    } else {
                        None
                    };
                self.annotations.draft = Some(Draft {
                    tool,
                    start: p,
                    end: p,
                    shift: mods.shift,
                    alt: mods.alt,
                    grid: self.snap.grid && !mods.alt,
                    options: self.drawing_annotation_options(tool),
                    number: if tool == EditorTool::Step {
                        self.finish_badge_number_input();
                        self.next_badge_number()
                    } else {
                        1
                    },
                    crop_drag: crop_target(p, self.annotations.pending_crop, tolerance),
                });
            }
            Phase::Move | Phase::Up => {
                let Some(d) = self.annotations.draft.as_mut() else {
                    return true;
                };
                d.end = p;
                d.shift = mods.shift;
                d.alt = mods.alt;
                d.grid = self.snap.grid && !mods.alt;
                if drag.phase == Phase::Up {
                    self.annotations.effect_snapshot = None;
                    self.annotations.effect_tile = None;
                    let d = self.annotations.draft.take().expect("active draft");
                    match tool {
                        EditorTool::Crop => {
                            if let Some(r) = d.crop(area, self.annotations.aspect) {
                                self.annotations.pending_crop = Some(r);
                            }
                        }
                        EditorTool::Text => {
                            let click = drag.dx.hypot(drag.dy) < 3.0;
                            if click && self.edit_canvas_text(pointer, tx) {
                                return true;
                            }
                            let chosen = if click {
                                None
                            } else {
                                bounds(d.start, d.end).and_then(|r| {
                                    if can_expand {
                                        Some(r)
                                    } else {
                                        r.intersection(area)
                                    }
                                })
                            };
                            self.annotations.text_auto = chosen.is_none();
                            let Some(rect) = chosen.or_else(|| {
                                DocumentRect::from_xywh(
                                    d.start.x(),
                                    d.start.y(),
                                    (area.right() - d.start.x()).max(1.),
                                    (area.bottom() - d.start.y()).max(1.),
                                )
                                .ok()
                            }) else {
                                return true;
                            };
                            self.annotations.text_bounds = Some(rect);
                            self.annotations.text_options = Some(d.options);
                            self.annotations.text_edit = rune::TextEdit::default();
                            tx.focus("annotation-text-input", true);
                        }
                        _ => {
                            if let Some(node) = d.node(area) {
                                if self.insert_annotation_node(node, "Annotation added")
                                    && tool == EditorTool::Step
                                {
                                    self.record_badge_sequence(
                                        d.number,
                                        d.number.saturating_add(1),
                                    );
                                }
                            }
                        }
                    }
                } else {
                    self.preview_effect();
                }
            }
        }
        tx.instant();
        true
    }
}

mod controls;
pub(super) use controls::appearance;
mod effect_preview;
pub(super) use effect_preview::TransformPreview;
mod number_sequence;
mod preview;
mod properties;
mod stroke_controls;
#[cfg(test)]
mod tests;
