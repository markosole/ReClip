use super::*;
use crate::style_inspector::inspector_icon_button;
use runeshot_editor::{Document, HistoryRevision};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
struct NumberInput {
    edit: rune::TextEdit,
    changed: bool,
}

#[derive(Debug)]
pub(super) struct NumberSequence {
    next: u32,
    manual: Option<u32>,
    history: BTreeMap<HistoryRevision, (u32, u32)>,
    input: Option<NumberInput>,
    invalid: bool,
    preview: RefCell<Option<(StepBadgeNode, rune::Shape)>>,
}

impl Default for NumberSequence {
    fn default() -> Self {
        Self {
            next: 1,
            manual: None,
            history: BTreeMap::new(),
            input: None,
            invalid: false,
            preview: RefCell::default(),
        }
    }
}

impl NumberSequence {
    pub(super) fn from_document(document: &Document) -> Self {
        Self {
            next: number_after_existing_badges(document.nodes()),
            ..Self::default()
        }
    }

    pub(super) fn set_automatic_next(&mut self, number: u32) {
        self.next = number;
        self.manual = None;
        self.input = None;
        self.invalid = false;
    }
}

fn number_after_existing_badges(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .map(|n| match n.kind() {
            NodeKind::StepBadge(s) => s.number.saturating_add(1),
            NodeKind::Group(g) => number_after_existing_badges(g.children()),
            _ => 1,
        })
        .max()
        .unwrap_or(1)
}

impl State {
    pub(super) fn next_badge_number(&self) -> u32 {
        let sequence = &self.annotations.number_sequence;
        match self.document_runtime() {
            Some(runtime) if self.annotations.owner != Some(runtime.id()) => {
                number_after_existing_badges(runtime.editor().document().nodes())
            }
            _ => sequence.manual.unwrap_or(sequence.next),
        }
    }

    pub(super) fn set_next_badge_number(&mut self, number: u32) {
        self.prepare_annotations();
        let sequence = &mut self.annotations.number_sequence;
        sequence.manual = Some(number);
        sequence.input = None;
        sequence.invalid = false;
    }

    pub(super) fn record_badge_sequence(&mut self, before: u32, after: u32) {
        let Some(runtime) = self.document_runtime.as_ref() else {
            return;
        };
        let editor = runtime.editor();
        let retained = editor.retained_revisions().collect::<BTreeSet<_>>();
        let sequence = &mut self.annotations.number_sequence;
        sequence
            .history
            .retain(|revision, _| retained.contains(revision));
        sequence.history.insert(editor.revision(), (before, after));
        sequence.set_automatic_next(after);
    }

    pub(crate) fn restore_badge_sequence(&mut self, revision: HistoryRevision, undo: bool) {
        let sequence = &mut self.annotations.number_sequence;
        if let Some(&(before, after)) = sequence.history.get(&revision) {
            sequence.next = if undo { before } else { after };
        }
    }

    pub(super) fn finish_badge_number_input(&mut self) -> bool {
        let sequence = &mut self.annotations.number_sequence;
        let Some(input) = sequence.input.take().filter(|input| input.changed) else {
            return true;
        };
        let Ok(number) = input.edit.text.trim().parse::<std::num::NonZeroU32>() else {
            sequence.input = Some(input);
            sequence.invalid = true;
            return false;
        };
        self.set_next_badge_number(number.get());
        true
    }
}

pub(super) fn preview(state: &State, palette: &Palette, options: &Options) -> El {
    const SIZE: f32 = 52.0;
    let sequence = &state.annotations.number_sequence;
    let number = if state.active_editor_tool() == EditorTool::Step {
        sequence
            .input
            .as_ref()
            .and_then(|input| input.edit.text.trim().parse::<std::num::NonZeroU32>().ok())
            .map_or_else(|| state.next_badge_number(), std::num::NonZeroU32::get)
    } else {
        options.badge_number
    };
    let badge = StepBadgeNode {
        center: point(0., 0.),
        radius: options.radius,
        number,
        fill: options.color,
        text_color: options.text_color,
    };
    let mut cache = sequence.preview.borrow_mut();
    if cache.as_ref().is_none_or(|(cached, _)| *cached != badge) {
        let scale = (22. / ui_scalar(badge.radius)).min(1.0);
        let node = Node::new(NodeId::new(), NodeKind::StepBadge(badge.clone()));
        let shape = runeshot_export::annotation_paths(&node)
            .ok()
            .flatten()
            .map_or_else(rune::Shape::new, |paths| {
                preview::annotation_shape(&paths, |p| p.map(|v| SIZE / 2.0 + v * scale), scale)
            });
        *cache = Some((badge, shape));
    }
    let (_, shape) = cache.as_ref().expect("badge preview is cached");
    el().key("step-badge-preview")
        .role("img")
        .label(format!("Badge preview {number}"))
        .size(SIZE, SIZE)
        .center()
        .radius(8.0)
        .fill(palette.transparency_alternate)
        .border(1.0, palette.border)
        .child(
            rune::canvas(shape.clone())
                .size(SIZE, SIZE)
                .layer_opacity(options.opacity)
                .a11y_hidden(),
        )
}

pub(super) fn controls(state: &State, palette: &Palette) -> El {
    let actions = row()
        .gap(4.0)
        .center_y()
        .child(
            inspector_icon_button(
                palette,
                "step-sequence-reset",
                "Reset next number to 1",
                Icon::SequenceReset,
                false,
            )
            .on_press(|s: &mut State| s.set_next_badge_number(1)),
        )
        .child(
            inspector_icon_button(
                palette,
                "step-renumber",
                "Renumber steps",
                Icon::SequenceRenumber,
                false,
            )
            .on_press(State::renumber_badges),
        );
    if state.active_editor_tool() != EditorTool::Step {
        return actions;
    }

    const LABEL: &str = "Next number";
    let baseline = state.next_badge_number().to_string();
    let fallback = rune::TextEdit::new(&baseline);
    let sequence = &state.annotations.number_sequence;
    let current = sequence
        .input
        .as_ref()
        .map_or(&fallback, |input| &input.edit);
    let input = rune::text_input(current, palette.label())
        .single_line()
        .key("step-next-number")
        .label(LABEL)
        .h(row_height(30., palette.label(), 6.))
        .w((palette.label().size * 6.0 + 12.0).clamp(70., 144.))
        .px(6.)
        .align(rune::Align::Center)
        .align_y(rune::Align::Center)
        .radius(5.)
        .border(1., palette.border)
        .fill(palette.surface)
        .color(palette.control_text)
        .caret(palette.control_text, palette.accent_soft)
        .on_edit(move |s: &mut State| {
            s.prepare_annotations();
            &mut s
                .annotations
                .number_sequence
                .input
                .get_or_insert_with(|| NumberInput {
                    edit: rune::TextEdit::new(&baseline),
                    changed: false,
                })
                .edit
        })
        .on_input_change(|s: &mut State, _| {
            let sequence = &mut s.annotations.number_sequence;
            if let Some(input) = &mut sequence.input {
                input.changed = true;
            }
            sequence.invalid = false;
        })
        .on_submit(|s: &mut State, tx| {
            if s.finish_badge_number_input() {
                tx.focus("capture-canvas", true);
            }
        })
        .on_focus_change(|s: &mut State, focused, _| {
            if !focused && !s.finish_badge_number_input() {
                s.annotations.number_sequence.input = None;
            }
        })
        .on_input_key(|s: &mut State, e, tx| {
            let sequence = &mut s.annotations.number_sequence;
            if e.key == Key::Escape
                && !sequence
                    .input
                    .as_ref()
                    .is_some_and(|input| input.edit.preedit().is_some())
            {
                sequence.input = None;
                sequence.invalid = false;
                tx.focus("capture-canvas", true);
                return true;
            }
            false
        });
    let mut result = col().w_full().gap(4.).child(
        row()
            .w_full()
            .flex_wrap()
            .center_y()
            .gap(5.)
            .child(
                text(LABEL)
                    .font(scaled_text(TextStyle::new(11.0, 500.0), palette.text_scale))
                    .color(palette.muted)
                    .grow(1.0),
            )
            .child(row().gap(5.0).center_y().child(input).child(actions)),
    );
    if sequence.invalid {
        result = result.child(
            text("Enter a whole number from 1 to 4,294,967,295.")
                .role("alert")
                .color(palette.warning)
                .font(palette.label())
                .wrap(),
        );
    }
    result
}
