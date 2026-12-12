use super::{FlattenError, FlattenOutput, PixelFormat, PixelSurface, Rgba8};
use runeshot_domain::{DocumentPoint, DocumentRect};
use runeshot_editor::{Document, LineCap, Node, NodeKind, StrokePattern, Transform2D};

use crate::{BlitMode, Rgb8};

pub const DARK_CANVAS_FILL: Rgb8 = Rgb8 {
    red: 32,
    green: 32,
    blue: 32,
};
pub const LIGHT_CANVAS_FILL: Rgb8 = Rgb8 {
    red: 255,
    green: 255,
    blue: 255,
};

/// An explicit crop is an output boundary. A full-size capture can grow on all four sides.
pub fn canvas_can_expand(document: &Document) -> bool {
    let crop = document.crop();
    crop.left() == 0.0 && crop.top() == 0.0 && crop.size() == document.canvas_size()
}

pub fn canvas_bounds(document: &Document) -> Result<DocumentRect, FlattenError> {
    let mut bounds = document.crop();
    if canvas_can_expand(document) {
        super::enforce_limit(
            "nodes",
            super::count_nodes(document.nodes())?,
            super::MAX_RENDER_NODES,
        )?;
        for node in document.nodes() {
            if let Some(painted) = annotation_bounds(node, Transform2D::IDENTITY)? {
                bounds = include_canvas_bounds(bounds, painted)?;
            }
        }
        let (width, height) = dimensions(bounds)?;
        super::enforce_limit(
            "canvas pixels",
            u64::from(width) * u64::from(height),
            MAX_CANVAS_PIXELS,
        )?;
    }
    Ok(bounds)
}

const MAX_CANVAS_PIXELS: u64 = 128 * 1024 * 1024;

pub fn include_canvas_bounds(
    canvas: DocumentRect,
    painted: DocumentRect,
) -> Result<DocumentRect, FlattenError> {
    Ok(DocumentRect::from_edges(
        canvas.left().min(painted.left().floor()),
        canvas.top().min(painted.top().floor()),
        canvas.right().max(painted.right().ceil()),
        canvas.bottom().max(painted.bottom().ceil()),
    )?)
}

/// Bounds of visible annotation paint, in source coordinates. Screen effects are excluded.
pub fn annotation_bounds(
    node: &Node,
    parent: Transform2D,
) -> Result<Option<DocumentRect>, FlattenError> {
    if !node.meta().visible
        || node.meta().opacity.get() == 0.0 && !matches!(node.kind(), NodeKind::Group(_))
    {
        return Ok(None);
    }
    let world = node.meta().transform.then(parent);
    super::validate_transform(world)?;
    Ok(match node.kind() {
        NodeKind::Blur(_) | NodeKind::Pixelate(_) | NodeKind::SecureRedaction(_) => None,
        NodeKind::Group(group) => {
            let mut bounds = None;
            for child in group.children() {
                if let Some(painted) = annotation_bounds(child, world)? {
                    bounds = Some(match bounds {
                        Some(current) => include_canvas_bounds(current, painted)?,
                        None => painted,
                    });
                }
            }
            bounds
        }
        NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
            super::vector::ink_bounds(stroke, world)?
        }
        NodeKind::Text(text) => super::lettering::text_bounds(text, world)?,
        NodeKind::Line(line)
            if line.start != line.end
                && line.style.color.alpha() > 0.0
                && line.style.cap == LineCap::Round
                && line.style.pattern == StrokePattern::Solid =>
        {
            Some(capsule_bounds(
                [
                    super::apply_transform(world, line.start)?,
                    super::apply_transform(world, line.end)?,
                ],
                line.style.width / 2.0,
                Transform2D::IDENTITY,
            )?)
        }
        _ => super::vector::annotation_paths_at(node, world)?
            .as_ref()
            .map(|paths| paths.bounds(Transform2D::IDENTITY))
            .transpose()?
            .flatten(),
    })
}

pub(super) fn capsule_bounds(
    points: impl IntoIterator<Item = DocumentPoint>,
    radius: f64,
    world: Transform2D,
) -> Result<DocumentRect, FlattenError> {
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for point in points {
        let p = super::apply_transform(world, point)?;
        left = left.min(p.x());
        top = top.min(p.y());
        right = right.max(p.x());
        bottom = bottom.max(p.y());
    }
    let dx = radius * world.m11.hypot(world.m21);
    let dy = radius * world.m12.hypot(world.m22);
    Ok(DocumentRect::from_edges(
        left - dx,
        top - dy,
        right + dx,
        bottom + dy,
    )?)
}

pub(super) fn path_bounds(
    path: &tiny_skia::Path,
    world: Transform2D,
) -> Result<Option<DocumentRect>, FlattenError> {
    let path = path
        .clone()
        .transform(super::vector::matrix(world)?)
        .ok_or(FlattenError::InvalidTransform)?;
    path.compute_tight_bounds()
        .map(|bounds| {
            DocumentRect::from_edges(
                f64::from(bounds.left()),
                f64::from(bounds.top()),
                f64::from(bounds.right()),
                f64::from(bounds.bottom()),
            )
            .map_err(FlattenError::from)
        })
        .transpose()
}

fn dimensions(bounds: DocumentRect) -> Result<(u32, u32), FlattenError> {
    Ok((
        super::exact_dimension(bounds.size().width())?,
        super::exact_dimension(bounds.size().height())?,
    ))
}

/// The four disjoint bands added around the capture.
pub fn canvas_margins(
    bounds: DocumentRect,
    capture: DocumentRect,
) -> impl Iterator<Item = DocumentRect> {
    [
        (bounds.left(), bounds.top(), bounds.right(), capture.top()),
        (
            bounds.left(),
            capture.bottom(),
            bounds.right(),
            bounds.bottom(),
        ),
        (
            bounds.left(),
            capture.top(),
            capture.left(),
            capture.bottom(),
        ),
        (
            capture.right(),
            capture.top(),
            bounds.right(),
            capture.bottom(),
        ),
    ]
    .into_iter()
    .filter_map(|(l, t, r, b)| {
        (l < r && t < b)
            .then(|| DocumentRect::from_edges(l, t, r, b).expect("ordered canvas margin"))
    })
}

/// Render the original capture with its existing effects, then paint annotations on the added
/// bands. During preview the bands are transparent and the editor supplies the live theme fill.
pub fn flatten_canvas(
    background: &PixelSurface,
    document: &Document,
    fill: Option<Rgb8>,
) -> Result<FlattenOutput, FlattenError> {
    let bounds = canvas_bounds(document)?;
    let crop = document.crop();
    if bounds == crop {
        return super::flatten_document(background, document);
    }
    let FlattenOutput {
        surface: source,
        notices,
    } = super::flatten_document_oriented(
        background,
        document,
        0,
        &mut super::NoopFlattenInstrumentation,
    )?;
    let (width, height) = dimensions(bounds)?;
    let mut surface = PixelSurface::new(width, height, PixelFormat::Rgba8, Rgba8::TRANSPARENT)?;
    let mut effects = std::collections::BTreeSet::new();
    collect_effects(document.nodes(), &mut effects);
    let mut complexity = super::RenderComplexity::default();
    for margin in canvas_margins(bounds, crop) {
        let world = Transform2D::translation(-margin.left(), -margin.top())?;
        let (width, height) = dimensions(margin)?;
        complexity.segments = 0;
        super::estimate_nodes(
            document.nodes(),
            world,
            width,
            height,
            &mut complexity,
            &super::RegionPaint::default(),
            &effects,
        )?;
        let mut pixels = PixelSurface::new(width, height, PixelFormat::Rgba8, Rgba8::TRANSPARENT)?;
        super::render_nodes(
            &mut pixels,
            document.nodes(),
            world,
            &mut Vec::new(),
            &effects,
            None,
        )?;
        if let Some(fill) = fill {
            pixels = pixels.flatten_alpha(fill)?;
        }
        place(&mut surface, &pixels, bounds, margin)?;
    }
    place(&mut surface, &source, bounds, crop)?;
    Ok(FlattenOutput {
        surface: surface.into_quarter_turns(document.quarter_turns())?,
        notices,
    })
}

fn place(
    surface: &mut PixelSurface,
    pixels: &PixelSurface,
    canvas: DocumentRect,
    region: DocumentRect,
) -> Result<(), FlattenError> {
    let x = super::exact_dimension(region.left() - canvas.left() + 1.0)? - 1;
    let y = super::exact_dimension(region.top() - canvas.top() + 1.0)? - 1;
    Ok(surface.blit(pixels, i64::from(x), i64::from(y), BlitMode::Copy)?)
}

fn collect_effects(
    nodes: &[Node],
    effects: &mut std::collections::BTreeSet<runeshot_editor::NodeId>,
) {
    for node in nodes {
        match node.kind() {
            NodeKind::Group(group) => collect_effects(group.children(), effects),
            NodeKind::Blur(_) | NodeKind::Pixelate(_) | NodeKind::SecureRedaction(_) => {
                effects.insert(node.id());
            }
            _ => {}
        }
    }
}
