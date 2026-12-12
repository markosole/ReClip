use runeshot_domain::{DocumentPoint, DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, ColorProfile, Document, Editor, EffectRegion, FillStyle, HistoryLimits,
    HistoryMerge, Node, NodeId, NodeKind, Rgba, SecureRedactionNode, ShapeNode, Transform2D,
};

fn color(alpha: f32) -> Rgba {
    Rgba::new(0.2, 0.5, 0.9, alpha).unwrap()
}

#[test]
fn selection_group_ungroup_and_duplicates_keep_world_geometry_and_history() {
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    let [a, b, c] = [NodeId::new(), NodeId::new(), NodeId::new()];
    for (index, id) in [a, b, c].into_iter().enumerate() {
        editor
            .add_node(
                None,
                index,
                rectangle(
                    id,
                    20.0 * f64::from(u32::try_from(index).unwrap()),
                    20.0,
                    10.0,
                    12.0,
                ),
            )
            .unwrap();
    }
    let original = editor.document().clone();
    let (group, group_id) = editor
        .document()
        .group_selection(&[a, c].into_iter().collect())
        .unwrap();
    editor.execute(group, HistoryMerge::Never).unwrap();
    assert_eq!(
        editor
            .document()
            .nodes()
            .iter()
            .map(Node::id)
            .collect::<Vec<_>>(),
        [b, group_id]
    );
    editor.undo().unwrap();
    assert_eq!(*editor.document(), original);
    editor.redo().unwrap();
    let group_set = [group_id].into_iter().collect();
    let transform = Transform2D::new(0.0, 1.0, -1.0, 0.0, 80.0, 40.0).unwrap();
    editor
        .execute(
            editor
                .document()
                .transform_selection(&group_set, transform)
                .unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    let (dupe, copies) = editor
        .document()
        .duplicate_selection(&group_set, (8.0, 8.0))
        .unwrap();
    editor.execute(dupe, HistoryMerge::Never).unwrap();
    let NodeKind::Group(g) = editor.document().node(copies[0]).unwrap().kind() else {
        panic!("group expected");
    };
    assert!(
        g.children()
            .iter()
            .all(|node| node.id() != a && node.id() != c)
    );
    let copy = editor.document().world_bounds(copies[0]).unwrap();
    let source = editor.document().world_bounds(group_id).unwrap();
    assert_eq!(copy.left() - source.left(), 8.0);
    assert_eq!(copy.top() - source.top(), 8.0);
    let grouped = editor.document().clone();
    let before = editor.document().world_bounds(a).unwrap();
    let (ungroup, children) = editor.document().ungroup_selection(group_id).unwrap();
    assert_eq!(children, [a, c]);
    editor.execute(ungroup, HistoryMerge::Never).unwrap();
    assert_eq!(editor.document().world_bounds(a).unwrap(), before);
    editor.undo().unwrap();
    assert_eq!(*editor.document(), grouped);
}

#[test]
fn marquee_lock_nudge_arrange_and_stacking_use_document_space() {
    use runeshot_editor::{Arrange, StackMove};
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    let [a, b, c] = [NodeId::new(), NodeId::new(), NodeId::new()];
    for (idx, (id, x, y)) in [(a, 20.0, 30.0), (b, 70.0, 70.0), (c, 100.0, 90.0)]
        .into_iter()
        .enumerate()
    {
        editor
            .add_node(None, idx, rectangle(id, x, y, 10.0, 10.0))
            .unwrap();
    }
    let region = DocumentRect::from_edges(10.0, 20.0, 101.0, 101.0).unwrap();
    assert_eq!(
        editor.document().enclosed_nodes(region),
        [a, b].into_iter().collect()
    );
    let ids = [a, b, c].into_iter().collect();
    editor
        .execute(
            editor
                .document()
                .arrange_selection(&ids, Arrange::Top)
                .unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    editor
        .execute(
            editor
                .document()
                .arrange_selection(&ids, Arrange::SpaceX)
                .unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(editor.document().world_bounds(b).unwrap().left(), 60.0);
    assert_eq!(editor.document().world_bounds(c).unwrap().top(), 30.0);
    let ids = [a, b].into_iter().collect();
    editor
        .execute(
            editor
                .document()
                .reorder_selection(&ids, StackMove::Forward)
                .unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(
        editor
            .document()
            .nodes()
            .iter()
            .map(Node::id)
            .collect::<Vec<_>>(),
        [c, a, b]
    );
    editor
        .execute(
            editor.document().layer_flag_command(a, true).unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(
        editor.document().enclosed_nodes(region),
        [b].into_iter().collect()
    );
    assert_eq!(
        editor
            .document()
            .hit_test(DocumentPoint::new(25.0, 35.0).unwrap(), 0.0),
        None
    );
    let nudge = Transform2D::translation(1.0, 0.0).unwrap();
    let cmd = editor.document().transform_selection(&ids, nudge).unwrap();
    editor.execute(cmd, HistoryMerge::Never).unwrap();
    assert_eq!(editor.document().world_bounds(a).unwrap().left(), 20.0);
    assert_eq!(editor.document().world_bounds(b).unwrap().left(), 61.0);
    editor.undo().unwrap();
    assert_eq!(editor.document().world_bounds(b).unwrap().left(), 60.0);
}

fn document() -> Document {
    let size = DocumentSize::new(800.0, 600.0).unwrap();
    Document::new(
        Background::new("capture:sha256:test", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap()
}

fn rectangle(id: NodeId, x: f64, y: f64, width: f64, height: f64) -> Node {
    Node::new(
        id,
        NodeKind::Rectangle(ShapeNode {
            bounds: DocumentRect::from_xywh(x, y, width, height).unwrap(),
            style: FillStyle {
                fill: Some(color(1.0)),
                stroke: None,
                corner_radius: 0.0,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        }),
    )
}

#[test]
fn document_round_trips_with_stable_ids_and_background() {
    let id = NodeId::new();
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    editor
        .add_node(None, 0, rectangle(id, 20.0, 30.0, 80.0, 40.0))
        .unwrap();

    let encoded = serde_json::to_string_pretty(editor.document()).unwrap();
    let restored: Document = serde_json::from_str(&encoded).unwrap();

    assert_eq!(&restored, editor.document());
    assert_eq!(restored.node(id).unwrap().id(), id);
    assert_eq!(restored.background().asset_id(), "capture:sha256:test");
}

#[test]
fn documents_without_orientation_open_upright_and_invalid_turns_are_rejected() {
    let doc = document();
    let mut legacy = serde_json::to_value(&doc).unwrap();
    legacy.as_object_mut().unwrap().remove("quarter_turns");
    let restored: Document = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(restored, doc);
    legacy["quarter_turns"] = serde_json::json!(4);
    assert!(serde_json::from_value::<Document>(legacy).is_err());
}

#[test]
fn corner_radius_placement_defaults_to_both_in_existing_shape_styles() {
    use runeshot_editor::{CornerRadiusPlacement, FillStyle, StrokeStyle};

    let style = FillStyle {
        fill: None,
        stroke: Some(StrokeStyle::new(Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(), 10.0).unwrap()),
        corner_radius: 8.0,
        corner_radius_placement: CornerRadiusPlacement::Inside,
    };
    let mut encoded = serde_json::to_value(&style).unwrap();
    assert_eq!(
        serde_json::from_value::<FillStyle>(encoded.clone()).unwrap(),
        style
    );
    encoded
        .as_object_mut()
        .unwrap()
        .remove("corner_radius_placement");
    let restored = serde_json::from_value::<FillStyle>(encoded).unwrap();
    assert_eq!(
        restored,
        FillStyle {
            corner_radius_placement: CornerRadiusPlacement::Both,
            ..style
        }
    );
}

#[test]
fn deserialization_rejects_unknown_schema_and_invalid_opacity() {
    let id = NodeId::new();
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    editor
        .add_node(None, 0, rectangle(id, 0.0, 0.0, 30.0, 30.0))
        .unwrap();
    let mut value = serde_json::to_value(editor.document()).unwrap();

    value["schema_version"] = serde_json::json!(999);
    assert!(serde_json::from_value::<Document>(value.clone()).is_err());

    value["schema_version"] = serde_json::json!(1);
    value["nodes"][0]["meta"]["opacity"] = serde_json::json!(1.5);
    assert!(serde_json::from_value::<Document>(value).is_err());
}

#[test]
fn duplicate_ids_and_invalid_secure_redaction_are_rejected_atomically() {
    let id = NodeId::new();
    let node = rectangle(id, 0.0, 0.0, 30.0, 30.0);
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    editor.add_node(None, 0, node.clone()).unwrap();
    let before = editor.document().clone();

    assert!(editor.add_node(None, 1, node).is_err());
    assert_eq!(editor.document(), &before);

    let insecure = Node::new(
        NodeId::new(),
        NodeKind::SecureRedaction(SecureRedactionNode {
            region: EffectRegion {
                bounds: DocumentRect::from_xywh(10.0, 10.0, 20.0, 20.0).unwrap(),
            },
            fill: color(0.75),
        }),
    );
    assert!(editor.add_node(None, 1, insecure).is_err());
    assert_eq!(editor.document(), &before);
}

#[test]
fn hit_testing_prefers_topmost_visible_node_and_obeys_transforms() {
    let bottom = NodeId::new();
    let top = NodeId::new();
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    editor
        .add_node(None, 0, rectangle(bottom, 0.0, 0.0, 100.0, 100.0))
        .unwrap();
    let mut moved = rectangle(top, 0.0, 0.0, 50.0, 50.0);
    moved.meta_mut().transform = Transform2D::translation(25.0, 25.0).unwrap();
    editor.add_node(None, 1, moved.clone()).unwrap();

    let overlap = DocumentPoint::new(30.0, 30.0).unwrap();
    assert_eq!(editor.document().hit_test(overlap, 0.0), Some(top));
    assert_eq!(editor.document().world_bounds(top).unwrap().left(), 25.0);

    moved.meta_mut().visible = false;
    editor.replace_node(moved, HistoryMerge::Never).unwrap();
    assert_eq!(editor.document().hit_test(overlap, 0.0), Some(bottom));
}

#[test]
fn crop_validation_cannot_leave_a_part_mutated_document() {
    let mut editor = Editor::new(document(), HistoryLimits::default()).unwrap();
    let original = editor.document().crop();
    let outside = DocumentRect::from_xywh(790.0, 590.0, 20.0, 20.0).unwrap();

    assert!(editor.set_crop(outside, HistoryMerge::Never).is_err());
    assert_eq!(editor.document().crop(), original);
}
#[test]
fn legacy_strokes_and_text_boxes_retain_defaults_for_new_style_options() {
    use runeshot_editor::{StrokePattern, StrokeStyle, TextAlign, TextLayout, TextNode, TextStyle};
    let color = runeshot_editor::Rgba::new(0.2, 0.3, 0.4, 1.0).unwrap();
    let mut stroke = serde_json::to_value(StrokeStyle::new(color, 4.0).unwrap()).unwrap();
    stroke.as_object_mut().unwrap().remove("pattern");
    assert_eq!(
        serde_json::from_value::<StrokeStyle>(stroke)
            .unwrap()
            .pattern,
        StrokePattern::Solid
    );
    let expected = TextNode {
        bounds: runeshot_domain::DocumentRect::from_xywh(1.0, 2.0, 30.0, 40.0).unwrap(),
        text: "old capture".into(),
        style: TextStyle {
            font_family: "Segoe UI".into(),
            font_size: 16.0,
            color,
            bold: false,
            italic: false,
            align: TextAlign::Start,
            line_height: 1.2,
        },
        auto_width: false,
        layout: TextLayout::Legacy,
    };
    let mut legacy = serde_json::to_value(&expected).unwrap();
    legacy.as_object_mut().unwrap().remove("auto_width");
    legacy.as_object_mut().unwrap().remove("layout");
    legacy["style"]
        .as_object_mut()
        .unwrap()
        .remove("line_height");
    assert_eq!(
        serde_json::from_value::<TextNode>(legacy).unwrap(),
        expected
    );
}
