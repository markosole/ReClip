use super::*;
use runeshot_editor::{HistoryRevision, Transform2D};
use runeshot_export::{
    AnnotationPathSegment, AnnotationPaths, TextBoxMetrics, annotation_bounds, annotation_paths,
    canvas_can_expand, include_canvas_bounds, text_box_metrics,
};

/// Vector nodes appended since the last published raster, in their paint order.
#[derive(Debug, Default)]
pub(super) struct PendingPreviews {
    base: HistoryRevision,
    edits: Vec<(HistoryRevision, AnnotationPaths)>,
}

impl PendingPreviews {
    pub(super) fn push(
        &mut self,
        before: HistoryRevision,
        after: HistoryRevision,
        paths: AnnotationPaths,
    ) {
        if let Some(index) = self
            .edits
            .iter()
            .position(|(revision, _)| *revision == before)
        {
            self.edits.truncate(index + 1);
        } else {
            self.edits.clear();
            self.base = before;
        }
        self.edits.push((after, paths));
    }

    pub(super) fn for_revision(
        &self,
        displayed: Option<HistoryRevision>,
        current: HistoryRevision,
    ) -> &[(HistoryRevision, AnnotationPaths)] {
        if displayed == Some(self.base)
            && let Some(index) = self
                .edits
                .iter()
                .position(|(revision, _)| *revision == current)
        {
            return &self.edits[..=index];
        }
        &[]
    }
}

fn frame(canvas: &CanvasTransform, r: DocumentRect) -> (f32, f32, f32, f32) {
    let r = canvas.document_rect_to_viewport(r);
    (
        ui_scalar(r.left() - canvas.viewport().left()),
        ui_scalar(r.top() - canvas.viewport().top()),
        ui_scalar(r.size().width()),
        ui_scalar(r.size().height()),
    )
}

pub(super) fn vector_preview(
    canvas: &CanvasTransform,
    paths: &AnnotationPaths,
    crop: DocumentRect,
) -> Option<El> {
    let (x, y, w, h) = frame(canvas, crop.intersection(canvas.viewport_document_rect())?);
    let map = |p: [f32; 2]| {
        let v = canvas.document_to_viewport(point(f64::from(p[0]), f64::from(p[1])));
        [
            ui_scalar(v.x() - canvas.viewport().left()) - x,
            ui_scalar(v.y() - canvas.viewport().top()) - y,
        ]
    };
    Some(
        rune::canvas(annotation_shape(paths, map, ui_scalar(canvas.dip_scale())))
            .absolute(x, y)
            .size(w, h)
            .clip_rounded(0.)
            .layer_opacity(paths.opacity)
            .instant_changes()
            .a11y_hidden(),
    )
}

pub(super) fn annotation_shape(
    paths: &AnnotationPaths,
    map: impl Fn([f32; 2]) -> [f32; 2],
    scale: f32,
) -> rune::Shape {
    let mut shape = rune::Shape::new();
    if let Some(stroke) = &paths.stroke {
        // The segment primitive covers a straight shaft analytically. A triangulated
        // outline can produce nearly collinear triangles on long diagonals.
        let dx = stroke.end.x() - stroke.start.x();
        let dy = stroke.end.y() - stroke.start.y();
        let length = dx.hypot(dy);
        let at = |distance: f64| {
            map([
                ui_scalar(stroke.start.x() + dx * (distance / length)),
                ui_scalar(stroke.start.y() + dy * (distance / length)),
            ])
        };
        let style = &stroke.style;
        let round = style.cap == LineCap::Round || style.pattern == StrokePattern::Dot;
        let cap = if round {
            rune::LineCap::Round
        } else {
            rune::LineCap::Butt
        };
        let extension = if style.cap == LineCap::Square && !round {
            style.width * 0.5
        } else {
            0.0
        };
        for (start, end) in style.pattern.painted_spans(style.width, 0.0, length) {
            shape = shape.line(
                at(start - extension),
                at(end + extension),
                ui_scalar(style.width) * scale,
                cap,
                ink(style.color),
            );
        }
    }
    paths.layers.iter().fold(shape, |shape, (path, color)| {
        let outline = path
            .segments()
            .fold(rune::Path::new(), |path, segment| match segment {
                AnnotationPathSegment::MoveTo(p) => path.move_to(map([p.x, p.y])),
                AnnotationPathSegment::LineTo(p) => path.line_to(map([p.x, p.y])),
                AnnotationPathSegment::QuadTo(a, b) => {
                    path.quad_to(map([a.x, a.y]), map([b.x, b.y]))
                }
                AnnotationPathSegment::CubicTo(a, b, c) => {
                    path.cubic_to(map([a.x, a.y]), map([b.x, b.y]), map([c.x, c.y]))
                }
                AnnotationPathSegment::Close => path.close(),
            });
        shape.fill_path(&outline, ink(*color))
    })
}

fn outline_frame(canvas: &CanvasTransform, r: DocumentRect, color: Color) -> El {
    let (x, y, w, h) = frame(canvas, r);
    el().absolute(x, y)
        .size(w, h)
        .border(1., color)
        .instant_changes()
        .a11y_hidden()
}
fn crop_frame(canvas: &CanvasTransform, r: DocumentRect, palette: &Palette) -> El {
    let (x, y, w, h) = frame(canvas, r);
    let mut box_ = el()
        .absolute(x, y)
        .size(w, h)
        .border(1., palette.accent)
        .a11y_hidden();
    for part in [1. / 3., 2. / 3.] {
        box_ = box_
            .child(
                el().absolute(w * part, 0.)
                    .size(1., h)
                    .fill(palette.control_text.alpha(0.5)),
            )
            .child(
                el().absolute(0., h * part)
                    .size(w, 1.)
                    .fill(palette.control_text.alpha(0.5)),
            );
    }
    for (i, (a, b)) in [
        (0., 0.),
        (0.5, 0.),
        (1., 0.),
        (1., 0.5),
        (1., 1.),
        (0.5, 1.),
        (0., 1.),
        (0., 0.5),
    ]
    .into_iter()
    .enumerate()
    {
        box_ = box_.child(
            el().key(format!("crop-handle-{i}"))
                .absolute(w * a - 3., h * b - 3.)
                .size(6., 6.)
                .fill(palette.control_text)
                .border(1., palette.accent),
        );
    }
    box_
}
impl State {
    pub(crate) fn live_canvas_bounds(&self, runtime: &DocumentRuntime) -> DocumentRect {
        let bounds = runtime.canvas_bounds();
        let doc = runtime.editor().document();
        if !canvas_can_expand(doc) {
            return bounds;
        }
        let mut expanded = self.live_ink_bounds(bounds);
        let canvas = runtime.view().canvas();
        if let Some(draft) = self.annotations.draft.as_ref()
            && let Some(node) = draft.node(canvas.viewport_document_rect())
            && let Ok(Some(painted)) =
                annotation_bounds(&node, runeshot_editor::Transform2D::IDENTITY)
            && let Ok(next) = include_canvas_bounds(expanded, painted)
        {
            expanded = next;
        }
        self.live_text_bounds(runtime, expanded)
    }

    pub(crate) fn live_text_bounds(
        &self,
        runtime: &DocumentRuntime,
        mut expanded: DocumentRect,
    ) -> DocumentRect {
        if self.annotations.owner == Some(runtime.id())
            && canvas_can_expand(runtime.editor().document())
            && let Some(layout) = if self.annotations.text_auto {
                self.text_box_layout().map(|(layout, _)| layout)
            } else {
                self.annotations.text_bounds
            }
            && let Ok(next) = include_canvas_bounds(
                expanded,
                self.text_world_transform(runtime).map_rect(layout),
            )
        {
            expanded = next;
        }
        expanded
    }

    fn text_world_transform(&self, runtime: &DocumentRuntime) -> Transform2D {
        self.annotations
            .editing_node
            .and_then(|id| runtime.editor().document().world_transform(id))
            .unwrap_or(Transform2D::IDENTITY)
    }

    fn text_box_layout(&self) -> Option<(DocumentRect, TextBoxMetrics)> {
        let bounds = self.annotations.text_bounds?;
        let options = self.annotations.text_options.as_ref()?;
        let auto_width = self.annotations.text_auto;
        let edit = &self.annotations.text_edit;
        let display = edit.preedit().is_some().then(|| edit.display().0);
        let value = display.as_deref().unwrap_or(&edit.text);
        let style = options.text_style();
        let fixed_size = (!auto_width).then_some(bounds.size());
        let metrics = text_box_metrics(
            if value.is_empty() { " " } else { value },
            &style,
            fixed_size,
        )
        .or_else(|_| text_box_metrics(" ", &style, fixed_size))
        .ok()?;
        let bounds = if auto_width {
            DocumentRect::from_xywh(
                bounds.left(),
                bounds.top(),
                metrics.width.ceil().max(if value.is_empty() {
                    options.font_size
                } else {
                    1.0
                }),
                metrics.height.ceil().max(1.0),
            )
            .ok()?
        } else {
            bounds
        };
        Some((bounds, metrics))
    }

    pub(crate) fn annotation_overlay(&self, palette: &Palette) -> Option<El> {
        let runtime = self.document_runtime()?;
        let overlay = el()
            .key("annotation-overlays")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .instant_changes();
        if self.annotations.owner != Some(runtime.id()) {
            return Some(overlay);
        }
        let canvas = runtime.view().canvas();
        let committed = self.annotations.pending_previews.for_revision(
            self.displayed_document_revision(),
            runtime.editor().revision(),
        );
        let draft = self.annotation_draft_overlay(palette);
        Some(
            overlay
                .children(committed.iter().filter_map(|(revision, paths)| {
                    vector_preview(canvas, paths, runtime.canvas_bounds())
                        .map(|node| node.key(format!("annotation-pending-{}", revision.get())))
                }))
                .children(draft),
        )
    }

    pub(crate) fn annotation_text_input(&self, palette: &Palette) -> Option<El> {
        let runtime = self.document_runtime()?;
        if self.annotations.owner != Some(runtime.id()) {
            return None;
        }
        let canvas = runtime.view().canvas();
        let (r, metrics) = self.text_box_layout()?;
        let o = self.annotations.text_options.as_ref()?;
        let world = self.text_world_transform(runtime);
        let viewport_point = |x, y| {
            canvas.document_to_viewport(world.apply(DocumentPoint::new(x, y).expect("text bounds")))
        };
        let origin = viewport_point(r.left(), r.top());
        let end = viewport_point(r.right(), r.top());
        let bottom = viewport_point(r.left(), r.bottom());
        let dx = end.x() - origin.x();
        let dy = end.y() - origin.y();
        let width = dx.hypot(dy);
        let height =
            (dx * (bottom.y() - origin.y()) - dy * (bottom.x() - origin.x())).abs() / width;
        // Rune paints native editable text at a uniform scale. Use the smaller axis for
        // previously stretched text so its editor, including the caret, fits the frame.
        let scale = (width / r.size().width()).min(height / r.size().height());
        let font_size = ui_scalar(metrics.font_size * scale);
        // The document stores a multiplier and Rune expects an absolute line height.
        let line_height = font_size * ui_scalar(o.line_height);
        let mut font = TextStyle::new(font_size, if o.bold { 700. } else { 400. })
            .lh(line_height)
            .family(rune::tok::Family::Named(match o.font_family.as_str() {
                "Georgia" => "Georgia",
                "Consolas" => "Consolas",
                _ => "Segoe UI",
            }));
        if o.italic {
            font = font.italic();
        }
        let edit = &self.annotations.text_edit;
        let extra_width = (width - r.size().width() * scale).max(0.0);
        let (offset, align) = match o.align {
            TextAlign::Start => (0.0, Align::Start),
            TextAlign::Center => (extra_width * 0.5, Align::Center),
            TextAlign::End => (extra_width, Align::End),
        };
        let mut input = rune::text_input(edit, font)
            .key("annotation-text-input")
            .label("Annotation text")
            .absolute(0.0, 0.0)
            .size(ui_scalar(width), ui_scalar(height))
            .clip_soft(0.0)
            .pl(ui_scalar(metrics.inset_x * scale + offset))
            .pr(ui_scalar(metrics.inset_x * scale + extra_width - offset))
            .pt(ui_scalar(metrics.inset_top * scale))
            .instant_changes()
            .color(ink(o.color))
            .align(align)
            .autofocus()
            .on_edit(|s: &mut State| &mut s.annotations.text_edit)
            .on_input_key(State::handle_annotation_text_key)
            .on_focus_change(|s: &mut State, focused, tx| {
                if !focused {
                    s.finish_text();
                    tx.instant();
                }
            });
        if self.annotations.text_auto {
            input = input.nowrap();
        }
        let handle = el()
            .key("annotation-text-resize")
            .label("Resize text box")
            .absolute(ui_scalar(width) - 4.0, ui_scalar(height) - 4.0)
            .size(8.0, 8.0)
            .fill(palette.control_text)
            .border(1.0, palette.accent)
            .cursor(Cursor::ResizeNwse)
            .preserve_focus_on_press(true)
            .instant_changes()
            .on_drag(move |s: &mut State, drag, tx| s.resize_inline_text(r, drag, tx));
        let mut frame = el()
            .key("annotation-text-frame")
            .absolute(
                ui_scalar(origin.x() - canvas.viewport().left()),
                ui_scalar(origin.y() - canvas.viewport().top()),
            )
            .size(ui_scalar(width), ui_scalar(height))
            .origin(0., 0.)
            .rotate(ui_scalar(dy.atan2(dx)))
            .instant_changes()
            .border(1., palette.accent)
            .child(input)
            .child(handle);
        // Switch the old raster and editor together. Drawing the editor before the
        // hidden-node preview is ready would place two copies of the text on the canvas.
        if let Some(underlay) = self.text_underlay() {
            frame = frame.live_opacity(&underlay.ready);
        }
        Some(frame)
    }

    fn handle_annotation_text_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.annotations.text_edit.preedit().is_some() {
            return false;
        }
        match event.key {
            Key::Escape => {
                self.cancel_annotation_drag();
            }
            Key::Enter if !event.mods.shift => {
                self.finish_text();
            }
            _ => return false,
        }
        tx.focus("capture-canvas", true);
        tx.instant();
        true
    }

    fn resize_inline_text(&mut self, displayed: DocumentRect, drag: &Drag, tx: &mut Tx) {
        let Some(original) = self.annotations.text_bounds else {
            return;
        };
        if drag.phase == Phase::Down {
            self.annotations.text_resize = Some(TextResizeDrag {
                original,
                displayed,
                auto_width: self.annotations.text_auto,
            });
            return;
        }
        let Some(resize) = self.annotations.text_resize.as_ref() else {
            return;
        };
        if drag.cancelled() || (drag.dx == 0.0 && drag.dy == 0.0) {
            self.annotations.text_bounds = Some(resize.original);
            self.annotations.text_auto = resize.auto_width;
        } else {
            let Some(runtime) = self.document_runtime() else {
                return;
            };
            let Some(inverse) = self.text_world_transform(runtime).inverse() else {
                return;
            };
            let scale = runtime.view().canvas().dip_scale();
            let dx = f64::from(drag.dx) / scale;
            let dy = f64::from(drag.dy) / scale;
            let delta = [
                inverse.m11 * dx + inverse.m21 * dy,
                inverse.m12 * dx + inverse.m22 * dy,
            ];
            let bounds = resize.displayed;
            let (mut width, mut height) = (bounds.size().width(), bounds.size().height());
            if tx.mods().shift {
                let scale = object_editing::proportional_text_scale(
                    bounds,
                    1,
                    1,
                    delta,
                    self.text_shift_resize_step(),
                )
                .max(width.recip().max(height.recip()));
                width *= scale;
                height *= scale;
            } else {
                width += delta[0];
                height += delta[1];
            }
            if let Ok(bounds) = DocumentRect::from_xywh(
                bounds.left(),
                bounds.top(),
                width.max(1.0),
                height.max(1.0),
            ) {
                self.annotations.text_bounds = Some(bounds);
                self.annotations.text_auto = false;
            }
        }
        if drag.phase == Phase::Up {
            self.annotations.text_resize = None;
        }
        tx.instant();
    }

    fn annotation_draft_overlay(&self, palette: &Palette) -> Option<El> {
        let runtime = self.document_runtime()?;
        let canvas = runtime.view().canvas();
        let doc = runtime.editor().document();
        let area = if self.active_editor_tool() == EditorTool::Crop {
            DocumentRect::from_xywh(
                0.,
                0.,
                doc.canvas_size().width(),
                doc.canvas_size().height(),
            )
            .ok()?
        } else {
            doc.crop()
        };
        if self.active_editor_tool() == EditorTool::Crop {
            let rect = self
                .annotations
                .draft
                .as_ref()
                .and_then(|d| d.crop(area, self.annotations.aspect))
                .or(self.annotations.pending_crop)?;
            return Some(crop_frame(canvas, rect, palette));
        }
        let d = self.annotations.draft.as_ref()?;
        if matches!(
            d.tool,
            EditorTool::Line
                | EditorTool::Arrow
                | EditorTool::Rectangle
                | EditorTool::RoundedRectangle
                | EditorTool::Ellipse
                | EditorTool::Step
        ) {
            let area = if canvas_can_expand(doc) {
                canvas.viewport_document_rect()
            } else {
                area
            };
            let paths = annotation_paths(&d.node(area)?).ok()??;
            return vector_preview(canvas, &paths, area)
                .map(|preview| preview.key("annotation-draft"));
        }

        let (a, b) = d.endpoints();
        let rect = bounds(a, b)?.intersection(area)?;
        let mut preview = el()
            .key("annotation-draft")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .instant_changes()
            .a11y_hidden();
        if d.tool == EditorTool::Redact {
            let (x, y, w, h) = frame(canvas, rect);
            return Some(preview.child(el().absolute(x, y).size(w, h).fill(ink(d.options.color))));
        }
        if let Some((r, pixels)) = &self.annotations.effect_tile {
            let (x, y, w, h) = frame(canvas, *r);
            preview = preview.child(
                el().absolute(x, y)
                    .size(w, h)
                    .pixels_fit(pixels, SurfaceFit::Fill),
            );
        }
        Some(preview.child(outline_frame(canvas, rect, palette.accent)))
    }
}
