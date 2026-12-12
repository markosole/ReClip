use runeshot_domain::{DocumentPoint, DocumentSize};
use runeshot_editor::{
    Background, ColorProfile, Document, Editor, HistoryLimits, Node, NodeId, NodeKind, Rgba,
    StrokeNode, StrokeSample, StrokeStyle, simplify_samples, smooth_samples,
};

fn sample(x: f64, y: f64, pressure: f32, elapsed: u64) -> StrokeSample {
    StrokeSample::new(
        DocumentPoint::new(x, y).unwrap(),
        pressure,
        10.0,
        -5.0,
        elapsed,
    )
    .unwrap()
}

#[test]
fn smoothing_moves_only_positions_and_preserves_endpoints() {
    let samples = vec![
        sample(0.0, 0.0, 0.1, 0),
        sample(10.0, 10.0, 0.6, 10),
        sample(20.0, 0.0, 0.9, 20),
    ];
    let smoothed = smooth_samples(&samples, 1.0).unwrap();

    assert_eq!(smoothed[0], samples[0]);
    assert_eq!(smoothed[2], samples[2]);
    assert_eq!(
        smoothed[1].position(),
        DocumentPoint::new(10.0, 5.0).unwrap()
    );
    assert_eq!(smoothed[1].pressure(), samples[1].pressure());
    assert_eq!(smoothed[1].tilt_x_degrees(), samples[1].tilt_x_degrees());
    assert_eq!(smoothed[1].elapsed_micros(), samples[1].elapsed_micros());
}

#[test]
fn live_ink_suppresses_jitter_without_cutting_a_sparse_corner() {
    let before = sample(0.0, 0.0, 0.1, 0);
    let middle = sample(10.0, 2.0, 0.8, 17);
    let after = sample(20.0, 0.0, 0.4, 35);
    let smooth = middle.smoothed_ink_tip(before, after, 1.0).unwrap();
    assert_eq!(smooth.position(), DocumentPoint::new(10.0, 1.0).unwrap());
    assert_eq!(
        (
            smooth.pressure(),
            smooth.tilt_x_degrees(),
            smooth.elapsed_micros()
        ),
        (0.8, 10.0, 17)
    );
    let corner = sample(100.0, 100.0, 1.0, 40);
    let distant = sample(200.0, 0.0, 1.0, 80);
    assert_eq!(
        corner
            .smoothed_ink_tip(before, distant, 1.0)
            .unwrap()
            .position(),
        DocumentPoint::new(100.0, 96.0).unwrap()
    );
    assert_eq!(
        corner.smoothed_ink_tip(before, distant, 0.0).unwrap(),
        corner
    );
}

#[test]
fn rounded_ink_keeps_short_detail_and_the_original_sample_attributes() {
    let corner = sample(30., 20., 0.7, 10);
    let neighbors = [sample(0., 20., 0.1, 0), sample(30., 22., 0.9, 12)];
    let mut curve = Vec::new();
    corner
        .append_ink_corner(neighbors[0], neighbors[1], 1., &mut curve)
        .unwrap();
    assert!(curve.len() >= 3);
    for sample in curve {
        assert!((29.1..=30.).contains(&sample.position().x()));
        assert!((20.0..=20.9).contains(&sample.position().y()));
        assert_eq!(sample.pressure(), corner.pressure());
        assert_eq!(sample.elapsed_micros(), corner.elapsed_micros());
    }
}

#[test]
fn simplification_retains_original_pressure_and_significant_points() {
    let samples = vec![
        sample(0.0, 0.0, 0.1, 0),
        sample(5.0, 0.05, 0.2, 5),
        sample(10.0, 5.0, 0.7, 10),
        sample(15.0, 0.05, 0.8, 15),
        sample(20.0, 0.0, 0.9, 20),
    ];
    let simplified = simplify_samples(&samples, 0.2).unwrap();

    assert!(simplified.contains(&samples[2]));
    assert_eq!(simplified.first(), samples.first());
    assert_eq!(simplified.last(), samples.last());
}

#[test]
fn invalid_sample_and_processing_inputs_are_rejected() {
    let point = DocumentPoint::new(0.0, 0.0).unwrap();
    assert!(StrokeSample::new(point, 1.1, 0.0, 0.0, 0).is_err());
    assert!(StrokeSample::new(point, 0.5, 91.0, 0.0, 0).is_err());
    assert!(smooth_samples(&[], f64::NAN).is_err());
    assert!(simplify_samples(&[], -1.0).is_err());

    let malformed = serde_json::json!({
        "position": {"x": 0.0, "y": 0.0},
        "pressure": 2.0,
        "tilt_x_degrees": 0.0,
        "tilt_y_degrees": 0.0,
        "elapsed_micros": 0
    });
    assert!(serde_json::from_value::<StrokeSample>(malformed).is_err());
}

#[test]
fn pressure_stroke_has_bounds_and_precise_hit_testing() {
    let size = DocumentSize::new(100.0, 100.0).unwrap();
    let document = Document::new(
        Background::new("fixture", size, ColorProfile::Srgb).unwrap(),
        size,
    )
    .unwrap();
    let id = NodeId::new();
    let stroke = Node::new(
        id,
        NodeKind::Stroke(StrokeNode {
            samples: vec![sample(10.0, 10.0, 0.2, 0), sample(90.0, 10.0, 0.8, 10)],
            style: StrokeStyle::new(Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap(), 4.0).unwrap(),
        }),
    );
    let mut editor = Editor::new(document, HistoryLimits::default()).unwrap();
    editor.add_node(None, 0, stroke).unwrap();

    assert_eq!(
        editor
            .document()
            .hit_test(DocumentPoint::new(50.0, 11.5).unwrap(), 0.0),
        Some(id)
    );
    assert_eq!(
        editor
            .document()
            .hit_test(DocumentPoint::new(50.0, 20.0).unwrap(), 0.0),
        None
    );
    assert_eq!(editor.document().world_bounds(id).unwrap().top(), 8.0);
}
