use crate::model::{bounds_for_points, union_bounds};
use crate::{ArrowHead, ArrowNode, DocumentError, LineCap, StrokePattern, Transform2D};
use runeshot_domain::{DocumentPoint, DocumentRect};

#[derive(Clone, Debug)]
pub enum ArrowMarker {
    Polygon(Vec<DocumentPoint>),
    Open([[DocumentPoint; 4]; 2]),
    Circle { center: DocumentPoint, radius: f64 },
}

#[derive(Clone, Debug)]
pub struct ArrowGeometry {
    pub shaft: Option<(DocumentPoint, DocumentPoint)>,
    pub markers: [Option<ArrowMarker>; 2],
}

impl ArrowNode {
    /// Positions the ends in document space while keeping the shaft and marker sizes in pixels.
    pub fn map_endpoints(&self, transform: Transform2D) -> Result<Self, DocumentError> {
        let mut arrow = self.clone();
        arrow.line.start = transform.apply_checked(self.line.start)?;
        arrow.line.end = transform.apply_checked(self.line.end)?;
        Ok(arrow)
    }

    pub fn minimum_head_size(stroke_width: f64) -> f64 {
        1.5 * stroke_width
    }

    fn dimensions(&self, length: f64) -> (f64, f64) {
        let depth = self
            .head_size
            .max(Self::minimum_head_size(self.line.style.width))
            .min(length / 2.0);
        let half_width = (depth / 2.0).max(self.line.style.width * 0.75);
        (depth, half_width)
    }

    pub(crate) fn local_bounds(&self) -> Result<DocumentRect, DocumentError> {
        let geometry = self.geometry()?;
        let cap = if self.line.style.pattern == StrokePattern::Dot {
            LineCap::Round
        } else {
            self.line.style.cap
        };
        let radius = self.line.style.width / 2.0;
        let shaft = geometry.shaft.and_then(|(start, end)| {
            let dx = end.x() - start.x();
            let dy = end.y() - start.y();
            let span = dx.hypot(dy);
            if span == 0.0 || cap == LineCap::Round {
                return bounds_for_points([start, end], radius);
            }
            let along = if cap == LineCap::Square { radius } else { 0.0 };
            let at = |point: DocumentPoint, extension: f64, side: f64| {
                DocumentPoint::new(
                    point.x() + (dx * extension - dy * side) / span,
                    point.y() + (dy * extension + dx * side) / span,
                )
                .ok()
            };
            bounds_for_points(
                [
                    at(start, -along, -radius)?,
                    at(start, -along, radius)?,
                    at(end, along, -radius)?,
                    at(end, along, radius)?,
                ],
                0.0,
            )
        });
        let heads = geometry
            .markers
            .into_iter()
            .flatten()
            .filter_map(|head| match head {
                ArrowMarker::Polygon(points) => bounds_for_points(points, 0.0),
                ArrowMarker::Open(wings) => bounds_for_points(wings.into_iter().flatten(), 0.0),
                ArrowMarker::Circle { center, radius } => bounds_for_points([center], radius),
            });
        union_bounds(shaft.into_iter().chain(heads))
            .or_else(|| bounds_for_points([self.line.start, self.line.end], radius))
            .ok_or(DocumentError::InvalidNodeValue("arrow bounds"))
    }

    /// Computes shaft endpoints and filled markers from the same document-space endpoints used
    /// by selection handles. A headed endpoint is the visible extremity of its marker.
    pub fn geometry(&self) -> Result<ArrowGeometry, DocumentError> {
        let line = &self.line;
        let dx = line.end.x() - line.start.x();
        let dy = line.end.y() - line.start.y();
        let length = dx.hypot(dy);
        if length == 0.0 {
            return Ok(ArrowGeometry {
                shaft: None,
                markers: [None, None],
            });
        }
        let (depth, half_width) = self.dimensions(length);
        let (ux, uy) = (dx / length, dy / length);
        let endcap = if line.style.cap == LineCap::Butt && line.style.pattern != StrokePattern::Dot
        {
            0.0
        } else {
            line.style.width / 2.0
        };

        let marker = |head, tip: DocumentPoint, direction: f64| -> Result<_, DocumentError> {
            let at = |back: f64, side: f64| {
                DocumentPoint::new(
                    tip.x() - direction * (ux * back + uy * side),
                    tip.y() - direction * (uy * back - ux * side),
                )
            };
            let (shape, join_depth) = match head {
                ArrowHead::None => return Ok((None, 0.0)),
                ArrowHead::Triangle => (
                    ArrowMarker::Polygon(vec![
                        tip,
                        at(depth, half_width)?,
                        at(depth, -half_width)?,
                    ]),
                    depth * 0.85,
                ),
                ArrowHead::Circle => (
                    ArrowMarker::Circle {
                        center: at(depth / 2.0, 0.0)?,
                        radius: depth / 2.0,
                    },
                    depth * 0.60,
                ),
                ArrowHead::Diamond => (
                    ArrowMarker::Polygon(vec![
                        tip,
                        at(depth / 2.0, half_width)?,
                        at(depth, 0.0)?,
                        at(depth / 2.0, -half_width)?,
                    ]),
                    depth * 0.65,
                ),
                ArrowHead::Open => {
                    // A filled chevron makes the point independent of stroke caps and joins.
                    let band =
                        (line.style.width * depth.hypot(half_width) / depth).min(half_width * 0.75);
                    let inner = depth * band / half_width;
                    (
                        ArrowMarker::Open([
                            [
                                tip,
                                at(depth, half_width)?,
                                at(depth, half_width - band)?,
                                at(inner, 0.0)?,
                            ],
                            [
                                tip,
                                at(inner, 0.0)?,
                                at(depth, band - half_width)?,
                                at(depth, -half_width)?,
                            ],
                        ]),
                        inner * 0.8,
                    )
                }
            };
            Ok((Some(shape), join_depth + endcap))
        };
        let (start, start_trim) = marker(self.start_head, line.start, -1.0)?;
        let (end, end_trim) = marker(self.end_head, line.end, 1.0)?;
        let shaft = if start_trim + end_trim < length {
            Some((
                DocumentPoint::new(
                    line.start.x() + ux * start_trim,
                    line.start.y() + uy * start_trim,
                )?,
                DocumentPoint::new(line.end.x() - ux * end_trim, line.end.y() - uy * end_trim)?,
            ))
        } else {
            None
        };
        Ok(ArrowGeometry {
            shaft,
            markers: [start, end],
        })
    }
}
