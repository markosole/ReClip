use runeshot_domain::{
    DesktopPx, Direction, Rect, ResizeConstraints, Selection, SelectionError, SelectionHandle,
    Size, Vector,
};

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect<DesktopPx> {
    Rect::from_xywh(x, y, width, height).unwrap()
}

fn size(width: f64, height: f64) -> Size<DesktopPx> {
    Size::new(width, height).unwrap()
}

fn selection() -> Selection<DesktopPx> {
    Selection::new(
        rect(10.0, 10.0, 40.0, 20.0),
        rect(0.0, 0.0, 100.0, 80.0),
        size(10.0, 8.0),
    )
    .unwrap()
}

#[test]
fn constructor_validates_bounds_and_minimum_size() {
    assert_eq!(
        Selection::new(
            rect(-1.0, 0.0, 20.0, 20.0),
            rect(0.0, 0.0, 100.0, 100.0),
            size(1.0, 1.0),
        ),
        Err(SelectionError::OutsideBounds)
    );
    assert_eq!(
        Selection::new(
            rect(0.0, 0.0, 5.0, 5.0),
            rect(0.0, 0.0, 100.0, 100.0),
            size(10.0, 10.0),
        ),
        Err(SelectionError::BelowMinimumSize)
    );
}

#[test]
fn moving_clamps_against_negative_origin_bounds() {
    let mut selection = Selection::new(
        rect(-100.0, -50.0, 40.0, 20.0),
        rect(-200.0, -100.0, 300.0, 200.0),
        size(10.0, 10.0),
    )
    .unwrap();

    assert!(selection.move_by(Vector::new(-1_000.0, 1_000.0).unwrap()));
    assert_eq!(selection.rect(), rect(-200.0, 80.0, 40.0, 20.0));
}

#[test]
fn every_handle_moves_the_expected_edges() {
    let cases = [
        (
            SelectionHandle::NorthWest,
            (-5.0, -4.0),
            rect(5.0, 6.0, 45.0, 24.0),
        ),
        (
            SelectionHandle::North,
            (99.0, -4.0),
            rect(10.0, 6.0, 40.0, 24.0),
        ),
        (
            SelectionHandle::NorthEast,
            (5.0, -4.0),
            rect(10.0, 6.0, 45.0, 24.0),
        ),
        (
            SelectionHandle::East,
            (5.0, 99.0),
            rect(10.0, 10.0, 45.0, 20.0),
        ),
        (
            SelectionHandle::SouthEast,
            (5.0, 4.0),
            rect(10.0, 10.0, 45.0, 24.0),
        ),
        (
            SelectionHandle::South,
            (99.0, 4.0),
            rect(10.0, 10.0, 40.0, 24.0),
        ),
        (
            SelectionHandle::SouthWest,
            (-5.0, 4.0),
            rect(5.0, 10.0, 45.0, 24.0),
        ),
        (
            SelectionHandle::West,
            (-5.0, 99.0),
            rect(5.0, 10.0, 45.0, 20.0),
        ),
    ];

    for (handle, (dx, dy), expected) in cases {
        let mut selection = selection();
        assert!(selection.resize_by(
            handle,
            Vector::new(dx, dy).unwrap(),
            ResizeConstraints::default(),
        ));
        assert_eq!(selection.rect(), expected, "handle {handle:?}");
    }
}

#[test]
fn resize_enforces_minimum_size_and_bounds_without_flipping() {
    let mut selection = selection();
    selection.resize_by(
        SelectionHandle::West,
        Vector::new(1_000.0, 0.0).unwrap(),
        ResizeConstraints::default(),
    );
    assert_eq!(selection.rect(), rect(40.0, 10.0, 10.0, 20.0));

    selection.resize_by(
        SelectionHandle::East,
        Vector::new(1_000.0, 0.0).unwrap(),
        ResizeConstraints::default(),
    );
    assert_eq!(selection.rect(), rect(40.0, 10.0, 60.0, 20.0));
}

#[test]
fn centered_resize_keeps_center_fixed() {
    let mut selection = selection();
    selection.resize_by(
        SelectionHandle::East,
        Vector::new(10.0, 0.0).unwrap(),
        ResizeConstraints {
            from_center: true,
            lock_aspect: false,
        },
    );

    assert_eq!(selection.rect(), rect(0.0, 10.0, 60.0, 20.0));
}

#[test]
fn aspect_locked_corner_uses_dominant_relative_axis() {
    let mut selection = selection();
    selection.resize_by(
        SelectionHandle::SouthEast,
        Vector::new(20.0, 1.0).unwrap(),
        ResizeConstraints {
            from_center: false,
            lock_aspect: true,
        },
    );

    assert_eq!(selection.rect(), rect(10.0, 10.0, 60.0, 30.0));
}

#[test]
fn aspect_locked_edge_centers_the_companion_dimension() {
    let mut selection = selection();
    selection.resize_by(
        SelectionHandle::East,
        Vector::new(20.0, 0.0).unwrap(),
        ResizeConstraints {
            from_center: false,
            lock_aspect: true,
        },
    );

    assert_eq!(selection.rect(), rect(10.0, 5.0, 60.0, 30.0));
}

#[test]
fn keyboard_nudges_share_move_and_resize_clamping() {
    let mut selection = selection();
    selection.nudge(Direction::Left, 3.0).unwrap();
    selection
        .nudge_handle(
            SelectionHandle::SouthEast,
            Direction::Down,
            5.0,
            ResizeConstraints::default(),
        )
        .unwrap();

    assert_eq!(selection.rect(), rect(7.0, 10.0, 40.0, 25.0));
    assert_eq!(
        selection.nudge(Direction::Right, f64::NAN),
        Err(SelectionError::InvalidNudgeAmount)
    );
}
