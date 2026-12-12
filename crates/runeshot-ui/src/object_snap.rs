use std::collections::BTreeSet;

use runeshot_app::SnapPreferences;
use runeshot_editor::{Node, NodeId, NodeKind, Transform2D};

use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_snapping_overrides_geometry_and_does_not_depend_on_zoom_tolerance() {
        let mut policy = SnapPreferences::default();
        let targets = [10.0, 30.0, 40.0];
        assert_eq!(axis_snap(38.0, &targets, 4.0, &policy), (40.0, Some(40.0)));
        assert_eq!(axis_snap(21.7, &targets, 4.0, &policy), (22.0, None));
        policy.pixels = false;
        assert_eq!(axis_snap(21.7, &targets, 4.0, &policy), (21.7, None));
        policy.grid = true;
        assert_eq!(axis_snap(21.7, &targets, 0.1, &policy), (24.0, Some(24.0)));
        assert_eq!(axis_snap(30.0, &targets, 4.0, &policy), (32.0, Some(32.0)));
    }
}

/// Sorted document-space guides can be reused across pointer samples and viewport zoom/pan.
#[derive(Debug)]
pub(super) struct Targets {
    token: DocumentOperationToken,
    excluded: BTreeSet<NodeId>,
    policy: SnapPreferences,
    x: Vec<f64>,
    y: Vec<f64>,
}

impl Targets {
    fn build(rt: &DocumentRuntime, excluded: &BTreeSet<NodeId>, policy: SnapPreferences) -> Self {
        let mut result = Self {
            token: rt.operation_token(),
            excluded: excluded.clone(),
            policy,
            x: vec![],
            y: vec![],
        };
        let doc = rt.editor().document();
        let mut x_intervals = Vec::new();
        let mut y_intervals = Vec::new();
        let crop = doc.crop();
        if result.policy.guides {
            for part in [0.0, 1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0] {
                result.x.push(crop.left() + part * crop.size().width());
                result.y.push(crop.top() + part * crop.size().height());
            }
        }
        if result.policy.bounds
            || result.policy.centers
            || result.policy.endpoints
            || result.policy.equal_spacing
        {
            result.visit(
                doc.nodes(),
                Transform2D::IDENTITY,
                &mut x_intervals,
                &mut y_intervals,
            );
        }
        if result.policy.equal_spacing {
            // A moving center can bisect a gap. A moving edge can also repeat that gap
            // beyond either neighbor, as when lining up a third callout.
            fn gaps(intervals: &mut [(f64, f64)], axis: &mut Vec<f64>) {
                intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut far = f64::NEG_INFINITY;
                let mut cluster_start = f64::INFINITY;
                for &(lo, hi) in intervals.iter() {
                    if far.is_finite() && lo > far {
                        let gap = lo - far;
                        axis.extend([(lo + far) / 2.0, cluster_start - gap, hi + gap]);
                        cluster_start = lo;
                    }
                    cluster_start = cluster_start.min(lo);
                    far = far.max(hi);
                }
            }
            gaps(&mut x_intervals, &mut result.x);
            gaps(&mut y_intervals, &mut result.y);
        }
        for axis in [&mut result.x, &mut result.y] {
            axis.sort_by(f64::total_cmp);
            axis.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        }
        result
    }

    fn visit(
        &mut self,
        nodes: &[Node],
        parent: Transform2D,
        xs: &mut Vec<(f64, f64)>,
        ys: &mut Vec<(f64, f64)>,
    ) {
        for node in nodes {
            if self.excluded.contains(&node.id()) || !node.meta().visible {
                continue;
            }
            let world = node.meta().transform.then(parent);
            if let NodeKind::Group(g) = node.kind() {
                self.visit(g.children(), world, xs, ys);
                continue;
            }
            if let Ok(local) = node.local_bounds() {
                let r = world.map_rect(local);
                if self.policy.bounds {
                    self.x.extend([r.left(), r.right()]);
                    self.y.extend([r.top(), r.bottom()]);
                }
                if self.policy.centers {
                    self.x.push(r.center().x());
                    self.y.push(r.center().y());
                }
                if self.policy.equal_spacing {
                    xs.push((r.left(), r.right()));
                    ys.push((r.top(), r.bottom()));
                }
            }
            if self.policy.endpoints {
                let line = match node.kind() {
                    NodeKind::Line(l) => Some(l),
                    NodeKind::Arrow(a) => Some(&a.line),
                    _ => None,
                };
                if let Some(line) = line {
                    for p in [line.start, line.end] {
                        let p = world.apply(p);
                        self.x.push(p.x());
                        self.y.push(p.y());
                    }
                }
            }
        }
    }
}

fn axis_snap(
    value: f64,
    axis: &[f64],
    tolerance: f64,
    policy: &SnapPreferences,
) -> (f64, Option<f64>) {
    if policy.grid {
        let target = (value / GRID_SPACING).round() * GRID_SPACING;
        return (target, Some(target));
    }
    let index = axis.partition_point(|v| *v < value);
    let best = [
        index.checked_sub(1).and_then(|i| axis.get(i)).copied(),
        axis.get(index).copied(),
    ]
    .into_iter()
    .flatten()
    .filter(|target| (*target - value).abs() <= tolerance)
    .min_by(|a, b| {
        (a - value)
            .abs()
            .total_cmp(&(b - value).abs())
            .then_with(|| a.total_cmp(b))
    });
    if let Some(target) = best {
        (target, Some(target))
    } else if policy.pixels {
        (value.round(), None)
    } else {
        (value, None)
    }
}

pub(super) const GRID_SPACING: f64 = 8.0;

impl State {
    pub(super) fn snap_annotation_point(
        &self,
        point: DocumentPoint,
        bypass: bool,
    ) -> DocumentPoint {
        let (point, guides) = self.snap_point_for(point, bypass, &BTreeSet::new());
        self.shape_guides.set(guides);
        point
    }
    pub(super) fn snap_point_for(
        &self,
        point: DocumentPoint,
        bypass: bool,
        excluded: &BTreeSet<NodeId>,
    ) -> (DocumentPoint, [Option<f64>; 2]) {
        let Some(rt) = self.document_runtime() else {
            return (point, [None, None]);
        };
        if bypass {
            return (point, [None, None]);
        }
        if self.snap.grid {
            let (x, gx) = axis_snap(point.x(), &[], 0.0, &self.snap);
            let (y, gy) = axis_snap(point.y(), &[], 0.0, &self.snap);
            return (DocumentPoint::new(x, y).unwrap_or(point), [gx, gy]);
        }
        let mut cache = self.snap_targets.borrow_mut();
        if cache.as_ref().is_none_or(|r| {
            r.token != rt.operation_token() || r.policy != self.snap || &r.excluded != excluded
        }) {
            *cache = Some(Targets::build(rt, excluded, self.snap.clone()));
        }
        let targets = cache.as_ref().expect("targets initialized");
        let tolerance = 5.0 / rt.view().canvas().dip_scale();
        let (x, gx) = axis_snap(point.x(), &targets.x, tolerance, &self.snap);
        let (y, gy) = axis_snap(point.y(), &targets.y, tolerance, &self.snap);
        (DocumentPoint::new(x, y).unwrap_or(point), [gx, gy])
    }
}
