use std::{collections::BTreeSet, io::Cursor};

use runeshot_domain::{DocumentRect, DocumentSize};
use runeshot_editor::{
    Background, BlurNode, ColorProfile, Document, Editor, EffectRegion, FillStyle, GroupNode,
    HistoryLimits, HistoryMerge, LineNode, Node, NodeId, NodeKind, Opacity, Rgba,
    SecureRedactionNode, ShapeNode, StrokeStyle, Transform2D,
};
use runeshot_export::{
    FlattenError, PixelFormat, PixelSurface, PngOptions, Rgba8, encode_png, flatten_document,
};

fn setup() -> (Editor, PixelSurface) {
    let size = DocumentSize::new(4.0, 4.0).unwrap();
    let document = Document::new(
        Background::new("source", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let editor = Editor::new(document, HistoryLimits::default()).unwrap();
    let mut pixels = PixelSurface::new(4, 4, PixelFormat::Bgra8, Rgba8::TRANSPARENT).unwrap();
    for y in 0..4 {
        for x in 0..4 {
            pixels
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: 10 + u8::try_from(x * 30).unwrap(),
                        green: 20 + u8::try_from(y * 30).unwrap(),
                        blue: 200,
                        alpha: 255,
                    },
                )
                .unwrap();
        }
    }
    (editor, pixels)
}

#[test]
fn highlighter_multiplies_the_backdrop_once_per_object() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{BlendMode, StrokeNode, StrokeSample};
    let (mut editor, source) = setup();
    let sample =
        |x| StrokeSample::new(DocumentPoint::new(x, 1.5).unwrap(), 1.0, 0.0, 0.0, 0).unwrap();
    let highlight = || {
        let mut node = Node::new(
            NodeId::new(),
            NodeKind::Highlight(StrokeNode {
                samples: vec![sample(0.0), sample(4.0), sample(0.0)],
                style: StrokeStyle::new(Rgba::new(1.0, 1.0, 0.0, 1.0).unwrap(), 3.0).unwrap(),
            }),
        );
        node.meta_mut().blend_mode = BlendMode::Multiply;
        node.meta_mut().opacity = Opacity::new(0.35).unwrap();
        node
    };
    editor.add_node(None, 0, highlight()).unwrap();
    let once = flatten_document(&source, editor.document())
        .unwrap()
        .surface
        .pixel(1, 1)
        .unwrap();
    assert_eq!(
        once,
        Rgba8 {
            red: 40,
            green: 50,
            blue: 130,
            alpha: 255
        }
    );
    editor.add_node(None, 1, highlight()).unwrap();
    let twice = flatten_document(&source, editor.document())
        .unwrap()
        .surface
        .pixel(1, 1)
        .unwrap();
    assert_eq!(
        twice,
        Rgba8 {
            red: 40,
            green: 50,
            blue: 85,
            alpha: 255
        }
    );
}

#[test]
fn dash_gaps_are_visible_and_text_measurement_tracks_width_and_line_height() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{LineCap, StrokePattern, TextAlign, TextStyle};
    let size = DocumentSize::new(64.0, 16.0).unwrap();
    let mut editor = Editor::new(
        Document::new(
            Background::new("dash", size, ColorProfile::Srgb).unwrap(),
            size,
        )
        .unwrap(),
        HistoryLimits::default(),
    )
    .unwrap();
    let source = PixelSurface::new(64, 16, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let red = Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap();
    let mut style = StrokeStyle::new(red, 2.0).unwrap();
    style.pattern = StrokePattern::Dash;
    style.cap = LineCap::Butt;
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::Line(LineNode {
                    start: DocumentPoint::new(2.0, 8.0).unwrap(),
                    end: DocumentPoint::new(62.0, 8.0).unwrap(),
                    style,
                }),
            ),
        )
        .unwrap();
    let out = flatten_document(&source, editor.document())
        .unwrap()
        .surface;
    assert_eq!(out.pixel(4, 8).unwrap().alpha, 255);
    assert_eq!(out.pixel(9, 8).unwrap().alpha, 0);
    assert_eq!(out.pixel(13, 8).unwrap().alpha, 255);
    let mut style = TextStyle {
        font_family: "Segoe UI".into(),
        font_size: 16.0,
        color: red,
        bold: false,
        italic: false,
        align: TextAlign::Start,
        line_height: 1.2,
    };
    let text = "One two three four";
    let (auto_width, one_line) = runeshot_export::measure_text(text, &style, None).unwrap();
    let (wrapped_width, wrapped_height) =
        runeshot_export::measure_text(text, &style, Some(52.0)).unwrap();
    assert!(auto_width > wrapped_width && wrapped_height > one_line);
    style.line_height = 2.0;
    assert!(
        runeshot_export::measure_text(text, &style, Some(52.0))
            .unwrap()
            .1
            > wrapped_height
    );
}

#[test]
fn fitted_text_wraps_and_keeps_glyphs_inside_a_short_drawn_box() {
    use runeshot_editor::{TextAlign, TextLayout, TextNode, TextStyle};
    use runeshot_export::text_box_metrics;

    let size = DocumentSize::new(120.0, 100.0).unwrap();
    let document = Document::new(
        Background::new("source", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let bounds = DocumentRect::from_xywh(22.0, 32.0, 78.0, 28.0).unwrap();
    let source = PixelSurface::new(120, 100, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let mut editor = Editor::new(document, HistoryLimits::default()).unwrap();
    let text = TextNode {
        auto_width: false,
        layout: TextLayout::Fitted,
        bounds,
        text: "Ágj Wrap this\nSecond line".into(),
        style: TextStyle {
            font_family: "Segoe UI".into(),
            font_size: 26.0,
            color: Rgba::new(1.0, 1.0, 1.0, 1.0).unwrap(),
            bold: false,
            italic: true,
            align: TextAlign::Center,
            line_height: 1.15,
        },
    };
    let fitted = text_box_metrics(&text.text, &text.style, Some(bounds.size())).unwrap();
    assert!(fitted.font_size < text.style.font_size);
    assert!(fitted.width <= bounds.size().width() && fitted.height <= bounds.size().height());
    let larger = DocumentSize::new(234.0, 112.0).unwrap();
    assert_eq!(
        text_box_metrics(&text.text, &text.style, Some(larger))
            .unwrap()
            .font_size,
        text.style.font_size
    );
    editor
        .add_node(None, 0, Node::new(NodeId::new(), NodeKind::Text(text)))
        .unwrap();
    let output = flatten_document(&source, editor.document()).unwrap();
    let mut line_pixels = [0, 0];
    for y in 0..100 {
        for x in 0..120 {
            if output.surface.pixel(x, y).unwrap().alpha > 0 {
                assert!((22..100).contains(&x) && (32..60).contains(&y));
                line_pixels[usize::from(y >= 46)] += 1;
            }
        }
    }
    assert!(
        line_pixels.into_iter().all(|count| count > 10),
        "{line_pixels:?}"
    );
}

#[test]
fn wide_arrow_tip_ends_at_the_requested_point_for_round_and_square_shafts() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{ArrowHead, ArrowNode, LineCap};

    let size = DocumentSize::new(256.0, 128.0).unwrap();
    let source = PixelSurface::new(256, 128, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    for cap in [LineCap::Round, LineCap::Square, LineCap::Butt] {
        let doc = Document::new(
            Background::new("arrow", size, ColorProfile::Srgb).unwrap(),
            size,
        )
        .unwrap();
        let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
        let mut style = StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 32.0).unwrap();
        style.cap = cap;
        editor
            .add_node(
                None,
                0,
                Node::new(
                    NodeId::new(),
                    NodeKind::Arrow(ArrowNode {
                        line: LineNode {
                            start: DocumentPoint::new(32.0, 64.0).unwrap(),
                            end: DocumentPoint::new(228.0, 64.0).unwrap(),
                            style,
                        },
                        head_size: 40.0,
                        start_head: ArrowHead::None,
                        end_head: ArrowHead::Triangle,
                    }),
                ),
            )
            .unwrap();
        let output = flatten_document(&source, editor.document())
            .unwrap()
            .surface;
        let alpha = |x, y| output.pixel(x, y).unwrap().alpha;
        assert_eq!(alpha(130, 43), 0, "shaft side, {cap:?}");
        assert!(alpha(181, 43) > 200, "head shoulder, {cap:?}");
        assert!(alpha(195, 64) > 200, "joined shaft and head, {cap:?}");
        assert!(
            alpha(226, 64) > 100,
            "visible point at the endpoint, {cap:?}"
        );
        for y in 40..88 {
            assert_eq!(alpha(228, y), 0, "paint beyond the endpoint, {cap:?}");
        }
    }
}

#[test]
fn short_double_open_arrow_keeps_both_tips_flush_and_selects_only_paint() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{ArrowHead, ArrowNode};

    let at = |x, y| DocumentPoint::new(x, y).unwrap();
    let size = DocumentSize::new(128.0, 128.0).unwrap();
    let source = PixelSurface::new(128, 128, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let doc = Document::new(
        Background::new("double-open-arrow", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let id = NodeId::new();
    let node = Node::new(
        id,
        NodeKind::Arrow(ArrowNode {
            line: LineNode {
                start: at(108.0, 64.0),
                end: at(84.0, 64.0),
                style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 32.0).unwrap(),
            },
            head_size: 40.0,
            start_head: ArrowHead::Open,
            end_head: ArrowHead::Open,
        }),
    );
    let bounds = node.local_bounds().unwrap();
    assert_eq!((bounds.left(), bounds.right()), (84.0, 108.0));
    editor.add_node(None, 0, node).unwrap();
    let output = flatten_document(&source, editor.document())
        .unwrap()
        .surface;
    for x in [85, 106] {
        assert!(output.pixel(x, 64).unwrap().alpha > 150);
        assert_eq!(
            editor.document().hit_test(at(f64::from(x), 64.0), 0.0),
            Some(id)
        );
    }
    for x in [83, 96, 108] {
        assert_eq!(output.pixel(x, 64).unwrap().alpha, 0);
        if x != 108 {
            assert_eq!(
                editor.document().hit_test(at(f64::from(x), 64.0), 0.0),
                None
            );
        }
    }
}

#[test]
fn mixed_annotations_include_outlines_arrow_heads_shaped_text_and_badge_numbers() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{ArrowHead, ArrowNode, StepBadgeNode, TextAlign, TextNode, TextStyle};
    let size = DocumentSize::new(160.0, 80.0).unwrap();
    let doc = Document::new(
        Background::new("mixed", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let source = PixelSurface::new(160, 80, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let red = Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap();
    let white = Rgba::new(1.0, 1.0, 1.0, 1.0).unwrap();
    let outline = StrokeStyle::new(red, 2.0).unwrap();
    let box_shape = |x| ShapeNode {
        bounds: DocumentRect::from_xywh(x, 4.0, 32.0, 24.0).unwrap(),
        style: FillStyle {
            stroke: Some(outline.clone()),
            fill: None,
            corner_radius: 8.0,
            corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
        },
    };
    let step = StepBadgeNode {
        center: DocumentPoint::new(132.0, 18.0).unwrap(),
        radius: 15.0,
        number: 12,
        fill: red,
        text_color: white,
    };
    let nodes = [
        NodeKind::Rectangle(box_shape(4.0)),
        NodeKind::Ellipse(box_shape(42.0)),
        NodeKind::Arrow(ArrowNode {
            line: LineNode {
                start: DocumentPoint::new(80.0, 16.0).unwrap(),
                end: DocumentPoint::new(112.0, 16.0).unwrap(),
                style: outline,
            },
            head_size: 12.0,
            start_head: ArrowHead::None,
            end_head: ArrowHead::Triangle,
        }),
        NodeKind::StepBadge(step),
        NodeKind::Text(TextNode {
            auto_width: false,
            layout: runeshot_editor::TextLayout::Legacy,
            bounds: DocumentRect::from_xywh(2.0, 32.0, 145.0, 46.0).unwrap(),
            text: "Žuta\nمرحبا".into(),
            style: TextStyle {
                font_family: "Segoe UI".into(),
                font_size: 15.0,
                color: white,
                bold: true,
                italic: false,
                line_height: 1.2,
                align: TextAlign::Start,
            },
        }),
    ];
    for (i, kind) in nodes.into_iter().enumerate() {
        editor
            .add_node(None, i, Node::new(NodeId::new(), kind))
            .unwrap();
    }
    let output = flatten_document(&source, editor.document()).unwrap();
    assert_eq!(output.notices, Vec::<runeshot_export::RenderNotice>::new());
    for (x, y) in [(4, 4), (18, 16), (42, 4), (56, 16)] {
        assert_eq!(output.surface.pixel(x, y).unwrap().alpha, 0);
    }
    for (x, y) in [(18, 4), (56, 4), (101, 19), (87, 16)] {
        assert!(output.surface.pixel(x, y).unwrap().alpha > 100);
    }
    let white_count = |x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
        y.flat_map(|y| x.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = output.surface.pixel(x, y).unwrap();
                p.green > 200 && p.blue > 200 && p.alpha > 128
            })
            .count()
    };
    assert!(white_count(117..147, 4..32) > 8, "two white badge digits");
    assert!(white_count(2..145, 32..53) > 5, "first shaped line");
    assert!(white_count(2..145, 53..78) > 5, "second shaped line");
}

#[test]
fn pixelation_averages_each_clipped_block_and_tile_matches_the_full_image() {
    use runeshot_editor::PixelateNode;
    let (mut editor, source) = setup();
    let rect = DocumentRect::from_xywh(1.0, 1.0, 3.0, 3.0).unwrap();
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::Pixelate(PixelateNode {
                    region: EffectRegion { bounds: rect },
                    block_size: 2.0,
                }),
            ),
        )
        .unwrap();
    let output = flatten_document(&source, editor.document()).unwrap();
    assert_eq!(output.notices, Vec::<runeshot_export::RenderNotice>::new());
    assert_eq!(
        output.surface.pixel(1, 1).unwrap(),
        Rgba8 {
            red: 55,
            green: 65,
            blue: 200,
            alpha: 255
        }
    );
    assert_eq!(
        output.surface.pixel(2, 2).unwrap(),
        output.surface.pixel(1, 1).unwrap()
    );
    assert_eq!(
        output.surface.pixel(3, 3).unwrap(),
        source.pixel(3, 3).unwrap()
    );
    assert_eq!(
        output.surface.pixel(0, 2).unwrap(),
        source.pixel(0, 2).unwrap()
    );
    let tile = runeshot_export::PixelRect::new(2, 2, 1, 1).unwrap();
    assert_eq!(
        runeshot_export::flatten_region_excluding(
            &source,
            editor.document(),
            tile,
            &BTreeSet::new()
        )
        .unwrap(),
        output.surface.crop(tile).unwrap()
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "keeps the stacked scene and its parity assertions together"
)]
fn erased_stroke_tiles_match_stacked_rotated_effects_and_redaction_hides_covered_source() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{PixelateNode, StrokeNode, StrokeSample};
    use runeshot_export::{PixelRect, flatten_region_excluding};
    let size = DocumentSize::new(32.0, 24.0).unwrap();
    let doc = Document::new(
        Background::new("effects", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let mut source = PixelSurface::new(32, 24, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    for y in 0..24 {
        for x in 0..32 {
            source
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: u8::try_from(x * 7).unwrap(),
                        green: u8::try_from(y * 10).unwrap(),
                        blue: u8::try_from(x * 3 + y * 4).unwrap(),
                        alpha: 190,
                    },
                )
                .unwrap();
        }
    }
    let mut second = source.clone();
    for y in 6..15 {
        for x in 10..19 {
            second
                .set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: 255,
                        green: 0,
                        blue: 255,
                        alpha: 255,
                    },
                )
                .unwrap();
        }
    }
    let region = |x, y, w, h| EffectRegion {
        bounds: DocumentRect::from_xywh(x, y, w, h).unwrap(),
    };
    let redact = Node::new(
        NodeId::new(),
        NodeKind::SecureRedaction(SecureRedactionNode {
            region: region(10.0, 6.0, 9.0, 9.0),
            fill: Rgba::new(0.03, 0.04, 0.05, 1.0).unwrap(),
        }),
    );
    let mut blur = Node::new(
        NodeId::new(),
        NodeKind::Blur(BlurNode {
            region: region(3.0, 2.0, 23.0, 18.0),
            radius: 3.0,
        }),
    );
    blur.meta_mut().transform = Transform2D::new(1.0, 0.1, -0.2, 1.0, 1.5, 0.0).unwrap();
    let mut mosaic = Node::new(
        NodeId::new(),
        NodeKind::Pixelate(PixelateNode {
            region: region(0.0, 0.0, 32.0, 24.0),
            block_size: 5.0,
        }),
    );
    mosaic.meta_mut().transform = Transform2D::new(1.0, 0.12, -0.05, 1.0, 0.25, -0.625).unwrap();
    for (i, n) in [redact, blur, mosaic].into_iter().enumerate() {
        editor.add_node(None, i, n).unwrap();
    }
    let baseline = flatten_document(&source, editor.document())
        .unwrap()
        .surface;
    assert_eq!(
        baseline,
        flatten_document(&second, editor.document())
            .unwrap()
            .surface
    );
    let id = NodeId::new();
    editor
        .add_node(
            None,
            3,
            Node::new(
                id,
                NodeKind::Stroke(StrokeNode {
                    samples: vec![
                        StrokeSample::new(DocumentPoint::new(13.0, 9.0).unwrap(), 1.0, 0.0, 0.0, 0)
                            .unwrap(),
                    ],
                    style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 9.0).unwrap(),
                }),
            ),
        )
        .unwrap();
    for (x, y, w, h) in [
        (0, 0, 5, 6),
        (12, 5, 3, 3),
        (8, 6, 13, 7),
        (25, 17, 7, 7),
        (15, 12, 1, 1),
    ] {
        let tile = PixelRect::new(x, y, w, h).unwrap();
        assert_eq!(
            flatten_region_excluding(&source, editor.document(), tile, &BTreeSet::from([id]))
                .unwrap(),
            baseline.crop(tile).unwrap()
        );
    }
}

#[test]
fn translucent_pencil_retrace_round_dot_tile_and_png_match() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{StrokeNode, StrokeSample};
    use runeshot_export::{PixelRect, flatten_region_excluding};

    let size = DocumentSize::new(32.0, 32.0).unwrap();
    let doc = Document::new(
        Background::new("pen", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
    let source = PixelSurface::new(32, 32, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    let make_stroke = |samples: &[(f64, f64)]| {
        let mut node = Node::new(
            NodeId::new(),
            NodeKind::Stroke(StrokeNode {
                style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 4.0).unwrap(),
                samples: samples
                    .iter()
                    .map(|&(x, y)| {
                        StrokeSample::new(DocumentPoint::new(x, y).unwrap(), 1.0, 0.0, 0.0, 0)
                            .unwrap()
                    })
                    .collect(),
            }),
        );
        node.meta_mut().opacity = Opacity::new(0.5).unwrap();
        node
    };
    editor
        .add_node(
            None,
            0,
            make_stroke(&[
                (-10.0, 6.0),
                (26.0, 6.0),
                (4.0, 6.0),
                (14.0, 16.0),
                (14.0, 1.0),
            ]),
        )
        .unwrap();
    let dot = make_stroke(&[(15.5, 24.5)]);
    let dot_id = dot.id();
    editor.add_node(None, 1, dot).unwrap();
    let rendered = flatten_document(&source, editor.document())
        .unwrap()
        .surface;
    for (x, y) in [(0, 6), (7, 6), (14, 6), (15, 24)] {
        assert_eq!(
            rendered.pixel(x, y).unwrap(),
            Rgba8 {
                red: 255,
                green: 0,
                blue: 0,
                alpha: 128
            }
        );
    }
    assert_eq!(rendered.pixel(18, 24).unwrap(), Rgba8::TRANSPARENT);
    assert!(
        rendered
            .bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| (1..128).contains(&pixel[3]))
    );
    let region = PixelRect::new(8, 4, 14, 24).unwrap();
    assert_eq!(
        flatten_region_excluding(&source, editor.document(), region, &BTreeSet::new()).unwrap(),
        rendered.crop(region).unwrap()
    );
    let erased = flatten_region_excluding(
        &source,
        editor.document(),
        region,
        &BTreeSet::from([dot_id]),
    )
    .unwrap();
    assert_eq!(erased.pixel(15 - 8, 24 - 4).unwrap(), Rgba8::TRANSPARENT);
    assert_eq!(
        erased.pixel(14 - 8, 6 - 4).unwrap(),
        rendered.pixel(14, 6).unwrap()
    );
    let mut png = png::Decoder::new(Cursor::new(
        encode_png(&rendered, PngOptions::default()).unwrap(),
    ))
    .read_info()
    .unwrap();
    let mut decoded = vec![0; png.output_buffer_size().unwrap()];
    png.next_frame(&mut decoded).unwrap();
    assert_eq!(decoded, rendered.bytes());
}

#[test]
fn secure_redaction_replaces_source_pixels_even_when_node_opacity_is_zero() {
    let (mut editor, source) = setup();
    let mut redaction = Node::new(
        NodeId::new(),
        NodeKind::SecureRedaction(SecureRedactionNode {
            region: EffectRegion {
                bounds: DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
            },
            fill: Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(),
        }),
    );
    redaction.meta_mut().opacity = Opacity::new(0.0).unwrap();
    editor.add_node(None, 0, redaction).unwrap();
    let flattened = flatten_document(&source, editor.document()).unwrap();

    for y in 1..3 {
        for x in 1..3 {
            assert_eq!(
                flattened.surface.pixel(x, y).unwrap(),
                Rgba8 {
                    red: 0,
                    green: 0,
                    blue: 0,
                    alpha: 255,
                }
            );
        }
    }
    assert_eq!(
        flattened.surface.pixel(0, 0).unwrap(),
        source.pixel(0, 0).unwrap()
    );

    let png = encode_png(&flattened.surface, PngOptions::default()).unwrap();
    let mut reader = png::Decoder::new(Cursor::new(png)).read_info().unwrap();
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut decoded).unwrap();
    let decoded = &decoded[..info.buffer_size()];
    for (x, y) in [(1_usize, 1_usize), (2, 1), (1, 2), (2, 2)] {
        let offset = (y * 4 + x) * 4;
        assert_eq!(&decoded[offset..offset + 4], &[0, 0, 0, 255]);
    }
}

#[test]
fn secure_redaction_conservatively_covers_fractional_pixel_intersections() {
    let (mut editor, source) = setup();
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::SecureRedaction(SecureRedactionNode {
                    region: EffectRegion {
                        // This strip intersects two pixels but contains neither pixel centre.
                        bounds: DocumentRect::from_xywh(0.9, 0.1, 0.2, 0.8).unwrap(),
                    },
                    fill: Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(),
                }),
            ),
        )
        .unwrap();

    let flattened = flatten_document(&source, editor.document()).unwrap();
    for x in 0..=1 {
        assert_eq!(
            flattened.surface.pixel(x, 0).unwrap(),
            Rgba8 {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 255,
            }
        );
    }
}

#[test]
fn secure_redaction_conservatively_covers_rotated_pixel_intersections() {
    let (mut editor, source) = setup();
    let angle = std::f64::consts::FRAC_PI_4;
    let mut redaction = Node::new(
        NodeId::new(),
        NodeKind::SecureRedaction(SecureRedactionNode {
            region: EffectRegion {
                bounds: DocumentRect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap(),
            },
            fill: Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(),
        }),
    );
    redaction.meta_mut().transform = Transform2D::new(
        angle.cos(),
        angle.sin(),
        -angle.sin(),
        angle.cos(),
        2.0,
        1.0,
    )
    .unwrap();
    editor.add_node(None, 0, redaction).unwrap();

    let flattened = flatten_document(&source, editor.document()).unwrap();
    for (x, y) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
        assert_eq!(
            flattened.surface.pixel(x, y).unwrap(),
            Rgba8 {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 255,
            }
        );
    }
}

#[test]
fn blur_filters_the_composited_scene_and_preview_tiles_include_the_halo() {
    let (mut editor, source) = setup();
    let id = NodeId::new();
    editor
        .add_node(
            None,
            0,
            Node::new(
                id,
                NodeKind::Blur(BlurNode {
                    region: EffectRegion {
                        bounds: DocumentRect::from_xywh(0.0, 0.0, 4.0, 4.0).unwrap(),
                    },
                    radius: 3.0,
                }),
            ),
        )
        .unwrap();

    let flattened = flatten_document(&source, editor.document()).unwrap();
    assert_ne!(
        flattened.surface.pixel(0, 0).unwrap(),
        source.pixel(0, 0).unwrap()
    );
    assert_eq!(
        flattened.notices,
        Vec::<runeshot_export::RenderNotice>::new()
    );
    let rect = runeshot_export::PixelRect::new(1, 0, 2, 2).unwrap();
    assert_eq!(
        runeshot_export::flatten_region_excluding(
            &source,
            editor.document(),
            rect,
            &BTreeSet::new()
        )
        .unwrap(),
        flattened.surface.crop(rect).unwrap()
    );
}

#[test]
fn basic_fill_and_integral_crop_are_deterministic() {
    let (mut editor, source) = setup();
    editor
        .add_node(
            None,
            0,
            Node::new(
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
            ),
        )
        .unwrap();
    editor
        .set_crop(
            DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();

    let flattened = flatten_document(&source, editor.document()).unwrap();
    assert_eq!(
        (flattened.surface.width(), flattened.surface.height()),
        (2, 2)
    );
    assert_eq!(
        flattened.surface.pixel(0, 0).unwrap(),
        Rgba8 {
            red: 255,
            green: 0,
            blue: 0,
            alpha: 255,
        }
    );
    assert_eq!(
        flattened.notices,
        Vec::<runeshot_export::RenderNotice>::new()
    );
}

#[test]
fn background_size_mismatch_and_fractional_crop_fail_closed() {
    let (mut editor, _) = setup();
    let wrong = PixelSurface::new(3, 4, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    assert!(flatten_document(&wrong, editor.document()).is_err());

    editor
        .set_crop(
            DocumentRect::from_xywh(0.5, 0.0, 2.0, 2.0).unwrap(),
            HistoryMerge::Never,
        )
        .unwrap();
    let source = PixelSurface::new(4, 4, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
    assert!(flatten_document(&source, editor.document()).is_err());
}

#[test]
fn overflowing_composed_transform_returns_error_instead_of_panicking() {
    let (mut editor, source) = setup();
    let scale = Transform2D::new(1.0e154, 0.0, 0.0, 1.0e154, 0.0, 0.0).unwrap();
    let mut line = Node::new(
        NodeId::new(),
        NodeKind::Line(LineNode {
            start: runeshot_domain::DocumentPoint::new(2.0, 2.0).unwrap(),
            end: runeshot_domain::DocumentPoint::new(3.0, 3.0).unwrap(),
            style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 1.0).unwrap(),
        }),
    );
    line.meta_mut().transform = scale;
    let mut group = Node::new(
        NodeId::new(),
        NodeKind::Group(GroupNode::new(vec![line]).unwrap()),
    );
    group.meta_mut().transform = scale;
    editor.add_node(None, 0, group).unwrap();

    assert!(matches!(
        flatten_document(&source, editor.document()),
        Err(FlattenError::InvalidTransform)
    ));
}

#[test]
fn excessive_raster_work_is_rejected_before_rendering() {
    let size = DocumentSize::new(1024.0, 1024.0).unwrap();
    let document = Document::new(
        Background::new("large-source", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let mut editor = Editor::new(document, HistoryLimits::default()).unwrap();
    let children = (0..240)
        .map(|_| {
            Node::new(
                NodeId::new(),
                NodeKind::Rectangle(ShapeNode {
                    bounds: DocumentRect::from_xywh(0.0, 0.0, 1024.0, 1024.0).unwrap(),
                    style: FillStyle {
                        fill: Some(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap()),
                        stroke: None,
                        corner_radius: 0.0,
                        corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
                    },
                }),
            )
        })
        .collect();
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::Group(GroupNode::new(children).unwrap()),
            ),
        )
        .unwrap();
    let source = PixelSurface::new(1024, 1024, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();

    assert!(matches!(
        flatten_document(&source, editor.document()),
        Err(FlattenError::ComplexityLimitExceeded {
            resource: "raster candidate pixels",
            ..
        })
    ));
}

#[test]
fn canvas_growth_preserves_capture_pixels_and_fills_only_the_added_bands() {
    use runeshot_domain::DocumentPoint;
    use runeshot_export::{
        DARK_CANVAS_FILL, LIGHT_CANVAS_FILL, PixelRect, canvas_bounds, flatten_canvas,
    };

    let (mut editor, source) = setup();
    let red = Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap();
    let mut line = Node::new(
        NodeId::new(),
        NodeKind::Line(LineNode {
            start: DocumentPoint::new(-2.0, -2.0).unwrap(),
            end: DocumentPoint::new(7.0, 5.0).unwrap(),
            style: StrokeStyle::new(red, 2.0).unwrap(),
        }),
    );
    line.meta_mut().transform = Transform2D::translation(0.0, -1.0).unwrap();
    editor.add_node(None, 0, line).unwrap();
    editor
        .add_node(
            None,
            1,
            Node::new(
                NodeId::new(),
                NodeKind::SecureRedaction(SecureRedactionNode {
                    region: EffectRegion {
                        bounds: DocumentRect::from_edges(-12.0, -12.0, 3.0, 2.0).unwrap(),
                    },
                    fill: Rgba::new(0.0, 0.0, 0.0, 1.0).unwrap(),
                }),
            ),
        )
        .unwrap();

    let document = editor.document();
    let bounds = canvas_bounds(document).unwrap();
    assert_eq!(
        bounds,
        DocumentRect::from_edges(-3.0, -4.0, 8.0, 5.0).unwrap()
    );
    let original = flatten_document(&source, document).unwrap().surface;
    let capture_position = PixelRect::new(3, 4, 4, 4).unwrap();
    let preview = flatten_canvas(&source, document, None).unwrap().surface;
    assert_eq!(preview.pixel(10, 0).unwrap(), Rgba8::TRANSPARENT);
    assert_eq!(preview.pixel(1, 1).unwrap().red, 255);
    assert_eq!(preview.crop(capture_position).unwrap(), original);

    for theme in [LIGHT_CANVAS_FILL, DARK_CANVAS_FILL] {
        let exported = flatten_canvas(&source, document, Some(theme))
            .unwrap()
            .surface;
        assert_eq!((exported.width(), exported.height()), (11, 9));
        assert_eq!(
            exported.pixel(10, 0).unwrap(),
            Rgba8 {
                red: theme.red,
                green: theme.green,
                blue: theme.blue,
                alpha: 255,
            }
        );
        assert_eq!(exported.crop(capture_position).unwrap(), original);
    }

    let unrotated = flatten_canvas(&source, document, Some(DARK_CANVAS_FILL))
        .unwrap()
        .surface;
    let crop = document.crop();
    editor
        .execute(
            runeshot_editor::EditCommand::SetCropOrientation {
                before: (crop, 0),
                after: (crop, 1),
            },
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(
        flatten_canvas(&source, editor.document(), Some(DARK_CANVAS_FILL))
            .unwrap()
            .surface,
        unrotated.into_quarter_turns(1).unwrap(),
    );
}

#[test]
fn effects_and_explicit_crop_do_not_expand_the_output() {
    use runeshot_export::{LIGHT_CANVAS_FILL, canvas_bounds, flatten_canvas};

    let (mut editor, source) = setup();
    let bounds = DocumentRect::from_edges(-15.0, -12.0, 11.0, 9.0).unwrap();
    editor
        .add_node(
            None,
            0,
            Node::new(
                NodeId::new(),
                NodeKind::Blur(BlurNode {
                    region: EffectRegion { bounds },
                    radius: 2.0,
                }),
            ),
        )
        .unwrap();
    assert_eq!(
        canvas_bounds(editor.document()).unwrap(),
        editor.document().crop()
    );

    editor
        .add_node(
            None,
            1,
            Node::new(
                NodeId::new(),
                NodeKind::Ellipse(ShapeNode {
                    bounds,
                    style: FillStyle {
                        fill: Some(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap()),
                        stroke: None,
                        corner_radius: 0.0,
                        corner_radius_placement: runeshot_editor::CornerRadiusPlacement::Both,
                    },
                }),
            ),
        )
        .unwrap();
    assert_eq!(canvas_bounds(editor.document()).unwrap(), bounds);
    let explicit = DocumentRect::from_xywh(1.0, 1.0, 2.0, 2.0).unwrap();
    editor
        .execute(
            runeshot_editor::EditCommand::SetCrop {
                before: editor.document().crop(),
                after: explicit,
            },
            HistoryMerge::Never,
        )
        .unwrap();
    assert_eq!(canvas_bounds(editor.document()).unwrap(), explicit);
    let output = flatten_canvas(&source, editor.document(), Some(LIGHT_CANVAS_FILL))
        .unwrap()
        .surface;
    assert_eq!((output.width(), output.height()), (2, 2));
}

#[test]
fn text_badges_and_freehand_paint_outside_the_capture() {
    use runeshot_domain::DocumentPoint;
    use runeshot_editor::{
        BlendMode, StepBadgeNode, StrokeNode, StrokeSample, TextAlign, TextNode, TextStyle,
    };
    use runeshot_export::{canvas_bounds, flatten_canvas};

    let point = |x, y| DocumentPoint::new(x, y).unwrap();
    let red = Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap();
    let style = StrokeStyle::new(red, 4.0).unwrap();
    let stroke = StrokeNode {
        samples: vec![
            StrokeSample::new(point(1.0, 1.0), 1.0, 0.0, 0.0, 0).unwrap(),
            StrokeSample::new(point(-2.0, -6.0), 1.0, 0.0, 0.0, 1).unwrap(),
        ],
        style,
    };
    for kind in [
        NodeKind::Text(TextNode {
            bounds: DocumentRect::from_xywh(-20.0, 0.0, 40.0, 20.0).unwrap(),
            layout: runeshot_editor::TextLayout::Legacy,
            text: "Text".to_owned(),
            auto_width: true,
            style: TextStyle {
                font_family: "Segoe UI".to_owned(),
                font_size: 12.0,
                color: red,
                bold: false,
                italic: false,
                align: TextAlign::Start,
                line_height: 1.2,
            },
        }),
        NodeKind::StepBadge(StepBadgeNode {
            center: point(2.0, -4.0),
            radius: 5.0,
            number: 12,
            fill: red,
            text_color: red,
        }),
        NodeKind::Stroke(stroke.clone()),
        NodeKind::Highlight(stroke),
    ] {
        let (mut editor, source) = setup();
        let mut node = Node::new(NodeId::new(), kind);
        if matches!(node.kind(), NodeKind::Highlight(_)) {
            node.meta_mut().blend_mode = BlendMode::Multiply;
            node.meta_mut().opacity = Opacity::new(0.35).unwrap();
        }
        editor.add_node(None, 0, node).unwrap();
        let bounds = canvas_bounds(editor.document()).unwrap();
        assert!(bounds.left() < 0.0 || bounds.top() < 0.0);
        let output = flatten_canvas(&source, editor.document(), None)
            .unwrap()
            .surface;
        let left = (0.0 - bounds.left()) as u32;
        let top = (0.0 - bounds.top()) as u32;
        assert!((0..output.height()).any(|y| {
            (0..output.width())
                .any(|x| (x < left || y < top) && output.pixel(x, y).unwrap().alpha > 0)
        }));
    }
}
