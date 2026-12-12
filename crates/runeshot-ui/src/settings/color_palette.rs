//! Edits stay local to one picker until the user saves the swatch.
use super::*;
use crate::style_inspector::ColorTarget;
use rune::{Color, Key, Phase, TextEdit};
use runeshot_app::{MAX_PEN_SWATCH_NAME_CHARS, MAX_PEN_SWATCHES, PenSwatch};

#[derive(Debug)]
pub(crate) struct PaletteEditor {
    original: Option<PenSwatch>,
    name: TextEdit,
    hex: TextEdit,
    color: [u8; 3],
    error: Option<&'static str>,
    drag_origin: Option<u8>,
    add_to: Option<ColorTarget>,
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if value.len() != 6 || !value.bytes().all(|v| v.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn ink(color: [u8; 3]) -> Color {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.);
    crate::tokens::annotation_color(
        runeshot_editor::Rgba::new(r, g, b, 1.).expect("normalized RGB"),
    )
}

impl PaletteEditor {
    fn new(original: Option<PenSwatch>, color: [u8; 3]) -> Self {
        let name = original.as_ref().map_or("", |entry| entry.name.as_str());
        Self {
            name: TextEdit::new(name),
            hex: TextEdit::new(hex(color)),
            original,
            color,
            error: None,
            drag_origin: None,
            add_to: None,
        }
    }

    fn set_channel(&mut self, channel: usize, value: u8) {
        self.color[channel] = value;
        self.hex.replace_text(hex(self.color));
        self.error = None;
    }
}

impl State {
    pub(crate) fn show_color_palette_settings(&mut self) {
        self.open_palette_settings("manage-pen-colors");
    }

    pub(crate) fn show_add_color(&mut self, target: ColorTarget, color: [u8; 3], tx: &mut Tx) {
        if self.settings_preferences.editor.pen.palette.len() >= MAX_PEN_SWATCHES {
            return;
        }
        self.open_palette_settings("add-pen-color");
        let mut draft = PaletteEditor::new(None, color);
        draft.add_to = Some(target);
        self.settings_palette_editor = Some(draft);
        tx.focus("settings-color-hex", true);
    }

    fn open_palette_settings(&mut self, invoker: &'static str) {
        let drawer = self.inspector_drawer.take();
        self.show_app_settings();
        // Settings replaces the entire view. Restore the original drawer and its invoker
        // when the editor is drawn again so Back can focus the control that opened it.
        self.inspector_drawer = drawer;
        self.settings_return_focus = Some(invoker);
        self.settings_page = SettingsPage::Colors;
        self.settings_palette_editor = None;
    }

    fn start_palette_edit(&mut self, original: Option<PenSwatch>, tx: &mut Tx) {
        let color = original
            .as_ref()
            .map_or(self.settings_preferences.editor.pen.color, |s| s.color);
        self.settings_palette_editor = Some(PaletteEditor::new(original, color));
        tx.focus("settings-color-name", true);
    }

    pub(crate) fn cancel_palette_edit(&mut self, tx: &mut Tx) {
        if let Some(draft) = self.settings_palette_editor.take() {
            if draft.add_to.is_some() {
                self.close_app_settings(tx);
            } else {
                self.focus_palette_entry(draft.original.as_ref(), tx);
            }
        }
    }

    fn focus_palette_entry(&self, swatch: Option<&PenSwatch>, tx: &mut Tx) {
        let items = &self.settings_preferences.editor.pen.palette;
        let index = swatch.and_then(|s| items.iter().position(|item| item == s));
        if let Some(index) = index {
            tx.focus(&format!("settings-color-edit-{index}"), true)
        } else {
            tx.focus("settings-color-add", true)
        }
    }

    fn save_palette_edit(&mut self, tx: &mut Tx) {
        let Some(draft) = self.settings_palette_editor.as_mut() else {
            return;
        };
        let Some(color) = parse_hex(&draft.hex.text) else {
            draft.error = Some("Enter a six-digit hex color, such as #25A47D.");
            tx.focus("settings-color-hex", true);
            return;
        };
        let name = draft.name.text.trim();
        if name.chars().count() > MAX_PEN_SWATCH_NAME_CHARS || name.chars().any(char::is_control) {
            draft.error = Some("Use up to 32 printable characters for the swatch name.");
            tx.focus("settings-color-name", true);
            return;
        }
        let name = if name.is_empty() {
            hex(color)
        } else {
            name.to_owned()
        };
        let entry = PenSwatch::new(name, color);
        let items = &self.settings_preferences.editor.pen.palette;
        if let Some(before) = draft.original.as_ref()
            && !items.contains(before)
        {
            draft.error = Some("This swatch changed in another window. Cancel and reopen it.");
            return;
        }
        if items.iter().any(|item| {
            Some(item) != draft.original.as_ref()
                && item.name.to_lowercase() == entry.name.to_lowercase()
        }) {
            draft.error = Some("A swatch already uses this name.");
            tx.focus("settings-color-name", true);
            return;
        }
        if draft.original.is_none() && items.len() >= MAX_PEN_SWATCHES {
            draft.error = Some("The palette is full. Remove a swatch to add another.");
            return;
        }
        let change = match draft.original.as_ref() {
            None => Some(PreferenceChange::AddPenSwatch(entry.clone())),
            Some(before) if before != &entry => Some(PreferenceChange::EditPenSwatch {
                before: before.clone(),
                after: entry.clone(),
            }),
            Some(_) => None,
        };
        let add_to = draft.add_to;
        if let Some(change) = change {
            self.change_app_setting(change);
        }
        self.settings_palette_editor = None;
        if let Some(target) = add_to {
            self.apply_added_color(target, color);
            self.close_app_settings(tx);
            if self.settings_preferences.editor.pen.palette.len() == MAX_PEN_SWATCHES {
                tx.focus("manage-pen-colors", true);
            }
        } else {
            self.focus_palette_entry(Some(&entry), tx);
        }
    }
}

pub(super) fn screen(ui: SettingsLayout<'_>, state: &State) -> El {
    if let Some(draft) = state.settings_palette_editor.as_ref() {
        return picker(ui, draft);
    }
    let swatches = &state.settings_preferences.editor.pen.palette;
    let add = ui
        .labeled_control("settings-color-add", "Add color")
        .disabled(swatches.len() >= MAX_PEN_SWATCHES)
        .on_press_tx(|s: &mut State, tx| s.start_palette_edit(None, tx));
    let mut items = col().w_full().gap(2.).child(row().padding(10.).child(add));
    for (index, entry) in swatches.iter().enumerate() {
        let edit = entry.clone();
        let remove = entry.clone();
        items = items.child(
            row()
                .w_full()
                .center_y()
                .padding(8.)
                .gap(8.)
                .child(chip(entry.color, ui.palette, 24.))
                .child(
                    col()
                        .min_w(0.)
                        .grow(1.)
                        .child(text(entry.name.clone()).font(ui.palette.title()).wrap())
                        .child(
                            text(hex(entry.color))
                                .font(ui.palette.label())
                                .color(ui.palette.muted),
                        ),
                )
                .child(
                    ui.labeled_control("settings-color-edit", "Edit")
                        .key(format!("settings-color-edit-{index}"))
                        .label(format!("Edit {}", entry.name))
                        .on_press_tx(move |s: &mut State, tx| {
                            s.start_palette_edit(Some(edit.clone()), tx)
                        }),
                )
                .child(
                    ui.labeled_control("settings-color-remove", "Remove")
                        .key(format!("settings-color-remove-{index}"))
                        .label(format!("Remove {}", entry.name))
                        .on_press_tx(move |s: &mut State, tx| {
                            s.change_app_setting(PreferenceChange::RemovePenSwatch(remove.clone()));
                            let count = s.settings_preferences.editor.pen.palette.len();
                            if count > 0 {
                                tx.focus(
                                    &format!("settings-color-edit-{}", index.min(count - 1)),
                                    true,
                                )
                            } else {
                                tx.focus("settings-color-add", true)
                            }
                        }),
                )
                .fill(ui.palette.bar),
        );
    }
    ui.section("Colors", Icon::Pen, [items])
}

fn chip(rgb: [u8; 3], p: &Palette, size: f32) -> El {
    el().size(size, size)
        .radius(6.)
        .fill(ink(rgb))
        .border(1., p.border_strong)
        .a11y_hidden()
}

fn picker(ui: SettingsLayout<'_>, draft: &PaletteEditor) -> El {
    let title = if draft.original.is_some() {
        "Edit color"
    } else {
        "Add color"
    };
    let p = ui.palette;
    let mut form = col()
        .w_full()
        .fill(p.bar)
        .padding(12.)
        .gap(9.)
        .child(
            row()
                .w_full()
                .gap(10.)
                .center_y()
                .child(chip(draft.color, p, 40.))
                .child(
                    text(hex(draft.color))
                        .key("settings-color-preview")
                        .label(format!("Color preview {}", hex(draft.color)))
                        .font(p.title()),
                ),
        )
        .child(field(ui, draft, false))
        .child(field(ui, draft, true));
    for channel in 0..3 {
        form = form.child(channel_slider(ui, draft, channel));
    }
    if let Some(error) = draft.error {
        form = form.child(
            text(error)
                .role("alert")
                .font(p.label())
                .color(p.warning)
                .wrap(),
        );
    }
    form = form.child(
        row()
            .w_full()
            .gap(8.)
            .child(
                ui.labeled_control("settings-color-save", "Save color")
                    .on_press_tx(State::save_palette_edit),
            )
            .child(
                ui.labeled_control("settings-color-cancel", "Cancel")
                    .on_press_tx(State::cancel_palette_edit),
            ),
    );
    ui.section(title, Icon::Pen, [form])
}

fn field(ui: SettingsLayout<'_>, draft: &PaletteEditor, is_hex: bool) -> El {
    let p = ui.palette;
    let (key, label, edit) = if is_hex {
        ("settings-color-hex", "Hex color", &draft.hex)
    } else {
        ("settings-color-name", "Swatch name", &draft.name)
    };
    let input = rune::text_input(edit, p.title())
        .key(key)
        .label(label)
        .single_line()
        .w_full()
        .h(30.)
        .px(8.)
        .align_y(rune::Align::Center)
        .radius(5.)
        .border(1., p.border)
        .fill(p.surface)
        .color(p.control_text)
        .caret(p.control_text, p.accent_soft)
        .on_edit(move |s: &mut State| {
            let draft = s.settings_palette_editor.as_mut().expect("active picker");
            if is_hex {
                &mut draft.hex
            } else {
                &mut draft.name
            }
        })
        .on_input_change(move |s: &mut State, _| {
            if let Some(d) = s.settings_palette_editor.as_mut() {
                d.error = None;
                if is_hex && let Some(value) = parse_hex(&d.hex.text) {
                    d.color = value;
                }
            }
        })
        .on_submit(State::save_palette_edit)
        .on_input_key(|s: &mut State, e, tx| {
            if e.key == Key::Escape {
                if s.settings_palette_editor
                    .as_ref()
                    .is_some_and(|d| d.name.preedit().is_some() || d.hex.preedit().is_some())
                {
                    return false;
                }
                s.cancel_palette_edit(tx);
                return true;
            }
            false
        });
    col()
        .w_full()
        .gap(3.)
        .child(text(label).font(p.label()).color(p.muted))
        .child(input)
}

fn channel_slider(ui: SettingsLayout<'_>, d: &PaletteEditor, i: usize) -> El {
    let p = ui.palette;
    let name = ["Red", "Green", "Blue"][i];
    let key = ["settings-color-r", "settings-color-g", "settings-color-b"][i];
    let value = d.color[i];
    let mut lo = d.color;
    let mut hi = d.color;
    lo[i] = 0;
    hi[i] = 255;
    let t = f32::from(value) / 255.;
    let update = move |s: &mut State, value: f64| {
        if value.is_finite()
            && let Some(d) = s.settings_palette_editor.as_mut()
        {
            d.set_channel(i, value.round().clamp(0., 255.) as u8);
        }
    };
    let slider = row()
        .key(key)
        .label(format!("{name} channel"))
        .role("slider")
        .focusable(true)
        .range_value(f64::from(value), 0., 255.)
        .range_step(1.)
        .w_full()
        .h(22.)
        .center_y()
        .cursor(Cursor::Pointer)
        .focus_ring(2., 1., p.accent)
        .child(
            row()
                .w_full()
                .h(12.)
                .radius(6.)
                .clip_rounded(6.)
                .center_y()
                .linear_gradient(std::f32::consts::FRAC_PI_2, [(0., ink(lo)), (1., ink(hi))])
                .child(el().w(0.).grow(t))
                .child(
                    el().size(11., 11.)
                        .radius(5.5)
                        .border(2., Color::WHITE)
                        .fill(Color::BLACK),
                )
                .child(el().w(0.).grow(1. - t)),
        )
        .on_set_value(move |s: &mut State, n, _| update(s, n))
        .on_step(move |s: &mut State, n, _| update(s, f64::from(value) + f64::from(n)))
        .on_step_limit(move |s: &mut State, maximum, _| update(s, if maximum { 255. } else { 0. }))
        .on_key(move |s: &mut State, e, _| {
            let step = if e.mods.shift { 10. } else { 1. };
            let n = match e.key {
                Key::Left | Key::Down => f64::from(value) - step,
                Key::Right | Key::Up => f64::from(value) + step,
                Key::Home => 0.,
                Key::End => 255.,
                _ => return false,
            };
            update(s, n);
            true
        })
        .on_drag(move |s: &mut State, drag, tx| {
            let Some(d) = s.settings_palette_editor.as_mut() else {
                return;
            };
            if drag.phase == Phase::Down {
                d.drag_origin = Some(d.color[i]);
            }
            if drag.cancelled() {
                if let Some(original) = d.drag_origin.take() {
                    d.set_channel(i, original);
                }
            } else if drag.w > 0. {
                let n =
                    (255. * ((drag.x - 5.5) / (drag.w - 11.).max(1.)).clamp(0., 1.)).round() as u8;
                d.set_channel(i, n);
                if drag.phase == Phase::Up {
                    d.drag_origin = None;
                }
            }
            tx.instant();
        });
    col()
        .w_full()
        .gap(2.)
        .child(
            row()
                .w_full()
                .child(text(name).grow(1.).font(p.label()))
                .child(text(value.to_string()).font(p.label())),
        )
        .child(slider)
}
