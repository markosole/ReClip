//! Checked owned pixel surfaces and deterministic CPU composition.

use std::borrow::Cow;

use thiserror::Error;

const BYTES_PER_PIXEL: usize = 4;
const MAX_OWNED_SURFACE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Rgba8 {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl Rgba8 {
    pub const TRANSPARENT: Self = Self {
        red: 0,
        green: 0,
        blue: 0,
        alpha: 0,
    };
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Rgb8 {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Result<Self, SurfaceError> {
        if width == 0 || height == 0 {
            Err(SurfaceError::InvalidDimensions { width, height })
        } else {
            Ok(Self {
                x,
                y,
                width,
                height,
            })
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BlitMode {
    #[default]
    Copy,
    SourceOver,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PixelSurface {
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    bytes: Vec<u8>,
}

impl PixelSurface {
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        fill: Rgba8,
    ) -> Result<Self, SurfaceError> {
        let stride = checked_row_bytes(width)?;
        let length = checked_surface_length(stride, height)?;
        ensure_allocation_limit(length)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| SurfaceError::AllocationFailed { bytes: length })?;
        bytes.resize(length, 0);
        let mut surface = Self {
            width,
            height,
            stride,
            format,
            bytes,
        };
        surface.fill(fill);
        Ok(surface)
    }

    pub fn from_bytes(
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
        bytes: Vec<u8>,
    ) -> Result<Self, SurfaceError> {
        let row_bytes = checked_row_bytes(width)?;
        if stride < row_bytes {
            return Err(SurfaceError::InvalidStride { stride, row_bytes });
        }
        let expected = checked_surface_length(stride, height)?;
        ensure_allocation_limit(expected)?;
        if bytes.len() != expected {
            return Err(SurfaceError::InvalidBufferLength {
                actual: bytes.len(),
                expected,
            });
        }
        Ok(Self {
            width,
            height,
            stride,
            format,
            bytes,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn stride(&self) -> usize {
        self.stride
    }

    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Transfers the owned pixel allocation without copying it.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn pixel(&self, x: u32, y: u32) -> Result<Rgba8, SurfaceError> {
        let index = self.pixel_index(x, y)?;
        Ok(decode(
            self.format,
            &self.bytes[index..index + BYTES_PER_PIXEL],
        ))
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, pixel: Rgba8) -> Result<(), SurfaceError> {
        let index = self.pixel_index(x, y)?;
        encode(
            self.format,
            pixel,
            &mut self.bytes[index..index + BYTES_PER_PIXEL],
        );
        Ok(())
    }

    pub fn fill(&mut self, pixel: Rgba8) {
        let encoded = encoded(self.format, pixel);
        let row_bytes = usize::try_from(self.width)
            .expect("u32 width fits usize on supported targets")
            * BYTES_PER_PIXEL;
        for row in self.bytes.chunks_exact_mut(self.stride) {
            let (pixels, _) = row[..row_bytes].as_chunks_mut::<BYTES_PER_PIXEL>();
            for destination in pixels {
                destination.copy_from_slice(&encoded);
            }
            row[row_bytes..].fill(0);
        }
    }

    pub fn to_format(&self, format: PixelFormat) -> Result<Self, SurfaceError> {
        if format == self.format {
            return Ok(self.clone());
        }
        // Convert directly from the borrowed source. Cloning first would retain the original,
        // a full clone, and the destination simultaneously: three full-image allocations.
        let mut converted = Self::new(self.width, self.height, format, Rgba8::TRANSPARENT)?;
        converted.blit(self, 0, 0, BlitMode::Copy)?;
        Ok(converted)
    }

    /// Converts this surface while reusing its owned allocation when the format already matches.
    ///
    /// Capture ownership paths should prefer this consuming form so establishing a canonical
    /// immutable background never creates an identical stable full-image copy.
    pub fn into_format(self, format: PixelFormat) -> Result<Self, SurfaceError> {
        if format == self.format {
            return Ok(self);
        }
        let mut converted = Self::new(self.width, self.height, format, Rgba8::TRANSPARENT)?;
        converted.blit(&self, 0, 0, BlitMode::Copy)?;
        Ok(converted)
    }

    fn validate_crop(&self, rect: PixelRect) -> Result<(), SurfaceError> {
        let right = rect
            .x
            .checked_add(rect.width)
            .ok_or(SurfaceError::Overflow)?;
        let bottom = rect
            .y
            .checked_add(rect.height)
            .ok_or(SurfaceError::Overflow)?;
        if right > self.width || bottom > self.height {
            return Err(SurfaceError::CropOutOfBounds {
                rect,
                width: self.width,
                height: self.height,
            });
        }
        Ok(())
    }

    pub fn crop(&self, rect: PixelRect) -> Result<Self, SurfaceError> {
        self.validate_crop(rect)?;
        let mut cropped = Self::new(rect.width, rect.height, self.format, Rgba8::TRANSPARENT)?;
        let first = self.pixel_index(rect.x, rect.y)?;
        let row_bytes = cropped.stride;
        for (source_row, target_row) in self.bytes[first..]
            .chunks(self.stride)
            .zip(cropped.bytes.chunks_exact_mut(row_bytes))
        {
            target_row.copy_from_slice(&source_row[..row_bytes]);
        }
        Ok(cropped)
    }

    /// Rotate losslessly, retaining the input allocation for zero turns.
    pub fn into_quarter_turns(self, turns: u8) -> Result<Self, SurfaceError> {
        if turns.is_multiple_of(4) {
            return Ok(self);
        }
        self.crop_quarter_turns(PixelRect::new(0, 0, self.width, self.height)?, turns)
    }

    /// Copy a source crop directly into its oriented output without an intermediate crop.
    pub fn crop_quarter_turns(&self, rect: PixelRect, turns: u8) -> Result<Self, SurfaceError> {
        let turns = turns % 4;
        if turns == 0 {
            return self.crop(rect);
        }
        self.validate_crop(rect)?;
        let (width, height) = if turns % 2 == 1 {
            (rect.height, rect.width)
        } else {
            (rect.width, rect.height)
        };
        let mut cropped = Self::new(width, height, self.format, Rgba8::TRANSPARENT)?;
        for y in 0..rect.height {
            let offset = self.pixel_index(rect.x, rect.y + y)?;
            let row = &self.bytes[offset..offset + rect.width as usize * BYTES_PER_PIXEL];
            for (x, pixel) in (0..rect.width).zip(row.as_chunks::<BYTES_PER_PIXEL>().0) {
                let (dx, dy) = match turns {
                    1 => (rect.height - 1 - y, x),
                    2 => (rect.width - 1 - x, rect.height - 1 - y),
                    _ => (y, rect.width - 1 - x),
                };
                let dest = dy as usize * cropped.stride + dx as usize * BYTES_PER_PIXEL;
                cropped.bytes[dest..dest + BYTES_PER_PIXEL].copy_from_slice(pixel);
            }
        }
        Ok(cropped)
    }

    /// Blits with clipping. Signed positions allow monitor surfaces with negative virtual origins.
    pub fn blit(
        &mut self,
        source: &Self,
        destination_x: i64,
        destination_y: i64,
        mode: BlitMode,
    ) -> Result<(), SurfaceError> {
        let source_right = destination_x
            .checked_add(i64::from(source.width))
            .ok_or(SurfaceError::Overflow)?;
        let source_bottom = destination_y
            .checked_add(i64::from(source.height))
            .ok_or(SurfaceError::Overflow)?;
        let left = destination_x.max(0);
        let top = destination_y.max(0);
        let right = source_right.min(i64::from(self.width));
        let bottom = source_bottom.min(i64::from(self.height));
        if left >= right || top >= bottom {
            return Ok(());
        }

        if mode == BlitMode::Copy && self.format == source.format {
            let width = usize::try_from(right - left).map_err(|_| SurfaceError::Overflow)?;
            let target_x = usize::try_from(left).map_err(|_| SurfaceError::Overflow)?;
            let source_x =
                usize::try_from(left - destination_x).map_err(|_| SurfaceError::Overflow)?;
            let row_bytes = width * BYTES_PER_PIXEL;
            for y in top..bottom {
                let target_y = usize::try_from(y).map_err(|_| SurfaceError::Overflow)?;
                let source_y =
                    usize::try_from(y - destination_y).map_err(|_| SurfaceError::Overflow)?;
                let target_start = target_y * self.stride + target_x * BYTES_PER_PIXEL;
                let source_start = source_y * source.stride + source_x * BYTES_PER_PIXEL;
                self.bytes[target_start..target_start + row_bytes]
                    .copy_from_slice(&source.bytes[source_start..source_start + row_bytes]);
            }
            return Ok(());
        }
        for destination_y_i64 in top..bottom {
            for destination_x_i64 in left..right {
                let source_x = u32::try_from(destination_x_i64 - destination_x)
                    .map_err(|_| SurfaceError::Overflow)?;
                let source_y = u32::try_from(destination_y_i64 - destination_y)
                    .map_err(|_| SurfaceError::Overflow)?;
                let destination = (
                    u32::try_from(destination_x_i64).map_err(|_| SurfaceError::Overflow)?,
                    u32::try_from(destination_y_i64).map_err(|_| SurfaceError::Overflow)?,
                );
                let source_pixel = source.pixel(source_x, source_y)?;
                let result = match mode {
                    BlitMode::Copy => source_pixel,
                    BlitMode::SourceOver => {
                        source_over(source_pixel, self.pixel(destination.0, destination.1)?)
                    }
                };
                self.set_pixel(destination.0, destination.1, result)?;
            }
        }
        Ok(())
    }

    pub fn flatten_alpha(&self, background: Rgb8) -> Result<Self, SurfaceError> {
        let mut flattened = Self::new(self.width, self.height, self.format, Rgba8::TRANSPARENT)?;
        for y in 0..self.height {
            for x in 0..self.width {
                let pixel = self.pixel(x, y)?;
                let inverse = u32::from(u8::MAX - pixel.alpha);
                let alpha = u32::from(pixel.alpha);
                let channel = |source: u8, backdrop: u8| {
                    u8::try_from(
                        (u32::from(source) * alpha + u32::from(backdrop) * inverse + 127) / 255,
                    )
                    .expect("weighted byte channels stay within one byte")
                };
                flattened.set_pixel(
                    x,
                    y,
                    Rgba8 {
                        red: channel(pixel.red, background.red),
                        green: channel(pixel.green, background.green),
                        blue: channel(pixel.blue, background.blue),
                        alpha: u8::MAX,
                    },
                )?;
            }
        }
        Ok(flattened)
    }

    pub(crate) fn rgba_bytes(&self) -> Result<Cow<'_, [u8]>, SurfaceError> {
        let row_bytes = checked_row_bytes(self.width)?;
        if self.format == PixelFormat::Rgba8 && self.stride == row_bytes {
            return Ok(Cow::Borrowed(&self.bytes));
        }

        let length = checked_surface_length(row_bytes, self.height)?;
        ensure_allocation_limit(length)?;
        let mut packed = Vec::new();
        packed
            .try_reserve_exact(length)
            .map_err(|_| SurfaceError::AllocationFailed { bytes: length })?;
        for y in 0..self.height {
            for x in 0..self.width {
                let pixel = self.pixel(x, y)?;
                packed.extend_from_slice(&[pixel.red, pixel.green, pixel.blue, pixel.alpha]);
            }
        }
        Ok(Cow::Owned(packed))
    }

    pub(crate) fn blend_pixel(
        &mut self,
        x: u32,
        y: u32,
        source: Rgba8,
    ) -> Result<(), SurfaceError> {
        let index = self.pixel_index(x, y)?;
        let bytes = &mut self.bytes[index..index + BYTES_PER_PIXEL];
        let result = if source.alpha == 255 {
            source
        } else {
            source_over(source, decode(self.format, bytes))
        };
        encode(self.format, result, bytes);
        Ok(())
    }

    fn pixel_index(&self, x: u32, y: u32) -> Result<usize, SurfaceError> {
        if x >= self.width || y >= self.height {
            return Err(SurfaceError::PixelOutOfBounds {
                x,
                y,
                width: self.width,
                height: self.height,
            });
        }
        let row = usize::try_from(y).map_err(|_| SurfaceError::Overflow)?;
        let column = usize::try_from(x).map_err(|_| SurfaceError::Overflow)?;
        row.checked_mul(self.stride)
            .and_then(|offset| {
                column
                    .checked_mul(BYTES_PER_PIXEL)
                    .and_then(|x| offset.checked_add(x))
            })
            .ok_or(SurfaceError::Overflow)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfacePlacement<'a> {
    pub x: i32,
    pub y: i32,
    pub surface: &'a PixelSurface,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VirtualBounds {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

pub fn compose_surfaces(
    placements: &[SurfacePlacement<'_>],
    format: PixelFormat,
) -> Result<(PixelSurface, VirtualBounds), SurfaceError> {
    let first = placements.first().ok_or(SurfaceError::EmptyComposition)?;
    let mut left = i64::from(first.x);
    let mut top = i64::from(first.y);
    let mut right = left
        .checked_add(i64::from(first.surface.width))
        .ok_or(SurfaceError::Overflow)?;
    let mut bottom = top
        .checked_add(i64::from(first.surface.height))
        .ok_or(SurfaceError::Overflow)?;
    for placement in &placements[1..] {
        let x = i64::from(placement.x);
        let y = i64::from(placement.y);
        left = left.min(x);
        top = top.min(y);
        right = right.max(
            x.checked_add(i64::from(placement.surface.width))
                .ok_or(SurfaceError::Overflow)?,
        );
        bottom = bottom.max(
            y.checked_add(i64::from(placement.surface.height))
                .ok_or(SurfaceError::Overflow)?,
        );
    }
    let width = u32::try_from(right - left).map_err(|_| SurfaceError::CompositionTooLarge)?;
    let height = u32::try_from(bottom - top).map_err(|_| SurfaceError::CompositionTooLarge)?;
    let mut composed = PixelSurface::new(width, height, format, Rgba8::TRANSPARENT)?;
    for placement in placements {
        composed.blit(
            placement.surface,
            i64::from(placement.x) - left,
            i64::from(placement.y) - top,
            BlitMode::Copy,
        )?;
    }
    Ok((
        composed,
        VirtualBounds {
            x: left,
            y: top,
            width,
            height,
        },
    ))
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum SurfaceError {
    #[error("surface dimensions must be non-zero, got {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("pixel buffer size overflow")]
    Overflow,
    #[error("stride {stride} is smaller than active row size {row_bytes}")]
    InvalidStride { stride: usize, row_bytes: usize },
    #[error("pixel buffer has {actual} bytes; expected exactly {expected}")]
    InvalidBufferLength { actual: usize, expected: usize },
    #[error("could not allocate {bytes} bytes for a pixel surface")]
    AllocationFailed { bytes: usize },
    #[error("pixel surface requires {bytes} bytes; owned surfaces are limited to {limit} bytes")]
    SurfaceTooLarge { bytes: usize, limit: usize },
    #[error("pixel ({x}, {y}) is outside {width}x{height}")]
    PixelOutOfBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    #[error("crop {rect:?} is outside {width}x{height}")]
    CropOutOfBounds {
        rect: PixelRect,
        width: u32,
        height: u32,
    },
    #[error("at least one surface is required for composition")]
    EmptyComposition,
    #[error("composed virtual desktop exceeds supported pixel dimensions")]
    CompositionTooLarge,
}

fn checked_row_bytes(width: u32) -> Result<usize, SurfaceError> {
    if width == 0 {
        return Err(SurfaceError::InvalidDimensions { width, height: 0 });
    }
    usize::try_from(width)
        .map_err(|_| SurfaceError::Overflow)?
        .checked_mul(BYTES_PER_PIXEL)
        .ok_or(SurfaceError::Overflow)
}

fn checked_surface_length(stride: usize, height: u32) -> Result<usize, SurfaceError> {
    if height == 0 {
        return Err(SurfaceError::InvalidDimensions { width: 0, height });
    }
    stride
        .checked_mul(usize::try_from(height).map_err(|_| SurfaceError::Overflow)?)
        .ok_or(SurfaceError::Overflow)
}

fn ensure_allocation_limit(bytes: usize) -> Result<(), SurfaceError> {
    if bytes > MAX_OWNED_SURFACE_BYTES {
        Err(SurfaceError::SurfaceTooLarge {
            bytes,
            limit: MAX_OWNED_SURFACE_BYTES,
        })
    } else {
        Ok(())
    }
}

fn decode(format: PixelFormat, bytes: &[u8]) -> Rgba8 {
    match format {
        PixelFormat::Rgba8 => Rgba8 {
            red: bytes[0],
            green: bytes[1],
            blue: bytes[2],
            alpha: bytes[3],
        },
        PixelFormat::Bgra8 => Rgba8 {
            red: bytes[2],
            green: bytes[1],
            blue: bytes[0],
            alpha: bytes[3],
        },
    }
}

fn encode(format: PixelFormat, pixel: Rgba8, bytes: &mut [u8]) {
    bytes.copy_from_slice(&encoded(format, pixel));
}

fn encoded(format: PixelFormat, pixel: Rgba8) -> [u8; BYTES_PER_PIXEL] {
    match format {
        PixelFormat::Rgba8 => [pixel.red, pixel.green, pixel.blue, pixel.alpha],
        PixelFormat::Bgra8 => [pixel.blue, pixel.green, pixel.red, pixel.alpha],
    }
}

fn source_over(source: Rgba8, destination: Rgba8) -> Rgba8 {
    let source_alpha = u32::from(source.alpha);
    let destination_alpha = u32::from(destination.alpha);
    let inverse_source = u32::from(u8::MAX - source.alpha);
    let output_alpha_numerator = source_alpha * 255 + destination_alpha * inverse_source;
    if output_alpha_numerator == 0 {
        return Rgba8::TRANSPARENT;
    }
    let channel = |source_channel: u8, destination_channel: u8| {
        let numerator = u32::from(source_channel) * source_alpha * 255
            + u32::from(destination_channel) * destination_alpha * inverse_source;
        u8::try_from((numerator + output_alpha_numerator / 2) / output_alpha_numerator)
            .expect("source-over byte channel remains within one byte")
    };
    Rgba8 {
        red: channel(source.red, destination.red),
        green: channel(source.green, destination.green),
        blue: channel(source.blue, destination.blue),
        alpha: u8::try_from((output_alpha_numerator + 127) / 255)
            .expect("source-over alpha remains within one byte"),
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{PixelFormat, PixelSurface, Rgba8};

    #[test]
    fn rgba_export_borrows_tight_rgba_and_converts_other_layouts() {
        let rgba = PixelSurface::new(2, 1, PixelFormat::Rgba8, Rgba8::TRANSPARENT).unwrap();
        assert!(matches!(rgba.rgba_bytes().unwrap(), Cow::Borrowed(_)));

        let bgra = PixelSurface::new(2, 1, PixelFormat::Bgra8, Rgba8::TRANSPARENT).unwrap();
        assert!(matches!(bgra.rgba_bytes().unwrap(), Cow::Owned(_)));
    }
}
