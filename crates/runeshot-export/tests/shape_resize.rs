use std::collections::BTreeSet;

use runeshot_domain::{DocumentPoint, DocumentRect, DocumentSize};
use runeshot_editor::{
    ArrowHead, ArrowNode, Background, ColorProfile, CornerRadiusPlacement, Document, Editor,
    FillStyle, GroupNode, HistoryLimits, HistoryMerge, LineCap, LineNode, Node, NodeId, NodeKind,
    Rgba, ShapeNode, StrokePattern, StrokeStyle, Transform2D,
};
use runeshot_export::{
    PixelFormat, PixelRect, PixelSurface, Rgba8, annotation_bounds, annotation_paths,
    flatten_document, flatten_region_excluding,
};

fn scene(node: Node) -> (Editor, PixelSurface) {
    let size = DocumentSize::new(120.0, 100.0).unwrap();
    let document = Document::new(
        Background::new("resize", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(document, HistoryLimits::default()).unwrap();
    editor.add_node(None, 0, node).unwrap();
    let pixels = PixelSurface::new(120, 100, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    (editor, pixels)
}

fn point(x: f64, y: f64) -> DocumentPoint {
    DocumentPoint::new(x, y).unwrap()
}

fn stroke() -> StrokeStyle {
    StrokeStyle::new(Rgba::new(0.0, 0.0, 1.0, 1.0).unwrap(), 4.0).unwrap()
}

#[test]
fn corner_radius_rounds_each_requested_edge_of_a_thick_border() {
    for (placement, outer_square, inner_round) in [
        (CornerRadiusPlacement::Both, false, true),
        (CornerRadiusPlacement::Outside, false, false),
        (CornerRadiusPlacement::Inside, true, true),
    ] {
        let mut style = stroke();
        style.width = 20.0;
        let id = NodeId::new();
        let (editor, source) = scene(Node::new(
            id,
            NodeKind::Rectangle(ShapeNode {
                bounds: DocumentRect::from_xywh(35.0, 35.0, 55.0, 49.0).unwrap(),
                style: FillStyle {
                    fill: None,
                    stroke: Some(style),
                    corner_radius: 14.0,
                    corner_radius_placement: placement,
                },
            }),
        ));
        let document = editor.document();
        let output = flatten_document(&source, document).unwrap().surface;
        for (x, y, painted) in [
            (26, 26, outer_square),
            (45, 45, inner_round),
            (60, 60, false),
        ] {
            let at = point(f64::from(x) + 0.5, f64::from(y) + 0.5);
            assert_eq!(
                output.pixel(x, y).unwrap().alpha,
                if painted { 255 } else { 0 },
                "{placement:?} at {at:?}"
            );
            assert_eq!(
                document.eraser_hits(at, at, 0.0).contains(&id),
                painted,
                "{placement:?} at {at:?}"
            );
        }
        for y in 25..45 {
            assert_eq!(output.pixel(60, y).unwrap().alpha, 255);
        }
        let tile = PixelRect::new(23, 24, 42, 44).unwrap();
        assert!(
            flatten_region_excluding(&source, document, tile, &BTreeSet::new()).unwrap()
                == output.crop(tile).unwrap()
        );
    }
}

#[test]
fn both_rounded_edges_keep_the_stroke_thickness_through_the_corner() {
    let mut style = stroke();
    style.width = 36.0;
    let shape = ShapeNode {
        bounds: DocumentRect::from_xywh(25.0, 30.0, 165.0, 120.0).unwrap(),
        style: FillStyle {
            fill: None,
            stroke: Some(style),
            corner_radius: 55.0,
            corner_radius_placement: CornerRadiusPlacement::Both,
        },
    };
    let border = shape
        .rounded_border(Transform2D::IDENTITY)
        .unwrap()
        .unwrap();
    assert_eq!(border.outer.len(), border.inner.len());
    for (outer, inner) in border.outer.iter().zip(&border.inner) {
        let thickness = (outer.x() - inner.x()).hypot(outer.y() - inner.y());
        assert!((thickness - 36.0).abs() < 1e-8, "thickness: {thickness}");
    }
}

#[test]
fn patterned_rounded_borders_keep_clickable_marks_and_clear_gaps() {
    for pattern in [StrokePattern::Dash, StrokePattern::Dot] {
        let mut style = stroke();
        style.pattern = pattern;
        style.width = 6.0;
        let id = NodeId::new();
        let (editor, source) = scene(Node::new(
            id,
            NodeKind::Rectangle(ShapeNode {
                bounds: DocumentRect::from_xywh(20.0, 30.0, 80.0, 45.0).unwrap(),
                style: FillStyle {
                    fill: None,
                    stroke: Some(style),
                    corner_radius: 12.0,
                    corner_radius_placement: CornerRadiusPlacement::Both,
                },
            }),
        ));
        let doc = editor.document();
        let output = flatten_document(&source, doc).unwrap().surface;
        let mut counts = [0, 0];
        for x in 34..86 {
            let alpha = output.pixel(x, 30).unwrap().alpha;
            if alpha == 0 || alpha == 255 {
                let at = point(f64::from(x) + 0.5, 30.5);
                assert_eq!(
                    doc.eraser_hits(at, at, 0.0).contains(&id),
                    alpha == 255,
                    "{pattern:?} at {at:?}"
                );
                counts[usize::from(alpha > 0)] += 1;
            }
        }
        assert!(
            counts.into_iter().all(|count| count > 4),
            "{pattern:?}: {counts:?}"
        );
    }
}

#[test]
fn zero_radius_has_square_outer_corners_on_a_thick_outline() {
    for radius in [0.0, 6.0] {
        let mut style = stroke();
        style.width = 20.0;
        let id = NodeId::new();
        let (editor, source) = scene(Node::new(
            id,
            NodeKind::Rectangle(ShapeNode {
                bounds: DocumentRect::from_xywh(25.0, 25.0, 60.0, 45.0).unwrap(),
                style: FillStyle {
                    fill: None,
                    stroke: Some(style),
                    corner_radius: radius,
                    corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
                },
            }),
        ));
        let document = editor.document();
        let output = flatten_document(&source, document).unwrap().surface;
        let square = radius == 0.0;
        let corner = point(15.5, 15.5);
        assert_eq!(
            output.pixel(15, 15).unwrap().alpha,
            if square { 255 } else { 0 }
        );
        assert_eq!(document.hit_test(corner, 0.0), square.then_some(id));
        assert_eq!(
            document.eraser_hits(corner, corner, 0.0).contains(&id),
            square
        );
        assert_eq!(output.pixel(55, 16).unwrap().alpha, 255);
        assert_eq!(output.pixel(55, 45).unwrap().alpha, 0);
    }
}

#[test]
fn shape_resize_keeps_stroke_width_on_both_axes() {
    for (ellipse, radius) in [(false, 0.0), (false, 6.0), (true, 0.0)] {
        let shape = ShapeNode {
            bounds: DocumentRect::from_xywh(20.0, 20.0, 24.0, 24.0).unwrap(),
            style: FillStyle {
                fill: None,
                stroke: Some(stroke()),
                corner_radius: radius,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        };
        let kind = if ellipse {
            NodeKind::Ellipse(shape)
        } else {
            NodeKind::Rectangle(shape)
        };
        let id = NodeId::new();
        let (mut editor, source) = scene(Node::new(id, kind.clone()));
        let command = editor
            .document()
            .transform_selection(
                &BTreeSet::from([id]),
                Transform2D::new(2.0, 0.0, 0.0, 0.5, 0.0, 20.0).unwrap(),
            )
            .unwrap();
        editor.execute(command, HistoryMerge::Never).unwrap();
        let document = editor.document();
        let resized = document.node(id).unwrap();
        assert_eq!(resized.kind(), &kind);

        let preview_bounds = annotation_paths(resized)
            .unwrap()
            .unwrap()
            .bounds(Transform2D::IDENTITY)
            .unwrap();
        let painted_bounds = annotation_bounds(resized, Transform2D::IDENTITY).unwrap();
        assert_eq!(preview_bounds, painted_bounds);
        let out = flatten_document(&source, document).unwrap().surface;
        let alpha = |x, y| out.pixel(x, y).unwrap().alpha;
        for x in 38..42 {
            assert!(alpha(x, 36) > 200, "left side at x={x}, ellipse={ellipse}");
        }
        assert_eq!(alpha(37, 36), 0);
        assert_eq!(alpha(43, 36), 0);
        for y in 28..32 {
            assert!(alpha(64, y) > 200, "top side at y={y}, ellipse={ellipse}");
        }
        assert_eq!(alpha(64, 27), 0);
        assert_eq!(alpha(64, 33), 0);

        let tile = PixelRect::new(36, 24, 58, 24).unwrap();
        let preview = flatten_region_excluding(&source, document, tile, &BTreeSet::new()).unwrap();
        assert!(
            preview == out.crop(tile).unwrap(),
            "tile paint differs for ellipse={ellipse}, radius={radius}"
        );
        let outer_stroke = point(64.0, 28.5);
        assert_eq!(document.hit_test(outer_stroke, 0.0), Some(id));
        assert_eq!(
            document.eraser_hits(outer_stroke, outer_stroke, 0.0),
            BTreeSet::from([id])
        );
    }
}

#[test]
fn line_dashes_and_arrow_strokes_stay_document_sized_inside_resized_group() {
    for arrow in [false, true] {
        let mut style = stroke();
        if !arrow {
            style.cap = LineCap::Butt;
            style.pattern = StrokePattern::Dash;
        }
        let line = LineNode {
            start: point(10.0, 32.0),
            end: point(42.0, 32.0),
            style,
        };
        let kind = if arrow {
            NodeKind::Arrow(ArrowNode {
                line,
                head_size: 12.0,
                start_head: ArrowHead::None,
                end_head: ArrowHead::Triangle,
            })
        } else {
            NodeKind::Line(line)
        };
        let id = NodeId::new();
        let mut group = Node::new(
            NodeId::new(),
            NodeKind::Group(GroupNode::new(vec![Node::new(id, kind)]).unwrap()),
        );
        group.meta_mut().transform = Transform2D::new(2.0, 0.0, 0.0, 3.0, 0.0, -64.0).unwrap();
        let (editor, source) = scene(group);
        let out = flatten_document(&source, editor.document())
            .unwrap()
            .surface;
        let alpha = |x, y| out.pixel(x, y).unwrap().alpha;
        assert_eq!(alpha(25, 29), 0);
        assert_eq!(alpha(25, 30), 255);
        assert_eq!(alpha(25, 33), 255);
        assert_eq!(alpha(25, 34), 0);
        if arrow {
            assert!(alpha(82, 32) > 100, "head reaches its transformed endpoint");
            assert_eq!(alpha(76, 40), 0, "head retains its shape and size");
        } else {
            assert_eq!(alpha(31, 32), 255);
            assert_eq!(alpha(32, 32), 0);
            assert_eq!(alpha(40, 32), 255);
        }
        assert_eq!(editor.document().hit_test(point(25.0, 33.5), 0.0), Some(id));
        assert_eq!(editor.document().hit_test(point(25.0, 34.5), 0.0), None);
    }
}

#[test]
fn numeric_group_resize_sets_each_dimension_and_keeps_the_anchor() {
    let arrow = Node::new(
        NodeId::new(),
        NodeKind::Arrow(ArrowNode {
            line: LineNode {
                start: point(10.0, 20.0),
                end: point(48.0, 71.0),
                style: stroke(),
            },
            head_size: 16.0,
            start_head: ArrowHead::Circle,
            end_head: ArrowHead::Triangle,
        }),
    );
    let id = NodeId::new();
    let mut group = Node::new(id, NodeKind::Group(GroupNode::new(vec![arrow]).unwrap()));
    group.meta_mut().transform = Transform2D::new(1.5, 0.0, 0.0, 0.7, 0.0, 12.0).unwrap();
    let (mut editor, _) = scene(group);
    let selection = BTreeSet::from([id]);
    for (width, size) in [(true, 85.0), (false, 31.0)] {
        let document = editor.document();
        let previous = document.world_bounds(id).unwrap();
        let matrix = document
            .resize_selection_transform(&selection, width, size)
            .unwrap();
        let preview = document
            .transformed_node_bounds(document.node(id).unwrap(), matrix)
            .unwrap();
        let command = document.transform_selection(&selection, matrix).unwrap();
        editor.execute(command, HistoryMerge::Never).unwrap();
        let actual = editor.document().world_bounds(id).unwrap();
        let dimension = if width {
            actual.size().width()
        } else {
            actual.size().height()
        };
        assert_eq!(preview, actual);
        assert!((actual.left() - previous.left()).abs() < 1e-6);
        assert!((actual.top() - previous.top()).abs() < 1e-6);
        assert!((dimension - size).abs() < 1e-6);
    }
}
