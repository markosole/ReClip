//! Metadata-minimal PNG encoding.

use std::io::Write;

use thiserror::Error;

use crate::{PixelSurface, SurfaceError};

pub use png::Compression as PngCompression;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dpi {
    horizontal: f64,
    vertical: f64,
}

impl Dpi {
    pub fn new(horizontal: f64, vertical: f64) -> Result<Self, PngError> {
        if !valid_dpi(horizontal) || !valid_dpi(vertical) {
            return Err(PngError::InvalidDpi);
        }
        Ok(Self {
            horizontal,
            vertical,
        })
    }

    pub const fn horizontal(self) -> f64 {
        self.horizontal
    }

    pub const fn vertical(self) -> f64 {
        self.vertical
    }

    fn pixel_dimensions(self) -> Result<png::PixelDimensions, PngError> {
        Ok(png::PixelDimensions {
            xppu: pixels_per_meter(self.horizontal)?,
            yppu: pixels_per_meter(self.vertical)?,
            unit: png::Unit::Meter,
        })
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn pixels_per_meter(dpi: f64) -> Result<u32, PngError> {
    let value = (dpi / 0.0254).round();
    if value > 0.0 && value <= f64::from(u32::MAX) {
        // The explicit range and finiteness check in `Dpi::new` make this cast exact.
        Ok(value as u32)
    } else {
        Err(PngError::InvalidDpi)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PngOptions {
    pub dpi: Option<Dpi>,
}

pub fn encode_png(surface: &PixelSurface, options: PngOptions) -> Result<Vec<u8>, PngError> {
    encode_png_with_compression(surface, options, PngCompression::default())
}

pub fn encode_png_with_compression(
    surface: &PixelSurface,
    options: PngOptions,
    compression: PngCompression,
) -> Result<Vec<u8>, PngError> {
    let mut encoded = Vec::new();
    write_png_with_compression(surface, &mut encoded, options, compression)?;
    Ok(encoded)
}

pub fn write_png<W: Write>(
    surface: &PixelSurface,
    writer: W,
    options: PngOptions,
) -> Result<(), PngError> {
    write_png_with_compression(surface, writer, options, PngCompression::default())
}

fn write_png_with_compression<W: Write>(
    surface: &PixelSurface,
    writer: W,
    options: PngOptions,
    compression: PngCompression,
) -> Result<(), PngError> {
    // Flattened editor surfaces are already tightly packed RGBA, so this borrows their bytes.
    // Only padded or BGRA capture surfaces need a temporary channel-conversion buffer.
    let pixels = surface.rgba_bytes()?;
    let mut encoder = png::Encoder::new(writer, surface.width(), surface.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(compression);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    if let Some(dpi) = options.dpi {
        encoder.set_pixel_dims(Some(dpi.pixel_dimensions()?));
    }
    let mut png_writer = encoder
        .write_header()
        .map_err(|error| PngError::Encoding(error.to_string()))?;
    png_writer
        .write_image_data(&pixels)
        .map_err(|error| PngError::Encoding(error.to_string()))?;
    png_writer
        .finish()
        .map_err(|error| PngError::Encoding(error.to_string()))?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum PngError {
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error("DPI values must be finite, positive, and encodable as pixels per metre")]
    InvalidDpi,
    #[error("PNG encoding failed: {0}")]
    Encoding(String),
}

fn valid_dpi(value: f64) -> bool {
    value.is_finite() && value > 0.0 && (value / 0.0254).round() <= f64::from(u32::MAX)
}
