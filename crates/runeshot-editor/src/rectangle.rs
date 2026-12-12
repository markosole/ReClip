use std::f64::consts::FRAC_PI_2;

use runeshot_domain::{DocumentPoint, DocumentRect};

use crate::{
    CornerRadiusPlacement, DocumentError, LineCap, ShapeNode, StrokePattern, StrokeStyle,
    Transform2D,
};

/// Document-space contours shared by painting and hit testing.
#[derive(Debug)]
pub struct RoundedRectangleBorder {
    pub outer: Vec<DocumentPoint>,
    pub inner: Vec<DocumentPoint>,
    pub fill: Vec<DocumentPoint>,
    center: DocumentPoint,
}

impl ShapeNode {
    fn border_insets(&self, world: Transform2D) -> Option<[f64; 2]> {
        let half = self
            .style
            .stroke
            .as_ref()
            .filter(|stroke| stroke.color.alpha() > 0.0)?
            .width
            * 0.5;
        if self.style.corner_radius == 0.0 {
            return None;
        }
        // Offset parallel edges by half the stroke width in document space, even after
        // rotation, nonuniform scaling, or a transform inherited from a group.
        let determinant = (world.m11 * world.m22 - world.m12 * world.m21).abs();
        Some([
            half * (world.m21.hypot(world.m22) / determinant),
            half * (world.m11.hypot(world.m12) / determinant),
        ])
    }

    pub fn rounded_border_bounds(
        &self,
        world: Transform2D,
    ) -> Result<Option<DocumentRect>, DocumentError> {
        let Some(insets) = self.border_insets(world) else {
            return Ok(None);
        };
        let rect = offset(self.bounds, insets)?;
        let point = |x, y| world.apply_checked(DocumentPoint::new(x, y)?);
        Ok(crate::model::bounds_for_points(
            [
                point(rect.left(), rect.top())?,
                point(rect.right(), rect.top())?,
                point(rect.right(), rect.bottom())?,
                point(rect.left(), rect.bottom())?,
            ],
            0.0,
        ))
    }

    pub fn rounded_border(
        &self,
        world: Transform2D,
    ) -> Result<Option<RoundedRectangleBorder>, DocumentError> {
        let Some([x, y]) = self.border_insets(world) else {
            return Ok(None);
        };
        let outer = offset(self.bounds, [x, y])?;
        let inner = offset(self.bounds, [-x, -y])
            .ok()
            .filter(|rect| !rect.is_empty());
        let radius = self.style.corner_radius;
        let inside_only_radius = inner.map_or(0.0, |rect| radius.min(radius_limit(rect)));
        // Keep the hole inside the exterior when a thin border and a large outside radius
        // would otherwise let a square inner corner poke through the rounded outline.
        let gap_limit = x + y + (2.0 * x * y).sqrt();
        let (outer_radius, inner_radius, fill_radius) = match self.style.corner_radius_placement {
            CornerRadiusPlacement::Both => {
                // Offset the centerline corners along with their edges. Using the same radius
                // on both contours moves their centers apart and thickens each diagonal.
                let center = radius.min(radius_limit(self.bounds));
                let inside = if center > x.max(y) {
                    [center - x, center - y]
                } else {
                    [0.0; 2]
                };
                ([center + x, center + y], inside, center)
            }
            CornerRadiusPlacement::Outside => {
                let limit = inner.map_or(f64::INFINITY, |_| 2.0 * gap_limit);
                let outside = radius.min(radius_limit(outer)).min(limit);
                (
                    [outside; 2],
                    [0.0; 2],
                    (outside * 0.5).max(outside - gap_limit),
                )
            }
            CornerRadiusPlacement::Inside => {
                ([0.0; 2], [inside_only_radius; 2], inside_only_radius * 0.5)
            }
        };
        let scale = world.m11.hypot(world.m12) + world.m21.hypot(world.m22);
        let extent = outer_radius
            .into_iter()
            .chain(inner_radius)
            .fold(0.0, f64::max)
            * scale;
        let steps = (4_u32..=64)
            .find(|&n| extent * (1.0 - (FRAC_PI_2 / (2.0 * f64::from(n))).cos()) <= 0.03)
            .unwrap_or(64);
        let outline = |bounds, radius| rounded_outline(bounds, radius, world, steps);
        Ok(Some(RoundedRectangleBorder {
            outer: outline(outer, outer_radius)?,
            inner: inner
                .map(|rect| outline(rect, inner_radius))
                .transpose()?
                .unwrap_or_default(),
            fill: if self.style.fill.is_some() {
                outline(self.bounds, [fill_radius.min(radius_limit(self.bounds)); 2])?
            } else {
                Vec::new()
            },
            center: world.apply_checked(self.bounds.center())?,
        }))
    }
}

fn offset(rect: DocumentRect, [x, y]: [f64; 2]) -> Result<DocumentRect, DocumentError> {
    Ok(DocumentRect::from_edges(
        rect.left() - x,
        rect.top() - y,
        rect.right() + x,
        rect.bottom() + y,
    )?)
}

fn radius_limit(rect: DocumentRect) -> f64 {
    rect.size().width().min(rect.size().height()) * 0.5
}

fn rounded_outline(
    rect: DocumentRect,
    [rx, ry]: [f64; 2],
    world: Transform2D,
    steps: u32,
) -> Result<Vec<DocumentPoint>, DocumentError> {
    let centers = [
        (rect.right() - rx, rect.top() + ry),
        (rect.right() - rx, rect.bottom() - ry),
        (rect.left() + rx, rect.bottom() - ry),
        (rect.left() + rx, rect.top() + ry),
    ];
    let mut outline = Vec::with_capacity(4 * (steps as usize + 1));
    for (quarter, (cx, cy)) in (0_u32..).zip(centers) {
        for i in 0..=steps {
            let angle = FRAC_PI_2 * (f64::from(quarter) - 1.0 + f64::from(i) / f64::from(steps));
            let (sin, cos) = angle.sin_cos();
            outline.push(world.apply_checked(DocumentPoint::new(cx + rx * cos, cy + ry * sin)?)?);
        }
    }
    Ok(outline)
}

impl RoundedRectangleBorder {
    /// Walk matching outer and inner points to cut dashes out of the same border as a solid stroke.
    /// Cap extensions taper between the two edges, including through the rounded corners.
    pub fn dash_outlines(&self, stroke: &StrokeStyle) -> Option<Vec<Vec<DocumentPoint>>> {
        let (on, off) = stroke.pattern.intervals(stroke.width)?;
        let pair = |i| {
            [
                self.outer[i],
                self.inner.get(i).copied().unwrap_or(self.center),
            ]
        };
        let middle = |i| {
            let [a, b] = pair(i);
            interpolate(a, b, 0.5)
        };
        let len = self.outer.len();
        let mut distances = Vec::with_capacity(len + 1);
        let mut distance = 0.0;
        distances.push(distance);
        for i in 0..len {
            let a = middle(i);
            let b = middle((i + 1) % len);
            distance += (b.x() - a.x()).hypot(b.y() - a.y());
            distances.push(distance);
        }
        let perimeter = distance;
        if perimeter <= 0.0 || perimeter / (on + off) > 65_536.0 {
            return None;
        }
        let round = stroke.cap == LineCap::Round || stroke.pattern == StrokePattern::Dot;
        let cap = if stroke.cap == LineCap::Butt && !round {
            0.0
        } else {
            (stroke.width * 0.5).min(perimeter * 0.5)
        };
        let at = |distance: f64, spread: f64| {
            let distance = distance.rem_euclid(perimeter);
            let index = distances
                .partition_point(|&d| d <= distance)
                .saturating_sub(1)
                .min(len - 1);
            let span = distances[index + 1] - distances[index];
            let mix = if span > 0.0 {
                (distance - distances[index]) / span
            } else {
                0.0
            };
            let [a, b] = pair(index);
            let [c, d] = pair((index + 1) % len);
            let outer = interpolate(a, c, mix);
            let inner = interpolate(b, d, mix);
            let inset = (1.0 - spread) * 0.5;
            [
                interpolate(outer, inner, inset),
                interpolate(inner, outer, inset),
            ]
        };
        Some(
            stroke
                .pattern
                .painted_spans(stroke.width, 0.0, perimeter)
                .map(|(start, end)| {
                    let from = start - cap;
                    let to = end + cap;
                    let mut stops = vec![from, start, end, to];
                    for lap in [-perimeter, 0.0, perimeter] {
                        let first = distances.partition_point(|&d| d + lap <= from);
                        let last = distances.partition_point(|&d| d + lap < to);
                        stops.extend(distances[first..last].iter().map(|d| d + lap));
                    }
                    if round {
                        for i in 1..8 {
                            let extension = cap * f64::from(i) / 8.0;
                            stops.extend([start - extension, end + extension]);
                        }
                    }
                    stops.sort_unstable_by(f64::total_cmp);
                    stops.dedup();
                    let mut near = Vec::with_capacity(stops.len());
                    let mut far = Vec::with_capacity(stops.len());
                    for distance in stops {
                        let extension = (start - distance).max(distance - end).max(0.0);
                        let spread = if round && cap > 0.0 {
                            (1.0 - (extension / cap).powi(2)).max(0.0).sqrt()
                        } else {
                            1.0
                        };
                        let [a, b] = at(distance, spread);
                        near.push(a);
                        far.push(b);
                    }
                    near.extend(far.into_iter().rev());
                    near
                })
                .collect(),
        )
    }
}

fn interpolate(a: DocumentPoint, b: DocumentPoint, fraction: f64) -> DocumentPoint {
    DocumentPoint::new(
        a.x() * (1.0 - fraction) + b.x() * fraction,
        a.y() * (1.0 - fraction) + b.y() * fraction,
    )
    .expect("interpolating finite border points")
}
