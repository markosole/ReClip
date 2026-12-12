//! Windows tracks the eraser pointer independently of canvas presentation. Rune's image
//! cursor contract uses a 2× PNG and a hotspot in logical points.
use std::sync::OnceLock;

use rune::{Cursor, CursorImage};
use runeshot_export::{PixelFormat, PixelSurface, PngOptions, encode_png};

use crate::State;

const MIN_DIAMETER: u16 = 2;
const MAX_DIAMETER: u16 = 128;
const MAX_PHYSICAL_SIDE: f64 = 256.0;
const SIZES: usize = (MAX_DIAMETER - MIN_DIAMETER + 1) as usize;
type Asset = OnceLock<Option<Box<[u8]>>>;
static PNGS: [[Asset; SIZES]; 2] = [const { [const { OnceLock::new() }; SIZES] }; 2];

#[derive(Clone, Copy, Debug)]
struct Ring {
    diameter: u16,
    object: bool,
}

impl Ring {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn at_scale(diameter: f32, object: bool, dpi: f64) -> Option<Self> {
        if !(f32::from(MIN_DIAMETER)..=f32::from(MAX_DIAMETER)).contains(&diameter)
            || !dpi.is_finite()
            || dpi <= 0.0
        {
            return None;
        }
        let diameter = diameter.round() as u16;
        ((f64::from(diameter) * dpi).round() <= MAX_PHYSICAL_SIDE)
            .then_some(Self { diameter, object })
    }

    fn png(self) -> Option<&'static [u8]> {
        PNGS[usize::from(self.object)][usize::from(self.diameter - MIN_DIAMETER)]
            .get_or_init(|| {
                let surface = self.pixels()?;
                Some(
                    encode_png(&surface, PngOptions::default())
                        .ok()?
                        .into_boxed_slice(),
                )
            })
            .as_deref()
    }

    fn cursor(self) -> Option<Cursor> {
        Some(Cursor::Image(CursorImage::png(
            self.png()?,
            [f32::from(self.diameter) * 0.5; 2],
        )))
    }

    fn pixels(self) -> Option<PixelSurface> {
        let side = u32::from(self.diameter) * 2;
        let radius = f64::from(self.diameter);
        let inner = radius - if self.object { 6.0 } else { 4.0 };
        let ink = if self.object { [255, 36, 46] } else { [255; 3] };
        let mut bytes = Vec::with_capacity((side * side * 4) as usize);
        for row in 0..side {
            let y = f64::from(row) + 0.5 - radius;
            for col in 0..side {
                let x = f64::from(col) + 0.5 - radius;
                let distance = (x * x + y * y).sqrt();
                let coverage = |r: f64| (r - distance + 0.5).clamp(0.0, 1.0);
                let center = coverage(inner);
                let alpha = coverage(radius) - center;
                if alpha == 0.0 {
                    bytes.extend_from_slice(&[0; 4]);
                } else {
                    let colored = (coverage(radius - 2.0) - center) / alpha;
                    bytes.extend(ink.map(|v| byte(f64::from(v) * colored)));
                    bytes.push(byte(255.0 * alpha));
                }
            }
        }
        PixelSurface::from_bytes(side, side, side as usize * 4, PixelFormat::Rgba8, bytes).ok()
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn byte(value: f64) -> u8 {
    value.round() as u8
}

impl State {
    /// The Windows document host opts in after constructing its real editor window.
    pub fn enable_native_eraser_cursor(&mut self) {
        self.native_eraser_cursor_enabled = cfg!(windows);
    }

    pub(super) fn native_eraser_cursor(&self, dpi: f64) -> Option<Cursor> {
        if !self.native_eraser_cursor_enabled {
            return None;
        }
        let (object, size) = self.eraser_cursor_appearance()?;
        Ring::at_scale(size, object, dpi)?.cursor()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{hint::black_box, ptr, time::Instant};

    #[test]
    fn native_eraser_dpi_hotspot_modes_and_asset_reuse() {
        assert!(!State::default().native_eraser_cursor_enabled);
        let brush = Ring::at_scale(31.6, false, 1.5).unwrap();
        let bytes = brush.png().unwrap();
        assert_eq!(&bytes[16..24], &[0, 0, 0, 64, 0, 0, 0, 64]);
        assert_eq!(
            brush.cursor(),
            Some(Cursor::Image(CursorImage::png(bytes, [16.0; 2])))
        );
        let same = Ring::at_scale(32.2, false, 2.0).unwrap();
        assert!(ptr::eq(bytes, same.png().unwrap()));
        let object = Ring::at_scale(32.0, true, 1.5).unwrap();
        assert_ne!(brush.cursor(), object.cursor());
        for (ring, color) in [(brush, [255; 3]), (object, [255, 36, 46])] {
            let surface = ring.pixels().unwrap();
            let center = surface.width() / 2;
            assert_eq!(surface.pixel(center, center).unwrap().alpha, 0);
            let border = surface.pixel(center, 0).unwrap();
            assert_eq!([border.red, border.green, border.blue], [0; 3]);
            assert!(border.alpha > 200);
            let band = surface.pixel(center, 3).unwrap();
            assert_eq!([band.red, band.green, band.blue], color);
        }
        assert!(Ring::at_scale(128.0, false, 2.0).is_some());
        for (size, dpi) in [
            (128.0, 2.1),
            (128.5, 1.0),
            (f32::NAN, 1.0),
            (32.0, f64::INFINITY),
        ] {
            assert!(Ring::at_scale(size, false, dpi).is_none());
        }
    }

    #[test]
    #[ignore = "explicit release-mode cursor asset timing"]
    fn native_eraser_cursor_timings() {
        let ring = Ring::at_scale(127., false, 1.).unwrap();
        let start = Instant::now();
        let bytes = ring.png().unwrap();
        let cold = start.elapsed();
        let start = Instant::now();
        for _ in 0..100_000 {
            black_box(black_box(ring).cursor().unwrap());
        }
        println!(
            "127 DIP source PNG ({} bytes): first {:?}, 100,000 cached cursor lookups {:?}",
            bytes.len(),
            cold,
            start.elapsed()
        );
    }
}
