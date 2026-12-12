use runeshot_domain::{
    DesktopPoint, DesktopPx, DesktopRect, DocumentPx, GeometryError, PointRounding, Rect,
    RectRounding, Scale,
};

fn rect(x: f64, y: f64, width: f64, height: f64) -> DesktopRect {
    DesktopRect::from_xywh(x, y, width, height).unwrap()
}

#[test]
fn rejects_invalid_geometry() {
    assert_eq!(
        DesktopRect::from_xywh(0.0, 0.0, -1.0, 2.0),
        Err(GeometryError::NegativeSize)
    );
    assert_eq!(
        DesktopRect::from_edges(2.0, 0.0, 1.0, 4.0),
        Err(GeometryError::ReversedEdges)
    );
    assert_eq!(
        DesktopPoint::new(f64::NAN, 0.0),
        Err(GeometryError::NonFinite)
    );
}

#[test]
fn half_open_rect_handles_negative_virtual_desktop_origins() {
    let monitor = rect(-1_920.0, -200.0, 1_920.0, 1_080.0);

    assert!(monitor.contains_point(DesktopPoint::new(-1_920.0, -200.0).unwrap()));
    assert!(monitor.contains_point(DesktopPoint::new(-1.0, 879.0).unwrap()));
    assert!(!monitor.contains_point(DesktopPoint::new(0.0, 879.0).unwrap()));
    assert!(!monitor.contains_point(DesktopPoint::new(-1.0, 880.0).unwrap()));
}

#[test]
fn intersection_excludes_touching_edges() {
    let left = rect(-20.0, -10.0, 20.0, 20.0);
    let right = rect(0.0, -10.0, 30.0, 20.0);
    assert_eq!(left.intersection(right), None);

    let overlap = rect(-5.0, -15.0, 20.0, 20.0);
    assert_eq!(
        left.intersection(overlap),
        Some(rect(-5.0, -10.0, 5.0, 15.0))
    );
}

#[test]
fn scale_rounding_respects_negative_edges() {
    let scale = Scale::<DesktopPx, DocumentPx>::uniform(1.0).unwrap();
    let source = rect(-10.25, -4.25, 10.5, 5.0);

    let enclosed = scale.map_rect(source, RectRounding::Enclose).unwrap();
    assert_eq!(
        enclosed,
        Rect::<DocumentPx>::from_edges(-11.0, -5.0, 1.0, 1.0).unwrap()
    );

    let point = DesktopPoint::new(-2.5, 2.5).unwrap();
    assert_eq!(scale.map_point(point, PointRounding::Floor).x(), -3.0);
    assert_eq!(scale.map_point(point, PointRounding::Ceil).x(), -2.0);
    assert_eq!(scale.map_point(point, PointRounding::Nearest).x(), -3.0);
}

#[test]
fn inside_rounding_reports_when_no_positive_pixel_area_remains() {
    let scale = Scale::<DesktopPx, DocumentPx>::uniform(1.0).unwrap();
    let subpixel = rect(0.2, 0.2, 0.6, 0.6);
    assert_eq!(scale.map_rect(subpixel, RectRounding::Inside), None);
}

#[test]
fn scale_requires_positive_finite_factors() {
    assert_eq!(
        Scale::<DesktopPx, DocumentPx>::new(0.0, 1.0),
        Err(GeometryError::NonPositiveScale)
    );
    assert_eq!(
        Scale::<DesktopPx, DocumentPx>::new(f64::INFINITY, 1.0),
        Err(GeometryError::NonFinite)
    );
}

#[test]
fn serde_cannot_bypass_size_validation() {
    let invalid = r#"{"origin":{"x":0.0,"y":0.0},"size":{"width":-1.0,"height":5.0}}"#;
    assert!(serde_json::from_str::<DesktopRect>(invalid).is_err());

    let original = rect(-10.0, 20.0, 30.0, 40.0);
    let encoded = serde_json::to_string(&original).unwrap();
    assert_eq!(
        serde_json::from_str::<DesktopRect>(&encoded).unwrap(),
        original
    );
}
