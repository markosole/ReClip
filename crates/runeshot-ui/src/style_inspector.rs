use super::*;
use crate::annotation_tools::TransformPreview;
use rune::{TextEdit, text_input};
use runeshot_app::{DocumentViewState, MAX_PEN_SWATCHES};
use runeshot_editor::{EditCommand, Node, NodeId, NodeKind, Opacity, Rgba, StrokeStyle};

const QUICK_COLORS: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    Pen,
    Highlighter,
    Selection(NodeId),
    Multiple(u64),
    Annotation(EditorTool, Option<NodeId>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ColorRole {
    Primary,
    Fill,
    Number,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ColorTarget {
    pub(super) document: DocumentId,
    pub(super) style: Target,
    pub(super) role: ColorRole,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Field {
    Width,
    Opacity,
}

impl Field {
    const fn key(self) -> &'static str {
        match self {
            Self::Width => "width-field",
            Self::Opacity => "opacity-field",
        }
    }
    const fn label(self) -> &'static str {
        match self {
            Self::Width => "Stroke width (px)",
            Self::Opacity => "Opacity (%)",
        }
    }
    const fn help(self) -> &'static str {
        match self {
            Self::Width => "Enter a whole number from 1 to 64 px.",
            Self::Opacity => "Enter a whole number from 1 to 100%.",
        }
    }
    fn parse(self, value: &str) -> Option<Change> {
        let input = value.trim();
        match self {
            Self::Width => input
                .parse::<u8>()
                .ok()
                .filter(|value| (1..=64).contains(value))
                .map(|v| Change::Width(f64::from(v))),
            Self::Opacity => input
                .parse::<u8>()
                .ok()
                .filter(|value| (1..=100).contains(value))
                .map(|v| {
                    Change::Opacity(Opacity::new(f32::from(v) / 100.0).expect("validated percent"))
                }),
        }
    }
}

pub(super) fn rgb(channels: [u8; 3]) -> Rgba {
    let [r, g, b] = channels.map(|c| f32::from(c) / 255.0);
    Rgba::new(r, g, b, 1.0).expect("normalized color")
}

fn rgb_bytes(color: Rgba) -> [u8; 3] {
    [color.red(), color.green(), color.blue()].map(|v| (v * 255.0).round() as u8)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Color(Rgba),
    Width(f64),
    Opacity(Opacity),
}
impl Change {
    fn apply(self, style: &mut StrokeStyle, opacity: &mut Opacity) {
        match self {
            Self::Color(v) => style.color = v,
            Self::Width(v) => style.width = v,
            Self::Opacity(v) => *opacity = v,
        }
    }

    fn replace(self, before: &Node) -> Option<EditCommand> {
        let mut after = before.clone();
        match self {
            Self::Opacity(value) => after.meta_mut().opacity = value,
            other => {
                let (NodeKind::Stroke(node) | NodeKind::Highlight(node)) = after.kind_mut() else {
                    return None;
                };
                let mut opacity = before.meta().opacity;
                other.apply(&mut node.style, &mut opacity);
            }
        }
        (&after != before).then(|| EditCommand::Replace {
            id: before.id(),
            before: before.clone(),
            after,
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct BrushInspector {
    inputs: [Option<InputDraft>; 2],
    error: Option<(DocumentId, Target, Field)>,
    slider: Option<StyleSliderDraft>,
    eraser_slider: Option<(DocumentId, u8)>,
    palette_expanded: bool,
    palette_role: Option<(DocumentId, Target, ColorRole)>,
    layer_page: usize,
    layer_anchor: Option<NodeId>,
    collapsed_groups: std::collections::BTreeSet<NodeId>,
    rename: Option<NodeId>,
    rename_edit: TextEdit,
    layer_drag: Option<(DocumentOperationToken, NodeId)>,
    drop_target: Option<NodeId>,
    history_page: Option<(DocumentOperationToken, usize)>,
}

#[derive(Debug)]
struct StyleSliderDraft {
    token: DocumentOperationToken,
    target: Target,
    field: Field,
    change: Change,
    preview: Option<TransformPreview>,
}

#[derive(Debug)]
struct InputDraft {
    document: DocumentId,
    target: Target,
    edit: TextEdit,
    changed: bool,
}

fn stroke(node: &Node) -> Option<&StrokeStyle> {
    match node.kind() {
        NodeKind::Stroke(n) | NodeKind::Highlight(n) => Some(&n.style),
        _ => None,
    }
}

fn editable_node(doc: &runeshot_editor::Document, id: NodeId) -> Option<&Node> {
    if doc.can_edit_object(id) {
        doc.node(id)
    } else {
        None
    }
}

impl State {
    pub(super) fn drawing_smoothing(&self, tool: EditorTool) -> u8 {
        if tool == EditorTool::Pen {
            self.settings_preferences.editor.pen.smoothing
        } else {
            0
        }
    }

    pub(super) fn eraser_diameter(&self) -> f64 {
        f64::from(self.settings_preferences.editor.eraser_diameter)
    }

    pub(super) fn apply_added_color(&mut self, target: ColorTarget, color: [u8; 3]) {
        if self.style_target_is_current(target.document, target.style) {
            self.brush_inspector.palette_expanded |=
                self.settings_preferences.editor.pen.palette.len() > QUICK_COLORS;
            self.choose_style_color(target, rgb(color));
        }
    }

    pub(super) fn choose_style_color(&mut self, target: ColorTarget, color: Rgba) {
        let ColorTarget {
            document,
            style,
            role,
        } = target;
        if !self.style_target_is_current(document, style) {
            return;
        }
        if self.cancel_color_sampling() {
            self.set_status("Color selected");
        }
        if let Target::Annotation(tool, _) = style {
            self.change_annotation_color(tool, role, color);
        } else {
            self.change_style(document, style, Change::Color(color));
        }
    }

    pub(super) fn drawing_width(&self) -> f64 {
        f64::from(self.settings_preferences.editor.pen.width)
    }

    pub(super) fn drawing_style(&self, tool: EditorTool) -> (StrokeStyle, Opacity) {
        let highlight = tool == EditorTool::Highlighter;
        let (mut style, opacity) = self.document_runtime.as_ref().map_or_else(
            || DocumentViewState::initial_brush(highlight),
            |r| r.view().brush(highlight).clone(),
        );
        style.width = self.drawing_width();
        (style, opacity)
    }

    pub(super) fn style_target_is_current(&self, doc: DocumentId, target: Target) -> bool {
        match target {
            Target::Annotation(..) => self.annotation_style_target() == Some((doc, target)),
            _ => self.brush_target() == Some((doc, target)),
        }
    }

    fn palette_color_target(
        &self,
        document: DocumentId,
        style: Target,
        alternate: ColorRole,
    ) -> ColorTarget {
        let role = if self.brush_inspector.palette_role == Some((document, style, alternate)) {
            alternate
        } else {
            ColorRole::Primary
        };
        ColorTarget {
            document,
            style,
            role,
        }
    }

    pub(super) fn current_palette_color_target(&self) -> Option<ColorTarget> {
        if let Some((document, style)) = self.brush_target() {
            if matches!(style, Target::Multiple(_)) {
                let runtime = self.document_runtime()?;
                let all_have_strokes = runtime.view().selected_nodes().iter().all(|id| {
                    runtime
                        .editor()
                        .document()
                        .node(*id)
                        .and_then(stroke)
                        .is_some()
                });
                if !all_have_strokes {
                    return None;
                }
            }
            return Some(self.palette_color_target(document, style, ColorRole::Primary));
        }
        let (document, style, alternate) = self.annotation_palette_target()?;
        Some(self.palette_color_target(document, style, alternate))
    }

    fn brush_target(&self) -> Option<(DocumentId, Target)> {
        let runtime = self.document_runtime.as_ref()?;
        let target = match self.active_editor_tool() {
            EditorTool::Pen => Target::Pen,
            EditorTool::Highlighter => Target::Highlighter,
            EditorTool::Select if runtime.view().selected_nodes().len() == 1 => {
                let id = *runtime.view().selected_nodes().first()?;
                stroke(editable_node(runtime.editor().document(), id)?)?;
                Target::Selection(id)
            }
            EditorTool::Select if runtime.view().selected_nodes().len() > 1 => {
                for id in runtime.view().selected_nodes() {
                    let node = editable_node(runtime.editor().document(), *id)?;
                    if matches!(
                        node.kind(),
                        NodeKind::SecureRedaction(_) | NodeKind::Group(_)
                    ) {
                        return None;
                    }
                }
                Target::Multiple(runtime.view().selection_revision())
            }
            _ => return None,
        };
        Some((runtime.id(), target))
    }
    fn brush_value(&self, target: Target) -> Option<(StrokeStyle, Opacity)> {
        let runtime = self.document_runtime.as_ref()?;
        match target {
            Target::Multiple(_) => {
                let first = runtime
                    .editor()
                    .document()
                    .node(*runtime.view().selected_nodes().first()?)?;
                let representative = stroke(first)
                    .cloned()
                    .unwrap_or_else(|| runtime.view().brush(false).0.clone());
                Some((representative, first.meta().opacity))
            }
            Target::Selection(id) => {
                let node = runtime.editor().document().node(id)?;
                Some((stroke(node)?.clone(), node.meta().opacity))
            }
            Target::Pen => Some(self.drawing_style(EditorTool::Pen)),
            Target::Highlighter => Some(self.drawing_style(EditorTool::Highlighter)),
            Target::Annotation(..) => None,
        }
    }
    fn change_style(&mut self, document: DocumentId, target: Target, change: Change) {
        if !self.style_target_is_current(document, target) {
            return;
        }
        self.brush_inspector.error = None;
        if let Change::Width(width) = change {
            match target {
                Target::Pen | Target::Highlighter | Target::Annotation(_, None) => {
                    self.change_app_setting(PreferenceChange::SetPenWidth(width as u8));
                    return;
                }
                _ => {}
            }
        }
        if matches!(
            target,
            Target::Annotation(_, Some(_)) | Target::Selection(_) | Target::Multiple(_)
        ) {
            if let Some((command, label)) = self.selected_style_edit(target, change) {
                self.commit_selected_style(command, label, change);
            }
            return;
        }
        let Some((mut style, mut opacity)) = self.brush_value(target) else {
            return;
        };
        let old = (style.clone(), opacity);
        change.apply(&mut style, &mut opacity);
        if old == (style.clone(), opacity) {
            return;
        }
        if target == Target::Pen {
            let preference = match change {
                Change::Color(c) => PreferenceChange::SetPenColor(rgb_bytes(c)),
                Change::Width(_) => unreachable!("drawing width handled above"),
                Change::Opacity(opacity) => {
                    PreferenceChange::SetPenOpacity((opacity.get() * 100.0).round() as u8)
                }
            };
            self.change_app_setting(preference);
            return;
        }
        self.document_runtime
            .as_mut()
            .expect("validated live target")
            .view_mut()
            .set_brush(target == Target::Highlighter, (style, opacity));
    }

    fn commit_selected_style(
        &mut self,
        command: EditCommand,
        label: &'static str,
        change: Change,
    ) -> bool {
        let committed = self.commit_annotation(command, label);
        if committed && let Change::Width(width) = change {
            self.change_app_setting(PreferenceChange::SetPenWidth(width as u8));
        }
        committed
    }

    fn selected_style_edit(
        &self,
        target: Target,
        change: Change,
    ) -> Option<(EditCommand, &'static str)> {
        let runtime = self.document_runtime()?;
        let document = runtime.editor().document();
        match target {
            Target::Annotation(tool, Some(_)) => {
                let Change::Width(width) = change else {
                    return None;
                };
                Some((
                    self.selected_annotation_width_edit(tool, width)?,
                    "Annotation style changed",
                ))
            }
            Target::Selection(id) => Some((
                change.replace(document.node(id)?)?,
                "Change annotation style",
            )),
            Target::Multiple(_) => {
                let mut commands = Vec::new();
                for &id in runtime.view().selected_nodes() {
                    let before = document.node(id)?;
                    if !matches!(change, Change::Opacity(_)) {
                        stroke(before)?;
                    }
                    commands.extend(change.replace(before));
                }
                (!commands.is_empty())
                    .then_some((EditCommand::Batch { commands }, "Change selection style"))
            }
            _ => None,
        }
    }

    fn active_style_slider(&self) -> Option<&StyleSliderDraft> {
        let draft = self.brush_inspector.slider.as_ref()?;
        (self.document_runtime()?.accepts(draft.token)
            && self.style_target_is_current(draft.token.document_id, draft.target))
        .then_some(draft)
    }

    pub(super) fn live_style_preview(&self) -> Option<&TransformPreview> {
        self.active_style_slider()?.preview.as_ref()
    }

    pub(super) fn cancel_style_slider(&mut self) -> bool {
        self.brush_inspector.slider.take().is_some()
    }

    fn update_style_slider(
        &mut self,
        doc: DocumentId,
        target: Target,
        field: Field,
        edit: SliderEdit,
    ) {
        let change = |value: u8| field.parse(&value.to_string()).expect("valid slider range");
        if matches!(edit, SliderEdit::Cancel) {
            self.cancel_style_slider();
            return;
        }
        if !self.style_target_is_current(doc, target) {
            return;
        }
        let (value, finish) = match edit {
            SliderEdit::Commit(value) => {
                self.cancel_style_slider();
                self.change_style(doc, target, change(value));
                return;
            }
            SliderEdit::Begin(value) | SliderEdit::Preview(value) => (value, false),
            SliderEdit::Finish(value) => (value, true),
            SliderEdit::Cancel => return,
        };
        let runtime = self.document_runtime().expect("validated style target");
        let token = runtime.operation_token();
        let change = change(value);
        let mut draft =
            if matches!(edit, SliderEdit::Begin(_)) {
                StyleSliderDraft {
                    token,
                    target,
                    field,
                    change,
                    preview: None,
                }
            } else {
                let Some(draft) = self.brush_inspector.slider.take().filter(|draft| {
                    (draft.token, draft.target, draft.field) == (token, target, field)
                }) else {
                    return;
                };
                if draft.change == change && !finish {
                    self.brush_inspector.slider = Some(draft);
                    return;
                }
                draft
            };
        draft.change = change;
        let command = self.selected_style_edit(target, change);
        if let Some((command, _)) = &command {
            let preview = draft.preview.get_or_insert_with(|| {
                TransformPreview::new(self.document_runtime().expect("validated style target"))
            });
            self.request_transform_preview(preview, command);
        } else {
            draft.preview = None;
        }
        if !finish {
            self.brush_inspector.slider = Some(draft);
        } else if let Some((command, label)) = command {
            self.brush_inspector.error = None;
            if self.commit_selected_style(command, label, change)
                && let Some(runtime) = self.document_runtime()
                && let Some(preview) = draft.preview
            {
                self.committed_transform_preview = Some((runtime.operation_token(), preview));
            }
        } else {
            self.change_style(doc, target, change);
        }
    }
    fn finish_brush_input(&mut self, doc: DocumentId, target: Target, field: Field) -> bool {
        let Some(input) = self.brush_inspector.inputs[field as usize].as_ref() else {
            return true;
        };
        if (input.document, input.target) != (doc, target) || !input.changed {
            return true;
        }
        if !self.style_target_is_current(doc, target) {
            self.brush_inspector.inputs[field as usize] = None;
            return true;
        }
        let Some(change) = field.parse(&input.edit.text) else {
            self.brush_inspector.error = Some((doc, target, field));
            return false;
        };
        self.brush_inspector.inputs[field as usize] = None;
        self.change_style(doc, target, change);
        true
    }
}

fn field_control(
    s: &State,
    p: &Palette,
    doc: DocumentId,
    target: Target,
    field: Field,
    value: String,
) -> El {
    let mut fallback = TextEdit::new(&value);
    fallback.set_single_line(true);
    let display = s.brush_inspector.inputs[field as usize]
        .as_ref()
        .filter(|i| (i.document, i.target) == (doc, target) && (i.edit.focused || i.changed))
        .map_or(&fallback, |i| &i.edit);
    let input = text_input(display, p.body())
        .single_line()
        .key(field.key())
        .label(field.label())
        .w((p.body().size * 4.0).max(56.0))
        .h(row_height(28.0, p.body(), 6.0))
        .px(8.0)
        .align(rune::Align::Center)
        .align_y(rune::Align::Center)
        .radius(5.0)
        .border(1.0, p.border)
        .fill(p.surface)
        .color(p.control_text)
        .caret(p.control_text, p.accent_soft)
        .on_edit(move |s: &mut State| {
            let slot = &mut s.brush_inspector.inputs[field as usize];
            if slot.as_ref().is_none_or(|i| {
                (i.document, i.target) != (doc, target)
                    || (!i.edit.focused && !i.changed && i.edit.text != value)
            }) {
                *slot = Some(InputDraft {
                    document: doc,
                    target,
                    edit: TextEdit::new(&value),
                    changed: false,
                });
            }
            &mut slot.as_mut().expect("initialized field").edit
        })
        .on_input_change(move |s: &mut State, _| {
            if let Some(input) = &mut s.brush_inspector.inputs[field as usize] {
                input.changed = true
            }
            s.brush_inspector.error = None;
        })
        .on_submit(move |s: &mut State, tx| {
            if s.finish_brush_input(doc, target, field) {
                tx.focus("capture-canvas", true)
            }
        })
        .on_focus_change(move |s: &mut State, focused, _| {
            if !focused && !s.finish_brush_input(doc, target, field) {
                s.brush_inspector.inputs[field as usize] = None;
            }
        })
        .on_input_key(move |s: &mut State, event, tx| {
            if event.key == Key::Escape {
                s.brush_inspector.inputs[field as usize] = None;
                s.brush_inspector.error = None;
                tx.focus("capture-canvas", true);
                return true;
            }
            false
        });
    let mut result = col().w_full().gap(2.0).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(field.label())
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap()
                    .font(p.label())
                    .color(p.muted),
            )
            .child(input),
    );
    if s.brush_inspector.error == Some((doc, target, field)) {
        result = result.child(
            text(field.help())
                .role("alert")
                .font(p.label())
                .color(p.warning),
        );
    }
    result
}

#[derive(Clone, Copy)]
pub(super) enum SliderEdit {
    Begin(u8),
    Preview(u8),
    Finish(u8),
    Commit(u8),
    Cancel,
}

#[derive(Clone, Copy)]
pub(super) struct SliderSpec {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) min: u8,
    pub(super) max: u8,
}

pub(super) fn value_slider(
    p: &Palette,
    spec: SliderSpec,
    value: f32,
    update: impl Fn(&mut State, SliderEdit) + Copy + 'static,
) -> El {
    let SliderSpec {
        key,
        label,
        min,
        max,
    } = spec;
    let range = f32::from(max - min);
    let t = ((value - f32::from(min)) / range).clamp(0.0, 1.0);
    let commit = move |s: &mut State, n: f64| {
        if n.is_finite() {
            update(
                s,
                SliderEdit::Commit(n.clamp(f64::from(min), f64::from(max)).round() as u8),
            );
        }
    };
    el().key(key)
        .role("slider")
        .range_value(f64::from(value), f64::from(min), f64::from(max))
        .range_step(1.0)
        .on_set_value(move |s: &mut State, n, _| commit(s, n))
        .on_step(move |s: &mut State, n, _| commit(s, f64::from(value) + f64::from(n)))
        .label(label)
        .description(format!("{value:.0}, range {min} to {max}"))
        .focusable(true)
        .focus_ring(2.0, 1.0, p.accent)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(16.0)
        .center_y()
        .child(
            row()
                .w_full()
                .h(16.0)
                .center_y()
                .child(el().w(0.0).grow(t).h(4.0).radius(2.0).fill(p.accent))
                .child(
                    el().size(10.0, 10.0)
                        .radius(5.0)
                        .fill(p.control_text)
                        .border(2.0, p.accent),
                )
                .child(
                    el().w(0.0)
                        .grow(1.0 - t)
                        .h(4.0)
                        .radius(2.0)
                        .fill(p.accent_soft),
                ),
        )
        .on_drag(move |s: &mut State, drag, tx| {
            if drag.w <= 0.0 {
                return;
            }
            let offset = ((drag.x - 5.0) / (drag.w - 10.0).max(1.0)).clamp(0.0, 1.0);
            let n = (f32::from(min) + offset * range).round() as u8;
            update(
                s,
                match drag.phase {
                    Phase::Down => SliderEdit::Begin(n),
                    Phase::Move => SliderEdit::Preview(n),
                    Phase::Up if drag.cancelled() => SliderEdit::Cancel,
                    Phase::Up => SliderEdit::Finish(n),
                },
            );
            tx.instant();
        })
        .on_key(move |s: &mut State, event, _| {
            let n = match event.key {
                Key::Left | Key::Down => value - 1.0,
                Key::Right | Key::Up => value + 1.0,
                Key::Home => f32::from(min),
                Key::End => f32::from(max),
                _ => return false,
            };
            commit(s, f64::from(n));
            true
        })
}

fn slider(p: &Palette, doc: DocumentId, target: Target, field: Field, value: f32, max: u8) -> El {
    let key = if field == Field::Width {
        "stroke-controls"
    } else {
        "opacity-slider"
    };
    value_slider(
        p,
        SliderSpec {
            key,
            label: field.label(),
            min: 1,
            max,
        },
        value,
        move |s, edit| s.update_style_slider(doc, target, field, edit),
    )
}

pub(super) fn stroke_width_controls(
    s: &State,
    p: &Palette,
    doc: DocumentId,
    target: Target,
    width: f64,
    mixed: bool,
) -> El {
    let preview = match s
        .active_style_slider()
        .map(|draft| (draft.target, draft.change))
    {
        Some((t, Change::Width(value))) if t == target => Some(value),
        _ => None,
    };
    let value = preview.unwrap_or(width);
    let display = if mixed && preview.is_none() {
        "Mixed".into()
    } else {
        value.to_string()
    };
    col()
        .w_full()
        .gap(2.0)
        .child(field_control(s, p, doc, target, Field::Width, display))
        .child(slider(p, doc, target, Field::Width, value as f32, 64))
}

fn eraser_adjustment(s: &State, p: &Palette) -> El {
    const LABEL: &str = "Eraser diameter";
    let doc = s.document_id;
    let value = s
        .brush_inspector
        .eraser_slider
        .filter(|(d, _)| Some(*d) == doc)
        .map_or(s.settings_preferences.editor.eraser_diameter, |(_, v)| v);
    let slider = value_slider(
        p,
        SliderSpec {
            key: "eraser-diameter-slider",
            label: LABEL,
            min: 1,
            max: 128,
        },
        f32::from(value),
        move |s, edit| {
            let Some(doc) = doc.filter(|d| {
                s.document_id == Some(*d) && s.active_editor_tool() == EditorTool::Eraser
            }) else {
                return;
            };
            match edit {
                SliderEdit::Begin(n) | SliderEdit::Preview(n) => {
                    s.brush_inspector.eraser_slider = Some((doc, n));
                }
                SliderEdit::Cancel => s.brush_inspector.eraser_slider = None,
                SliderEdit::Finish(n) | SliderEdit::Commit(n) => {
                    s.brush_inspector.eraser_slider = None;
                    s.change_app_setting(PreferenceChange::SetEraserDiameter(n));
                }
            }
        },
    );
    col()
        .w_full()
        .gap(2.0)
        .child(property_row(p, LABEL, format!("{value} px")))
        .child(slider)
}

pub(super) fn annotation_palette_controls(
    s: &State,
    p: &Palette,
    document: DocumentId,
    style: Target,
    color: Rgba,
    alternate: Option<(ColorRole, Rgba)>,
    badge: Option<El>,
) -> El {
    let target = s.palette_color_target(
        document,
        style,
        alternate.map_or(ColorRole::Primary, |(role, _)| role),
    );
    let (color, heading) = if let Some((other_role, other_color)) = alternate {
        let alternate_selected = target.role == other_role;
        let (primary_label, alternate_label) = match other_role {
            ColorRole::Fill => ("Stroke color", "Fill color"),
            _ => ("Badge color", "Number color"),
        };
        let choices = [
            (ColorRole::Primary, "palette-primary", primary_label),
            (other_role, "palette-alternate", alternate_label),
        ];
        let controls = row()
            .flex_wrap()
            .gap(5.0)
            .role("group")
            .label("Color property")
            .children(choices.map(|(role, key, label)| {
                let selected = target.role == role;
                let button = if other_role == ColorRole::Number {
                    let glyph = if role == ColorRole::Primary {
                        Icon::BadgeFill
                    } else {
                        Icon::BadgeNumeral
                    };
                    inspector_icon_button(p, key, label, glyph, selected)
                } else {
                    settings::action_button(p, key, label).fill(if selected {
                        p.accent_soft
                    } else {
                        p.surface
                    })
                };
                button.checked(selected).on_press(move |s: &mut State| {
                    s.brush_inspector.palette_role = Some((document, style, role));
                })
            }));
        let chooser = if let Some(badge) = badge {
            row().w_full().gap(9.0).center_y().child(badge).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(
                        text(if alternate_selected {
                            alternate_label
                        } else {
                            primary_label
                        })
                        .font(p.label())
                        .color(p.muted)
                        .wrap(),
                    )
                    .child(controls.w_full()),
            )
        } else {
            controls.w_full()
        };
        (
            if alternate_selected {
                other_color
            } else {
                color
            },
            chooser,
        )
    } else {
        (color, text("Color").font(p.label()).color(p.muted))
    };
    palette_controls(s, p, target, color, false, heading)
}

pub(super) fn inspector_icon_button(
    p: &Palette,
    key: &'static str,
    label: impl Into<String>,
    glyph: Icon,
    selected: bool,
) -> El {
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(30.0, 30.0)
        .center()
        .radius(6.0)
        .fill(if selected { p.accent_soft } else { p.surface })
        .border(1.0, if selected { p.accent } else { p.border })
        .hover(p.surface_hover)
        .press(p.accent_soft)
        .focus_ring(2.0, 1.0, p.accent)
        .child(
            icon(
                glyph,
                if selected {
                    p.accent_text
                } else {
                    p.control_text
                },
            )
            .size(19.0, 19.0),
        )
}

fn palette_controls(
    s: &State,
    p: &Palette,
    target: ColorTarget,
    color: Rgba,
    mixed: bool,
    heading: El,
) -> El {
    let mut swatches = row()
        .w_full()
        .flex_wrap()
        .gap(5.0)
        .py(4.0)
        .role("group")
        .key("color-swatches")
        .label("Color swatches");
    let current = rgb_bytes(color);
    let palette = &s.settings_preferences.editor.pen.palette;
    let count = if s.brush_inspector.palette_expanded {
        palette.len()
    } else {
        palette.len().min(QUICK_COLORS)
    };
    let sampled = s.settings_preferences.editor.pen.sampled_color;
    if !mixed
        && sampled != Some(current)
        && !palette.iter().take(count).any(|item| item.color == current)
    {
        let [r, g, b] = current;
        swatches = swatches.child(
            el().key("current-stroke-color")
                .role("img")
                .label(format!("Current color #{r:02X}{g:02X}{b:02X}"))
                .help(format!("Current color #{r:02X}{g:02X}{b:02X}"))
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(tokens::annotation_color(rgb(current)))
                .border(2.0, p.control_text),
        );
    }
    for (index, item) in palette.iter().take(count).enumerate() {
        let [r, g, b] = item.color;
        let swatch = rgb(item.color);
        let active = !mixed && current == item.color;
        let key = match (item.name.as_str(), item.color) {
            ("Blue", [79, 168, 255]) => "swatch-blue".into(),
            ("Red", [255, 120, 102]) => "swatch-red".into(),
            ("Amber", [243, 182, 76]) => "swatch-amber".into(),
            _ => format!("swatch-{index}"),
        };
        swatches = swatches.child(
            el().key(key)
                .role("button")
                .label(item.name.clone())
                .help(format!("{}  #{r:02X}{g:02X}{b:02X}", item.name))
                .checked(active)
                .focusable(true)
                .focus_ring(2.0, 1.0, p.accent)
                .cursor(Cursor::Pointer)
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(tokens::annotation_color(swatch))
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active { p.control_text } else { p.border },
                )
                .on_press(move |s: &mut State| s.choose_style_color(target, swatch)),
        );
    }
    let can_add = palette.len() < MAX_PEN_SWATCHES;
    swatches = swatches.child(
        el().key("add-pen-color")
            .role("button")
            .label("Add color")
            .help(if can_add {
                "Add color"
            } else {
                "The palette is full"
            })
            .focusable(true)
            .disabled(!can_add)
            .cursor(Cursor::Pointer)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .border(1.0, p.border_strong)
            .fill(p.surface)
            .hover(p.surface_hover)
            .press(p.accent_soft)
            .focus_ring(2.0, 1.0, p.accent)
            .child(
                icon(Icon::Add, if can_add { p.control_text } else { p.muted })
                    .size(16.0, 16.0)
                    .a11y_hidden(),
            )
            .on_press_tx(move |s: &mut State, tx| {
                s.show_add_color(target, current, tx);
            }),
    );
    let sampling = s.color_sampler.armed == Some(target);
    swatches = swatches.child(
        el().key("sample-canvas-color")
            .role("button")
            .label("Pick color from canvas")
            .help("Pick color from canvas (2 × 2 image pixels)")
            .checked(sampling)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .border(1.0, if sampling { p.accent } else { p.border_strong })
            .fill(if sampling { p.accent_soft } else { p.surface })
            .hover(p.surface_hover)
            .focus_ring(2.0, 1.0, p.accent)
            .child(icon(Icon::Eyedropper, p.control_text).size(16.0, 16.0))
            .on_press_tx(move |s: &mut State, tx| s.arm_color_sampling(target, tx)),
    );
    let selected = !mixed && sampled == Some(current);
    let sample_label = sampled.map_or_else(
        || "No sampled color yet".to_owned(),
        |[r, g, b]| format!("Sampled color #{r:02X}{g:02X}{b:02X}"),
    );
    swatches = swatches.child(
        el().key("sampled-color-swatch")
            .role("button")
            .label(sample_label.clone())
            .help(sample_label)
            .checked(selected)
            .focusable(sampled.is_some())
            .disabled(sampled.is_none())
            .cursor(if sampled.is_some() {
                Cursor::Pointer
            } else {
                Cursor::Default
            })
            .size(24.0, 24.0)
            .radius(12.0)
            .border(
                if selected { 2.0 } else { 1.0 },
                if selected {
                    p.control_text
                } else {
                    p.border_strong
                },
            )
            .focus_ring(2.0, 1.0, p.accent)
            .fill(sampled.map_or(Color::TRANSPARENT, |color| {
                tokens::annotation_color(rgb(color))
            }))
            .on_press(move |s: &mut State| {
                if let Some(color) = s.settings_preferences.editor.pen.sampled_color {
                    s.choose_style_color(target, rgb(color));
                }
            }),
    );
    let manage = inspector_icon_button(
        p,
        "manage-pen-colors",
        "Manage colors in Settings",
        Icon::PaletteManage,
        false,
    )
    .on_press(State::show_color_palette_settings);
    let mut actions = row().gap(5.0).center_y().child(manage);
    if palette.len() > QUICK_COLORS {
        let expanded = s.brush_inspector.palette_expanded;
        let label = if expanded {
            "Show fewer colors".into()
        } else if palette.len() - count == 1 {
            "Show 1 more color".into()
        } else {
            format!("Show {} more colors", palette.len() - count)
        };
        actions = actions.child(
            inspector_icon_button(
                p,
                "expand-brush-colors",
                label,
                if expanded {
                    Icon::PaletteFold
                } else {
                    Icon::PaletteReveal
                },
                expanded,
            )
            .expanded(expanded)
            .on_press(|s: &mut State| {
                s.brush_inspector.palette_expanded = !s.brush_inspector.palette_expanded
            }),
        );
    }
    col()
        .w_full()
        .gap(3.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(heading.w(0.0).min_w(0.0).grow(1.0))
                .child(actions),
        )
        .child(swatches)
}

pub(super) fn appearance(s: &State, p: &Palette) -> El {
    let (summary, body) = if let Some((doc, target)) = s.brush_target() {
        let (style, mut opacity) = s.brush_value(target).expect("validated style");
        let mut mixed = [false; 2];
        let mut mixed_color = false;
        let mut show_stroke = true;
        if matches!(target, Target::Multiple(_)) {
            let runtime = s.document_runtime.as_ref().expect("verified selection");
            for id in runtime.view().selected_nodes() {
                let node = runtime
                    .editor()
                    .document()
                    .node(*id)
                    .expect("verified node");
                if let Some(other) = stroke(node) {
                    mixed_color |= other.color != style.color;
                    mixed[Field::Width as usize] |= other.width != style.width;
                } else {
                    show_stroke = false
                }
                mixed[Field::Opacity as usize] |= node.meta().opacity != opacity;
            }
        }
        if let Some(draft) = s.active_style_slider()
            && draft.target == target
            && let Change::Opacity(value) = draft.change
        {
            opacity = value;
            mixed[Field::Opacity as usize] = false;
        }
        let opacity_display = if mixed[Field::Opacity as usize] {
            "Mixed".into()
        } else {
            format!("{:.0}", opacity.get() * 100.0)
        };
        let mut body = col().w_full().gap(9.0);
        if show_stroke {
            body = body
                .child(palette_controls(
                    s,
                    p,
                    ColorTarget {
                        document: doc,
                        style: target,
                        role: ColorRole::Primary,
                    },
                    style.color,
                    mixed_color,
                    text(if mixed_color {
                        "Color (mixed)"
                    } else {
                        "Color"
                    })
                    .font(p.label())
                    .color(p.muted),
                ))
                .child(stroke_width_controls(
                    s,
                    p,
                    doc,
                    target,
                    style.width,
                    mixed[Field::Width as usize],
                ));
        }
        body = body.child(
            col()
                .w_full()
                .gap(2.0)
                .child(field_control(
                    s,
                    p,
                    doc,
                    target,
                    Field::Opacity,
                    opacity_display,
                ))
                .child(slider(
                    p,
                    doc,
                    target,
                    Field::Opacity,
                    opacity.get() * 100.0,
                    100,
                )),
        );
        (String::new(), body)
    } else if s.active_editor_tool() == EditorTool::Eraser {
        (
            format!("{:.0} px brush", s.eraser_diameter()),
            col()
                .w_full()
                .gap(6.0)
                .child(eraser_adjustment(s, p))
                .child(
                    text("Drag to erase ink. Ctrl+click removes a whole object.")
                        .font(p.label())
                        .wrap()
                        .color(p.muted),
                ),
        )
    } else if let Some(body) = super::annotation_tools::appearance(s, p) {
        let tool = s.active_editor_tool();
        (
            if tool == EditorTool::Step {
                String::new()
            } else {
                tool.label().to_owned()
            },
            body,
        )
    } else {
        (
            "Document".to_owned(),
            text("Select an annotation to inspect its appearance.")
                .font(p.label())
                .color(p.muted),
        )
    };
    inspector_section(
        p,
        "appearance-section",
        "Appearance",
        summary,
        DocumentInspectorSection::Appearance,
        s.inspector_section_is_collapsed(DocumentInspectorSection::Appearance),
        body,
    )
}

pub(super) fn target_label(s: &State) -> String {
    match s.brush_target().map(|(_, t)| t) {
        Some(Target::Pen) => "Pen defaults".into(),
        Some(Target::Highlighter) => "Highlighter defaults".into(),
        Some(Target::Multiple(_)) => format!(
            "{} selected annotations",
            s.document_runtime
                .as_ref()
                .map_or(0, |r| r.view().selected_nodes().len())
        ),
        Some(Target::Selection(id)) => {
            let node = s
                .document_runtime
                .as_ref()
                .and_then(|r| r.editor().document().node(id));
            if node.is_some_and(|n| matches!(n.kind(), NodeKind::Highlight(_))) {
                "Selected highlight".into()
            } else {
                "Selected pen stroke".into()
            }
        }
        Some(Target::Annotation(..)) | None => s.active_editor_tool().label().into(),
    }
}

const LAYERS_PER_PAGE: usize = 24;
const HISTORY_PER_PAGE: usize = 8;

fn pages(
    p: &Palette,
    key: &'static str,
    page: usize,
    count: usize,
    page_size: usize,
    change_page: impl Fn(&mut State, usize) + Copy + 'static,
) -> El {
    let page_count = count.div_ceil(page_size);
    let mut bar = row().key(key).w_full().gap(4.0).center_y().child(
        text(format!("{} / {page_count}", page + 1))
            .grow(1.0)
            .min_w(0.0)
            .font(p.label())
            .color(p.muted),
    );
    for (label, dest, enabled) in [
        ("Previous", page.saturating_sub(1), page > 0),
        ("Next", page + 1, page + 1 < page_count),
    ] {
        bar = bar.child(
            settings::action_button(p, "inspector-page-button", label)
                .key(format!("{key}-{label}"))
                .label(format!("{label} page"))
                .disabled(!enabled)
                .focusable(enabled)
                .px(6.0)
                .on_press(move |s: &mut State| change_page(s, dest)),
        );
    }
    bar
}
fn kind_name(node: &Node) -> &'static str {
    match node.kind() {
        NodeKind::Stroke(_) => "Pen stroke",
        NodeKind::Highlight(_) => "Highlight",
        NodeKind::Line(_) => "Line",
        NodeKind::Arrow(_) => "Arrow",
        NodeKind::Rectangle(s) => {
            if s.style.corner_radius > 0.0 {
                "Rounded rectangle"
            } else {
                "Rectangle"
            }
        }
        NodeKind::Ellipse(_) => "Ellipse",
        NodeKind::Text(_) => "Text",
        NodeKind::Blur(_) => "Blur",
        NodeKind::Pixelate(_) => "Pixelate",
        NodeKind::SecureRedaction(_) => "Secure redaction",
        NodeKind::StepBadge(_) => "Step",
        NodeKind::Group(_) => "Group",
    }
}
fn timeline_label(cmd: &EditCommand) -> String {
    match cmd {
        EditCommand::Insert { node, .. } => format!("Add {}", kind_name(node)),
        EditCommand::Remove { node, .. } => format!("Remove {}", kind_name(node)),
        EditCommand::BrushMask { .. } => "Brush erase".into(),
        EditCommand::Replace { before, after, .. } => {
            let action = if before.meta().locked != after.meta().locked {
                "Change lock"
            } else if before.meta().visible != after.meta().visible {
                "Change visibility"
            } else if before.meta().transform != after.meta().transform {
                "Transform"
            } else {
                "Edit"
            };
            format!("{action} {}", kind_name(after))
        }
        EditCommand::Batch { commands } => {
            let count = commands.len();
            if commands
                .iter()
                .all(|c| matches!(c, EditCommand::Remove { .. }))
            {
                format!("Remove {count} objects")
            } else if commands.iter().all(|c| {
                matches!(
                    c,
                    EditCommand::Remove { .. } | EditCommand::BrushMask { .. }
                )
            }) {
                format!("Brush erase on {count} objects")
            } else {
                format!("Edit {count} objects")
            }
        }
        EditCommand::Reorder { .. } => "Reorder layers".into(),
        EditCommand::Group { .. } => "Group layers".into(),
        EditCommand::Ungroup { .. } => "Ungroup layers".into(),
        EditCommand::SetCrop { .. } => "Crop image".into(),
        EditCommand::SetCropOrientation { .. } => "Rotate crop".into(),
    }
}
pub(super) fn history(s: &State, p: &Palette) -> El {
    let empty = || text("No edits yet").font(p.label()).color(p.muted);
    let mut list = col().w_full().gap(7.0).instant_changes();
    if s.inspector_tab_value() != InspectorTab::History {
        return list;
    }
    list = list.child(history_controls(s, p));
    let Some(runtime) = &s.document_runtime else {
        return list.child(empty());
    };
    let editor = runtime.editor();
    let stats = editor.stats();
    let command_count = stats.undo_commands + stats.redo_commands;
    if command_count == 0 {
        return list.child(empty());
    }
    let show_base = stats.undo_commands == 0;
    let count = command_count + usize::from(show_base);
    let token = runtime.operation_token();
    let page = s
        .brush_inspector
        .history_page
        .filter(|(generation, _)| *generation == token)
        .map_or(stats.redo_commands / HISTORY_PER_PAGE, |(_, page)| page);
    let start = page * HISTORY_PER_PAGE;
    let mut entries = col().key("history-entries").w_full().gap(2.0);
    for (index, (cmd, applied)) in editor
        .history_entries()
        .rev()
        .enumerate()
        .skip(start)
        .take(HISTORY_PER_PAGE)
    {
        let current = applied && index == stats.redo_commands;
        entries = entries.child(history_entry(
            p,
            index,
            timeline_label(cmd),
            current,
            !applied,
        ));
    }
    if show_base && (start..start + HISTORY_PER_PAGE).contains(&command_count) {
        entries = entries.child(history_entry(
            p,
            command_count,
            "Before these edits",
            true,
            false,
        ));
    }
    list = list.child(entries);
    if count > HISTORY_PER_PAGE {
        list = list.child(pages(
            p,
            "history-page",
            page,
            count,
            HISTORY_PER_PAGE,
            move |s, page| {
                s.brush_inspector.history_page = Some((token, page));
            },
        ));
    }
    list.child(property_row(
        p,
        "History memory",
        format!("{} KiB", stats.retained_bytes.div_ceil(1024)),
    ))
}

fn history_controls(s: &State, p: &Palette) -> El {
    let actions: [(_, _, _, _, _, fn(&mut State)); 2] = [
        (
            "history-undo",
            "Undo",
            Icon::Undo,
            "Ctrl+Z",
            s.undo_count() > 0,
            State::undo,
        ),
        (
            "history-redo",
            "Redo",
            Icon::Redo,
            "Ctrl+Y",
            s.redo_count() > 0,
            State::redo,
        ),
    ];
    row().w_full().gap(6.0).children(actions.into_iter().map(
        |(key, label, glyph, shortcut, enabled, action)| {
            let ink = if enabled { p.control_text } else { p.disabled };
            row()
                .key(key)
                .role("button")
                .label(label)
                .shortcut_hint(shortcut)
                .grow(1.0)
                .min_w(0.0)
                .min_h(row_height(32.0, p.label(), 8.0))
                .gap(5.0)
                .center()
                .radius(5.0)
                .border(1.0, p.border)
                .fill(p.bar)
                .hover(p.surface_hover)
                .press(p.accent_soft)
                .focus_ring(2.0, 1.0, p.accent)
                .focusable(enabled)
                .disabled(!enabled)
                .cursor(Cursor::Pointer)
                .child(icon(glyph, ink).size(17.0, 17.0))
                .child(text(label).font(p.label()).color(ink).a11y_hidden())
                .on_press(action)
        },
    ))
}

fn history_entry(
    p: &Palette,
    index: usize,
    label: impl Into<String>,
    current: bool,
    undone: bool,
) -> El {
    let ink = if undone {
        p.muted
    } else if current {
        p.accent_text
    } else {
        p.control_text
    };
    let mut entry = row()
        .key(format!("history-entry-{index}"))
        .w_full()
        .min_h(row_height(26.0, p.label(), 8.0))
        .gap(7.0)
        .px(6.0)
        .center_y()
        .radius(4.0)
        .fill(if current { p.accent_soft } else { p.surface })
        .child(
            text(label.into())
                .font(p.label())
                .color(ink)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if current || undone {
        entry = entry.child(
            text(if current { "Current" } else { "Undone" })
                .font(p.label())
                .color(if current { p.text_on_accent() } else { p.muted })
                .radius(3.0)
                .px(5.0)
                .py(1.0)
                .fill(if current { p.accent } else { p.bar }),
        );
    }
    entry
}

pub(super) fn layer_summary(s: &State) -> String {
    let count = s
        .document_runtime
        .as_ref()
        .map_or(0, |r| r.editor().document().nodes().len());
    if count == 0 {
        "Background capture".into()
    } else {
        format!(
            "{count} top-level annotation{}",
            if count == 1 { "" } else { "s" }
        )
    }
}
fn flatten_rows<'a>(
    nodes: &'a [Node],
    level: usize,
    collapsed: &std::collections::BTreeSet<NodeId>,
    rows: &mut Vec<(&'a Node, usize)>,
) {
    for node in nodes.iter().rev() {
        rows.push((node, level));
        if !collapsed.contains(&node.id())
            && let NodeKind::Group(g) = node.kind()
        {
            flatten_rows(g.children(), level + 1, collapsed, rows)
        }
    }
}
impl State {
    fn rename_layer(&mut self, id: NodeId, tx: &mut Tx) {
        let Some(doc) = self.document_runtime().map(|r| r.editor().document()) else {
            return;
        };
        let Some(node) = editable_node(doc, id) else {
            return;
        };
        let mut edit = TextEdit::new(
            node.meta()
                .accessibility_label
                .as_deref()
                .unwrap_or_else(|| kind_name(node)),
        );
        edit.set_selection(0, edit.text.len());
        self.brush_inspector.rename = Some(id);
        self.brush_inspector.rename_edit = edit;
        tx.focus("layer-rename", true);
    }
    fn finish_layer_name(&mut self, id: NodeId) {
        if self.brush_inspector.rename != Some(id) {
            return;
        }
        self.brush_inspector.rename = None;
        let edit = std::mem::take(&mut self.brush_inspector.rename_edit);
        let Some(doc) = self.document_runtime().map(|r| r.editor().document()) else {
            return;
        };
        let Some(node) = editable_node(doc, id) else {
            return;
        };
        let label = edit.text.trim();
        let label = if label.is_empty() {
            None
        } else {
            Some(label.to_owned())
        };
        if label == node.meta().accessibility_label
            || (label.as_deref() == Some(kind_name(node))
                && node.meta().accessibility_label.is_none())
        {
            return;
        }
        let mut after = node.clone();
        after.meta_mut().accessibility_label = label;
        self.commit_annotation(
            EditCommand::Replace {
                id,
                before: node.clone(),
                after,
            },
            "Rename layer",
        );
    }
    fn select_layer_row(&mut self, id: NodeId, mods: rune::Mods) {
        self.activate_tool(EditorTool::Select);
        let Some(runtime) = self.document_runtime.as_mut() else {
            return;
        };
        let mut selected = runtime.view().selected_nodes().clone();
        if mods.shift {
            let mut rows = Vec::new();
            flatten_rows(
                runtime.editor().document().nodes(),
                0,
                &self.brush_inspector.collapsed_groups,
                &mut rows,
            );
            let clicked = rows.iter().position(|(n, _)| n.id() == id);
            let anchor = self
                .brush_inspector
                .layer_anchor
                .and_then(|a| rows.iter().position(|(n, _)| n.id() == a));
            if let (Some(a), Some(b)) = (anchor, clicked) {
                selected = rows[a.min(b)..=a.max(b)]
                    .iter()
                    .map(|(n, _)| n.id())
                    .collect();
            } else {
                selected.insert(id);
            }
        } else if mods.cmd {
            if !selected.remove(&id) {
                selected.insert(id);
            }
        } else {
            selected.clear();
            selected.insert(id);
        }
        if !mods.shift {
            self.brush_inspector.layer_anchor = Some(id)
        }
        runtime.view_mut().set_selected_nodes(selected);
    }
}

pub(super) fn layers(s: &State, p: &Palette) -> El {
    const GAP: f32 = 3.0;
    let height = row_height(30.0, p.label(), 8.0);
    let mut body = col().w_full().gap(GAP).instant_changes();
    if s.inspector_tab_value() != InspectorTab::Layers {
        return body;
    }
    if let Some(runtime) = &s.document_runtime {
        let mut nodes = Vec::new();
        flatten_rows(
            runtime.editor().document().nodes(),
            0,
            &s.brush_inspector.collapsed_groups,
            &mut nodes,
        );
        let count = nodes.len();
        let page = s
            .brush_inspector
            .layer_page
            .min(count.saturating_sub(1) / LAYERS_PER_PAGE);
        let visible: Rc<[NodeId]> = nodes
            .iter()
            .skip(page * LAYERS_PER_PAGE)
            .take(LAYERS_PER_PAGE)
            .map(|(n, _)| n.id())
            .collect();
        let token = runtime.operation_token();
        for (i, (node, level)) in nodes
            .into_iter()
            .skip(page * LAYERS_PER_PAGE)
            .take(LAYERS_PER_PAGE)
            .enumerate()
        {
            let id = node.id();
            let name = node
                .meta()
                .accessibility_label
                .as_deref()
                .unwrap_or_else(|| kind_name(node));
            let selected = runtime.view().selected_nodes().contains(&id);
            let dragging = s.brush_inspector.layer_drag == Some((token, id));
            let (background, foreground) = if selected {
                (p.accent_soft, p.accent_text)
            } else {
                (p.surface, p.control_text)
            };
            let (background, foreground) = if dragging {
                (foreground, background)
            } else {
                (background, foreground)
            };
            let icon_ink = if dragging || selected {
                foreground
            } else {
                p.muted
            };
            let mut line = row()
                .key(format!("layer-{}", id.as_uuid()))
                .w_full()
                .h(height)
                .pl(4.0 + level.min(4) as f32 * 5.0)
                .pr(3.0)
                .gap(3.0)
                .center_y()
                .radius(4.0)
                .fill(background);
            if matches!(node.kind(), NodeKind::Group(_)) {
                let expanded = !s.brush_inspector.collapsed_groups.contains(&id);
                line = line.child(
                    el().role("button")
                        .label(if expanded {
                            "Collapse group"
                        } else {
                            "Expand group"
                        })
                        .expanded(expanded)
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(18.0, 24.0)
                        .center()
                        .child(icon(
                            if expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::Collapse
                            },
                            icon_ink,
                        ))
                        .on_press(move |s: &mut State| {
                            if !s.brush_inspector.collapsed_groups.remove(&id) {
                                s.brush_inspector.collapsed_groups.insert(id);
                            }
                        }),
                );
            }
            let field = if s.brush_inspector.rename == Some(id) {
                text_input(&s.brush_inspector.rename_edit, p.label())
                    .key("layer-rename")
                    .label("Layer name")
                    .single_line()
                    .grow(1.0)
                    .min_w(0.0)
                    .h(26.0)
                    .px(4.0)
                    .color(foreground)
                    .border(1.0, p.accent)
                    .on_edit(|s: &mut State| &mut s.brush_inspector.rename_edit)
                    .on_submit(move |s: &mut State, tx| {
                        s.finish_layer_name(id);
                        tx.focus(format!("layer-name-{}", id.as_uuid()), true);
                    })
                    .on_focus_change(move |s: &mut State, focused, _| {
                        if !focused {
                            s.finish_layer_name(id)
                        }
                    })
                    .on_input_key(move |s: &mut State, e, tx| {
                        if e.key == Key::Escape {
                            s.brush_inspector.rename = None;
                            tx.focus(format!("layer-name-{}", id.as_uuid()), true);
                            return true;
                        }
                        false
                    })
            } else {
                text(name.to_owned())
                    .role("option")
                    .key(format!("layer-name-{}", id.as_uuid()))
                    .label(name.to_owned())
                    .checked(selected)
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .font(p.label())
                    .color(foreground)
                    .on_press_tx(move |s: &mut State, tx| s.select_layer_row(id, tx.mods()))
                    .on_double_press_tx(move |s: &mut State, tx| s.rename_layer(id, tx))
                    .on_key(move |s: &mut State, e, tx| {
                        if e.key == Key::Function(2) {
                            s.rename_layer(id, tx);
                            return true;
                        }
                        false
                    })
            };
            line = line.child(field);
            let targets = Rc::clone(&visible);
            line = line.child(
                el().key(format!("layer-drag-{}", id.as_uuid()))
                    .size(25.0, 25.0)
                    .center()
                    .role("button")
                    .label("Drag to reorder")
                    .help("Drag to reorder")
                    .radius(4.0)
                    .hover(if dragging {
                        Color::TRANSPARENT
                    } else {
                        p.surface_hover
                    })
                    .child(icon(Icon::LayerGrip, icon_ink).size(18.0, 18.0))
                    .cursor(if dragging {
                        Cursor::Grabbing
                    } else {
                        Cursor::Grab
                    })
                    .on_drag(move |s: &mut State, drag, tx| {
                        tx.instant();
                        if drag.phase == Phase::Down {
                            s.brush_inspector.layer_drag = Some((token, id));
                            s.brush_inspector.drop_target = None;
                            return;
                        }
                        let active = s.brush_inspector.layer_drag == Some((token, id));
                        let target = (!drag.cancelled() && active)
                            .then(|| (i as isize) + (drag.dy / (height + GAP)).round() as isize)
                            .and_then(|index| usize::try_from(index).ok())
                            .and_then(|index| targets.get(index))
                            .copied();
                        let command = target.and_then(|to| {
                            let runtime = s.document_runtime()?;
                            runtime.accepts(token).then_some(())?;
                            runtime.editor().document().move_layer_to(id, to)
                        });
                        if drag.phase == Phase::Up {
                            s.brush_inspector.layer_drag = None;
                            s.brush_inspector.drop_target = None;
                            if let Some(cmd) = command {
                                s.commit_annotation(cmd, "Reorder layer");
                            }
                        } else {
                            s.brush_inspector.drop_target =
                                if command.is_some() { target } else { None };
                        }
                    }),
            );
            let drop_candidate = s
                .brush_inspector
                .layer_drag
                .is_some_and(|(t, _)| t == token)
                && s.brush_inspector.drop_target == Some(id);
            line = line.border(
                1.0,
                if drop_candidate {
                    p.accent
                } else {
                    Color::TRANSPARENT
                },
            );
            for (lock, value, kind, label) in [
                (
                    false,
                    node.meta().visible,
                    if node.meta().visible {
                        Icon::Visible
                    } else {
                        Icon::Hidden
                    },
                    "Visibility",
                ),
                (
                    true,
                    node.meta().locked,
                    if node.meta().locked {
                        Icon::Locked
                    } else {
                        Icon::Unlocked
                    },
                    "Lock",
                ),
            ] {
                line = line.child(
                    el().key(format!("layer-{label}-{}", id.as_uuid()))
                        .role("button")
                        .label(format!("{label}: {name}"))
                        .checked(value)
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(25.0, 25.0)
                        .center()
                        .radius(4.0)
                        .hover(if dragging {
                            Color::TRANSPARENT
                        } else {
                            p.surface_hover
                        })
                        .focus_ring(2.0, 1.0, p.accent)
                        .child(icon(kind, icon_ink).size(18.0, 18.0))
                        .on_press(move |s: &mut State| {
                            if lock {
                                s.toggle_layer_lock(id)
                            } else {
                                s.toggle_layer_visibility(id)
                            }
                        }),
                );
            }
            body = body.child(line);
        }
        if count > LAYERS_PER_PAGE {
            body = body.child(pages(
                p,
                "layer-page",
                page,
                count,
                LAYERS_PER_PAGE,
                |s, page| {
                    s.brush_inspector.layer_page = page;
                },
            ));
        }
    }
    body.child(
        row()
            .key("layer-annotation")
            .label("Background capture, locked")
            .w_full()
            .h(height)
            .gap(5.0)
            .center_y()
            .child(icon(Icon::Locked, p.muted).size(18.0, 18.0))
            .child(text("Background capture").font(p.label()).color(p.muted)),
    )
}
