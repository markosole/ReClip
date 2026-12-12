use runeshot_domain::{DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, ColorProfile, Document, EditError, Editor, FillStyle, HistoryLimits, HistoryMerge,
    Node, NodeId, NodeKind, Rgba, ShapeNode, Transform2D,
};

fn editor(limits: HistoryLimits) -> Editor {
    let size = DocumentSize::new(640.0, 480.0).unwrap();
    Editor::new(
        Document::new(
            Background::new("fixture", size, ColorProfile::Srgb).unwrap(),
            size,
        )
        .unwrap(),
        limits,
    )
    .unwrap()
}

fn node(id: NodeId, x: f64) -> Node {
    Node::new(
        id,
        NodeKind::Rectangle(ShapeNode {
            bounds: DocumentRect::from_xywh(x, 10.0, 20.0, 20.0).unwrap(),
            style: FillStyle {
                fill: Some(Rgba::new(0.2, 0.4, 0.8, 1.0).unwrap()),
                stroke: None,
                corner_radius: 0.0,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        }),
    )
}

fn node_ids(editor: &Editor) -> Vec<NodeId> {
    editor.document().nodes().iter().map(Node::id).collect()
}

#[test]
fn add_remove_reorder_undo_and_redo_are_exact() {
    let a = NodeId::new();
    let b = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    editor.add_node(None, 0, node(a, 10.0)).unwrap();
    editor.add_node(None, 1, node(b, 40.0)).unwrap();
    editor.reorder(None, 0, 1).unwrap();
    assert_eq!(node_ids(&editor), vec![b, a]);

    editor.undo().unwrap();
    assert_eq!(node_ids(&editor), vec![a, b]);
    editor.undo().unwrap();
    assert_eq!(node_ids(&editor), vec![a]);
    editor.redo().unwrap();
    assert_eq!(node_ids(&editor), vec![a, b]);

    editor.remove_node(a).unwrap();
    assert_eq!(node_ids(&editor), vec![b]);
    editor.undo().unwrap();
    assert_eq!(node_ids(&editor), vec![a, b]);
}

#[test]
fn continuous_replacements_coalesce_to_one_undo_step() {
    let id = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    editor.add_node(None, 0, node(id, 0.0)).unwrap();

    let mut first = editor.document().node(id).unwrap().clone();
    first.meta_mut().transform = Transform2D::translation(10.0, 0.0).unwrap();
    editor
        .replace_node(first, HistoryMerge::Continuous)
        .unwrap();
    let mut second = editor.document().node(id).unwrap().clone();
    second.meta_mut().transform = Transform2D::translation(20.0, 0.0).unwrap();
    editor
        .replace_node(second, HistoryMerge::Continuous)
        .unwrap();

    assert_eq!(editor.stats().undo_commands, 2); // insert + whole drag
    editor.undo().unwrap();
    assert_eq!(editor.document().node(id).unwrap().meta().transform.dx, 0.0);
}

#[test]
fn command_count_and_memory_limits_are_hard_caps() {
    let mut count_limited = editor(HistoryLimits::new(2, usize::MAX).unwrap());
    for (index, x) in [0.0, 30.0, 60.0].into_iter().enumerate() {
        count_limited
            .add_node(None, index, node(NodeId::new(), x))
            .unwrap();
    }
    assert_eq!(count_limited.stats().undo_commands, 2);
    count_limited.undo().unwrap();
    count_limited.undo().unwrap();
    assert!(matches!(
        count_limited.undo(),
        Err(EditError::HistoryEmpty("undo"))
    ));
    assert_eq!(count_limited.document().nodes().len(), 1);

    let mut byte_limited = editor(HistoryLimits::new(10, 1).unwrap());
    byte_limited
        .add_node(None, 0, node(NodeId::new(), 0.0))
        .unwrap();
    assert_eq!(byte_limited.stats().undo_commands, 0);
    assert!(byte_limited.stats().retained_bytes <= 1);
}

#[test]
fn retained_bytes_match_history_across_merge_branch_and_trim() {
    fn check(editor: &Editor) {
        let bytes: usize = editor
            .history_entries()
            .map(|(command, _)| command.estimated_bytes())
            .sum();
        assert_eq!(editor.stats().retained_bytes, bytes);
    }
    let mut editor = editor(HistoryLimits::new(2, usize::MAX).unwrap());
    let id = NodeId::new();
    editor.add_node(None, 0, node(id, 0.)).unwrap();
    for name in ["short", "several more characters"] {
        let mut changed = editor.document().node(id).unwrap().clone();
        changed.meta_mut().accessibility_label = Some(name.to_owned());
        editor
            .replace_node(changed, HistoryMerge::Continuous)
            .unwrap();
        check(&editor);
    }
    editor.undo().unwrap();
    check(&editor);
    editor.redo().unwrap();
    check(&editor);
    editor.undo().unwrap();
    editor.add_node(None, 1, node(NodeId::new(), 30.)).unwrap();
    check(&editor);
    editor.remove_node(id).unwrap();
    check(&editor);
}

#[test]
fn grouping_noncontiguous_siblings_round_trips_through_history() {
    let original_ids: Vec<_> = (0..4).map(|_| NodeId::new()).collect();
    let group_id = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    for ((index, id), x) in original_ids
        .iter()
        .copied()
        .enumerate()
        .zip([0.0, 30.0, 60.0, 90.0])
    {
        editor.add_node(None, index, node(id, x)).unwrap();
    }

    editor
        .group(&[original_ids[1], original_ids[3]], group_id)
        .unwrap();
    assert_eq!(
        node_ids(&editor),
        vec![original_ids[0], group_id, original_ids[2]]
    );
    let group = editor.document().node(group_id).unwrap();
    let NodeKind::Group(group) = group.kind() else {
        panic!("expected a group");
    };
    assert_eq!(
        group.children().iter().map(Node::id).collect::<Vec<_>>(),
        vec![original_ids[1], original_ids[3]]
    );

    editor.undo().unwrap();
    assert_eq!(node_ids(&editor), original_ids);
    editor.redo().unwrap();
    assert_eq!(
        node_ids(&editor),
        vec![original_ids[0], group_id, original_ids[2]]
    );
    editor.ungroup(group_id).unwrap();
    assert_eq!(
        node_ids(&editor),
        vec![
            original_ids[0],
            original_ids[1],
            original_ids[3],
            original_ids[2]
        ]
    );
}

#[test]
fn grouping_rejects_duplicate_selection_without_mutation() {
    let a = NodeId::new();
    let b = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    editor.add_node(None, 0, node(a, 0.0)).unwrap();
    editor.add_node(None, 1, node(b, 30.0)).unwrap();

    assert!(editor.group(&[a, a], NodeId::new()).is_err());
    assert_eq!(node_ids(&editor), vec![a, b]);
}

#[test]
fn revisions_restore_on_undo_redo_and_branches_get_fresh_identity() {
    let id = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    let initial = editor.revision();
    editor.add_node(None, 0, node(id, 0.0)).unwrap();
    let saved = editor.revision();
    assert_ne!(saved, initial);
    editor.undo().unwrap();
    assert_eq!(editor.revision(), initial);
    editor.redo().unwrap();
    assert_eq!(editor.revision(), saved);
    editor.undo().unwrap();
    editor.add_node(None, 0, node(id, 0.0)).unwrap();
    assert_ne!(editor.revision(), saved);
}

#[test]
fn continuous_merge_keeps_one_entry_but_assigns_each_state_a_fresh_revision() {
    let id = NodeId::new();
    let mut editor = editor(HistoryLimits::default());
    editor.add_node(None, 0, node(id, 0.0)).unwrap();
    let before_drag = editor.revision();

    let mut first = editor.document().node(id).unwrap().clone();
    first.meta_mut().transform = Transform2D::translation(10.0, 0.0).unwrap();
    editor
        .replace_node(first, HistoryMerge::Continuous)
        .unwrap();
    let first_revision = editor.revision();
    let mut second = editor.document().node(id).unwrap().clone();
    second.meta_mut().transform = Transform2D::translation(20.0, 0.0).unwrap();
    editor
        .replace_node(second, HistoryMerge::Continuous)
        .unwrap();
    let second_revision = editor.revision();

    assert_ne!(first_revision, second_revision);
    assert_eq!(editor.stats().undo_commands, 2); // insert + merged drag
    editor.undo().unwrap();
    assert_eq!(editor.revision(), before_drag);
    editor.redo().unwrap();
    assert_eq!(editor.revision(), second_revision);
}

#[test]
fn trimming_old_commands_keeps_remaining_revision_edges_aligned() {
    let mut editor = editor(HistoryLimits::new(2, usize::MAX).unwrap());
    editor.add_node(None, 0, node(NodeId::new(), 0.0)).unwrap();
    let first = editor.revision();
    editor.add_node(None, 1, node(NodeId::new(), 30.0)).unwrap();
    let second = editor.revision();
    editor.add_node(None, 2, node(NodeId::new(), 60.0)).unwrap();
    let third = editor.revision();
    assert_ne!(third, second);
    assert_eq!(editor.stats().undo_commands, 2);
    editor.undo().unwrap();
    assert_eq!(editor.revision(), second);
    editor.undo().unwrap();
    assert_eq!(editor.revision(), first);
    assert!(matches!(
        editor.undo(),
        Err(EditError::HistoryEmpty("undo"))
    ));
    assert_eq!(editor.revision(), first);
}
