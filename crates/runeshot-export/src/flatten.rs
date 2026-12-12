//! Deterministic CPU reference flattener.

use std::collections::BTreeSet;

mod canvas;
pub use canvas::{
    DARK_CANVAS_FILL, LIGHT_CANVAS_FILL, annotation_bounds, canvas_bounds, canvas_can_expand,
    canvas_margins, flatten_canvas, include_canvas_bounds,
};
mod brush;
use brush::RegionPaint;
mod effects;
mod ink_coverage;
pub use ink_coverage::{InkCoverage, LiveInkTile};
mod lettering;
mod target;
pub use lettering::{TextBoxMetrics, measure_text, text_box_metrics};
pub use target::{target_footprint, target_footprint_in};
mod vector;
pub use vector::{AnnotationPaths, AnnotationStroke, annotation_paths, paint_stroke};

use runeshot_domain::{DocumentPoint, DocumentRect};
use runeshot_editor::{
    BrushEraseDraft, Document, DocumentError, LineNode, Node, NodeId, NodeKind, Rgba, Transform2D,
};
use thiserror::Error;

use crate::{PixelFormat, PixelRect, PixelSurface, Rgba8, SurfaceError};

const MAX_RENDER_NODES: u64 = 10_000;
const MAX_RENDER_SEGMENTS: u64 = 100_000;
const MAX_RASTER_CANDIDATE_PIXELS: u64 = 250_000_000;
const CONSERVATIVE_INTERSECTION_EPSILON: f64 = 1.0e-9;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderNotice {
    pub node_id: NodeId,
    pub feature: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FlattenOutput {
    pub surface: PixelSurface,
    pub notices: Vec<RenderNotice>,
}

/// Flattens a document over its immutable source pixels. Secure redaction is always an opaque,
/// conservative replacement and deliberately ignores node opacity/blend settings.
///
/// To keep imported documents from monopolizing the process, this reference renderer rejects
/// documents with more than 10,000 nodes, 100,000 drawable line segments, or 250,000,000
/// candidate pixels after transformed bounds are clipped to the canvas.
pub fn flatten_document(
    background: &PixelSurface,
    document: &Document,
) -> Result<FlattenOutput, FlattenError> {
    flatten_document_instrumented(background, document, &mut NoopFlattenInstrumentation)
}

fn flatten_document_instrumented<I: FlattenInstrumentation>(
    background: &PixelSurface,
    document: &Document,
    instrumentation: &mut I,
) -> Result<FlattenOutput, FlattenError> {
    flatten_document_oriented(
        background,
        document,
        document.quarter_turns(),
        instrumentation,
    )
}

fn flatten_document_oriented<I: FlattenInstrumentation>(
    background: &PixelSurface,
    document: &Document,
    turns: u8,
    instrumentation: &mut I,
) -> Result<FlattenOutput, FlattenError> {
    document.validate()?;
    let canvas_width = exact_dimension(document.canvas_size().width())?;
    let canvas_height = exact_dimension(document.canvas_size().height())?;
    let source_width = exact_dimension(document.background().pixel_size().width())?;
    let source_height = exact_dimension(document.background().pixel_size().height())?;
    if background.width() != source_width
        || background.height() != source_height
        || source_width != canvas_width
        || source_height != canvas_height
    {
        return Err(FlattenError::BackgroundSizeMismatch {
            actual_width: background.width(),
            actual_height: background.height(),
            expected_width: canvas_width,
            expected_height: canvas_height,
        });
    }

    enforce_limit("nodes", count_nodes(document.nodes())?, MAX_RENDER_NODES)?;
    let region_paint = RegionPaint::default();
    let mut complexity = RenderComplexity::default();
    estimate_nodes(
        document.nodes(),
        Transform2D::IDENTITY,
        canvas_width,
        canvas_height,
        &mut complexity,
        &region_paint,
        &BTreeSet::new(),
    )?;

    let mut surface = background.to_format(PixelFormat::Rgba8)?;
    instrumentation.working_surface_created(u64::from(canvas_width) * u64::from(canvas_height));
    let mut notices = Vec::new();
    render_nodes(
        &mut surface,
        document.nodes(),
        Transform2D::IDENTITY,
        &mut notices,
        &BTreeSet::new(),
        None,
    )?;
    let crop = pixel_rect(document.crop())?;
    let full_canvas = PixelRect::new(0, 0, canvas_width, canvas_height)?;
    let surface = if crop == full_canvas && turns == 0 {
        surface
    } else {
        let cropped = surface.crop_quarter_turns(crop, turns)?;
        instrumentation.crop_surface_created(u64::from(crop.width) * u64::from(crop.height));
        cropped
    };
    Ok(FlattenOutput { surface, notices })
}

trait FlattenInstrumentation {
    fn working_surface_created(&mut self, pixels_copied: u64);
    fn crop_surface_created(&mut self, pixels_copied: u64);
}

struct NoopFlattenInstrumentation;

/// Renders an absolute document-space tile while omitting transient eraser targets.
/// The crop and other viewport state are applied by the caller when placing the tile.
pub fn flatten_region_excluding(
    background: &PixelSurface,
    document: &Document,
    region: PixelRect,
    hidden: &BTreeSet<NodeId>,
) -> Result<PixelSurface, FlattenError> {
    render_region(background, document, region, hidden, None)
}

/// Preview uncommitted brush cuts on a document-space tile using the output compositor.
pub fn flatten_region_with_brush(
    background: &PixelSurface,
    document: &Document,
    region: PixelRect,
    draft: &BrushEraseDraft,
) -> Result<PixelSurface, FlattenError> {
    render_region(background, document, region, &BTreeSet::new(), Some(draft))
}

/// Refresh a source-space tile after one brush segment, preserving all previously displayed
/// pixels outside the swept footprint. Filters may depend on neighboring tiles, so they use
/// the full region compositor. `previous` is the unrotated preview immediately before the
/// segment, or the committed base when first visiting this tile.
pub fn update_brush_tile(
    background: &PixelSurface,
    document: &Document,
    tile: PixelRect,
    draft: &BrushEraseDraft,
    [from, to]: [DocumentPoint; 2],
    mut previous: PixelSurface,
) -> Result<PixelSurface, FlattenError> {
    if draft.has_filter_dependencies()
        || previous.width() != tile.width
        || previous.height() != tile.height
    {
        return flatten_region_with_brush(background, document, tile, draft);
    }
    let radius = draft.diameter() * 0.5 + 1.0;
    let origin_x = f64::from(tile.x);
    let origin_y = f64::from(tile.y);
    let Some(damage) = raster_bounds(
        from.x().min(to.x()) - radius - origin_x,
        from.y().min(to.y()) - radius - origin_y,
        from.x().max(to.x()) + radius - origin_x,
        from.y().max(to.y()) + radius - origin_y,
        tile.width,
        tile.height,
    ) else {
        return Ok(previous);
    };
    let region = PixelRect::new(
        tile.x
            .checked_add(damage.left)
            .ok_or(SurfaceError::Overflow)?,
        tile.y
            .checked_add(damage.top)
            .ok_or(SurfaceError::Overflow)?,
        damage.right - damage.left,
        damage.bottom - damage.top,
    )?;
    let pixels = flatten_region_with_brush(background, document, region, draft)?;
    if region == tile {
        return Ok(pixels);
    }
    previous.blit(
        &pixels,
        i64::from(damage.left),
        i64::from(damage.top),
        crate::BlitMode::Copy,
    )?;
    Ok(previous)
}

fn render_region(
    background: &PixelSurface,
    document: &Document,
    region: PixelRect,
    hidden: &BTreeSet<NodeId>,
    draft: Option<&BrushEraseDraft>,
) -> Result<PixelSurface, FlattenError> {
    if region
        .x
        .checked_add(region.width)
        .is_none_or(|end| end > background.width())
        || region
            .y
            .checked_add(region.height)
            .is_none_or(|end| end > background.height())
    {
        return Err(SurfaceError::CropOutOfBounds {
            rect: region,
            width: background.width(),
            height: background.height(),
        }
        .into());
    }
    enforce_limit("nodes", count_nodes(document.nodes())?, MAX_RENDER_NODES)?;
    let mut work = region;
    effects::required_region(
        document.nodes(),
        Transform2D::IDENTITY,
        hidden,
        background.width(),
        background.height(),
        &mut work,
    )?;
    let offset = Transform2D::translation(-f64::from(work.x), -f64::from(work.y))?;
    let mut region_paint = RegionPaint {
        document_to_surface: offset,
        ..RegionPaint::default()
    };
    if let Some(draft) = draft {
        let bounds = DocumentRect::from_xywh(
            f64::from(work.x),
            f64::from(work.y),
            f64::from(work.width),
            f64::from(work.height),
        )?;
        region_paint.collect(document.nodes(), Transform2D::IDENTITY, bounds, draft);
    }
    estimate_nodes(
        document.nodes(),
        offset,
        work.width,
        work.height,
        &mut RenderComplexity::default(),
        &region_paint,
        hidden,
    )?;
    let mut tile = background.crop(work)?.into_format(PixelFormat::Rgba8)?;
    render_region_nodes(
        &mut tile,
        document.nodes(),
        Transform2D::IDENTITY,
        &mut Vec::new(),
        hidden,
        draft,
        &region_paint,
    )?;
    if work != region {
        tile = tile.crop(PixelRect::new(
            region.x - work.x,
            region.y - work.y,
            region.width,
            region.height,
        )?)?;
    }
    Ok(tile)
}

impl FlattenInstrumentation for NoopFlattenInstrumentation {
    fn working_surface_created(&mut self, _: u64) {}

    fn crop_surface_created(&mut self, _: u64) {}
}

fn render_nodes(
    surface: &mut PixelSurface,
    nodes: &[Node],
    document_to_surface: Transform2D,
    notices: &mut Vec<RenderNotice>,
    hidden: &BTreeSet<NodeId>,
    draft: Option<&BrushEraseDraft>,
) -> Result<(), FlattenError> {
    render_region_nodes(
        surface,
        nodes,
        Transform2D::IDENTITY,
        notices,
        hidden,
        draft,
        &RegionPaint {
            document_to_surface,
            ..RegionPaint::default()
        },
    )
}

fn render_region_nodes(
    surface: &mut PixelSurface,
    nodes: &[Node],
    parent: Transform2D,
    notices: &mut Vec<RenderNotice>,
    hidden: &BTreeSet<NodeId>,
    draft: Option<&BrushEraseDraft>,
    region_paint: &RegionPaint,
) -> Result<(), FlattenError> {
    for node in nodes {
        if !node.meta().visible
            || hidden.contains(&node.id())
            || draft.is_some_and(|d| d.covers_whole_node(node))
        {
            continue;
        }
        let document_transform = node.meta().transform.then(parent);
        let projection = region_paint.document_to_surface;
        let world = document_transform.then(projection);
        validate_transform(world)?;
        let clipped = region_paint.strokes.get(&node.id());
        if clipped.is_some_and(|stroke| stroke.samples.is_empty()) {
            continue;
        }
        let brush_mask = draft.and_then(|brush| brush.mask(node.id()));
        let indices = region_paint.masks.get(&node.id());
        let count = indices.map_or(node.erasures().len(), Vec::len);
        let cuts = if count == 0 && brush_mask.is_none() {
            None
        } else {
            let annotation_bounds = vector::annotation_paths_at(node, document_transform)?
                .map(|paths| paths.bounds(projection))
                .transpose()?
                .flatten();
            Some(brush::CutTiles::capture(
                surface,
                node,
                world,
                (0..count)
                    .map(|i| &node.erasures()[indices.map_or(i, |list| list[i])])
                    .chain(brush_mask),
                clipped.is_some(),
                annotation_bounds,
            )?)
        };
        match node.kind() {
            NodeKind::SecureRedaction(redaction) => fill_secure_rect(
                surface,
                redaction.region.bounds,
                world,
                opaque_rgb8(redaction.fill),
            )?,
            NodeKind::Rectangle(_)
            | NodeKind::Ellipse(_)
            | NodeKind::Line(_)
            | NodeKind::Arrow(_) => {
                vector::paint_annotation(surface, node, document_transform, projection)?;
            }
            NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
                paint_stroke(surface, clipped.unwrap_or(stroke), world, node.meta())?;
            }
            NodeKind::StepBadge(step) => lettering::badge(surface, step, world, node.meta())?,
            NodeKind::Group(group) => {
                if node.meta().opacity.get() < 1.0
                    || node.meta().blend_mode != runeshot_editor::BlendMode::Normal
                {
                    notices.push(notice(node, "group compositing"));
                }
                render_region_nodes(
                    surface,
                    group.children(),
                    document_transform,
                    notices,
                    hidden,
                    draft,
                    region_paint,
                )?;
            }
            NodeKind::Text(text) => lettering::text(surface, text, world, node.meta())?,
            NodeKind::Blur(effect) => effects::blur(
                surface,
                effect.region.bounds,
                world,
                effect.radius,
                node.meta().opacity.get(),
            )?,
            NodeKind::Pixelate(effect) => effects::pixelate(
                surface,
                effect.region.bounds,
                world,
                effect.block_size,
                node.meta().opacity.get(),
            )?,
        }
        if let Some(cuts) = cuts {
            cuts.restore(surface)?;
        }
    }
    Ok(())
}

fn fill_secure_rect(
    surface: &mut PixelSurface,
    rect: DocumentRect,
    transform: Transform2D,
    color: Rgba8,
) -> Result<(), FlattenError> {
    let polygon = transformed_rect(rect, transform)?;
    let Some(bounds) = raster_bounds_for_points(&polygon, surface.width(), surface.height()) else {
        return Ok(());
    };
    for y in bounds.top..bounds.bottom {
        for x in bounds.left..bounds.right {
            if convex_polygon_intersects_pixel(&polygon, x, y) {
                surface.set_pixel(x, y, color)?;
            }
        }
    }
    Ok(())
}

fn transformed_width(width: f64, transform: Transform2D) -> Result<f64, FlattenError> {
    let x_scale = transform.m11.hypot(transform.m12);
    let y_scale = transform.m21.hypot(transform.m22);
    let transformed = width * x_scale.max(y_scale);
    if transformed.is_finite() && transformed > 0.0 {
        Ok(transformed)
    } else {
        Err(FlattenError::InvalidTransform)
    }
}

#[derive(Clone, Copy, Debug)]
struct RasterBounds {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl RasterBounds {
    fn area(self) -> u64 {
        u64::from(self.right - self.left) * u64::from(self.bottom - self.top)
    }
}

#[derive(Default)]
struct RenderComplexity {
    segments: u64,
    raster_candidate_pixels: u64,
}

fn count_nodes(nodes: &[Node]) -> Result<u64, FlattenError> {
    let mut count =
        u64::try_from(nodes.len()).map_err(|_| FlattenError::ComplexityLimitExceeded {
            resource: "nodes",
            actual: u64::MAX,
            limit: MAX_RENDER_NODES,
        })?;
    for node in nodes {
        if let NodeKind::Group(group) = node.kind() {
            count = count.checked_add(count_nodes(group.children())?).ok_or(
                FlattenError::ComplexityLimitExceeded {
                    resource: "nodes",
                    actual: u64::MAX,
                    limit: MAX_RENDER_NODES,
                },
            )?;
            enforce_limit("nodes", count, MAX_RENDER_NODES)?;
        }
    }
    Ok(count)
}

fn estimate_nodes(
    nodes: &[Node],
    parent: Transform2D,
    width: u32,
    height: u32,
    complexity: &mut RenderComplexity,
    region_paint: &RegionPaint,
    hidden: &BTreeSet<NodeId>,
) -> Result<(), FlattenError> {
    for node in nodes {
        if !node.meta().visible || hidden.contains(&node.id()) {
            continue;
        }

        let world = node.meta().transform.then(parent);
        validate_transform(world)?;
        for mask in node.erasures() {
            add_segments(
                complexity,
                u64::try_from(mask.segments.len()).unwrap_or(u64::MAX),
            )?;
        }
        match node.kind() {
            NodeKind::SecureRedaction(redaction) => {
                add_rect_work(redaction.region.bounds, world, width, height, complexity)?;
            }
            NodeKind::Rectangle(shape) | NodeKind::Ellipse(shape) => {
                let rectangle = matches!(node.kind(), NodeKind::Rectangle(_));
                if rectangle && let Some(bounds) = shape.rounded_border_bounds(world)? {
                    add_rect_work(bounds, Transform2D::IDENTITY, width, height, complexity)?;
                    continue;
                }
                let square_corners = rectangle && shape.style.corner_radius == 0.0;
                let padding = shape.style.stroke.as_ref().map_or(0.0, |style| {
                    // The miter limit is four times the half-width. Square dash caps may
                    // project a diagonal beyond the half-width, even on a rounded contour.
                    style.width
                        * if square_corners || style.join == runeshot_editor::LineJoin::Miter {
                            2.0
                        } else {
                            1.0
                        }
                });
                let points = transformed_rect(shape.bounds, world)?;
                if let Some(bounds) =
                    padded_raster_bounds_for_points(&points, padding, width, height)
                {
                    add_raster_work(complexity, bounds.area())?;
                }
            }
            NodeKind::Line(line) => {
                add_line_work(line, world, width, height, complexity)?;
            }
            NodeKind::Arrow(arrow) => {
                let arrow = arrow.map_endpoints(world)?;
                add_line_work(
                    &arrow.line,
                    Transform2D::IDENTITY,
                    width,
                    height,
                    complexity,
                )?;
                let length = (arrow.line.end.x() - arrow.line.start.x())
                    .hypot(arrow.line.end.y() - arrow.line.start.y());
                let stroke_width = arrow.line.style.width;
                let size = arrow
                    .head_size
                    .max(runeshot_editor::ArrowNode::minimum_head_size(stroke_width))
                    .min(length * 0.5)
                    + stroke_width;
                for point in [arrow.line.start, arrow.line.end] {
                    add_rect_work(
                        DocumentRect::from_xywh(
                            point.x() - size,
                            point.y() - size,
                            2.0 * size,
                            2.0 * size,
                        )?,
                        Transform2D::IDENTITY,
                        width,
                        height,
                        complexity,
                    )?;
                }
            }
            NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
                let slice = region_paint.strokes.get(&node.id()).unwrap_or(stroke);
                // Keep the original scene's segment limit even when the tile only paints a slice.
                add_segments(
                    complexity,
                    (stroke.samples.len().saturating_sub(1).max(1)
                        - slice.samples.len().saturating_sub(1).max(1)) as u64,
                )?;
                estimate_stroke(slice, world, width, height, complexity)?;
            }
            NodeKind::StepBadge(step) => {
                let rect = DocumentRect::from_xywh(
                    step.center.x() - step.radius,
                    step.center.y() - step.radius,
                    step.radius * 2.0,
                    step.radius * 2.0,
                )?;
                add_rect_work(rect, world, width, height, complexity)?;
            }
            NodeKind::Group(group) => {
                estimate_nodes(
                    group.children(),
                    world,
                    width,
                    height,
                    complexity,
                    region_paint,
                    hidden,
                )?;
            }
            NodeKind::Blur(effect) => {
                add_rect_work(effect.region.bounds, world, width, height, complexity)?;
            }
            NodeKind::Pixelate(effect) => {
                add_rect_work(effect.region.bounds, world, width, height, complexity)?;
            }
            NodeKind::Text(text) => add_rect_work(text.bounds, world, width, height, complexity)?,
        }
    }
    Ok(())
}

fn estimate_stroke(
    stroke: &runeshot_editor::StrokeNode,
    world: Transform2D,
    width: u32,
    height: u32,
    complexity: &mut RenderComplexity,
) -> Result<(), FlattenError> {
    let segment_count =
        u64::try_from(stroke.samples.len().saturating_sub(1).max(1)).map_err(|_| {
            FlattenError::ComplexityLimitExceeded {
                resource: "segments",
                actual: u64::MAX,
                limit: MAX_RENDER_SEGMENTS,
            }
        })?;
    add_segments(complexity, segment_count)?;
    let Some(mask_bounds) = vector::stroke_bounds(stroke, world, width, height)? else {
        return Ok(());
    };
    if !vector::uses_ink_tiles(&stroke.style, world) {
        add_raster_work(complexity, mask_bounds.area())?;
    }
    let transformed_width = transformed_width(stroke.style.width, world)?;
    match stroke.samples.as_slice() {
        [] => {}
        [sample] => add_segment_work(
            apply_transform(world, sample.position())?,
            apply_transform(world, sample.position())?,
            transformed_width,
            width,
            height,
            complexity,
        )?,
        samples => {
            for pair in samples.windows(2) {
                add_segment_work(
                    apply_transform(world, pair[0].position())?,
                    apply_transform(world, pair[1].position())?,
                    transformed_width,
                    width,
                    height,
                    complexity,
                )?;
            }
        }
    }
    Ok(())
}

fn add_rect_work(
    rect: DocumentRect,
    transform: Transform2D,
    width: u32,
    height: u32,
    complexity: &mut RenderComplexity,
) -> Result<(), FlattenError> {
    let points = transformed_rect(rect, transform)?;
    if let Some(bounds) = raster_bounds_for_points(&points, width, height) {
        add_raster_work(complexity, bounds.area())?;
    }
    Ok(())
}

fn add_line_work(
    line: &LineNode,
    transform: Transform2D,
    width: u32,
    height: u32,
    complexity: &mut RenderComplexity,
) -> Result<(), FlattenError> {
    add_segments(complexity, 1)?;
    add_segment_work(
        apply_transform(transform, line.start)?,
        apply_transform(transform, line.end)?,
        line.style.width
            * if line.style.cap == runeshot_editor::LineCap::Square {
                std::f64::consts::SQRT_2
            } else {
                1.0
            },
        width,
        height,
        complexity,
    )
}

fn add_segment_work(
    start: DocumentPoint,
    end: DocumentPoint,
    stroke_width: f64,
    width: u32,
    height: u32,
    complexity: &mut RenderComplexity,
) -> Result<(), FlattenError> {
    if let Some(bounds) = raster_bounds_for_segment(start, end, stroke_width, width, height) {
        add_raster_work(complexity, bounds.area())?;
    }
    Ok(())
}

fn add_segments(complexity: &mut RenderComplexity, count: u64) -> Result<(), FlattenError> {
    complexity.segments =
        complexity
            .segments
            .checked_add(count)
            .ok_or(FlattenError::ComplexityLimitExceeded {
                resource: "segments",
                actual: u64::MAX,
                limit: MAX_RENDER_SEGMENTS,
            })?;
    enforce_limit("segments", complexity.segments, MAX_RENDER_SEGMENTS)
}

fn add_raster_work(complexity: &mut RenderComplexity, count: u64) -> Result<(), FlattenError> {
    complexity.raster_candidate_pixels = complexity
        .raster_candidate_pixels
        .checked_add(count)
        .ok_or(FlattenError::ComplexityLimitExceeded {
            resource: "raster candidate pixels",
            actual: u64::MAX,
            limit: MAX_RASTER_CANDIDATE_PIXELS,
        })?;
    enforce_limit(
        "raster candidate pixels",
        complexity.raster_candidate_pixels,
        MAX_RASTER_CANDIDATE_PIXELS,
    )
}

fn enforce_limit(resource: &'static str, actual: u64, limit: u64) -> Result<(), FlattenError> {
    if actual > limit {
        Err(FlattenError::ComplexityLimitExceeded {
            resource,
            actual,
            limit,
        })
    } else {
        Ok(())
    }
}

fn validate_transform(transform: Transform2D) -> Result<(), FlattenError> {
    let values = [
        transform.m11,
        transform.m12,
        transform.m21,
        transform.m22,
        transform.dx,
        transform.dy,
    ];
    let determinant = transform.m11 * transform.m22 - transform.m21 * transform.m12;
    if values.into_iter().all(f64::is_finite)
        && determinant.is_finite()
        && determinant.abs() > 1.0e-12
    {
        Ok(())
    } else {
        Err(FlattenError::InvalidTransform)
    }
}

// Exact identity axes select specialized rasterizers. Nearly-identity scaling still needs the
// general transform path or a long stroke can drift by visible pixels.
#[allow(clippy::float_cmp)]
fn translation_only(world: Transform2D) -> bool {
    world.m11 == 1.0 && world.m22 == 1.0 && world.m12 == 0.0 && world.m21 == 0.0
}

fn apply_transform(
    transform: Transform2D,
    point: DocumentPoint,
) -> Result<DocumentPoint, FlattenError> {
    let x = transform.m11 * point.x() + transform.m21 * point.y() + transform.dx;
    let y = transform.m12 * point.x() + transform.m22 * point.y() + transform.dy;
    if !x.is_finite() || !y.is_finite() {
        return Err(FlattenError::InvalidTransform);
    }
    DocumentPoint::new(x, y).map_err(|_| FlattenError::InvalidTransform)
}

fn transformed_rect(
    rect: DocumentRect,
    transform: Transform2D,
) -> Result<[DocumentPoint; 4], FlattenError> {
    Ok([
        apply_transform(transform, DocumentPoint::new(rect.left(), rect.top())?)?,
        apply_transform(transform, DocumentPoint::new(rect.right(), rect.top())?)?,
        apply_transform(transform, DocumentPoint::new(rect.right(), rect.bottom())?)?,
        apply_transform(transform, DocumentPoint::new(rect.left(), rect.bottom())?)?,
    ])
}

fn raster_bounds_for_points(
    points: &[DocumentPoint],
    width: u32,
    height: u32,
) -> Option<RasterBounds> {
    padded_raster_bounds_for_points(points, 0.0, width, height)
}

fn padded_raster_bounds_for_points(
    points: &[DocumentPoint],
    padding: f64,
    width: u32,
    height: u32,
) -> Option<RasterBounds> {
    let left = points
        .iter()
        .map(|point| point.x())
        .fold(f64::INFINITY, f64::min);
    let top = points
        .iter()
        .map(|point| point.y())
        .fold(f64::INFINITY, f64::min);
    let right = points
        .iter()
        .map(|point| point.x())
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = points
        .iter()
        .map(|point| point.y())
        .fold(f64::NEG_INFINITY, f64::max);
    raster_bounds(
        left - padding,
        top - padding,
        right + padding,
        bottom + padding,
        width,
        height,
    )
}

fn raster_bounds_for_segment(
    start: DocumentPoint,
    end: DocumentPoint,
    stroke_width: f64,
    width: u32,
    height: u32,
) -> Option<RasterBounds> {
    let radius = stroke_width / 2.0;
    raster_bounds(
        start.x().min(end.x()) - radius,
        start.y().min(end.y()) - radius,
        start.x().max(end.x()) + radius,
        start.y().max(end.y()) + radius,
        width,
        height,
    )
}

fn raster_bounds(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    width: u32,
    height: u32,
) -> Option<RasterBounds> {
    let left = floor_clip(left, width);
    let top = floor_clip(top, height);
    let right = ceil_clip(right, width);
    let bottom = ceil_clip(bottom, height);
    (left < right && top < bottom).then_some(RasterBounds {
        left,
        top,
        right,
        bottom,
    })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn floor_clip(value: f64, limit: u32) -> u32 {
    if value <= 0.0 {
        0
    } else if value >= f64::from(limit) {
        limit
    } else {
        value.floor() as u32
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn ceil_clip(value: f64, limit: u32) -> u32 {
    if value <= 0.0 {
        0
    } else if value >= f64::from(limit) {
        limit
    } else {
        value.ceil() as u32
    }
}

fn convex_polygon_intersects_pixel(polygon: &[DocumentPoint; 4], x: u32, y: u32) -> bool {
    let pixel = [
        (f64::from(x), f64::from(y)),
        (f64::from(x + 1), f64::from(y)),
        (f64::from(x + 1), f64::from(y + 1)),
        (f64::from(x), f64::from(y + 1)),
    ];
    let axes = polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .take(4)
        .map(|(start, end)| (-(end.y() - start.y()), end.x() - start.x()))
        .chain([(1.0, 0.0), (0.0, 1.0)]);

    axes.into_iter().all(|(axis_x, axis_y)| {
        let (polygon_min, polygon_max) = polygon.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(minimum, maximum), point| {
                let projection = point.x() * axis_x + point.y() * axis_y;
                (minimum.min(projection), maximum.max(projection))
            },
        );
        let (pixel_min, pixel_max) = pixel.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(minimum, maximum), (point_x, point_y)| {
                let projection = point_x * axis_x + point_y * axis_y;
                (minimum.min(projection), maximum.max(projection))
            },
        );
        polygon_max >= pixel_min - CONSERVATIVE_INTERSECTION_EPSILON
            && pixel_max >= polygon_min - CONSERVATIVE_INTERSECTION_EPSILON
    })
}

fn rgba8(color: Rgba, opacity: f64) -> Rgba8 {
    Rgba8 {
        red: byte(f64::from(color.red())),
        green: byte(f64::from(color.green())),
        blue: byte(f64::from(color.blue())),
        alpha: byte(f64::from(color.alpha()) * opacity),
    }
}

fn opaque_rgb8(color: Rgba) -> Rgba8 {
    Rgba8 {
        red: byte(f64::from(color.red())),
        green: byte(f64::from(color.green())),
        blue: byte(f64::from(color.blue())),
        alpha: u8::MAX,
    }
}

fn pixel_rect(rect: DocumentRect) -> Result<PixelRect, FlattenError> {
    Ok(PixelRect::new(
        exact_coordinate(rect.left())?,
        exact_coordinate(rect.top())?,
        exact_dimension(rect.size().width())?,
        exact_dimension(rect.size().height())?,
    )?)
}

fn exact_dimension(value: f64) -> Result<u32, FlattenError> {
    exact_nonnegative_integer(value).and_then(|value| {
        if value == 0 {
            Err(FlattenError::NonIntegralGeometry)
        } else {
            Ok(value)
        }
    })
}

fn exact_coordinate(value: f64) -> Result<u32, FlattenError> {
    exact_nonnegative_integer(value)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn exact_nonnegative_integer(value: f64) -> Result<u32, FlattenError> {
    let rounded = value.round();
    if value.is_finite()
        && (value - rounded).abs() <= 1.0e-9
        && rounded >= 0.0
        && rounded <= f64::from(u32::MAX)
    {
        Ok(rounded as u32)
    } else {
        Err(FlattenError::NonIntegralGeometry)
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn byte(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn notice(node: &Node, feature: &'static str) -> RenderNotice {
    RenderNotice {
        node_id: node.id(),
        feature,
    }
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum FlattenError {
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Geometry(#[from] runeshot_domain::GeometryError),
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error(
        "source pixels are {actual_width}x{actual_height}; document canvas requires {expected_width}x{expected_height}"
    )]
    BackgroundSizeMismatch {
        actual_width: u32,
        actual_height: u32,
        expected_width: u32,
        expected_height: u32,
    },
    #[error("CPU reference export requires integral, non-negative pixel geometry")]
    NonIntegralGeometry,
    #[error("node transform is not invertible")]
    InvalidTransform,
    #[error("could not render the selected font or glyph")]
    FontRendering,
    #[error("render complexity limit exceeded for {resource}: {actual} > {limit}")]
    ComplexityLimitExceeded {
        resource: &'static str,
        actual: u64,
        limit: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use runeshot_domain::DocumentSize;
    use runeshot_editor::{Background, ColorProfile, Editor, HistoryLimits, HistoryMerge};

    #[derive(Default)]
    struct AllocationCounter {
        working_surface_allocations: usize,
        working_pixels_copied: u64,
        crop_surface_allocations: usize,
        crop_pixels_copied: u64,
    }

    impl FlattenInstrumentation for AllocationCounter {
        fn working_surface_created(&mut self, pixels_copied: u64) {
            self.working_surface_allocations += 1;
            self.working_pixels_copied += pixels_copied;
        }

        fn crop_surface_created(&mut self, pixels_copied: u64) {
            self.crop_surface_allocations += 1;
            self.crop_pixels_copied += pixels_copied;
        }
    }

    fn fixture() -> (Editor, PixelSurface) {
        let size = DocumentSize::new(3.0, 2.0).unwrap();
        let document = Document::new(
            Background::new("allocation-fixture", size, ColorProfile::Srgb).unwrap(),
            size,
        )
        .unwrap();
        let editor = Editor::new(document, HistoryLimits::default()).unwrap();
        let mut source = PixelSurface::new(3, 2, PixelFormat::Bgra8, Rgba8::TRANSPARENT).unwrap();
        for y in 0..2 {
            for x in 0..3 {
                source
                    .set_pixel(
                        x,
                        y,
                        Rgba8 {
                            red: u8::try_from(10 + x * 20).unwrap(),
                            green: u8::try_from(30 + y * 40).unwrap(),
                            blue: u8::try_from(100 + x + y * 3).unwrap(),
                            alpha: 255,
                        },
                    )
                    .unwrap();
            }
        }
        (editor, source)
    }

    #[test]
    fn full_canvas_flatten_reuses_the_required_working_surface() {
        let (editor, source) = fixture();
        let mut allocations = AllocationCounter::default();
        let output =
            flatten_document_instrumented(&source, editor.document(), &mut allocations).unwrap();

        assert_eq!((output.surface.width(), output.surface.height()), (3, 2));
        for y in 0..2 {
            for x in 0..3 {
                assert_eq!(output.surface.pixel(x, y), source.pixel(x, y));
            }
        }
        assert_eq!(output.notices, Vec::<RenderNotice>::new());
        assert_eq!(allocations.working_surface_allocations, 1);
        assert_eq!(allocations.working_pixels_copied, 6);
        assert_eq!(allocations.crop_surface_allocations, 0);
        assert_eq!(allocations.crop_pixels_copied, 0);
    }

    #[test]
    fn real_crop_allocates_once_and_copies_exact_pixels() {
        let (mut editor, source) = fixture();
        editor
            .set_crop(
                DocumentRect::from_xywh(1.0, 0.0, 2.0, 2.0).unwrap(),
                HistoryMerge::Never,
            )
            .unwrap();
        let mut allocations = AllocationCounter::default();
        let output =
            flatten_document_instrumented(&source, editor.document(), &mut allocations).unwrap();

        assert_eq!((output.surface.width(), output.surface.height()), (2, 2));
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(output.surface.pixel(x, y), source.pixel(x + 1, y));
            }
        }
        assert_eq!(output.notices, Vec::<RenderNotice>::new());
        assert_eq!(allocations.working_surface_allocations, 1);
        assert_eq!(allocations.working_pixels_copied, 6);
        assert_eq!(allocations.crop_surface_allocations, 1);
        assert_eq!(allocations.crop_pixels_copied, 4);
    }
}
