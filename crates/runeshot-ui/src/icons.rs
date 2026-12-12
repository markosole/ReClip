//! Project-owned SVG icons for the `ReClip` shell.

use rune::{Color, El};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Icon {
    Capture,
    Photo,
    ScreenRec,
    Video,
    PauseRecording,
    ResumeRecording,
    StopRecording,
    Microphone,
    MicrophoneMuted,
    SystemSound,
    SystemSoundMuted,
    Region,
    Window,
    Display,
    TextSelect,
    Fullscreen,
    Confirm,
    Cancel,
    Reset,
    Select,
    Pan,
    Style,
    Pen,
    Highlighter,
    Line,
    Arrow,
    Shape,
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Text,
    Effects,
    Blur,
    Pixelate,
    Redact,
    Step,
    Crop,
    RotateLeft,
    RotateRight,
    AspectRatio,
    Eraser,
    Undo,
    Redo,
    Copy,
    Save,
    Export,
    Pin,
    Frame,
    Folder,
    Layers,
    History,
    Visible,
    Hidden,
    Locked,
    Unlocked,
    LayerGrip,
    Delete,
    Fit,
    ZoomIn,
    ZoomOut,
    Add,
    Eyedropper,
    PaletteManage,
    PaletteReveal,
    PaletteFold,
    BadgeFill,
    BadgeNumeral,
    SequenceReset,
    SequenceRenumber,
    More,
    Preferences,
    Grid,
    Guides,
    Align,
    Group,
    ChevronDown,
    ChevronLeft,
    Collapse,
    Info,
}

impl Icon {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Capture => "Capture",
            Self::Photo => "Photo",
            Self::ScreenRec => "Screen recorder",
            Self::Video => "Video",
            Self::PauseRecording => "Pause recording",
            Self::ResumeRecording => "Resume recording",
            Self::StopRecording => "Stop recording",
            Self::Microphone => "Microphone",
            Self::MicrophoneMuted => "Microphone muted",
            Self::SystemSound => "System sound",
            Self::SystemSoundMuted => "System sound muted",
            Self::Region => "Region",
            Self::Window => "Window",
            Self::Display => "Display",
            Self::TextSelect => "Text select",
            Self::Fullscreen => "Full screen",
            Self::Confirm => "Confirm",
            Self::Cancel => "Cancel",
            Self::Reset => "Reset",
            Self::Select => "Select",
            Self::Pan => "Pan",
            Self::Style => "Style",
            Self::Pen => "Pen",
            Self::Highlighter => "Highlighter",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Shape => "Shape",
            Self::Rectangle => "Rectangle",
            Self::RoundedRectangle => "Rounded rectangle",
            Self::Ellipse => "Ellipse",
            Self::Text => "Text",
            Self::Effects => "Effects",
            Self::Blur => "Blur",
            Self::Pixelate => "Pixelate",
            Self::Redact => "Secure redaction",
            Self::Step => "Numbered step",
            Self::Crop => "Crop",
            Self::RotateLeft => "Rotate left",
            Self::RotateRight => "Rotate right",
            Self::AspectRatio => "Aspect ratio",
            Self::Eraser => "Eraser",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Copy => "Copy",
            Self::Save => "Save",
            Self::Pin => "Pin",
            Self::Frame => "Frame",
            Self::Folder => "Open in folder",
            Self::Export => "Export",
            Self::Layers => "Layers",
            Self::History => "History",
            Self::Visible => "Visible",
            Self::Hidden => "Hidden",
            Self::Locked => "Locked",
            Self::Unlocked => "Unlocked",
            Self::LayerGrip => "Drag to reorder",
            Self::Delete => "Delete",
            Self::Fit => "Fit",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::Add => "Add",
            Self::Eyedropper => "Eyedropper",
            Self::PaletteManage => "Manage colors",
            Self::PaletteReveal => "Reveal more colors",
            Self::PaletteFold => "Show fewer colors",
            Self::BadgeFill => "Badge color",
            Self::BadgeNumeral => "Number color",
            Self::SequenceReset => "Reset next number to 1",
            Self::SequenceRenumber => "Renumber steps",
            Self::More => "More",
            Self::Preferences => "Preferences",
            Self::Grid => "Grid",
            Self::Guides => "Guides",
            Self::Align => "Align",
            Self::Group => "Group",
            Self::ChevronDown => "Open menu",
            Self::ChevronLeft => "Back",
            Self::Collapse => "Collapse inspector",
            Self::Info => "Info",
        }
    }
}

const ICON_SIZE: f32 = 20.0;

pub fn icon(kind: Icon, color: Color) -> El {
    rune::icon(artwork(kind), ICON_SIZE)
        .color(color)
        .size(ICON_SIZE, ICON_SIZE)
        .a11y_hidden()
}

macro_rules! svg_icon {
    ($name:literal, $body:expr) => {
        &rune::Icon {
            name: concat!("runeshot-", $name),
            view: ICON_SIZE,
            body: $body,
        }
    };
}

// Rune's SVG renderer covers each stroked contour as a whole, including its curves and joins.
macro_rules! outline {
    ($name:literal, $path:literal $(, $detail:literal)*) => {
        svg_icon!(
            $name,
            concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
                $path,
                r#""/>"#,
                $($detail,)*
                "</g>"
            )
        )
    };
}

// Filled screenshot mark adapted from the supplied screenshot-icon.svg source.
const PHOTO: &rune::Icon = &rune::Icon {
    name: "runeshot-photo",
    view: 122.88,
    body: r#"<path fill="currentColor" transform="scale(1 1.04561)" d="
        M74.01 0v11.98H19.13c-3.93.01-7.14 3.22-7.15 7.15v17.74H0V19.13
        C0 18.06.09 17.04.26 15.99 1.17 10.62 4.25 5.99 8.82 3.03
        11.95 1.03 15.42.02 19.13 0Z
        M106.86 101.52v16H94.87v-16H79.60V89.53H94.87V69.72h11.98v19.81h16.03v11.99Z
        M0 48.85h11.98v33.53c.01 2.69 1.52 5.12 3.9 6.36L10.4 99.4
        C6.43 97.34 3.34 94.04 1.56 89.94.52 87.51.01 85.02 0 82.39Z
        M24.89 101.52V89.53h42.73v11.99Z
        M106.85 57.74H94.87V19.13c-.01-3.93-3.22-7.14-7.15-7.15h-1.73V0h1.73
        c1.07 0 2.09.09 3.14.26 5.37.91 10 3.99 12.96 8.56
        2 3.13 3.01 6.6 3.03 10.31Z"/>"#,
};

fn artwork(kind: Icon) -> &'static rune::Icon {
    match kind {
        Icon::Capture => outline!(
            "capture",
            "M6 6h8c1.7 0 2.5.8 2.5 2.5v5c0 1.7-.8 2.5-2.5 2.5H6c-1.7 0-2.5-.8-2.5-2.5v-5C3.5 6.8 4.3 6 6 6Z",
            r#"<circle cx="10" cy="11" r="2.65" stroke-width="1.5"/>"#
        ),
        Icon::Photo => PHOTO,
        Icon::ScreenRec => outline!(
            "screen-rec",
            "M5.7 1.5H3Q1.5 1.5 1.5 3v2.7m12.8-4.2H17q1.5 0 1.5 1.5v2.7M1.5 14.3V17q0 1.5 1.5 1.5h2.7m8.6 0H17q1.5 0 1.5-1.5v-2.7",
            r##"<circle cx="10" cy="7.25" r="3" fill="none" stroke="#ed8e87" stroke-width="1.8"/>
               <path d="M4.6 16v-3h1.1a.75.75 0 0 1 0 1.5H4.6m1 0 1 1.5m3.7-3H8.4v3h1.9m-1.9-1.5h1.55m5.35-1.23a1.5 1.5 0 1 0 0 2.46"
                     stroke-width=".72"/>"##
        ),
        Icon::Video => outline!(
            "video",
            "M13 8.25l3.55-2.05q.65-.38.65.38v6.84q0 .76-.65.38L13 11.75",
            r#"<rect x="3" y="5" width="10" height="10" rx="1.65"/>"#
        ),
        Icon::PauseRecording => svg_icon!(
            "pause-recording",
            r#"<rect x="5.1" y="3.5" width="3.3" height="13" rx="1.15" fill="currentColor"/>
               <rect x="11.6" y="3.5" width="3.3" height="13" rx="1.15" fill="currentColor"/>"#
        ),
        Icon::ResumeRecording => svg_icon!(
            "resume-recording",
            r#"<path fill="currentColor" d="M6 4.4q0-1.5 1.3-.72l9.1 5.56q1.25.76 0 1.52l-9.1 5.56Q6 17.1 6 15.6Z"/>"#
        ),
        Icon::StopRecording => svg_icon!(
            "stop-recording",
            r#"<rect x="5" y="5" width="10" height="10" rx="1.3" fill="none" stroke="currentColor" stroke-width="1.65"/>"#
        ),
        Icon::Microphone => outline!(
            "microphone",
            "M4.7 9.5v.45a5.3 5.3 0 0 0 10.6 0V9.5M10 15.25v2.45m-2.4 0h4.8",
            r#"<rect x="7.5" y="2.3" width="5" height="10.2" rx="2.5" fill="currentColor" stroke="none"/>"#
        ),
        Icon::MicrophoneMuted => outline!(
            "microphone-muted",
            "m3 3 14 14m-9.5-6.8A2.5 2.5 0 0 0 10 12.5M7.85 3.5a2.5 2.5 0 0 1 4.65 1.3v3.7M4.7 9.5v.45a5.3 5.3 0 0 0 6.9 5.05m3.46-3.46q.24-.76.24-1.59V9.5M10 15.25v2.45m-2.4 0h4.8"
        ),
        Icon::SystemSound => outline!(
            "system-sound",
            "M12.7 7.15a4.05 4.05 0 0 1 0 5.7m2.5-8a7.3 7.3 0 0 1 0 10.3",
            r#"<path fill="currentColor" stroke="none" d="M3.3 7h2.1l3.3-3.05q.9-.83.9.4v11.3q0 1.23-.9.4L5.4 13H3.3q-1 0-1-1v-4q0-1 1-1Z"/>"#
        ),
        Icon::SystemSoundMuted => outline!(
            "system-sound-muted",
            "m13.1 8 4 4m0-4-4 4",
            r#"<path fill="currentColor" stroke="none" d="M3.3 7h2.1l3.3-3.05q.9-.83.9.4v11.3q0 1.23-.9.4L5.4 13H3.3q-1 0-1-1v-4q0-1 1-1Z"/>"#
        ),
        Icon::Region | Icon::Fullscreen | Icon::Fit => outline!(
            "region",
            "M7.55 3.2H4.8q-1.6 0-1.6 1.6v2.75m9.25-4.35h2.75q1.6 0 1.6 1.6v2.75M3.2 12.45v2.75q0 1.6 1.6 1.6h2.75m9.25-4.35v2.75q0 1.6-1.6 1.6h-2.75"
        ),
        Icon::Window => outline!(
            "window",
            "M3.2 7.65h13.6",
            r#"<rect x="3.2" y="4.15" width="13.6" height="11.7" rx="1.6"/>"#
        ),
        Icon::Display => outline!(
            "display",
            "M10 14v2.95m-3.8 0h7.6",
            r#"<rect x="2.65" y="3.2" width="14.7" height="10.8" rx="1.65"/>"#
        ),
        Icon::TextSelect => outline!(
            "text-select",
            "M6.5 2.8H4.2Q2.8 2.8 2.8 4.2v2.3m10.7-3.7h2.3q1.4 0 1.4 1.4v2.3M2.8 13.5v2.3q0 1.4 1.4 1.4h2.3m10.7-3.7v2.3q0 1.4-1.4 1.4h-2.3M6.75 7.2h6.5M10 7.2v6.2"
        ),
        Icon::Confirm => outline!("confirm", "m3.7 10.35 3.7 3.7q.55.55 1.05-.05l7.8-8"),
        Icon::Cancel => outline!("cancel", "m4.7 4.7 10.6 10.6m0-10.6L4.7 15.3"),
        Icon::Reset => outline!(
            "reset",
            "M3.55 9a6.55 6.55 0 1 1 2.1 5.9M3.45 5.55v2.95q0 .6.6.6H7"
        ),
        Icon::Select => outline!(
            "select",
            "M5.2 4.05q0-.5.42-.22l9 5.9q.5.32-.09.46l-3.55.75 1.72 3.35q.2.4-.2.6l-1.3.65q-.4.2-.6-.2l-1.75-3.28-2.98 2.3q-.67.5-.67-.3Z"
        ),
        Icon::Pan => outline!(
            "pan",
            "M6.45 11.05 5.2 9.8a1.37 1.37 0 0 0-2.13 1.67l2.2 3.73Q6.3 17 8.75 17h2.4c3.4 0 5-2.1 5-5.15V8.6a1.18 1.18 0 0 0-2.36 0
             V6.2a1.22 1.22 0 0 0-2.44 0V4.25a1.22 1.22 0 0 0-2.44 0v1.3a1.23 1.23 0 0 0-2.46 0Z
             M8.91 5.55v3.3m2.44-2.65V9m2.44-.4v.8"
        ),
        Icon::Style => outline!(
            "style",
            "M3.25 6.1h7.45m3.6 0h2.45m-13.5 7.8H5.7m3.6 0h7.45",
            r#"<circle cx="12.5" cy="6.1" r="1.8"/>
               <circle cx="7.5" cy="13.9" r="1.8"/>"#
        ),
        Icon::Pen => outline!(
            "pen",
            "m11.95 5.3-7.3 7.3q-.28.28-.4.68l-.79 2.85q-.16.58.42.42l2.85-.79q.4-.12.68-.4l7.3-7.3m-9.98 4.47 2.76 2.77",
            r##"<path fill="#f98e86" stroke="none" d="m11.55 5.05 1.92-1.92q.61-.61 1.22 0l2.18 2.18q.61.61 0 1.22l-1.92 1.92Z"/>"##
        ),
        Icon::Highlighter => outline!(
            "highlighter",
            "m5.35 10.75 6.1-7.1q.4-.45.85-.08l3.5 2.96q.45.38.08.85l-6.1 7.12q-.4.46-.86.08l-3.49-2.98q-.45-.38-.08-.85Zm.3 1.05-1.92 2.8 2.5 1.05 1.65-1.92M3 17.35h7.15"
        ),
        Icon::Line => outline!("line", "M3.65 16.35 16.35 3.65"),
        Icon::Arrow => outline!(
            "arrow",
            "m3.5 16.35 12.7-12.4m-5.3 1.14 4.95-1.33q.7-.19.51.51L15 9.22"
        ),
        Icon::Shape => outline!(
            "shape",
            "M10.8 6.4a4.05 4.05 0 1 0-4.4 4.4",
            r#"<rect x="8.5" y="8.5" width="8.65" height="8.65" rx="1.25"/>"#
        ),
        Icon::Rectangle => outline!("rectangle", "M3.25 4.4h13.5v11.2H3.25Z"),
        Icon::RoundedRectangle => svg_icon!(
            "rounded-rectangle",
            r#"<rect x="3.25" y="4.4" width="13.5" height="11.2" rx="2.6" fill="none" stroke="currentColor" stroke-width="1.65"/>"#
        ),
        Icon::Ellipse => svg_icon!(
            "ellipse",
            r#"<ellipse cx="10" cy="10" rx="6.75" ry="5.6" fill="none" stroke="currentColor" stroke-width="1.65"/>"#
        ),
        Icon::Text => outline!("text", "M4 4.25h12m-6 0v11.5m-2.85 0h5.7"),
        Icon::Effects => svg_icon!("effects", include_str!("../assets/icons/effects.svg")),
        Icon::Blur => svg_icon!("blur", include_str!("../assets/icons/blur.svg")),
        Icon::Pixelate => svg_icon!("pixelate", include_str!("../assets/icons/pixelate.svg")),
        Icon::Redact => svg_icon!("redact", include_str!("../assets/icons/redact.svg")),
        Icon::Step => outline!(
            "step",
            "m8.3 8 1.85-1.35v6.55m-1.85 0H12",
            r#"<circle cx="10" cy="10" r="6.75"/>"#
        ),
        Icon::Crop => outline!(
            "crop",
            "M5.15 2.8v10.7q0 1.35 1.35 1.35h10.7M2.8 5.15h10.7q1.35 0 1.35 1.35v10.7"
        ),
        Icon::RotateLeft => outline!(
            "rotate-left",
            "M6.7 2.85 3.45 6.1l3.25 3.25M3.45 6.1h7.5a5.6 5.6 0 0 1 5.6 5.6v1.15",
            r#"<rect x="5.25" y="10.85" width="7" height="6.3" rx="1"/>"#
        ),
        Icon::RotateRight => outline!(
            "rotate-right",
            "M13.3 2.85 16.55 6.1 13.3 9.35M16.55 6.1h-7.5a5.6 5.6 0 0 0-5.6 5.6v1.15",
            r#"<rect x="7.75" y="10.85" width="7" height="6.3" rx="1"/>"#
        ),
        Icon::AspectRatio => outline!(
            "aspect-ratio",
            "M5.55 9V7.45H7.1m7.35 3.55v1.55H12.9",
            r#"<rect x="2.7" y="4.65" width="14.6" height="10.7" rx="1.5"/>"#
        ),
        Icon::Eraser => outline!(
            "eraser",
            "m3.4 12.2 7.75-7.75a1.2 1.2 0 0 1 1.7 0l3.7 3.7a1.2 1.2 0 0 1 0 1.7l-6.1 6.1H6.1q-.65 0-1.1-.45l-1.6-1.6a1.2 1.2 0 0 1 0-1.7Zm3.95-3.95 5.4 5.4m-2.3 2.3H16"
        ),
        Icon::Undo => outline!(
            "undo",
            "m7.15 5.55-3.2 2.55q-.55.45 0 .9l3.2 2.55M4 8.55h5.45c4.3 0 6.8 2.15 6.8 5.9"
        ),
        Icon::Redo => outline!(
            "redo",
            "m12.85 5.55 3.2 2.55q.55.45 0 .9l-3.2 2.55M16 8.55h-5.45c-4.3 0-6.8 2.15-6.8 5.9"
        ),
        Icon::Copy => outline!(
            "copy",
            "M5.15 12.05h-.4c-1.05 0-1.65-.6-1.65-1.65V4.75C3.1 3.7 3.7 3.1 4.75 3.1h5.65c1.05 0 1.65.6 1.65 1.65v.4",
            r#"<rect x="7.4" y="7.4" width="9.5" height="9.5" rx="1.65"/>"#
        ),
        Icon::Save => outline!(
            "save",
            "M4.8 3.3h8.15q.65 0 1.1.45l2.2 2.2q.45.45.45 1.1v8.15q0 1.5-1.5 1.5H4.8q-1.5 0-1.5-1.5V4.8q0-1.5 1.5-1.5ZM6.55 3.3v3.65q0 .8.8.8h4.1q.8 0 .8-.8V3.3M6.55 16.7v-4.4q0-1 .95-1h5q.95 0 .95 1v4.4"
        ),
        Icon::Export => outline!(
            "export",
            "M10 12.35V3.35M6.8 6.6l2.7-2.75q.5-.5 1 0L13.2 6.6M4 10.4v4.55q0 1.65 1.65 1.65h8.7q1.65 0 1.65-1.65V10.4"
        ),
        Icon::Pin => outline!(
            "pin",
            "M10.6 3.2l6.2 6.2M11.15 3.75 7.2 7.7l-2.15.3q-.45.06-.77.38l-.6.6 7.34 7.34.6-.6q.32-.32.38-.77l.3-2.15 3.95-3.95M7.35 12.65 3.4 16.6"
        ),
        Icon::Frame => svg_icon!(
            "frame",
            r#"<g fill="none" stroke="currentColor" stroke-width="1.65"><rect x="3" y="3" width="14" height="14" rx="1.45"/><rect x="6.4" y="6.4" width="7.2" height="7.2" rx=".65"/></g>"#
        ),
        Icon::Folder => outline!(
            "folder",
            "M2.75 14.55v-9.1q0-1.45 1.45-1.45h2.7q.65 0 1.1.48l1.48 1.57h6.32q1.45 0 1.45 1.45v7.05Q17.25 16 15.8 16H4.2q-1.45 0-1.45-1.45Z"
        ),
        Icon::Layers => outline!(
            "layers",
            "m3.18 6.8 6.32-3.55q.5-.28 1 0l6.32 3.55q.52.3 0 .6l-6.32 3.55q-.5.28-1 0L3.18 7.4q-.52-.3 0-.6Zm.05 4.25 6.27 3.48q.5.28 1 0l6.27-3.48m-13.54 3.6 6.27 3.48q.5.28 1 0l6.27-3.48"
        ),
        Icon::History => outline!(
            "history",
            "M10 6.15v3.4q0 .5.42.75l2.35 1.5",
            r#"<circle cx="10" cy="10" r="6.6"/>"#
        ),
        Icon::Visible => outline!(
            "visible",
            "M2.3 10c3.95-6.55 11.45-6.55 15.4 0-3.95 6.55-11.45 6.55-15.4 0Z",
            r#"<circle cx="10" cy="10" r="2.2" fill="currentColor" stroke="none"/>"#
        ),
        Icon::Hidden => outline!(
            "hidden",
            "M8.6 5.15c3.65-.55 6.74 1.35 9.1 4.85a13.6 13.6 0 0 1-2.1 2.45m-4.2 2.4C7.75 15.4 4.66 13.5 2.3 10a13.6 13.6 0 0 1 2.1-2.45M3.45 3.45l13.1 13.1"
        ),
        Icon::Locked => outline!(
            "locked",
            "M6.4 9.05v-2.3a3.6 3.6 0 1 1 7.2 0v2.3",
            r#"<rect x="4.15" y="9.05" width="11.7" height="8" rx="1.7"/><path d="M10 12.15v1.75"/>"#
        ),
        Icon::Unlocked => outline!(
            "unlocked",
            "M6.4 9.05v-2.3a3.6 3.6 0 0 1 7.04-1.06",
            r#"<rect x="4.15" y="9.05" width="11.7" height="8" rx="1.7"/><path d="M10 12.15v1.75"/>"#
        ),
        Icon::LayerGrip => outline!(
            "layer-grip",
            "m6.8 5.55 2.75-2.3q.45-.38.9 0l2.75 2.3M5.2 8.55h9.6m-9.6 2.9h9.6m-8 3 2.75 2.3q.45.38.9 0l2.75-2.3"
        ),
        Icon::Delete => outline!(
            "delete",
            "M3.6 6.1h12.8M7.2 6.1V4.9q0-1.2 1.2-1.2h3.2q1.2 0 1.2 1.2v1.2M5.6 6.1l.85 9.25q.13 1.35 1.45 1.35h4.2q1.32 0 1.45-1.35l.85-9.25m-6 2.8.25 4.9m2.95-4.9-.25 4.9"
        ),
        Icon::ZoomIn => outline!(
            "zoom-in",
            "M6.1 8.55H11m-2.45-2.45V11m3.75 1.3 4.4 4.4",
            r#"<circle cx="8.55" cy="8.55" r="5.1"/>"#
        ),
        Icon::ZoomOut => outline!(
            "zoom-out",
            "M6.1 8.55H11m1.3 3.75 4.4 4.4",
            r#"<circle cx="8.55" cy="8.55" r="5.1"/>"#
        ),
        Icon::Add => outline!("add", "M4.2 10h11.6M10 4.2v11.6"),
        Icon::Eyedropper => outline!(
            "eyedropper",
            "m9.3 7.4 3.3 3.3-5.08 5.08q-.18.18-.42.25l-3.35.9q-.68.18-.5-.5l.9-3.35q.07-.24.25-.42L9.3 7.4Zm-.75-.75 4.8 4.8m-2.85-2.85 4.25-4.25a1.65 1.65 0 0 1 2.33 2.33l-4.25 4.25"
        ),
        Icon::PaletteManage => outline!(
            "palette-manage",
            "M10 3C5.85 3 2.6 5.95 2.6 10c0 3.8 3.1 6.65 6.55 6.65h.65c1 0 1.55-.65 1.3-1.5l-.36-1.25c-.26-.9.35-1.6 1.25-1.6h2.3c1.94 0 3.1-1.1 3.1-2.85C17.39 5.9 14.15 3 10 3Z",
            r#"<g fill="currentColor" stroke="none"><circle cx="6.15" cy="10.2" r="1.05"/><circle cx="8" cy="6.55" r="1.05"/><circle cx="12" cy="6.45" r="1.05"/><circle cx="14.45" cy="9" r="1.05"/></g>"#
        ),
        Icon::PaletteReveal => outline!(
            "palette-reveal",
            "m6.1 11.8 3.4 3.45q.5.5 1 0l3.4-3.45",
            r#"<g fill="currentColor" stroke="none"><circle cx="4.6" cy="6" r="1.6"/><circle cx="10" cy="6" r="1.6"/><circle cx="15.4" cy="6" r="1.6"/></g>"#
        ),
        Icon::PaletteFold => outline!(
            "palette-fold",
            "m6.1 8.2 3.4-3.45q.5-.5 1 0l3.4 3.45",
            r#"<g fill="currentColor" stroke="none"><circle cx="4.6" cy="14" r="1.6"/><circle cx="10" cy="14" r="1.6"/><circle cx="15.4" cy="14" r="1.6"/></g>"#
        ),
        Icon::BadgeFill => svg_icon!(
            "badge-fill",
            r#"<circle cx="10" cy="10" r="6.6" fill="none" stroke="currentColor" stroke-width="1.65"/>
               <path d="M3.4 10a6.6 6.6 0 0 0 13.2 0Z" fill="currentColor"/>"#
        ),
        Icon::BadgeNumeral => outline!(
            "badge-numeral",
            "m7.55 6.2 2.6-1.95v8.2m-2.6 0h5.2m-8.2 3.85h10.9"
        ),
        Icon::SequenceReset => outline!(
            "sequence-reset",
            "M4 8.75a6.25 6.25 0 1 1 1.2 5.2M4.05 5.55v2.65q0 .65.65.65h2.6m1.85-.15 1.4-1.15v4.9"
        ),
        Icon::SequenceRenumber => outline!(
            "sequence-renumber",
            "m3.85 4.45 1.2-.9v4.2m-1.3 3.55c.15-1.8 3.35-1.9 3.35.1 0 1.45-2.25 2.2-3.35 4h3.45m3.15-9.9h6.25m-6.25 7.25h6.25"
        ),
        Icon::More => svg_icon!(
            "more",
            r#"<g fill="currentColor"><circle cx="4.4" cy="10" r="1.65"/><circle cx="10" cy="10" r="1.65"/><circle cx="15.6" cy="10" r="1.65"/></g>"#
        ),
        Icon::Preferences => outline!(
            "preferences",
            "M8.95 2.55h2.1q.42 0 .52.42l.38 1.58 1.72.99 1.57-.47q.41-.12.62.24l1.05 1.82q.21.37-.1.66l-1.18 1.12v1.98
             l1.18 1.12q.31.29.1.66l-1.05 1.82q-.21.36-.62.24l-1.57-.47-1.72.99-.38 1.58q-.1.42-.52.42h-2.1q-.42 0-.52-.42l-.38-1.58-1.72-.99-1.57.47q-.41.12-.62-.24l-1.05-1.82q-.21-.37.1-.66l1.18-1.12V8.91L3.19 7.79q-.31-.29-.1-.66l1.05-1.82q.21-.36.62-.24l1.57.47 1.72-.99.38-1.58q.1-.42.52-.42Z",
            r#"<circle cx="10" cy="9.9" r="2.5"/>"#
        ),
        Icon::Grid => svg_icon!(
            "grid",
            r#"<g fill="none" stroke="currentColor" stroke-width="1.65"><rect x="3" y="3" width="5.35" height="5.35" rx=".85"/><rect x="11.65" y="3" width="5.35" height="5.35" rx=".85"/><rect x="3" y="11.65" width="5.35" height="5.35" rx=".85"/><rect x="11.65" y="11.65" width="5.35" height="5.35" rx=".85"/></g>"#
        ),
        Icon::Guides => outline!("guides", "M5.2 2.8v14.4m9.6-14.4v14.4M2.8 10h14.4"),
        Icon::Align => outline!(
            "align",
            "M3.2 3.35v13.3",
            r#"<g><rect x="6.65" y="4.8" width="9.95" height="4.05" rx=".8"/><rect x="6.65" y="11.5" width="6.9" height="4.05" rx=".8"/></g>"#
        ),
        Icon::Group => outline!(
            "group",
            "M8.3 4.95V4.5q0-1.35 1.35-1.35h5.9q1.35 0 1.35 1.35v7.15q0 1.35-1.35 1.35h-3.8",
            r#"<rect x="3.1" y="6.4" width="8.65" height="10.45" rx="1.35"/>"#
        ),
        Icon::ChevronDown => outline!("chevron-down", "m5.45 7.85 4.05 4.05q.5.5 1 0l4.05-4.05"),
        Icon::ChevronLeft | Icon::Collapse => {
            outline!("chevron-left", "m12.1 5.55-4.05 3.95q-.5.5 0 1l4.05 3.95")
        }
        Icon::Info => outline!(
            "info",
            "M10 9.65v3.8",
            r#"<circle cx="10" cy="10" r="6.75"/>
               <circle cx="10" cy="6.8" r=".95" fill="currentColor" stroke="none"/>"#
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_icons_are_named_and_drawn() {
        let all = [
            Icon::Capture,
            Icon::Photo,
            Icon::ScreenRec,
            Icon::Video,
            Icon::PauseRecording,
            Icon::ResumeRecording,
            Icon::StopRecording,
            Icon::Microphone,
            Icon::MicrophoneMuted,
            Icon::SystemSound,
            Icon::SystemSoundMuted,
            Icon::Region,
            Icon::Window,
            Icon::Display,
            Icon::TextSelect,
            Icon::Fullscreen,
            Icon::Confirm,
            Icon::Cancel,
            Icon::Reset,
            Icon::Select,
            Icon::Pan,
            Icon::Style,
            Icon::Pen,
            Icon::Highlighter,
            Icon::Line,
            Icon::Arrow,
            Icon::Shape,
            Icon::Rectangle,
            Icon::RoundedRectangle,
            Icon::Ellipse,
            Icon::Text,
            Icon::Effects,
            Icon::Blur,
            Icon::Pixelate,
            Icon::Redact,
            Icon::Step,
            Icon::Crop,
            Icon::RotateLeft,
            Icon::RotateRight,
            Icon::AspectRatio,
            Icon::Eraser,
            Icon::Undo,
            Icon::Redo,
            Icon::Copy,
            Icon::Save,
            Icon::Pin,
            Icon::Frame,
            Icon::Folder,
            Icon::Export,
            Icon::Layers,
            Icon::History,
            Icon::Visible,
            Icon::Hidden,
            Icon::Locked,
            Icon::Unlocked,
            Icon::LayerGrip,
            Icon::Delete,
            Icon::Fit,
            Icon::ZoomIn,
            Icon::ZoomOut,
            Icon::Add,
            Icon::Eyedropper,
            Icon::PaletteManage,
            Icon::PaletteReveal,
            Icon::PaletteFold,
            Icon::BadgeFill,
            Icon::BadgeNumeral,
            Icon::SequenceReset,
            Icon::SequenceRenumber,
            Icon::More,
            Icon::Preferences,
            Icon::Grid,
            Icon::Guides,
            Icon::Align,
            Icon::Group,
            Icon::ChevronDown,
            Icon::ChevronLeft,
            Icon::Collapse,
            Icon::Info,
        ];
        let mut renderer = rune::text::TextSystem::default();
        for icon in all {
            assert_ne!(icon.name(), "");
            let glyph = artwork(icon);
            for size in [20, 25, 30] {
                assert!(
                    renderer.icon_quad(glyph, size, [0.0, 0.0]).is_some(),
                    "{} should render at {size} pixels",
                    icon.name()
                );
            }
        }
        for icon in [Icon::Pen, Icon::ScreenRec] {
            assert!(
                renderer
                    .color_icon(artwork(icon), 20, Color::WHITE, false)
                    .is_some(),
                "{} should also render in colour",
                icon.name()
            );
        }
    }
}
