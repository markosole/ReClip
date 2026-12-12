//! Lightweight selector surface: dimming, selection outline, badge, and precise handles.

use rune::tok::type_;
use rune::{Cursor, Drag, El, Phase, Tx, col, el, text};

use super::layout::{
    Corner, badge_rect, context_rect, handle_layouts, monitor_local_rect, monitor_owns_corner,
    selection_control_monitor_id, toolbar_rect,
};
use super::state::{SelectorPhase, SelectorPhysicalPoint, SelectorState, TargetMode};
use super::{Palette, inactive_placeholder, ui_scalar};

#[allow(clippy::too_many_lines)]
pub fn view(state: &SelectorState, _: &mut rune::Cx<SelectorState>) -> El {
    let Some(session_id) = state.session_id.filter(|_| state.is_active()) else {
        return inactive_placeholder("selector-surface-inactive");
    };
    let Some(monitor) = state.render_monitor() else {
        return inactive_placeholder("selector-surface-no-monitor");
    };
    let palette = Palette::for_state(state);
    let scale = monitor.scale;
    let origin = (monitor.bounds.x, monitor.bounds.y);
    let mut root = el()
        .key("selector-surface")
        .role("application")
        .label(format!("Capture selector on {}", monitor.label))
        .w_full()
        .h_full()
        .hit()
        .cursor(Cursor::Crosshair)
        .fill(rune::Color::TRANSPARENT)
        .on_press(move |state: &mut SelectorState| {
            if state.target_mode != TargetMode::Region {
                state.click_target(session_id);
            }
        })
        .on_drag(move |state: &mut SelectorState, drag, tx| {
            handle_surface_drag(state, session_id, origin, scale, drag, tx);
        });

    let selection = state.selection();
    let highlighted = selection.or_else(|| state.highlighted_target());
    if let Some(highlighted) = highlighted
        && let Some(local) = monitor_local_rect(monitor, highlighted)
    {
        root = root.child(dimming_outside(
            local,
            ui_scalar(f64::from(monitor.bounds.width) / monitor.scale),
            ui_scalar(f64::from(monitor.bounds.height) / monitor.scale),
            palette.dim,
        ));
        root = root.child(
            el().key("selector-selection")
                .role("group")
                .label(format!(
                    "Capture region {} by {} pixels",
                    highlighted.width, highlighted.height
                ))
                .absolute(local.x, local.y)
                .size(local.width, local.height)
                .fill(rune::Color::TRANSPARENT)
                .border(if state.high_contrast { 3.0 } else { 2.0 }, palette.outline),
        );
        let control_owner = selection.and_then(|selection| {
            selection_control_monitor_id(&state.monitors, selection, state.pointer)
        });
        let toolbar = toolbar_rect(monitor, selection, state.pointer);
        let context = selection.and_then(|selection| {
            (control_owner == Some(monitor.id))
                .then(|| context_rect(monitor, selection, state.pointer, toolbar))?
        });
        if let Some(selection) = selection
            && control_owner == Some(monitor.id)
            && let Some(badge) = badge_rect(monitor, selection, state.pointer, toolbar, context)
        {
            root = root.child(
                col()
                    .key("selector-dimensions")
                    .role("status")
                    .label(format!(
                        "Selection size {} by {} pixels",
                        selection.width, selection.height
                    ))
                    .absolute(badge.x, badge.y)
                    .size(badge.width, badge.height)
                    .center()
                    .radius(6.0)
                    .fill(palette.panel)
                    .border(1.0, palette.border)
                    .child(
                        text(format!("{} × {}", selection.width, selection.height))
                            .font(type_::LABEL)
                            .color(palette.text),
                    ),
            );
        }
        if let Some(selection) = selection
            && matches!(state.phase, SelectorPhase::AdjustingRegion { .. })
        {
            for handle in handle_layouts(local) {
                if !monitor_owns_corner(monitor, selection, handle.corner) {
                    continue;
                }
                let (resize_left, resize_top) = match handle.corner {
                    Corner::NorthWest => (true, true),
                    Corner::NorthEast => (false, true),
                    Corner::SouthEast => (false, false),
                    Corner::SouthWest => (true, false),
                };
                let key = handle.corner.key();
                let label = handle.corner.label();
                root = root.child(
                    el().key(key)
                        .role("button")
                        .label(label)
                        .focusable(true)
                        .absolute(handle.hit.x, handle.hit.y)
                        .size(handle.hit.width, handle.hit.height)
                        .cursor(Cursor::Move)
                        .child(
                            el().a11y_hidden()
                                .absolute(
                                    (handle.hit.width - handle.visual.width) / 2.0,
                                    (handle.hit.height - handle.visual.height) / 2.0,
                                )
                                .size(handle.visual.width, handle.visual.height)
                                .radius(handle.visual.width / 2.0)
                                .fill(palette.outline),
                        )
                        .on_drag(move |state: &mut SelectorState, drag, tx| {
                            tx.instant();
                            let dx = physical_i32(f64::from(drag.dx) * scale);
                            let dy = physical_i32(f64::from(drag.dy) * scale);
                            match drag.phase {
                                Phase::Down => {
                                    state.begin_resize_gesture(session_id, resize_left, resize_top);
                                }
                                Phase::Move => {
                                    state.update_resize_gesture(session_id, dx, dy);
                                }
                                Phase::Up => {
                                    if !drag.cancelled() {
                                        state.update_resize_gesture(session_id, dx, dy);
                                    }
                                    state.finish_resize_gesture(session_id, drag.cancelled());
                                }
                            }
                        }),
                );
            }
            if let Some(context) = context {
                root = root.child(
                    el().key("selector-context-placement")
                        .absolute(context.x, context.y)
                        .size(context.width, context.height)
                        .child(super::toolbar::context_view(state)),
                );
            }
        }
    } else {
        root = root.child(
            el().key("selector-full-dimming")
                .a11y_hidden()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(palette.dim),
        );
    }

    root
}

fn dimming_outside(local: super::layout::DipRect, width: f32, height: f32, dim: rune::Color) -> El {
    el().key("selector-outside-dimming")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(width, height)
        .child(
            el().absolute(0.0, 0.0)
                .size(width, local.y.max(0.0))
                .fill(dim),
        )
        .child(
            el().absolute(0.0, local.bottom())
                .size(width, (height - local.bottom()).max(0.0))
                .fill(dim),
        )
        .child(
            el().absolute(0.0, local.y.max(0.0))
                .size(local.x.max(0.0), local.height.max(0.0))
                .fill(dim),
        )
        .child(
            el().absolute(local.right(), local.y.max(0.0))
                .size((width - local.right()).max(0.0), local.height.max(0.0))
                .fill(dim),
        )
}

fn handle_surface_drag(
    state: &mut SelectorState,
    session_id: runeshot_domain::CaptureSessionId,
    origin: (i32, i32),
    scale: f64,
    drag: &Drag,
    tx: &mut Tx,
) {
    tx.instant();
    let point = drag.screen_point().map_or_else(
        || {
            SelectorPhysicalPoint::new(
                origin
                    .0
                    .saturating_add(physical_i32(f64::from(drag.x) * scale)),
                origin
                    .1
                    .saturating_add(physical_i32(f64::from(drag.y) * scale)),
            )
        },
        |(x, y)| SelectorPhysicalPoint::new(x, y),
    );
    match drag.phase {
        Phase::Down => {
            if state.target_mode == TargetMode::Region {
                state.pointer_down(session_id, point);
            }
        }
        Phase::Move => {
            state.pointer_moved(session_id, point, false);
        }
        Phase::Up => {
            if drag.cancelled() && state.target_mode == TargetMode::Region {
                state.cancel(session_id);
            } else if state.target_mode == TargetMode::Region {
                state.pointer_up(session_id, point);
            } else {
                state.click_target(session_id);
            }
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn physical_i32(value: f64) -> i32 {
    value
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

pub fn logical_surface_size(state: &SelectorState) -> Option<(f32, f32)> {
    let monitor = state.render_monitor()?;
    Some((
        ui_scalar(f64::from(monitor.bounds.width) / monitor.scale),
        ui_scalar(f64::from(monitor.bounds.height) / monitor.scale),
    ))
}
