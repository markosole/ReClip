use runeshot_app::{
    DEFAULT_DOCUMENT_HISTORY_BYTES, DocumentInspectorTab, DocumentRuntime, DocumentTool,
    EXPERT_INSPECTOR_MAX, EditorWorkspaceMode, STANDARD_INSPECTOR_MIN,
};
use runeshot_domain::{DipRect, DocumentId, DocumentRect};
use runeshot_editor::{EditCommand, HistoryMerge};
use runeshot_export::{PixelFormat, PixelSurface, Rgba8};

fn viewport(width: f64, height: f64) -> DipRect {
    DipRect::from_xywh(0.0, 0.0, width, height).unwrap()
}

fn background(width: u32, height: u32) -> PixelSurface {
    PixelSurface::new(
        width,
        height,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 11,
            green: 22,
            blue: 33,
            alpha: 255,
        },
    )
    .unwrap()
}

fn crop(before: (f64, f64, f64, f64), after: (f64, f64, f64, f64)) -> EditCommand {
    EditCommand::SetCrop {
        before: DocumentRect::from_xywh(before.0, before.1, before.2, before.3).unwrap(),
        after: DocumentRect::from_xywh(after.0, after.1, after.2, after.3).unwrap(),
    }
}

#[test]
fn erased_nodes_and_pruned_parents_leave_the_selection_after_commit_and_redo() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{
        GroupNode, Node, NodeId, NodeKind, NodeLocation, Rgba, StrokeNode, StrokeSample,
        StrokeStyle,
    };
    use std::collections::BTreeSet;

    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(32, 32),
        viewport(32.0, 32.0),
        1.0,
    )
    .unwrap();
    let leaf_id = NodeId::new();
    let group_id = NodeId::new();
    let dot = Node::new(
        leaf_id,
        NodeKind::Stroke(StrokeNode {
            samples: vec![
                StrokeSample::new(DocumentPoint::new(8.0, 8.0).unwrap(), 1.0, 0.0, 0.0, 0).unwrap(),
            ],
            style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 3.0).unwrap(),
        }),
    );
    runtime
        .execute(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 0,
                },
                node: Node::new(
                    group_id,
                    NodeKind::Group(GroupNode::new(vec![dot]).unwrap()),
                ),
            },
            HistoryMerge::Never,
        )
        .unwrap();
    runtime.view_mut().set_selected_nodes([leaf_id, group_id]);
    let erase = runtime
        .editor()
        .document()
        .erase_command(&BTreeSet::from([leaf_id]))
        .unwrap();
    let original_generation = runtime.operation_token().generation.get();
    let changed = runtime.execute(erase, HistoryMerge::Never).unwrap();
    assert_eq!(changed.get(), original_generation + 1);
    assert!(runtime.view().selected_nodes().is_empty());
    runtime.undo().unwrap();
    runtime.view_mut().set_selected_nodes([leaf_id, group_id]);
    runtime.redo().unwrap();
    assert!(runtime.view().selected_nodes().is_empty());
}

#[test]
fn runtime_consumes_rgba_as_its_only_canonical_background_allocation() {
    let pixels = background(1_600, 900);
    let allocation = pixels.bytes().as_ptr();
    let runtime =
        DocumentRuntime::new(DocumentId::new(), pixels, viewport(800.0, 560.0), 1.0).unwrap();
    assert_eq!(runtime.background().surface().bytes().as_ptr(), allocation);
    assert_eq!(runtime.background().strong_count(), 1);
    assert_eq!(runtime.background().surface().format(), PixelFormat::Rgba8);
    assert_eq!(runtime.editor().document().canvas_size().width(), 1_600.0);
    assert_eq!(runtime.editor().document().canvas_size().height(), 900.0);
    assert_eq!(
        runtime.editor().limits().max_bytes,
        DEFAULT_DOCUMENT_HISTORY_BYTES
    );
}

#[test]
fn populated_4k_commit_undo_redo_and_snapshots_share_untouched_strokes() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{
        Node, NodeId, NodeKind, NodeLocation, Rgba, StrokeNode, StrokeSample, StrokeStyle,
    };
    use std::time::Instant;

    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(3840, 2160),
        viewport(960.0, 540.0),
        1.0,
    )
    .unwrap();
    let make_stroke = |index: u32| {
        let samples = (0..128_u32)
            .map(|step| {
                let point = DocumentPoint::new(
                    f64::from(index % 32 * 100 + step),
                    f64::from(index / 32 * 80 + step % 5),
                )
                .unwrap();
                StrokeSample::new(point, 1.0, 0.0, 0.0, u64::from(step)).unwrap()
            })
            .collect();
        EditCommand::Insert {
            location: NodeLocation {
                parent: None,
                index: index as usize,
            },
            node: Node::new(
                NodeId::new(),
                NodeKind::Stroke(StrokeNode {
                    samples,
                    style: StrokeStyle::new(Rgba::new(0., 0., 1., 1.).unwrap(), 3.).unwrap(),
                }),
            ),
        }
    };
    let seed = EditCommand::Batch {
        commands: (0..500).map(make_stroke).collect(),
    };
    runtime.execute(seed, HistoryMerge::Never).unwrap();
    let prior = runtime.render_snapshot();
    let first = prior.document().nodes()[0].kind();
    let mut timings = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for _ in 0..100 {
        let command = make_stroke(500);
        let start = Instant::now();
        runtime.execute(command, HistoryMerge::Never).unwrap();
        timings[0].push(start.elapsed());
        let start = Instant::now();
        let current = runtime.render_snapshot();
        timings[3].push(start.elapsed());
        assert!(std::ptr::eq(
            current.document().nodes().as_ptr(),
            runtime.editor().document().nodes().as_ptr()
        ));
        assert!(std::ptr::eq(first, current.document().nodes()[0].kind()));
        let start = Instant::now();
        runtime.undo().unwrap();
        timings[1].push(start.elapsed());
        let start = Instant::now();
        runtime.redo().unwrap();
        timings[2].push(start.elapsed());
        runtime.undo().unwrap();
        assert_eq!(current.document().nodes().len(), 501);
        assert_eq!(prior.document().nodes().len(), 500);
    }
    for (label, mut times) in ["commit", "undo", "redo", "snapshot"]
        .into_iter()
        .zip(timings)
    {
        times.sort_unstable();
        eprintln!("4K/500 strokes x 128 samples {label} p95 {:?}", times[94]);
    }
}

#[test]
fn background_handles_share_one_allocation_and_release_with_runtime() {
    let runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(16, 9),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let shared = runtime.background().clone();
    let weak = runtime.background().downgrade();
    assert!(runtime.background().shares_allocation_with(&shared));
    assert_eq!(runtime.background().strong_count(), 2);
    drop(runtime);
    assert!(weak.upgrade().is_some());
    drop(shared);
    assert!(weak.upgrade().is_none());
}

#[test]
fn resize_and_view_state_changes_do_not_clone_pixels_or_add_history() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(2_000, 1_000),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let allocation = runtime.background().surface().bytes().as_ptr();
    let token = runtime.operation_token();
    let history = runtime.editor().stats();
    runtime
        .view_mut()
        .canvas_mut()
        .set_viewport(viewport(1_280.0, 720.0))
        .unwrap();
    runtime.view_mut().set_active_tool(DocumentTool::Arrow);
    runtime
        .view_mut()
        .inspector_mut()
        .set_active_tab(DocumentInspectorTab::History);
    runtime
        .view_mut()
        .inspector_mut()
        .set_width(EditorWorkspaceMode::Standard, 330.0)
        .unwrap();
    runtime
        .view_mut()
        .inspector_mut()
        .set_width(EditorWorkspaceMode::Expert, 370.0)
        .unwrap();
    assert_eq!(runtime.background().surface().bytes().as_ptr(), allocation);
    assert_eq!(runtime.background().strong_count(), 1);
    assert_eq!(runtime.editor().stats(), history);
    assert_eq!(runtime.operation_token(), token);
    assert!(!runtime.is_dirty());
}

#[test]
fn render_snapshot_shares_pixels_and_excludes_mutable_view_state() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let initial_crop = runtime.editor().document().crop();
    let snapshot = runtime.render_snapshot();
    assert_eq!(snapshot.token(), runtime.operation_token());
    assert!(
        snapshot
            .background()
            .shares_allocation_with(runtime.background())
    );
    assert_eq!(runtime.background().strong_count(), 2);

    runtime.view_mut().set_active_tool(DocumentTool::Arrow);
    runtime.view_mut().set_canvas_focus(true);
    runtime
        .view_mut()
        .inspector_mut()
        .set_active_tab(DocumentInspectorTab::History);
    runtime
        .view_mut()
        .canvas_mut()
        .set_viewport(viewport(1_280.0, 720.0))
        .unwrap();
    assert_eq!(snapshot.token(), runtime.operation_token());
    assert_eq!(snapshot.document().crop(), initial_crop);

    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(snapshot.document().crop(), initial_crop);
    assert_ne!(
        snapshot.document().crop(),
        runtime.editor().document().crop()
    );
    assert_ne!(snapshot.token(), runtime.operation_token());
}

#[test]
fn summaries_follow_execute_undo_redo_and_same_generation_save() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let initial = runtime.summary();
    assert_eq!(initial.token(), runtime.operation_token());
    assert!(!initial.is_dirty());
    assert_eq!(initial.retained_history_bytes(), 0);

    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    let executed = runtime.summary();
    assert_eq!(executed.token().generation.get(), 1);
    assert!(executed.is_dirty());
    assert!(executed.retained_history_bytes() > 0);

    runtime.undo().unwrap();
    let undone = runtime.summary();
    assert_eq!(undone.token().generation.get(), 2);
    assert!(!undone.is_dirty());
    assert_eq!(
        undone.retained_history_bytes(),
        executed.retained_history_bytes()
    );

    runtime.redo().unwrap();
    let redone = runtime.summary();
    assert_eq!(redone.token().generation.get(), 3);
    assert!(redone.is_dirty());
    assert_eq!(
        redone.retained_history_bytes(),
        executed.retained_history_bytes()
    );

    assert!(runtime.mark_saved(redone.token()));
    let saved = runtime.summary();
    assert_eq!(saved.token(), redone.token());
    assert!(!saved.is_dirty());
    assert_eq!(
        saved.retained_history_bytes(),
        redone.retained_history_bytes()
    );
}

#[test]
fn document_edits_advance_generation_and_reject_stale_results() {
    let id = DocumentId::new();
    let other_id = DocumentId::new();
    let mut runtime =
        DocumentRuntime::new(id, background(100, 80), viewport(800.0, 560.0), 1.0).unwrap();
    let initial = runtime.operation_token();
    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    assert!(runtime.is_dirty());
    assert_eq!(runtime.generation().get(), 1);
    assert!(!runtime.accepts(initial));
    assert!(!runtime.accepts(runeshot_app::DocumentOperationToken {
        document_id: other_id,
        generation: runtime.generation(),
    }));
    assert!(runtime.accepts(runtime.operation_token()));
    runtime.undo().unwrap();
    assert_eq!(runtime.generation().get(), 2);
    runtime.redo().unwrap();
    assert_eq!(runtime.generation().get(), 3);
    assert!(runtime.mark_saved(runtime.operation_token()));
    assert!(!runtime.is_dirty());
}

#[test]
fn undoing_the_first_edit_returns_to_the_clean_initial_revision() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    assert!(runtime.is_dirty());
    runtime.undo().unwrap();
    assert!(!runtime.is_dirty());
    assert_eq!(runtime.generation().get(), 2);
}

#[test]
fn undo_and_redo_track_a_saved_history_revision() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    assert!(runtime.mark_saved(runtime.operation_token()));
    assert!(!runtime.is_dirty());
    runtime.undo().unwrap();
    assert!(runtime.is_dirty());
    runtime.redo().unwrap();
    assert!(!runtime.is_dirty());
}

#[test]
fn a_new_branch_after_undo_does_not_reuse_the_saved_revision() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let edit = crop((0.0, 0.0, 100.0, 80.0), (10.0, 10.0, 60.0, 40.0));
    runtime.execute(edit.clone(), HistoryMerge::Never).unwrap();
    assert!(runtime.mark_saved(runtime.operation_token()));
    runtime.undo().unwrap();
    // Recreate even identical content on a new branch. Its revision identity must be fresh.
    runtime.execute(edit, HistoryMerge::Never).unwrap();
    assert!(runtime.is_dirty());
}

#[test]
fn continuously_merged_edits_remain_one_history_step_with_fresh_revisions() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (5.0, 5.0, 80.0, 60.0)),
            HistoryMerge::Continuous,
        )
        .unwrap();
    let first_revision = runtime.editor().revision();
    runtime
        .execute(
            crop((5.0, 5.0, 80.0, 60.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Continuous,
        )
        .unwrap();
    assert_ne!(runtime.editor().revision(), first_revision);
    assert_eq!(runtime.editor().stats().undo_commands, 1);
    runtime.undo().unwrap();
    assert!(!runtime.is_dirty());
}

#[test]
fn stale_and_cross_document_save_completions_cannot_clear_dirty_state() {
    let id = DocumentId::new();
    let mut runtime =
        DocumentRuntime::new(id, background(100, 80), viewport(800.0, 560.0), 1.0).unwrap();
    runtime
        .execute(
            crop((0.0, 0.0, 100.0, 80.0), (5.0, 5.0, 80.0, 60.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    let stale = runtime.operation_token();
    runtime
        .execute(
            crop((5.0, 5.0, 80.0, 60.0), (10.0, 10.0, 60.0, 40.0)),
            HistoryMerge::Never,
        )
        .unwrap();
    assert!(!runtime.mark_saved(stale));
    assert!(!runtime.mark_saved(runeshot_app::DocumentOperationToken {
        document_id: DocumentId::new(),
        generation: runtime.generation(),
    }));
    assert!(runtime.is_dirty());
    assert!(runtime.mark_saved(runtime.operation_token()));
    assert!(!runtime.is_dirty());
}

#[test]
fn inspector_widths_clamp_and_persist_separately_per_mode() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let inspector = runtime.view_mut().inspector_mut();
    assert_eq!(
        inspector
            .set_width(EditorWorkspaceMode::Standard, 1.0)
            .unwrap(),
        STANDARD_INSPECTOR_MIN
    );
    assert_eq!(
        inspector
            .set_width(EditorWorkspaceMode::Expert, 10_000.0)
            .unwrap(),
        EXPERT_INSPECTOR_MAX
    );
    assert_eq!(
        inspector.width(EditorWorkspaceMode::Standard),
        STANDARD_INSPECTOR_MIN
    );
    assert_eq!(
        inspector.width(EditorWorkspaceMode::Expert),
        EXPERT_INSPECTOR_MAX
    );
}

#[test]
fn independent_runtimes_never_cross_route_tokens_or_backgrounds() {
    let first = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    let second = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 80),
        viewport(800.0, 560.0),
        1.0,
    )
    .unwrap();
    assert_ne!(first.id(), second.id());
    assert!(!first.accepts(second.operation_token()));
    assert!(
        !first
            .background()
            .shares_allocation_with(second.background())
    );
}

#[test]
fn annotation_growth_tracks_move_undo_and_redo_in_source_coordinates() {
    use runeshot_editor::{
        FillStyle, Node, NodeId, NodeKind, NodeLocation, Rgba, ShapeNode, StrokeStyle, Transform2D,
    };
    let mut runtime = DocumentRuntime::new(
        DocumentId::new(),
        background(100, 50),
        viewport(400.0, 300.0),
        1.0,
    )
    .unwrap();
    let original = runtime.canvas_bounds();
    let before = Node::new(
        NodeId::new(),
        NodeKind::Rectangle(ShapeNode {
            bounds: DocumentRect::from_xywh(30.0, 4.0, 24.0, 10.0).unwrap(),
            style: FillStyle {
                fill: None,
                stroke: Some(
                    StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 4.0).unwrap(),
                ),
                corner_radius: 0.0,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        }),
    );
    runtime
        .execute(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 0,
                },
                node: before.clone(),
            },
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(runtime.canvas_bounds(), original);

    let mut after = before.clone();
    after.meta_mut().transform = Transform2D::translation(-36.0, -8.0).unwrap();
    runtime
        .execute(
            EditCommand::Replace {
                id: before.id(),
                before,
                after,
            },
            HistoryMerge::Never,
        )
        .unwrap();
    let expanded = DocumentRect::from_edges(-8.0, -6.0, 100.0, 50.0).unwrap();
    assert_eq!(runtime.canvas_bounds(), expanded);
    assert_eq!(runtime.view().canvas().document_bounds(), expanded);
    assert_eq!(runtime.editor().document().crop(), original);
    assert_eq!(runtime.background().surface().width(), 100);
    runtime.undo().unwrap();
    assert_eq!(runtime.view().canvas().document_bounds(), original);
    runtime.redo().unwrap();
    assert_eq!(runtime.view().canvas().document_bounds(), expanded);
}
