use std::io::Cursor;
use std::path::Path;

use runeshot_export::{
    AtomicWritePaths, Dpi, PixelFormat, PixelSurface, PngCompression, PngOptions, Rgba8,
    encode_png, encode_png_with_compression,
};

#[test]
fn png_round_trip_preserves_rgba_and_declares_srgb_and_dpi() {
    let mut surface = PixelSurface::new(2, 1, PixelFormat::Bgra8, Rgba8::TRANSPARENT).unwrap();
    surface
        .set_pixel(
            0,
            0,
            Rgba8 {
                red: 1,
                green: 2,
                blue: 3,
                alpha: 4,
            },
        )
        .unwrap();
    surface
        .set_pixel(
            1,
            0,
            Rgba8 {
                red: 250,
                green: 120,
                blue: 60,
                alpha: 255,
            },
        )
        .unwrap();
    let encoded = encode_png(
        &surface,
        PngOptions {
            dpi: Some(Dpi::new(96.0, 96.0).unwrap()),
        },
    )
    .unwrap();

    let mut reader = png::Decoder::new(Cursor::new(&encoded))
        .read_info()
        .unwrap();
    assert_eq!(
        reader.info().srgb,
        Some(png::SrgbRenderingIntent::Perceptual)
    );
    let dimensions = reader.info().pixel_dims.unwrap();
    assert_eq!(dimensions.unit, png::Unit::Meter);
    assert!((3_779..=3_780).contains(&dimensions.xppu));
    assert!((3_779..=3_780).contains(&dimensions.yppu));
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(
        &decoded[..info.buffer_size()],
        &[1, 2, 3, 4, 250, 120, 60, 255]
    );
}

#[test]
fn png_is_metadata_minimal_by_construction() {
    let surface = PixelSurface::new(
        1,
        1,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 2,
            green: 3,
            blue: 4,
            alpha: 255,
        },
    )
    .unwrap();
    let encoded = encode_png(&surface, PngOptions::default()).unwrap();

    for forbidden in [b"tEXt", b"zTXt", b"iTXt", b"eXIf"] {
        assert!(!encoded.windows(4).any(|window| window == forbidden));
    }
    assert!(encoded.windows(4).any(|window| window == b"sRGB"));
}

#[test]
fn each_capture_compression_level_preserves_pixels_and_alpha() {
    let surface = PixelSurface::new(
        32,
        32,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 4,
            green: 19,
            blue: 201,
            alpha: 97,
        },
    )
    .unwrap();
    let encode = |compression| {
        let encoded =
            encode_png_with_compression(&surface, PngOptions::default(), compression).unwrap();
        let mut reader = png::Decoder::new(Cursor::new(&encoded))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&decoded[..info.buffer_size()], surface.bytes());
        encoded
    };
    let fast = encode(PngCompression::Fast);
    let balanced = encode(PngCompression::Balanced);
    let compact = encode(PngCompression::High);
    assert!(fast != balanced || balanced != compact);
}

#[test]
fn dpi_and_atomic_write_paths_are_validated_without_filesystem_effects() {
    assert!(Dpi::new(0.0, 96.0).is_err());
    assert!(Dpi::new(f64::NAN, 96.0).is_err());

    let plan = AtomicWritePaths::new(Path::new("captures/image.png"), "process-7-save-12").unwrap();
    assert_eq!(plan.destination(), Path::new("captures/image.png"));
    assert_eq!(
        plan.temporary(),
        Path::new("captures/.image.png.process-7-save-12.partial")
    );
    assert!(AtomicWritePaths::new(Path::new("."), "token").is_err());
    assert!(AtomicWritePaths::new(Path::new("captures/image.png"), "").is_err());
    assert!(AtomicWritePaths::new(Path::new("captures/image.png"), "../token").is_err());
    assert!(AtomicWritePaths::new(Path::new("captures/image.png"), "bad:token").is_err());
}
