use super::{
    FlattenError, PixelFormat, PixelSurface, RegionPaint, Rgba8, fill_secure_rect,
    render_region_nodes, vector,
};
use runeshot_domain::DocumentRect;
use runeshot_editor::{Document, DocumentError, Node, NodeId, NodeKind, Transform2D};
use std::collections::BTreeSet;

/// Paint a single object's footprint, including its stroke, text, transforms and existing
/// brush cuts. Bounds refer to the source document before crop rotation. Effects use their
/// editable region, independent of the colors of the capture beneath them.
pub fn target_footprint(
    document: &Document,
    id: NodeId,
    pixels_per_document_pixel: f64,
) -> Result<Option<(DocumentRect, PixelSurface)>, FlattenError> {
    target_footprint_in(document, id, pixels_per_document_pixel, document.crop())
}

pub fn target_footprint_in(
    document: &Document,
    id: NodeId,
    pixels_per_document_pixel: f64,
    bounds: DocumentRect,
) -> Result<Option<(DocumentRect, PixelSurface)>, FlattenError> {
    let node = document.node(id).ok_or(DocumentError::NodeNotFound(id))?;
    let world = document
        .world_transform(id)
        .ok_or(FlattenError::InvalidTransform)?;
    let clip = match node.kind() {
        NodeKind::Blur(_) | NodeKind::Pixelate(_) | NodeKind::SecureRedaction(_) => document.crop(),
        _ => bounds,
    };
    let bounds = if let Some(paths) = vector::annotation_paths_at(node, world)? {
        let Some(bounds) = paths.bounds(Transform2D::IDENTITY)? else {
            return Ok(None);
        };
        bounds
    } else {
        world.map_rect(painted_local_bounds(node)?)
    };
    let Some(bounds) = bounds.intersection(clip) else {
        return Ok(None);
    };
    // Keep the hover bitmap bounded even on a zoomed, multi-monitor capture.
    let scale = pixels_per_document_pixel
        .max(0.01)
        .min(448.0 / bounds.size().width().max(bounds.size().height()).max(1.0));
    let padding = 2.0 / scale;
    let Some(area) = DocumentRect::from_edges(
        bounds.left() - padding,
        bounds.top() - padding,
        bounds.right() + padding,
        bounds.bottom() + padding,
    )?
    .intersection(clip) else {
        return Ok(None);
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (
        (area.size().width() * scale).ceil().max(1.0) as u32,
        (area.size().height() * scale).ceil().max(1.0) as u32,
    );
    let (sx, sy) = (
        f64::from(w) / area.size().width(),
        f64::from(h) / area.size().height(),
    );
    let raster = Transform2D::new(sx, 0., 0., sy, -area.left() * sx, -area.top() * sy)?;
    let mut image = PixelSurface::new(w, h, PixelFormat::Rgba8, Rgba8::TRANSPARENT)?;
    match node.kind() {
        NodeKind::Blur(_) | NodeKind::Pixelate(_) => fill_secure_rect(
            &mut image,
            node.local_bounds()?,
            world.then(raster),
            Rgba8 {
                red: 255,
                green: 255,
                blue: 255,
                alpha: 255,
            },
        )?,
        _ => {
            let parent = node
                .meta()
                .transform
                .inverse()
                .ok_or(FlattenError::InvalidTransform)?
                .then(world);
            // A hover bitmap has a fixed device resolution. Discard runs of raw
            // samples that land within a quarter of one preview pixel, retaining
            // both endpoints. This avoids tessellating tens of thousands of
            // subpixel segments along a repeatedly traced freehand path.
            let mut simplified;
            let node = if matches!(node.kind(), NodeKind::Stroke(s) | NodeKind::Highlight(s)
                if s.samples.len()>2048 && s.style.pattern==runeshot_editor::StrokePattern::Solid)
            {
                simplified = node.clone();
                if let NodeKind::Stroke(s) | NodeKind::Highlight(s) = simplified.kind_mut() {
                    let view = world.then(raster);
                    let mut anchor = None;
                    let mut left = s.samples.len();
                    s.samples.retain(|sample| {
                        left -= 1;
                        let p = view.apply(sample.position());
                        if left == 0
                            || anchor.is_none_or(|a: runeshot_domain::DocumentPoint| {
                                (p.x() - a.x()).abs().max((p.y() - a.y()).abs()) >= 0.25
                            })
                        {
                            anchor = Some(p);
                            true
                        } else {
                            false
                        }
                    });
                }
                &simplified
            } else {
                node
            };
            render_region_nodes(
                &mut image,
                std::slice::from_ref(node),
                parent,
                &mut Vec::new(),
                &BTreeSet::new(),
                None,
                &RegionPaint {
                    document_to_surface: raster,
                    ..RegionPaint::default()
                },
            )?;
        }
    }
    Ok(Some((area, image)))
}

fn painted_local_bounds(node: &Node) -> Result<DocumentRect, FlattenError> {
    let local = node.local_bounds()?;
    let extra = match node.kind() {
        // Freehand bounds already include half the stroke width; a miter can extend further.
        NodeKind::Stroke(s) | NodeKind::Highlight(s)
            if s.style.join == runeshot_editor::LineJoin::Miter =>
        {
            1.5 * s.style.width
        }
        _ => return Ok(local),
    };
    Ok(DocumentRect::from_edges(
        local.left() - extra,
        local.top() - extra,
        local.right() + extra,
        local.bottom() + extra,
    )?)
}
