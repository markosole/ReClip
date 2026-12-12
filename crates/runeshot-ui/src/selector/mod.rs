//! Rune presentation and platform-neutral interaction model for the production capture selector.
//!
//! The desktop host owns native windows, capture, mouse capture, and session routing. This module
//! owns only deterministic state, layout, accessibility, and Rune views. Production uses exactly
//! one [`toolbar_app_spec`] plus one [`surface_app_spec`] for each attached monitor.

mod layout;
mod state;
mod surface;
mod toolbar;

pub use layout::{
    BADGE_HEIGHT_DIP, BADGE_WIDTH_DIP, CONTEXT_HEIGHT_DIP, CONTEXT_WIDTH_DIP, Corner, DipRect,
    HANDLE_HIT_DIP, HANDLE_VISUAL_DIP, HandleLayout, TOOLBAR_HEIGHT_DIP, TOOLBAR_MARGIN_DIP,
    TOOLBAR_WIDTH_DIP, badge_rect, context_rect, handle_layouts, local_work_area,
    monitor_local_rect, monitor_owns_corner, selection_control_monitor_id, toolbar_rect,
};
pub use runeshot_domain::CaptureSessionId;
pub use state::{
    MAX_PENDING_SELECTOR_INTENTS, MonitorLayout, RegionWorkflow, SelectorCommit,
    SelectorGeometryError, SelectorIntent, SelectorPhase, SelectorPhysicalPoint,
    SelectorPhysicalRect, SelectorState, TargetMode,
};
pub use surface::logical_surface_size;

use rune::{AppSpec, Color, El, KeyEvent, Tx, el};

#[derive(Clone, Copy)]
struct Palette {
    panel: Color,
    border: Color,
    text: Color,
    selected: Color,
    hover: Color,
    pressed: Color,
    shadow: Color,
    dim: Color,
    outline: Color,
}

impl Palette {
    #[allow(clippy::too_many_lines)]
    fn for_state(state: &SelectorState) -> Self {
        if state.high_contrast {
            return if state.theme.resolve(state.system_dark) {
                Self {
                    panel: Color::BLACK,
                    border: Color::WHITE,
                    text: Color::WHITE,
                    selected: Color {
                        r: 1.0,
                        g: 0.82,
                        b: 0.0,
                        a: 1.0,
                    },
                    hover: Color {
                        r: 0.22,
                        g: 0.22,
                        b: 0.22,
                        a: 1.0,
                    },
                    pressed: Color {
                        r: 0.35,
                        g: 0.35,
                        b: 0.35,
                        a: 1.0,
                    },
                    shadow: Color::TRANSPARENT,
                    dim: Color::BLACK.alpha(0.72),
                    outline: Color::WHITE,
                }
            } else {
                Self {
                    panel: Color::WHITE,
                    border: Color::BLACK,
                    text: Color::BLACK,
                    selected: Color {
                        r: 1.0,
                        g: 0.82,
                        b: 0.0,
                        a: 1.0,
                    },
                    hover: Color {
                        r: 0.88,
                        g: 0.88,
                        b: 0.88,
                        a: 1.0,
                    },
                    pressed: Color {
                        r: 0.75,
                        g: 0.75,
                        b: 0.75,
                        a: 1.0,
                    },
                    shadow: Color::TRANSPARENT,
                    dim: Color::BLACK.alpha(0.66),
                    outline: Color::BLACK,
                }
            };
        }
        if state.theme.resolve(state.system_dark) {
            Self {
                panel: Color {
                    r: 0.075,
                    g: 0.082,
                    b: 0.102,
                    a: 0.98,
                },
                border: Color::WHITE.alpha(0.16),
                text: Color {
                    r: 0.95,
                    g: 0.96,
                    b: 0.99,
                    a: 1.0,
                },
                selected: Color {
                    r: 0.12,
                    g: 0.35,
                    b: 0.62,
                    a: 1.0,
                },
                hover: Color::WHITE.alpha(0.10),
                pressed: Color::WHITE.alpha(0.18),
                shadow: Color::BLACK.alpha(0.45),
                dim: Color::BLACK.alpha(0.58),
                outline: Color {
                    r: 0.24,
                    g: 0.66,
                    b: 1.0,
                    a: 1.0,
                },
            }
        } else {
            Self {
                panel: Color {
                    r: 0.985,
                    g: 0.99,
                    b: 1.0,
                    a: 0.99,
                },
                border: Color::BLACK.alpha(0.18),
                text: Color {
                    r: 0.07,
                    g: 0.09,
                    b: 0.13,
                    a: 1.0,
                },
                selected: Color {
                    r: 0.72,
                    g: 0.86,
                    b: 1.0,
                    a: 1.0,
                },
                hover: Color::BLACK.alpha(0.07),
                pressed: Color::BLACK.alpha(0.12),
                shadow: Color::BLACK.alpha(0.22),
                dim: Color::BLACK.alpha(0.48),
                outline: Color {
                    r: 0.0,
                    g: 0.38,
                    b: 0.78,
                    a: 1.0,
                },
            }
        }
    }
}

pub fn toolbar_app_spec() -> AppSpec<SelectorState> {
    AppSpec {
        on_key: Some(selector_key),
        ..AppSpec::new(
            "ReClip capture controls",
            (TOOLBAR_WIDTH_DIP, TOOLBAR_HEIGHT_DIP),
            SelectorState::default,
            toolbar::view,
        )
    }
}

pub fn surface_app_spec() -> AppSpec<SelectorState> {
    AppSpec {
        on_key: Some(selector_key),
        ..AppSpec::new(
            "ReClip capture surface",
            (800.0, 600.0),
            SelectorState::default,
            surface::view,
        )
    }
}

fn selector_key(state: &mut SelectorState, event: &KeyEvent, _: &mut Tx) -> bool {
    state
        .session_id
        .is_some_and(|session_id| state.key(session_id, event))
}

fn inactive_placeholder(key: &'static str) -> El {
    el().key(key).a11y_hidden()
}

#[allow(clippy::cast_possible_truncation)]
fn ui_scalar(value: f64) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, f64::from(f32::MAX)) as f32
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureMode, ThemeMode};
    use rune::{Env, Key, KeyEvent, Runtime};

    fn monitor() -> MonitorLayout {
        let bounds = SelectorPhysicalRect::new(-300, -200, 1600, 1000).unwrap();
        MonitorLayout::new(
            4,
            "Reference display",
            bounds,
            SelectorPhysicalRect::new(-300, -160, 1600, 960).unwrap(),
            1.25,
        )
        .unwrap()
    }

    fn armed_state() -> SelectorState {
        let mut state = SelectorState::default();
        assert!(state.begin(
            CaptureSessionId::new(),
            vec![monitor()],
            SelectorPhysicalPoint::new(0, 0),
        ));
        state
    }

    fn toolbar_runtime(state: SelectorState) -> Runtime<SelectorState> {
        let mut runtime = Runtime::new(
            state,
            toolbar::view,
            (TOOLBAR_WIDTH_DIP, TOOLBAR_HEIGHT_DIP),
            Env::new(true, 1.0),
        );
        runtime.on_key = Some(selector_key);
        runtime.frame(0.0);
        runtime
    }

    fn surface_runtime(state: SelectorState) -> Runtime<SelectorState> {
        let mut runtime = Runtime::new(state, surface::view, (1280.0, 800.0), Env::new(true, 1.0));
        runtime.on_key = Some(selector_key);
        runtime.frame(0.0);
        runtime
    }

    fn click(runtime: &mut Runtime<SelectorState>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("missing control {key}"));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
    }

    #[test]
    fn active_tree_has_exactly_one_toolbar_and_no_bottom_actions() {
        let runtime = toolbar_runtime(armed_state());
        assert_eq!(
            runtime
                .elements()
                .iter()
                .filter(|element| element.key.as_deref() == Some("selector-toolbar"))
                .count(),
            1
        );
        assert!(runtime.find("selector-context-actions").is_none());
        assert!(runtime.find("overlay-actions").is_none());
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Capture controls"));
        assert!(tree.contains("Capture type"));
        assert!(tree.contains("Capture target"));
        assert!(!tree.contains('▱'));
        assert!(!tree.contains('▣'));
        assert!(!tree.contains('⛶'));
    }

    #[test]
    fn compact_toolbar_controls_fit_within_actual_toolbar() {
        let runtime = toolbar_runtime(armed_state());
        let elements = runtime.elements();
        let toolbar = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("selector-toolbar"))
            .expect("toolbar");
        assert!(
            toolbar.rect[2] <= 430.0,
            "toolbar width was {}",
            toolbar.rect[2]
        );
        for key in [
            "selector-media-image",
            "selector-media-video",
            "selector-target-region",
            "selector-target-window",
            "selector-target-display",
            "selector-target-desktop",
            "selector-options",
            "selector-close",
        ] {
            let element = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(element.rect[0] >= toolbar.rect[0]);
            assert!(
                element.rect[0] + element.rect[2] <= toolbar.rect[0] + toolbar.rect[2],
                "{key} escaped the {} DIP toolbar",
                toolbar.rect[2]
            );
            assert!(element.help.is_some(), "missing tooltip for {key}");
        }
    }

    #[test]
    fn toolbar_switches_media_and_all_four_target_modes() {
        let mut runtime = toolbar_runtime(armed_state());
        click(&mut runtime, "selector-media-video");
        assert_eq!(runtime.state.media, CaptureMode::Video);
        for (key, mode) in [
            ("selector-target-window", TargetMode::Window),
            ("selector-target-display", TargetMode::Display),
            ("selector-target-desktop", TargetMode::FullDesktop),
            ("selector-target-region", TargetMode::Region),
        ] {
            click(&mut runtime, key);
            assert_eq!(runtime.state.target_mode, mode);
        }
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("radio"));
        assert!(tree.contains("checked"));
    }

    #[test]
    fn surface_armed_state_is_fully_dimmed_without_handles() {
        let runtime = surface_runtime(armed_state());
        assert!(runtime.find("selector-full-dimming").is_some());
        assert!(runtime.find("selector-selection").is_none());
        for corner in Corner::ALL {
            assert!(runtime.find(corner.key()).is_none());
        }
        assert!(runtime.find("selector-toolbar").is_none());
    }

    #[test]
    fn surface_pointer_drag_drives_quick_capture_without_a_default_region() {
        let mut runtime = surface_runtime(armed_state());
        assert!(runtime.find("selector-selection").is_none());
        runtime.pointer_down(100.0, 120.0);
        runtime.pointer_move(340.0, 300.0);
        runtime.pointer_up(340.0, 300.0);
        runtime.frame(0.0);
        assert_eq!(runtime.state.phase, SelectorPhase::Committing);
        assert!(matches!(
            runtime.state.drain_intents().last(),
            Some(SelectorIntent::Commit {
                target: SelectorCommit::Region(_),
                ..
            })
        ));
    }

    #[test]
    fn adjustable_surface_has_four_corner_handles_and_context_actions() {
        let mut state = armed_state();
        state.region_workflow = RegionWorkflow::Adjustable;
        let session = state.session_id.unwrap();
        state.pointer_down(session, SelectorPhysicalPoint::new(0, 0));
        state.pointer_up(session, SelectorPhysicalPoint::new(400, 300));
        let runtime = surface_runtime(state);
        for corner in Corner::ALL {
            assert!(runtime.find(corner.key()).is_some());
        }
        assert!(runtime.find("selector-context-actions").is_some());
        assert!(runtime.find("selector-confirm").is_some());
        assert!(runtime.find("selector-cancel").is_some());
    }

    #[test]
    fn repeated_runtime_moves_apply_total_handle_delta_once() {
        let mut state = armed_state();
        state.region_workflow = RegionWorkflow::Adjustable;
        let session = state.session_id.unwrap();
        state.pointer_down(session, SelectorPhysicalPoint::new(0, 0));
        state.pointer_up(session, SelectorPhysicalPoint::new(400, 300));
        let before = state.selection().unwrap();
        let mut runtime = surface_runtime(state);
        let (x, y) = runtime
            .find(Corner::SouthEast.key())
            .expect("south-east handle");
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 8.0, y + 4.0);
        runtime.pointer_move(x + 16.0, y + 12.0);
        runtime.pointer_up(x + 16.0, y + 12.0);
        runtime.frame(0.0);
        let after = runtime.state.selection().unwrap();
        assert_eq!(after.width, before.width + 20);
        assert_eq!(after.height, before.height + 15);
    }

    #[test]
    fn cross_monitor_surface_elects_each_corner_and_metadata_once() {
        let left_bounds = SelectorPhysicalRect::new(-1000, 0, 1000, 1000).unwrap();
        let right_bounds = SelectorPhysicalRect::new(0, 0, 1000, 1000).unwrap();
        let monitors = vec![
            MonitorLayout::new(1, "Left", left_bounds, left_bounds, 1.0).unwrap(),
            MonitorLayout::new(2, "Right", right_bounds, right_bounds, 1.0).unwrap(),
        ];
        let session = CaptureSessionId::new();
        let mut state = SelectorState::default();
        state.region_workflow = RegionWorkflow::Adjustable;
        assert!(state.begin(session, monitors, SelectorPhysicalPoint::new(20, 200)));
        state.phase = SelectorPhase::AdjustingRegion {
            selection: SelectorPhysicalRect::new(-100, 100, 200, 300).unwrap(),
        };
        let mut left = state.clone();
        left.render_monitor_id = Some(1);
        let mut right = state;
        right.render_monitor_id = Some(2);
        let runtimes = vec![surface_runtime(left), surface_runtime(right)].into_boxed_slice();
        for corner in Corner::ALL {
            assert_eq!(
                runtimes
                    .iter()
                    .filter(|runtime| runtime.find(corner.key()).is_some())
                    .count(),
                1,
                "{corner:?} was not owned exactly once"
            );
        }
        assert_eq!(
            runtimes
                .iter()
                .filter(|runtime| runtime.find("selector-dimensions").is_some())
                .count(),
            1
        );
        assert_eq!(
            runtimes
                .iter()
                .filter(|runtime| runtime.find("selector-context-actions").is_some())
                .count(),
            1
        );
    }

    #[test]
    fn non_region_surface_click_commits_native_hover_and_full_desktop() {
        let mut state = armed_state();
        let session = state.session_id.unwrap();
        state.set_target_mode(session, TargetMode::Window);
        state.feed_native_window_hover(
            session,
            Some(42),
            Some(SelectorPhysicalRect::new(-100, -50, 500, 400).unwrap()),
        );
        let mut runtime = surface_runtime(state);
        runtime.pointer_down(900.0, 700.0);
        runtime.pointer_up(900.0, 700.0);
        runtime.frame(0.0);
        assert_eq!(runtime.state.phase, SelectorPhase::Committing);
        assert!(matches!(
            runtime.state.drain_intents().last(),
            Some(SelectorIntent::Commit {
                target: SelectorCommit::Window { window_id: 42, .. },
                ..
            })
        ));

        let mut state = armed_state();
        let session = state.session_id.unwrap();
        state.set_target_mode(session, TargetMode::FullDesktop);
        let mut runtime = surface_runtime(state);
        runtime.pointer_down(900.0, 700.0);
        runtime.pointer_up(900.0, 700.0);
        runtime.frame(0.0);
        assert!(matches!(
            runtime.state.drain_intents().last(),
            Some(SelectorIntent::Commit {
                target: SelectorCommit::FullDesktop(_),
                ..
            })
        ));
    }

    #[test]
    fn global_escape_and_enter_work_from_headless_runtime() {
        let mut state = armed_state();
        state.region_workflow = RegionWorkflow::Adjustable;
        let session = state.session_id.unwrap();
        state.pointer_down(session, SelectorPhysicalPoint::new(0, 0));
        state.pointer_up(session, SelectorPhysicalPoint::new(100, 100));
        let mut runtime = surface_runtime(state);
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.phase, SelectorPhase::Committing);

        let mut runtime = toolbar_runtime(armed_state());
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.phase, SelectorPhase::Cancelled);
    }

    #[test]
    fn light_high_contrast_and_reduced_motion_keep_semantics() {
        for (theme, high_contrast, reduced_motion) in [
            (ThemeMode::Dark, false, false),
            (ThemeMode::Light, false, false),
            (ThemeMode::System, true, false),
            (ThemeMode::System, false, true),
        ] {
            let mut state = armed_state();
            state.theme = theme;
            state.high_contrast = high_contrast;
            state.reduced_motion = reduced_motion;
            let runtime = toolbar_runtime(state);
            let tree = runtime.accessibility_json().to_string();
            for label in [
                "Image",
                "Video",
                "Region",
                "Window",
                "Display",
                "Full desktop",
                "Capture options",
                "Cancel capture",
            ] {
                assert!(tree.contains(label), "missing {label} for {theme:?}");
            }
        }
    }
}
