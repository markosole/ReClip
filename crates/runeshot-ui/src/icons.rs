//! Project-owned code-native icons for the `ReClip` shell.

#![allow(clippy::many_single_char_names, clippy::too_many_lines)]

use rune::{Color, El, LineCap, Path, Shape, canvas};

const STROKE: f32 = 1.75;
const RECORDING_RED: Color = Color {
    r: 0.847_058_83,
    g: 0.270_588_25,
    b: 0.243_137_26,
    a: 1.0,
};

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

pub fn icon(kind: Icon, color: Color) -> El {
    let element = match artwork(kind, color) {
        Artwork::Shape(shape) => canvas(shape),
        Artwork::Svg(svg) => rune::icon(svg, 20.0).color(color),
    };
    element.size(20.0, 20.0).a11y_hidden()
}

fn base() -> Shape {
    Shape::new().view_box(20.0, 20.0)
}
fn line(s: Shape, points: &[[f32; 2]], color: Color) -> Shape {
    s.stroke_with(points.to_vec(), false, STROKE, LineCap::Round, color)
}
fn ring(cx: f32, cy: f32, r: f32) -> Path {
    let k = r * 0.552_284_8;
    Path::new()
        .move_to([cx + r, cy])
        .cubic_to([cx + r, cy + k], [cx + k, cy + r], [cx, cy + r])
        .cubic_to([cx - k, cy + r], [cx - r, cy + k], [cx - r, cy])
        .cubic_to([cx - r, cy - k], [cx - k, cy - r], [cx, cy - r])
        .cubic_to([cx + k, cy - r], [cx + r, cy - k], [cx + r, cy])
        .close()
}

/// Filled screenshot/photo mark adapted from the supplied `screenshot-icon.svg` source.
fn photo_path() -> Path {
    Path::new()
        .move_to([74.01, 0.0])
        .line_to([74.01, 11.98])
        .line_to([19.13, 11.98])
        .cubic_to([15.20, 11.99], [11.99, 15.20], [11.98, 19.13])
        .line_to([11.98, 36.87])
        .line_to([0.0, 36.87])
        .line_to([0.0, 19.13])
        .cubic_to([0.0, 18.06], [0.09, 17.04], [0.26, 15.99])
        .cubic_to([1.17, 10.62], [4.25, 5.99], [8.82, 3.03])
        .cubic_to([11.95, 1.03], [15.42, 0.02], [19.13, 0.0])
        .line_to([74.01, 0.0])
        .close()
        .move_to([106.86, 101.52])
        .line_to([106.86, 117.52])
        .line_to([94.87, 117.52])
        .line_to([94.87, 101.52])
        .line_to([79.60, 101.52])
        .line_to([79.60, 89.53])
        .line_to([94.87, 89.53])
        .line_to([94.87, 69.72])
        .line_to([106.85, 69.72])
        .line_to([106.85, 89.53])
        .line_to([122.88, 89.53])
        .line_to([122.88, 101.51])
        .line_to([106.86, 101.51])
        .line_to([106.86, 101.52])
        .close()
        .move_to([0.0, 48.85])
        .line_to([11.98, 48.85])
        .line_to([11.98, 82.38])
        .cubic_to([11.99, 85.07], [13.50, 87.50], [15.88, 88.74])
        .line_to([10.40, 99.40])
        .cubic_to([6.43, 97.34], [3.34, 94.04], [1.56, 89.94])
        .cubic_to([0.52, 87.51], [0.01, 85.02], [0.0, 82.39])
        .line_to([0.0, 48.85])
        .close()
        .move_to([24.89, 101.52])
        .line_to([24.89, 89.53])
        .line_to([67.62, 89.53])
        .line_to([67.62, 101.51])
        .line_to([24.89, 101.51])
        .line_to([24.89, 101.52])
        .close()
        .move_to([106.85, 57.74])
        .line_to([94.87, 57.74])
        .line_to([94.87, 19.13])
        .cubic_to([94.86, 15.20], [91.65, 11.99], [87.72, 11.98])
        .line_to([85.99, 11.98])
        .line_to([85.99, 0.0])
        .line_to([87.72, 0.0])
        .cubic_to([88.79, 0.0], [89.81, 0.09], [90.86, 0.26])
        .cubic_to([96.23, 1.17], [100.86, 4.25], [103.82, 8.82])
        .cubic_to([105.82, 11.95], [106.83, 15.42], [106.85, 19.13])
        .line_to([106.85, 57.74])
        .close()
}
fn rect(s: Shape, x: f32, y: f32, w: f32, h: f32, color: Color) -> Shape {
    s.stroke_with(
        vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        true,
        STROKE,
        LineCap::Round,
        color,
    )
}

enum Artwork {
    Shape(Shape),
    Svg(&'static rune::Icon),
}

fn artwork(kind: Icon, color: Color) -> Artwork {
    let s = base();
    Artwork::Shape(match kind {
        Icon::Capture => rect(s, 3.0, 6.0, 14.0, 10.0, color).stroke_path(
            &ring(10.0, 11.0, 3.0),
            STROKE,
            LineCap::Round,
            color,
        ),
        Icon::PauseRecording => s
            .line([7.0, 4.0], [7.0, 16.0], 3.0, LineCap::Round, color)
            .line([13.0, 4.0], [13.0, 16.0], 3.0, LineCap::Round, color),
        Icon::ResumeRecording => s.fill_path(
            &Path::new()
                .move_to([6.0, 3.0])
                .line_to([17.0, 10.0])
                .line_to([6.0, 17.0])
                .close(),
            color,
        ),
        Icon::StopRecording => rect(s, 5.0, 5.0, 10.0, 10.0, color),
        Icon::Microphone | Icon::MicrophoneMuted => {
            let s = s
                .line([10.0, 5.5], [10.0, 10.0], 5.0, LineCap::Round, color)
                .stroke_path(
                    &Path::new().move_to([4.6, 9.5]).cubic_to(
                        [4.6, 17.0],
                        [15.4, 17.0],
                        [15.4, 9.5],
                    ),
                    STROKE,
                    LineCap::Round,
                    color,
                )
                .line([10.0, 15.5], [10.0, 18.0], STROKE, LineCap::Round, color);
            if kind == Icon::MicrophoneMuted {
                s.line([3.0, 3.0], [17.0, 17.0], STROKE, LineCap::Round, color)
            } else {
                s
            }
        }
        Icon::SystemSound | Icon::SystemSoundMuted => {
            let s = s.fill_path(
                &Path::new()
                    .move_to([2.0, 7.0])
                    .line_to([5.5, 7.0])
                    .line_to([10.0, 3.0])
                    .line_to([10.0, 17.0])
                    .line_to([5.5, 13.0])
                    .line_to([2.0, 13.0])
                    .close(),
                color,
            );
            if kind == Icon::SystemSoundMuted {
                s.line([13.0, 8.0], [18.0, 13.0], STROKE, LineCap::Round, color)
                    .line([18.0, 8.0], [13.0, 13.0], STROKE, LineCap::Round, color)
            } else {
                s.stroke_path(
                    &Path::new()
                        .move_to([13.0, 6.5])
                        .quad_to([16.5, 10.0], [13.0, 13.5])
                        .move_to([15.6, 4.0])
                        .quad_to([21.0, 10.0], [15.6, 16.0]),
                    STROKE,
                    LineCap::Round,
                    color,
                )
            }
        }
        Icon::Photo => Shape::new()
            .view_box(122.88, 117.52)
            .fill_path(&photo_path(), color),
        Icon::ScreenRec => s
            .stroke(vec![[6.0, 1.0], [1.0, 1.0], [1.0, 6.0]], STROKE, color)
            .stroke(vec![[14.0, 1.0], [19.0, 1.0], [19.0, 6.0]], STROKE, color)
            .stroke(vec![[1.0, 14.0], [1.0, 19.0], [6.0, 19.0]], STROKE, color)
            .stroke(
                vec![[14.0, 19.0], [19.0, 19.0], [19.0, 14.0]],
                STROKE,
                color,
            )
            .stroke_path(&ring(10.0, 7.2, 3.2), 2.0, LineCap::Round, RECORDING_RED)
            .stroke(
                vec![
                    [4.6, 15.9],
                    [4.6, 13.0],
                    [5.9, 13.0],
                    [6.4, 13.6],
                    [5.9, 14.2],
                    [4.6, 14.2],
                ],
                0.68,
                color,
            )
            .line([5.7, 14.2], [6.6, 15.9], 0.68, LineCap::Round, color)
            .stroke(
                vec![[10.2, 13.0], [8.2, 13.0], [8.2, 15.9], [10.2, 15.9]],
                0.68,
                color,
            )
            .line([8.2, 14.4], [9.9, 14.4], 0.68, LineCap::Round, color)
            .stroke(
                vec![
                    [15.4, 13.3],
                    [14.5, 12.9],
                    [13.4, 13.3],
                    [13.1, 14.4],
                    [13.4, 15.6],
                    [14.5, 16.0],
                    [15.4, 15.6],
                ],
                0.68,
                color,
            ),
        Icon::Video => rect(s, 3.0, 5.0, 11.0, 10.0, color).stroke_with(
            vec![[14.0, 8.0], [17.0, 6.5], [17.0, 13.5], [14.0, 12.0]],
            false,
            STROKE,
            LineCap::Round,
            color,
        ),
        Icon::Region => s
            .stroke(vec![[8.0, 3.0], [3.0, 3.0], [3.0, 8.0]], STROKE, color)
            .stroke(vec![[12.0, 3.0], [17.0, 3.0], [17.0, 8.0]], STROKE, color)
            .stroke(vec![[3.0, 12.0], [3.0, 17.0], [8.0, 17.0]], STROKE, color)
            .stroke(
                vec![[12.0, 17.0], [17.0, 17.0], [17.0, 12.0]],
                STROKE,
                color,
            ),
        Icon::Window => rect(s, 3.0, 4.0, 14.0, 12.0, color).line(
            [3.0, 7.5],
            [17.0, 7.5],
            STROKE,
            LineCap::Round,
            color,
        ),
        Icon::Display => rect(s, 2.5, 3.0, 15.0, 11.5, color)
            .line([10.0, 14.5], [10.0, 17.0], STROKE, LineCap::Round, color)
            .line([6.5, 17.0], [13.5, 17.0], STROKE, LineCap::Round, color),
        Icon::TextSelect => s
            .stroke(vec![[7.0, 2.5], [2.5, 2.5], [2.5, 7.0]], STROKE, color)
            .stroke(vec![[13.0, 2.5], [17.5, 2.5], [17.5, 7.0]], STROKE, color)
            .stroke(vec![[2.5, 13.0], [2.5, 17.5], [7.0, 17.5]], STROKE, color)
            .stroke(
                vec![[13.0, 17.5], [17.5, 17.5], [17.5, 13.0]],
                STROKE,
                color,
            )
            .line([6.5, 7.0], [13.5, 7.0], STROKE, LineCap::Round, color)
            .line([10.0, 7.0], [10.0, 13.5], STROKE, LineCap::Round, color),
        Icon::Confirm => line(s, &[[3.0, 10.0], [8.0, 15.0], [17.0, 5.0]], color),
        Icon::Cancel => s
            .line([4.0, 4.0], [16.0, 16.0], STROKE, LineCap::Round, color)
            .line([16.0, 4.0], [4.0, 16.0], STROKE, LineCap::Round, color),
        Icon::Reset => line(
            s,
            &[
                [5.0, 7.0],
                [3.0, 10.0],
                [6.0, 11.0],
                [3.0, 10.0],
                [4.5, 6.0],
                [8.0, 3.5],
                [12.5, 4.0],
                [16.0, 7.0],
                [16.5, 11.5],
                [14.0, 15.0],
                [9.5, 16.5],
                [6.0, 14.5],
            ],
            color,
        ),
        Icon::Select => s.stroke_svg("M5.4 3.8 15 10.2l-4.6.6 2 4.2-1.9.9-2.1-4.2-3 3z", 1.2, LineCap::Round, color),
        Icon::Pan => line(
            s,
            &[
                [4.0, 10.0],
                [7.0, 15.8],
                [13.0, 15.8],
                [16.0, 11.0],
                [15.5, 6.0],
                [13.5, 6.0],
                [13.5, 9.0],
                [13.0, 4.0],
                [11.0, 4.0],
                [11.0, 8.0],
                [10.0, 3.0],
                [8.0, 3.0],
                [8.0, 10.0],
                [6.0, 7.0],
                [4.0, 8.0],
                [4.0, 10.0],
            ],
            color,
        ),
        Icon::Style => s.stroke_svg("M3 6h8m3 0h3M3 14h3m3 0h8", 1.5, LineCap::Round, color)
            .stroke_path(&ring(12.5,6.0,1.8),1.5,LineCap::Round,color)
            .stroke_path(&ring(7.5,14.0,1.8),1.5,LineCap::Round,color),
        Icon::Pen => s.stroke_svg("m3.3 16.7 1.1-4.2 6.7-6.7 3.1 3.1-6.7 6.7z M5.1 12l2.9 2.9", 1.5, LineCap::Round, color)
            .fill_svg(
                "M11.5 5.4l2.3-2.3q.4-.4.8 0l2.3 2.3q.4.4 0 .8l-2.3 2.3q-.4.4-.8 0l-2.3-2.3q-.4-.4 0-.8Z",
                Color { r: 0.95, g: 0.27, b: 0.24, a: 1.0 },
            ),
        Icon::Highlighter => s.stroke_svg("m5 11.5 6.7-8.2 4.6 3.8-6.8 8.2z M5.7 12.4l-2 2.7 2.8 1.1 1.7-2", 1.5, LineCap::Round, color)
            .line([2.8,17.4],[10.6,17.4],1.5,LineCap::Round,color),
        Icon::Line => s.line([3.0, 16.0], [17.0, 4.0], STROKE, LineCap::Round, color),
        Icon::Arrow => line(s, &[[3.0, 16.0], [16.5, 3.5], [15.0, 9.0]], color).line(
            [16.5, 3.5],
            [11.0, 5.0],
            STROKE,
            LineCap::Round,
            color,
        ),
        Icon::Shape => s.stroke_svg("M9 6a4 4 0 1 0-3.4 5.1 M8.8 8.2h7.6q.8 0 .8.8v7.4q0 .8-.8.8H8.8q-.8 0-.8-.8V9q0-.8.8-.8Z", 1.5, LineCap::Round, color),
        Icon::Rectangle => rect(s, 3.0, 4.0, 14.0, 12.0, color),
        Icon::RoundedRectangle => s.stroke_svg("M6 4.1h8a2.7 2.7 0 0 1 2.7 2.7v6.4a2.7 2.7 0 0 1-2.7 2.7H6a2.7 2.7 0 0 1-2.7-2.7V6.8A2.7 2.7 0 0 1 6 4.1Z", 1.5, LineCap::Round, color),
        Icon::Ellipse => s.stroke_svg("M17 10a7 5.5 0 1 1-14 0 7 5.5 0 1 1 14 0Z", 1.5, LineCap::Round, color),
        Icon::Text => s
            .line([4.0, 4.0], [16.0, 4.0], STROKE, LineCap::Round, color)
            .line([10.0, 4.0], [10.0, 16.0], STROKE, LineCap::Round, color)
            .line([7.0, 16.0], [13.0, 16.0], STROKE, LineCap::Round, color),
        Icon::Effects => return Artwork::Svg(&rune::Icon { name: "runeshot-effects", view: 20.0, body: include_str!("../assets/icons/effects.svg") }),
        Icon::Blur => return Artwork::Svg(&rune::Icon { name: "runeshot-blur", view: 20.0, body: include_str!("../assets/icons/blur.svg") }),
        Icon::Pixelate => return Artwork::Svg(&rune::Icon { name: "runeshot-pixelate", view: 20.0, body: include_str!("../assets/icons/pixelate.svg") }),
        Icon::Redact => return Artwork::Svg(&rune::Icon { name: "runeshot-redact", view: 20.0, body: include_str!("../assets/icons/redact.svg") }),
        Icon::Step => s
            .stroke_path(&ring(10.0, 10.0, 7.0), STROKE, LineCap::Round, color)
            .stroke(vec![[8.5, 7.0], [10.5, 5.8], [10.5, 14.0]], STROKE, color)
            .line([8.5, 14.0], [12.5, 14.0], STROKE, LineCap::Round, color),
        Icon::Crop => line(s, &[[4.0, 2.5], [4.0, 14.5], [16.5, 14.5]], color).stroke(
            vec![[2.5, 5.0], [14.5, 5.0], [14.5, 17.0]],
            STROKE,
            color,
        ),
        Icon::Eraser => line(
            s,
            &[
                [4.0, 12.5],
                [12.0, 4.0],
                [16.5, 8.3],
                [9.0, 16.0],
                [5.5, 16.0],
                [4.0, 12.5],
            ],
            color,
        )
        .line([8.0, 8.2], [12.5, 12.2], STROKE, LineCap::Round, color),
        Icon::Undo | Icon::Redo => {
            let flip = if kind == Icon::Undo { 1.0 } else { -1.0 };
            let x = |v: f32| 10.0 + (v - 10.0) * flip;
            line(s, &[[x(7.0), 5.0], [x(3.0), 8.5], [x(7.0), 12.0]], color).stroke(
                vec![
                    [x(3.0), 8.5],
                    [x(12.0), 8.5],
                    [x(16.5), 12.0],
                    [x(16.5), 15.5],
                ],
                STROKE,
                color,
            )
        }
        Icon::Copy => s.stroke_svg("M6 12H4.4a1.4 1.4 0 0 1-1.4-1.4V4.4A1.4 1.4 0 0 1 4.4 3H11a1.4 1.4 0 0 1 1.4 1.4V6 M8.6 7.8h6.9q1.2 0 1.2 1.2v7q0 1.2-1.2 1.2H8.6q-1.2 0-1.2-1.2V9q0-1.2 1.2-1.2Z", 1.5, LineCap::Round, color),
        Icon::Save => s.stroke_svg("M4 3.4h9.4L17 7v8.5q0 1.1-1.1 1.1H4q-1.1 0-1.1-1.1V4.5q0-1.1 1.1-1.1Z M6 3.5v4.4h6.3V3.5 M6.3 16.5v-5.3h7.3v5.3", 1.5, LineCap::Round, color),
        Icon::Pin => s.stroke_svg("m10.3 3 6.7 6.7 M11 3.8l-4.2 4.3-2.2.3-.8.8 7 7 .8-.8.3-2.2 4.3-4.2 M7.4 12.6l-4.2 4.2", 1.5, LineCap::Round, color),
        Icon::Frame => s.stroke_svg("M3 3h14v14H3z M6 6h8v8H6z", 1.5, LineCap::Round, color),
        Icon::Folder => line(
            s,
            &[
                [2.0, 6.0],
                [2.0, 4.5],
                [7.5, 4.5],
                [9.5, 6.5],
                [18.0, 6.5],
                [18.0, 15.5],
                [2.0, 15.5],
                [2.0, 6.0],
            ],
            color,
        ),
        Icon::Export => line(s, &[[10.0, 13.0], [10.0, 3.0], [6.5, 6.5]], color)
            .line([10.0, 3.0], [13.5, 6.5], STROKE, LineCap::Round, color)
            .stroke(
                vec![[4.0, 10.5], [4.0, 17.0], [16.0, 17.0], [16.0, 10.5]],
                STROKE,
                color,
            ),
        Icon::Layers => line(
            s,
            &[
                [3.0, 7.0],
                [10.0, 3.0],
                [17.0, 7.0],
                [10.0, 11.0],
                [3.0, 7.0],
            ],
            color,
        )
        .stroke(vec![[3.0, 11.0], [10.0, 15.0], [17.0, 11.0]], STROKE, color)
        .stroke(vec![[3.0, 14.5], [10.0, 18.0], [17.0, 14.5]], STROKE, color),
        Icon::History => s
            .stroke_path(&ring(10.0, 10.0, 6.5), STROKE, LineCap::Round, color)
            .stroke(vec![[10.0, 6.0], [10.0, 10.0], [13.0, 12.0]], STROKE, color),
        Icon::Visible => s
            .stroke_path(
                &Path::new()
                    .move_to([2.1, 10.0])
                    .cubic_to([6.2, 3.1], [13.8, 3.1], [17.9, 10.0])
                    .cubic_to([13.8, 16.9], [6.2, 16.9], [2.1, 10.0])
                    .close(),
                STROKE,
                LineCap::Round,
                color,
            )
            .fill_path(&ring(10.0, 10.0, 2.3), color),
        Icon::Hidden => s
            .stroke_path(
                &Path::new()
                    .move_to([8.5, 5.0])
                    .cubic_to([12.3, 4.4], [15.4, 6.3], [17.9, 10.0])
                    .cubic_to([17.3, 11.0], [16.5, 11.9], [15.7, 12.6])
                    .move_to([11.5, 15.0])
                    .cubic_to([7.7, 15.6], [4.6, 13.7], [2.1, 10.0])
                    .cubic_to([2.7, 9.0], [3.5, 8.1], [4.3, 7.4]),
                STROKE,
                LineCap::Round,
                color,
            )
            .line([3.0, 3.0], [17.0, 17.0], STROKE, LineCap::Round, color),
        Icon::Locked | Icon::Unlocked => {
            let shackle = if kind == Icon::Locked {
                Path::new()
                    .move_to([6.4, 9.0])
                    .line_to([6.4, 6.5])
                    .cubic_to([6.4, 2.0], [13.6, 2.0], [13.6, 6.5])
                    .line_to([13.6, 9.0])
            } else {
                Path::new()
                    .move_to([6.4, 9.0])
                    .line_to([6.4, 6.5])
                    .cubic_to([6.4, 2.4], [12.5, 1.9], [13.6, 5.4])
            };
            s.stroke_path(&shackle, STROKE, LineCap::Round, color)
                .stroke_path(
                    &Path::new()
                        .move_to([5.4, 9.0])
                        .line_to([14.6, 9.0])
                        .cubic_to([15.6, 9.0], [16.0, 9.5], [16.0, 10.5])
                        .line_to([16.0, 15.7])
                        .cubic_to([16.0, 16.7], [15.6, 17.2], [14.6, 17.2])
                        .line_to([5.4, 17.2])
                        .cubic_to([4.4, 17.2], [4.0, 16.7], [4.0, 15.7])
                        .line_to([4.0, 10.5])
                        .cubic_to([4.0, 9.5], [4.4, 9.0], [5.4, 9.0])
                        .close(),
                    STROKE,
                    LineCap::Round,
                    color,
                )
                .line([10.0, 12.2], [10.0, 14.0], STROKE, LineCap::Round, color)
        }
        Icon::LayerGrip => line(s, &[[6.7, 5.5], [10.0, 2.7], [13.3, 5.5]], color)
            .stroke(vec![[6.7, 14.5], [10.0, 17.3], [13.3, 14.5]], STROKE, color)
            .line([5.0, 8.5], [15.0, 8.5], STROKE, LineCap::Round, color)
            .line([5.0, 11.5], [15.0, 11.5], STROKE, LineCap::Round, color),
        Icon::Delete => line(s, &[[4.0, 6.0], [16.0, 6.0]], color)
            .stroke(
                vec![[6.0, 6.0], [7.0, 17.0], [13.0, 17.0], [14.0, 6.0]],
                STROKE,
                color,
            )
            .stroke(
                vec![[7.0, 6.0], [8.0, 3.5], [12.0, 3.5], [13.0, 6.0]],
                STROKE,
                color,
            ),
        Icon::Fullscreen | Icon::Fit => line(s, &[[8.0, 3.0], [3.0, 3.0], [3.0, 8.0]], color)
            .stroke(vec![[12.0, 3.0], [17.0, 3.0], [17.0, 8.0]], STROKE, color)
            .stroke(vec![[3.0, 12.0], [3.0, 17.0], [8.0, 17.0]], STROKE, color)
            .stroke(
                vec![[17.0, 12.0], [17.0, 17.0], [12.0, 17.0]],
                STROKE,
                color,
            ),
        Icon::ZoomIn | Icon::ZoomOut => {
            let mut v = s
                .stroke_path(&ring(8.5, 8.5, 5.2), STROKE, LineCap::Round, color)
                .line([12.3, 12.3], [17.0, 17.0], STROKE, LineCap::Round, color)
                .line([5.8, 8.5], [11.2, 8.5], STROKE, LineCap::Round, color);
            if kind == Icon::ZoomIn {
                v = v.line([8.5, 5.8], [8.5, 11.2], STROKE, LineCap::Round, color);
            }
            v
        }
        Icon::Add => s
            .line([4.0, 10.0], [16.0, 10.0], STROKE, LineCap::Round, color)
            .line([10.0, 4.0], [10.0, 16.0], STROKE, LineCap::Round, color),
        Icon::Eyedropper => s
            .stroke_svg(
                "M9.3 7.4 12.6 10.7 7.4 15.9 3 17 4.1 12.6Z M8.8 6.9l4.3 4.3 M10.5 8.6l4.3-4.3a1.65 1.65 0 0 1 2.3 2.3l-4.3 4.3",
                STROKE,
                LineCap::Round,
                color,
            ),
        Icon::PaletteManage => s
            .stroke_svg(
                "M10 2.8c-4.3 0-7.7 3.1-7.7 7.2 0 3.8 3.1 6.7 6.5 6.7h1c1 0 1.5-.7 1.3-1.5l-.4-1.4c-.2-.8.4-1.5 1.2-1.5h2.4c2.1 0 3.5-1.3 3.5-3.1 0-3.6-3.5-6.4-7.8-6.4Z",
                1.4,
                LineCap::Round,
                color,
            )
            .fill_path(&ring(6.0, 10.1, 1.1), color)
            .fill_path(&ring(8.0, 6.4, 1.1), color)
            .fill_path(&ring(12.1, 6.3, 1.1), color)
            .fill_path(&ring(14.6, 9.0, 1.1), color),
        Icon::PaletteReveal | Icon::PaletteFold => {
            let expanded = kind == Icon::PaletteFold;
            let (swatch_y, edge_y, tip_y) = if expanded {
                (14.0, 8.5, 4.5)
            } else {
                (6.0, 11.5, 15.5)
            };
            line(
                s.fill_path(&ring(4.5, swatch_y, 1.7), color)
                    .fill_path(&ring(10.0, swatch_y, 1.7), color)
                    .fill_path(&ring(15.5, swatch_y, 1.7), color),
                &[[6.0, edge_y], [10.0, tip_y], [14.0, edge_y]],
                color,
            )
        }
        Icon::BadgeFill => s
            .stroke_path(&ring(10.0, 10.0, 6.8), 1.4, LineCap::Round, color)
            .fill_path(
                &Path::new()
                    .move_to([3.8, 10.0])
                    .cubic_to([3.8, 13.4], [6.6, 16.2], [10.0, 16.2])
                    .cubic_to([13.4, 16.2], [16.2, 13.4], [16.2, 10.0])
                    .close(),
                color,
            ),
        Icon::BadgeNumeral => s.stroke_svg(
            "M7.2 6.4 10.2 4.2v8.5M7.4 12.7h5.7M4.4 16.7h11.2",
            STROKE,
            LineCap::Round,
            color,
        ),
        Icon::SequenceReset => s.stroke_svg(
            "M4.1 9A6.4 6.4 0 1 1 5.1 14M4.1 9l.1-3.6M4.1 9l3.5-.6M9.1 8.4l1.5-1v5.2",
            1.5,
            LineCap::Round,
            color,
        ),
        Icon::SequenceRenumber => s.stroke_svg(
            "m3.8 4.4 1.2-.9v4.4M3.8 11.2c.1-2 3.4-1.9 3.4.1 0 1.5-2.3 2.1-3.4 4.1h3.5M10.5 5.4h6.2M10.5 12.7h6.2",
            1.5,
            LineCap::Round,
            color,
        ),
        Icon::More => s
            .stroke_path(&ring(4.0, 10.0, 1.0), STROKE, LineCap::Round, color)
            .stroke_path(&ring(10.0, 10.0, 1.0), STROKE, LineCap::Round, color)
            .stroke_path(&ring(16.0, 10.0, 1.0), STROKE, LineCap::Round, color),
        Icon::Preferences => s
            .stroke_with(
                vec![
                    [8.5, 2.0],
                    [11.5, 2.0],
                    [12.0, 4.0],
                    [13.3, 4.8],
                    [15.3, 4.2],
                    [17.0, 7.0],
                    [15.4, 8.5],
                    [15.4, 10.8],
                    [17.0, 12.5],
                    [15.3, 15.4],
                    [13.1, 14.9],
                    [11.9, 15.6],
                    [11.4, 18.0],
                    [8.6, 18.0],
                    [8.0, 15.6],
                    [6.7, 14.9],
                    [4.7, 15.5],
                    [3.0, 12.6],
                    [4.5, 11.0],
                    [4.5, 9.0],
                    [3.0, 7.4],
                    [4.7, 4.5],
                    [6.7, 5.0],
                    [8.0, 4.1],
                ],
                true,
                1.5,
                LineCap::Round,
                color,
            )
            .stroke_path(&ring(10.0, 10.0, 2.6), 1.5, LineCap::Round, color),
        Icon::Grid => rect(
            rect(
                rect(
                    rect(s, 2.5, 2.5, 6.0, 6.0, color),
                    11.5,
                    2.5,
                    6.0,
                    6.0,
                    color,
                ),
                2.5,
                11.5,
                6.0,
                6.0,
                color,
            ),
            11.5,
            11.5,
            6.0,
            6.0,
            color,
        ),
        Icon::Guides => s
            .line([5.0, 2.0], [5.0, 18.0], STROKE, LineCap::Round, color)
            .line([15.0, 2.0], [15.0, 18.0], STROKE, LineCap::Round, color)
            .line([2.0, 10.0], [18.0, 10.0], STROKE, LineCap::Round, color),
        Icon::Align => s
            .line([3.0, 3.0], [3.0, 17.0], STROKE, LineCap::Round, color)
            .stroke_with(
                vec![[6.0, 5.0], [16.0, 5.0], [16.0, 9.0], [6.0, 9.0]],
                true,
                STROKE,
                LineCap::Round,
                color,
            )
            .stroke_with(
                vec![[6.0, 12.0], [13.0, 12.0], [13.0, 16.0], [6.0, 16.0]],
                true,
                STROKE,
                LineCap::Round,
                color,
            ),
        Icon::Group => rect(
            rect(s, 2.5, 5.0, 9.0, 10.0, color),
            8.5,
            3.0,
            9.0,
            10.0,
            color,
        ),
        Icon::ChevronDown => line(s, &[[5.0, 7.5], [10.0, 12.5], [15.0, 7.5]], color),
        Icon::ChevronLeft | Icon::Collapse => {
            line(s, &[[12.5, 5.0], [7.5, 10.0], [12.5, 15.0]], color)
        }
        Icon::Info => s
            .stroke_path(&ring(10.0, 10.0, 7.0), STROKE, LineCap::Round, color)
            .fill_path(&ring(10.0, 6.7, 0.9), color)
            .line([10.0, 9.6], [10.0, 13.4], STROKE, LineCap::Round, color),
    })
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
            Icon::Eraser,
            Icon::Undo,
            Icon::Redo,
            Icon::Copy,
            Icon::Save,
            Icon::Pin,
            Icon::Frame,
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
            Icon::ChevronLeft,
            Icon::Info,
        ];
        for icon in all {
            assert_ne!(icon.name(), "");
            match artwork(icon, Color::WHITE) {
                Artwork::Shape(shape) => assert!(!shape.is_empty()),
                Artwork::Svg(svg) => assert!(svg.body.contains("<path")),
            }
        }
    }
}
