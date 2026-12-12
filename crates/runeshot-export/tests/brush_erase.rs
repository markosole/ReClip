use runeshot_domain::{DocumentPoint, DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, BrushEraseDraft, ColorProfile, Document, EditCommand, Editor, FillStyle, GroupNode,
    HistoryLimits, HistoryMerge, Node, NodeId, NodeKind, Opacity, Rgba, ShapeNode, StrokeNode,
    StrokeSample, StrokeStyle, Transform2D,
};
use runeshot_export::{
    PixelFormat, PixelRect, PixelSurface, Rgba8, flatten_document, flatten_region_with_brush,
};
use std::collections::BTreeSet;

fn p(x: f64, y: f64) -> DocumentPoint {
    DocumentPoint::new(x, y).unwrap()
}
fn ink(points: &[(f64, f64)], width: f64, r: f32, b: f32) -> Node {
    Node::new(
        NodeId::new(),
        NodeKind::Stroke(StrokeNode {
            samples: points
                .iter()
                .map(|&(x, y)| StrokeSample::new(p(x, y), 1.0, 0.0, 0.0, 0).unwrap())
                .collect(),
            style: StrokeStyle::new(Rgba::new(r, 0.0, b, 1.0).unwrap(), width).unwrap(),
        }),
    )
}
fn rect(bounds: DocumentRect) -> Node {
    Node::new(
        NodeId::new(),
        NodeKind::Rectangle(ShapeNode {
            bounds,
            style: FillStyle {
                fill: Some(Rgba::new(0.0, 1.0, 0.0, 1.0).unwrap()),
                stroke: None,
                corner_radius: 0.0,
                corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
            },
        }),
    )
}
fn scene(nodes: Vec<Node>) -> (Editor, PixelSurface) {
    let size = DocumentSize::new(80.0, 48.0).unwrap();
    let doc = Document::new(
        Background::new("immutable", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut ed = Editor::new(doc, HistoryLimits::default()).unwrap();
    for (i, n) in nodes.into_iter().enumerate() {
        ed.add_node(None, i, n).unwrap();
    }
    let surface = PixelSurface::new(
        80,
        48,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 22,
            green: 66,
            blue: 99,
            alpha: 73,
        },
    )
    .unwrap();
    (ed, surface)
}

#[test]
fn partial_brush_preserves_both_halves_and_reveals_locked_art_and_transparent_source() {
    let mut locked = ink(&[(4.0, 20.0), (55.0, 20.0)], 3.0, 0.0, 1.0);
    locked.meta_mut().locked = true;
    let colored = ink(&[(4.0, 20.0), (70.0, 20.0)], 10.0, 1.0, 0.0);
    let mark = colored.id();
    let shape = rect(DocumentRect::from_xywh(4.0, 10.0, 65.0, 25.0).unwrap());
    let sid = shape.id();
    let (mut ed, bg) = scene(vec![locked, shape, colored]);
    let before = flatten_document(&bg, ed.document()).unwrap().surface;
    let start = p(33.0, 4.0);
    let end = p(33.0, 42.0);
    let mut draft = BrushEraseDraft::new(12.0);
    assert!(draft.extend(ed.document(), start, end));
    let tile = PixelRect::new(20, 12, 22, 19).unwrap();
    let preview = flatten_region_with_brush(&bg, ed.document(), tile, &draft).unwrap();
    assert_eq!(
        before,
        flatten_document(&bg, ed.document()).unwrap().surface
    );
    let undo_count = ed.stats().undo_commands;
    let cmd = draft.finish(ed.document()).unwrap();
    ed.execute(cmd, HistoryMerge::Never).unwrap();
    assert_eq!(ed.stats().undo_commands, undo_count + 1);
    let after = flatten_document(&bg, ed.document()).unwrap().surface;
    assert_eq!(preview, after.crop(tile).unwrap());
    assert_eq!(after.pixel(33, 20).unwrap().blue, 255);
    assert_eq!(after.pixel(33, 29).unwrap(), bg.pixel(33, 29).unwrap());
    assert_eq!(after.pixel(15, 20).unwrap(), before.pixel(15, 20).unwrap());
    assert_eq!(after.pixel(65, 20).unwrap(), before.pixel(65, 20).unwrap());
    assert!(ed.document().node(sid).is_some() && ed.document().node(mark).is_some());
    assert!(
        ed.document()
            .eraser_hits(p(33.0, 29.0), p(33.0, 29.0), 0.0)
            .is_empty()
    );
    let mut repeated = BrushEraseDraft::new(12.0);
    assert!(!repeated.extend(ed.document(), start, end));
    assert!(repeated.finish(ed.document()).is_none());
    let remaining = ed.document().eraser_hits(p(55.0, 20.0), p(55.0, 20.0), 0.0);
    assert_eq!(remaining, BTreeSet::from([mark]));
    let roundtrip: Document =
        serde_json::from_slice(&serde_json::to_vec(ed.document()).unwrap()).unwrap();
    assert_eq!(after, flatten_document(&bg, &roundtrip).unwrap().surface);
    ed.undo().unwrap();
    assert_eq!(
        before,
        flatten_document(&bg, ed.document()).unwrap().surface
    );
    ed.redo().unwrap();
    assert_eq!(after, flatten_document(&bg, ed.document()).unwrap().surface);
}

#[test]
fn eraser_disk_is_round_in_document_space_and_moves_with_a_transformed_group() {
    let shape = rect(DocumentRect::from_xywh(0.0, 0.0, 20.0, 22.0).unwrap());
    let mut group = Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(vec![shape]).unwrap()),
    );
    let gid = group.id();
    group.meta_mut().transform = Transform2D::new(2.0, 0.0, 0.0, 1.0, 8.0, 4.0).unwrap();
    let (mut ed, bg) = scene(vec![group]);
    let mut draft = BrushEraseDraft::new(8.0);
    assert!(draft.extend(ed.document(), p(23.0, 16.0), p(23.0, 16.0)));
    ed.execute(draft.finish(ed.document()).unwrap(), HistoryMerge::Never)
        .unwrap();
    let after = flatten_document(&bg, ed.document()).unwrap().surface;
    for (x, y) in [(23, 16), (25, 16), (23, 18)] {
        assert_eq!(after.pixel(x, y).unwrap(), bg.pixel(x, y).unwrap());
    }
    assert_eq!(after.pixel(29, 16).unwrap().green, 255);
    let before = ed.document().node(gid).unwrap().clone();
    let mut moved = before.clone();
    moved.meta_mut().transform = Transform2D::new(2.0, 0.0, 0.0, 1.0, 18.0, 4.0).unwrap();
    ed.execute(
        EditCommand::Replace {
            id: gid,
            before,
            after: moved,
        },
        HistoryMerge::Never,
    )
    .unwrap();
    let translated = flatten_document(&bg, ed.document()).unwrap().surface;
    assert_eq!(translated.pixel(33, 16).unwrap(), bg.pixel(33, 16).unwrap());
    assert_eq!(translated.pixel(23, 16).unwrap().green, 255);
}

#[test]
fn pending_cancel_noops_and_fully_covered_group_dots() {
    let dot = ink(&[(19.0, 18.0)], 4.0, 1.0, 0.0);
    let id = dot.id();
    let group = Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(vec![dot]).unwrap()),
    );
    let gid = group.id();
    let (mut ed, bg) = scene(vec![group]);
    let before = ed.document().clone();
    let mut draft = BrushEraseDraft::new(9.0);
    assert!(!draft.extend(ed.document(), p(64.0, 43.0), p(61.0, 45.0)));
    assert!(draft.finish(ed.document()).is_none());
    assert!(draft.extend(ed.document(), p(19.0, 18.0), p(19.0, 18.0)));
    let pending = flatten_region_with_brush(
        &bg,
        ed.document(),
        PixelRect::new(0, 0, 80, 48).unwrap(),
        &draft,
    )
    .unwrap();
    assert_eq!(pending, bg);
    assert_eq!(ed.document(), &before);
    ed.execute(draft.finish(ed.document()).unwrap(), HistoryMerge::Never)
        .unwrap();
    assert!(ed.document().node(id).is_none() && ed.document().node(gid).is_none());
    ed.undo().unwrap();
    assert_eq!(&before, ed.document());
}

#[test]
fn soft_edge_on_translucent_annotation_and_crop_boundaries() {
    let mut shape = rect(DocumentRect::from_xywh(0.0, 0.0, 80.0, 48.0).unwrap());
    shape.meta_mut().opacity = Opacity::new(0.5).unwrap();
    let (mut ed, bg) = scene(vec![shape]);
    let original_crop = ed.document().crop();
    let crop = DocumentRect::from_xywh(20.0, 10.0, 45.0, 30.0).unwrap();
    ed.set_crop(crop, HistoryMerge::Never).unwrap();
    let mut draft = BrushEraseDraft::new(7.0);
    draft.extend(ed.document(), p(19.5, 20.5), p(31.5, 20.5));
    ed.execute(draft.finish(ed.document()).unwrap(), HistoryMerge::Never)
        .unwrap();
    ed.set_crop(original_crop, HistoryMerge::Never).unwrap();
    let result = flatten_document(&bg, ed.document()).unwrap().surface;
    assert_eq!(result.pixel(19, 20).unwrap(), result.pixel(7, 20).unwrap());
    assert_eq!(result.pixel(21, 20).unwrap(), bg.pixel(21, 20).unwrap());
    let boundary = result.pixel(34, 22).unwrap();
    assert!(boundary.alpha > 73 && boundary.alpha < result.pixel(7, 20).unwrap().alpha);
}

#[test]
fn copied_objects_keep_their_cut_and_later_strokes_can_cross_it() {
    let line = ink(&[(3.0, 8.0), (58.0, 8.0)], 5.0, 1.0, 0.0);
    let id = line.id();
    let (mut editor, bg) = scene(vec![line]);
    let hole = p(27.0, 8.0);
    let mut brush = BrushEraseDraft::new(10.0);
    brush.extend(editor.document(), hole, hole);
    editor
        .execute(
            brush.finish(editor.document()).unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    assert!(editor.document().hit_test(hole, 0.0).is_none());
    let (duplicate, _) = editor
        .document()
        .duplicate_selection(&BTreeSet::from([id]), (0.0, 18.0))
        .unwrap();
    editor.execute(duplicate, HistoryMerge::Never).unwrap();
    let copy = flatten_document(&bg, editor.document()).unwrap().surface;
    assert_eq!(copy.pixel(27, 26).unwrap(), bg.pixel(27, 26).unwrap());
    assert_eq!(copy.pixel(7, 26).unwrap().red, 255);
    let fresh = ink(&[(27.0, 2.0), (27.0, 40.0)], 5.0, 0.0, 1.0);
    let fresh_id = fresh.id();
    editor.add_node(None, 2, fresh).unwrap();
    let painted = flatten_document(&bg, editor.document()).unwrap().surface;
    assert_eq!(painted.pixel(27, 26).unwrap().blue, 255);
    assert_eq!(editor.document().hit_test(hole, 0.0), Some(fresh_id));
}

#[test]
fn partial_brush_preserves_redaction_and_skips_protected_or_hidden_groups() {
    use runeshot_editor::{EffectRegion, SecureRedactionNode};
    let bounds = DocumentRect::from_xywh(0.0, 0.0, 40.0, 30.0).unwrap();
    let redaction = Node::new(
        NodeId::new(),
        NodeKind::SecureRedaction(SecureRedactionNode {
            region: EffectRegion { bounds },
            fill: Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(),
        }),
    );
    let mut hidden = Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(vec![rect(bounds)]).unwrap()),
    );
    hidden.meta_mut().visible = false;
    let mut locked = Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(vec![rect(bounds)]).unwrap()),
    );
    locked.meta_mut().locked = true;
    let (ed, bg) = scene(vec![hidden, locked, redaction]);
    let mut brush = BrushEraseDraft::new(18.0);
    assert!(!brush.extend(ed.document(), p(3.0, 5.0), p(27.0, 18.0)));
    assert!(brush.finish(ed.document()).is_none());
    let preview = flatten_region_with_brush(
        &bg,
        ed.document(),
        PixelRect::new(0, 0, 40, 30).unwrap(),
        &brush,
    )
    .unwrap();
    assert_eq!(
        preview.pixel(18, 14).unwrap(),
        Rgba8 {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 255
        }
    );
}

/// Isolate the complete brush query plus touched-tile compositor on a 4K, 500-node document.
#[test]
#[ignore = "explicit release-mode performance measurement"]
fn measure_partial_eraser_4k_500_nodes() {
    use runeshot_editor::NodeLocation;
    use std::hint::black_box;
    use std::time::Instant;
    let size = DocumentSize::new(3840.0, 2160.0).unwrap();
    let doc = Document::new(
        Background::new("4K", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let inserts = (0..500_u32)
        .enumerate()
        .map(|(i, n)| {
            let x = f64::from(n % 25) * 150.0 + 8.0;
            let y = f64::from(n / 25) * 100.0 + 48.0;
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: i,
                },
                node: ink(&[(x, y), (x + 146.0, y)], 8.0, 1.0, 0.0),
            }
        })
        .collect();
    editor
        .execute(
            EditCommand::Batch { commands: inserts },
            HistoryMerge::Never,
        )
        .unwrap();
    let surface = PixelSurface::new(3840, 2160, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let mut brush = BrushEraseDraft::new(16.0);
    let mut times = Vec::new();
    let mut from = p(30.0, 48.0);
    for n in 0..200 {
        let to = p(31.0 + f64::from(n) * 7.0, 48.0 + f64::from(n % 3));
        let start = Instant::now();
        if brush.extend(editor.document(), from, to) {
            let left = u32::try_from((30 + n * 7 - 8) / 128).unwrap();
            let right = u32::try_from((31 + n * 7 + 8) / 128).unwrap();
            for col in left..=right {
                let tile = PixelRect::new(col * 128, 0, 128, 128).unwrap();
                black_box(
                    flatten_region_with_brush(&surface, editor.document(), tile, &brush).unwrap(),
                );
            }
        }
        times.push(start.elapsed());
        from = to;
    }
    assert!(brush.finish(editor.document()).is_some());
    times.sort_unstable();
    println!(
        "200 partial eraser updates on 4K/500 strokes, including dirty tile render: p95 {:?}, max {:?}",
        times[189], times[199]
    );
}

fn dense_masked_scene() -> Editor {
    use runeshot_editor::{BrushMask, NodeLocation};
    let size = DocumentSize::new(3840.0, 2160.0).unwrap();
    let doc = Document::new(
        Background::new("dense", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let mut commands = Vec::new();
    for line in 0..32_u32 {
        let points: Vec<_> = (0..2048)
            .map(|i| {
                let x = f64::from(i) * 1.8 + 8.0;
                let y = 400.0 + f64::from(line) * 9.0 + (x * 0.05).sin() * 6.;
                (x, y)
            })
            .collect();
        let node = ink(&points, 6.0, 1.0, 0.0);
        let id = node.id();
        commands.push(EditCommand::Insert {
            location: NodeLocation {
                parent: None,
                index: line as usize,
            },
            node,
        });
        for n in 0..64_u32 {
            let x = 16.0 + f64::from(n) * 54.;
            let y = 400.0 + f64::from(line) * 9.;
            commands.push(EditCommand::BrushMask {
                id,
                index: n as usize,
                attach: true,
                mask: BrushMask {
                    diameter: 8.,
                    clip: editor.document().crop(),
                    local_to_brush: Transform2D::IDENTITY,
                    segments: vec![[p(x, y - 14.), p(x + 5., y + 14.)]],
                },
            });
        }
    }
    editor
        .execute(EditCommand::Batch { commands }, HistoryMerge::Never)
        .unwrap();
    editor
}

/// Dense freehand fixture for eraser tiling and hover: 65,536 stroke samples, 64 existing cuts
/// per line, fast movement crossing one or two tiles per input update.
#[test]
#[ignore = "explicit release-mode performance measurement"]
fn measure_dense_masked_brush() {
    use std::hint::black_box;
    use std::time::{Duration, Instant};
    let editor = dense_masked_scene();
    let surface = PixelSurface::new(3840, 2160, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let preparing = Instant::now();
    let idx = runeshot_editor::EraserPickIndex::new(editor.document());
    println!("dense index build: {:?}", preparing.elapsed());
    let mut brush = BrushEraseDraft::with_index(20., idx.clone());
    // The UI already has the committed display; capture equivalent source-oriented tiles.
    let mut display: std::collections::BTreeMap<_, _> = (0..=26)
        .map(|col| {
            let tile = PixelRect::new(col * 128, 512, 128, 128).unwrap();
            (
                col,
                runeshot_export::flatten_region_excluding(
                    &surface,
                    editor.document(),
                    tile,
                    &BTreeSet::new(),
                )
                .unwrap(),
            )
        })
        .collect();
    let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut from = p(34., 540.);
    for n in 1..=64_u32 {
        let x = 34 + n * 51;
        let y = 540 + n % 3 * 15;
        let to = p(f64::from(x), f64::from(y));
        let start = Instant::now();
        let picked = black_box(idx.pick(editor.document(), to, 3.));
        times[0].push(start.elapsed());
        let start = Instant::now();
        assert!(brush.extend(editor.document(), from, to));
        times[1].push(start.elapsed());
        let start = Instant::now();
        let mut previews = Vec::new();
        for col in (x - 51 - 11) / 128..=(x + 11) / 128 {
            let tile = PixelRect::new(col * 128, 512, 128, 128).unwrap();
            previews.push((
                tile,
                runeshot_export::update_brush_tile(
                    &surface,
                    editor.document(),
                    tile,
                    &brush,
                    [from, to],
                    display[&col].clone(),
                )
                .unwrap(),
            ));
        }
        times[2].push(start.elapsed());
        let start = Instant::now();
        let original = editor.document().eraser_hits(to, to, 3.);
        times[3].push(start.elapsed());
        assert_eq!(picked, original.first().copied());
        // Prepare the equivalent committed scene outside timing; canonical tiles replay all
        // samples/masks and provide a same-build comparison and an exact output oracle.
        let mut reference = editor.document().clone();
        brush
            .finish(editor.document())
            .unwrap()
            .apply(&mut reference)
            .unwrap();
        let start = Instant::now();
        let full: Vec<_> = previews
            .iter()
            .map(|(tile, _)| {
                runeshot_export::flatten_region_excluding(
                    &surface,
                    &reference,
                    *tile,
                    &BTreeSet::new(),
                )
                .unwrap()
            })
            .collect();
        times[4].push(start.elapsed());
        for ((tile, preview), expected) in previews.into_iter().zip(full) {
            assert_eq!(preview, expected);
            display.insert(tile.x / 128, preview);
        }
        from = to;
    }
    let report = |name, mut t: Vec<Duration>| {
        t.sort_unstable();
        println!(
            "{name}: median {:?}, p95 {:?}, max {:?}",
            t[32], t[60], t[63]
        );
    };
    let [pick, extend, paint, full_pick, full_paint] = times;
    report("dense point pick", pick);
    report("dense brush extend", extend);
    report("dense dirty tiles", paint);
    report("reference point pick", full_pick);
    report("reference dirty tiles", full_paint);
}

#[test]
fn indexed_retraced_stroke_matches_reference_pixels_and_picking_after_a_cut() {
    use runeshot_editor::EraserPickIndex;
    // The path leaves and re-enters each small tile in different 32-segment blocks.
    let points: Vec<_> = (0..384)
        .map(|n| {
            let x = f64::from(if n % 128 < 64 { n % 64 } else { 63 - n % 64 }) + 5.0;
            let y = 10.0 + f64::from(n / 128) * 8.0 + (x * 0.2).sin() * 3.;
            (x, y)
        })
        .collect();
    let ink = ink(&points, 3.5, 1.0, 0.0);
    let (mut editor, background) = scene(vec![ink]);
    for x in (8..65).step_by(7) {
        let x = f64::from(x);
        let mut existing = BrushEraseDraft::new(3.0);
        assert!(existing.extend(editor.document(), p(x, 0.), p(x, 37.)));
        editor
            .execute(
                existing.finish(editor.document()).unwrap(),
                HistoryMerge::Never,
            )
            .unwrap();
    }
    let doc = editor.document();
    let idx = EraserPickIndex::new(doc);
    for x in (0..80).step_by(2) {
        for y in (0..48).step_by(3) {
            let point = p(f64::from(x), f64::from(y));
            assert_eq!(
                idx.pick(doc, point, 1.),
                doc.eraser_hits(point, point, 1.).first().copied()
            );
        }
    }
    let mut brush = BrushEraseDraft::with_index(9., idx);
    assert!(brush.extend(doc, p(4., 9.), p(68., 22.)));
    let mut committed = doc.clone();
    brush.finish(doc).unwrap().apply(&mut committed).unwrap();
    let expected = flatten_document(&background, &committed).unwrap().surface;
    for x in (0..75).step_by(5) {
        for y in (0..42).step_by(7) {
            let region = PixelRect::new(x, y, 5, 7).unwrap();
            assert_eq!(
                flatten_region_with_brush(&background, doc, region, &brush).unwrap(),
                expected.crop(region).unwrap()
            );
        }
    }
}

#[test]
fn incremental_tile_keeps_earlier_brush_edges_and_updates_filter_neighbors() {
    use runeshot_editor::{BlurNode, EffectRegion};
    use runeshot_export::{flatten_region_excluding, update_brush_tile};
    let bounds = DocumentRect::from_xywh(1.0, 1.0, 77.0, 46.0).unwrap();
    for with_filter in [false, true] {
        let mut nodes = vec![rect(bounds), ink(&[(2., 10.), (78., 35.)], 4., 1., 0.)];
        if with_filter {
            nodes.push(Node::new(
                NodeId::new(),
                NodeKind::Blur(BlurNode {
                    region: EffectRegion { bounds },
                    radius: 8.,
                }),
            ));
        }
        let (editor, background) = scene(nodes);
        let doc = editor.document();
        let mut brush = BrushEraseDraft::new(6.5);
        let tile = PixelRect::new(22, 3, 28, 38).unwrap();
        let mut display =
            flatten_region_excluding(&background, doc, tile, &BTreeSet::new()).unwrap();
        let mut last = p(18., 16.);
        for next in [
            p(18., 22.),
            p(29., 22.),
            p(46., 12.),
            p(68., 39.),
            p(12., 34.),
        ] {
            assert!(brush.extend(doc, last, next));
            display =
                update_brush_tile(&background, doc, tile, &brush, [last, next], display).unwrap();
            assert_eq!(
                display,
                flatten_region_with_brush(&background, doc, tile, &brush).unwrap()
            );
            last = next;
        }
    }
}
