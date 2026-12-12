use runeshot_export::{
    BlitMode, PixelFormat, PixelRect, PixelSurface, Rgb8, Rgba8, SurfaceError, SurfacePlacement,
    compose_surfaces,
};

const RED: Rgba8 = Rgba8 {
    red: 255,
    green: 0,
    blue: 0,
    alpha: 255,
};
const BLUE: Rgba8 = Rgba8 {
    red: 0,
    green: 0,
    blue: 255,
    alpha: 255,
};

#[test]
fn dimensions_stride_length_and_allocation_are_checked() {
    assert!(matches!(
        PixelSurface::new(0, 1, PixelFormat::Rgba8, RED),
        Err(SurfaceError::InvalidDimensions { .. })
    ));
    assert!(matches!(
        PixelSurface::from_bytes(2, 1, 7, PixelFormat::Rgba8, vec![0; 7]),
        Err(SurfaceError::InvalidStride { .. })
    ));
    assert!(matches!(
        PixelSurface::from_bytes(2, 1, 8, PixelFormat::Rgba8, vec![0; 7]),
        Err(SurfaceError::InvalidBufferLength { .. })
    ));
    assert!(matches!(
        PixelSurface::new(u32::MAX, 1, PixelFormat::Rgba8, RED),
        Err(SurfaceError::SurfaceTooLarge { .. })
    ));
    assert!(matches!(
        PixelSurface::from_bytes(1, u32::MAX, usize::MAX, PixelFormat::Rgba8, Vec::new()),
        Err(SurfaceError::Overflow)
    ));

    let one_pixel = PixelSurface::new(1, 1, PixelFormat::Rgba8, RED).unwrap();
    assert!(matches!(
        one_pixel.pixel(1, 0),
        Err(SurfaceError::PixelOutOfBounds { .. })
    ));
    assert!(matches!(
        one_pixel.crop(PixelRect {
            x: u32::MAX,
            y: 0,
            width: 1,
            height: 1,
        }),
        Err(SurfaceError::Overflow)
    ));
    assert!(matches!(
        compose_surfaces(&[], PixelFormat::Rgba8),
        Err(SurfaceError::EmptyComposition)
    ));
}

#[test]
fn extreme_signed_positions_and_virtual_extents_fail_without_wrapping() {
    let one_pixel = PixelSurface::new(1, 1, PixelFormat::Rgba8, RED).unwrap();
    let mut destination = one_pixel.clone();
    assert!(matches!(
        destination.blit(&one_pixel, i64::MAX, 0, BlitMode::Copy),
        Err(SurfaceError::Overflow)
    ));

    assert!(matches!(
        compose_surfaces(
            &[
                SurfacePlacement {
                    x: i32::MIN,
                    y: 0,
                    surface: &one_pixel,
                },
                SurfacePlacement {
                    x: i32::MAX,
                    y: 0,
                    surface: &one_pixel,
                },
            ],
            PixelFormat::Rgba8,
        ),
        Err(SurfaceError::CompositionTooLarge)
    ));
}

#[test]
fn padded_bgra_converts_to_tight_rgba_without_touching_channel_meaning() {
    let surface = PixelSurface::from_bytes(
        2,
        1,
        12,
        PixelFormat::Bgra8,
        vec![3, 2, 1, 4, 30, 20, 10, 40, 99, 99, 99, 99],
    )
    .unwrap();
    assert_eq!(
        surface.pixel(0, 0).unwrap(),
        Rgba8 {
            red: 1,
            green: 2,
            blue: 3,
            alpha: 4,
        }
    );
    let converted = surface.to_format(PixelFormat::Rgba8).unwrap();
    assert_eq!(converted.stride(), 8);
    assert_eq!(converted.bytes(), &[1, 2, 3, 4, 10, 20, 30, 40]);
}

#[test]
fn crop_and_signed_blit_clip_deterministically() {
    let source = PixelSurface::new(3, 2, PixelFormat::Rgba8, RED).unwrap();
    let mut destination = PixelSurface::new(3, 2, PixelFormat::Bgra8, BLUE).unwrap();
    destination.blit(&source, -1, 1, BlitMode::Copy).unwrap();

    assert_eq!(destination.pixel(0, 0).unwrap(), BLUE);
    assert_eq!(destination.pixel(0, 1).unwrap(), RED);
    assert_eq!(destination.pixel(1, 1).unwrap(), RED);
    assert_eq!(destination.pixel(2, 1).unwrap(), BLUE);

    let cropped = destination
        .crop(PixelRect::new(0, 1, 2, 1).unwrap())
        .unwrap();
    assert_eq!(cropped.width(), 2);
    assert_eq!(cropped.pixel(1, 0).unwrap(), RED);
    assert!(
        destination
            .crop(PixelRect::new(2, 0, 2, 1).unwrap())
            .is_err()
    );
}

#[test]
fn source_over_and_alpha_flatten_use_straight_alpha() {
    let mut destination = PixelSurface::new(1, 1, PixelFormat::Rgba8, BLUE).unwrap();
    let half_red =
        PixelSurface::new(1, 1, PixelFormat::Rgba8, Rgba8 { alpha: 128, ..RED }).unwrap();
    destination
        .blit(&half_red, 0, 0, BlitMode::SourceOver)
        .unwrap();
    let blended = destination.pixel(0, 0).unwrap();
    assert_eq!(blended.alpha, 255);
    assert!((127..=128).contains(&blended.red));
    assert!((127..=128).contains(&blended.blue));

    let flattened = half_red
        .flatten_alpha(Rgb8 {
            red: 255,
            green: 255,
            blue: 255,
        })
        .unwrap();
    assert_eq!(flattened.pixel(0, 0).unwrap().alpha, 255);
    assert!((127..=128).contains(&flattened.pixel(0, 0).unwrap().green));
}

#[test]
fn consuming_format_conversion_reuses_matching_allocation() {
    let surface = PixelSurface::new(
        3,
        2,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 1,
            green: 2,
            blue: 3,
            alpha: 4,
        },
    )
    .unwrap();
    let allocation = surface.bytes().as_ptr();
    let surface = surface.into_format(PixelFormat::Rgba8).unwrap();
    assert_eq!(surface.bytes().as_ptr(), allocation);
}

#[test]
fn consuming_format_conversion_changes_channel_order() {
    let surface =
        PixelSurface::from_bytes(1, 1, 4, PixelFormat::Bgra8, vec![30, 20, 10, 40]).unwrap();
    let converted = surface.into_format(PixelFormat::Rgba8).unwrap();
    assert_eq!(converted.format(), PixelFormat::Rgba8);
    assert_eq!(converted.bytes(), &[10, 20, 30, 40]);
}

#[test]
fn multi_monitor_composition_preserves_negative_virtual_origins() {
    let left = PixelSurface::new(2, 1, PixelFormat::Bgra8, RED).unwrap();
    let right = PixelSurface::new(2, 1, PixelFormat::Rgba8, BLUE).unwrap();
    let (composed, bounds) = compose_surfaces(
        &[
            SurfacePlacement {
                x: -2,
                y: -1,
                surface: &left,
            },
            SurfacePlacement {
                x: 0,
                y: -1,
                surface: &right,
            },
        ],
        PixelFormat::Rgba8,
    )
    .unwrap();

    assert_eq!(bounds.x, -2);
    assert_eq!(bounds.y, -1);
    assert_eq!((bounds.width, bounds.height), (4, 1));
    assert_eq!(composed.pixel(0, 0).unwrap(), RED);
    assert_eq!(composed.pixel(3, 0).unwrap(), BLUE);
}
