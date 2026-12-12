use std::{collections::BTreeMap, ops::Range, sync::Arc};

use runeshot_domain::{DocumentPoint, DocumentRect};

use super::{Span, Sweep, brush::painted_spans};
use crate::{Document, Node, NodeId, NodeKind, StrokeSample, Transform2D};

const CHUNK: usize = 32;

#[derive(Debug)]
pub(super) struct Candidate {
    id: NodeId,
    path: Vec<usize>,
    pub(super) bounds: DocumentRect,
    pub(super) world: Transform2D,
    pub(super) editable: bool,
    chunks: Vec<DocumentRect>,
    mask_bounds: Vec<Option<DocumentRect>>,
}

impl Candidate {
    pub(super) fn node<'a>(&self, doc: &'a Document) -> Option<&'a Node> {
        let (&index, parents) = self.path.split_last()?;
        let mut nodes = doc.nodes();
        for &ancestor in parents {
            let NodeKind::Group(group) = nodes.get(ancestor)?.kind() else {
                return None;
            };
            nodes = group.children();
        }
        nodes.get(index).filter(|node| node.id() == self.id)
    }

    pub(super) fn samples<'a>(
        &self,
        node: &'a Node,
        region: [f64; 4],
    ) -> Option<&'a [StrokeSample]> {
        let (NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke)) = node.kind() else {
            return None;
        };
        let range = self.range(stroke.samples.len(), region);
        Some(&stroke.samples[range])
    }

    fn range(&self, len: usize, region: [f64; 4]) -> Range<usize> {
        if !overlaps(self.bounds, region) {
            return 0..0;
        }
        if self.chunks.is_empty() {
            return 0..len;
        }
        let mut matching = self
            .chunks
            .iter()
            .enumerate()
            .filter(|(_, bounds)| overlaps(**bounds, region));
        let Some((first, _)) = matching.next() else {
            return 0..0;
        };
        let last = matching.next_back().map_or(first, |(n, _)| n);
        (first * CHUNK).min(len)..((last + 1) * CHUNK + 1).min(len)
    }
}

fn overlaps(rect: DocumentRect, r: [f64; 4]) -> bool {
    rect.left() <= r[2] && rect.right() >= r[0] && rect.top() <= r[3] && rect.bottom() >= r[1]
}

#[derive(Debug, Default)]
struct Scene {
    entries: Vec<Candidate>,
    has_filters: bool,
    by_id: BTreeMap<NodeId, usize>,
}

impl Scene {
    fn collect(
        &mut self,
        nodes: &[Node],
        parent: Transform2D,
        path: &mut Vec<usize>,
        unlocked: bool,
    ) {
        for (index, node) in nodes.iter().enumerate() {
            let meta = node.meta();
            if !meta.visible
                || (meta.opacity.get() == 0.0
                    && !matches!(node.kind(), NodeKind::SecureRedaction(_)))
            {
                continue;
            }
            let world = meta.transform.then(parent);
            let editable = unlocked && !meta.locked;
            path.push(index);
            if let NodeKind::Group(group) = node.kind() {
                self.collect(group.children(), world, path, editable);
            } else if let Ok(bounds) = crate::model::world_bounds_node(node, parent) {
                // Square caps and stroked shape corners can project past the nominal bounds.
                let extra = match node.kind() {
                    NodeKind::Rectangle(s) if s.style.corner_radius == 0.0 => {
                        s.style.stroke.as_ref().map_or(0., |s| 2.0 * s.width)
                    }
                    NodeKind::Rectangle(s) | NodeKind::Ellipse(s) => {
                        s.style.stroke.as_ref().map_or(0., |s| s.width)
                    }
                    NodeKind::Line(line) => line.style.width,
                    NodeKind::Arrow(a) => a.line.style.width,
                    _ => 0.,
                };
                let bounds = DocumentRect::from_edges(
                    bounds.left() - extra,
                    bounds.top() - extra,
                    bounds.right() + extra,
                    bounds.bottom() + extra,
                )
                .unwrap_or(bounds);
                let bounds = match node.kind() {
                    NodeKind::Rectangle(shape) => shape
                        .rounded_border_bounds(world)
                        .ok()
                        .flatten()
                        .unwrap_or(bounds),
                    _ => bounds,
                };
                let mut chunks = Vec::new();
                if let NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) = node.kind()
                    && stroke.samples.len() > CHUNK + 1
                {
                    for first in (0..stroke.samples.len() - 1).step_by(CHUNK) {
                        let block =
                            &stroke.samples[first..(first + CHUNK + 1).min(stroke.samples.len())];
                        let rect = crate::model::bounds_for_points(
                            block.iter().map(|s| s.position()),
                            stroke.style.width * 0.5,
                        )
                        .expect("validated samples");
                        chunks.push(world.map_rect(rect));
                    }
                }
                self.by_id.insert(node.id(), self.entries.len());
                // For a handful of cuts it is cheaper to inspect their geometry directly.
                let mask_bounds = if node.erasures().len() >= 8 {
                    node.erasures()
                        .iter()
                        .map(|mask| {
                            let to_world = mask.local_to_brush.inverse()?.then(world);
                            let bounds = crate::model::bounds_for_points(
                                mask.segments.iter().flat_map(|pair| pair.iter().copied()),
                                mask.diameter * 0.5,
                            )?;
                            Some(to_world.map_rect(bounds))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                self.entries.push(Candidate {
                    id: node.id(),
                    path: path.clone(),
                    bounds,
                    world,
                    editable,
                    chunks,
                    mask_bounds,
                });
            }
            path.pop();
        }
    }
}

/// Painted bounds and overlapping stroke segments for one immutable document revision. Cheap
/// clones share the same index across hover, an eraser gesture and its tile compositor.
#[derive(Clone, Debug)]
pub struct EraserPickIndex(Arc<Scene>);

impl EraserPickIndex {
    pub fn new(document: &Document) -> Self {
        fn contains_filter(nodes: &[Node]) -> bool {
            nodes.iter().any(|n| {
                n.meta().visible
                    && match n.kind() {
                        NodeKind::Blur(_) | NodeKind::Pixelate(_) => true,
                        NodeKind::Group(g) => contains_filter(g.children()),
                        _ => false,
                    }
            })
        }
        let mut scene = Scene {
            has_filters: contains_filter(document.nodes()),
            ..Scene::default()
        };
        scene.collect(
            document.nodes(),
            Transform2D::IDENTITY,
            &mut Vec::new(),
            true,
        );
        Self(Arc::new(scene))
    }

    pub(super) fn has_filters(&self) -> bool {
        self.0.has_filters
    }

    pub(super) fn entries(&self) -> &[Candidate] {
        &self.0.entries
    }

    pub(super) fn stroke_range(
        &self,
        id: NodeId,
        len: usize,
        region: DocumentRect,
    ) -> Range<usize> {
        self.0.by_id.get(&id).map_or(0..len, |&i| {
            self.0.entries[i].range(
                len,
                [region.left(), region.top(), region.right(), region.bottom()],
            )
        })
    }

    pub(super) fn region_masks(&self, id: NodeId, r: DocumentRect) -> Option<Vec<usize>> {
        let bounds = &self.0.entries[*self.0.by_id.get(&id)?].mask_bounds;
        if bounds.is_empty() {
            return None;
        }
        let area = [r.left(), r.top(), r.right(), r.bottom()];
        Some(
            bounds
                .iter()
                .enumerate()
                .filter_map(|(i, b)| b.is_none_or(|b| overlaps(b, area)).then_some(i))
                .collect(),
        )
    }
    /// Pick the frontmost eligible painted object in the indexed revision.
    pub fn pick(&self, doc: &Document, point: DocumentPoint, tolerance: f64) -> Option<NodeId> {
        self.pick_in(doc, point, tolerance, doc.crop())
    }

    pub fn pick_in(
        &self,
        doc: &Document,
        point: DocumentPoint,
        tolerance: f64,
        bounds: DocumentRect,
    ) -> Option<NodeId> {
        if !tolerance.is_finite() || tolerance < 0.0 || !bounds.contains_point(point) {
            return None;
        }
        let region = [
            point.x() - tolerance,
            point.y() - tolerance,
            point.x() + tolerance,
            point.y() + tolerance,
        ];
        let sweep = Sweep::new(point, point);
        self.0.entries.iter().rev().find_map(|c| {
            if !c.editable || !overlaps(c.bounds, region) {
                return None;
            }
            let node = c.node(doc)?;
            let samples = c.samples(node, region);
            if samples.is_some_and(<[StrokeSample]>::is_empty) {
                return None;
            }
            let mut hit = false;
            painted_spans(
                (node, samples),
                c.world,
                &sweep,
                tolerance,
                Span::FULL,
                bounds,
                &mut |_| hit = true,
            );
            hit.then_some(node.id())
        })
    }
}
