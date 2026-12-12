use runeshot_domain::{DipPoint, DipRect, DocumentPoint, DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, CanvasTransform, ColorProfile, Document, EditCommand, Editor, HistoryLimits,
    HistoryMerge, Node, NodeId, NodeKind, Rgba, StrokeNode, StrokeSample, StrokeStyle,
};
use runeshot_export::{PixelFormat, PixelRect, PixelSurface, Rgba8, flatten_document};

#[test]
fn cropped_asymmetric_image_and_annotation_rotate_together_through_history() {
    let size = DocumentSize::new(8.0, 5.0).unwrap();
    let doc = Document::new(
        Background::new("pattern", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let mut background = PixelSurface::new(8, 5, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    for y in 0..5 {
        for x in 0..8 {
            background
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: u8::try_from(x).unwrap(),
                        green: u8::try_from(y).unwrap(),
                        blue: 19,
                        alpha: 255,
                    },
                )
                .unwrap();
        }
    }
    let landmark = DocumentPoint::new(3.5, 1.5).unwrap();
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::Stroke(StrokeNode {
                    samples: vec![StrokeSample::new(landmark, 1.0, 0.0, 0.0, 0).unwrap()],
                    style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 3.0).unwrap(),
                }),
            ),
        )
        .unwrap();
    let render = |editor: &Editor| {
        flatten_document(&background, editor.document())
            .unwrap()
            .surface
    };
    let initial = render(&editor);
    let before = (editor.document().crop(), 0);
    let crop = DocumentRect::from_xywh(2.0, 1.0, 5.0, 3.0).unwrap();
    editor
        .execute(
            EditCommand::SetCropOrientation {
                before,
                after: (crop, 1),
            },
            HistoryMerge::Never,
        )
        .unwrap();
    let right = render(&editor);
    assert_eq!((right.width(), right.height()), (3, 5));
    for y in 0..3 {
        for x in 0..5 {
            assert_eq!(
                right.pixel(2 - y, x).unwrap(),
                initial.pixel(2 + x, 1 + y).unwrap()
            );
        }
    }
    editor.undo().unwrap();
    assert_eq!(render(&editor), initial);
    editor.redo().unwrap();
    for turns in 2..=4 {
        editor
            .execute(
                EditCommand::SetCropOrientation {
                    before: (crop, turns - 1),
                    after: (crop, turns % 4),
                },
                HistoryMerge::Never,
            )
            .unwrap();
    }
    assert_eq!(
        render(&editor),
        initial.crop(PixelRect::new(2, 1, 5, 3).unwrap()).unwrap()
    );
    let revision = editor.revision();
    assert!(
        editor
            .execute(
                EditCommand::SetCropOrientation {
                    before: (crop, 0),
                    after: (crop, 4)
                },
                HistoryMerge::Never
            )
            .is_err()
    );
    assert_eq!(editor.revision(), revision);
    assert_eq!(editor.document().quarter_turns(), 0);
}

#[test]
fn quarter_turn_transform_normalizes_crop_and_preserves_source_under_zoom_anchor() {
    let size = DocumentSize::new(820.0, 510.0).unwrap();
    let mut canvas = CanvasTransform::new(
        DipRect::from_xywh(20.0, 30.0, 260.0, 300.0).unwrap(),
        size,
        1.25,
    )
    .unwrap();
    let crop = DocumentRect::from_xywh(200.0, 100.0, 300.0, 115.0).unwrap();
    let source = DocumentPoint::new(400.0, 212.0).unwrap();
    for turns in 0..4 {
        canvas.set_fit();
        canvas.set_quarter_turns(turns);
        let display = canvas.document_to_viewport(source);
        let bounds = canvas.document_rect_to_viewport(crop);
        assert!(bounds.contains_point(display));
        let mapped = canvas.viewport_to_document(display);
        assert!((mapped.x() - source.x()).abs() < 1e-9 && (mapped.y() - source.y()).abs() < 1e-9);
        let ratio = bounds.size().width() / bounds.size().height();
        let expected = if turns % 2 == 0 {
            300.0 / 115.0
        } else {
            115.0 / 300.0
        };
        assert!((ratio - expected).abs() < 1e-9);
        let anchor = DipPoint::new(display.x(), display.y()).unwrap();
        canvas.set_manual_zoom_around(2.0, anchor).unwrap();
        let anchored = canvas.viewport_to_document(anchor);
        assert!(
            (anchored.x() - source.x()).abs() < 1e-9 && (anchored.y() - source.y()).abs() < 1e-9
        );
        assert!(canvas.visible_document_rect().contains_point(source));
    }
}
