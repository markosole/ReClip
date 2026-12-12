use super::*;
use rune::{LineCap as GlyphCap, Shape, canvas};

fn icon_choices<T: Copy + PartialEq + 'static, const N: usize>(
    palette: &Palette,
    label: &'static str,
    current: T,
    choices: [(&'static str, &'static str, T); N],
    glyph: impl Fn(T, Color) -> Shape,
    select: impl Fn(&mut State, T) + Copy + 'static,
) -> El {
    col()
        .w_full()
        .gap(4.)
        .role("group")
        .label(label)
        .child(text(label).font(palette.label()).color(palette.muted))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(4.)
                .children(choices.map(|(key, name, value)| {
                    let active = current == value;
                    let ink = if active {
                        palette.accent_text
                    } else {
                        palette.control_text
                    };
                    el().key(key)
                        .role("button")
                        .label(name)
                        .help(name)
                        .checked(active)
                        .focusable(true)
                        .focus_ring(2., 1., palette.accent)
                        .cursor(Cursor::Pointer)
                        .size(34., 30.)
                        .center()
                        .radius(5.)
                        .border(
                            1.,
                            if active {
                                palette.accent
                            } else {
                                palette.border
                            },
                        )
                        .fill(if active {
                            palette.accent_soft
                        } else {
                            palette.surface
                        })
                        .hover(palette.surface_hover)
                        .press(palette.accent_soft)
                        .child(canvas(glyph(value, ink)).size(23., 20.).a11y_hidden())
                        .on_press(move |s: &mut State| select(s, value))
                })),
        )
}

pub(super) fn pattern(palette: &Palette, tool: EditorTool, current: StrokePattern) -> El {
    icon_choices(
        palette,
        "Stroke style",
        current,
        [
            ("stroke-solid", "Solid stroke", StrokePattern::Solid),
            ("stroke-dash", "Dashed stroke", StrokePattern::Dash),
            ("stroke-dot", "Dotted stroke", StrokePattern::Dot),
        ],
        |value, ink| {
            let shape = Shape::new().view_box(24., 20.);
            match value {
                StrokePattern::Solid => shape.line([3., 10.], [21., 10.], 2., GlyphCap::Round, ink),
                StrokePattern::Dash => [(3., 7.), (10., 14.), (17., 21.)]
                    .into_iter()
                    .fold(shape, |shape, (a, b)| {
                        shape.line([a, 10.], [b, 10.], 2., GlyphCap::Butt, ink)
                    }),
                StrokePattern::Dot => [4., 9.3, 14.7, 20.].into_iter().fold(shape, |shape, x| {
                    shape.line([x, 10.], [x + 0.01, 10.], 2.6, GlyphCap::Round, ink)
                }),
            }
        },
        move |s, value| s.change_annotation_options(tool, |o| o.pattern = value),
    )
}

pub(super) fn cap(palette: &Palette, tool: EditorTool, current: LineCap) -> El {
    icon_choices(
        palette,
        "Cap",
        current,
        [
            ("cap-round", "Round cap", LineCap::Round),
            ("cap-square", "Square cap", LineCap::Square),
        ],
        |value, ink| {
            let (left, right, cap) = if value == LineCap::Round {
                (6., 18., GlyphCap::Round)
            } else {
                (3., 21., GlyphCap::Butt)
            };
            Shape::new()
                .view_box(24., 20.)
                .line([left, 10.], [right, 10.], 6., cap, ink)
        },
        move |s, value| s.change_annotation_options(tool, |o| o.cap = value),
    )
}

fn head_glyph(head: ArrowHead, start: bool, ink: Color) -> Shape {
    let point = |x, y| [if start { 24. - x } else { x }, y];
    let shape = Shape::new().view_box(24., 20.);
    let line_end = match head {
        ArrowHead::None | ArrowHead::Open => 21.,
        ArrowHead::Triangle => 13.,
        ArrowHead::Circle | ArrowHead::Diamond => 17.,
    };
    let shape = shape.line(
        point(3., 10.),
        point(line_end, 10.),
        1.8,
        GlyphCap::Butt,
        ink,
    );
    match head {
        ArrowHead::None => shape,
        ArrowHead::Triangle => shape.fill([point(12., 5.), point(21., 10.), point(12., 15.)], ink),
        ArrowHead::Open => shape.stroke_with(
            vec![point(14., 5.), point(21., 10.), point(14., 15.)],
            false,
            1.8,
            GlyphCap::Round,
            ink,
        ),
        ArrowHead::Circle => {
            shape.line(point(17., 10.), point(17.01, 10.), 8., GlyphCap::Round, ink)
        }
        ArrowHead::Diamond => shape.fill(
            [
                point(12., 10.),
                point(16.5, 5.),
                point(21., 10.),
                point(16.5, 15.),
            ],
            ink,
        ),
    }
}

pub(super) fn heads(palette: &Palette, tool: EditorTool, start: bool, current: ArrowHead) -> El {
    let (label, choices) = if start {
        (
            "Start head",
            [
                ("start-head-none", "No start head", ArrowHead::None),
                (
                    "start-head-triangle",
                    "Triangle start head",
                    ArrowHead::Triangle,
                ),
                ("start-head-open", "Open start head", ArrowHead::Open),
                ("start-head-circle", "Circle start head", ArrowHead::Circle),
                (
                    "start-head-diamond",
                    "Diamond start head",
                    ArrowHead::Diamond,
                ),
            ],
        )
    } else {
        (
            "End head",
            [
                ("end-head-none", "No end head", ArrowHead::None),
                (
                    "end-head-triangle",
                    "Triangle end head",
                    ArrowHead::Triangle,
                ),
                ("end-head-open", "Open end head", ArrowHead::Open),
                ("end-head-circle", "Circle end head", ArrowHead::Circle),
                ("end-head-diamond", "Diamond end head", ArrowHead::Diamond),
            ],
        )
    };
    icon_choices(
        palette,
        label,
        current,
        choices,
        |value, ink| head_glyph(value, start, ink),
        move |s, value| {
            s.change_annotation_options(tool, |o| {
                if start {
                    o.start_head = value;
                } else {
                    o.end_head = value;
                }
            })
        },
    )
}
