use super::*;
use crate::style_inspector::{
    annotation_palette_controls, inspector_icon_button, stroke_width_controls,
};

fn crop_geometry(state: &State, palette: &Palette, r: DocumentRect) -> El {
    let mut list = col().w_full().gap(3.);
    for (i, (label, value)) in [
        ("X", r.left()),
        ("Y", r.top()),
        ("Width", r.size().width()),
        ("Height", r.size().height()),
    ]
    .into_iter()
    .enumerate()
    {
        let baseline = format!("{value:.0}");
        let fallback = rune::TextEdit::new(&baseline);
        let current = state.annotations.crop_inputs[i]
            .as_ref()
            .unwrap_or(&fallback);
        let input = rune::text_input(current, palette.label())
            .single_line()
            .key(format!("crop-{label}"))
            .label(format!("Crop {label} in image pixels"))
            .h(row_height(28., palette.label(), 6.))
            .w((palette.label().size * 4.5 + 12.).max(78.))
            .px(6.)
            .align(Align::Center)
            .align_y(Align::Center)
            .radius(5.)
            .border(1., palette.border)
            .color(palette.control_text)
            .fill(palette.surface)
            .caret(palette.control_text, palette.accent_soft)
            .on_edit(move |s: &mut State| {
                s.annotations.crop_inputs[i].get_or_insert_with(|| rune::TextEdit::new(&baseline))
            })
            .on_submit(move |s: &mut State, tx| {
                s.finish_crop_field(i);
                tx.focus("capture-canvas", true);
            })
            .on_focus_change(move |s: &mut State, focus, _| {
                if !focus {
                    s.finish_crop_field(i);
                }
            })
            .on_input_key(move |s: &mut State, e, tx| {
                if e.key == Key::Escape {
                    s.annotations.crop_inputs[i] = None;
                    tx.focus("capture-canvas", true);
                    true
                } else {
                    false
                }
            });
        list = list.child(
            row()
                .w_full()
                .center_y()
                .gap(5.)
                .child(
                    text(format!("{label} (px)"))
                        .grow(1.)
                        .min_w(0.)
                        .wrap()
                        .font(palette.label())
                        .color(palette.muted),
                )
                .child(input),
        );
    }
    list
}

fn crop_controls(state: &State, palette: &Palette) -> El {
    let aspect = match state.annotations.aspect {
        Some(1.) => "1:1",
        Some(ratio) if ratio == 16. / 9. => "16:9",
        Some(ratio) if ratio == 4. / 3. => "4:3",
        _ => "Free",
    };
    let control = |key, label, glyph| inspector_icon_button(palette, key, label, glyph, false);
    let mut panel = col().w_full().gap(5.).child(
        row()
            .w_full()
            .center_y()
            .gap(4.)
            .child(
                control("crop-rotate-left", "Rotate left", Icon::RotateLeft)
                    .on_press(|s: &mut State| s.rotate_crop(false)),
            )
            .child(
                control("crop-rotate-right", "Rotate right", Icon::RotateRight)
                    .on_press(|s: &mut State| s.rotate_crop(true)),
            )
            .child(
                control("crop-reset", "Restore full image", Icon::Fullscreen).on_press(
                    |s: &mut State| {
                        s.prepare_annotations();
                        if let Some(runtime) = s.document_runtime() {
                            let size = runtime.editor().document().canvas_size();
                            s.annotations.pending_crop =
                                DocumentRect::from_xywh(0., 0., size.width(), size.height()).ok();
                        }
                    },
                ),
            )
            .child(el().grow(1.))
            .child(
                inspector_icon_button(
                    palette,
                    "crop-aspect",
                    format!("Crop aspect ratio: {aspect}"),
                    Icon::AspectRatio,
                    false,
                )
                .help(format!("Change crop aspect ratio (current: {aspect})"))
                .size(
                    (palette.label().size * 3. + 30.).max(64.),
                    row_height(30., palette.label(), 6.),
                )
                .gap(4.)
                .child(
                    text(aspect)
                        .font(palette.label())
                        .color(palette.control_text)
                        .a11y_hidden(),
                )
                .on_press(|s: &mut State| {
                    s.prepare_annotations();
                    s.annotations.aspect = match s.annotations.aspect {
                        None => Some(1.),
                        Some(1.) => Some(16. / 9.),
                        Some(ratio) if ratio == 16. / 9. => Some(4. / 3.),
                        _ => None,
                    };
                }),
            ),
    );
    if let Some(rect) = state.annotations.pending_crop {
        panel = panel.child(crop_geometry(state, palette, rect)).child(
            row()
                .w_full()
                .gap(4.)
                .child(el().grow(1.))
                .child(
                    control("crop-cancel", "Cancel crop", Icon::Cancel).on_press(
                        |s: &mut State| {
                            s.cancel_annotation_drag();
                        },
                    ),
                )
                .child(control("crop-apply", "Apply crop", Icon::Confirm).on_press(
                    |s: &mut State| {
                        s.apply_crop_box();
                    },
                )),
        );
    } else {
        panel = panel.child(
            text("Drag a crop box on the image.")
                .font(palette.label())
                .color(palette.muted),
        );
    }
    panel
}

impl State {
    fn finish_crop_field(&mut self, i: usize) {
        let Some(edit) = self.annotations.crop_inputs[i].take() else {
            return;
        };
        let Some(rect) = self.annotations.pending_crop else {
            return;
        };
        let Ok(value) = edit.text.trim().parse::<u32>() else {
            self.set_error("Crop geometry requires a whole number of image pixels");
            return;
        };
        let mut v = [
            rect.left(),
            rect.top(),
            rect.size().width(),
            rect.size().height(),
        ];
        v[i] = f64::from(value);
        if let Some(aspect) = self.annotations.aspect {
            if i == 2 {
                v[3] = (v[2] / aspect).round().max(1.);
            }
            if i == 3 {
                v[2] = (v[3] * aspect).round().max(1.);
            }
        }
        let Some(doc) = self.document_runtime() else {
            return;
        };
        let size = doc.editor().document().canvas_size();
        if v[2] < 1. || v[3] < 1. || v[0] + v[2] > size.width() || v[1] + v[3] > size.height() {
            self.set_error("Crop must stay inside the image and include at least one pixel");
            return;
        }
        self.annotations.pending_crop = DocumentRect::from_xywh(v[0], v[1], v[2], v[3]).ok();
    }
}

fn button(
    key: impl Into<String>,
    label: impl Into<String>,
    palette: &Palette,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    button_shell(key, label, palette).on_press(on_press)
}

fn button_shell(key: impl Into<String>, label: impl Into<String>, palette: &Palette) -> El {
    let label = label.into();
    el().key(key.into())
        .role("button")
        .label(label.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .padding(5.)
        .min_h(26.)
        .radius(5.)
        .border(1., palette.border)
        .fill(palette.surface)
        .hover(palette.surface_hover)
        .center()
        .child(
            text(label)
                .font(palette.label())
                .color(palette.control_text),
        )
}

fn option_button(
    tool: EditorTool,
    key: &str,
    label: String,
    palette: &Palette,
    change: impl Fn(&mut Options) + 'static,
) -> El {
    button(format!("annotation-{key}"), label, palette, move |s| {
        s.change_annotation_options(tool, |options| change(options));
    })
}

fn corner_radius_placement(
    palette: &Palette,
    tool: EditorTool,
    current: CornerRadiusPlacement,
) -> El {
    col()
        .w_full()
        .gap(4.)
        .role("group")
        .label("Apply corner radius to")
        .child(
            text("Apply corner radius to")
                .font(palette.label())
                .color(palette.muted),
        )
        .child(
            row().w_full().flex_wrap().gap(4.).children(
                [
                    ("corner-radius-both", "Both", CornerRadiusPlacement::Both),
                    (
                        "corner-radius-outside",
                        "Outside only",
                        CornerRadiusPlacement::Outside,
                    ),
                    (
                        "corner-radius-inside",
                        "Inside only",
                        CornerRadiusPlacement::Inside,
                    ),
                ]
                .map(|(key, label, placement)| {
                    let active = current == placement;
                    button_shell(key, label, palette)
                        .checked(active)
                        .fill(if active {
                            palette.accent_soft
                        } else {
                            palette.surface
                        })
                        .border(
                            1.,
                            if active {
                                palette.accent
                            } else {
                                palette.border
                            },
                        )
                        .on_press(move |s: &mut State| {
                            s.change_annotation_options(tool, |options| {
                                options.corner_radius_placement = placement
                            });
                        })
                }),
            ),
        )
}
fn number(
    tool: EditorTool,
    label: &'static str,
    value: f64,
    min: f64,
    max: f64,
    unit: &'static str,
    palette: &Palette,
    set: fn(&mut Options, f64),
) -> El {
    let step = if unit == "%" { 5. } else { 1. };
    let setter = move |s: &mut State, n: f64| {
        s.change_annotation_options(tool, |options| set(options, n.clamp(min, max)));
    };
    adjustment(label, value, step, unit, palette, setter)
}

fn adjustment(
    label: &str,
    value: f64,
    step: f64,
    unit: &str,
    palette: &Palette,
    setter: impl Fn(&mut State, f64) + Copy + 'static,
) -> El {
    let caption = format!("{label}  {value:.0}{unit}");
    row()
        .w_full()
        .center_y()
        .gap(5.)
        .child(
            text(caption)
                .grow(1.)
                .font(palette.label())
                .color(palette.control_text),
        )
        .child(
            button(
                format!("annotation-{label}-minus"),
                "−",
                palette,
                move |s| setter(s, value - step),
            )
            .label(format!("Decrease {label}")),
        )
        .child(
            button(format!("annotation-{label}-plus"), "+", palette, move |s| {
                setter(s, value + step)
            })
            .label(format!("Increase {label}")),
        )
}
fn contents(state: &State, palette: &Palette, tool: EditorTool, o: Options) -> El {
    let mut panel = col().w_full().gap(7.);
    let target = state.annotation_style_target();
    if let Some((doc, style)) = target
        && has_palette(tool)
    {
        panel = panel.child(annotation_palette_controls(
            state,
            palette,
            doc,
            style,
            o.color,
            o.palette_alternate(tool),
            (tool == EditorTool::Step).then(|| number_sequence::preview(state, palette, &o)),
        ));
    }
    if uses_stroke(tool) {
        if let Some((doc, style)) = target {
            panel = panel.child(stroke_width_controls(
                state, palette, doc, style, o.width, false,
            ));
        }
        panel = panel.child(stroke_controls::pattern(palette, tool, o.pattern));
    }
    if !matches!(
        tool,
        EditorTool::Redact | EditorTool::Crop | EditorTool::Pixelate | EditorTool::Blur
    ) {
        panel = panel.child(number(
            tool,
            "Opacity",
            f64::from(o.opacity) * 100.,
            1.,
            100.,
            "%",
            palette,
            |o, v| o.opacity = (v / 100.) as f32,
        ));
    }
    match tool {
        EditorTool::Rectangle | EditorTool::RoundedRectangle | EditorTool::Ellipse => {
            panel = panel.child(option_button(
                tool,
                "fill",
                format!("Fill  {}", if o.fill.is_some() { "On" } else { "Off" }),
                palette,
                |o| {
                    o.fill = if o.fill.is_some() {
                        None
                    } else {
                        Some(o.color)
                    };
                },
            ));
            if let Some(fill) = o.fill {
                panel = panel.child(number(
                    tool,
                    "Fill opacity",
                    f64::from(fill.alpha()) * 100.,
                    1.,
                    100.,
                    "%",
                    palette,
                    |o, v| {
                        if let Some(f) = o.fill {
                            o.fill = Rgba::new(f.red(), f.green(), f.blue(), (v / 100.) as f32).ok()
                        }
                    },
                ));
            }
            if tool != EditorTool::Ellipse {
                panel = panel
                    .child(number(
                        tool,
                        "Corner radius",
                        o.radius,
                        0.,
                        256.,
                        " px",
                        palette,
                        |o, v| o.radius = v,
                    ))
                    .child(corner_radius_placement(
                        palette,
                        tool,
                        o.corner_radius_placement,
                    ));
            }
        }
        EditorTool::Line | EditorTool::Arrow => {
            let min_head = ArrowNode::minimum_head_size(o.width)
                .ceil()
                .min(MAX_ARROW_HEAD_SIZE);
            panel = panel
                .child(stroke_controls::cap(palette, tool, o.cap))
                .child(stroke_controls::heads(palette, tool, true, o.start_head))
                .child(stroke_controls::heads(palette, tool, false, o.end_head))
                .child(number(
                    tool,
                    "Head size",
                    o.head_size.max(min_head),
                    min_head,
                    MAX_ARROW_HEAD_SIZE,
                    " px",
                    palette,
                    |o, v| o.head_size = v,
                ));
        }
        EditorTool::Text => {
            if state.active_editor_tool() == EditorTool::Select {
                panel = panel.child(
                    button_shell("edit-annotation-text", "Edit text", palette)
                        .on_press_tx(State::edit_selected_text),
                );
            }
            panel = panel
                .child(option_button(
                    tool,
                    "font",
                    format!("Font  {}", o.font_family),
                    palette,
                    |o| {
                        o.font_family = match o.font_family.as_str() {
                            "Segoe UI" => "Georgia",
                            "Georgia" => "Consolas",
                            _ => "Segoe UI",
                        }
                        .into()
                    },
                ))
                .child(number(
                    tool,
                    "Font size",
                    o.font_size,
                    6.,
                    128.,
                    " px",
                    palette,
                    |o, v| o.font_size = v,
                ))
                .child(number(
                    tool,
                    "Line spacing",
                    o.line_height * 100.,
                    60.,
                    300.,
                    "%",
                    palette,
                    |o, v| o.line_height = v / 100.,
                ))
                .child(option_button(
                    tool,
                    "bold",
                    format!("Bold  {}", if o.bold { "On" } else { "Off" }),
                    palette,
                    |o| o.bold = !o.bold,
                ))
                .child(option_button(
                    tool,
                    "italic",
                    format!("Italic  {}", if o.italic { "On" } else { "Off" }),
                    palette,
                    |o| o.italic = !o.italic,
                ))
                .child(option_button(
                    tool,
                    "align",
                    format!("Alignment  {:?}", o.align),
                    palette,
                    |o| {
                        o.align = match o.align {
                            TextAlign::Start => TextAlign::Center,
                            TextAlign::Center => TextAlign::End,
                            TextAlign::End => TextAlign::Start,
                        }
                    },
                ))
                .child(adjustment(
                    "Shift resize step",
                    state.text_shift_resize_step(),
                    1.0,
                    " px",
                    palette,
                    State::set_text_shift_resize_step,
                ))
                .child(
                    text("Enter applies. Shift+Enter adds a line. Drag the text box corner to fit text.")
                        .font(palette.label())
                        .color(palette.muted)
                        .wrap(),
                );
        }
        EditorTool::Step => {
            if state.active_editor_tool() == EditorTool::Select {
                panel = panel.child(number(
                    tool,
                    "Step number",
                    f64::from(o.badge_number),
                    1.,
                    f64::from(u32::MAX),
                    "",
                    palette,
                    |o, v| o.badge_number = v as u32,
                ));
            }
            panel = panel
                .child(number(
                    tool,
                    "Size",
                    o.radius * 2.,
                    8.,
                    256.,
                    " px",
                    palette,
                    |o, v| o.radius = v / 2.,
                ))
                .child(number_sequence::controls(state, palette));
        }
        EditorTool::Pixelate | EditorTool::Blur => {
            panel = panel
                .child(number(
                    tool,
                    if tool == EditorTool::Blur {
                        "Blur radius"
                    } else {
                        "Block size"
                    },
                    o.radius,
                    1.,
                    64.,
                    " px",
                    palette,
                    |o, v| o.radius = v,
                ))
                .child(
                    text("Cosmetic effect. Use Secure redaction to remove detail from output.")
                        .font(palette.label())
                        .color(palette.muted),
                );
        }
        EditorTool::Redact => {
            panel = panel
                .child(text("Ctrl-click the image to sample a redaction color.")
                    .font(palette.label()).color(palette.muted).wrap())
                .child(text("Flattened output replaces this region with opaque pixels. The editable capture retains its source.")
                    .font(palette.label()).color(palette.muted).wrap());
        }
        EditorTool::Crop => {
            panel = panel.child(crop_controls(state, palette));
        }
        _ => {}
    }
    panel
}
pub(crate) fn appearance(state: &State, palette: &Palette) -> Option<El> {
    let (tool, options) = state.annotation_options()?;
    Some(contents(state, palette, tool, options))
}
