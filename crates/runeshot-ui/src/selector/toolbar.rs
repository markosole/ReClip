//! The compact, icon-only selector toolbar and contextual actions.

use crate::CaptureMode;
use rune::{Cursor, El, Icon, el, icon, row};

use super::state::{SelectorPhase, SelectorState, TargetMode};
use super::{Palette, inactive_placeholder};

const CONTROL: f32 = 36.0;

static IMAGE_ICON: Icon = Icon {
    name: "selector-image",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="9" cy="10" r="2"/><path d="M4 17l5-4 4 3 3-2 4 3" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static VIDEO_ICON: Icon = Icon {
    name: "selector-video",
    view: 24.0,
    body: r#"<rect x="3" y="6" width="13" height="12" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M16 10l5-3v10l-5-3z"/>"#,
};
static REGION_ICON: Icon = Icon {
    name: "selector-region",
    view: 24.0,
    body: r#"<path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static WINDOW_ICON: Icon = Icon {
    name: "selector-window",
    view: 24.0,
    body: r#"<rect x="3" y="5" width="18" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M3 9h18" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static DISPLAY_ICON: Icon = Icon {
    name: "selector-display",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M8 21h8M12 18v3" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static DESKTOP_ICON: Icon = Icon {
    name: "selector-desktop",
    view: 24.0,
    body: r#"<rect x="2" y="3" width="20" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M2 8h20M7 22h10M12 19v3" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static OPTIONS_ICON: Icon = Icon {
    name: "selector-options",
    view: 24.0,
    body: r#"<path d="M4 7h10M18 7h2M4 17h2M10 17h10" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="16" cy="7" r="2" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="8" cy="17" r="2" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static CLOSE_ICON: Icon = Icon {
    name: "selector-close",
    view: 24.0,
    body: r#"<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};
static CONFIRM_ICON: Icon = Icon {
    name: "selector-confirm",
    view: 24.0,
    body: r#"<path d="M5 12l4 4L19 6" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};

pub fn view(state: &SelectorState, _: &mut rune::Cx<SelectorState>) -> El {
    let Some(session_id) = state.session_id.filter(|_| state.is_active()) else {
        return inactive_placeholder("selector-toolbar-inactive");
    };
    let palette = Palette::for_state(state);
    let media = row()
        .key("selector-media-group")
        .role("radiogroup")
        .label("Capture type")
        .gap(2.0)
        .child(media_button(
            state,
            CaptureMode::Image,
            "selector-media-image",
            "Image",
            &IMAGE_ICON,
        ))
        .child(media_button(
            state,
            CaptureMode::Video,
            "selector-media-video",
            "Video",
            &VIDEO_ICON,
        ));
    let targets = row()
        .key("selector-target-group")
        .role("radiogroup")
        .label("Capture target")
        .gap(2.0)
        .child(target_button(
            state,
            TargetMode::Region,
            "selector-target-region",
            &REGION_ICON,
        ))
        .child(target_button(
            state,
            TargetMode::Window,
            "selector-target-window",
            &WINDOW_ICON,
        ))
        .child(target_button(
            state,
            TargetMode::Display,
            "selector-target-display",
            &DISPLAY_ICON,
        ))
        .child(target_button(
            state,
            TargetMode::FullDesktop,
            "selector-target-desktop",
            &DESKTOP_ICON,
        ));
    row()
        .key("selector-toolbar")
        .role("toolbar")
        .label("Capture controls")
        .focus_group()
        .h(48.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(11.0)
        .fill(palette.panel)
        .border(if state.high_contrast { 2.0 } else { 1.0 }, palette.border)
        .shadow(
            0.0,
            if state.reduced_motion { 0.0 } else { 12.0 },
            palette.shadow,
        )
        .child(media)
        .child(separator(&palette, "selector-divider-media"))
        .child(targets)
        .child(separator(&palette, "selector-divider-actions"))
        .child(
            control(
                &palette,
                false,
                "selector-options",
                "Capture options",
                "Open capture options",
                &OPTIONS_ICON,
            )
            .on_press(move |s: &mut SelectorState| {
                s.open_options(session_id);
            }),
        )
        .child(
            control(
                &palette,
                false,
                "selector-close",
                "Cancel capture",
                "Cancel capture (Escape)",
                &CLOSE_ICON,
            )
            .on_press(move |s: &mut SelectorState| {
                s.cancel(session_id);
            }),
        )
}

pub fn context_view(state: &SelectorState) -> El {
    let Some(session_id) = state.session_id else {
        return inactive_placeholder("selector-context-inactive");
    };
    if !matches!(state.phase, SelectorPhase::AdjustingRegion { .. }) {
        return inactive_placeholder("selector-context-inactive");
    }
    let palette = Palette::for_state(state);
    row()
        .key("selector-context-actions")
        .role("toolbar")
        .label("Adjustable selection actions")
        .focus_group()
        .h(40.0)
        .px(4.0)
        .gap(4.0)
        .center_y()
        .radius(9.0)
        .fill(palette.panel)
        .border(if state.high_contrast { 2.0 } else { 1.0 }, palette.border)
        .child(
            control(
                &palette,
                true,
                "selector-confirm",
                "Capture selection",
                "Capture selection (Enter)",
                &CONFIRM_ICON,
            )
            .on_press(move |s: &mut SelectorState| {
                s.confirm(session_id);
            }),
        )
        .child(
            control(
                &palette,
                false,
                "selector-cancel",
                "Cancel selection",
                "Cancel selection (Escape)",
                &CLOSE_ICON,
            )
            .on_press(move |s: &mut SelectorState| {
                s.cancel(session_id);
            }),
        )
}

fn media_button(
    state: &SelectorState,
    mode: CaptureMode,
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
) -> El {
    let session = state.session_id.expect("active toolbar has a session");
    let palette = Palette::for_state(state);
    let selected = state.media == mode;
    control(
        &palette,
        selected,
        key,
        label,
        format!("{label} capture"),
        glyph,
    )
    .role("radio")
    .checked(selected)
    .focus_selected(selected)
    .on_press(move |s: &mut SelectorState| {
        s.set_media(session, mode);
    })
}

fn target_button(
    state: &SelectorState,
    mode: TargetMode,
    key: &'static str,
    glyph: &'static Icon,
) -> El {
    let session = state.session_id.expect("active toolbar has a session");
    let palette = Palette::for_state(state);
    let selected = state.target_mode == mode;
    control(
        &palette,
        selected,
        key,
        mode.label(),
        format!("{} capture ({})", mode.label(), mode.shortcut()),
        glyph,
    )
    .role("radio")
    .checked(selected)
    .focus_selected(selected)
    .on_press(move |s: &mut SelectorState| {
        s.set_target_mode(session, mode);
    })
}

fn control(
    palette: &Palette,
    selected: bool,
    key: &'static str,
    label: &'static str,
    help: impl Into<String>,
    glyph: &'static Icon,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(help)
        .focusable(true)
        .size(CONTROL, CONTROL)
        .center()
        .radius(7.0)
        .fill(if selected {
            palette.selected
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(palette.hover)
        .press(palette.pressed)
        .cursor(Cursor::Pointer)
        .child(icon(glyph, 18.0).color(palette.text).a11y_hidden())
}

fn separator(palette: &Palette, key: &'static str) -> El {
    el().key(key)
        .a11y_hidden()
        .size(1.0, 24.0)
        .mx(2.0)
        .fill(palette.border)
}
