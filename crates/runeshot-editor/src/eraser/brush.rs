//! Round eraser footprints attached to the object they cut. The brush-space transform
//! preserves an elliptical local cut when brushing nonuniformly scaled annotations.
use std::collections::{BTreeMap, BTreeSet};

use runeshot_domain::{DocumentPoint, DocumentRect};
use serde::{Deserialize, Serialize};

use super::{Span, Sweep, geometry, index::EraserPickIndex};
use crate::{
    Document, DocumentError, EditCommand, Node, NodeId, NodeKind, StrokeSample, Transform2D,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushMask {
    pub local_to_brush: Transform2D,
    pub diameter: f64,
    /// The original active crop clips the eraser, including the sides of its nib.
    pub clip: DocumentRect,
    pub segments: Vec<[DocumentPoint; 2]>,
}

impl BrushMask {
    fn already_cuts(
        &self,
        from: DocumentPoint,
        to: DocumentPoint,
        diameter: f64,
        clip: DocumentRect,
        world: Transform2D,
    ) -> bool {
        if self.local_to_brush != world
            || self.diameter < diameter
            || !self.clip.contains_rect(clip)
        {
            return false;
        }
        let slack = (self.diameter - diameter) * 0.5;
        self.segments
            .iter()
            .any(|&[a, b]| distance(from, a, b) <= slack && distance(to, a, b) <= slack)
    }
    pub(crate) fn validate(&self) -> Result<(), DocumentError> {
        let m = self.local_to_brush;
        if ![m.m11, m.m12, m.m21, m.m22, m.dx, m.dy]
            .into_iter()
            .all(f64::is_finite)
            || m.inverse().is_none()
            || !self.diameter.is_finite()
            || self.diameter <= 0.0
            || self.clip.is_empty()
            || self.segments.is_empty()
        {
            return Err(DocumentError::InvalidNodeValue("invalid eraser mask"));
        }
        Ok(())
    }

    fn push(&mut self, from: DocumentPoint, to: DocumentPoint) {
        if let Some(last) = self.segments.last_mut() {
            if last[1] == from && last[0] == from {
                last[1] = to;
                return;
            }
            if last == &[from, to] || last == &[to, from] || from == to && last[1] == from {
                return;
            }
            // Consecutive, straight, forward samples have exactly the same swept footprint.
            if last[1] == from {
                let (vx, vy) = (from.x() - last[0].x(), from.y() - last[0].y());
                let (dx, dy) = (to.x() - from.x(), to.y() - from.y());
                if (vx * dy - vy * dx).abs() <= f64::EPSILON && vx * dx + vy * dy >= 0.0 {
                    last[1] = to;
                    return;
                }
            }
        }
        self.segments.push([from, to]);
    }
}

pub(crate) fn accepts_brush(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Stroke(_)
            | NodeKind::Highlight(_)
            | NodeKind::Line(_)
            | NodeKind::Arrow(_)
            | NodeKind::Rectangle(_)
            | NodeKind::Ellipse(_)
            | NodeKind::Text(_)
            | NodeKind::StepBadge(_)
    )
}

#[derive(Clone, Debug)]
pub struct BrushEraseDraft {
    diameter: f64,
    candidates: Option<EraserPickIndex>,
    masks: BTreeMap<NodeId, BrushMask>,
}

impl BrushEraseDraft {
    pub fn new(diameter: f64) -> Self {
        Self {
            diameter,
            candidates: None,
            masks: BTreeMap::new(),
        }
    }

    pub fn with_index(diameter: f64, index: EraserPickIndex) -> Self {
        Self {
            candidates: Some(index),
            ..Self::new(diameter)
        }
    }

    /// Conservative sample range covering a document-space region for a round solid stroke.
    /// Each chunk shares its last endpoint with the next, preserving boundary joins.
    pub fn stroke_range(
        &self,
        id: NodeId,
        samples: usize,
        region: DocumentRect,
    ) -> std::ops::Range<usize> {
        self.candidates
            .as_ref()
            .map_or(0..samples, |index| index.stroke_range(id, samples, region))
    }

    /// Returns the existing masks whose transformed footprints can affect this region.
    /// A missing list means the compositor should use all masks (small or unindexed nodes).
    pub fn region_masks(&self, id: NodeId, region: DocumentRect) -> Option<Vec<usize>> {
        self.candidates.as_ref()?.region_masks(id, region)
    }

    pub fn diameter(&self) -> f64 {
        self.diameter
    }

    /// Filters can sample pixels beyond the brush footprint.
    pub fn has_filter_dependencies(&self) -> bool {
        self.candidates
            .as_ref()
            .is_none_or(EraserPickIndex::has_filters)
    }

    pub fn mask(&self, id: NodeId) -> Option<&BrushMask> {
        self.masks.get(&id)
    }

    pub fn covers_whole_node(&self, node: &Node) -> bool {
        self.mask(node.id())
            .is_some_and(|mask| fully_covered(node, mask))
    }

    /// Append one input segment against the original revision. Returns whether tiles covering
    /// the segment need painting. Dropping the draft cancels every pending change.
    pub fn extend(&mut self, doc: &Document, from: DocumentPoint, to: DocumentPoint) -> bool {
        self.extend_in(doc, from, to, doc.crop())
    }

    pub fn extend_in(
        &mut self,
        doc: &Document,
        from: DocumentPoint,
        to: DocumentPoint,
        crop: DocumentRect,
    ) -> bool {
        if !self.diameter.is_finite() || self.diameter <= 0.0 {
            return false;
        }
        let radius = self.diameter * 0.5;
        let sweep = Sweep::new(from, to);
        let mut clip = Span::FULL;
        if !clip.restrict(
            from.x(),
            sweep.dx,
            crop.left() - radius,
            crop.right() + radius,
        ) || !clip.restrict(
            from.y(),
            sweep.dy,
            crop.top() - radius,
            crop.bottom() + radius,
        ) {
            return false;
        }
        let region = [
            from.x().min(to.x()) - radius,
            from.y().min(to.y()) - radius,
            from.x().max(to.x()) + radius,
            from.y().max(to.y()) + radius,
        ];
        let candidates = self
            .candidates
            .get_or_insert_with(|| EraserPickIndex::new(doc));
        let mut changed = false;
        for candidate in candidates.entries() {
            if !candidate.editable {
                continue;
            }
            let b = candidate.bounds;
            let mut near = clip;
            if !near.restrict(
                from.x(),
                sweep.dx,
                b.left().max(crop.left()) - radius,
                b.right().min(crop.right()) + radius,
            ) || !near.restrict(
                from.y(),
                sweep.dy,
                b.top().max(crop.top()) - radius,
                b.bottom().min(crop.bottom()) + radius,
            ) || b.intersection(crop).is_none()
            {
                continue;
            }
            let Some(node) = candidate.node(doc) else {
                continue;
            };
            if !accepts_brush(node.kind()) {
                continue;
            }
            let samples = candidate.samples(node, region);
            if samples.is_some_and(<[StrokeSample]>::is_empty) {
                continue;
            }
            if node
                .erasures()
                .iter()
                .any(|old| old.already_cuts(from, to, self.diameter, crop, candidate.world))
            {
                continue;
            }
            let mut hit = false;
            painted_spans(
                (node, samples),
                candidate.world,
                &sweep,
                radius,
                near,
                crop,
                &mut |_| hit = true,
            );
            if !hit {
                continue;
            }
            let mask = self.masks.entry(node.id()).or_insert_with(|| BrushMask {
                local_to_brush: candidate.world,
                diameter: self.diameter,
                clip: crop,
                segments: Vec::new(),
            });
            if mask
                .segments
                .last()
                .is_some_and(|last| *last == [from, to] || from == to && last[1] == from)
            {
                continue;
            }
            mask.push(from, to);
            changed = true;
        }
        changed
    }

    /// Generate a single history action. Whole covered marks can be pruned with their groups.
    pub fn finish(&self, doc: &Document) -> Option<EditCommand> {
        let mut commands = Vec::new();
        let mut removed = BTreeSet::new();
        for (id, mask) in &self.masks {
            let Some(node) = doc.node(*id) else { continue };
            if fully_covered(node, mask) {
                removed.insert(*id);
            } else {
                commands.push(EditCommand::BrushMask {
                    id: *id,
                    index: node.erasures().len(),
                    mask: mask.clone(),
                    attach: true,
                });
            }
        }
        if let Some(remove) = doc.erase_command(&removed) {
            commands.push(remove);
        }
        match commands.len() {
            0 => None,
            1 => commands.pop(),
            _ => Some(EditCommand::Batch { commands }),
        }
    }
}

fn distance(p: DocumentPoint, a: DocumentPoint, b: DocumentPoint) -> f64 {
    let (vx, vy) = (b.x() - a.x(), b.y() - a.y());
    let (dx, dy) = (p.x() - a.x(), p.y() - a.y());
    let len = vx * vx + vy * vy;
    let t = if len == 0.0 {
        0.0
    } else {
        ((dx * vx + dy * vy) / len).clamp(0.0, 1.0)
    };
    (dx - vx * t).hypot(dy - vy * t)
}

fn scale_bound(t: Transform2D) -> f64 {
    // Largest singular value, exact also for anisotropic scaling and shear.
    (t.m11 + t.m22)
        .hypot(t.m12 - t.m21)
        .midpoint((t.m11 - t.m22).hypot(t.m12 + t.m21))
}

fn fully_covered(node: &Node, mask: &BrushMask) -> bool {
    if let NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) = node.kind()
        && stroke.samples.len() == 1
    {
        let world = mask.local_to_brush;
        let pad = stroke.style.width * 0.5 * scale_bound(world);
        let point = world.apply(stroke.samples[0].position());
        if point.x() - pad < mask.clip.left()
            || point.x() + pad > mask.clip.right()
            || point.y() - pad < mask.clip.top()
            || point.y() + pad > mask.clip.bottom()
        {
            return false;
        }
        return mask
            .segments
            .iter()
            .any(|&[a, b]| distance(point, a, b) + pad <= mask.diameter * 0.5);
    }
    false
}

pub(crate) fn point_erased(
    node: &Node,
    world: Transform2D,
    point: DocumentPoint,
    tolerance: f64,
) -> bool {
    if node.erasures().is_empty() {
        return false;
    }
    let Some(inverse) = world.inverse() else {
        return false;
    };
    node.erasures().iter().any(|mask| {
        let t = inverse.then(mask.local_to_brush);
        let q = t.apply(point);
        let pad = tolerance * scale_bound(t);
        let r = mask.diameter * 0.5 - pad;
        r >= 0.0
            && q.x() - pad >= mask.clip.left()
            && q.x() + pad <= mask.clip.right()
            && q.y() - pad >= mask.clip.top()
            && q.y() + pad <= mask.clip.bottom()
            && mask.segments.iter().any(|&[a, b]| distance(q, a, b) <= r)
    })
}

pub(super) fn painted_spans<F: FnMut(Span)>(
    (node, samples): (&Node, Option<&[StrokeSample]>),
    world: Transform2D,
    sweep: &Sweep,
    tolerance: f64,
    clip: Span,
    crop: DocumentRect,
    add: &mut F,
) {
    if node.erasures().is_empty() {
        geometry::PaintQuery::new(world, sweep, tolerance, clip, crop, add)
            .collect(node.kind(), samples);
        return;
    }
    if sweep.length == 0.0 {
        if !point_erased(node, world, sweep.start, tolerance) {
            geometry::PaintQuery::new(world, sweep, tolerance, clip, crop, add)
                .collect(node.kind(), samples);
        }
        return;
    }
    // A point inside the cut can still pick a nearby surviving edge within the hit tolerance.
    let mut gaps = Vec::new();
    let Some(inverse) = world.inverse() else {
        return;
    };
    let end = DocumentPoint::new(sweep.start.x() + sweep.dx, sweep.start.y() + sweep.dy)
        .expect("finite sweep");
    for mask in node.erasures() {
        let t = inverse.then(mask.local_to_brush);
        let pad = tolerance * scale_bound(t);
        let radius = mask.diameter * 0.5 - pad;
        if radius < 0.0 {
            continue;
        }
        let query = Sweep::new(t.apply(sweep.start), t.apply(end));
        let mut allowed = clip;
        let b = mask.clip;
        if b.size().width() < 2.0 * pad
            || b.size().height() < 2.0 * pad
            || !allowed.restrict(query.start.x(), query.dx, b.left() + pad, b.right() - pad)
            || !allowed.restrict(query.start.y(), query.dy, b.top() + pad, b.bottom() - pad)
        {
            continue;
        }
        for &[a, b] in &mask.segments {
            if let Some(gap) = query.capsule(a, b, radius, allowed) {
                gaps.push(gap);
            }
        }
    }
    gaps.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut visible = |span: Span| {
        let mut lo = span.lo;
        for gap in &gaps {
            if gap.hi < lo {
                continue;
            }
            if gap.lo > span.hi {
                break;
            }
            if gap.lo > lo {
                add(Span { lo, hi: gap.lo });
            }
            if gap.hi >= span.hi {
                return;
            }
            lo = gap.hi;
        }
        add(Span { lo, hi: span.hi });
    };
    geometry::PaintQuery::new(world, sweep, tolerance, clip, crop, &mut visible)
        .collect(node.kind(), samples);
}
