use runeshot_app::{DocumentInspectorTab, DocumentRuntime, DocumentTool};
use runeshot_desktop::{
    DocumentRenderQueue, RenderEnqueueOutcome, RenderPurpose, RenderQueueError, RenderQueueLimits,
    snapshot_semantic_bytes,
};
use runeshot_domain::{DipRect, DocumentId, DocumentRect};
use runeshot_editor::{
    EditCommand, FillStyle, HistoryMerge, Node, NodeId, NodeKind, NodeLocation, Rgba, ShapeNode,
    TextAlign, TextNode, TextStyle,
};
use runeshot_export::{PixelFormat, PixelSurface, Rgba8};

fn runtime(id: DocumentId) -> DocumentRuntime {
    let mut background = PixelSurface::new(4, 4, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    for y in 0..4 {
        for x in 0..4 {
            background
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: 10 + u8::try_from(x * 20).unwrap(),
                        green: 20 + u8::try_from(y * 20).unwrap(),
                        blue: 100,
                        alpha: 255,
                    },
                )
                .unwrap();
        }
    }
    DocumentRuntime::new(
        id,
        background,
        DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
        1.0,
    )
    .unwrap()
}

fn edit_crop(runtime: &mut DocumentRuntime, inset: f64) {
    let before = runtime.editor().document().crop();
    let after =
        DocumentRect::from_xywh(inset, inset, 4.0 - inset * 2.0, 4.0 - inset * 2.0).unwrap();
    runtime
        .execute(EditCommand::SetCrop { before, after }, HistoryMerge::Never)
        .unwrap();
}

fn roomy_limits() -> RenderQueueLimits {
    RenderQueueLimits::new(32, 1024 * 1024).unwrap()
}

#[test]
fn supported_node_and_crop_render_with_exact_token_and_purpose() {
    let mut runtime = runtime(DocumentId::new());
    let rectangle = Node::new(
        NodeId::new(),
        NodeKind::Rectangle(ShapeNode {
            bounds: DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
            style: FillStyle {
                fill: Some(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap()),
                stroke: None,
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
                node: rectangle,
            },
            HistoryMerge::Never,
        )
        .unwrap();
    edit_crop(&mut runtime, 1.0);
    let snapshot = runtime.render_snapshot();
    let token = snapshot.token();
    let mut queue = DocumentRenderQueue::new(roomy_limits());
    assert_eq!(
        queue.enqueue(snapshot, RenderPurpose::Save).unwrap(),
        RenderEnqueueOutcome::Queued {
            superseded_previews: 0,
        }
    );

    let result = queue.process_next().unwrap();
    assert_eq!(result.token(), token);
    assert_eq!(result.purpose(), RenderPurpose::Save);
    let output = result.into_output().unwrap();
    assert_eq!((output.surface.width(), output.surface.height()), (2, 2));
    assert_eq!(
        output.surface.pixel(0, 0).unwrap(),
        Rgba8 {
            red: 255,
            green: 0,
            blue: 0,
            alpha: 255,
        }
    );
    assert_eq!(output.notices, Vec::<runeshot_export::RenderNotice>::new());
    assert_eq!(queue.metrics().processed, 1);
    assert_eq!(queue.metrics().queued_items, 0);
}

#[test]
fn view_only_changes_never_enqueue_or_enter_the_render_snapshot() {
    let mut runtime = runtime(DocumentId::new());
    let before = runtime.render_snapshot();
    let token = before.token();
    let mut queue = DocumentRenderQueue::new(roomy_limits());

    runtime.view_mut().set_active_tool(DocumentTool::Arrow);
    runtime.view_mut().set_canvas_focus(true);
    runtime.view_mut().set_selected_nodes([NodeId::new()]);
    runtime
        .view_mut()
        .inspector_mut()
        .set_active_tab(DocumentInspectorTab::History);
    runtime
        .view_mut()
        .canvas_mut()
        .set_viewport(DipRect::from_xywh(0.0, 0.0, 1_280.0, 720.0).unwrap())
        .unwrap();

    assert_eq!(queue.metrics().queued_items, 0);
    assert_eq!(runtime.operation_token(), token);
    let after = runtime.render_snapshot();
    assert_eq!(after.token(), token);
    assert_eq!(after.document(), before.document());
    assert!(
        after
            .background()
            .shares_allocation_with(before.background())
    );
    queue.enqueue(after, RenderPurpose::Preview).unwrap();
    let output = queue.process_next().unwrap().into_output().unwrap();
    assert_eq!((output.surface.width(), output.surface.height()), (4, 4));
}

#[test]
fn previews_keep_only_the_latest_generation_per_document() {
    let mut runtime = runtime(DocumentId::new());
    let old = runtime.render_snapshot();
    edit_crop(&mut runtime, 0.5);
    let current = runtime.render_snapshot();
    let current_token = current.token();
    let mut queue = DocumentRenderQueue::new(roomy_limits());
    queue.enqueue(old.clone(), RenderPurpose::Preview).unwrap();
    assert_eq!(
        queue.enqueue(current, RenderPurpose::Preview).unwrap(),
        RenderEnqueueOutcome::Queued {
            superseded_previews: 1,
        }
    );
    assert_eq!(
        queue.enqueue(old, RenderPurpose::Preview).unwrap(),
        RenderEnqueueOutcome::Superseded
    );
    assert_eq!(queue.metrics().queued_items, 1);
    assert_eq!(queue.metrics().superseded, 2);
    assert_eq!(queue.process_next().unwrap().token(), current_token);
}

#[test]
fn item_and_semantic_byte_caps_return_busy_for_output_and_track_high_water() {
    let snapshots = [
        runtime(DocumentId::new()).render_snapshot(),
        runtime(DocumentId::new()).render_snapshot(),
        runtime(DocumentId::new()).render_snapshot(),
    ];
    let sizes = snapshots
        .each_ref()
        .map(|snapshot| snapshot_semantic_bytes(snapshot).unwrap());
    let mut item_queue = DocumentRenderQueue::new(
        RenderQueueLimits::new(2, sizes.iter().sum::<usize>() + 1).unwrap(),
    );
    item_queue
        .enqueue(snapshots[0].clone(), RenderPurpose::Copy)
        .unwrap();
    item_queue
        .enqueue(snapshots[1].clone(), RenderPurpose::Save)
        .unwrap();
    assert!(matches!(
        item_queue.enqueue(snapshots[2].clone(), RenderPurpose::Copy),
        Err(RenderQueueError::Busy {
            purpose: RenderPurpose::Copy,
            ..
        })
    ));
    assert_eq!(item_queue.metrics().item_high_water, 2);
    assert_eq!(item_queue.metrics().rejected, 1);

    let byte_limit = sizes[0] + sizes[1] - 1;
    let mut byte_queue = DocumentRenderQueue::new(RenderQueueLimits::new(3, byte_limit).unwrap());
    byte_queue
        .enqueue(snapshots[0].clone(), RenderPurpose::Copy)
        .unwrap();
    assert!(matches!(
        byte_queue.enqueue(snapshots[1].clone(), RenderPurpose::Save),
        Err(RenderQueueError::Busy {
            purpose: RenderPurpose::Save,
            ..
        })
    ));
    assert_eq!(byte_queue.metrics().semantic_byte_high_water, sizes[0]);
    assert_eq!(byte_queue.metrics().rejected, 1);
}

#[test]
fn incoming_preview_may_evict_the_oldest_preview_but_never_output() {
    let output = runtime(DocumentId::new()).render_snapshot();
    let old_preview = runtime(DocumentId::new()).render_snapshot();
    let new_preview = runtime(DocumentId::new()).render_snapshot();
    let output_token = output.token();
    let new_token = new_preview.token();
    let mut queue = DocumentRenderQueue::new(RenderQueueLimits::new(2, 1024 * 1024).unwrap());
    queue.enqueue(output, RenderPurpose::Copy).unwrap();
    queue.enqueue(old_preview, RenderPurpose::Preview).unwrap();
    assert_eq!(
        queue.enqueue(new_preview, RenderPurpose::Preview).unwrap(),
        RenderEnqueueOutcome::Queued {
            superseded_previews: 1,
        }
    );
    assert_eq!(queue.metrics().item_high_water, 2);
    assert_eq!(queue.metrics().superseded, 1);
    let first = queue.process_next().unwrap();
    let second = queue.process_next().unwrap();
    assert_eq!(
        (first.token(), first.purpose()),
        (output_token, RenderPurpose::Copy)
    );
    assert_eq!(
        (second.token(), second.purpose()),
        (new_token, RenderPurpose::Preview)
    );
}

#[test]
fn oversized_newer_preview_removes_stale_same_document_work_but_preserves_siblings() {
    let mut document = runtime(DocumentId::new());
    let old = document.render_snapshot();
    document
        .execute(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 0,
                },
                node: Node::new(
                    NodeId::new(),
                    NodeKind::Text(TextNode {
                        auto_width: false,
                        layout: runeshot_editor::TextLayout::Legacy,
                        bounds: DocumentRect::from_xywh(0.0, 0.0, 4.0, 4.0).unwrap(),
                        text: "x".repeat(32 * 1024),
                        style: TextStyle {
                            font_family: "Segoe UI".to_owned(),
                            font_size: 13.0,
                            color: Rgba::new(1.0, 1.0, 1.0, 1.0).unwrap(),
                            bold: false,
                            italic: false,
                            align: TextAlign::Start,
                            line_height: 1.2,
                        },
                    }),
                ),
            },
            HistoryMerge::Never,
        )
        .unwrap();
    let newer = document.render_snapshot();
    let sibling = runtime(DocumentId::new()).render_snapshot();
    let output = runtime(DocumentId::new()).render_snapshot();
    let sibling_token = sibling.token();
    let output_token = output.token();
    let old_bytes = snapshot_semantic_bytes(&old).unwrap();
    let sibling_bytes = snapshot_semantic_bytes(&sibling).unwrap();
    let output_bytes = snapshot_semantic_bytes(&output).unwrap();
    let newer_bytes = snapshot_semantic_bytes(&newer).unwrap();
    let initial_bytes = old_bytes + sibling_bytes + output_bytes;
    assert!(newer_bytes > initial_bytes);

    let mut queue = DocumentRenderQueue::new(RenderQueueLimits::new(4, initial_bytes).unwrap());
    queue.enqueue(old, RenderPurpose::Preview).unwrap();
    queue.enqueue(sibling, RenderPurpose::Preview).unwrap();
    queue.enqueue(output, RenderPurpose::Copy).unwrap();
    assert_eq!(document.background().strong_count(), 3);
    assert!(matches!(
        queue.enqueue(newer, RenderPurpose::Preview),
        Err(RenderQueueError::Busy {
            purpose: RenderPurpose::Preview,
            requested_semantic_bytes,
            queued_items: 2,
            queued_semantic_bytes,
        }) if requested_semantic_bytes == newer_bytes
            && queued_semantic_bytes == sibling_bytes + output_bytes
    ));

    let metrics = queue.metrics();
    assert_eq!(metrics.queued_items, 2);
    assert_eq!(metrics.queued_semantic_bytes, sibling_bytes + output_bytes);
    assert_eq!(metrics.item_high_water, 3);
    assert_eq!(metrics.semantic_byte_high_water, initial_bytes);
    assert_eq!(metrics.superseded, 1);
    assert_eq!(metrics.rejected, 1);
    assert_eq!(metrics.processed, 0);
    assert_eq!(metrics.cancelled, 0);
    assert_eq!(document.background().strong_count(), 1);

    let sibling_result = queue.process_next().unwrap();
    assert_eq!(
        (sibling_result.token(), sibling_result.purpose()),
        (sibling_token, RenderPurpose::Preview)
    );
    let output_result = queue.process_next().unwrap();
    assert_eq!(
        (output_result.token(), output_result.purpose()),
        (output_token, RenderPurpose::Copy)
    );
    assert!(queue.process_next().is_none());
}

#[test]
fn three_document_cancellation_is_isolated_and_releases_snapshot_backgrounds() {
    let first = runtime(DocumentId::new());
    let second = runtime(DocumentId::new());
    let third = runtime(DocumentId::new());
    let first_id = first.id();
    let second_id = second.id();
    let third_id = third.id();
    let second_weak = second.background().downgrade();
    let mut queue = DocumentRenderQueue::new(roomy_limits());
    queue
        .enqueue(first.render_snapshot(), RenderPurpose::Preview)
        .unwrap();
    queue
        .enqueue(second.render_snapshot(), RenderPurpose::Copy)
        .unwrap();
    queue
        .enqueue(third.render_snapshot(), RenderPurpose::Save)
        .unwrap();
    assert_eq!(second.background().strong_count(), 2);

    let cancelled = queue.cancel_document(second_id);
    assert_eq!(cancelled.items, 1);
    assert!(cancelled.semantic_bytes > 0);
    assert_eq!(second.background().strong_count(), 1);
    drop(second);
    assert!(second_weak.upgrade().is_none());
    assert_eq!(queue.metrics().queued_items, 2);
    assert_eq!(queue.metrics().cancelled, 1);

    let first_result = queue.process_next().unwrap();
    assert_eq!(first_result.token().document_id, first_id);
    assert_eq!(first.background().strong_count(), 1);
    let third_result = queue.process_next().unwrap();
    assert_eq!(third_result.token().document_id, third_id);
    assert_eq!(third.background().strong_count(), 1);
    assert!(queue.process_next().is_none());
}

#[test]
fn limits_reject_zero_capacity() {
    assert!(matches!(
        RenderQueueLimits::new(0, 1),
        Err(RenderQueueError::ZeroItemLimit)
    ));
    assert!(matches!(
        RenderQueueLimits::new(1, 0),
        Err(RenderQueueError::ZeroSemanticByteLimit)
    ));
}
