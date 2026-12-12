//! Coverage is accumulated for the entire object before applying its opacity.
//! This keeps translucent joints and retraced strokes the same color as straight segments.

use runeshot_domain::{DocumentPoint, DocumentRect};
use runeshot_editor::{
    ArrowMarker, ArrowNode, BlendMode, LineCap, LineJoin, Node, NodeKind, NodeMeta, Rgba,
    ShapeNode, StrokeNode, StrokeStyle, Transform2D,
};
use tiny_skia::{FillRule, Mask, Path, PathBuilder, Stroke, Transform};

use super::{FlattenError, PixelFormat, PixelSurface, Rgba8, raster_bounds, rgba8};

/// Document-space paths and combined node opacity for an annotation.
#[derive(Debug)]
pub struct AnnotationPaths {
    pub stroke: Option<AnnotationStroke>,
    pub layers: Vec<(Path, Rgba)>,
    pub opacity: f32,
}

#[derive(Debug)]
pub struct AnnotationStroke {
    pub start: DocumentPoint,
    pub end: DocumentPoint,
    pub style: StrokeStyle,
    outline: Path,
}

impl AnnotationStroke {
    fn new(
        start: DocumentPoint,
        end: DocumentPoint,
        style: StrokeStyle,
    ) -> Result<Self, FlattenError> {
        let outline = outlined(&segment(start, end)?, &style, Transform2D::IDENTITY)?;
        Ok(Self {
            start,
            end,
            style,
            outline,
        })
    }
}

impl AnnotationPaths {
    pub fn bounds(&self, world: Transform2D) -> Result<Option<DocumentRect>, FlattenError> {
        let mut bounds: Option<DocumentRect> = None;
        let paths = self
            .stroke
            .iter()
            .map(|stroke| (&stroke.outline, stroke.style.color))
            .chain(self.layers.iter().map(|(path, color)| (path, *color)));
        for (path, color) in paths {
            if self.opacity == 0.0 || color.alpha() == 0.0 {
                continue;
            }
            if let Some(painted) = super::canvas::path_bounds(path, world)? {
                bounds = Some(match bounds {
                    Some(current) => DocumentRect::from_edges(
                        current.left().min(painted.left()),
                        current.top().min(painted.top()),
                        current.right().max(painted.right()),
                        current.bottom().max(painted.bottom()),
                    )?,
                    None => painted,
                });
            }
        }
        Ok(bounds)
    }
}

/// Exposes the finalized annotation's fills and outlines with its transform applied.
pub fn annotation_paths(node: &Node) -> Result<Option<AnnotationPaths>, FlattenError> {
    annotation_paths_at(node, node.meta().transform)
}

pub(super) fn annotation_paths_at(
    node: &Node,
    world: Transform2D,
) -> Result<Option<AnnotationPaths>, FlattenError> {
    let mut opacity = node.meta().opacity.get();
    let mut stroke = None;
    let layers = match node.kind() {
        NodeKind::Line(line) if line.start != line.end => {
            let start = super::apply_transform(world, line.start)?;
            let end = super::apply_transform(world, line.end)?;
            stroke = Some(AnnotationStroke::new(start, end, line.style.clone())?);
            Vec::new()
        }
        NodeKind::Arrow(arrow) => {
            opacity *= arrow.line.style.color.alpha();
            let (shaft, heads) = arrow_paths(&arrow.map_endpoints(world)?)?;
            stroke = shaft;
            heads
        }
        NodeKind::Rectangle(node) => shape_paths(node, false, world)?,
        NodeKind::Ellipse(node) => shape_paths(node, true, world)?,
        NodeKind::StepBadge(node) => super::lettering::badge_paths(node)?
            .into_iter()
            .map(|(path, color)| Ok((transform_path(path, world)?, color)))
            .collect::<Result<_, FlattenError>>()?,
        _ => return Ok(None),
    };
    Ok(Some(AnnotationPaths {
        stroke,
        layers,
        opacity,
    }))
}

fn transform_path(path: Path, world: Transform2D) -> Result<Path, FlattenError> {
    path.transform(matrix(world)?)
        .ok_or(FlattenError::InvalidTransform)
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn scalar(value: f64) -> Result<f32, FlattenError> {
    let value = value as f32;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(FlattenError::InvalidTransform)
    }
}

pub(super) fn matrix(world: Transform2D) -> Result<Transform, FlattenError> {
    Ok(Transform::from_row(
        scalar(world.m11)?,
        scalar(world.m12)?,
        scalar(world.m21)?,
        scalar(world.m22)?,
        scalar(world.dx)?,
        scalar(world.dy)?,
    ))
}

fn outlined(path: &Path, style: &StrokeStyle, world: Transform2D) -> Result<Path, FlattenError> {
    let scale = scalar(world.m11.hypot(world.m12).max(world.m21.hypot(world.m22)))?;
    let dashed;
    let path = if let Some((on, off)) = style.pattern.intervals(style.width) {
        let dash = tiny_skia::StrokeDash::new(vec![scalar(on)?, scalar(off)?], 0.0)
            .ok_or(FlattenError::InvalidTransform)?;
        dashed = path
            .dash(&dash, scale)
            .ok_or(FlattenError::InvalidTransform)?;
        &dashed
    } else {
        path
    };
    let style = Stroke {
        width: scalar(style.width)?,
        line_cap: match if style.pattern == runeshot_editor::StrokePattern::Dot {
            LineCap::Round
        } else {
            style.cap
        } {
            LineCap::Round => tiny_skia::LineCap::Round,
            LineCap::Square => tiny_skia::LineCap::Square,
            LineCap::Butt => tiny_skia::LineCap::Butt,
        },
        line_join: match style.join {
            LineJoin::Round => tiny_skia::LineJoin::Round,
            LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
            LineJoin::Miter => tiny_skia::LineJoin::Miter,
        },
        ..Stroke::default()
    };
    path.stroke(&style, scale)
        .ok_or(FlattenError::InvalidTransform)
}

/// Paints a complete constant-width stroke onto a preview tile or output surface.
/// Pass the complete local-to-surface transform, including the tile's origin offset.
pub fn paint_stroke(
    surface: &mut PixelSurface,
    stroke: &StrokeNode,
    world: Transform2D,
    meta: &NodeMeta,
) -> Result<(), FlattenError> {
    if stroke.samples.is_empty() {
        return Ok(());
    }
    if stroke_bounds(stroke, world, surface.width(), surface.height())?.is_none() {
        return Ok(());
    }
    if uses_ink_tiles(&stroke.style, world) {
        return super::ink_coverage::paint_round(surface, stroke, world, meta);
    }
    paint(
        surface,
        ink_outline(stroke, world)?,
        world,
        rgba8(stroke.style.color, f64::from(meta.opacity.get())),
        meta.blend_mode,
    )
}

pub(super) fn ink_bounds(
    stroke: &StrokeNode,
    world: Transform2D,
) -> Result<Option<DocumentRect>, FlattenError> {
    if stroke.samples.is_empty() || stroke.style.color.alpha() == 0.0 {
        return Ok(None);
    }
    if uses_ink_tiles(&stroke.style, world) {
        return Ok(Some(super::canvas::capsule_bounds(
            stroke.samples.iter().map(|sample| sample.position()),
            stroke.style.width / 2.0,
            world,
        )?));
    }
    super::canvas::path_bounds(&ink_outline(stroke, world)?, world)
}

fn ink_outline(stroke: &StrokeNode, world: Transform2D) -> Result<Path, FlattenError> {
    let center = stroke
        .samples
        .first()
        .ok_or(FlattenError::InvalidTransform)?
        .position();
    let mut builder = PathBuilder::new();
    let mut last = center;
    let mut moved = false;
    builder.move_to(scalar(center.x())?, scalar(center.y())?);
    for sample in stroke.samples.iter().skip(1) {
        let point = sample.position();
        if point != last {
            builder.line_to(scalar(point.x())?, scalar(point.y())?);
            moved = true;
            last = point;
        }
    }
    let outline = if moved {
        outlined(
            &builder.finish().ok_or(FlattenError::InvalidTransform)?,
            &stroke.style,
            world,
        )?
    } else {
        PathBuilder::from_circle(
            scalar(center.x())?,
            scalar(center.y())?,
            scalar(stroke.style.width / 2.0)?,
        )
        .ok_or(FlattenError::InvalidTransform)?
    };
    Ok(outline)
}

pub(super) fn uses_ink_tiles(style: &StrokeStyle, world: Transform2D) -> bool {
    style.pattern == runeshot_editor::StrokePattern::Solid
        && style.cap == LineCap::Round
        && style.join == LineJoin::Round
        && super::translation_only(world)
}

pub(super) fn stroke_bounds(
    stroke: &StrokeNode,
    world: Transform2D,
    width: u32,
    height: u32,
) -> Result<Option<super::RasterBounds>, FlattenError> {
    let Some(first) = stroke.samples.first() else {
        return Ok(None);
    };
    let start = first.position();
    let (mut left, mut right, mut top, mut bottom) = (start.x(), start.x(), start.y(), start.y());
    for sample in &stroke.samples[1..] {
        let p = sample.position();
        left = left.min(p.x());
        right = right.max(p.x());
        top = top.min(p.y());
        bottom = bottom.max(p.y());
    }
    // Miter joins can extend past the nominal half-width at sharp corners.
    let radius = stroke.style.width
        * if stroke.style.join == LineJoin::Miter {
            2.0
        } else {
            0.5
        };
    let rect =
        DocumentRect::from_edges(left - radius, top - radius, right + radius, bottom + radius)?;
    Ok(super::raster_bounds_for_points(
        &super::transformed_rect(rect, world)?,
        width,
        height,
    ))
}

fn paint(
    surface: &mut PixelSurface,
    path: Path,
    world: Transform2D,
    color: Rgba8,
    blend: BlendMode,
) -> Result<(), FlattenError> {
    paint_clipped(surface, path, world, color, blend, None)
}

pub(super) fn paint_clipped(
    surface: &mut PixelSurface,
    path: Path,
    world: Transform2D,
    color: Rgba8,
    blend: BlendMode,
    clip: Option<DocumentRect>,
) -> Result<(), FlattenError> {
    let path = path
        .transform(matrix(world)?)
        .ok_or(FlattenError::InvalidTransform)?;
    let mut rect = path.bounds();
    let clip = clip
        .map(|rect| {
            contour(rect, 0.0, false)?
                .transform(matrix(world)?)
                .ok_or(FlattenError::InvalidTransform)
        })
        .transpose()?;
    if let Some(clip) = &clip {
        let Some(intersection) = rect.intersect(&clip.bounds()) else {
            return Ok(());
        };
        rect = intersection;
    }
    let Some(bounds) = raster_bounds(
        f64::from(rect.left()),
        f64::from(rect.top()),
        f64::from(rect.right()),
        f64::from(rect.bottom()),
        surface.width(),
        surface.height(),
    ) else {
        return Ok(());
    };
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    let mut mask = Mask::new(width, height).ok_or(FlattenError::InvalidTransform)?;
    let offset = Transform::from_translate(
        -scalar(f64::from(bounds.left))?,
        -scalar(f64::from(bounds.top))?,
    );
    mask.fill_path(&path, FillRule::Winding, true, offset);
    if let Some(clip) = clip {
        mask.intersect_path(&clip, FillRule::Winding, true, offset);
    }
    for (y, row) in (bounds.top..bounds.bottom).zip(mask.data().chunks_exact(width as usize)) {
        for (x, &coverage) in (bounds.left..bounds.right).zip(row) {
            if coverage == 0 {
                continue;
            }
            let mut source = color;
            source.alpha = product(source.alpha, coverage);
            composite(surface, x, y, source, blend)?;
        }
    }
    Ok(())
}

pub(super) fn composite(
    surface: &mut PixelSurface,
    x: u32,
    y: u32,
    mut source: Rgba8,
    blend: BlendMode,
) -> Result<(), FlattenError> {
    if blend != BlendMode::Normal {
        let dest = surface.pixel(x, y)?;
        source.red = mix_channel(source.red, dest.red, dest.alpha, blend);
        source.green = mix_channel(source.green, dest.green, dest.alpha, blend);
        source.blue = mix_channel(source.blue, dest.blue, dest.alpha, blend);
    }
    surface.blend_pixel(x, y, source)?;
    Ok(())
}

// Render overlapping fill, outline and heads into one local layer before applying node opacity.
pub(super) fn paint_layers(
    surface: &mut PixelSurface,
    paths: Vec<(Path, Rgba)>,
    world: Transform2D,
    meta: &NodeMeta,
) -> Result<(), FlattenError> {
    let opacity = f64::from(meta.opacity.get());
    if paths.len() == 1 {
        let (path, color) = paths.into_iter().next().expect("one path");
        return paint(surface, path, world, rgba8(color, opacity), meta.blend_mode);
    }
    let (mut left, mut top, mut right, mut bottom) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for (path, _) in &paths {
        let bounds = path
            .bounds()
            .transform(matrix(world)?)
            .ok_or(FlattenError::InvalidTransform)?;
        left = left.min(f64::from(bounds.left()));
        top = top.min(f64::from(bounds.top()));
        right = right.max(f64::from(bounds.right()));
        bottom = bottom.max(f64::from(bounds.bottom()));
    }
    let Some(bounds) = raster_bounds(left, top, right, bottom, surface.width(), surface.height())
    else {
        return Ok(());
    };
    let mut layer = PixelSurface::new(
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        PixelFormat::Rgba8,
        Rgba8::TRANSPARENT,
    )?;
    let local = world.then(Transform2D::translation(
        -f64::from(bounds.left),
        -f64::from(bounds.top),
    )?);
    for (path, color) in paths {
        paint(
            &mut layer,
            path,
            local,
            rgba8(color, 1.0),
            BlendMode::Normal,
        )?;
    }
    for y in 0..layer.height() {
        for x in 0..layer.width() {
            let mut pixel = layer.pixel(x, y)?;
            if pixel.alpha != 0 {
                pixel.alpha = product(pixel.alpha, super::byte(opacity));
                composite(
                    surface,
                    x + bounds.left,
                    y + bounds.top,
                    pixel,
                    meta.blend_mode,
                )?;
            }
        }
    }
    Ok(())
}

fn contour(rect: DocumentRect, radius: f64, ellipse: bool) -> Result<Path, FlattenError> {
    let left = scalar(rect.left())?;
    let top = scalar(rect.top())?;
    let right = scalar(rect.right())?;
    let bottom = scalar(rect.bottom())?;
    let rect = tiny_skia::Rect::from_ltrb(left, top, right, bottom)
        .ok_or(FlattenError::InvalidTransform)?;
    let mut builder = PathBuilder::new();
    if ellipse {
        builder.push_oval(rect);
    } else if radius == 0.0 {
        builder.push_rect(rect);
    } else {
        let r = scalar(radius)?
            .min(rect.width() * 0.5)
            .min(rect.height() * 0.5);
        let k = r * 0.552_284_8;
        builder.move_to(left + r, top);
        builder.line_to(right - r, top);
        builder.cubic_to(right - r + k, top, right, top + r - k, right, top + r);
        builder.line_to(right, bottom - r);
        builder.cubic_to(
            right,
            bottom - r + k,
            right - r + k,
            bottom,
            right - r,
            bottom,
        );
        builder.line_to(left + r, bottom);
        builder.cubic_to(left + r - k, bottom, left, bottom - r + k, left, bottom - r);
        builder.line_to(left, top + r);
        builder.cubic_to(left, top + r - k, left + r - k, top, left + r, top);
        builder.close();
    }
    builder.finish().ok_or(FlattenError::InvalidTransform)
}

fn shape_paths(
    shape: &ShapeNode,
    ellipse: bool,
    world: Transform2D,
) -> Result<Vec<(Path, Rgba)>, FlattenError> {
    if !ellipse && let Some(border) = shape.rounded_border(world)? {
        let mut paths = Vec::with_capacity(2);
        if let Some(color) = shape.style.fill {
            let mut fill = PathBuilder::new();
            push_polygon(&mut fill, &border.fill)?;
            paths.extend(fill.finish().map(|path| (path, color)));
        }
        let stroke = shape
            .style
            .stroke
            .as_ref()
            .expect("rounded border has a stroke");
        let mut outline = PathBuilder::new();
        if let Some(dashes) = border.dash_outlines(stroke) {
            for dash in dashes {
                push_polygon(&mut outline, &dash)?;
            }
        } else {
            push_polygon(&mut outline, &border.outer)?;
            let mut inner = border.inner;
            inner.reverse();
            push_polygon(&mut outline, &inner)?;
        }
        paths.extend(outline.finish().map(|path| (path, stroke.color)));
        return Ok(paths);
    }
    // Resize and rotate the centerline first. A document-space outline keeps the same width
    // on every edge, including under nonuniform scales and inherited group transforms.
    let path = transform_path(
        contour(shape.bounds, shape.style.corner_radius, ellipse)?,
        world,
    )?;
    let mut paths = Vec::with_capacity(2);
    if let Some(fill) = shape.style.fill {
        paths.push((path.clone(), fill));
    }
    if let Some(style) = &shape.style.stroke {
        let mut style = style.clone();
        if !ellipse && shape.style.corner_radius == 0.0 {
            // A rounded join rounds the outside of even a square centerline.
            style.join = LineJoin::Miter;
        }
        paths.push((outlined(&path, &style, Transform2D::IDENTITY)?, style.color));
    }
    Ok(paths)
}

fn segment(start: DocumentPoint, end: DocumentPoint) -> Result<Path, FlattenError> {
    let mut path = PathBuilder::new();
    path.move_to(scalar(start.x())?, scalar(start.y())?);
    path.line_to(scalar(end.x())?, scalar(end.y())?);
    path.finish().ok_or(FlattenError::InvalidTransform)
}

pub(super) fn paint_annotation(
    surface: &mut PixelSurface,
    node: &Node,
    world: Transform2D,
    document_to_surface: Transform2D,
) -> Result<(), FlattenError> {
    let Some(paths) = annotation_paths_at(node, world)? else {
        return Ok(());
    };
    let mut meta = node.meta().clone();
    meta.opacity = runeshot_editor::Opacity::new(paths.opacity)?;
    let mut layers = paths.layers;
    if let Some(stroke) = paths.stroke {
        layers.insert(0, (stroke.outline, stroke.style.color));
    }
    paint_layers(surface, layers, document_to_surface, &meta)
}

fn arrow_paths(
    arrow: &ArrowNode,
) -> Result<(Option<AnnotationStroke>, Vec<(Path, Rgba)>), FlattenError> {
    let line = &arrow.line;
    let geometry = arrow.geometry()?;
    // Head contours and the shaft share a single color, including its alpha.
    let color = Rgba::new(
        line.style.color.red(),
        line.style.color.green(),
        line.style.color.blue(),
        1.0,
    )?;
    let shaft = geometry
        .shaft
        .map(|(start, end)| {
            let mut style = line.style.clone();
            style.color = color;
            AnnotationStroke::new(start, end, style)
        })
        .transpose()?;
    let mut paths = Vec::with_capacity(2);
    for head in geometry.markers.into_iter().flatten() {
        let mut head_path = PathBuilder::new();
        match head {
            ArrowMarker::Circle { center, radius } => {
                head_path.push_circle(scalar(center.x())?, scalar(center.y())?, scalar(radius)?);
            }
            ArrowMarker::Polygon(points) => push_polygon(&mut head_path, &points)?,
            ArrowMarker::Open(wings) => {
                for wing in wings {
                    push_polygon(&mut head_path, &wing)?;
                }
            }
        }
        let path = head_path.finish().ok_or(FlattenError::InvalidTransform)?;
        paths.push((path, color));
    }
    Ok((shaft, paths))
}

fn push_polygon(path: &mut PathBuilder, points: &[DocumentPoint]) -> Result<(), FlattenError> {
    if let Some((first, rest)) = points.split_first() {
        path.move_to(scalar(first.x())?, scalar(first.y())?);
        for point in rest {
            path.line_to(scalar(point.x())?, scalar(point.y())?);
        }
        path.close();
    }
    Ok(())
}

fn product(a: u8, b: u8) -> u8 {
    u8::try_from((u16::from(a) * u16::from(b) + 127) / 255).expect("product fits a byte")
}

fn mix_channel(src: u8, dst: u8, dst_alpha: u8, mode: BlendMode) -> u8 {
    let mixed = match mode {
        BlendMode::Normal => src,
        BlendMode::Multiply => product(src, dst),
        BlendMode::Screen => 255 - product(255 - src, 255 - dst),
    };
    let value =
        u16::from(255 - dst_alpha) * u16::from(src) + u16::from(dst_alpha) * u16::from(mixed);
    u8::try_from((value + 127) / 255).expect("weighted color fits a byte")
}
