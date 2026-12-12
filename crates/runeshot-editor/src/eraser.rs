//! Whole-object erasing against an immutable gesture-start scene.

use std::collections::{BTreeMap, BTreeSet};

use runeshot_domain::{DocumentPoint, DocumentRect};

use crate::{Document, EditCommand, Node, NodeId, NodeKind, NodeLocation, Transform2D};

pub(crate) mod brush;
mod geometry;
pub(crate) mod index;

pub(crate) fn hit_painted_point(
    kind: &NodeKind,
    world: Transform2D,
    point: DocumentPoint,
    tolerance: f64,
) -> bool {
    let Ok(around) = DocumentRect::from_xywh(point.x(), point.y(), 0.0, 0.0) else {
        return false;
    };
    let mut hit = false;
    let sweep = Sweep::new(point, point);
    geometry::PaintQuery::new(world, &sweep, tolerance, Span::FULL, around, &mut |_| {
        hit = true;
    })
    .collect(kind, None);
    hit
}

impl Document {
    /// Topmost eligible objects touched at any point of the sweep, clipped to the current crop.
    /// A stationary sweep resolves exactly one target. Tolerance is in document pixels.
    pub fn eraser_hits(
        &self,
        from: DocumentPoint,
        to: DocumentPoint,
        tolerance: f64,
    ) -> BTreeSet<NodeId> {
        self.eraser_hits_in(from, to, tolerance, self.crop())
    }

    pub fn eraser_hits_in(
        &self,
        from: DocumentPoint,
        to: DocumentPoint,
        tolerance: f64,
        crop: DocumentRect,
    ) -> BTreeSet<NodeId> {
        if !tolerance.is_finite() || tolerance < 0.0 {
            return BTreeSet::new();
        }
        let sweep = Sweep::new(from, to);
        let mut clip = Span::FULL;
        if !clip.restrict(from.x(), sweep.dx, crop.left(), crop.right())
            || !clip.restrict(from.y(), sweep.dy, crop.top(), crop.bottom())
        {
            return BTreeSet::new();
        }
        let mut hits = HitEvents::default();
        hits.collect(
            self.nodes(),
            Transform2D::IDENTITY,
            &sweep,
            tolerance,
            clip,
            crop,
        );
        hits.resolve()
    }

    /// Build one reversible removal. Empty groups are removed at their original locations.
    pub fn erase_command(&self, targets: &BTreeSet<NodeId>) -> Option<EditCommand> {
        removal_command(self.nodes(), targets, Removal::Erase)
    }

    /// Selected layers may also be hidden. Locked descendants protect a selected group.
    pub fn delete_command(&self, targets: &BTreeSet<NodeId>) -> Option<EditCommand> {
        removal_command(self.nodes(), targets, Removal::Delete)
    }
}

#[derive(Clone, Copy)]
enum Removal {
    Erase,
    Delete,
}

fn removal_command(
    nodes: &[Node],
    targets: &BTreeSet<NodeId>,
    mode: Removal,
) -> Option<EditCommand> {
    if targets.is_empty() {
        return None;
    }
    let mut removed = Vec::new();
    collect_removals(nodes, None, targets, mode, &mut removed);
    let mut commands: Vec<_> = removed
        .into_iter()
        .map(|(location, node)| EditCommand::Remove {
            location,
            node: node.clone(),
        })
        .collect();
    match commands.len() {
        0 => None,
        1 => commands.pop(),
        _ => Some(EditCommand::Batch { commands }),
    }
}

fn subtree_unlocked(node: &Node) -> bool {
    !node.meta().locked
        && match node.kind() {
            NodeKind::Group(group) => group.children().iter().all(subtree_unlocked),
            _ => true,
        }
}

fn collect_removals<'a>(
    nodes: &'a [Node],
    parent: Option<NodeId>,
    targets: &BTreeSet<NodeId>,
    mode: Removal,
    removed: &mut Vec<(NodeLocation, &'a Node)>,
) -> bool {
    let mut empty = true;
    for (index, node) in nodes.iter().enumerate().rev() {
        let meta = node.meta();
        if meta.locked || matches!(mode, Removal::Erase) && !meta.visible {
            empty = false;
            continue;
        }
        let remove = match node.kind() {
            NodeKind::Group(_)
                if targets.contains(&node.id())
                    && matches!(mode, Removal::Delete)
                    && subtree_unlocked(node) =>
            {
                true
            }
            NodeKind::Group(group) => {
                let before = removed.len();
                let emptied =
                    collect_removals(group.children(), Some(node.id()), targets, mode, removed);
                if emptied {
                    removed.truncate(before);
                }
                emptied
            }
            _ => targets.contains(&node.id()),
        };
        if remove {
            removed.push((NodeLocation { parent, index }, node));
        } else {
            empty = false;
        }
    }
    empty
}

#[derive(Clone, Copy, Debug)]
struct Span {
    lo: f64,
    hi: f64,
}

impl Span {
    const FULL: Self = Self { lo: 0.0, hi: 1.0 };

    /// Intersect with the times for which min <= start + velocity * t <= max.
    fn restrict(&mut self, start: f64, velocity: f64, min: f64, max: f64) -> bool {
        if velocity == 0.0 {
            return (min..=max).contains(&start);
        }
        let a = (min - start) / velocity;
        let b = (max - start) / velocity;
        self.lo = self.lo.max(a.min(b));
        self.hi = self.hi.min(a.max(b));
        self.lo <= self.hi
    }
}

struct Sweep {
    start: DocumentPoint,
    dx: f64,
    dy: f64,
    length: f64,
}

impl Sweep {
    fn new(from: DocumentPoint, to: DocumentPoint) -> Self {
        let dx = to.x() - from.x();
        let dy = to.y() - from.y();
        Self {
            start: from,
            dx,
            dy,
            length: dx.hypot(dy),
        }
    }

    fn disk(&self, center: DocumentPoint, radius: f64, mut span: Span) -> Option<Span> {
        let x = center.x() - self.start.x();
        let y = center.y() - self.start.y();
        if self.length == 0.0 {
            return (x.hypot(y) <= radius).then_some(span);
        }
        let ux = self.dx / self.length;
        let uy = self.dy / self.length;
        let distance = (x * uy - y * ux).abs();
        if distance > radius {
            return None;
        }
        let along = x * ux + y * uy;
        let half_chord = ((radius - distance) * (radius + distance)).sqrt();
        span.lo = span.lo.max((along - half_chord) / self.length);
        span.hi = span.hi.min((along + half_chord) / self.length);
        (span.lo <= span.hi).then_some(span)
    }

    /// A round segment is a rectangle between its endpoints plus the two end disks.
    /// All three intersect a straight sweep in a single connected interval.
    fn capsule(
        &self,
        a: DocumentPoint,
        b: DocumentPoint,
        radius: f64,
        mut clip: Span,
    ) -> Option<Span> {
        if !clip.restrict(
            self.start.x(),
            self.dx,
            a.x().min(b.x()) - radius,
            a.x().max(b.x()) + radius,
        ) || !clip.restrict(
            self.start.y(),
            self.dy,
            a.y().min(b.y()) - radius,
            a.y().max(b.y()) + radius,
        ) {
            return None;
        }
        let vx = b.x() - a.x();
        let vy = b.y() - a.y();
        let length = vx.hypot(vy);
        if length == 0.0 {
            return self.disk(a, radius, clip);
        }
        let ux = vx / length;
        let uy = vy / length;
        let x = self.start.x() - a.x();
        let y = self.start.y() - a.y();
        let mut middle = clip;
        let crosses_middle =
            middle.restrict(x * ux + y * uy, self.dx * ux + self.dy * uy, 0.0, length)
                && middle.restrict(
                    y * ux - x * uy,
                    self.dy * ux - self.dx * uy,
                    -radius,
                    radius,
                );
        [
            self.disk(a, radius, clip),
            self.disk(b, radius, clip),
            crosses_middle.then_some(middle),
        ]
        .into_iter()
        .flatten()
        .reduce(|a, b| Span {
            lo: a.lo.min(b.lo),
            hi: a.hi.max(b.hi),
        })
    }
}

#[derive(Default)]
struct HitEvents {
    nodes: Vec<NodeId>,
    // (sweep parameter, entering, front-to-back index)
    events: Vec<(f64, bool, usize)>,
}

impl HitEvents {
    fn collect(
        &mut self,
        nodes: &[Node],
        parent: Transform2D,
        sweep: &Sweep,
        tolerance: f64,
        clip: Span,
        crop: DocumentRect,
    ) -> bool {
        let stationary = sweep.length == 0.0;
        for node in nodes.iter().rev() {
            if !node.meta().visible
                || node.meta().locked
                || (node.meta().opacity.get() == 0.0
                    && !matches!(node.kind(), NodeKind::SecureRedaction(_)))
            {
                continue;
            }
            let world = node.meta().transform.then(parent);
            if let NodeKind::Group(group) = node.kind() {
                if self.collect(group.children(), world, sweep, tolerance, clip, crop) {
                    return true;
                }
                continue;
            }
            let z = self.nodes.len();
            let mut touched = false;
            let mut add = |span: Span| {
                touched = true;
                if !stationary {
                    self.events.push((span.lo, true, z));
                    self.events.push((span.hi, false, z));
                }
            };
            brush::painted_spans((node, None), world, sweep, tolerance, clip, crop, &mut add);
            if touched {
                self.nodes.push(node.id());
                if stationary {
                    return true;
                }
            }
        }
        false
    }

    fn resolve(mut self) -> BTreeSet<NodeId> {
        if self.events.is_empty() {
            return self.nodes.into_iter().collect();
        }
        self.events.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut hits = BTreeSet::new();
        let mut active: BTreeMap<usize, usize> = BTreeMap::new();
        let mut remaining = self.events.as_slice();
        while let Some(first) = remaining.first() {
            let count = remaining.partition_point(|event| event.0 <= first.0);
            let (at, later) = remaining.split_at(count);
            for &(_, entering, z) in at {
                if entering {
                    *active.entry(z).or_default() += 1;
                }
            }
            if let Some((&z, _)) = active.first_key_value() {
                hits.insert(self.nodes[z]);
            }
            for &(_, entering, z) in at {
                if !entering {
                    let count = active.get_mut(&z).expect("every exit has an entry");
                    *count -= 1;
                    if *count == 0 {
                        active.remove(&z);
                    }
                }
            }
            if let Some((&z, _)) = active.first_key_value() {
                hits.insert(self.nodes[z]);
            }
            remaining = later;
        }
        hits
    }
}
