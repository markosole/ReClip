use std::f64::consts::{FRAC_PI_2, PI, TAU};

use runeshot_domain::{DocumentPoint, DocumentRect};

use super::{Span, Sweep};
use crate::{
    ArrowMarker, LineCap, NodeKind, RoundedRectangleBorder, ShapeNode, StrokePattern, StrokeStyle,
    Transform2D,
};

pub(super) struct PaintQuery<'a, F> {
    world: Transform2D,
    sweep: &'a Sweep,
    tolerance: f64,
    clip: Span,
    crop: DocumentRect,
    add: &'a mut F,
}

impl<'a, F: FnMut(Span)> PaintQuery<'a, F> {
    pub(super) fn new(
        world: Transform2D,
        sweep: &'a Sweep,
        tolerance: f64,
        clip: Span,
        crop: DocumentRect,
        add: &'a mut F,
    ) -> Self {
        Self {
            world,
            sweep,
            tolerance,
            clip,
            crop,
            add,
        }
    }

    pub(super) fn collect(&mut self, kind: &NodeKind, samples: Option<&[crate::StrokeSample]>) {
        match kind {
            NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
                if stroke.style.color.alpha() == 0.0 {
                    return;
                }
                if let Some((first, rest)) = samples.unwrap_or(&stroke.samples).split_first() {
                    let mut previous = first.position();
                    if rest.is_empty() {
                        self.segment(previous, previous, stroke.style.width);
                    }
                    for sample in rest {
                        self.segment(previous, sample.position(), stroke.style.width);
                        previous = sample.position();
                    }
                }
            }
            NodeKind::Line(line) if line.style.color.alpha() > 0.0 => {
                let start = self.world.apply(line.start);
                let end = self.world.apply(line.end);
                self.in_document().styled_edge(start, end, &line.style, 0.0);
            }
            NodeKind::Arrow(arrow) if arrow.line.style.color.alpha() > 0.0 => {
                if let Ok(arrow) = arrow.map_endpoints(self.world)
                    && let Ok(geometry) = arrow.geometry()
                {
                    let mut query = self.in_document();
                    if let Some((a, b)) = geometry.shaft {
                        query.styled_edge(a, b, &arrow.line.style, 0.0);
                    }
                    for head in geometry.markers.into_iter().flatten() {
                        match head {
                            ArrowMarker::Polygon(vertices) => {
                                query.polygon(&vertices, true, Some(0.0));
                            }
                            ArrowMarker::Open(wings) => {
                                for wing in wings {
                                    query.polygon(&wing, true, Some(0.0));
                                }
                            }
                            ArrowMarker::Circle { center, radius } => {
                                query.segment(center, center, radius * 2.0);
                            }
                        }
                    }
                }
            }
            NodeKind::Rectangle(shape) => self.shape(shape, false),
            NodeKind::Ellipse(shape) => self.shape(shape, true),
            NodeKind::StepBadge(step) => {
                let circle = Transform2D {
                    m11: step.radius,
                    m22: step.radius,
                    dx: step.center.x(),
                    dy: step.center.y(),
                    ..Transform2D::IDENTITY
                }
                .then(self.world);
                self.transformed_segment(point(0.0, 0.0), point(0.0, 0.0), 1.0, circle);
            }
            NodeKind::Text(text) => self.region(text.bounds),
            NodeKind::Blur(effect) => self.region(effect.region.bounds),
            NodeKind::Pixelate(effect) => self.region(effect.region.bounds),
            NodeKind::SecureRedaction(effect) => self.region(effect.region.bounds),
            _ => {}
        }
    }

    fn in_document(&mut self) -> PaintQuery<'_, F> {
        PaintQuery::new(
            Transform2D::IDENTITY,
            self.sweep,
            self.tolerance,
            self.clip,
            self.crop,
            self.add,
        )
    }

    fn segment(&mut self, a: DocumentPoint, b: DocumentPoint, width: f64) {
        self.transformed_segment(a, b, width * 0.5, self.world);
    }

    fn styled_edge(
        &mut self,
        a: DocumentPoint,
        b: DocumentPoint,
        style: &StrokeStyle,
        phase: f64,
    ) -> f64 {
        let vx = b.x() - a.x();
        let vy = b.y() - a.y();
        let length = vx.hypot(vy);
        if length == 0.0 {
            return phase;
        }
        let ux = vx / length;
        let uy = vy / length;
        let at = |along: f64, across: f64| {
            point(
                a.x() + along * ux - across * uy,
                a.y() + along * uy + across * ux,
            )
        };
        let half = style.width * 0.5;
        // Extremely fine imported patterns are indistinguishable at subpixel resolution. Bound
        // the number of spans even for coordinates many orders of magnitude outside the image.
        let pad = style.width * 2.0 + self.tolerance;
        let sweep_end_x = self.sweep.start.x() + self.sweep.dx;
        let sweep_end_y = self.sweep.start.y() + self.sweep.dy;
        let mut near = Span::FULL;
        if !near.restrict(
            a.x(),
            vx,
            self.sweep.start.x().min(sweep_end_x).max(self.crop.left()) - pad,
            self.sweep.start.x().max(sweep_end_x).min(self.crop.right()) + pad,
        ) || !near.restrict(
            a.y(),
            vy,
            self.sweep.start.y().min(sweep_end_y).max(self.crop.top()) - pad,
            self.sweep
                .start
                .y()
                .max(sweep_end_y)
                .min(self.crop.bottom())
                + pad,
        ) {
            return phase + length;
        }
        let first = (near.lo * length - style.width).max(0.0);
        let last = (near.hi * length + style.width).min(length);
        let pattern = if style.width < 0.0005 {
            StrokePattern::Solid
        } else {
            style.pattern
        };
        for (lo, hi) in pattern.painted_spans(style.width, phase + first, last - first) {
            let (mut lo, mut hi) = (first + lo, first + hi);
            if style.cap == LineCap::Round || style.pattern == StrokePattern::Dot {
                self.segment(at(lo, 0.0), at(hi, 0.0), style.width);
            } else {
                if style.cap == LineCap::Square {
                    lo -= half;
                    hi += half;
                }
                self.polygon(
                    &[at(lo, -half), at(hi, -half), at(hi, half), at(lo, half)],
                    true,
                    Some(0.0),
                );
            }
        }
        phase + length
    }

    fn styled_shape(&mut self, outline: &[DocumentPoint], fill: bool, style: Option<&StrokeStyle>) {
        if fill {
            self.polygon(outline, true, Some(0.0));
        }
        if let Some(style) = style.filter(|s| s.color.alpha() > 0.0) {
            let world = self.world;
            let mut query = self.in_document();
            let mut phase = 0.0;
            for (a, b) in outline
                .iter()
                .copied()
                .zip(outline.iter().copied().cycle().skip(1))
                .take(outline.len())
            {
                phase = query.styled_edge(world.apply(a), world.apply(b), style, phase);
            }
        }
    }

    fn mitered_rectangle(&mut self, rect: DocumentRect, fill: bool, stroke: &StrokeStyle) {
        if fill {
            self.region(rect);
        }
        let outline = corners(rect).map(|p| self.world.apply(p));
        let orientation =
            (self.world.m11 * self.world.m22 - self.world.m12 * self.world.m21).signum();
        let half = stroke.width * 0.5;
        let mut normals = [[0.0, 0.0]; 4];
        let mut query = self.in_document();
        let mut edge = stroke.clone();
        edge.cap = LineCap::Butt;
        for i in 0..4 {
            let a = outline[i];
            let b = outline[(i + 1) % 4];
            let dx = b.x() - a.x();
            let dy = b.y() - a.y();
            let length = dx.hypot(dy);
            if length == 0.0 {
                return;
            }
            normals[i] = [orientation * dy / length, -orientation * dx / length];
            query.styled_edge(a, b, &edge, 0.0);
        }
        for (i, p) in outline.into_iter().enumerate() {
            let [ax, ay] = normals[(i + 3) % 4];
            let [bx, by] = normals[i];
            let a = point(p.x() + half * ax, p.y() + half * ay);
            let b = point(p.x() + half * bx, p.y() + half * by);
            let denominator = 1.0 + ax * bx + ay * by;
            // Match the rasterizer's miter limit of 4 and its bevel fallback.
            if denominator >= 2.0 / (4.0 * 4.0) {
                let peak = point(
                    p.x() + half * (ax + bx) / denominator,
                    p.y() + half * (ay + by) / denominator,
                );
                query.polygon(&[p, a, peak, b], true, Some(0.0));
            } else {
                query.polygon(&[p, a, b], true, Some(0.0));
            }
        }
    }

    fn transformed_segment(
        &mut self,
        a: DocumentPoint,
        b: DocumentPoint,
        radius: f64,
        transform: Transform2D,
    ) {
        let sx = transform.m11.hypot(transform.m12);
        let sy = transform.m21.hypot(transform.m22);
        let cross = transform.m11 * transform.m21 + transform.m12 * transform.m22;
        let rigid_scale = (sx - sy).abs() <= 1e-12 * sx && cross.abs() <= 1e-12 * sx * sy;
        let start = transform.apply(a);
        let end = transform.apply(b);
        let rx = radius * transform.m11.hypot(transform.m21);
        let ry = radius * transform.m12.hypot(transform.m22);
        if start.x().max(end.x()) + rx < self.crop.left()
            || start.y().max(end.y()) + ry < self.crop.top()
            || start.x().min(end.x()) - rx > self.crop.right()
            || start.y().min(end.y()) - ry > self.crop.bottom()
        {
            return;
        }
        if rigid_scale || radius == 0.0 {
            if let Some(span) =
                self.sweep
                    .capsule(start, end, radius * sx + self.tolerance, self.clip)
            {
                (self.add)(span);
            }
            return;
        }
        if self.tolerance == 0.0 {
            if let Some(inverse) = transform.inverse() {
                let to = point(
                    self.sweep.start.x() + self.sweep.dx,
                    self.sweep.start.y() + self.sweep.dy,
                );
                let local = Sweep::new(inverse.apply(self.sweep.start), inverse.apply(to));
                if let Some(span) = local.capsule(a, b, radius, self.clip) {
                    (self.add)(span);
                }
            }
            return;
        }
        // Affine pressure-free segments have elliptical caps. Project their support (and the
        // circular screen tolerance) onto world normals. Include the shaft normal exactly.
        let mut span = self.clip;
        let mut restrict = |nx: f64, ny: f64| {
            let offset = radius
                * (transform.m11 * nx + transform.m12 * ny)
                    .hypot(transform.m21 * nx + transform.m22 * ny)
                + self.tolerance;
            let a = start.x() * nx + start.y() * ny;
            let b = end.x() * nx + end.y() * ny;
            span.restrict(
                self.sweep.start.x() * nx + self.sweep.start.y() * ny,
                self.sweep.dx * nx + self.sweep.dy * ny,
                a.min(b) - offset,
                a.max(b) + offset,
            )
        };
        if !restrict(1.0, 0.0) || !restrict(0.0, 1.0) {
            return;
        }
        let dx = end.x() - start.x();
        let dy = end.y() - start.y();
        let length = dx.hypot(dy);
        if length > 0.0 && !restrict(-dy / length, dx / length) {
            return;
        }
        for i in 0..128 {
            let (ny, nx) = (PI * f64::from(i) / 128.0).sin_cos();
            if !restrict(nx, ny) {
                return;
            }
        }
        (self.add)(span);
    }

    fn region(&mut self, bounds: DocumentRect) {
        let outline = corners(bounds);
        self.polygon(&outline, true, Some(0.0));
    }

    fn shape(&mut self, shape: &ShapeNode, ellipse: bool) {
        let fill = shape.style.fill.is_some_and(|color| color.alpha() > 0.0);
        let stroke = shape
            .style
            .stroke
            .as_ref()
            .filter(|s| s.color.alpha() > 0.0);
        if !fill && stroke.is_none() {
            return;
        }
        let rect = shape.bounds;
        let rounded_bounds = (!ellipse)
            .then(|| shape.rounded_border_bounds(self.world).ok().flatten())
            .flatten();
        let bounds = rounded_bounds.unwrap_or_else(|| self.world.map_rect(rect));
        let half_width = stroke.map_or(0.0, |s| s.width * 0.5);
        let sharp = !ellipse && shape.style.corner_radius == 0.0;
        let pad = self.tolerance
            + if rounded_bounds.is_some() {
                0.0
            } else {
                half_width * if sharp { 4.0 } else { std::f64::consts::SQRT_2 }
            };
        let mut nearby = self.clip;
        if !nearby.restrict(
            self.sweep.start.x(),
            self.sweep.dx,
            bounds.left() - pad,
            bounds.right() + pad,
        ) || !nearby.restrict(
            self.sweep.start.y(),
            self.sweep.dy,
            bounds.top() - pad,
            bounds.bottom() + pad,
        ) {
            return;
        }
        if rounded_bounds.is_some()
            && let Some(stroke) = stroke
            && let Ok(Some(border)) = shape.rounded_border(self.world)
        {
            self.in_document().rounded_rectangle(&border, fill, stroke);
            return;
        }
        let rx = rect.size().width() * 0.5;
        let ry = rect.size().height() * 0.5;
        let radius = shape.style.corner_radius.min(rx).min(ry);
        if sharp {
            if let Some(stroke) = stroke.filter(|s| s.pattern == StrokePattern::Solid) {
                self.mitered_rectangle(rect, fill, stroke);
            } else {
                self.styled_shape(&corners(rect), fill, stroke);
            }
            return;
        }
        let scale = self.world.m11.hypot(self.world.m12) + self.world.m21.hypot(self.world.m22);
        let extent = if ellipse { rx.max(ry) } else { radius };
        // Keep chord error below 0.03 image pixels for ordinary annotation sizes.
        let steps = (8_u32..=256)
            .step_by(4)
            .find(|&n| extent * scale * (1.0 - (PI / f64::from(n)).cos()) <= 0.03)
            .unwrap_or(256);
        let center = rect.center();
        let mut outline = Vec::with_capacity(steps as usize + 4);
        if ellipse {
            for i in 0..steps {
                let (sin, cos) = (TAU * f64::from(i) / f64::from(steps)).sin_cos();
                outline.push(point(center.x() + rx * cos, center.y() + ry * sin));
            }
        } else {
            let quarter = steps / 4;
            outline.push(point(rect.left() + radius, rect.top()));
            let centers = [
                (rect.right() - radius, rect.top() + radius),
                (rect.right() - radius, rect.bottom() - radius),
                (rect.left() + radius, rect.bottom() - radius),
                (rect.left() + radius, rect.top() + radius),
            ];
            for (quadrant, (cx, cy)) in (0_u32..).zip(centers) {
                for i in 0..=quarter {
                    let (sin, cos) = (FRAC_PI_2
                        * (f64::from(quadrant) - 1.0 + f64::from(i) / f64::from(quarter)))
                    .sin_cos();
                    outline.push(point(cx + radius * cos, cy + radius * sin));
                }
            }
        }
        self.styled_shape(&outline, fill, stroke);
    }

    fn rounded_rectangle(
        &mut self,
        border: &RoundedRectangleBorder,
        fill: bool,
        stroke: &StrokeStyle,
    ) {
        if fill {
            self.polygon(&border.fill, true, Some(0.0));
        }
        if let Some(dashes) = border.dash_outlines(stroke) {
            for dash in dashes {
                let (outer, inner) = dash.split_at(dash.len() / 2);
                for (outer, inner) in outer.windows(2).zip(inner.windows(2).rev()) {
                    // Reconstruct the strip as convex pieces for swept hit testing.
                    self.polygon(&[outer[0], outer[1], inner[0]], true, Some(0.0));
                    self.polygon(&[outer[0], inner[0], inner[1]], true, Some(0.0));
                }
            }
            return;
        }
        if self.tolerance > 0.0 {
            self.polygon(&border.outer, false, Some(0.0));
            self.polygon(&border.inner, false, Some(0.0));
        }
        if let Some(outer) = self.polygon_interior(&border.outer) {
            if let Some(inner) = self.polygon_interior(&border.inner) {
                if outer.lo < inner.lo {
                    (self.add)(Span {
                        lo: outer.lo,
                        hi: inner.lo.min(outer.hi),
                    });
                }
                if outer.hi > inner.hi {
                    (self.add)(Span {
                        lo: inner.hi.max(outer.lo),
                        hi: outer.hi,
                    });
                }
            } else {
                (self.add)(outer);
            }
        }
    }

    fn polygon_interior(&self, vertices: &[DocumentPoint]) -> Option<Span> {
        let mut result = None;
        PaintQuery::new(
            self.world,
            self.sweep,
            0.0,
            self.clip,
            self.crop,
            &mut |span| result = Some(span),
        )
        .polygon(vertices, true, None);
        result
    }

    fn polygon(&mut self, vertices: &[DocumentPoint], fill: bool, width: Option<f64>) {
        let mut inside = self.clip;
        // Clip the sweep against the convex polygon's inward-facing half planes. Determine
        // winding from its signed area so mirrored parent transforms and either vertex order work.
        let edges = vertices
            .iter()
            .copied()
            .zip(vertices.iter().copied().cycle().skip(1))
            .take(vertices.len());
        let local_area = edges
            .clone()
            .map(|(a, b)| a.x() * b.y() - a.y() * b.x())
            .sum::<f64>();
        let winding = (local_area
            * (self.world.m11 * self.world.m22 - self.world.m12 * self.world.m21))
            .signum();
        let mut has_interior = fill && winding != 0.0;
        for (a, b) in edges {
            if let Some(width) = width {
                self.segment(a, b, width);
            }
            if has_interior {
                let a = self.world.apply(a);
                let b = self.world.apply(b);
                let nx = (a.y() - b.y()) * winding;
                let ny = (b.x() - a.x()) * winding;
                has_interior = inside.restrict(
                    (self.sweep.start.x() - a.x()) * nx + (self.sweep.start.y() - a.y()) * ny,
                    self.sweep.dx * nx + self.sweep.dy * ny,
                    0.0,
                    f64::INFINITY,
                );
            }
        }
        if has_interior {
            (self.add)(inside);
        }
    }
}

fn point(x: f64, y: f64) -> DocumentPoint {
    DocumentPoint::new(x, y).expect("document geometry is finite")
}

fn corners(rect: DocumentRect) -> [DocumentPoint; 4] {
    [
        point(rect.left(), rect.top()),
        point(rect.right(), rect.top()),
        point(rect.right(), rect.bottom()),
        point(rect.left(), rect.bottom()),
    ]
}
