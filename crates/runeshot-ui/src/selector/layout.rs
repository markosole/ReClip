//! Deterministic physical-pixel to monitor-local-DIP placement.

use super::state::{MonitorLayout, SelectorPhysicalPoint, SelectorPhysicalRect};
use super::ui_scalar;

pub const TOOLBAR_WIDTH_DIP: f32 = 368.0;
pub const TOOLBAR_HEIGHT_DIP: f32 = 48.0;
pub const TOOLBAR_MARGIN_DIP: f32 = 12.0;
pub const CONTEXT_WIDTH_DIP: f32 = 104.0;
pub const CONTEXT_HEIGHT_DIP: f32 = 40.0;
pub const BADGE_WIDTH_DIP: f32 = 112.0;
pub const BADGE_HEIGHT_DIP: f32 = 26.0;
pub const HANDLE_VISUAL_DIP: f32 = 4.0;
pub const HANDLE_HIT_DIP: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DipRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl DipRect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn contains(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn overlap_area(self, other: Self) -> f32 {
        let width = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let height = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        width * height
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Corner {
    NorthWest,
    NorthEast,
    SouthEast,
    SouthWest,
}

impl Corner {
    pub const ALL: [Self; 4] = [
        Self::NorthWest,
        Self::NorthEast,
        Self::SouthEast,
        Self::SouthWest,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::NorthWest => "North-west resize handle",
            Self::NorthEast => "North-east resize handle",
            Self::SouthEast => "South-east resize handle",
            Self::SouthWest => "South-west resize handle",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::NorthWest => "selector-handle-north-west",
            Self::NorthEast => "selector-handle-north-east",
            Self::SouthEast => "selector-handle-south-east",
            Self::SouthWest => "selector-handle-south-west",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandleLayout {
    pub corner: Corner,
    pub visual: DipRect,
    pub hit: DipRect,
}

pub fn monitor_local_rect(monitor: &MonitorLayout, rect: SelectorPhysicalRect) -> Option<DipRect> {
    let clipped = monitor.bounds.intersection(rect)?;
    Some(DipRect::new(
        ui_scalar((f64::from(clipped.x) - f64::from(monitor.bounds.x)) / monitor.scale),
        ui_scalar((f64::from(clipped.y) - f64::from(monitor.bounds.y)) / monitor.scale),
        ui_scalar(f64::from(clipped.width) / monitor.scale),
        ui_scalar(f64::from(clipped.height) / monitor.scale),
    ))
}

pub fn local_work_area(monitor: &MonitorLayout) -> DipRect {
    DipRect::new(
        ui_scalar((f64::from(monitor.work_area.x) - f64::from(monitor.bounds.x)) / monitor.scale),
        ui_scalar((f64::from(monitor.work_area.y) - f64::from(monitor.bounds.y)) / monitor.scale),
        ui_scalar(f64::from(monitor.work_area.width) / monitor.scale),
        ui_scalar(f64::from(monitor.work_area.height) / monitor.scale),
    )
}

pub fn toolbar_rect(
    monitor: &MonitorLayout,
    selection: Option<SelectorPhysicalRect>,
    pointer: SelectorPhysicalPoint,
) -> DipRect {
    let work = local_work_area(monitor);
    let selection = selection.and_then(|rect| monitor_local_rect(monitor, rect));
    let centered_x = work.x + (work.width - TOOLBAR_WIDTH_DIP) / 2.0;
    let candidates = [
        DipRect::new(
            centered_x,
            work.y + TOOLBAR_MARGIN_DIP,
            TOOLBAR_WIDTH_DIP,
            TOOLBAR_HEIGHT_DIP,
        ),
        DipRect::new(
            centered_x,
            work.bottom() - TOOLBAR_MARGIN_DIP - TOOLBAR_HEIGHT_DIP,
            TOOLBAR_WIDTH_DIP,
            TOOLBAR_HEIGHT_DIP,
        ),
        selection.map_or(DipRect::default(), |selection| {
            DipRect::new(
                centered_x,
                selection.y - TOOLBAR_MARGIN_DIP - TOOLBAR_HEIGHT_DIP,
                TOOLBAR_WIDTH_DIP,
                TOOLBAR_HEIGHT_DIP,
            )
        }),
        selection.map_or(DipRect::default(), |selection| {
            DipRect::new(
                centered_x,
                selection.bottom() + TOOLBAR_MARGIN_DIP,
                TOOLBAR_WIDTH_DIP,
                TOOLBAR_HEIGHT_DIP,
            )
        }),
    ];
    let pointer = pointer_avoidance(monitor, pointer);
    choose_placement(work, &[selection], &[Some(pointer)], candidates)
}

pub fn context_rect(
    monitor: &MonitorLayout,
    selection: SelectorPhysicalRect,
    pointer: SelectorPhysicalPoint,
    toolbar: DipRect,
) -> Option<DipRect> {
    let work = local_work_area(monitor);
    let selection = monitor_local_rect(monitor, selection)?;
    let candidates = [
        DipRect::new(
            selection.right() - CONTEXT_WIDTH_DIP,
            selection.bottom() + TOOLBAR_MARGIN_DIP,
            CONTEXT_WIDTH_DIP,
            CONTEXT_HEIGHT_DIP,
        ),
        DipRect::new(
            selection.right() - CONTEXT_WIDTH_DIP,
            selection.y - TOOLBAR_MARGIN_DIP - CONTEXT_HEIGHT_DIP,
            CONTEXT_WIDTH_DIP,
            CONTEXT_HEIGHT_DIP,
        ),
        DipRect::new(
            selection.x - TOOLBAR_MARGIN_DIP - CONTEXT_WIDTH_DIP,
            selection.y,
            CONTEXT_WIDTH_DIP,
            CONTEXT_HEIGHT_DIP,
        ),
        DipRect::new(
            selection.right() + TOOLBAR_MARGIN_DIP,
            selection.y,
            CONTEXT_WIDTH_DIP,
            CONTEXT_HEIGHT_DIP,
        ),
    ];
    let pointer = pointer_avoidance(monitor, pointer);
    Some(choose_placement(
        work,
        &[Some(selection)],
        &[Some(pointer), Some(toolbar)],
        candidates,
    ))
}

pub fn badge_rect(
    monitor: &MonitorLayout,
    selection: SelectorPhysicalRect,
    pointer: SelectorPhysicalPoint,
    toolbar: DipRect,
    context: Option<DipRect>,
) -> Option<DipRect> {
    let work = local_work_area(monitor);
    let selection = monitor_local_rect(monitor, selection)?;
    let pointer_x = ui_scalar((f64::from(pointer.x) - f64::from(monitor.bounds.x)) / monitor.scale);
    let pointer_y = ui_scalar((f64::from(pointer.y) - f64::from(monitor.bounds.y)) / monitor.scale);
    let candidates = [
        DipRect::new(
            pointer_x + 14.0,
            pointer_y + 14.0,
            BADGE_WIDTH_DIP,
            BADGE_HEIGHT_DIP,
        ),
        DipRect::new(
            pointer_x - BADGE_WIDTH_DIP - 14.0,
            pointer_y + 14.0,
            BADGE_WIDTH_DIP,
            BADGE_HEIGHT_DIP,
        ),
        DipRect::new(
            selection.x,
            selection.y - BADGE_HEIGHT_DIP - 8.0,
            BADGE_WIDTH_DIP,
            BADGE_HEIGHT_DIP,
        ),
        DipRect::new(
            selection.x,
            selection.bottom() + 8.0,
            BADGE_WIDTH_DIP,
            BADGE_HEIGHT_DIP,
        ),
    ];
    let pointer = pointer_avoidance(monitor, pointer);
    choose_optional_placement(work, &[Some(pointer), Some(toolbar), context], candidates)
}

/// Returns whether this monitor owns the physical pixel represented by a selection corner.
/// Right/bottom corners use the last included pixel because selector rectangles are half-open.
pub fn monitor_owns_corner(
    monitor: &MonitorLayout,
    selection: SelectorPhysicalRect,
    corner: Corner,
) -> bool {
    let right = i32::try_from(selection.right() - 1).unwrap_or(i32::MAX);
    let bottom = i32::try_from(selection.bottom() - 1).unwrap_or(i32::MAX);
    let point = match corner {
        Corner::NorthWest => SelectorPhysicalPoint::new(selection.x, selection.y),
        Corner::NorthEast => SelectorPhysicalPoint::new(right, selection.y),
        Corner::SouthEast => SelectorPhysicalPoint::new(right, bottom),
        Corner::SouthWest => SelectorPhysicalPoint::new(selection.x, bottom),
    };
    monitor.bounds.contains(point)
}

/// Elects one monitor for selection metadata and contextual controls.
pub fn selection_control_monitor_id(
    monitors: &[MonitorLayout],
    selection: SelectorPhysicalRect,
    pointer: SelectorPhysicalPoint,
) -> Option<u64> {
    monitors
        .iter()
        .find(|monitor| {
            monitor.bounds.contains(pointer) && monitor.bounds.intersection(selection).is_some()
        })
        .or_else(|| {
            monitors.iter().max_by_key(|monitor| {
                monitor
                    .bounds
                    .intersection(selection)
                    .map_or(0, |rect| u64::from(rect.width) * u64::from(rect.height))
            })
        })
        .map(|monitor| monitor.id)
}

pub fn handle_layouts(selection: DipRect) -> [HandleLayout; 4] {
    Corner::ALL.map(|corner| {
        let (x, y) = match corner {
            Corner::NorthWest => (selection.x, selection.y),
            Corner::NorthEast => (selection.right(), selection.y),
            Corner::SouthEast => (selection.right(), selection.bottom()),
            Corner::SouthWest => (selection.x, selection.bottom()),
        };
        HandleLayout {
            corner,
            visual: DipRect::new(
                x - HANDLE_VISUAL_DIP / 2.0,
                y - HANDLE_VISUAL_DIP / 2.0,
                HANDLE_VISUAL_DIP,
                HANDLE_VISUAL_DIP,
            ),
            hit: DipRect::new(
                x - HANDLE_HIT_DIP / 2.0,
                y - HANDLE_HIT_DIP / 2.0,
                HANDLE_HIT_DIP,
                HANDLE_HIT_DIP,
            ),
        }
    })
}

fn choose_placement(
    work: DipRect,
    soft_avoid: &[Option<DipRect>],
    hard_avoid: &[Option<DipRect>],
    candidates: [DipRect; 4],
) -> DipRect {
    let clamped = candidates.map(|candidate| clamp(candidate, work));
    let avoids_all = |candidate: DipRect| {
        soft_avoid
            .iter()
            .chain(hard_avoid)
            .flatten()
            .all(|avoid| !candidate.overlaps(*avoid))
    };
    let avoids_hard = |candidate: DipRect| {
        hard_avoid
            .iter()
            .flatten()
            .all(|avoid| !candidate.overlaps(*avoid))
    };
    clamped
        .iter()
        .copied()
        .find(|candidate| avoids_all(*candidate))
        .or_else(|| scan_placement(work, clamped[0], avoids_all))
        .or_else(|| {
            clamped
                .iter()
                .copied()
                .find(|candidate| avoids_hard(*candidate))
        })
        .or_else(|| scan_placement(work, clamped[0], avoids_hard))
        .unwrap_or_else(|| {
            clamped
                .into_iter()
                .min_by(|left, right| {
                    let left_area = hard_avoid
                        .iter()
                        .flatten()
                        .map(|avoid| left.overlap_area(*avoid))
                        .sum::<f32>();
                    let right_area = hard_avoid
                        .iter()
                        .flatten()
                        .map(|avoid| right.overlap_area(*avoid))
                        .sum::<f32>();
                    left_area.total_cmp(&right_area)
                })
                .expect("fixed candidate list is non-empty")
        })
}

fn scan_placement(
    work: DipRect,
    size: DipRect,
    accepts: impl Fn(DipRect) -> bool,
) -> Option<DipRect> {
    let mut y = work.y;
    let max_y = work.bottom() - size.height;
    while y <= max_y {
        let mut x = work.x;
        let max_x = work.right() - size.width;
        while x <= max_x {
            let candidate = DipRect::new(x, y, size.width, size.height);
            if accepts(candidate) {
                return Some(candidate);
            }
            x += 8.0;
        }
        y += 8.0;
    }
    None
}

/// Optional metadata is omitted when every clamped candidate collides with a control or pointer.
/// Returning an overlapping badge makes the primary capture actions harder to use.
fn choose_optional_placement(
    work: DipRect,
    avoid: &[Option<DipRect>],
    candidates: [DipRect; 4],
) -> Option<DipRect> {
    candidates
        .map(|candidate| clamp(candidate, work))
        .into_iter()
        .find(|candidate| {
            avoid
                .iter()
                .flatten()
                .all(|avoid| !candidate.overlaps(*avoid))
        })
}

fn pointer_avoidance(monitor: &MonitorLayout, pointer: SelectorPhysicalPoint) -> DipRect {
    let x = ui_scalar((f64::from(pointer.x) - f64::from(monitor.bounds.x)) / monitor.scale);
    let y = ui_scalar((f64::from(pointer.y) - f64::from(monitor.bounds.y)) / monitor.scale);
    DipRect::new(x - 16.0, y - 16.0, 32.0, 32.0)
}

fn clamp(mut rect: DipRect, work: DipRect) -> DipRect {
    rect.width = rect.width.min(work.width);
    rect.height = rect.height.min(work.height);
    rect.x = rect.x.clamp(work.x, work.right() - rect.width);
    rect.y = rect.y.clamp(work.y, work.bottom() - rect.height);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(
        bounds: SelectorPhysicalRect,
        work_area: SelectorPhysicalRect,
        scale: f64,
    ) -> MonitorLayout {
        MonitorLayout::new(1, "Portrait", bounds, work_area, scale).unwrap()
    }

    #[test]
    fn top_center_uses_work_area_and_dpi() {
        let monitor = monitor(
            SelectorPhysicalRect::new(-2160, -1821, 2160, 3840).unwrap(),
            SelectorPhysicalRect::new(-2160, -1781, 2160, 3800).unwrap(),
            1.5,
        );
        let work = local_work_area(&monitor);
        let toolbar = toolbar_rect(&monitor, None, SelectorPhysicalPoint::new(-1000, 0));
        assert!(work.contains(toolbar));
        assert_eq!(toolbar.y, work.y + TOOLBAR_MARGIN_DIP);
        assert_eq!(toolbar.x, work.x + (work.width - TOOLBAR_WIDTH_DIP) / 2.0);
    }

    #[test]
    fn toolbar_stays_inside_required_scale_factors() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let bounds = SelectorPhysicalRect::new(-2560, -1440, 2560, 1440).unwrap();
            let work = SelectorPhysicalRect::new(-2560, -1400, 2520, 1400).unwrap();
            let monitor = monitor(bounds, work, scale);
            let toolbar = toolbar_rect(
                &monitor,
                Some(SelectorPhysicalRect::new(-2500, -1400, 2400, 120).unwrap()),
                SelectorPhysicalPoint::new(-1280, -700),
            );
            assert!(
                local_work_area(&monitor).contains(toolbar),
                "toolbar escaped the work area at {scale}×"
            );
        }
    }

    #[test]
    fn toolbar_flips_away_from_top_selection() {
        let bounds = SelectorPhysicalRect::new(0, 0, 1920, 1080).unwrap();
        let monitor = monitor(bounds, bounds, 1.0);
        let selection = SelectorPhysicalRect::new(100, 0, 1720, 100).unwrap();
        let toolbar = toolbar_rect(
            &monitor,
            Some(selection),
            SelectorPhysicalPoint::new(960, 540),
        );
        let local_selection = monitor_local_rect(&monitor, selection).unwrap();
        assert!(!toolbar.overlaps(local_selection));
        assert!(local_work_area(&monitor).contains(toolbar));
    }

    #[test]
    fn every_context_candidate_is_clamped_for_taskbar_edges() {
        for work_area in [
            SelectorPhysicalRect::new(40, 0, 1880, 1080).unwrap(),
            SelectorPhysicalRect::new(0, 40, 1920, 1040).unwrap(),
            SelectorPhysicalRect::new(0, 0, 1880, 1080).unwrap(),
            SelectorPhysicalRect::new(0, 0, 1920, 1040).unwrap(),
        ] {
            let bounds = SelectorPhysicalRect::new(0, 0, 1920, 1080).unwrap();
            let monitor = monitor(bounds, work_area, 1.0);
            for selection in [
                SelectorPhysicalRect::new(0, 0, 30, 30).unwrap(),
                SelectorPhysicalRect::new(1890, 0, 30, 30).unwrap(),
                SelectorPhysicalRect::new(0, 1050, 30, 30).unwrap(),
                SelectorPhysicalRect::new(1890, 1050, 30, 30).unwrap(),
            ] {
                let toolbar = toolbar_rect(
                    &monitor,
                    Some(selection),
                    SelectorPhysicalPoint::new(960, 540),
                );
                let context = context_rect(
                    &monitor,
                    selection,
                    SelectorPhysicalPoint::new(960, 540),
                    toolbar,
                )
                .unwrap();
                assert!(local_work_area(&monitor).contains(context));
            }
        }
    }

    #[test]
    fn mixed_dpi_fragments_meet_in_physical_space() {
        let left_bounds = SelectorPhysicalRect::new(-1200, 0, 1200, 1920).unwrap();
        let right_bounds = SelectorPhysicalRect::new(0, 0, 1920, 1080).unwrap();
        let left = monitor(left_bounds, left_bounds, 1.5);
        let right = monitor(right_bounds, right_bounds, 1.0);
        let selection = SelectorPhysicalRect::new(-300, 100, 700, 400).unwrap();
        let left_fragment = monitor_local_rect(&left, selection).unwrap();
        let right_fragment = monitor_local_rect(&right, selection).unwrap();
        assert_eq!(left_fragment.width * 1.5, 300.0);
        assert_eq!(right_fragment.width, 400.0);
        assert_eq!(selection.width, 700);
    }

    #[test]
    fn visual_handles_are_small_but_hit_regions_are_touchable() {
        for handle in handle_layouts(DipRect::new(10.0, 20.0, 300.0, 200.0)) {
            assert_eq!(handle.visual.width, 4.0);
            assert_eq!(handle.visual.height, 4.0);
            assert_eq!(handle.hit.width, 12.0);
            assert_eq!(handle.hit.height, 12.0);
        }
    }

    #[test]
    fn badge_never_leaves_negative_origin_monitor_work_area() {
        let bounds = SelectorPhysicalRect::new(-2560, -1440, 2560, 1440).unwrap();
        let monitor = monitor(bounds, bounds, 1.25);
        for pointer in [
            SelectorPhysicalPoint::new(-2560, -1440),
            SelectorPhysicalPoint::new(-1, -1440),
            SelectorPhysicalPoint::new(-2560, -1),
            SelectorPhysicalPoint::new(-1, -1),
        ] {
            let badge = badge_rect(
                &monitor,
                SelectorPhysicalRect::new(-2550, -1430, 2540, 1420).unwrap(),
                pointer,
                toolbar_rect(&monitor, None, pointer),
                None,
            )
            .unwrap();
            assert!(local_work_area(&monitor).contains(badge));
        }
    }

    #[test]
    fn seam_selection_has_one_owner_per_corner_and_one_control_monitor() {
        let left_bounds = SelectorPhysicalRect::new(-1000, 0, 1000, 1000).unwrap();
        let right_bounds = SelectorPhysicalRect::new(0, 0, 1000, 1000).unwrap();
        let left = MonitorLayout::new(1, "Left", left_bounds, left_bounds, 1.0).unwrap();
        let right = MonitorLayout::new(2, "Right", right_bounds, right_bounds, 1.0).unwrap();
        let selection = SelectorPhysicalRect::new(-100, 100, 200, 300).unwrap();
        for corner in Corner::ALL {
            assert_ne!(
                monitor_owns_corner(&left, selection, corner),
                monitor_owns_corner(&right, selection, corner)
            );
        }
        assert_eq!(
            selection_control_monitor_id(
                &[left, right],
                selection,
                SelectorPhysicalPoint::new(20, 200)
            ),
            Some(2)
        );
    }

    #[test]
    fn near_fullscreen_controls_avoid_pointer_and_each_other() {
        let bounds = SelectorPhysicalRect::new(0, 0, 430, 700).unwrap();
        let monitor = monitor(bounds, bounds, 1.0);
        let selection = SelectorPhysicalRect::new(2, 2, 426, 696).unwrap();
        let pointer = SelectorPhysicalPoint::new(215, 350);
        let toolbar = toolbar_rect(&monitor, Some(selection), pointer);
        let context = context_rect(&monitor, selection, pointer, toolbar).unwrap();
        let pointer_box = pointer_avoidance(&monitor, pointer);
        assert!(!toolbar.overlaps(pointer_box));
        assert!(!context.overlaps(pointer_box));
        assert!(!context.overlaps(toolbar));
    }

    #[test]
    fn tiny_top_left_selection_suppresses_colliding_badge() {
        let bounds = SelectorPhysicalRect::new(0, 0, 430, 700).unwrap();
        let monitor = monitor(bounds, bounds, 1.0);
        let selection = SelectorPhysicalRect::new(0, 0, 10, 10).unwrap();
        let pointer = SelectorPhysicalPoint::new(9, 9);
        let toolbar = toolbar_rect(&monitor, Some(selection), pointer);
        let context = context_rect(&monitor, selection, pointer, toolbar);
        let context = context.expect("430 by 700 work area has room for required actions");
        assert!(!context.overlaps(pointer_avoidance(&monitor, pointer)));
        assert!(!context.overlaps(toolbar));
        let badge = badge_rect(&monitor, selection, pointer, toolbar, Some(context));
        if let Some(badge) = badge {
            assert!(!badge.overlaps(pointer_avoidance(&monitor, pointer)));
            assert!(!badge.overlaps(toolbar));
            assert!(!badge.overlaps(context));
        }
    }
}
