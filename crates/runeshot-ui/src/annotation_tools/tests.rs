use super::*;
use runeshot_export::{PixelFormat, PixelSurface, Rgba8};

#[test]
fn cosmetic_effect_preview_matches_the_committed_region() {
    use runeshot_export::{PixelRect, flatten_document};
    let mut bytes = Vec::with_capacity(200 * 120 * 4);
    for y in 0..120 {
        for x in 0..200 {
            bytes.extend_from_slice(if (x + y) % 3 == 0 {
                &[255, 0, 72, 255]
            } else {
                &[18, 220, 80, 255]
            });
        }
    }
    let base = PixelSurface::from_bytes(200, 120, 800, PixelFormat::Rgba8, bytes).unwrap();
    let runtime = DocumentRuntime::new(
        DocumentId::new(),
        base,
        DipRect::from_xywh(0., 0., 200., 120.).unwrap(),
        1.,
    )
    .unwrap();
    let mut state = State::with_document_runtime(runtime, std::sync::mpsc::channel().0);
    for tool in [EditorTool::Blur, EditorTool::Pixelate] {
        state.activate_tool(tool);
        state.prepare_annotations();
        let d = draft(tool);
        let node = d.node(area()).unwrap();
        state.annotations.effect_snapshot = Some(std::sync::Arc::new(
            state.document_runtime().unwrap().render_snapshot(),
        ));
        state.annotations.draft = Some(d);
        state.preview_effect();
        let (rect, pixels) = state.annotations.effect_tile.clone().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pixels.size() == (0, 0) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.insert_annotation_node(node, "Apply effect"));
        let d = state.document_runtime().unwrap();
        let output = flatten_document(d.background().surface(), d.editor().document())
            .unwrap()
            .surface;
        let expected = output
            .crop(
                PixelRect::new(
                    rect.left() as u32,
                    rect.top() as u32,
                    rect.size().width() as u32,
                    rect.size().height() as u32,
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(pixels.rgba(), expected.bytes(), "{tool:?}");
    }
}

fn area() -> DocumentRect {
    DocumentRect::from_xywh(0., 0., 200., 120.).unwrap()
}
fn draft(tool: EditorTool) -> Draft {
    Draft {
        tool,
        start: point(80., 50.),
        end: point(30., 10.),
        options: Options::for_tool(tool),
        number: 12,
        shift: false,
        alt: false,
        grid: false,
        crop_drag: CropDrag::Create,
    }
}
#[test]
fn reverse_drags_preserve_corners_and_center_modifiers() {
    for tool in [
        EditorTool::Rectangle,
        EditorTool::RoundedRectangle,
        EditorTool::Ellipse,
    ] {
        let mut d = draft(tool);
        d.shift = true;
        d.alt = true;
        let node = d.node(area()).unwrap();
        let (NodeKind::Rectangle(s) | NodeKind::Ellipse(s)) = node.kind() else {
            panic!()
        };
        assert_eq!(
            s.bounds,
            DocumentRect::from_xywh(30., 0., 100., 100.).unwrap()
        );
        assert_eq!(
            s.style.corner_radius,
            if tool == EditorTool::RoundedRectangle {
                8.
            } else {
                0.
            }
        );
        d.end = d.start;
        assert!(d.node(area()).is_none());
    }
}
#[test]
fn line_constraint_uses_diagonal_and_empty_arrow_is_ignored() {
    let mut d = draft(EditorTool::Arrow);
    d.shift = true;
    let node = d.node(area()).unwrap();
    let NodeKind::Arrow(a) = node.kind() else {
        panic!()
    };
    assert_eq!(a.end_head, ArrowHead::Triangle);
    assert!(
        ((a.line.start.x() - a.line.end.x()) - (a.line.start.y() - a.line.end.y())).abs() < 1e-7
    );
    d.end = d.start;
    assert!(d.node(area()).is_none());
}

#[test]
fn changing_arrow_stroke_width_scales_the_head_in_both_directions() {
    let mut options = Options::for_tool(EditorTool::Arrow);
    options.head_size = 24.;
    options.set_stroke_width(9.);
    assert_eq!((options.width, options.head_size), (9., 72.));
    options.set_stroke_width(2.);
    assert_eq!((options.width, options.head_size), (2., 16.));
}

#[test]
fn diagonal_line_and_arrow_preview_use_stroke_segments_at_fractional_zoom() {
    use rune::shape::Op;
    for (tool, fill_count) in [(EditorTool::Line, 0), (EditorTool::Arrow, 1)] {
        let mut d = draft(tool);
        d.start = point(14.25, 16.25);
        d.end = point(112.75, 114.75);
        d.options.set_stroke_width(10.0);
        let node = d.node(area()).unwrap();
        let paths = runeshot_export::annotation_paths(&node).unwrap().unwrap();
        let preview = preview::annotation_shape(&paths, |p| p.map(|v| v * 0.71), 0.71);
        let Op::Stroke {
            points, width, cap, ..
        } = &preview.ops[0]
        else {
            panic!("expected an analytic stroke for the diagonal shaft");
        };
        assert_eq!(points.len(), 2);
        assert!((width - 7.1).abs() < 1e-5);
        assert_eq!(*cap, rune::LineCap::Round);
        assert_eq!(preview.ops.len(), 1 + fill_count);
    }
}

#[test]
fn vector_release_stays_visible_until_current_pixels_and_tracks_pending_undo_redo() {
    let base = PixelSurface::new(200, 120, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let pixels = Pixels::new();
    pixels.set(base.width(), base.height(), base.bytes().to_vec());
    let runtime = DocumentRuntime::new(
        DocumentId::new(),
        base,
        DipRect::from_xywh(0., 0., 200., 120.).unwrap(),
        1.,
    )
    .unwrap();
    let initial_token = runtime.operation_token();
    let mut state = State::with_document_runtime(runtime, std::sync::mpsc::channel().0);
    state.set_capture_pixels(pixels.clone());
    state.prepare_annotations();
    for tool in [EditorTool::Arrow, EditorTool::Step] {
        assert!(state.insert_annotation_node(draft(tool).node(area()).unwrap(), "Add annotation"));
    }
    let count = |state: &State| {
        let revision = state.document_runtime().unwrap().editor().revision();
        state
            .annotations
            .pending_previews
            .for_revision(state.displayed_document_revision(), revision)
            .len()
    };
    assert_eq!(count(&state), 2);
    state.set_document_preview_pixels(initial_token, pixels);
    assert_eq!(
        count(&state),
        2,
        "stale output cannot retire the pending paths"
    );
    state.undo();
    assert_eq!(count(&state), 1);
    state.redo();
    assert_eq!(count(&state), 2);

    let runtime = state.document_runtime().unwrap();
    let rendered = runeshot_export::flatten_document(
        runtime.background().surface(),
        runtime.editor().document(),
    )
    .unwrap()
    .surface;
    let exact = Pixels::new();
    exact.set(rendered.width(), rendered.height(), rendered.into_bytes());
    state.set_document_preview_pixels(runtime.operation_token(), exact);
    assert_eq!(count(&state), 0, "current output replaces both previews");
}
#[test]
fn regions_clip_source_and_secure_fill_is_opaque() {
    for tool in [EditorTool::Blur, EditorTool::Pixelate, EditorTool::Redact] {
        let mut d = draft(tool);
        d.end = point(300., 200.);
        d.options.opacity = 0.3;
        let node = d.node(area()).unwrap();
        let region = match node.kind() {
            NodeKind::Blur(b) => b.region.bounds,
            NodeKind::Pixelate(p) => p.region.bounds,
            NodeKind::SecureRedaction(r) => {
                assert_eq!(node.meta().opacity.get(), 1.);
                assert_eq!(r.fill.alpha(), 1.);
                r.region.bounds
            }
            _ => panic!(),
        };
        assert_eq!(
            region,
            DocumentRect::from_xywh(80., 50., 120., 70.).unwrap()
        );
    }
}
#[test]
fn crop_move_resizing_and_aspect_stay_inside_source() {
    let rect = DocumentRect::from_xywh(40., 30., 40., 20.).unwrap();
    let mut d = draft(EditorTool::Crop);
    d.crop_drag = crop_target(point(60., 40.), Some(rect), 2.);
    d.end = point(350., 280.);
    assert_eq!(
        d.crop(area(), None).unwrap(),
        DocumentRect::from_xywh(160., 100., 40., 20.).unwrap()
    );
    d.crop_drag = crop_target(point(80., 50.), Some(rect), 2.);
    d.end = point(180., 110.);
    let constrained = d.crop(area(), Some(1.)).unwrap();
    assert_eq!((constrained.left(), constrained.top()), (40., 30.));
    assert_eq!(constrained.size().width(), constrained.size().height());
}
#[test]
fn selected_shape_style_uses_history_and_preserves_its_node_id() {
    let base = PixelSurface::new(200, 120, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let runtime = DocumentRuntime::new(
        DocumentId::new(),
        base,
        DipRect::from_xywh(0., 0., 200., 120.).unwrap(),
        1.,
    )
    .unwrap();
    let mut state = State::with_document_runtime(runtime, std::sync::mpsc::channel().0);
    let original = draft(EditorTool::Rectangle).node(area()).unwrap();
    let id = original.id();
    assert!(state.insert_annotation_node(original.clone(), "Rectangle added"));
    state.activate_tool(EditorTool::Select);
    state
        .document_runtime
        .as_mut()
        .unwrap()
        .view_mut()
        .set_selected_nodes([id]);
    state.change_annotation_options(EditorTool::Rectangle, |o| {
        o.fill = Some(rgb([255, 0, 0]));
        o.width = 9.;
    });
    assert_eq!(state.undo_count(), 2);
    let select_options = state.annotation_options().unwrap().1;
    assert_eq!(select_options.width, 9.);
    assert_eq!(select_options.fill, Some(rgb([255, 0, 0])));
    state.undo();
    assert_eq!(
        state
            .document_runtime()
            .unwrap()
            .editor()
            .document()
            .node(id),
        Some(&original)
    );
}
