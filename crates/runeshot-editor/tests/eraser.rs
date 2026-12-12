use std::collections::BTreeSet;

use runeshot_domain::{DocumentPoint, DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, ColorProfile, Document, EditCommand, Editor, GroupNode, HistoryLimits,
    HistoryMerge, Node, NodeId, NodeKind, NodeLocation, Rgba, StrokeNode, StrokeSample,
    StrokeStyle, Transform2D,
};

fn point(x: f64, y: f64) -> DocumentPoint {
    DocumentPoint::new(x, y).unwrap()
}

fn stroke(points: &[(f64, f64)]) -> Node {
    Node::new(
        NodeId::new(),
        NodeKind::Stroke(StrokeNode {
            samples: points
                .iter()
                .map(|&(x, y)| StrokeSample::new(point(x, y), 1.0, 0.0, 0.0, 0).unwrap())
                .collect(),
            style: StrokeStyle::new(Rgba::new(0.1, 0.2, 0.3, 1.0).unwrap(), 2.0).unwrap(),
        }),
    )
}

fn group(nodes: Vec<Node>) -> Node {
    Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(nodes).unwrap()),
    )
}

fn scene(nodes: Vec<Node>) -> Editor {
    let size = DocumentSize::new(3840.0, 2160.0).unwrap();
    let doc = Document::new(
        Background::new("capture", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    for (index, node) in nodes.into_iter().enumerate() {
        editor.add_node(None, index, node).unwrap();
    }
    editor
}

#[test]
fn crossing_and_covered_strokes_resolve_against_the_original_order() {
    let bottom = stroke(&[(10.0, 20.0), (100.0, 20.0)]);
    let covered = stroke(&[(50.0, 10.0), (50.0, 30.0)]);
    let top = stroke(&[(50.0, 10.0), (50.0, 30.0)]);
    let top_id = top.id();
    let bottom_id = bottom.id();
    let editor = scene(vec![bottom, covered, top]);
    let d = editor.document();
    let crossing = point(50.0, 20.0);
    assert_eq!(
        d.eraser_hits(crossing, crossing, 0.0),
        BTreeSet::from([top_id])
    );
    assert_eq!(
        d.eraser_hits(point(0.0, 20.0), point(110.0, 20.0), 0.0),
        BTreeSet::from([bottom_id, top_id])
    );
    assert_eq!(
        d.eraser_hits(point(50.0, 0.0), point(50.0, 40.0), 0.0),
        BTreeSet::from([top_id])
    );
}

#[test]
fn hit_region_uses_transformed_paint_and_excludes_hidden_or_locked_ancestors() {
    let u = stroke(&[(1.0, 1.0), (1.0, 40.0), (41.0, 40.0), (41.0, 1.0)]);
    let target = u.id();
    let mut transformed = group(vec![u]);
    transformed.meta_mut().transform = Transform2D::new(0.0, 2.0, -2.0, 0.0, 100.0, 20.0).unwrap();
    let mut hidden = group(vec![stroke(&[(20.0, 60.0)])]);
    hidden.meta_mut().visible = false;
    let mut locked = group(vec![stroke(&[(20.0, 60.0)])]);
    locked.meta_mut().locked = true;
    let editor = scene(vec![transformed, locked, hidden]);
    let d = editor.document();
    assert_eq!(
        d.eraser_hits(point(15.0, 60.0), point(15.0, 60.0), 3.0),
        BTreeSet::from([target])
    );
    assert!(
        d.eraser_hits(point(14.9, 60.0), point(14.9, 60.0), 3.0)
            .is_empty()
    );
    assert!(
        d.eraser_hits(point(65.0, 60.0), point(60.0, 60.0), 3.0)
            .is_empty()
    );
}

#[test]
fn sparse_sweep_removes_dots_and_prunes_empty_groups_as_one_reversible_edit() {
    let keep = stroke(&[(16.0, 60.0)]);
    let a = stroke(&[(16.0, 20.0)]);
    let b = stroke(&[(48.0, 0.0), (48.0, 60.0)]);
    let c = stroke(&[(95.0, 20.0)]);
    let expected = BTreeSet::from([a.id(), b.id(), c.id()]);
    let keep_id = keep.id();
    let mut editor = scene(vec![a, group(vec![b, group(vec![c])]), keep]);
    let original = editor.document().clone();
    let ids = original.eraser_hits(point(-500.0, 20.0), point(500.0, 20.0), 0.0);
    assert_eq!(ids, expected);
    let command = original.erase_command(&ids).unwrap();
    let before = editor.stats().undo_commands;
    editor.execute(command, HistoryMerge::Never).unwrap();
    assert_eq!(editor.stats().undo_commands, before + 1);
    assert_eq!(editor.document().nodes().len(), 1);
    assert_eq!(editor.document().nodes()[0].id(), keep_id);
    editor.undo().unwrap();
    assert_eq!(editor.document(), &original);
    editor.redo().unwrap();
    assert_eq!(editor.document().nodes().len(), 1);
}

#[test]
fn crop_limits_gestures_and_empty_or_stale_commands_cannot_change_history() {
    let a = stroke(&[(20.0, 20.0)]);
    let b = stroke(&[(60.0, 20.0)]);
    let b_id = b.id();
    let mut editor = scene(vec![a, b.clone()]);
    editor
        .set_crop(
            DocumentRect::from_xywh(50.0, 0.0, 40.0, 50.0).unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    let d = editor.document();
    assert_eq!(
        d.eraser_hits(point(0.0, 20.0), point(100.0, 20.0), 0.0),
        BTreeSet::from([b_id])
    );
    assert!(
        d.eraser_hits(point(20.0, 20.0), point(20.0, 20.0), 0.0)
            .is_empty()
    );
    assert!(d.erase_command(&BTreeSet::new()).is_none());
    let before = d.clone();
    let history = editor.stats();
    let remove = EditCommand::Remove {
        location: NodeLocation {
            parent: None,
            index: 1,
        },
        node: b,
    };
    let invalid = EditCommand::Batch {
        commands: vec![remove.clone(), remove],
    };
    assert!(editor.execute(invalid, HistoryMerge::Never).is_err());
    assert_eq!(editor.document(), &before);
    assert_eq!(editor.stats(), history);
}

#[test]
fn affine_caps_and_outline_interiors_match_painted_geometry() {
    use runeshot_editor::{FillStyle, ShapeNode};
    let mut dot = stroke(&[(0.0, 0.0)]);
    let dot_id = dot.id();
    dot.meta_mut().transform = Transform2D::new(10.0, 0.0, 0.0, 2.0, 20.0, 20.0).unwrap();
    let shape = ShapeNode {
        bounds: DocumentRect::from_xywh(100.0, 100.0, 40.0, 40.0).unwrap(),
        style: FillStyle {
            fill: None,
            stroke: Some(StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 2.0).unwrap()),
            corner_radius: 12.0,
            corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
        },
    };
    let rect = Node::new(NodeId::new(), NodeKind::Rectangle(shape.clone()));
    let rect_id = rect.id();
    let mut oval = Node::new(NodeId::new(), NodeKind::Ellipse(shape));
    oval.meta_mut().transform = Transform2D::translation(80.0, 0.0).unwrap();
    let oval_id = oval.id();
    let editor = scene(vec![dot, rect, oval]);
    let d = editor.document();
    let pick = |x, y, tol| d.eraser_hits(point(x, y), point(x, y), tol);
    assert_eq!(pick(20.0, 24.0, 2.0), BTreeSet::from([dot_id]));
    assert!(pick(20.0, 24.1, 2.0).is_empty());
    assert_eq!(pick(29.0, 20.0, 0.0), BTreeSet::from([dot_id]));
    assert!(pick(120.0, 120.0, 2.0).is_empty());
    assert!(pick(101.0, 101.0, 1.0).is_empty());
    assert_eq!(pick(120.0, 100.0, 1.0), BTreeSet::from([rect_id]));
    assert!(pick(200.0, 120.0, 2.0).is_empty());
    assert_eq!(pick(200.0, 100.0, 1.0), BTreeSet::from([oval_id]));
}

#[test]
fn deleting_a_group_with_a_locked_descendant_preserves_the_group() {
    let mut protected = stroke(&[(50.0, 20.0)]);
    protected.meta_mut().locked = true;
    let parent = group(vec![stroke(&[(20.0, 20.0)]), protected]);
    let id = parent.id();
    let editor = scene(vec![parent]);
    assert!(
        editor
            .document()
            .delete_command(&BTreeSet::from([id]))
            .is_none()
    );
}

#[test]
fn dashed_line_and_shape_gaps_do_not_hide_lower_pencil_marks() {
    use runeshot_editor::{FillStyle, LineNode, ShapeNode, StrokePattern};
    let mut style = StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 2.0).unwrap();
    style.pattern = StrokePattern::Dash;
    let line = Node::new(
        NodeId::new(),
        NodeKind::Line(LineNode {
            start: point(10.0, 20.0),
            end: point(110.0, 20.0),
            style: style.clone(),
        }),
    );
    let shape = Node::new(
        NodeId::new(),
        NodeKind::Rectangle(ShapeNode {
            bounds: DocumentRect::from_xywh(10.0, 40.0, 100.0, 60.0).unwrap(),
            style: FillStyle {
                fill: None,
                stroke: Some(style),
                corner_radius: 0.0,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        }),
    );
    let mark = stroke(&[(18.0, 19.0), (18.0, 50.0)]);
    let id = mark.id();
    let editor = scene(vec![mark, line, shape]);
    for y in [20.0, 40.0] {
        assert_eq!(
            editor
                .document()
                .eraser_hits(point(18.0, y), point(18.0, y), 0.0),
            BTreeSet::from([id])
        );
    }
}

/// Run in release to separate geometry latency from UI input-to-present measurements.
#[test]
#[ignore = "explicit performance measurement"]
fn measure_4k_500_stroke_eraser_queries() {
    use std::hint::black_box;
    use std::time::{Duration, Instant};
    let mut editor = scene(vec![]);
    let commands = (0..500_u32)
        .enumerate()
        .map(|(index, i)| {
            let x = 4.0 + f64::from(i) * 7.0;
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index,
                },
                node: stroke(&[(x, 5.0), (x, 1040.0), (x + 0.5, 2150.0)]),
            }
        })
        .collect();
    editor
        .execute(EditCommand::Batch { commands }, HistoryMerge::Never)
        .unwrap();
    let mut samples = Vec::new();
    for n in 0..200 {
        let y = 100.0 + f64::from(n) * 8.0;
        let start = Instant::now();
        let hits = black_box(
            editor
                .document()
                .eraser_hits(point(0.0, y), point(3839.0, y), 2.0),
        );
        samples.push(start.elapsed());
        assert_eq!(hits.len(), 500);
    }
    samples.sort_unstable();
    let p95 = samples[189];
    println!(
        "4K/500-stroke analytical full-width eraser sweep: p95 {p95:?}, max {:?} (200 sweeps)",
        samples[199]
    );
    assert!(
        p95 < Duration::from_millis(16),
        "geometry alone exceeded the frame budget"
    );
}
