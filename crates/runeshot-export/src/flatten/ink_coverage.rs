//! A union of 4 × 4 subpixel coverage samples for round, constant-width ink.
//! Appending a segment only visits the pixels its capsule can cover. The mask
//! also makes a retraced translucent stroke composite exactly once.
use std::collections::BTreeMap;

use runeshot_domain::DocumentPoint;
use runeshot_editor::{NodeMeta, Rgba, StrokeNode, StrokeStyle, Transform2D};

use super::{FlattenError, PixelRect, PixelSurface, rgba8};

const SIDE: u32 = 128;
const SUBPIXELS: [f64; 4] = [0.125, 0.375, 0.625, 0.875];

/// Coverage of one bounded document-space region. Individual segments can be
/// appended repeatedly. The cost of adding a segment is independent of the
/// number of earlier samples or visits to the region.
#[derive(Clone, Debug)]
pub struct InkCoverage {
    region: PixelRect,
    masks: Vec<u16>,
    used: Option<[u32; 4]>,
}

impl InkCoverage {
    /// Tile side used by both the incremental canvas and the reference renderer.
    pub const TILE_SIDE: u32 = SIDE;

    pub fn new(region: PixelRect) -> Result<Self, FlattenError> {
        if region.width == 0
            || region.height == 0
            || region.x.checked_add(region.width).is_none()
            || region.y.checked_add(region.height).is_none()
        {
            return Err(crate::SurfaceError::InvalidDimensions {
                width: region.width,
                height: region.height,
            }
            .into());
        }
        let length = u64::from(region.width) * u64::from(region.height);
        if length > u64::from(SIDE * SIDE) {
            return Err(FlattenError::ComplexityLimitExceeded {
                resource: "stroke tile pixels",
                actual: length,
                limit: u64::from(SIDE * SIDE),
            });
        }
        Ok(Self {
            region,
            masks: vec![0; usize::try_from(length).expect("tile is bounded")],
            used: None,
        })
    }

    /// Add one round-ended segment in absolute image pixel coordinates.
    pub fn add_segment(&mut self, a: DocumentPoint, b: DocumentPoint, width: f64) -> bool {
        self.visit_segment(a, b, width, true, |_, _, _| {
            Ok::<_, std::convert::Infallible>(())
        })
        .expect("coverage-only update is infallible")
    }

    fn visit_segment<E>(
        &mut self,
        a: DocumentPoint,
        b: DocumentPoint,
        width: f64,
        settle: bool,
        mut visit: impl FnMut(u32, u32, u32) -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut changed = false;
        let radius = width * 0.5;
        let r2 = radius * radius;
        let dx = b.x() - a.x();
        let dy = b.y() - a.y();
        let len2 = dx.mul_add(dx, dy * dy);
        let xend = self.region.x + self.region.width;
        let yend = self.region.y + self.region.height;
        let y0 = floor_u32(a.y().min(b.y()) - radius).max(self.region.y);
        let y1 = ceil_u32(a.y().max(b.y()) + radius).min(yend);
        let inner = (radius - std::f64::consts::FRAC_1_SQRT_2).max(0.).powi(2);
        let outer = (radius + std::f64::consts::FRAC_1_SQRT_2).powi(2);
        let distance = |x: f64, y: f64| {
            let (vx, vy) = (x - a.x(), y - a.y());
            let fraction = if len2 == 0.0 {
                0.0
            } else {
                (vx.mul_add(dx, vy * dy) / len2).clamp(0.0, 1.0)
            };
            let (ex, ey) = (vx - fraction * dx, vy - fraction * dy);
            ex.mul_add(ex, ey * ey)
        };
        for y in y0..y1 {
            let Some((lo, hi)) = strip_x(a, b, f64::from(y) - radius, f64::from(y + 1) + radius)
            else {
                continue;
            };
            let start = floor_u32(lo - radius).max(self.region.x);
            let stop = ceil_u32(hi + radius).min(xend);
            for x in start..stop {
                let index = (y - self.region.y) as usize * self.region.width as usize
                    + (x - self.region.x) as usize;
                let previous = self.masks[index];
                if previous == u16::MAX {
                    continue;
                }
                let center = distance(f64::from(x) + 0.5, f64::from(y) + 0.5);
                if center > outer {
                    continue;
                }
                let mut bits = previous;
                if radius >= std::f64::consts::FRAC_1_SQRT_2 && center <= inner {
                    bits = u16::MAX;
                } else {
                    let mut bit = 1u16;
                    for oy in SUBPIXELS {
                        for ox in SUBPIXELS {
                            if bits & bit == 0
                                && distance(f64::from(x) + ox, f64::from(y) + oy) <= r2
                            {
                                bits |= bit;
                            }
                            bit = bit.rotate_left(1);
                        }
                    }
                }
                if bits != previous {
                    changed = true;
                    if settle {
                        self.masks[index] = bits;
                        let bounds = self.used.get_or_insert([x, y, x + 1, y + 1]);
                        bounds[0] = bounds[0].min(x);
                        bounds[1] = bounds[1].min(y);
                        bounds[2] = bounds[2].max(x + 1);
                        bounds[3] = bounds[3].max(y + 1);
                    }
                    visit(x - self.region.x, y - self.region.y, bits.count_ones())?;
                }
            }
        }
        Ok(changed)
    }

    /// Composite onto the unchanged pixels beneath this stroke. Set the
    /// destination offset to (0,0) for a preview tile or its actual image
    /// offset for a full output surface.
    pub fn paint_on(
        &self,
        surface: &mut PixelSurface,
        offset: (u32, u32),
        color: Rgba,
        meta: &NodeMeta,
    ) -> Result<(), FlattenError> {
        let Some([left, top, right, bottom]) = self.used else {
            return Ok(());
        };
        let source = rgba8(color, f64::from(meta.opacity.get()));
        for y in top..bottom {
            let local_y = y - self.region.y;
            let row = local_y as usize * self.region.width as usize;
            for x in left..right {
                let local_x = x - self.region.x;
                let count = self.masks[row + local_x as usize].count_ones();
                if count == 0 {
                    continue;
                }
                super::vector::composite(
                    surface,
                    offset.0.saturating_add(local_x),
                    offset.1.saturating_add(local_y),
                    covered(source, count),
                    meta.blend_mode,
                )?;
            }
        }
        Ok(())
    }
}

fn covered(mut pixel: crate::Rgba8, count: u32) -> crate::Rgba8 {
    pixel.alpha =
        u8::try_from((u32::from(pixel.alpha) * count + 8) / 16).expect("coverage fits u8");
    pixel
}

/// A live tile keeps the image under the gesture and its settled result. Each update
/// blends only newly covered pixels, including at translucent overlaps. The moving
/// tip uses the settled masks without modifying them or copying the full mask tile.
#[derive(Debug)]
pub struct LiveInkTile {
    coverage: InkCoverage,
    base: PixelSurface,
    settled: PixelSurface,
}

impl LiveInkTile {
    pub fn new(region: PixelRect, base: PixelSurface) -> Result<Self, FlattenError> {
        if (base.width(), base.height()) != (region.width, region.height) {
            return Err(FlattenError::BackgroundSizeMismatch {
                actual_width: base.width(),
                actual_height: base.height(),
                expected_width: region.width,
                expected_height: region.height,
            });
        }
        Ok(Self {
            coverage: InkCoverage::new(region)?,
            settled: base.clone(),
            base,
        })
    }

    pub fn update(
        &mut self,
        settled: impl IntoIterator<Item = (DocumentPoint, DocumentPoint)>,
        tip: Option<(DocumentPoint, DocumentPoint)>,
        restore_tip: bool,
        style: &StrokeStyle,
        meta: &NodeMeta,
    ) -> Result<Option<PixelSurface>, FlattenError> {
        let color = rgba8(style.color, f64::from(meta.opacity.get()));
        let mut draw = |(from, to), permanent, output: &mut PixelSurface| {
            self.coverage
                .visit_segment(from, to, style.width, permanent, |x, y, count| {
                    output.set_pixel(x, y, self.base.pixel(x, y)?)?;
                    super::vector::composite(output, x, y, covered(color, count), meta.blend_mode)
                })
        };
        let mut changed = false;
        for segment in settled {
            changed |= draw(segment, true, &mut self.settled)?;
        }
        if !changed && !restore_tip && tip.is_none() {
            return Ok(None);
        }
        let mut output = self.settled.clone();
        if let Some(segment) = tip {
            let new_tip = draw(segment, false, &mut output)?;
            if !changed && !restore_tip && !new_tip {
                return Ok(None);
            }
        }
        Ok(Some(output))
    }
}

pub(super) fn paint_round(
    surface: &mut PixelSurface,
    stroke: &StrokeNode,
    world: Transform2D,
    meta: &NodeMeta,
) -> Result<(), FlattenError> {
    let Some(first) = stroke.samples.first() else {
        return Ok(());
    };
    let radius = stroke.style.width / 2.0;
    let mut tiles = BTreeMap::new();
    let mut start = world.apply(first.position());
    for sample in &stroke.samples {
        let end = world.apply(sample.position());
        let top = floor_u32(start.y().min(end.y()) - radius) / SIDE;
        let bottom = ceil_u32(start.y().max(end.y()) + radius)
            .min(surface.height())
            .div_ceil(SIDE);
        for tile_row in top..bottom {
            let origin_y = tile_row * SIDE;
            let height = SIDE.min(surface.height() - origin_y);
            let Some((lo, hi)) = strip_x(
                start,
                end,
                f64::from(origin_y) - radius,
                f64::from(origin_y + height) + radius,
            ) else {
                continue;
            };
            let left = floor_u32(lo - radius) / SIDE;
            let right = ceil_u32(hi + radius).min(surface.width()).div_ceil(SIDE);
            for tile_column in left..right {
                let origin_x = tile_column * SIDE;
                let width = SIDE.min(surface.width() - origin_x);
                let tile = match tiles.entry((origin_x, origin_y)) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                        InkCoverage::new(PixelRect::new(origin_x, origin_y, width, height)?)?,
                    ),
                };
                tile.add_segment(start, end, stroke.style.width);
            }
        }
        start = end;
    }
    for (origin, mask) in tiles {
        mask.paint_on(surface, origin, stroke.style.color, meta)?;
    }
    Ok(())
}

pub(super) fn strip_x(
    a: DocumentPoint,
    b: DocumentPoint,
    low: f64,
    high: f64,
) -> Option<(f64, f64)> {
    let dy = b.y() - a.y();
    if dy == 0.0 {
        return (low <= a.y() && a.y() <= high).then_some((a.x().min(b.x()), a.x().max(b.x())));
    }
    let p = (low - a.y()) / dy;
    let q = (high - a.y()) / dy;
    let t0 = p.min(q).max(0.0);
    let t1 = p.max(q).min(1.0);
    if t0 > t1 {
        return None;
    }
    let x0 = (b.x() - a.x()).mul_add(t0, a.x());
    let x1 = (b.x() - a.x()).mul_add(t1, a.x());
    Some((x0.min(x1), x0.max(x1)))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn floor_u32(value: f64) -> u32 {
    value.floor() as u32
}
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn ceil_u32(value: f64) -> u32 {
    value.ceil() as u32
}
