//! JPEG file export with a white matte for transparent editor regions.

use image::codecs::jpeg::JpegEncoder;
use image::{GenericImageView, Rgb};
use thiserror::Error;

use crate::{PixelFormat, PixelSurface};

pub fn encode_jpeg(surface: &PixelSurface, quality: u8) -> Result<Vec<u8>, JpegError> {
    if !(1..=100).contains(&quality) {
        return Err(JpegError::InvalidQuality(quality));
    }
    u16::try_from(surface.width()).map_err(|_| JpegError::Dimensions)?;
    u16::try_from(surface.height()).map_err(|_| JpegError::Dimensions)?;
    let (red, blue) = match surface.format() {
        PixelFormat::Rgba8 => (0, 2),
        PixelFormat::Bgra8 => (2, 0),
    };
    let mut encoded = Vec::new();
    // The encoder reads one JPEG block at a time. Keep the canonical pixels borrowed instead
    // of building a full-size RGB staging image just to remove alpha or swap channels.
    let pixels = JpegPixels { surface, red, blue };
    JpegEncoder::new_with_quality(&mut encoded, quality)
        .encode_image(&pixels)
        .map_err(|error| JpegError::Encoding(error.to_string()))?;
    Ok(encoded)
}

struct JpegPixels<'a> {
    surface: &'a PixelSurface,
    red: usize,
    blue: usize,
}

impl GenericImageView for JpegPixels<'_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.surface.width(), self.surface.height())
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let offset = y as usize * self.surface.stride() + x as usize * 4;
        let pixel = &self.surface.bytes()[offset..offset + 4];
        let alpha = pixel[3];
        let rgb = [pixel[self.red], pixel[1], pixel[self.blue]];
        Rgb(if alpha == 255 {
            rgb
        } else {
            rgb.map(|channel| matte(channel, alpha))
        })
    }
}

#[allow(clippy::cast_possible_truncation)] // A weighted average of two u8 channels fits in u8.
fn matte(channel: u8, alpha: u8) -> u8 {
    (255 - ((255 - u16::from(channel)) * u16::from(alpha) + 127) / 255) as u8
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum JpegError {
    #[error("JPEG quality {0} is outside 1 to 100")]
    InvalidQuality(u8),
    #[error("image dimensions exceed the JPEG format limit")]
    Dimensions,
    #[error("JPEG encoding failed: {0}")]
    Encoding(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba8;

    #[test]
    fn jpeg_handles_padded_bgra_and_mattes_transparency() {
        let side = 32usize;
        let stride = side * 4 + 8;
        let mut bytes = vec![0; stride * side];
        for row in bytes.chunks_exact_mut(stride) {
            for pixel in row[..side * 4].as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&[17, 39, 200, 255]);
            }
            for pixel in row[16 * 4..side * 4].as_chunks_mut::<4>().0 {
                pixel[3] = 0;
            }
        }
        let surface = PixelSurface::from_bytes(32, 32, stride, PixelFormat::Bgra8, bytes).unwrap();
        let encoded = encode_jpeg(&surface, 95).unwrap();
        assert_eq!(&encoded[..2], &[0xff, 0xd8]);
        assert_ne!(encoded, encode_jpeg(&surface, 65).unwrap());
        let decoded = image::load_from_memory_with_format(&encoded, image::ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.dimensions(), (32, 32));
        let color = decoded.get_pixel(4, 4).0;
        assert!(
            color[0].abs_diff(200) <= 4 && color[1].abs_diff(39) <= 4 && color[2].abs_diff(17) <= 4
        );
        assert_eq!(decoded.get_pixel(27, 4).0, [255; 3]);
    }

    #[test]
    fn jpeg_rejects_invalid_dimensions_and_quality_before_encoding() {
        let surface = PixelSurface::new(65_536, 1, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
        assert_eq!(encode_jpeg(&surface, 0), Err(JpegError::InvalidQuality(0)));
        assert_eq!(
            encode_jpeg(&surface, 101),
            Err(JpegError::InvalidQuality(101))
        );
        assert_eq!(encode_jpeg(&surface, 95), Err(JpegError::Dimensions));
    }
}
