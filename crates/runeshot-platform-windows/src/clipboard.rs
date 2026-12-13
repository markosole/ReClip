//! Dual-format Windows image clipboard publication.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::path::PathBuf;

use runeshot_capture::{PixelFormat, PixelSize};

use crate::CapturedImage;

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "clipboard_windows.rs"]
mod native;

const BITMAP_V5_HEADER_SIZE: usize = 124;

/// Owned source pixels accepted by the clipboard encoder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardImage {
    size: PixelSize,
    pixel_format: PixelFormat,
    row_stride: u32,
    bytes: Vec<u8>,
}

impl ClipboardImage {
    pub fn new(
        size: PixelSize,
        pixel_format: PixelFormat,
        row_stride: u32,
        bytes: Vec<u8>,
    ) -> Result<Self, ClipboardError> {
        if !matches!(
            pixel_format,
            PixelFormat::Bgra8Unorm | PixelFormat::Rgba8Unorm
        ) {
            return Err(invalid_image(
                "clipboard publication supports only BGRA8 and RGBA8 pixels",
            ));
        }
        i32::try_from(size.width())
            .map_err(|_| invalid_image("image width exceeds the DIB signed range"))?;
        i32::try_from(size.height())
            .map_err(|_| invalid_image("image height exceeds the DIB signed range"))?;
        let row_bytes = size
            .width()
            .checked_mul(4)
            .ok_or_else(|| invalid_image("image row byte count overflows u32"))?;
        if row_stride < row_bytes {
            return Err(invalid_image("row stride is shorter than one pixel row"));
        }
        let expected_len = usize::try_from(row_stride)
            .ok()
            .and_then(|stride| {
                usize::try_from(size.height())
                    .ok()
                    .and_then(|height| stride.checked_mul(height))
            })
            .ok_or_else(|| invalid_image("source pixel span overflows address space"))?;
        if bytes.len() != expected_len {
            return Err(invalid_image(format!(
                "pixel buffer has {} bytes; expected {expected_len}",
                bytes.len()
            )));
        }
        let packed_len = usize::try_from(row_bytes)
            .ok()
            .and_then(|stride| {
                usize::try_from(size.height())
                    .ok()
                    .and_then(|height| stride.checked_mul(height))
            })
            .ok_or_else(|| invalid_image("packed pixel span overflows address space"))?;
        u32::try_from(packed_len)
            .map_err(|_| invalid_image("packed pixel span exceeds the DIB size range"))?;

        Ok(Self {
            size,
            pixel_format,
            row_stride,
            bytes,
        })
    }

    pub fn from_captured(image: &CapturedImage) -> Self {
        Self {
            size: image.size(),
            pixel_format: image.pixel_format(),
            row_stride: image.row_stride(),
            bytes: image.bytes().to_vec(),
        }
    }

    pub const fn size(&self) -> PixelSize {
        self.size
    }

    pub const fn pixel_format(&self) -> PixelFormat {
        self.pixel_format
    }

    pub const fn row_stride(&self) -> u32 {
        self.row_stride
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn packed_rgba(&self) -> Vec<u8> {
        self.convert_rows(false)
    }

    fn packed_bgra(&self) -> Vec<u8> {
        self.convert_rows(true)
    }

    fn convert_rows(&self, output_bgra: bool) -> Vec<u8> {
        let row_bytes = usize::try_from(self.size.width()).expect("validated width should fit") * 4;
        let height = usize::try_from(self.size.height()).expect("validated height should fit");
        let source_stride = usize::try_from(self.row_stride).expect("validated stride should fit");
        let mut output = Vec::with_capacity(row_bytes * height);
        for row in 0..height {
            let offset = row * source_stride;
            let source = &self.bytes[offset..offset + row_bytes];
            let swap_red_blue = output_bgra == (self.pixel_format == PixelFormat::Rgba8Unorm);
            if swap_red_blue {
                output.extend(
                    source
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]]),
                );
            } else {
                output.extend_from_slice(source);
            }
        }
        output
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ClipboardErrorKind {
    InvalidImage,
    EncodePng,
    ClipboardBusy,
    PlatformFailure,
    PartialPublication,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardError {
    kind: ClipboardErrorKind,
    operation: &'static str,
    message: String,
}

impl ClipboardError {
    pub(crate) fn new(
        kind: ClipboardErrorKind,
        operation: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            operation,
            message: message.into(),
        }
    }

    pub const fn kind(&self) -> ClipboardErrorKind {
        self.kind
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for ClipboardError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} failed: {}", self.operation, self.message)
    }
}

impl Error for ClipboardError {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowsClipboard;

impl WindowsClipboard {
    /// Publishes both `CF_DIBV5` and the registered `PNG` clipboard format.
    ///
    /// Both representations are completely encoded and allocated before the
    /// existing clipboard is emptied. Windows owns each allocation only after
    /// the corresponding `SetClipboardData` succeeds.
    pub fn publish(&self, image: &ClipboardImage) -> Result<(), ClipboardError> {
        #[cfg(windows)]
        {
            let prepared = PreparedClipboardImage::encode(image)?;
            native::publish(&prepared)
        }

        #[cfg(not(windows))]
        {
            let _ = image;
            Err(ClipboardError::new(
                ClipboardErrorKind::Unsupported,
                "publish image to clipboard",
                "Windows clipboard publication is only available on Windows",
            ))
        }
    }

    pub fn publish_captured(&self, image: &CapturedImage) -> Result<(), ClipboardError> {
        self.publish(&ClipboardImage::from_captured(image))
    }

    /// Visits the current file-drop list while other applications are prevented from
    /// replacing it. The visitor should finish quickly and must not reopen the clipboard.
    pub fn with_file_drop_paths<T>(
        &self,
        visit: impl FnOnce(&[PathBuf]) -> T,
    ) -> Result<T, ClipboardError> {
        #[cfg(windows)]
        {
            native::with_file_drop_paths(visit)
        }
        #[cfg(not(windows))]
        {
            let _ = visit;
            Err(ClipboardError::new(
                ClipboardErrorKind::Unsupported,
                "read file paths from clipboard",
                "Windows clipboard file lists are only available on Windows",
            ))
        }
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct PreparedClipboardImage {
    dibv5: Vec<u8>,
    png: Vec<u8>,
}

#[cfg(windows)]
impl PreparedClipboardImage {
    fn encode(image: &ClipboardImage) -> Result<Self, ClipboardError> {
        Ok(Self {
            dibv5: encode_dibv5(image)?,
            png: encode_png(image)?,
        })
    }
}

fn encode_dibv5(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let pixels = image.packed_bgra();
    let image_size = u32::try_from(pixels.len())
        .map_err(|_| invalid_image("packed image exceeds the DIB size range"))?;
    let total_size = BITMAP_V5_HEADER_SIZE
        .checked_add(pixels.len())
        .ok_or_else(|| invalid_image("DIB allocation size overflows address space"))?;
    let mut dib = Vec::new();
    dib.try_reserve_exact(total_size).map_err(|error| {
        ClipboardError::new(
            ClipboardErrorKind::PlatformFailure,
            "allocate DIBV5 payload",
            error.to_string(),
        )
    })?;
    dib.resize(BITMAP_V5_HEADER_SIZE, 0);
    write_u32(&mut dib, 0, 124);
    write_i32(
        &mut dib,
        4,
        i32::try_from(image.size.width()).expect("validated DIB width"),
    );
    write_i32(
        &mut dib,
        8,
        -i32::try_from(image.size.height()).expect("validated DIB height"),
    );
    write_u16(&mut dib, 12, 1);
    write_u16(&mut dib, 14, 32);
    write_u32(&mut dib, 16, 3); // BI_BITFIELDS
    write_u32(&mut dib, 20, image_size);
    write_u32(&mut dib, 40, 0x00ff_0000); // red
    write_u32(&mut dib, 44, 0x0000_ff00); // green
    write_u32(&mut dib, 48, 0x0000_00ff); // blue
    write_u32(&mut dib, 52, 0xff00_0000); // alpha
    write_u32(&mut dib, 56, 0x7352_4742); // LCS_sRGB
    write_u32(&mut dib, 108, 4); // LCS_GM_IMAGES
    dib.extend_from_slice(&pixels);
    Ok(dib)
}

fn encode_png(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let pixels = image.packed_rgba();
    let mut png_bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_bytes, image.size.width(), image.size.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|error| png_error(&error))?;
    writer
        .write_image_data(&pixels)
        .map_err(|error| png_error(&error))?;
    writer.finish().map_err(|error| png_error(&error))?;
    Ok(png_bytes)
}

fn write_u16(target: &mut [u8], offset: usize, value: u16) {
    target[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(target: &mut [u8], offset: usize, value: u32) {
    target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_i32(target: &mut [u8], offset: usize, value: i32) {
    target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn invalid_image(message: impl Into<String>) -> ClipboardError {
    ClipboardError::new(
        ClipboardErrorKind::InvalidImage,
        "validate clipboard image",
        message,
    )
}

fn png_error(error: &png::EncodingError) -> ClipboardError {
    ClipboardError::new(
        ClipboardErrorKind::EncodePng,
        "encode PNG clipboard representation",
        error.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_png_pixels(encoded: &[u8], expected: &runeshot_export::PixelSurface) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(encoded))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(
            (info.width, info.height),
            (expected.width(), expected.height())
        );
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&pixels[..info.buffer_size()], expected.bytes());
    }

    #[test]
    fn erase_and_undo_restore_identical_flattened_save_and_clipboard_pixels() {
        use runeshot_domain::{DocumentPoint, DocumentSize};
        use runeshot_editor::{
            Background, ColorProfile, Document, Editor, HistoryLimits, HistoryMerge, Node, NodeId,
            NodeKind, Rgba, StrokeNode, StrokeSample, StrokeStyle,
        };
        use runeshot_export::{PixelSurface, PngOptions, Rgba8, flatten_document};
        use std::collections::BTreeSet;

        let size = DocumentSize::new(18.0, 10.0).unwrap();
        let doc = Document::new(
            Background::new("clipboard", size, ColorProfile::Srgb).unwrap(),
            size,
        )
        .unwrap();
        let mut editor = Editor::new(doc, HistoryLimits::default()).unwrap();
        let source = PixelSurface::new(
            18,
            10,
            runeshot_export::PixelFormat::Rgba8,
            Rgba8 {
                red: 15,
                green: 24,
                blue: 39,
                alpha: 255,
            },
        )
        .unwrap();
        let mark = |positions: &[(f64, f64)], color| {
            Node::new(
                NodeId::new(),
                NodeKind::Stroke(StrokeNode {
                    style: StrokeStyle::new(color, 3.0).unwrap(),
                    samples: positions
                        .iter()
                        .map(|&(x, y)| {
                            StrokeSample::new(DocumentPoint::new(x, y).unwrap(), 1.0, 0.0, 0.0, 0)
                                .unwrap()
                        })
                        .collect(),
                }),
            )
        };
        let verify = |editor: &Editor| {
            let frame = flatten_document(&source, editor.document()).unwrap();
            assert_eq!(frame.notices, [] as [runeshot_export::RenderNotice; 0]);
            let surface = frame.surface;
            let image = ClipboardImage::new(
                PixelSize::new(surface.width(), surface.height()).unwrap(),
                PixelFormat::Rgba8Unorm,
                u32::try_from(surface.stride()).unwrap(),
                surface.bytes().to_vec(),
            )
            .unwrap();
            let png = runeshot_export::encode_png(&surface, PngOptions::default()).unwrap();
            assert_png_pixels(&png, &surface);
            assert_png_pixels(&encode_png(&image).unwrap(), &surface);
            let dib = encode_dibv5(&image).unwrap();
            let word = |offset| i32::from_le_bytes(dib[offset..offset + 4].try_into().unwrap());
            assert_eq!(word(4), i32::try_from(surface.width()).unwrap());
            assert_eq!(word(8), -i32::try_from(surface.height()).unwrap());
            let mut rgba = dib[usize::try_from(word(0)).unwrap()..].to_vec();
            let (pixels, remainder) = rgba.as_chunks_mut::<4>();
            assert_eq!(remainder, [] as [u8; 0]);
            for pixel in pixels {
                pixel.swap(0, 2);
            }
            assert_eq!(rgba, surface.bytes());
            surface
        };
        let a = mark(
            &[(1.5, 4.5), (17.5, 4.5)],
            Rgba::new(0.0, 0.0, 1.0, 1.0).unwrap(),
        );
        let b = mark(&[(8.5, 4.5)], Rgba::new(1.0, 0.0, 0.0, 1.0).unwrap());
        let (a_id, b_id) = (a.id(), b.id());
        editor.add_node(None, 0, a).unwrap();
        let lower = verify(&editor);
        editor.add_node(None, 1, b).unwrap();
        let full = verify(&editor);
        assert_ne!(full, lower);
        let p = DocumentPoint::new(8.5, 4.5).unwrap();
        let targets = editor.document().eraser_hits(p, p, 0.0);
        assert_eq!(targets, BTreeSet::from([b_id]));
        let erase = editor.document().erase_command(&targets).unwrap();
        editor.execute(erase, HistoryMerge::Never).unwrap();
        assert_eq!(verify(&editor), lower);
        editor.undo().unwrap();
        assert_eq!(verify(&editor), full);
        editor.redo().unwrap();
        let erase = editor
            .document()
            .erase_command(&BTreeSet::from([a_id]))
            .unwrap();
        editor.execute(erase, HistoryMerge::Never).unwrap();
        assert_eq!(verify(&editor), source);
    }

    fn rgba_test_image() -> ClipboardImage {
        ClipboardImage::new(
            PixelSize::new(2, 1).expect("valid size"),
            PixelFormat::Rgba8Unorm,
            8,
            vec![10, 20, 30, 40, 50, 60, 70, 80],
        )
        .expect("valid image")
    }

    #[test]
    fn dibv5_is_top_down_bgra_with_explicit_alpha_masks() {
        let dib = encode_dibv5(&rgba_test_image()).expect("DIB should encode");
        assert_eq!(&dib[0..4], &124_u32.to_le_bytes());
        assert_eq!(&dib[4..8], &2_i32.to_le_bytes());
        assert_eq!(&dib[8..12], &(-1_i32).to_le_bytes());
        assert_eq!(&dib[40..44], &0x00ff_0000_u32.to_le_bytes());
        assert_eq!(&dib[52..56], &0xff00_0000_u32.to_le_bytes());
        assert_eq!(
            &dib[BITMAP_V5_HEADER_SIZE..],
            &[30, 20, 10, 40, 70, 60, 50, 80]
        );
    }

    #[test]
    fn png_representation_has_png_signature() {
        let png = encode_png(&rgba_test_image()).expect("PNG should encode");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn padded_rows_are_repacked_without_padding() {
        let image = ClipboardImage::new(
            PixelSize::new(1, 2).expect("valid size"),
            PixelFormat::Bgra8Unorm,
            8,
            vec![1, 2, 3, 4, 99, 99, 99, 99, 5, 6, 7, 8, 88, 88, 88, 88],
        )
        .expect("valid image");
        assert_eq!(image.packed_bgra(), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(image.packed_rgba(), [3, 2, 1, 4, 7, 6, 5, 8]);
    }

    #[test]
    fn short_stride_is_rejected() {
        let error = ClipboardImage::new(
            PixelSize::new(2, 1).expect("valid size"),
            PixelFormat::Bgra8Unorm,
            4,
            vec![0; 4],
        )
        .unwrap_err();
        assert_eq!(error.kind(), ClipboardErrorKind::InvalidImage);
    }

    #[cfg(windows)]
    #[test]
    fn guarded_live_clipboard_publication() {
        if std::env::var_os("RUNESHOT_LIVE_CLIPBOARD_TEST").as_deref()
            != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        WindowsClipboard
            .publish(&rgba_test_image())
            .expect("dual-format clipboard publication should succeed");
    }
}
