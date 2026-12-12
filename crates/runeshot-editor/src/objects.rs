//! Selection operations in world coordinates. Commands retain local transforms for exact undo.
use std::collections::{BTreeMap, BTreeSet};

use runeshot_domain::{DocumentPoint, DocumentRect};

use crate::command::{group_command, list_ref, locate_node, ungroup_command};
use crate::model::{union_bounds, world_bounds_node};
use crate::{
    BlendMode, Document, EditCommand, GroupNode, Node, NodeId, NodeKind, NodeLocation, Transform2D,
};

#[derive(Clone, Copy, Debug)]
pub enum Arrange {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
    SpaceX,
    SpaceY,
}

#[derive(Clone, Copy, Debug)]
pub enum StackMove {
    Backward,
    Forward,
    Back,
    Front,
}

fn batch(mut commands: Vec<EditCommand>) -> Option<EditCommand> {
    match commands.len() {
        0 => None,
        1 => commands.pop(),
        _ => Some(EditCommand::Batch { commands }),
    }
}

fn has_lock(node: &Node) -> bool {
    node.meta().locked
        || matches!(node.kind(), NodeKind::Group(g) if g.children().iter().any(has_lock))
}

fn distribution_gap(items: &[(NodeId, f64, f64)]) -> Option<f64> {
    if items.len() < 3 {
        return None;
    }
    let span = items.last()?.2 - items.first()?.1;
    let occupied: f64 = items.iter().map(|(_, start, end)| end - start).sum();
    let gap = (span - occupied) / f64::from(u32::try_from(items.len() - 1).ok()?);
    (gap >= 0.0).then_some(gap)
}

fn copy_node(node: &Node) -> Node {
    let kind = match node.kind() {
        NodeKind::Group(group) => NodeKind::Group(
            GroupNode::new(group.children().iter().map(copy_node).collect())
                .expect("a valid group has children"),
        ),
        kind => kind.clone(),
    };
    let mut duplicate = Node::new(NodeId::new(), kind);
    *duplicate.meta_mut() = node.meta().clone();
    duplicate.erasures.clone_from(&node.erasures);
    duplicate
}

impl Document {
    pub fn object_visible(&self, id: NodeId) -> bool {
        let mut target = Some(id);
        while let Some(id) = target {
            let Some((loc, node)) = locate_node(self, id) else {
                return false;
            };
            if !node.meta().visible {
                return false;
            }
            target = loc.parent;
        }
        true
    }
    pub fn is_within_selection(&self, id: NodeId, roots: &BTreeSet<NodeId>) -> bool {
        if roots.contains(&id) {
            return true;
        }
        let mut at = locate_node(self, id).and_then(|(loc, _)| loc.parent);
        while let Some(parent) = at {
            if roots.contains(&parent) {
                return true;
            }
            at = locate_node(self, parent).and_then(|(loc, _)| loc.parent);
        }
        false
    }
    /// Effective editability includes ancestor locks and locked descendants of a selected group.
    pub fn can_edit_object(&self, id: NodeId) -> bool {
        self.parent_context(id).is_some_and(|(_, locked)| !locked)
            && self.node(id).is_some_and(|n| !has_lock(n))
    }

    pub fn can_group_objects(&self, ids: &BTreeSet<NodeId>) -> bool {
        let mut iter = ids.iter();
        let Some(first) = iter.next() else {
            return false;
        };
        let Some((location, _)) = locate_node(self, *first) else {
            return false;
        };
        ids.len() >= 2
            && self.can_edit_object(*first)
            && iter.all(|id| {
                self.can_edit_object(*id)
                    && locate_node(self, *id).is_some_and(|(loc, _)| loc.parent == location.parent)
            })
    }
    /// Position a layer at another sibling's current stacking index.
    pub fn move_layer_to(&self, id: NodeId, destination: NodeId) -> Option<EditCommand> {
        let (source, node) = locate_node(self, id)?;
        let (target, _) = locate_node(self, destination)?;
        (source.parent == target.parent
            && source.index != target.index
            && !has_lock(node)
            && !self.parent_context(id)?.1)
            .then_some(EditCommand::Reorder {
                parent: source.parent,
                from: source.index,
                to: target.index,
            })
    }
    pub fn world_transform(&self, id: NodeId) -> Option<Transform2D> {
        Some(
            self.node(id)?
                .meta()
                .transform
                .then(self.parent_context(id)?.0),
        )
    }

    /// Bounds of a node or its preview replacement after applying a document-space change.
    pub fn transformed_node_bounds(
        &self,
        node: &Node,
        change: Transform2D,
    ) -> Option<DocumentRect> {
        let parent = self.parent_context(node.id())?.0;
        world_bounds_node(node, parent.then(change)).ok()
    }

    pub fn world_endpoints(&self, id: NodeId) -> Option<[DocumentPoint; 2]> {
        let node = self.node(id)?;
        let (parent, locked) = self.parent_context(id)?;
        if locked || node.meta().locked {
            return None;
        }
        let line = match node.kind() {
            NodeKind::Line(line) => line,
            NodeKind::Arrow(arrow) => &arrow.line,
            _ => return None,
        };
        let world = node.meta().transform.then(parent);
        Some([world.apply(line.start), world.apply(line.end)])
    }

    pub fn move_endpoint(
        &self,
        id: NodeId,
        start: bool,
        point: DocumentPoint,
    ) -> Option<EditCommand> {
        let old = self.node(id)?;
        let (parent, locked) = self.parent_context(id)?;
        if locked || old.meta().locked {
            return None;
        }
        let local = old.meta().transform.then(parent).inverse()?.apply(point);
        let mut after = old.clone();
        let line = match after.kind_mut() {
            NodeKind::Line(line) => line,
            NodeKind::Arrow(a) => &mut a.line,
            _ => return None,
        };
        if start {
            line.start = local;
        } else {
            line.end = local;
        }
        if line.start == line.end {
            return None;
        }
        (old != &after).then(|| EditCommand::Replace {
            id,
            before: old.clone(),
            after,
        })
    }
    /// Fully enclosed, visible and unlocked leaves in scene traversal order.
    pub fn enclosed_nodes(&self, bounds: DocumentRect) -> BTreeSet<NodeId> {
        fn collect(
            nodes: &[Node],
            parent: Transform2D,
            bounds: DocumentRect,
            crop: DocumentRect,
            out: &mut BTreeSet<NodeId>,
        ) {
            for node in nodes {
                if !node.meta().visible || node.meta().locked {
                    continue;
                }
                let world = node.meta().transform.then(parent);
                if let NodeKind::Group(group) = node.kind() {
                    collect(group.children(), world, bounds, crop, out);
                } else if let Ok(projected) = crate::model::world_bounds_node(node, parent) {
                    if let Ok(visible) = DocumentRect::from_edges(
                        projected.left().max(crop.left()),
                        projected.top().max(crop.top()),
                        projected.right().min(crop.right()),
                        projected.bottom().min(crop.bottom()),
                    ) && bounds.contains_rect(visible)
                    {
                        out.insert(node.id());
                    }
                }
            }
        }
        let mut result = BTreeSet::new();
        collect(
            self.nodes(),
            Transform2D::IDENTITY,
            bounds,
            self.crop(),
            &mut result,
        );
        result
    }
    /// Map the coordinate system containing this node to the document.
    fn parent_context(&self, id: NodeId) -> Option<(Transform2D, bool)> {
        fn visit(
            nodes: &[Node],
            id: NodeId,
            parent: Transform2D,
            locked: bool,
        ) -> Option<(Transform2D, bool)> {
            for node in nodes {
                if node.id() == id {
                    return Some((parent, locked));
                }
                if let NodeKind::Group(group) = node.kind()
                    && let Some(found) = visit(
                        group.children(),
                        id,
                        node.meta().transform.then(parent),
                        locked || node.meta().locked,
                    )
                {
                    return Some(found);
                }
            }
            None
        }
        visit(self.nodes(), id, Transform2D::IDENTITY, false)
    }

    pub fn layer_flag_command(&self, id: NodeId, lock: bool) -> Option<EditCommand> {
        let node = self.node(id)?;
        if self.parent_context(id)?.1 || (!lock && has_lock(node)) {
            return None;
        }
        let mut after = node.clone();
        if lock {
            after.meta_mut().locked = !node.meta().locked;
        } else {
            after.meta_mut().visible = !node.meta().visible;
        }
        Some(EditCommand::Replace {
            id,
            before: node.clone(),
            after,
        })
    }

    /// Keep selected ancestors as a unit and exclude protected subtrees.
    fn editable_roots(&self, ids: &BTreeSet<NodeId>) -> Vec<NodeId> {
        fn collect(nodes: &[Node], ids: &BTreeSet<NodeId>, out: &mut Vec<NodeId>) {
            for node in nodes {
                if node.meta().locked {
                    continue;
                }
                if ids.contains(&node.id()) {
                    if !has_lock(node) {
                        out.push(node.id());
                    }
                } else if let NodeKind::Group(group) = node.kind() {
                    collect(group.children(), ids, out);
                }
            }
        }
        let mut out = Vec::new();
        collect(self.nodes(), ids, &mut out);
        out
    }

    fn world_edit(&self, id: NodeId, matrix: Transform2D) -> Option<EditCommand> {
        let node = self.node(id)?;
        let parent = self.parent_context(id)?.0;
        let next = node
            .meta()
            .transform
            .then(parent)
            .then(matrix)
            .then(parent.inverse()?);
        let mut after = node.clone();
        after.meta_mut().transform = next;
        (after != *node).then(|| EditCommand::Replace {
            id,
            before: node.clone(),
            after,
        })
    }

    pub fn transform_selection(
        &self,
        ids: &BTreeSet<NodeId>,
        world: Transform2D,
    ) -> Option<EditCommand> {
        if world == Transform2D::IDENTITY {
            return None;
        }
        batch(
            self.editable_roots(ids)
                .into_iter()
                .filter_map(|id| self.world_edit(id, world))
                .collect(),
        )
    }

    /// Resize one axis to a measured selection size, keeping its top-left corner fixed.
    pub fn resize_selection_transform(
        &self,
        ids: &BTreeSet<NodeId>,
        adjust_width: bool,
        size: f64,
    ) -> Option<Transform2D> {
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        let roots = self
            .editable_roots(ids)
            .into_iter()
            .map(|id| Some((self.node(id)?, self.parent_context(id)?.0)))
            .collect::<Option<Vec<_>>>()?;
        let bounds_at = |change| {
            let bounds = roots
                .iter()
                .map(|(node, parent)| world_bounds_node(node, parent.then(change)))
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            union_bounds(bounds.into_iter())
        };
        let initial = bounds_at(Transform2D::IDENTITY)?;
        let dimension = |bounds: DocumentRect| {
            if adjust_width {
                bounds.size().width()
            } else {
                bounds.size().height()
            }
        };
        let measure = |scale| {
            let (sx, sy) = if adjust_width {
                (scale, 1.0)
            } else {
                (1.0, scale)
            };
            let change = Transform2D::new(sx, 0.0, 0.0, sy, 0.0, 0.0).ok()?;
            Some((change, bounds_at(change)?))
        };
        let tolerance = 1e-9 * size.max(1.0);
        let anchored = |(change, bounds): (Transform2D, DocumentRect)| {
            let offset = Transform2D::translation(
                initial.left() - bounds.left(),
                initial.top() - bounds.top(),
            )
            .ok()?;
            Some(change.then(offset))
        };
        let guess = (size / dimension(initial)).max(1e-10);
        let first = measure(guess)?;
        let measured = dimension(first.1);
        if (measured - size).abs() <= tolerance {
            return anchored(first);
        }

        // Stroke and arrowhead extents do not scale with endpoints. Find the scale from
        // measured bounds so the entered size includes those fixed extents.
        let mut lower = 0.0;
        let mut upper = guess;
        if measured < size {
            lower = guess;
            loop {
                upper *= 2.0;
                if upper > 1e12 {
                    return None;
                }
                if dimension(measure(upper)?.1) >= size {
                    break;
                }
            }
        }
        for _ in 0..52 {
            let scale = lower.midpoint(upper);
            let candidate = measure(scale)?;
            let measured = dimension(candidate.1);
            if (measured - size).abs() <= tolerance {
                return anchored(candidate);
            }
            if measured < size {
                lower = scale;
            } else {
                upper = scale;
            }
        }
        None
    }

    pub fn duplicate_selection(
        &self,
        ids: &BTreeSet<NodeId>,
        offset: (f64, f64),
    ) -> Option<(EditCommand, Vec<NodeId>)> {
        let world = Transform2D::translation(offset.0, offset.1).ok()?;
        let mut edits = Vec::new();
        let mut copies = Vec::new();
        let mut siblings: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for id in self.editable_roots(ids) {
            let (loc, original) = locate_node(self, id)?;
            siblings
                .entry(loc.parent)
                .or_default()
                .push((loc.index, original));
        }
        for (parent_id, members) in siblings {
            let top = members.last()?.0 + 1;
            for (offset, (_, original)) in members.into_iter().enumerate() {
                let parent = self.parent_context(original.id())?.0;
                let mut node = copy_node(original);
                node.meta_mut().transform = original
                    .meta()
                    .transform
                    .then(parent)
                    .then(world)
                    .then(parent.inverse()?);
                copies.push(node.id());
                edits.push(EditCommand::Insert {
                    location: NodeLocation {
                        parent: parent_id,
                        index: top + offset,
                    },
                    node,
                });
            }
        }
        Some((batch(edits)?, copies))
    }

    pub fn group_selection(&self, ids: &BTreeSet<NodeId>) -> Option<(EditCommand, NodeId)> {
        let members = self.editable_roots(ids);
        if members.len() < 2 || members.len() != ids.len() {
            return None;
        }
        let id = NodeId::new();
        let group = group_command(self, &members, id).ok()?;
        let EditCommand::Group {
            parent,
            members: placed,
            group_index,
            ..
        } = &group
        else {
            return None;
        };
        let to = placed.last()?.index + 1 - placed.len();
        let command = if to == *group_index {
            group
        } else {
            let reorder = EditCommand::Reorder {
                parent: *parent,
                from: *group_index,
                to,
            };
            EditCommand::Batch {
                commands: vec![group, reorder],
            }
        };
        Some((command, id))
    }

    pub fn can_ungroup_object(&self, id: NodeId) -> bool {
        self.can_edit_object(id)
            && self.node(id).is_some_and(|node| {
                matches!(node.kind(), NodeKind::Group(_))
                    && node.meta().visible
                    && node.meta().opacity.get() >= 1.0
                    && node.meta().blend_mode == BlendMode::Normal
            })
    }
    pub fn ungroup_selection(&self, id: NodeId) -> Option<(EditCommand, Vec<NodeId>)> {
        if !self.can_ungroup_object(id) {
            return None;
        }
        let node = self.node(id)?;
        let NodeKind::Group(group) = node.kind() else {
            return None;
        };
        let ids = group.children().iter().map(Node::id).collect();
        let mut edits = vec![ungroup_command(self, id).ok()?];
        if node.meta().transform != Transform2D::IDENTITY {
            for child in group.children() {
                let mut after = child.clone();
                after.meta_mut().transform = child.meta().transform.then(node.meta().transform);
                edits.push(EditCommand::Replace {
                    id: child.id(),
                    before: child.clone(),
                    after,
                });
            }
        }
        Some((batch(edits)?, ids))
    }

    pub fn reorder_selection(
        &self,
        ids: &BTreeSet<NodeId>,
        direction: StackMove,
    ) -> Option<EditCommand> {
        let roots = self.editable_roots(ids);
        let parent = locate_node(self, *roots.first()?)?.0.parent;
        if roots.len() != ids.len()
            || roots
                .iter()
                .any(|id| locate_node(self, *id).is_none_or(|(loc, _)| loc.parent != parent))
        {
            return None;
        }
        let list = list_ref(self, parent).ok()?;
        let original: Vec<_> = list.iter().map(Node::id).collect();
        let mut order = original;
        let forward = matches!(direction, StackMove::Forward | StackMove::Front);
        let mut edits = Vec::new();
        for n in 0..roots.len() {
            let ordinal = if forward { roots.len() - 1 - n } else { n };
            let from = order.iter().position(|id| *id == roots[ordinal])?;
            let to = match direction {
                StackMove::Front => order.len() - 1 - n,
                StackMove::Back => n,
                StackMove::Backward => from.saturating_sub(1),
                StackMove::Forward => (from + 1).min(order.len() - 1),
            };
            if from == to
                || (matches!(direction, StackMove::Forward | StackMove::Backward)
                    && ids.contains(&order[to]))
            {
                continue;
            }
            let item = order.remove(from);
            order.insert(to, item);
            edits.push(EditCommand::Reorder { parent, from, to });
        }
        batch(edits)
    }

    fn layout_intervals(
        &self,
        ids: &BTreeSet<NodeId>,
        vertical: bool,
    ) -> Option<Vec<(NodeId, f64, f64)>> {
        let mut intervals = self
            .editable_roots(ids)
            .into_iter()
            .map(|id| {
                let bounds = self.world_bounds(id).ok()?;
                let edges = if vertical {
                    (bounds.top(), bounds.bottom())
                } else {
                    (bounds.left(), bounds.right())
                };
                Some((id, edges.0, edges.1))
            })
            .collect::<Option<Vec<_>>>()?;
        intervals.sort_by(|a, b| a.1.total_cmp(&b.1));
        Some(intervals)
    }

    pub fn can_distribute(&self, ids: &BTreeSet<NodeId>, vertical: bool) -> bool {
        self.layout_intervals(ids, vertical)
            .is_some_and(|items| distribution_gap(&items).is_some())
    }

    pub fn arrange_selection(
        &self,
        ids: &BTreeSet<NodeId>,
        action: Arrange,
    ) -> Option<EditCommand> {
        let is_space = matches!(action, Arrange::SpaceX | Arrange::SpaceY);
        let vertical = matches!(
            action,
            Arrange::Top | Arrange::CenterY | Arrange::Bottom | Arrange::SpaceY
        );
        let items = self.layout_intervals(ids, vertical)?;
        if items.len() < 2 {
            return None;
        }
        let lo = items.first()?.1;
        let hi = items
            .iter()
            .map(|item| item.2)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut next = lo;
        let gap = if is_space {
            distribution_gap(&items)?
        } else {
            0.0
        };
        let mut edits = Vec::new();
        for (id, a, b) in items {
            let delta = match action {
                Arrange::Left | Arrange::Top => lo - a,
                Arrange::CenterX | Arrange::CenterY => (lo + hi - a - b) * 0.5,
                Arrange::Right | Arrange::Bottom => hi - b,
                Arrange::SpaceX | Arrange::SpaceY => {
                    let d = next - a;
                    next += b - a + gap;
                    d
                }
            };
            if delta.abs() <= 1e-9 {
                continue;
            }
            let (dx, dy) = if vertical { (0.0, delta) } else { (delta, 0.0) };
            edits.push(self.world_edit(id, Transform2D::translation(dx, dy).ok()?)?);
        }
        batch(edits)
    }
}
