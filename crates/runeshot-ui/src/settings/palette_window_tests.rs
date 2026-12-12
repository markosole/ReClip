#[test]
fn palette_settings_picker_adds_edits_renames_and_removes_only_on_save() {
    use runeshot_app::PenSwatch;
    let (sender, intents) = mpsc::channel();
    let mut ui = runtime_at(State::with_intent_sender(sender), false, (960., 900.), 1.25);
    click(&mut ui, "app-settings");
    settle(&mut ui);
    click(&mut ui, "settings-colors");
    settle(&mut ui);
    assert_eq!(ui.state.settings_page, settings::SettingsPage::Colors);
    let initial = ui.state.settings_preferences.editor.pen.palette.clone();
    let blue = initial.first().unwrap().clone();
    let type_into = |ui: &mut Runtime<State>, key: &'static str, value: &str| {
        ui.update(|_, tx| tx.focus(key, true));
        ui.key(KeyEvent::from(Key::Command('a')));
        ui.key(KeyEvent::from(Key::Text(value.into())));
        ui.frame(0.);
    };
    click(&mut ui, "settings-color-edit-0");
    type_into(&mut ui, "settings-color-name", "Discard me");
    ui.key(KeyEvent::from(Key::Escape));
    settle(&mut ui);
    assert_eq!(ui.state.settings_preferences.editor.pen.palette, initial);
    assert!(ui.state.settings_open);
    click(&mut ui, "settings-color-edit-0");
    type_into(&mut ui, "settings-color-name", "Ocean");
    type_into(&mut ui, "settings-color-hex", "#10203");
    click(&mut ui, "settings-color-save");
    assert!(ui.state.settings_palette_editor.is_some());
    assert_eq!(ui.state.settings_preferences.editor.pen.palette, initial);
    type_into(&mut ui, "settings-color-hex", "#102030");
    type_into(&mut ui, "settings-color-name", "rEd");
    click(&mut ui, "settings-color-save");
    assert!(ui.state.settings_palette_editor.is_some());
    assert_eq!(ui.state.settings_preferences.editor.pen.palette, initial);
    type_into(&mut ui, "settings-color-name", "Ocean");
    ui.update(|_, tx| tx.focus("settings-color-g", true));
    ui.key(KeyEvent::from(Key::Right));
    ui.frame(0.);
    let (x, y) = ui.find("settings-color-r").unwrap();
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.);
    let preview = element(&ui, "settings-color-preview").label.unwrap();
    assert!(preview.ends_with("2130"), "{preview}");
    click(&mut ui, "settings-color-save");
    settle(&mut ui);
    let ocean = ui.state.settings_preferences.editor.pen.palette[0].clone();
    assert_eq!(ocean.name, "Ocean");
    assert!((126..=129).contains(&ocean.color[0]));
    assert_eq!(&ocean.color[1..], &[0x21, 0x30]);

    click(&mut ui, "settings-color-add");
    type_into(&mut ui, "settings-color-hex", "#EF3179");
    click(&mut ui, "settings-color-save");
    settle(&mut ui);
    let added = PenSwatch::new("#EF3179", [239, 49, 121]);
    assert_eq!(
        ui.state.settings_preferences.editor.pen.palette.last(),
        Some(&added)
    );
    ui.update(|_, tx| tx.focus("settings-color-remove-0", true));
    settle(&mut ui);
    click(&mut ui, "settings-color-remove-0");
    settle(&mut ui);
    assert!(
        !ui.state
            .settings_preferences
            .editor
            .pen
            .palette
            .contains(&ocean)
    );
    let changes: Vec<_> = intents
        .try_iter()
        .filter_map(|intent| match intent {
            UiIntent::Preference(change) => Some(change),
            _ => None,
        })
        .collect();
    assert_eq!(
        changes,
        vec![
            PreferenceChange::EditPenSwatch {
                before: blue,
                after: ocean.clone()
            },
            PreferenceChange::AddPenSwatch(added),
            PreferenceChange::RemovePenSwatch(ocean)
        ]
    );
}

#[test]
fn palette_settings_stale_edit_and_back_preserve_another_windows_change() {
    use runeshot_app::PenSwatch;
    let state = State::default();
    let mut ui = runtime_at(state, false, (responsive::MIN_CLIENT_WIDTH, 640.0), 1.0);
    click(&mut ui, "app-settings");
    settle(&mut ui);
    click(&mut ui, "settings-colors");
    settle(&mut ui);
    assert_eq!(ui.state.settings_page, settings::SettingsPage::Colors);
    click(&mut ui, "settings-color-edit-0");
    let mut from_broker = ui.state.settings_preferences.clone();
    let before = from_broker.editor.pen.palette[0].clone();
    let latest = PenSwatch::new("Sky", [50, 160, 220]);
    assert!(from_broker.apply(PreferenceChange::EditPenSwatch {
        before,
        after: latest.clone()
    }));
    ui.update(move |s, tx| {
        s.sync_settings_preferences(&from_broker);
        tx.instant()
    });
    settle(&mut ui);
    click(&mut ui, "settings-color-save");
    assert!(ui.state.settings_palette_editor.is_some());
    assert_eq!(
        ui.state.settings_preferences.editor.pen.palette.first(),
        Some(&latest)
    );
    click(&mut ui, "settings-back");
    assert!(!ui.state.settings_open);
    assert!(ui.state.settings_palette_editor.is_none());
}
