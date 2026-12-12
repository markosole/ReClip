//! Preserve only the affected tiles of the composite beneath a masked annotation. Render
//! the annotation normally (including Multiply), then restore covered pixels beneath it.
use std::collections::{BTreeMap, btree_map::Entry};

use runeshot_domain::{DocumentPoint, DocumentRect};
use runeshot_editor::{
    BrushEraseDraft, BrushMask, Node, NodeId, NodeKind, StrokeNode, Transform2D,
};

use super::{
    FlattenError, MAX_RASTER_CANDIDATE_PIXELS, PixelRect, PixelSurface, Rgba8, enforce_limit,
    ink_coverage::strip_x, raster_bounds, validate_transform, vector,
};

const SIDE: u32 = 32;
const OFFSETS: [f64; 4] = [0.125, 0.375, 0.625, 0.875];

/// Geometry influencing one tile, shared by the complexity estimator and compositor.
#[derive(Default)]
pub(super) struct RegionPaint {
    pub(super) strokes: BTreeMap<NodeId, StrokeNode>,
    pub(super) masks: BTreeMap<NodeId, Vec<usize>>,
    pub(super) document_to_surface: Transform2D,
}

impl RegionPaint {
    pub(super) fn collect(
        &mut self,
        nodes: &[Node],
        parent: Transform2D,
        region: DocumentRect,
        draft: &BrushEraseDraft,
    ) {
        for node in nodes.iter().filter(|node| node.meta().visible) {
            let world = node.meta().transform.then(parent);
            if let Some(indices) = draft.region_masks(node.id(), region) {
                self.masks.insert(node.id(), indices);
            }
            match node.kind() {
                NodeKind::Group(group) => self.collect(group.children(), world, region, draft),
                NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke)
                    if vector::uses_ink_tiles(&stroke.style, world) =>
                {
                    let range = draft.stroke_range(node.id(), stroke.samples.len(), region);
                    if range.len() != stroke.samples.len() {
                        self.strokes.insert(
                            node.id(),
                            StrokeNode {
                                samples: stroke.samples[range].to_vec(),
                                style: stroke.style.clone(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

struct Tile {
    rect: PixelRect,
    before: PixelSurface,
    covered: Vec<u16>,
}

impl Tile {
    fn capture(surface: &PixelSurface, rect: PixelRect) -> Result<Self, FlattenError> {
        Ok(Self {
            rect,
            before: surface.crop(rect)?,
            covered: vec![0; (rect.width * rect.height) as usize],
        })
    }
}

#[derive(Default)]
pub(super) struct CutTiles(BTreeMap<(u32, u32), Tile>);

impl CutTiles {
    pub(super) fn capture<'a>(
        surface: &PixelSurface,
        node: &Node,
        world: Transform2D,
        masks: impl Iterator<Item = &'a BrushMask>,
        tile_clipped_stroke: bool,
        annotation_bounds: Option<DocumentRect>,
    ) -> Result<Self, FlattenError> {
        let mut tiles = Self::default();
        let bounds = if tile_clipped_stroke {
            DocumentRect::from_xywh(
                0.,
                0.,
                f64::from(surface.width()),
                f64::from(surface.height()),
            )?
        } else if let Some(bounds) = annotation_bounds {
            bounds
        } else {
            world.map_rect(painted_bounds(node)?)
        };

        let mut work = 0u64;
        for mask in masks {
            let brush_to_world = mask
                .local_to_brush
                .inverse()
                .ok_or(FlattenError::InvalidTransform)?
                .then(world);
            validate_transform(brush_to_world)?;
            let inverse = brush_to_world
                .inverse()
                .ok_or(FlattenError::InvalidTransform)?;
            let radius = mask.diameter * 0.5;
            let rx = radius * brush_to_world.m11.hypot(brush_to_world.m21);
            let ry = radius * brush_to_world.m12.hypot(brush_to_world.m22);
            let edge_error = 0.5
                * ((inverse.m11 + inverse.m21).hypot(inverse.m12 + inverse.m22))
                    .max((inverse.m11 - inverse.m21).hypot(inverse.m12 - inverse.m22));
            let Some(visible) = bounds.intersection(brush_to_world.map_rect(mask.clip)) else {
                continue;
            };
            for &[a, b] in &mask.segments {
                let start = brush_to_world.apply(a);
                let end = brush_to_world.apply(b);
                let Some(region) = raster_bounds(
                    visible.left().max(start.x().min(end.x()) - rx),
                    visible.top().max(start.y().min(end.y()) - ry),
                    visible.right().min(start.x().max(end.x()) + rx),
                    visible.bottom().min(start.y().max(end.y()) + ry),
                    surface.width(),
                    surface.height(),
                ) else {
                    continue;
                };
                let capsule = Capsule::new(a, b, radius);
                for y in region.top / SIDE..region.bottom.div_ceil(SIDE) {
                    let ty = y * SIDE;
                    let height = SIDE.min(surface.height() - ty);
                    let Some((left, right)) =
                        strip_x(start, end, f64::from(ty) - ry, f64::from(ty + height) + ry)
                    else {
                        continue;
                    };
                    let Some(row) = raster_bounds(
                        (left - rx).max(f64::from(region.left)),
                        f64::from(region.top.max(ty)),
                        (right + rx).min(f64::from(region.right)),
                        f64::from(region.bottom.min(ty + height)),
                        surface.width(),
                        surface.height(),
                    ) else {
                        continue;
                    };
                    for x in row.left / SIDE..row.right.div_ceil(SIDE) {
                        let tx = x * SIDE;
                        let width = SIDE.min(surface.width() - tx);
                        let tile = match tiles.0.entry((x, y)) {
                            Entry::Occupied(entry) => entry.into_mut(),
                            Entry::Vacant(entry) => {
                                let rect = PixelRect::new(tx, ty, width, height)?;
                                entry.insert(Tile::capture(surface, rect)?)
                            }
                        };
                        let left = row.left.max(tx);
                        let right = row.right.min(tx + width);
                        work = work.saturating_add(
                            u64::from(row.bottom - row.top) * u64::from(right - left),
                        );
                        enforce_limit(
                            "eraser candidate pixels",
                            work,
                            MAX_RASTER_CANDIDATE_PIXELS,
                        )?;
                        for py in row.top..row.bottom {
                            for px in left..right {
                                let index = ((py - ty) * width + px - tx) as usize;
                                if tile.covered[index] != u16::MAX {
                                    let x = f64::from(px);
                                    let y = f64::from(py);
                                    tile.covered[index] |=
                                        capsule.coverage(inverse, x, y, mask.clip, edge_error);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(tiles)
    }

    pub(super) fn restore(self, surface: &mut PixelSurface) -> Result<(), FlattenError> {
        for tile in self.0.into_values() {
            for (row, mask_row) in
                (0..tile.rect.height).zip(tile.covered.chunks_exact(tile.rect.width as usize))
            {
                for (col, &coverage) in (0..tile.rect.width).zip(mask_row) {
                    if coverage == 0 {
                        continue;
                    }
                    let x = col + tile.rect.x;
                    let y = row + tile.rect.y;
                    let before = tile.before.pixel(col, row)?;
                    let pixel = if coverage == u16::MAX {
                        before
                    } else {
                        weighted_pixel(before, surface.pixel(x, y)?, coverage.count_ones())
                    };
                    surface.set_pixel(x, y, pixel)?;
                }
            }
        }
        Ok(())
    }
}

fn painted_bounds(node: &Node) -> Result<DocumentRect, FlattenError> {
    let bounds = node.local_bounds()?;
    if let NodeKind::Rectangle(shape) | NodeKind::Ellipse(shape) = node.kind()
        && let Some(stroke) = &shape.style.stroke
    {
        return Ok(DocumentRect::from_edges(
            bounds.left() - stroke.width,
            bounds.top() - stroke.width,
            bounds.right() + stroke.width,
            bounds.bottom() + stroke.width,
        )?);
    }
    Ok(bounds)
}

struct Capsule {
    start: DocumentPoint,
    dx: f64,
    dy: f64,
    length_squared: f64,
    radius: f64,
}

impl Capsule {
    fn new(start: DocumentPoint, end: DocumentPoint, radius: f64) -> Self {
        let dx = end.x() - start.x();
        let dy = end.y() - start.y();
        Self {
            start,
            dx,
            dy,
            length_squared: dx.mul_add(dx, dy * dy),
            radius,
        }
    }
    fn distance_squared(&self, x: f64, y: f64) -> f64 {
        let (vx, vy) = (x - self.start.x(), y - self.start.y());
        let t = if self.length_squared == 0.0 {
            0.0
        } else {
            (vx.mul_add(self.dx, vy * self.dy) / self.length_squared).clamp(0.0, 1.0)
        };
        let (dx, dy) = (vx - self.dx * t, vy - self.dy * t);
        dx.mul_add(dx, dy * dy)
    }
    fn coverage(&self, t: Transform2D, x: f64, y: f64, clip: DocumentRect, error: f64) -> u16 {
        let cx = t.m11 * (x + 0.5) + t.m21 * (y + 0.5) + t.dx;
        let cy = t.m12 * (x + 0.5) + t.m22 * (y + 0.5) + t.dy;
        let d = self.distance_squared(cx, cy);
        if d > (self.radius + error).powi(2) {
            return 0;
        }
        if self.radius > error
            && d <= (self.radius - error).powi(2)
            && cx - error >= clip.left()
            && cx + error <= clip.right()
            && cy - error >= clip.top()
            && cy + error <= clip.bottom()
        {
            return u16::MAX;
        }
        let mut bits = 0u16;
        let mut bit = 1u16;
        for oy in OFFSETS {
            for ox in OFFSETS {
                let px = cx + (ox - 0.5) * t.m11 + (oy - 0.5) * t.m21;
                let py = cy + (ox - 0.5) * t.m12 + (oy - 0.5) * t.m22;
                if px >= clip.left()
                    && px < clip.right()
                    && py >= clip.top()
                    && py < clip.bottom()
                    && self.distance_squared(px, py) <= self.radius * self.radius
                {
                    bits |= bit;
                }
                bit = bit.rotate_left(1);
            }
        }
        bits
    }
}

// Interpolate in premultiplied coordinates, returning straight RGBA for PixelSurface.
fn weighted_pixel(before: Rgba8, after: Rgba8, n: u32) -> Rgba8 {
    let a = u32::from(before.alpha) * n;
    let b = u32::from(after.alpha) * (16 - n);
    let sum = a + b;
    if sum == 0 {
        return before;
    }
    let color = |x: u8, y: u8| {
        u8::try_from((u32::from(x) * a + u32::from(y) * b + sum / 2) / sum).expect("weighted byte")
    };
    Rgba8 {
        red: color(before.red, after.red),
        green: color(before.green, after.green),
        blue: color(before.blue, after.blue),
        alpha: u8::try_from((sum + 8) / 16).expect("averaged alpha"),
    }
}
