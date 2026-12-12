use std::collections::BTreeSet;

use rune::TextEdit;
use runeshot_editor::{Arrange, Document, EditCommand, NodeId, NodeKind, StackMove, Transform2D};

use super::*;

#[derive(Clone, Copy, Debug)]
enum DragTarget {
    Marquee,
    Body,
    Endpoint(NodeId, bool),
    Resize {
        bounds: DocumentRect,
        horizontal: i8,
        vertical: i8,
    },
    Rotate(DocumentPoint),
}

pub(super) const ROTATION_HANDLE_OFFSET: f32 = 18.0;

#[derive(Debug)]
pub(super) struct ObjectDrag {
    token: DocumentOperationToken,
    origin: DocumentPoint,
    current: DocumentPoint,
    initial: BTreeSet<NodeId>,
    targets: BTreeSet<NodeId>,
    hit: Option<NodeId>,
    target: DragTarget,
    snap_anchor: Option<DocumentPoint>,
    moved: bool,
    additive: bool,
    shift: bool,
    alt: bool,
    text_resize_step: Option<f64>,
    source_bounds: Option<DocumentRect>,
    guides: [Option<f64>; 2],
    preview: Option<annotation_tools::TransformPreview>,
}

impl ObjectDrag {
    fn snapped_pointer(
        &self,
        s: &State,
        point: DocumentPoint,
        bypass: bool,
    ) -> (DocumentPoint, [Option<f64>; 2]) {
        if bypass || matches!(self.target, DragTarget::Marquee | DragTarget::Rotate(_)) {
            return (point, [None, None]);
        }
        let dx = point.x() - self.origin.x();
        let dy = point.y() - self.origin.y();
        if let Some(anchor) = self.snap_anchor {
            let candidate = DocumentPoint::new(anchor.x() + dx, anchor.y() + dy).unwrap_or(point);
            let (snapped, guides) = s.snap_point_for(candidate, false, &self.targets);
            let adjusted = DocumentPoint::new(
                point.x() + snapped.x() - candidate.x(),
                point.y() + snapped.y() - candidate.y(),
            )
            .unwrap_or(point);
            return (adjusted, guides);
        }
        let Some(b) = self.source_bounds else {
            return (point, [None, None]);
        };
        let mut adjust = [None, None];
        let mut guides = [None, None];
        for (x, y) in [
            (b.left(), b.top()),
            (b.center().x(), b.center().y()),
            (b.right(), b.bottom()),
        ] {
            let Ok(candidate) = DocumentPoint::new(x + dx, y + dy) else {
                continue;
            };
            let (snapped, guide) = s.snap_point_for(candidate, false, &self.targets);
            let shift = [snapped.x() - candidate.x(), snapped.y() - candidate.y()];
            for axis in 0..2 {
                if adjust[axis].is_none()
                    || (guide[axis].is_some()
                        && (guides[axis].is_none()
                            || adjust[axis].is_some_and(|d: f64| shift[axis].abs() < d.abs())))
                {
                    adjust[axis] = Some(shift[axis]);
                    guides[axis] = guide[axis];
                }
            }
        }
        (
            DocumentPoint::new(
                point.x() + adjust[0].unwrap_or(0.0),
                point.y() + adjust[1].unwrap_or(0.0),
            )
            .unwrap_or(point),
            guides,
        )
    }

    fn endpoint(&self) -> Option<DocumentPoint> {
        let anchor = self.snap_anchor?;
        DocumentPoint::new(
            anchor.x() + (self.current.x() - self.origin.x()),
            anchor.y() + (self.current.y() - self.origin.y()),
        )
        .ok()
    }

    fn command(&self, document: &Document) -> Option<EditCommand> {
        if let DragTarget::Endpoint(id, start) = self.target {
            document.move_endpoint(id, start, self.endpoint()?)
        } else {
            document.transform_selection(&self.targets, self.matrix()?)
        }
    }
    fn box_bounds(&self) -> DocumentRect {
        DocumentRect::from_edges(
            self.origin.x().min(self.current.x()),
            self.origin.y().min(self.current.y()),
            self.origin.x().max(self.current.x()),
            self.origin.y().max(self.current.y()),
        )
        .expect("ordered pointer coordinates")
    }

    fn matrix(&self) -> Option<Transform2D> {
        let dx = self.current.x() - self.origin.x();
        let dy = self.current.y() - self.origin.y();
        match self.target {
            DragTarget::Marquee | DragTarget::Endpoint(..) => None,
            DragTarget::Body => Transform2D::translation(dx, dy).ok(),
            DragTarget::Rotate(center) => {
                let angle = |p: DocumentPoint| (p.y() - center.y()).atan2(p.x() - center.x());
                let mut angle = angle(self.current) - angle(self.origin);
                if self.shift {
                    let step = std::f64::consts::PI / 12.0;
                    angle = (angle / step).round() * step;
                }
                let (s, c) = angle.sin_cos();
                Transform2D::new(
                    c,
                    s,
                    -s,
                    c,
                    center.x() * (1.0 - c) + center.y() * s,
                    center.y() * (1.0 - c) - center.x() * s,
                )
                .ok()
            }
            DragTarget::Resize {
                bounds,
                horizontal,
                vertical,
            } => {
                let scale = |dir: i8, delta: f64, size: f64| {
                    if dir == 0 || size <= f64::EPSILON {
                        1.0
                    } else {
                        (1.0 + delta * f64::from(dir) * if self.alt { 2.0 } else { 1.0 } / size)
                            .clamp(0.001, 10_000.0)
                    }
                };
                let mut sx = scale(horizontal, dx, bounds.size().width());
                let mut sy = scale(vertical, dy, bounds.size().height());
                if self.shift {
                    let s = if let Some(step) = self.text_resize_step {
                        proportional_text_scale(
                            bounds,
                            horizontal,
                            vertical,
                            [dx, dy].map(|delta| if self.alt { 2.0 * delta } else { delta }),
                            step,
                        )
                    } else if (sx - 1.0).abs() > (sy - 1.0).abs() {
                        sx
                    } else {
                        sy
                    };
                    sx = s;
                    sy = s;
                }
                let anchor = |dir, lo, hi| {
                    if self.alt || dir == 0 {
                        (lo + hi) / 2.0
                    } else if dir > 0 {
                        lo
                    } else {
                        hi
                    }
                };
                let x = anchor(horizontal, bounds.left(), bounds.right());
                let y = anchor(vertical, bounds.top(), bounds.bottom());
                Transform2D::new(sx, 0.0, 0.0, sy, x * (1.0 - sx), y * (1.0 - sy)).ok()
            }
        }
    }
}

pub(super) fn proportional_text_scale(
    bounds: DocumentRect,
    horizontal: i8,
    vertical: i8,
    [dx, dy]: [f64; 2],
    step: f64,
) -> f64 {
    let x = bounds.size().width() * f64::from(horizontal);
    let y = bounds.size().height() * f64::from(vertical);
    let axis = x.abs().max(y.abs());
    // Project the pointer onto the aspect-locked path, then round the controlling axis
    // to the requested document-pixel step. The other axis follows the original ratio.
    let projected = (dx * x + dy * y) / (x * x + y * y);
    let stepped = (projected * axis / step).round() * step;
    (1.0 + stepped / axis).clamp(0.001, 10_000.0)
}

fn picked_handle(
    bounds: DocumentRect,
    point: DocumentPoint,
    tolerance: f64,
    canvas: &CanvasTransform,
) -> Option<(DragTarget, f64)> {
    let center = bounds.center();
    let on_screen = canvas.document_to_viewport(point);
    let frame = canvas.document_rect_to_viewport(bounds);
    let rotate_distance = (on_screen.x() - frame.center().x())
        .hypot(on_screen.y() - frame.top() + f64::from(ROTATION_HANDLE_OFFSET))
        / canvas.dip_scale();
    if rotate_distance <= tolerance {
        return Some((DragTarget::Rotate(center), rotate_distance));
    }
    let mut best: Option<(DragTarget, f64)> = None;
    for (h, x) in [(-1, bounds.left()), (1, bounds.right()), (0, center.x())] {
        for (v, y) in [(-1, bounds.top()), (1, bounds.bottom()), (0, center.y())] {
            if (h != 0 || v != 0)
                && (point.x() - x).abs() <= tolerance
                && (point.y() - y).abs() <= tolerance
            {
                let distance = (x - point.x()).hypot(y - point.y());
                if best.is_none_or(|(_, previous)| distance < previous) {
                    best = Some((
                        DragTarget::Resize {
                            bounds,
                            horizontal: h,
                            vertical: v,
                        },
                        distance,
                    ));
                }
            }
        }
    }
    best
}

#[derive(Clone, Copy)]
enum Action {
    Delete,
    Duplicate,
    Group,
    Ungroup,
    Reorder(StackMove),
    Arrange(Arrange),
    Translate(f64, f64),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Field {
    X,
    Y,
    Width,
    Height,
    Rotate,
    StartX,
    StartY,
    EndX,
    EndY,
}

#[derive(Debug)]
pub(super) struct TransformInput {
    token: DocumentOperationToken,
    selection: BTreeSet<NodeId>,
    field: Field,
    edit: TextEdit,
    original: String,
    invalid: bool,
}

pub(super) fn selection_bounds(rt: &DocumentRuntime) -> Option<DocumentRect> {
    rt.view()
        .selected_nodes()
        .iter()
        .filter(|id| rt.editor().document().can_edit_object(**id))
        .filter_map(|id| rt.editor().document().world_bounds(*id).ok())
        .reduce(|a, b| {
            DocumentRect::from_edges(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .expect("ordered finite bounds")
        })
}

fn is_line(document: &Document, id: NodeId) -> bool {
    document
        .node(id)
        .is_some_and(|node| matches!(node.kind(), NodeKind::Line(_) | NodeKind::Arrow(_)))
}

pub(super) fn selection_allows_free_transform(
    state: &State,
    document: &Document,
    selected: &BTreeSet<NodeId>,
) -> bool {
    state.settings_preferences.editor.every_shape_free_transform
        || !selected.iter().any(|id| is_line(document, *id))
}

fn field_edit(field: Field, n: f64, bounds: DocumentRect) -> Option<Transform2D> {
    if !n.is_finite() || n.abs() > 1e7 {
        return None;
    }
    match field {
        Field::StartX
        | Field::StartY
        | Field::EndX
        | Field::EndY
        | Field::Width
        | Field::Height => None,
        Field::X => Transform2D::translation(n - bounds.left(), 0.0).ok(),
        Field::Y => Transform2D::translation(0.0, n - bounds.top()).ok(),
        Field::Rotate => {
            let center = bounds.center();
            let (s, c) = n.to_radians().sin_cos();
            Transform2D::new(
                c,
                s,
                -s,
                c,
                center.x() * (1.0 - c) + center.y() * s,
                center.y() * (1.0 - c) - center.x() * s,
            )
            .ok()
        }
    }
}

pub(super) fn transform_fields(state: &State, p: &Palette, image_size: &str) -> El {
    let fallback = || rune_field(p, "geometry-field", "Position & size", image_size, false);
    let Some(rt) = state.document_runtime() else {
        return fallback();
    };
    if state.active_editor_tool() != EditorTool::Select {
        return fallback();
    }
    let Some(bounds) = selection_bounds(rt) else {
        return fallback();
    };
    let token = rt.operation_token();
    let mut body = col().w_full().gap(4.0);
    let mut fields = vec![
        (Field::X, "X (px)", bounds.left()),
        (Field::Y, "Y (px)", bounds.top()),
    ];
    if selection_allows_free_transform(state, rt.editor().document(), rt.view().selected_nodes()) {
        fields.extend([
            (Field::Width, "Width (px)", bounds.size().width()),
            (Field::Height, "Height (px)", bounds.size().height()),
            (Field::Rotate, "Rotate by (°)", 0.0),
        ]);
    }
    if rt.view().selected_nodes().len() == 1
        && let Some(ends) = rt
            .view()
            .selected_nodes()
            .first()
            .and_then(|id| rt.editor().document().world_endpoints(*id))
    {
        fields.extend([
            (Field::StartX, "Start X (px)", ends[0].x()),
            (Field::StartY, "Start Y (px)", ends[0].y()),
            (Field::EndX, "End X (px)", ends[1].x()),
            (Field::EndY, "End Y (px)", ends[1].y()),
        ]);
    }
    for (field, label, value) in fields {
        let value = format!("{value:.2}");
        let display = TextEdit::new(&value);
        let editing = state.transform_input.as_ref().filter(|e| {
            e.token == token && e.field == field && &e.selection == rt.view().selected_nodes()
        });
        let invalid = editing.is_some_and(|e| e.invalid);
        let display = editing.map_or(&display, |e| &e.edit);
        let selected = rt.view().selected_nodes().clone();
        let input = rune::text_input(display, p.body())
            .key(format!("transform-{field:?}"))
            .single_line()
            .label(label)
            .h(26.0)
            .grow(1.0)
            .min_w(0.0)
            .px(6.0)
            .radius(4.0)
            .border(1.0, if invalid { p.warning } else { p.border })
            .focus_ring(2.0, 1.0, p.accent)
            .fill(p.surface)
            .color(p.control_text)
            .on_edit(move |s: &mut State| {
                if s.transform_input
                    .as_ref()
                    .is_none_or(|e| e.token != token || e.field != field || e.selection != selected)
                {
                    s.transform_input = Some(TransformInput {
                        token,
                        field,
                        invalid: false,
                        selection: selected.clone(),
                        edit: TextEdit::new(&value),
                        original: value.clone(),
                    });
                }
                &mut s.transform_input.as_mut().expect("initialized").edit
            })
            .on_input_change(|s: &mut State, _| {
                if let Some(edit) = s.transform_input.as_mut() {
                    edit.invalid = false;
                }
            })
            .on_submit(move |s: &mut State, tx| {
                if s.finish_transform_input(field) {
                    tx.focus("capture-canvas", true);
                }
            })
            .on_input_key(move |s: &mut State, event, tx| {
                if event.key != Key::Escape {
                    return false;
                }
                s.transform_input = None;
                tx.focus("capture-canvas", true);
                true
            })
            .on_focus_change(move |s: &mut State, focused, _| {
                if !focused && !s.finish_transform_input(field) {
                    s.transform_input = None;
                }
            });
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(4.0)
                .child(text(label).w(78.0).font(p.label()).color(p.muted))
                .child(input),
        );
        if invalid {
            body = body.child(
                text("Enter a valid number. Width and height must be positive.")
                    .role("alert")
                    .font(p.label())
                    .color(p.warning),
            );
        }
    }
    body
}

impl State {
    pub(super) fn preview_selection<'a>(
        &'a self,
        committed: &'a BTreeSet<NodeId>,
    ) -> &'a BTreeSet<NodeId> {
        self.object_drag
            .as_ref()
            .filter(|d| d.moved && !matches!(d.target, DragTarget::Marquee))
            .map_or(committed, |d| &d.targets)
    }
    fn finish_transform_input(&mut self, field: Field) -> bool {
        if self
            .transform_input
            .as_ref()
            .is_none_or(|e| e.field != field)
        {
            return true;
        }
        let mut edit = self.transform_input.take().expect("matching field");
        if edit.edit.text.trim() == edit.original {
            return true;
        }
        let Some(rt) = self.document_runtime() else {
            return true;
        };
        if rt.operation_token() != edit.token || rt.view().selected_nodes() != &edit.selection {
            return true;
        }
        let document = rt.editor().document();
        if matches!(field, Field::Width | Field::Height | Field::Rotate)
            && !selection_allows_free_transform(self, document, &edit.selection)
        {
            return true;
        }
        let command = edit
            .edit
            .text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && value.abs() <= 1e7)
            .and_then(|value| {
                if matches!(
                    field,
                    Field::StartX | Field::StartY | Field::EndX | Field::EndY
                ) {
                    let id = *edit.selection.first()?;
                    let start = matches!(field, Field::StartX | Field::StartY);
                    let ends = document.world_endpoints(id)?;
                    let old = ends[usize::from(!start)];
                    let point = if matches!(field, Field::StartX | Field::EndX) {
                        DocumentPoint::new(value, old.y()).ok()?
                    } else {
                        DocumentPoint::new(old.x(), value).ok()?
                    };
                    if ends[usize::from(start)] == point {
                        return None;
                    }
                    Some(document.move_endpoint(id, start, point))
                } else if matches!(field, Field::Width | Field::Height) {
                    let matrix = document.resize_selection_transform(
                        &edit.selection,
                        field == Field::Width,
                        value,
                    )?;
                    Some(document.transform_selection(&edit.selection, matrix))
                } else {
                    let matrix = field_edit(field, value, selection_bounds(rt)?)?;
                    Some(document.transform_selection(&edit.selection, matrix))
                }
            });
        let Some(command) = command else {
            edit.invalid = true;
            self.transform_input = Some(edit);
            self.status_message =
                Some("Enter a finite position or rotation and a positive size.".into());
            return false;
        };
        if let Some(command) = command {
            self.commit_annotation(command, "Transform selection");
        }
        true
    }
    pub(super) fn cancel_object_drag(&mut self) -> bool {
        self.object_drag.take().is_some()
    }

    pub(super) fn object_preview_bounds(
        &self,
        document: &Document,
        id: NodeId,
    ) -> Option<DocumentRect> {
        let bounds = document.world_bounds(id).ok()?;
        let Some(draft) = self
            .object_drag
            .as_ref()
            .filter(|d| d.moved && d.targets.contains(&id))
        else {
            return Some(bounds);
        };
        if let DragTarget::Endpoint(..) = draft.target
            && let Some(EditCommand::Replace { after, .. }) = draft.command(document)
        {
            return document.transformed_node_bounds(&after, Transform2D::IDENTITY);
        }
        let Some(matrix) = draft.matrix() else {
            return Some(bounds);
        };
        document.transformed_node_bounds(document.node(id)?, matrix)
    }

    pub(super) fn transform_preview(&self) -> Option<&annotation_tools::TransformPreview> {
        if self.active_editor_tool() != EditorTool::Select {
            return None;
        }
        let runtime = self.document_runtime()?;
        let token = runtime.operation_token();
        self.object_drag
            .as_ref()
            .filter(|draft| draft.token == token)
            .and_then(|draft| draft.preview.as_ref())
            .or_else(|| self.live_style_preview())
            .or_else(|| {
                self.committed_transform_preview
                    .as_ref()
                    .filter(|(committed, _)| *committed == token)
                    .map(|(_, preview)| preview)
            })
    }

    pub(super) fn handle_object_drag(
        &mut self,
        drag: &Drag,
        tx: &mut Tx,
        layout: ResponsiveLayout,
    ) {
        if self.active_editor_tool() != EditorTool::Select {
            return;
        }
        if drag.cancelled() {
            self.cancel_object_drag();
            tx.instant();
            return;
        }
        let Ok(local) = DipPoint::new(f64::from(drag.x), f64::from(drag.y)) else {
            return;
        };
        let Some(viewport) = self.canvas_local_to_viewport(local) else {
            return;
        };
        let Some(rt) = self.document_runtime.as_ref() else {
            return;
        };
        let canvas = rt.view().canvas();
        let point = canvas.viewport_to_document(viewport);
        let doc = rt.editor().document();
        match drag.phase {
            Phase::Down => {
                tx.focus("capture-canvas", false);
                let scale = canvas.dip_scale();
                let initial = rt.view().selected_nodes().clone();
                let endpoints = single_endpoints(doc, &initial);
                let endpoint = endpoints.and_then(|(id, ends)| {
                    ends.iter()
                        .enumerate()
                        .map(|(index, end)| {
                            (
                                DragTarget::Endpoint(id, index == 0),
                                (end.x() - point.x()).hypot(end.y() - point.y()),
                            )
                        })
                        .filter(|(_, distance)| *distance <= NODE_HIT_TOLERANCE_DIPS / scale)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                });
                let transform = selection_allows_free_transform(self, doc, &initial)
                    .then(|| selection_bounds(rt))
                    .flatten()
                    .and_then(|bounds| {
                        picked_handle(
                            bounds,
                            point,
                            f64::from(NODE_HANDLE_SIZE) / 2.0 / scale,
                            canvas,
                        )
                    });
                let handle = [endpoint, transform]
                    .into_iter()
                    .flatten()
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(target, _)| target);
                let hit = if handle.is_none() {
                    doc.eraser_hits_in(
                        point,
                        point,
                        NODE_HIT_TOLERANCE_DIPS / scale,
                        rt.canvas_bounds(),
                    )
                    .first()
                    .copied()
                } else {
                    None
                };
                if handle.is_none()
                    && hit.is_none()
                    && let Some(tool) = self.resume_annotation_tool.take()
                {
                    let view = self
                        .document_runtime
                        .as_mut()
                        .expect("live canvas was checked")
                        .view_mut();
                    view.set_selected_nodes([]);
                    view.set_active_tool(tool.into());
                    tx.instant();
                    return;
                }
                if handle.is_none() && !rt.canvas_bounds().contains_point(point) {
                    return;
                }
                let targets = match hit {
                    Some(id) if !doc.is_within_selection(id, &initial) && handle.is_none() => {
                        [id].into_iter().collect()
                    }
                    _ => initial.clone(),
                };
                let target = handle.unwrap_or(if hit.is_some() {
                    DragTarget::Body
                } else {
                    DragTarget::Marquee
                });
                let text_resize_step = (matches!(target, DragTarget::Resize { .. })
                    && targets.len() == 1
                    && targets
                        .first()
                        .and_then(|id| doc.node(*id))
                        .is_some_and(|node| matches!(node.kind(), NodeKind::Text(_))))
                .then(|| self.text_shift_resize_step());
                let source_bounds = targets
                    .iter()
                    .filter_map(|id| doc.world_bounds(*id).ok())
                    .reduce(|a, b| {
                        DocumentRect::from_edges(
                            a.left().min(b.left()),
                            a.top().min(b.top()),
                            a.right().max(b.right()),
                            a.bottom().max(b.bottom()),
                        )
                        .expect("ordered bounds")
                    });
                let snap_anchor = match target {
                    DragTarget::Endpoint(_, start) => {
                        endpoints.map(|(_, ends)| ends[usize::from(!start)])
                    }
                    DragTarget::Resize {
                        bounds,
                        horizontal,
                        vertical,
                    } => {
                        let coordinate = |dir, min, mid, max| match dir {
                            -1 => min,
                            1 => max,
                            _ => mid,
                        };
                        DocumentPoint::new(
                            coordinate(
                                horizontal,
                                bounds.left(),
                                bounds.center().x(),
                                bounds.right(),
                            ),
                            coordinate(
                                vertical,
                                bounds.top(),
                                bounds.center().y(),
                                bounds.bottom(),
                            ),
                        )
                        .ok()
                    }
                    DragTarget::Body if self.snap.grid => single_endpoints(doc, &targets)
                        .map(|(_, ends)| ends[0])
                        .or_else(|| {
                            let bounds = source_bounds?;
                            DocumentPoint::new(bounds.left(), bounds.top()).ok()
                        }),
                    _ => None,
                };
                self.object_drag = Some(ObjectDrag {
                    token: rt.operation_token(),
                    origin: point,
                    current: point,
                    initial,
                    targets,
                    hit,
                    target,
                    snap_anchor,
                    source_bounds,
                    guides: [None, None],
                    moved: false,
                    additive: tx.mods().shift,
                    shift: tx.mods().shift,
                    alt: tx.mods().alt,
                    text_resize_step,
                    preview: None,
                });
            }
            Phase::Move | Phase::Up => {
                let Some(draft) = self.object_drag.as_ref() else {
                    return;
                };
                if draft.token != rt.operation_token() {
                    self.object_drag = None;
                    return;
                }
                let bypass_snap =
                    tx.mods().alt || (tx.mods().shift && draft.text_resize_step.is_some());
                let (point, guides) = draft.snapped_pointer(self, point, bypass_snap);
                let mut draft = self.object_drag.take().expect("pointer owns draft");
                draft.current = point;
                draft.guides = guides;
                draft.shift = tx.mods().shift;
                draft.alt = tx.mods().alt;
                let threshold = if matches!(draft.target, DragTarget::Body | DragTarget::Marquee) {
                    4.0
                } else {
                    0.0
                };
                draft.moved |= drag.dx.hypot(drag.dy) > threshold;
                let cmd = draft.moved.then(|| draft.command(doc)).flatten();
                if let Some(command) = &cmd {
                    let preview = draft
                        .preview
                        .get_or_insert_with(|| annotation_tools::TransformPreview::new(rt));
                    self.request_transform_preview(preview, command);
                } else {
                    draft.preview = None;
                }
                if drag.phase == Phase::Up {
                    let mut selection = draft.initial.clone();
                    let doc = self
                        .document_runtime
                        .as_ref()
                        .expect("active document")
                        .editor()
                        .document();
                    if !draft.moved {
                        if let DragTarget::Body = draft.target
                            && let Some(id) = draft.hit
                        {
                            if draft.additive {
                                if !selection.remove(&id) {
                                    selection.insert(id);
                                }
                            } else {
                                selection = [id].into_iter().collect();
                            }
                        } else if matches!(draft.target, DragTarget::Marquee) && !draft.additive {
                            selection.clear();
                        }
                    } else if matches!(draft.target, DragTarget::Marquee) {
                        let enclosed = doc.enclosed_nodes(draft.box_bounds());
                        if draft.additive {
                            selection.extend(enclosed);
                        } else {
                            selection = enclosed;
                        }
                    } else {
                        selection = draft.targets;
                    }
                    let selected = !selection.is_empty();
                    if let Some(command) = cmd
                        && self.commit_annotation(command, "Transform selection")
                        && let Some(preview) = draft.preview
                        && let Some(rt) = self.document_runtime()
                    {
                        self.committed_transform_preview = Some((rt.operation_token(), preview));
                    }
                    if let Some(rt) = self.document_runtime.as_mut() {
                        rt.view_mut().set_selected_nodes(selection);
                    }
                    if selected && !draft.moved && matches!(layout.width_tier, WidthTier::Overlay) {
                        self.open_inspector_drawer("capture-canvas");
                    }
                    self.canvas_pointer_viewport = Some(viewport);
                    self.refresh_canvas_pointer_status();
                } else {
                    self.object_drag = Some(draft);
                }
            }
        }
        tx.instant();
    }

    pub(super) fn object_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.active_editor_tool() != EditorTool::Select {
            return false;
        }
        if event.key == Key::Escape && self.cancel_object_drag() {
            tx.instant();
            return true;
        }
        if self.object_drag.is_some()
            || self
                .document_runtime()
                .is_none_or(|r| r.view().selected_nodes().is_empty())
        {
            return false;
        }
        let step = if event.mods.shift { 10.0 } else { 1.0 };
        let action = match &event.key {
            Key::Delete => Action::Delete,
            Key::Command('d' | 'D') => Action::Duplicate,
            Key::Command('g' | 'G') if event.mods.shift => Action::Ungroup,
            Key::Command('g' | 'G') => Action::Group,
            Key::Left if !event.mods.cmd => Action::Translate(-step, 0.0),
            Key::Right if !event.mods.cmd => Action::Translate(step, 0.0),
            Key::Up if !event.mods.cmd => Action::Translate(0.0, -step),
            Key::Down if !event.mods.cmd => Action::Translate(0.0, step),
            Key::Text(s) if s == "[" || s == "{" => Action::Reorder(if event.mods.shift {
                StackMove::Back
            } else {
                StackMove::Backward
            }),
            Key::Text(s) if s == "]" || s == "}" => Action::Reorder(if event.mods.shift {
                StackMove::Front
            } else {
                StackMove::Forward
            }),
            _ => return false,
        };
        self.apply_object_action(action);
        tx.instant();
        true
    }

    pub(super) fn toggle_layer_lock(&mut self, id: NodeId) {
        self.toggle_layer_flag(id, true);
    }
    pub(super) fn toggle_layer_visibility(&mut self, id: NodeId) {
        self.toggle_layer_flag(id, false);
    }
    fn toggle_layer_flag(&mut self, id: NodeId, lock: bool) {
        if let Some(cmd) = self
            .document_runtime()
            .and_then(|rt| rt.editor().document().layer_flag_command(id, lock))
        {
            self.commit_annotation(
                cmd,
                if lock {
                    "Change layer lock"
                } else {
                    "Change layer visibility"
                },
            );
        }
    }
    fn apply_object_action(&mut self, action: Action) {
        let Some(rt) = self.document_runtime() else {
            return;
        };
        let ids = rt.view().selected_nodes();
        let doc = rt.editor().document();
        let mut selection = None;
        let (command, label) = match action {
            Action::Delete => (doc.delete_command(ids), "Delete selection"),
            Action::Duplicate => {
                let Some((cmd, copies)) = doc.duplicate_selection(
                    ids,
                    rt.view()
                        .canvas()
                        .viewport_delta_to_document(DipDelta { x: 8.0, y: 8.0 }),
                ) else {
                    return;
                };
                selection = Some(copies);
                (Some(cmd), "Duplicate selection")
            }
            Action::Group => {
                let Some((cmd, id)) = doc.group_selection(ids) else {
                    return;
                };
                selection = Some(vec![id]);
                (Some(cmd), "Group selection")
            }
            Action::Ungroup => {
                let Some((cmd, children)) = ids
                    .first()
                    .filter(|_| ids.len() == 1)
                    .and_then(|id| doc.ungroup_selection(*id))
                else {
                    return;
                };
                selection = Some(children);
                (Some(cmd), "Ungroup selection")
            }
            Action::Reorder(direction) => {
                (doc.reorder_selection(ids, direction), "Reorder selection")
            }
            Action::Arrange(arrange) => (doc.arrange_selection(ids, arrange), "Arrange selection"),
            Action::Translate(dx, dy) => {
                let canvas = rt.view().canvas();
                let (dx, dy) = canvas.viewport_delta_to_document(DipDelta {
                    x: dx * canvas.dip_scale(),
                    y: dy * canvas.dip_scale(),
                });
                (
                    Transform2D::translation(dx, dy)
                        .ok()
                        .and_then(|matrix| doc.transform_selection(ids, matrix)),
                    "Move selection",
                )
            }
        };
        if let Some(command) = command
            && self.commit_annotation(command, label)
            && let Some(ids) = selection
            && let Some(rt) = self.document_runtime.as_mut()
        {
            rt.view_mut().set_selected_nodes(ids);
        }
    }
}

fn single_endpoints(
    document: &Document,
    selected: &BTreeSet<NodeId>,
) -> Option<(NodeId, [DocumentPoint; 2])> {
    let id = *selected
        .first()
        .filter(|id| selected.len() == 1 && document.object_visible(**id))?;
    Some((id, document.world_endpoints(id)?))
}

pub(super) fn marquee_overlay(state: &State, palette: &Palette) -> Option<El> {
    let rt = state.document_runtime()?;
    let canvas = rt.view().canvas();
    let draft = state.object_drag.as_ref().filter(|draft| draft.moved);
    let guides = if let Some(draft) = draft.filter(|d| !matches!(d.target, DragTarget::Marquee)) {
        Some(draft.guides)
    } else if state.annotation_drawing_with_snap() {
        Some(state.shape_guides.get())
    } else {
        None
    };
    if let Some(guides) = guides {
        if guides == [None, None] {
            return None;
        }
        let crop = rt.editor().document().crop();
        let mut layer = el()
            .key("object-snap-guides")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .a11y_hidden();
        for (axis, guide) in guides.iter().enumerate() {
            let Some(value) = guide else {
                continue;
            };
            let line = if axis == 0 {
                DocumentRect::from_edges(*value, crop.top(), *value, crop.bottom())
            } else {
                DocumentRect::from_edges(crop.left(), *value, crop.right(), *value)
            }
            .ok()?;
            let r = canvas.document_rect_to_viewport(line);
            layer = layer.child(
                el().absolute(
                    ui_scalar(r.left() - canvas.viewport().left()),
                    ui_scalar(r.top() - canvas.viewport().top()),
                )
                .size(
                    ui_scalar(r.size().width()).max(1.0),
                    ui_scalar(r.size().height()).max(1.0),
                )
                .fill(palette.accent),
            );
        }
        return Some(layer);
    }
    let bounds = draft?.box_bounds();
    let box_dips = canvas.document_rect_to_viewport(bounds);
    Some(
        el().key("annotation-selection-marquee")
            .a11y_hidden()
            .absolute(
                ui_scalar(box_dips.left() - canvas.viewport().left()),
                ui_scalar(box_dips.top() - canvas.viewport().top()),
            )
            .size(
                ui_scalar(box_dips.size().width()),
                ui_scalar(box_dips.size().height()),
            )
            .border(1.0, palette.accent),
    )
}

pub(super) fn endpoint_overlay(state: &State, palette: &Palette) -> Option<El> {
    if state.active_editor_tool() != EditorTool::Select {
        return None;
    }
    let rt = state.document_runtime()?;
    let selected = state.preview_selection(rt.view().selected_nodes());
    let (id, mut ends) = single_endpoints(rt.editor().document(), selected)?;
    if let Some(draft) = state
        .object_drag
        .as_ref()
        .filter(|d| d.moved && d.targets.contains(&id))
    {
        if let DragTarget::Endpoint(_, start) = draft.target
            && let Some(endpoint) = draft.endpoint()
            && endpoint != ends[usize::from(start)]
        {
            ends[usize::from(!start)] = endpoint;
        } else if let Some(matrix) = draft.matrix() {
            ends = ends.map(|point| matrix.apply(point));
        }
    }
    let canvas = rt.view().canvas();
    let mut overlay = el()
        .key("selected-line-endpoints")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden();
    for (name, point) in ["start", "end"].into_iter().zip(ends) {
        let p = canvas.document_to_viewport(point);
        overlay = overlay.child(
            el().key(format!("selected-endpoint-{name}"))
                .absolute(
                    ui_scalar(p.x() - canvas.viewport().left()) - 4.0,
                    ui_scalar(p.y() - canvas.viewport().top()) - 4.0,
                )
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(palette.accent)
                .border(1.0, palette.control_text),
        );
    }
    Some(overlay)
}

pub(super) fn arrange_controls(state: &State, palette: &Palette) -> El {
    let selected = state.document_runtime().map_or(0, |rt| {
        rt.view()
            .selected_nodes()
            .iter()
            .filter(|id| rt.editor().document().can_edit_object(**id))
            .count()
    });
    let siblings = state.document_runtime().is_some_and(|rt| {
        rt.editor()
            .document()
            .can_group_objects(rt.view().selected_nodes())
    });
    let group = state.document_runtime().is_some_and(|rt| {
        selected == 1
            && rt
                .view()
                .selected_nodes()
                .first()
                .and_then(|id| rt.editor().document().node(*id))
                .is_some_and(|n| matches!(n.kind(), NodeKind::Group(_)))
    });
    let can_ungroup = group
        && state.document_runtime().is_some_and(|rt| {
            rt.view()
                .selected_nodes()
                .first()
                .is_some_and(|id| rt.editor().document().can_ungroup_object(*id))
        });
    let button = |key, label, ico, enabled, action| {
        rune_icon_button(
            palette,
            key,
            label,
            ico,
            IconButtonState::command(false),
            enabled,
            move |s| s.apply_object_action(action),
        )
    };
    let main = row()
        .w_full()
        .gap(4.0)
        .child(button(
            "align-layers",
            "Align left edges",
            Icon::Align,
            selected >= 2,
            Action::Arrange(Arrange::Left),
        ))
        .child(button(
            "group-layers",
            if group && !can_ungroup {
                "Ungroup requires a visible unlocked group with full opacity and normal blending"
            } else if group {
                "Ungroup selection"
            } else if !siblings {
                "Group requires two or more unlocked siblings"
            } else {
                "Group selection"
            },
            Icon::Group,
            siblings || can_ungroup,
            if group {
                Action::Ungroup
            } else {
                Action::Group
            },
        ))
        .child(button(
            "delete-layer",
            "Delete selection",
            Icon::Delete,
            selected > 0,
            Action::Delete,
        ));
    let mut controls = col().w_full().gap(4.0).child(main);
    if selected == 0 {
        return controls;
    }
    let tool = |label: &'static str, action| {
        let accessible = match label {
            "Back" => "Move one layer backward",
            "Forward" => "Move one layer forward",
            "Duplicate" => "Duplicate selected objects",
            "Space X" => "Distribute objects horizontally",
            "Space Y" => "Distribute objects vertically",
            "Center X" => "Align horizontal centers",
            "Center Y" => "Align vertical centers",
            "Right" => "Align right edges",
            "Top" => "Align top edges",
            "Bottom" => "Align bottom edges",
            _ => label,
        };
        let enabled = state.document_runtime().is_some_and(|rt| match action {
            Action::Reorder(direction) => rt
                .editor()
                .document()
                .reorder_selection(rt.view().selected_nodes(), direction)
                .is_some(),
            Action::Arrange(Arrange::SpaceX | Arrange::SpaceY) => {
                rt.editor().document().can_distribute(
                    rt.view().selected_nodes(),
                    matches!(action, Action::Arrange(Arrange::SpaceY)),
                )
            }
            _ => true,
        });
        el().key(format!("arrange-{label}"))
            .role("button")
            .label(accessible)
            .help(accessible)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring(2.0, 1.0, palette.accent)
            .cursor(Cursor::Pointer)
            .padding(4.0)
            .radius(3.0)
            .fill(palette.surface)
            .child(text(label).font(palette.label()).color(if enabled {
                palette.control_text
            } else {
                palette.muted
            }))
            .on_press(move |s: &mut State| s.apply_object_action(action))
    };
    controls = controls.child(
        row()
            .gap(4.0)
            .child(tool("Back", Action::Reorder(StackMove::Backward)))
            .child(tool("Forward", Action::Reorder(StackMove::Forward)))
            .child(tool("Duplicate", Action::Duplicate)),
    );
    if selected >= 2 {
        controls = controls
            .child(
                row()
                    .gap(4.0)
                    .child(tool("Center X", Action::Arrange(Arrange::CenterX)))
                    .child(tool("Right", Action::Arrange(Arrange::Right))),
            )
            .child(
                row()
                    .gap(4.0)
                    .child(tool("Top", Action::Arrange(Arrange::Top)))
                    .child(tool("Center Y", Action::Arrange(Arrange::CenterY)))
                    .child(tool("Bottom", Action::Arrange(Arrange::Bottom))),
            );
    }
    if selected >= 3 {
        controls = controls.child(
            row()
                .gap(4.0)
                .child(tool("Space X", Action::Arrange(Arrange::SpaceX)))
                .child(tool("Space Y", Action::Arrange(Arrange::SpaceY))),
        );
    }
    controls
}
