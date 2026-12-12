use std::collections::HashMap;

use runeshot_domain::{DocumentPoint, DocumentRect};
use runeshot_editor::{Node, NodeId, NodeKind, Transform2D};

use super::{
    BTreeSet, FlattenError, PixelRect, PixelSurface, RasterBounds, Rgba8, apply_transform, byte,
    enforce_limit, raster_bounds_for_points, transformed_rect,
};

// Keep channels premultiplied until the final division so hidden RGB cannot bleed into a filter.
#[derive(Clone, Copy, Default)]
struct Sum([u64; 4]);

impl Sum {
    fn pixel(pixel: Rgba8) -> Self {
        let a = u64::from(pixel.alpha);
        Self([
            u64::from(pixel.red) * a,
            u64::from(pixel.green) * a,
            u64::from(pixel.blue) * a,
            a,
        ])
    }
    fn add(&mut self, value: Self) {
        for (a, b) in self.0.iter_mut().zip(value.0) {
            *a += b;
        }
    }
    fn sub(&mut self, value: Self) {
        for (a, b) in self.0.iter_mut().zip(value.0) {
            *a -= b;
        }
    }
    fn average(self, count: u64) -> Rgba8 {
        let [r, g, b, a] = self.0;
        if a == 0 {
            return Rgba8::TRANSPARENT;
        }
        let channel = |v| u8::try_from((v + a / 2) / a).expect("average is in range");
        Rgba8 {
            red: channel(r),
            green: channel(g),
            blue: channel(b),
            alpha: u8::try_from((a + count / 2) / count).expect("average alpha is in range"),
        }
    }
}

fn contains(rect: DocumentRect, point: DocumentPoint) -> bool {
    point.x() >= rect.left()
        && point.y() >= rect.top()
        && point.x() < rect.right()
        && point.y() < rect.bottom()
}

fn local_point(inverse: Transform2D, x: u32, y: u32) -> Result<DocumentPoint, FlattenError> {
    apply_transform(
        inverse,
        DocumentPoint::new(f64::from(x) + 0.5, f64::from(y) + 0.5)?,
    )
}

fn write(
    surface: &mut PixelSurface,
    x: u32,
    y: u32,
    filtered: Rgba8,
    opacity: f32,
) -> Result<(), FlattenError> {
    if opacity >= 1.0 {
        surface.set_pixel(x, y, filtered)?;
    } else if opacity > 0.0 {
        let orig = surface.pixel(x, y)?;
        let weight = u64::from(byte(f64::from(opacity)));
        let a = Sum::pixel(orig);
        let b = Sum::pixel(filtered);
        let sum = Sum(std::array::from_fn(|i| {
            a.0[i] * (255 - weight) + b.0[i] * weight
        }));
        surface.set_pixel(x, y, sum.average(255))?;
    }
    Ok(())
}

fn bounds(
    rect: DocumentRect,
    world: Transform2D,
    width: u32,
    height: u32,
) -> Result<Option<RasterBounds>, FlattenError> {
    Ok(raster_bounds_for_points(
        &transformed_rect(rect, world)?,
        width,
        height,
    ))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn blur_radii(radius: f64, world: Transform2D) -> Result<(u32, u32), FlattenError> {
    let dimension = |scale: f64| {
        let r = (radius * scale).round().max(1.0) as u64;
        enforce_limit("blur radius", r, 4096)?;
        Ok::<u32, FlattenError>(u32::try_from(r).expect("radius limit"))
    };
    Ok((
        dimension(world.m11.hypot(world.m21))?,
        dimension(world.m12.hypot(world.m22))?,
    ))
}

pub(super) fn blur(
    surface: &mut PixelSurface,
    rect: DocumentRect,
    world: Transform2D,
    radius: f64,
    opacity: f32,
) -> Result<(), FlattenError> {
    let Some(area) = bounds(rect, world, surface.width(), surface.height())? else {
        return Ok(());
    };
    let inverse = world.inverse().ok_or(FlattenError::InvalidTransform)?;
    let (rx, ry) = blur_radii(radius, world)?;
    let first_y = area.top.saturating_sub(ry);
    let last_y = area.bottom.saturating_add(ry).min(surface.height());
    let chunk_width = area.right - area.left;
    // Process vertical strips with an immutable source halo. Store horizontal averages as RGBA
    // bytes (one surface at most), then run the vertical window over this intermediate.
    let mut horizontal = PixelSurface::new(
        chunk_width,
        last_y - first_y,
        super::PixelFormat::Rgba8,
        Rgba8::TRANSPARENT,
    )?;
    let x_clamp =
        |x: i64| u32::try_from(x.clamp(0, i64::from(surface.width() - 1))).expect("clamped x");
    let count_x = u64::from(2 * rx + 1);
    let count_y = u64::from(2 * ry + 1);
    for y in first_y..last_y {
        let mut sum = Sum::default();
        for x in i64::from(area.left) - i64::from(rx)..=i64::from(area.left) + i64::from(rx) {
            sum.add(Sum::pixel(surface.pixel(x_clamp(x), y)?));
        }
        for x in area.left..area.right {
            horizontal.set_pixel(x - area.left, y - first_y, sum.average(count_x))?;
            sum.sub(Sum::pixel(
                surface.pixel(x_clamp(i64::from(x) - i64::from(rx)), y)?,
            ));
            sum.add(Sum::pixel(
                surface.pixel(x_clamp(i64::from(x) + i64::from(rx) + 1), y)?,
            ));
        }
    }
    let y_index = |y: i64| {
        u32::try_from(y.clamp(i64::from(first_y), i64::from(last_y - 1))).expect("clamped y")
            - first_y
    };
    for x in area.left..area.right {
        let col = x - area.left;
        let mut sum = Sum::default();
        for y in i64::from(area.top) - i64::from(ry)..=i64::from(area.top) + i64::from(ry) {
            sum.add(Sum::pixel(horizontal.pixel(col, y_index(y))?));
        }
        for y in area.top..area.bottom {
            if contains(rect, local_point(inverse, x, y)?) {
                write(surface, x, y, sum.average(count_y), opacity)?;
            }
            sum.sub(Sum::pixel(
                horizontal.pixel(col, y_index(i64::from(y) - i64::from(ry)))?,
            ));
            sum.add(Sum::pixel(
                horizontal.pixel(col, y_index(i64::from(y) + i64::from(ry) + 1))?,
            ));
        }
    }
    Ok(())
}

pub(super) fn pixelate(
    surface: &mut PixelSurface,
    rect: DocumentRect,
    world: Transform2D,
    size: f64,
    opacity: f32,
) -> Result<(), FlattenError> {
    let Some(area) = bounds(rect, world, surface.width(), surface.height())? else {
        return Ok(());
    };
    let inverse = world.inverse().ok_or(FlattenError::InvalidTransform)?;
    let block = size.round().max(1.0);
    if block <= 1.0 && super::translation_only(world) {
        return Ok(());
    }
    let cell = |x, y| -> Result<Option<(u64, u64)>, FlattenError> {
        let p = local_point(inverse, x, y)?;
        Ok(contains(rect, p).then(|| {
            (
                ((p.x() - rect.left()) / block).floor().to_bits(),
                ((p.y() - rect.top()) / block).floor().to_bits(),
            )
        }))
    };
    let mut cells = HashMap::<(u64, u64), (Sum, u64)>::new();
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            if let Some(k) = cell(x, y)? {
                let (sum, count) = cells.entry(k).or_default();
                sum.add(Sum::pixel(surface.pixel(x, y)?));
                *count += 1;
                enforce_limit("pixelation blocks", cells.len() as u64, 2_500_000)?;
            }
        }
    }
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            if let Some(k) = cell(x, y)? {
                let (sum, count) = cells[&k];
                write(surface, x, y, sum.average(count), opacity)?;
            }
        }
    }
    Ok(())
}

/// Enlarge a preview tile for filters above it, visiting nested scene layers back to front in
/// dependency order. This captures complete pixelation cells and the source halo of each blur.
pub(super) fn required_region(
    nodes: &[Node],
    parent: Transform2D,
    hidden: &BTreeSet<NodeId>,
    width: u32,
    height: u32,
    region: &mut PixelRect,
) -> Result<(), FlattenError> {
    for node in nodes.iter().rev() {
        if !node.meta().visible || hidden.contains(&node.id()) {
            continue;
        }
        let world = node.meta().transform.then(parent);
        let (rect, hx, hy) = match node.kind() {
            NodeKind::Group(group) => {
                required_region(group.children(), world, hidden, width, height, region)?;
                continue;
            }
            NodeKind::Blur(blur) => {
                let (x, y) = blur_radii(blur.radius, world)?;
                (blur.region.bounds, x, y)
            }
            NodeKind::Pixelate(effect) => {
                let size = effect.block_size.round().max(1.0);
                (
                    effect.region.bounds,
                    super::ceil_clip(size * (world.m11.abs() + world.m21.abs()), width),
                    super::ceil_clip(size * (world.m12.abs() + world.m22.abs()), height),
                )
            }
            _ => continue,
        };
        let Some(area) = bounds(rect, world, width, height)? else {
            continue;
        };
        let r = region.x + region.width;
        let b = region.y + region.height;
        let l = area.left.max(region.x);
        let t = area.top.max(region.y);
        let rr = area.right.min(r);
        let bb = area.bottom.min(b);
        if l >= rr || t >= bb {
            continue;
        }
        let left = region.x.min(l.saturating_sub(hx));
        let top = region.y.min(t.saturating_sub(hy));
        *region = PixelRect::new(
            left,
            top,
            r.max(rr.saturating_add(hx).min(width)) - left,
            b.max(bb.saturating_add(hy).min(height)) - top,
        )?;
    }
    Ok(())
}
