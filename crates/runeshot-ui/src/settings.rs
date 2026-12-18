//! English application settings and native-folder intents.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
mod color_palette;
pub(super) use color_palette::PaletteEditor;

use runeshot_app::{
    CAPTURE_PREVIEW_MAX_SECONDS, CAPTURE_PREVIEW_MIN_SECONDS, CaptureFollowUp,
    CaptureMediaPreference, CapturePreviewDisplay, CaptureTargetPreference, DrawingToolBehavior,
    ImageCompression, ImageFormat, RecordingCodec, RecordingEncoder, RecordingFrameRate,
    RecordingPreferences, RecordingQuality,
};
use runeshot_domain::DocumentId;

use super::style_inspector::{SliderEdit, SliderSpec, value_slider};
use super::{
    Color, Cursor, EditorWorkspaceMode, El, Icon, Key, KeyEvent, Palette, PreferenceChange,
    ScrollSpec, State, TextStyle, ThemePreference, Tx, UiIntent, col, el, icon, row, scaled_text,
    text,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsOutput {
    Screenshot,
    Recording,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MicrophoneOption {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingsIntent {
    CheckForUpdates {
        manual: bool,
    },
    UpdateManifestFetched(Option<Vec<u8>>),
    DismissUpdate,
    OpenUpdateDownload {
        document_id: Option<DocumentId>,
    },
    SaveCaptureShortcut {
        document_id: Option<DocumentId>,
        shortcut: String,
    },
    ListDevices {
        document_id: Option<DocumentId>,
    },
    OpenCaptureBorderSettings {
        document_id: Option<DocumentId>,
    },
    ChooseFolder {
        output: SettingsOutput,
        document_id: Option<DocumentId>,
    },
    OpenFolder {
        output: SettingsOutput,
        document_id: Option<DocumentId>,
    },
    FolderChosen {
        output: SettingsOutput,
        document_id: Option<DocumentId>,
        result: Result<Option<PathBuf>, String>,
    },
    FolderOpened {
        document_id: Option<DocumentId>,
        result: Result<(), String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    Current,
    Available { version: String, show_banner: bool },
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SettingsPage {
    Screenshots,
    Recording,
    Defaults,
    Appearance,
    Colors,
    Info,
}

#[derive(Clone, Copy)]
struct SettingsLayout<'a> {
    palette: &'a Palette,
    stacked: bool,
}

impl SettingsLayout<'_> {
    fn section(self, title: &str, glyph: Icon, rows: impl IntoIterator<Item = El>) -> El {
        const CARD_RADIUS: f32 = 12.0;
        const BORDER_WIDTH: f32 = 1.0;

        col()
            .w_full()
            .gap(8.0)
            .role("group")
            .label(title)
            .child(
                row()
                    .gap(9.0)
                    .center_y()
                    .child(icon(glyph, self.palette.accent))
                    .child(
                        text(title)
                            .min_w(0.0)
                            .font(self.palette.heading())
                            .color(self.palette.text)
                            .wrap(),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .padding(BORDER_WIDTH)
                    .radius(CARD_RADIUS)
                    .fill(self.palette.border)
                    .child(
                        col()
                            .w_full()
                            .gap(BORDER_WIDTH)
                            .clip_rounded(CARD_RADIUS - BORDER_WIDTH)
                            .children(rows),
                    ),
            )
    }

    fn setting(self, title: &'static str, description: Option<&str>, controls: El) -> El {
        let mut label = col()
            .min_w(0.0)
            .gap(3.0)
            .child(text(title).font(self.palette.title()).wrap());
        if let Some(description) = description {
            label = label.child(
                text(description)
                    .font(self.palette.label())
                    .color(self.palette.muted)
                    .wrap(),
            );
        }
        let content = if self.stacked {
            col().child(label.w_full()).child(controls)
        } else {
            row().center_y().child(label.grow(1.0)).child(controls)
        };
        content
            .w_full()
            .gap(12.0)
            .padding(12.0)
            .fill(self.palette.bar)
    }

    fn control(self, key: &'static str, label: &'static str) -> El {
        row()
            .key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .min_h(32.0)
            .padding(7.0)
            .px(10.0)
            .center()
            .radius(6.0)
            .border(1.0, self.palette.border)
            .fill(self.palette.surface)
            .hover(self.palette.surface_hover)
            .press(self.palette.accent_soft)
            .focus_ring(2.0, 1.0, self.palette.accent)
    }

    fn labeled_control(self, key: &'static str, label: &'static str) -> El {
        self.control(key, label).child(
            text(label)
                .font(self.palette.label())
                .color(self.palette.control_text)
                .a11y_hidden(),
        )
    }

    fn switch_track(self, enabled: bool) -> El {
        let track = if enabled {
            self.palette.accent
        } else {
            self.palette.surface_hover
        };
        let thumb = if enabled {
            self.palette.text_on_accent()
        } else {
            self.palette.muted
        };
        let knob = el().size(12.0, 12.0).radius(6.0).fill(thumb);
        let spacer = el().grow(1.0);
        let track = row()
            .size(34.0, 20.0)
            .px(4.0)
            .center_y()
            .radius(10.0)
            .fill(track)
            .border(1.0, self.palette.border_strong);
        if enabled {
            track.child(spacer).child(knob)
        } else {
            track.child(knob).child(spacer)
        }
    }

    fn toggle(
        self,
        key: &'static str,
        label: &'static str,
        enabled: bool,
        change: fn(bool) -> PreferenceChange,
    ) -> El {
        self.control(key, label)
            .role("checkbox")
            .checked(enabled)
            .min_w(102.0)
            .gap(8.0)
            .child(self.switch_track(enabled).a11y_hidden())
            .child(
                text(if enabled { "On" } else { "Off" })
                    .font(self.palette.label())
                    .a11y_hidden(),
            )
            .on_press(move |state: &mut State| state.change_app_setting(change(!enabled)))
    }

    fn choices<T: Copy + PartialEq + 'static>(
        self,
        label: &'static str,
        current: T,
        choices: &[(&'static str, &'static str, T)],
        change: fn(T) -> PreferenceChange,
    ) -> El {
        row()
            .role("radiogroup")
            .label(label)
            .gap(4.0)
            .flex_wrap()
            .children(choices.iter().map(|&(key, visible, value)| {
                let item = self
                    .labeled_control(key, visible)
                    .role("radio")
                    .checked(value == current)
                    .focus_selected(value == current);
                let item = if value == current {
                    item.fill(self.palette.accent_soft)
                        .border(1.0, self.palette.accent)
                } else {
                    item
                };
                item.on_press(move |state: &mut State| state.change_app_setting(change(value)))
            }))
    }

    fn folder(self, folder: Option<&Path>, output: SettingsOutput) -> El {
        let (label, key, open_key, reset_key, default_path, reset) = match output {
            SettingsOutput::Screenshot => (
                "Screenshot folder",
                "settings-screenshot-folder",
                "settings-screenshot-folder-open",
                "settings-screenshot-folder-reset",
                "Pictures\\ReClip (default)",
                PreferenceChange::SetScreenshotFolder(None),
            ),
            SettingsOutput::Recording => (
                "Recording folder",
                "settings-recording-folder",
                "settings-recording-folder-open",
                "settings-recording-folder-reset",
                "Videos\\ReClip (default)",
                PreferenceChange::SetRecordingFolder(None),
            ),
        };
        let path = folder.map_or_else(
            || default_path.to_owned(),
            |path| path.display().to_string(),
        );
        let mut buttons = row()
            .gap(4.0)
            .flex_wrap()
            .child(
                self.labeled_control(key, "Choose folder")
                    .label(format!("Choose {label}"))
                    .on_press(move |state: &mut State| state.request_settings_folder(output)),
            )
            .child(
                self.labeled_control(open_key, "Open folder")
                    .label(format!("Open {label}"))
                    .on_press(move |state: &mut State| state.open_settings_folder(output)),
            );
        if folder.is_some() {
            buttons = buttons.child(self.labeled_control(reset_key, "Use default").on_press_tx(
                move |state: &mut State, tx| {
                    state.change_app_setting(reset.clone());
                    tx.focus(key, true);
                },
            ));
        }
        self.setting(label, Some(&path), buttons)
    }

    fn microphone_device(self, state: &State) -> El {
        let selected = state
            .settings_preferences
            .recording
            .microphone_device
            .as_deref();
        let devices = match state.settings_microphones.as_ref() {
            Some(Ok(devices)) => devices.as_slice(),
            _ => &[],
        };
        let current = match selected {
            None => "System default",
            Some(id) => devices
                .iter()
                .find(|option| option.id == id)
                .map_or("Selected microphone unavailable", |option| {
                    option.name.as_str()
                }),
        };
        let row = self.setting(
            "Microphone device",
            Some(current),
            self.labeled_control(
                "settings-microphone-devices",
                if state.settings_microphone_picker_open {
                    "Done"
                } else {
                    "Change"
                },
            )
            .label("Choose microphone device")
            .on_press(|state: &mut State| {
                state.settings_microphone_picker_open = !state.settings_microphone_picker_open;
            }),
        );
        if !state.settings_microphone_picker_open {
            return row;
        }
        let mut options = col()
            .gap(4.0)
            .role("radiogroup")
            .label("Microphone devices")
            .child(self.microphone_choice(None, "System default", selected.is_none()));
        for option in devices {
            options = options.child(self.microphone_choice(
                Some(&option.id),
                &option.name,
                selected == Some(&option.id),
            ));
        }
        let status = match state.settings_microphones.as_ref() {
            None => Some("Looking for microphones…"),
            Some(Ok(devices)) if devices.is_empty() => Some("No microphones found."),
            Some(Err(error)) => Some(error.as_str()),
            Some(Ok(_)) => None,
        };
        let mut body = col()
            .gap(8.0)
            .padding(12.0)
            .fill(self.palette.bar)
            .child(options);
        if let Some(status) = status {
            body = body.child(
                text(status)
                    .font(self.palette.label())
                    .color(self.palette.muted)
                    .wrap(),
            );
        }
        col().gap(1.0).child(row).child(
            body.child(
                self.labeled_control("settings-microphone-refresh", "Refresh devices")
                    .on_press(State::request_settings_devices),
            ),
        )
    }

    fn microphone_choice(self, id: Option<&str>, name: &str, checked: bool) -> El {
        let key = id.map_or_else(
            || "settings-microphone-default".to_owned(),
            |id| format!("settings-microphone-device-{id}"),
        );
        let id = id.map(str::to_owned);
        let control = self
            .control("settings-microphone-option", "Microphone")
            .key(key)
            .label(name)
            .role("radio")
            .checked(checked)
            .focus_selected(checked)
            .child(
                text(name)
                    .font(self.palette.label())
                    .color(self.palette.control_text)
                    .wrap()
                    .a11y_hidden(),
            );
        let control = if checked {
            control
                .fill(self.palette.accent_soft)
                .border(1.0, self.palette.accent)
        } else {
            control
        };
        control.on_press(move |state: &mut State| {
            state.change_app_setting(PreferenceChange::SetRecordingMicrophoneDevice(id.clone()));
        })
    }
}

pub(super) fn action_button(palette: &Palette, key: &'static str, label: &'static str) -> El {
    SettingsLayout {
        palette,
        stacked: false,
    }
    .labeled_control(key, label)
}

pub(super) fn entry_button(palette: &Palette) -> El {
    SettingsLayout {
        palette,
        stacked: false,
    }
    .control("app-settings", "Settings")
    .min_h(28.0)
    .padding(3.0)
    .px(8.0)
    .gap(6.0)
    .child(icon(Icon::Preferences, palette.accent).size(16.0, 16.0))
    .child(text("Settings").font(palette.label()).a11y_hidden())
    .on_press(State::show_app_settings)
}

pub(super) fn screen(state: &State, palette: &Palette, client_width: f32) -> El {
    let compact = client_width < 600.0;
    let base_width = if compact { 122.0 } else { 174.0 };
    let sidebar_width = (base_width + 72.0 * (palette.text_scale - 1.0))
        .min(client_width * if compact { 0.44 } else { 0.36 });
    let layout = SettingsLayout {
        palette,
        stacked: client_width - sidebar_width < 600.0 || palette.text_scale >= 1.5,
    };
    let body = match state.settings_page {
        SettingsPage::Screenshots => screenshots(layout, state),
        SettingsPage::Recording => recording(layout, state),
        SettingsPage::Defaults => defaults(layout, state),
        SettingsPage::Appearance => appearance(layout, state),
        SettingsPage::Colors => color_palette::screen(layout, state),
        SettingsPage::Info => info(layout, state),
    };
    let content = col()
        .w_full()
        .px(if compact { 10.0 } else { 24.0 })
        .py(if compact { 12.0 } else { 20.0 })
        .center_y()
        .child(body.w_full().max_w(860.0));
    let mut header = row()
        .key("settings-header")
        .w_full()
        .min_h(59.0)
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .window_drag()
        .fill(palette.bar)
        .border_sides([0.0, 0.0, 1.0, 0.0], palette.border)
        .child(
            layout
                .control("settings-back", "Back")
                .size(34.0, 34.0)
                .padding(0.0)
                .fill(Color::TRANSPARENT)
                .help("Back")
                .child(icon(Icon::ChevronLeft, palette.text))
                .autofocus()
                .on_press_tx(State::close_app_settings),
        )
        .child(
            text("Settings")
                .role("heading")
                .font(scaled_text(TextStyle::new(23.0, 650.0), palette.text_scale)),
        );
    if let Some(status) = state.settings_status.as_deref() {
        header = header.child(
            text(status)
                .role("status")
                .grow(1.0)
                .wrap()
                .font(palette.label())
                .color(palette.muted),
        );
    }
    col()
        .key("app")
        .instant_changes()
        .role("application")
        .label("ReClip settings")
        .w_full()
        .h_full()
        .fill(palette.bg)
        .child(header)
        .children(update_banner(state, palette))
        .child(
            row()
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .child(sidebar(layout, state.settings_page, sidebar_width, compact))
                .child(
                    col()
                        .key("settings-scroll")
                        .role("main")
                        .label("Application settings")
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(content),
                ),
        )
}

fn sidebar(layout: SettingsLayout<'_>, current: SettingsPage, width: f32, compact: bool) -> El {
    use SettingsPage::{Appearance, Colors, Defaults, Info, Recording, Screenshots};

    let palette = layout.palette;
    let glyph_size = if compact { 15.0 } else { 18.0 };
    let pages = [
        (Screenshots, "settings-images", "Images", Icon::Photo),
        (Recording, "settings-video", "Video", Icon::Video),
        (Defaults, "settings-capture", "Capture", Icon::Region),
        (
            Appearance,
            "settings-appearance",
            "Appearance",
            Icon::Preferences,
        ),
        (Colors, "settings-colors", "Colors", Icon::PaletteManage),
        (Info, "settings-info", "Info", Icon::Info),
    ];
    col()
        .key("settings-sidebar")
        .w(width)
        .min_h(0.0)
        .fill(palette.bar)
        .border_sides([0.0, 1.0, 0.0, 0.0], palette.border)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .role("tablist")
                .focus_group()
                .label("Settings categories")
                .w_full()
                .px(if compact { 5.0 } else { 10.0 })
                .py(if compact { 8.0 } else { 12.0 })
                .gap(4.0)
                .children(pages.map(|(page, key, name, glyph)| {
                    let selected = current == page;
                    let (fill, border, ink) = if selected {
                        (palette.accent_soft, palette.accent, palette.accent)
                    } else {
                        (Color::TRANSPARENT, Color::TRANSPARENT, palette.muted)
                    };
                    layout
                        .control(key, name)
                        .role("tab")
                        .checked(selected)
                        .focus_selected(selected)
                        .w_full()
                        .min_h(if compact { 32.0 } else { 38.0 })
                        .padding(5.0)
                        .px(if compact { 6.0 } else { 10.0 })
                        .gap(if compact { 6.0 } else { 10.0 })
                        .justify_start()
                        .fill(fill)
                        .border(1.0, border)
                        .child(icon(glyph, ink).size(glyph_size, glyph_size))
                        .child(
                            text(name)
                                .min_w(0.0)
                                .wrap()
                                .font(scaled_text(
                                    TextStyle::new(
                                        if compact { 12.0 } else { 13.0 },
                                        if selected { 650.0 } else { 500.0 },
                                    ),
                                    palette.text_scale,
                                ))
                                .color(palette.control_text)
                                .a11y_hidden(),
                        )
                        .on_press_tx(move |state: &mut State, tx| {
                            if state.settings_page != page {
                                state.settings_palette_editor = None;
                                state.settings_smoothing_preview = None;
                                state.settings_preview_duration = None;
                                state.clear_shortcut_recording();
                                state.settings_page = page;
                                tx.scroll_to_instant("settings-scroll", 0.0, 0.0);
                            }
                        })
                })),
        )
}

fn info(ui: SettingsLayout, state: &State) -> El {
    const LOGO_SIZE: u32 = 128;
    static LOGO: LazyLock<rune::Pixels> = LazyLock::new(|| {
        let rgba = rune::image::svg_rgba_cover(include_bytes!("../assets/reflect.svg"), LOGO_SIZE)
            .expect("embedded Reflect logo must be a valid SVG");
        let pixels = rune::Pixels::new();
        pixels.set(LOGO_SIZE, LOGO_SIZE, rgba);
        pixels
    });

    let palette = ui.palette;
    let version = text(format!("ReClip {}", state.installed_version))
        .key("settings-info-version")
        .font(palette.title())
        .wrap();
    let mut content = col().key("settings-info-content").gap(12.0).child(
        text("Help & updates")
            .role("heading")
            .font(scaled_text(TextStyle::new(18.0, 650.0), palette.text_scale))
            .wrap(),
    );
    if let Some(status) = &state.update_status {
        content = content.child(update_settings(ui, state, status, version));
    } else {
        content = content.child(version);
    }

    let author = row()
        .center_y()
        .gap(12.0)
        .child(el().size(40.0, 40.0).pixels(&LOGO).a11y_hidden())
        .child(
            col()
                .min_w(0.0)
                .gap(2.0)
                .child(text("Built by").font(palette.label()).color(palette.muted))
                .child(text("Reflect DEV").font(palette.title()).wrap()),
        );
    content
        .child(text("Resources").role("heading").font(palette.title()))
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    ui.labeled_control("settings-info-guides", "User guides")
                        .href("https://reclip.reflect.ba/guides"),
                )
                .child(
                    ui.labeled_control("settings-info-github", "GitHub")
                        .href("https://github.com/markosole/ReClip"),
                ),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(12.0)
                .flex_wrap()
                .padding(12.0)
                .radius(9.0)
                .fill(palette.surface)
                .border(1.0, palette.border)
                .child(author.grow(1.0))
                .child(
                    ui.labeled_control("settings-info-author", "reflect.ba")
                        .href("https://reflect.ba/"),
                ),
        )
}

fn update_settings(ui: SettingsLayout, state: &State, status: &UpdateStatus, version: El) -> El {
    const STARTUP: &str = "Check for updates at startup";
    const DESCRIPTION: &str = "Checks read version information from reclip.reflect.ba. \
        Downloads open in your browser. You choose when to install.";
    let palette = ui.palette;
    let checking = *status == UpdateStatus::Checking;
    let mut controls = row().gap(8.0).flex_wrap().child(
        ui.control("settings-check-updates", "Check now")
            .fill(palette.accent)
            .hover(palette.accent_hover)
            .press(palette.accent)
            .disabled(checking)
            .focusable(!checking)
            .child(
                text("Check now")
                    .font(palette.label())
                    .color(palette.text_on_accent())
                    .a11y_hidden(),
            )
            .on_press(|state: &mut State| {
                if state.update_status == Some(UpdateStatus::Checking) {
                    return;
                }
                state.set_update_status(UpdateStatus::Checking);
                state.send_intent(UiIntent::Settings(SettingsIntent::CheckForUpdates {
                    manual: true,
                }));
            }),
    );
    let message = match status {
        UpdateStatus::Idle => "Check for a newer version of ReClip.".to_owned(),
        UpdateStatus::Checking => "Checking for updates…".to_owned(),
        UpdateStatus::Current => "You are up to date.".to_owned(),
        UpdateStatus::Available {
            version,
            show_banner,
        } => {
            controls = controls.child(update_download(palette, "settings-download-update"));
            if *show_banner {
                controls = controls.child(dismiss_update(palette));
            }
            format!("ReClip {version} is available.")
        }
        UpdateStatus::Unavailable => "Unable to check for updates. Try again later.".to_owned(),
    };
    let enabled = state.settings_preferences.check_updates_on_startup;
    col()
        .w_full()
        .gap(12.0)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .padding(16.0)
                .radius(9.0)
                .fill(palette.surface)
                .border(1.0, palette.border)
                .child(version)
                .child(
                    text(message)
                        .role("status")
                        .font(palette.label())
                        .color(palette.muted)
                        .wrap(),
                )
                .child(controls),
        )
        .child(
            ui.control("settings-update-startup", STARTUP)
                .role("checkbox")
                .checked(enabled)
                .w_full()
                .min_h(52.0)
                .padding(12.0)
                .px(16.0)
                .gap(12.0)
                .radius(9.0)
                .child(
                    text(STARTUP)
                        .font(palette.body())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap()
                        .a11y_hidden(),
                )
                .child(ui.switch_track(enabled).a11y_hidden())
                .on_press(move |state: &mut State| {
                    state.change_app_setting(PreferenceChange::SetCheckUpdatesOnStartup(!enabled));
                }),
        )
        .child(
            text(DESCRIPTION)
                .font(palette.label())
                .color(palette.muted)
                .wrap(),
        )
}

pub(super) fn update_banner(state: &State, palette: &Palette) -> Option<El> {
    // Info already shows the download inline. A banner would shift the page during a check.
    if state.settings_open && state.settings_page == SettingsPage::Info {
        return None;
    }
    let Some(UpdateStatus::Available {
        version,
        show_banner: true,
    }) = &state.update_status
    else {
        return None;
    };
    Some(
        row()
            .key("update-banner")
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(6.0)
            .center_y()
            .fill(palette.accent_soft)
            .child(
                text(format!("ReClip {version} is available"))
                    .role("status")
                    .font(palette.label())
                    .color(palette.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .child(update_download(palette, "update-banner-download"))
            .child(dismiss_update(palette)),
    )
}

fn dismiss_update(palette: &Palette) -> El {
    action_button(palette, "update-banner-dismiss", "Dismiss").on_press(|state: &mut State| {
        if let Some(UpdateStatus::Available { show_banner, .. }) = &mut state.update_status {
            *show_banner = false;
        }
        state.send_intent(UiIntent::Settings(SettingsIntent::DismissUpdate));
    })
}

fn update_download(palette: &Palette, key: &'static str) -> El {
    action_button(palette, key, "Download").on_press(|state: &mut State| {
        state.send_intent(UiIntent::Settings(SettingsIntent::OpenUpdateDownload {
            document_id: state.document_id,
        }));
    })
}

pub(super) fn key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        if state.settings_shortcut_recording || state.settings_shortcut_draft.is_some() {
            state.clear_shortcut_recording();
            tx.focus("settings-capture-shortcut", true);
            return true;
        }
        if state.settings_palette_editor.is_some() {
            state.cancel_palette_edit(tx);
            return true;
        }
        state.close_app_settings(tx);
        true
    } else {
        false
    }
}

impl State {
    pub(super) fn clear_shortcut_recording(&mut self) {
        self.settings_shortcut_recording = false;
        self.settings_shortcut_draft = None;
    }

    fn record_capture_shortcut(&mut self, event: &rune::PhysicalInput, tx: &mut Tx) -> bool {
        use rune::PhysicalKeyCode as Code;
        if !self.settings_shortcut_recording {
            return false;
        }
        let rune::PhysicalInput::Key {
            key,
            mods,
            pressed,
            repeat,
        } = *event
        else {
            return false;
        };
        if !pressed
            || repeat
            || matches!(
                key,
                Code::ShiftLeft
                    | Code::ShiftRight
                    | Code::ControlLeft
                    | Code::ControlRight
                    | Code::AltLeft
                    | Code::AltRight
                    | Code::SuperLeft
                    | Code::SuperRight
                    | Code::Fn
                    | Code::FnLock
            )
        {
            return true;
        }
        let modified = mods.ctrl || mods.alt || mods.cmd || mods.logo;
        if !modified && key == Code::Tab {
            return false;
        }
        if !modified && key == Code::Escape {
            self.clear_shortcut_recording();
            self.settings_status = None;
            return true;
        }
        match rune::Shortcut::from_physical_key(key, mods) {
            Ok(shortcut) if shortcut.require_modifier().is_ok() => {
                self.settings_shortcut_draft = Some(shortcut);
                self.settings_shortcut_recording = false;
                self.settings_status = None;
                tx.focus("settings-capture-shortcut-save", true);
            }
            Ok(_) => self.settings_status = Some("Use Ctrl, Alt, or the Windows key with another key, or press a function key or Print Screen.".to_owned()),
            Err(_) => self.settings_status = Some("Choose a different key for the capture shortcut.".to_owned()),
        }
        true
    }

    fn save_capture_shortcut(&mut self, tx: &mut Tx) {
        let Some(shortcut) = self.settings_shortcut_draft.take() else {
            return;
        };
        let shortcut = shortcut.to_string();
        self.settings_status = None;
        tx.focus("settings-capture-shortcut", true);
        if self.intent_sender.is_some() {
            self.send_intent(UiIntent::Settings(SettingsIntent::SaveCaptureShortcut {
                document_id: self.document_id,
                shortcut,
            }));
        } else {
            self.change_app_setting(PreferenceChange::SetCaptureShortcut(shortcut));
        }
    }
}

fn capture_shortcut(ui: SettingsLayout, state: &State, saved: &str) -> El {
    let saved = saved.parse::<rune::Shortcut>().ok();
    let label = if state.settings_shortcut_recording {
        "Press a shortcut…".to_owned()
    } else {
        state
            .settings_shortcut_draft
            .as_ref()
            .or(saved.as_ref())
            .map_or_else(
                || "Record shortcut".to_owned(),
                |shortcut| shortcut.keycaps().join("+"),
            )
    };
    col()
        .gap(6.0)
        .child(
            ui.control("settings-capture-shortcut", "Record capture shortcut")
                .child(
                    text(label)
                        .font(ui.palette.title())
                        .color(ui.palette.control_text),
                )
                .on_press_tx(|state: &mut State, tx| {
                    state.settings_shortcut_draft = None;
                    state.settings_shortcut_recording = true;
                    state.settings_status = None;
                    tx.focus("settings-capture-shortcut", true);
                })
                .on_physical_input(State::record_capture_shortcut),
        )
        .children(
            (state.settings_shortcut_recording || state.settings_shortcut_draft.is_some()).then(
                || {
                    row()
                        .gap(6.0)
                        .child(
                            action_button(ui.palette, "settings-capture-shortcut-save", "Save")
                                .disabled(state.settings_shortcut_draft.is_none())
                                .on_press_tx(State::save_capture_shortcut),
                        )
                        .child(
                            action_button(ui.palette, "settings-capture-shortcut-cancel", "Cancel")
                                .on_press_tx(|state: &mut State, tx| {
                                    state.clear_shortcut_recording();
                                    state.settings_status = None;
                                    tx.focus("settings-capture-shortcut", true);
                                }),
                        )
                },
            ),
        )
}

fn screenshots(ui: SettingsLayout, state: &State) -> El {
    let preferences = &state.settings_preferences.screenshot;
    let jpeg = preferences.format == ImageFormat::Jpeg;
    ui.section(
        "Screenshots",
        Icon::Capture,
        [
            ui.setting(
                "Autosave screenshots and edits",
                Some("Create one file per capture and update it when you edit."),
                ui.toggle(
                    "settings-screenshot-autosave",
                    "Autosave screenshots and edits",
                    preferences.auto_save,
                    PreferenceChange::SetScreenshotAutoSave,
                ),
            ),
            ui.folder(preferences.folder.as_deref(), SettingsOutput::Screenshot),
            ui.setting(
                "Image format",
                Some("Applies to autosave and Save in the editor."),
                ui.choices(
                    "Image format",
                    preferences.format,
                    &[
                        ("settings-format-png", "PNG", ImageFormat::Png),
                        ("settings-format-jpeg", "JPEG", ImageFormat::Jpeg),
                    ],
                    PreferenceChange::SetImageFormat,
                ),
            ),
            ui.setting(
                if jpeg {
                    "JPEG quality"
                } else {
                    "PNG compression"
                },
                Some(if jpeg {
                    "Transparent areas are saved on white."
                } else {
                    "All PNG levels keep the original pixels."
                }),
                ui.choices(
                    "Image compression",
                    preferences.compression,
                    &[
                        (
                            "settings-image-fast",
                            if jpeg { "95%" } else { "Fast" },
                            ImageCompression::Fast,
                        ),
                        (
                            "settings-image-balanced",
                            if jpeg { "85%" } else { "Balanced" },
                            ImageCompression::Balanced,
                        ),
                        (
                            "settings-image-compact",
                            if jpeg { "65%" } else { "Compact" },
                            ImageCompression::Compact,
                        ),
                    ],
                    PreferenceChange::SetImageCompression,
                ),
            ),
        ],
    )
}

fn recording(ui: SettingsLayout, state: &State) -> El {
    let preferences = &state.settings_preferences.recording;
    let general = [
        ui.setting(
            "Autosave original recordings",
            Some("Save the original MP4 to the recording folder when you stop."),
            ui.toggle(
                "settings-recording-autosave",
                "Autosave original recordings",
                preferences.auto_save,
                PreferenceChange::SetRecordingAutoSave,
            ),
        ),
        ui.folder(preferences.folder.as_deref(), SettingsOutput::Recording),
        ui.setting(
            "Microphone by default",
            None,
            ui.toggle(
                "settings-microphone",
                "Microphone by default",
                preferences.microphone,
                PreferenceChange::SetRecordingMicrophone,
            ),
        ),
        ui.microphone_device(state),
        ui.setting(
            "System sound by default",
            None,
            ui.toggle(
                "settings-system-sound",
                "System sound by default",
                preferences.system_sound,
                PreferenceChange::SetRecordingSystemSound,
            ),
        ),
        ui.setting(
            "Windows capture border",
            Some("Windows manages border permission for the installed app."),
            ui.labeled_control("settings-windows-capture-border", "Windows settings")
                .on_press(|state: &mut State| {
                    state.send_intent(super::UiIntent::Settings(
                        SettingsIntent::OpenCaptureBorderSettings {
                            document_id: state.document_id,
                        },
                    ));
                }),
        ),
    ];
    ui.section(
        "Screen recordings",
        Icon::Video,
        general.into_iter().chain(encoding(ui, preferences)),
    )
}

fn encoding(ui: SettingsLayout, preferences: &RecordingPreferences) -> [El; 4] {
    [
        ui.setting(
            "Recording quality",
            Some("Higher quality uses more disk space."),
            ui.choices(
                "Recording quality",
                preferences.quality,
                &[
                    (
                        "settings-video-compact",
                        "Compact",
                        RecordingQuality::Compact,
                    ),
                    (
                        "settings-video-balanced",
                        "Balanced",
                        RecordingQuality::Balanced,
                    ),
                    ("settings-video-high", "High", RecordingQuality::High),
                ],
                PreferenceChange::SetRecordingQuality,
            ),
        ),
        ui.setting(
            "Video codec",
            Some("HEVC availability depends on Windows and the encoder."),
            ui.choices(
                "Video codec",
                preferences.codec,
                &[
                    ("settings-codec-h264", "H.264", RecordingCodec::H264),
                    ("settings-codec-hevc", "HEVC", RecordingCodec::Hevc),
                ],
                PreferenceChange::SetRecordingCodec,
            ),
        ),
        ui.setting(
            "Encoder",
            Some("Hardware uses the GPU. Software uses the CPU to encode video."),
            ui.choices(
                "Encoder",
                preferences.encoder,
                &[
                    (
                        "settings-encoder-hardware",
                        "Hardware (GPU)",
                        RecordingEncoder::Hardware,
                    ),
                    (
                        "settings-encoder-software",
                        "Software (CPU)",
                        RecordingEncoder::Software,
                    ),
                ],
                PreferenceChange::SetRecordingEncoder,
            ),
        ),
        ui.setting(
            "Frame rate",
            None,
            ui.choices(
                "Frame rate",
                preferences.fps,
                &[
                    ("settings-fps-30", "30 fps", RecordingFrameRate::Fps30),
                    ("settings-fps-60", "60 fps", RecordingFrameRate::Fps60),
                ],
                PreferenceChange::SetRecordingFrameRate,
            ),
        ),
    ]
}

fn defaults(ui: SettingsLayout, state: &State) -> El {
    let preferences = &state.settings_preferences.capture;
    let target = match preferences.default_target {
        CaptureTargetPreference::FullDesktop => CaptureTargetPreference::Display,
        current => current,
    };
    let mut capture = vec![
        ui.setting(
            "Default capture type",
            None,
            ui.choices(
                "Default capture type",
                preferences.default_media,
                &[
                    (
                        "settings-default-image",
                        "Screenshot",
                        CaptureMediaPreference::Image,
                    ),
                    (
                        "settings-default-video",
                        "Recording",
                        CaptureMediaPreference::Video,
                    ),
                ],
                PreferenceChange::SetDefaultMedia,
            ),
        ),
        ui.setting(
            "Default capture area",
            None,
            ui.choices(
                "Default capture area",
                target,
                &[
                    (
                        "settings-default-region",
                        "Region",
                        CaptureTargetPreference::Region,
                    ),
                    (
                        "settings-default-window",
                        "Window",
                        CaptureTargetPreference::Window,
                    ),
                    (
                        "settings-default-display",
                        "Display",
                        CaptureTargetPreference::Display,
                    ),
                ],
                PreferenceChange::SetDefaultTarget,
            ),
        ),
        ui.setting(
            "New capture shortcut",
            Some("Select the shortcut, press a new key combination, then Save."),
            capture_shortcut(ui, state, &preferences.shortcut),
        ),
    ];
    if preferences.screenshot_follow_up == CaptureFollowUp::Preview
        || preferences.recording_follow_up == CaptureFollowUp::Preview
    {
        capture.push(ui.setting(
            "Preview duration",
            Some("Applies to screenshot and recording previews."),
            preview_duration_control(ui.palette, state),
        ));
    }
    if state.settings_multiple_displays {
        capture.push(ui.setting(
            "Preview display",
            Some("Applies to screenshot and recording previews."),
            ui.choices(
                "Preview display",
                preferences.preview_display,
                &[
                    (
                        "settings-preview-capture-display",
                        "Capture display",
                        CapturePreviewDisplay::CaptureDisplay,
                    ),
                    (
                        "settings-preview-primary-display",
                        "Primary display",
                        CapturePreviewDisplay::Primary,
                    ),
                ],
                PreferenceChange::SetCapturePreviewDisplay,
            ),
        ));
    }

    let screenshots = ui.section(
        "Screenshot feedback",
        Icon::Capture,
        [
            ui.setting(
                "After a screenshot",
                None,
                ui.choices(
                    "After a screenshot",
                    preferences.screenshot_follow_up,
                    &[
                        (
                            "settings-screenshot-preview",
                            "Show preview",
                            CaptureFollowUp::Preview,
                        ),
                        (
                            "settings-screenshot-editor",
                            "Open editor",
                            CaptureFollowUp::Editor,
                        ),
                        (
                            "settings-screenshot-none",
                            "No feedback",
                            CaptureFollowUp::None,
                        ),
                    ],
                    PreferenceChange::SetScreenshotFollowUp,
                ),
            ),
            ui.setting(
                "Copy screenshots to clipboard",
                None,
                ui.toggle(
                    "settings-screenshot-copy",
                    "Copy screenshots to clipboard",
                    preferences.copy_screenshot,
                    PreferenceChange::SetCopyScreenshot,
                ),
            ),
            ui.setting(
                "Screenshot notification sound",
                None,
                ui.toggle(
                    "settings-screenshot-sound",
                    "Screenshot notification sound",
                    preferences.screenshot_sound,
                    PreferenceChange::SetScreenshotSound,
                ),
            ),
        ],
    );
    let recordings = ui.section(
        "Recording feedback",
        Icon::Video,
        [
            ui.setting(
                "After a recording",
                None,
                ui.choices(
                    "After a recording",
                    preferences.recording_follow_up,
                    &[
                        (
                            "settings-recording-preview",
                            "Show preview",
                            CaptureFollowUp::Preview,
                        ),
                        (
                            "settings-recording-editor",
                            "Open editor",
                            CaptureFollowUp::Editor,
                        ),
                        (
                            "settings-recording-none",
                            "No feedback",
                            CaptureFollowUp::None,
                        ),
                    ],
                    PreferenceChange::SetRecordingFollowUp,
                ),
            ),
            ui.setting(
                "Copy recordings to clipboard",
                Some("Paste the completed video as an MP4 file."),
                ui.toggle(
                    "settings-recording-copy",
                    "Copy recordings to clipboard",
                    preferences.copy_recording,
                    PreferenceChange::SetCopyRecording,
                ),
            ),
            ui.setting(
                "Recording notification sound",
                None,
                ui.toggle(
                    "settings-recording-sound",
                    "Recording notification sound",
                    preferences.recording_sound,
                    PreferenceChange::SetRecordingSound,
                ),
            ),
        ],
    );
    col()
        .gap(16.0)
        .child(ui.section("Capture", Icon::Region, capture))
        .child(screenshots)
        .child(recordings)
}

fn preview_duration_control(palette: &Palette, state: &State) -> El {
    let value = state
        .settings_preview_duration
        .unwrap_or(state.settings_preferences.capture.preview_seconds);
    col()
        .w_full()
        .max_w(220.0)
        .gap(3.0)
        .child(
            row().w_full().justify_end().child(
                text(format!("{value} s"))
                    .font(palette.label())
                    .a11y_hidden(),
            ),
        )
        .child(value_slider(
            palette,
            SliderSpec {
                key: "settings-preview-duration",
                label: "Preview duration in seconds",
                min: CAPTURE_PREVIEW_MIN_SECONDS,
                max: CAPTURE_PREVIEW_MAX_SECONDS,
            },
            f32::from(value),
            |state, edit| match edit {
                SliderEdit::Begin(value) | SliderEdit::Preview(value) => {
                    state.settings_preview_duration = Some(value);
                }
                SliderEdit::Cancel => state.settings_preview_duration = None,
                SliderEdit::Finish(value) | SliderEdit::Commit(value) => {
                    state.settings_preview_duration = None;
                    state.change_app_setting(PreferenceChange::SetCapturePreviewSeconds(value));
                }
            },
        ))
}

fn appearance(ui: SettingsLayout, state: &State) -> El {
    let preferences = &state.settings_preferences;
    ui.section(
        "Appearance and editor",
        Icon::Preferences,
        [
            ui.setting(
                "App theme",
                None,
                ui.choices(
                    "App theme",
                    preferences.appearance.theme,
                    &[
                        ("settings-theme-system", "System", ThemePreference::System),
                        ("settings-theme-light", "Light", ThemePreference::Light),
                        ("settings-theme-dark", "Dark", ThemePreference::Dark),
                    ],
                    PreferenceChange::SetTheme,
                ),
            ),
            ui.setting(
                "Editor workspace",
                None,
                ui.choices(
                    "Editor workspace",
                    preferences.editor.workspace_mode,
                    &[
                        (
                            "settings-workspace-standard",
                            "Standard",
                            EditorWorkspaceMode::Standard,
                        ),
                        (
                            "settings-workspace-expert",
                            "Expert",
                            EditorWorkspaceMode::Expert,
                        ),
                    ],
                    PreferenceChange::SetWorkspaceMode,
                ),
            ),
            ui.setting(
                "Drawing tool behavior",
                Some(match preferences.editor.drawing_tool_behavior {
                    DrawingToolBehavior::Smart => {
                        "Select the new annotation. Draw again by starting on empty canvas."
                    }
                    DrawingToolBehavior::KeepDrawing => {
                        "Keep the tool active so you can draw again, including over annotations."
                    }
                    DrawingToolBehavior::SwitchToSelect => {
                        "Switch to Select after each new annotation."
                    }
                }),
                ui.choices(
                    "Drawing tool behavior",
                    preferences.editor.drawing_tool_behavior,
                    &[
                        (
                            "settings-drawing-smart",
                            "Smart",
                            DrawingToolBehavior::Smart,
                        ),
                        (
                            "settings-drawing-keep",
                            "Keep drawing",
                            DrawingToolBehavior::KeepDrawing,
                        ),
                        (
                            "settings-drawing-select",
                            "Switch to Select",
                            DrawingToolBehavior::SwitchToSelect,
                        ),
                    ],
                    PreferenceChange::SetDrawingToolBehavior,
                ),
            ),
            ui.setting(
                "Snap to grid",
                Some("Snap annotations to the 8 px grid while drawing or dragging."),
                ui.toggle(
                    "settings-snap-to-grid",
                    "Snap to grid",
                    preferences.editor.snap.grid,
                    PreferenceChange::SetSnapToGrid,
                ),
            ),
            ui.setting(
                "Every shape free-transform",
                Some("Show resize and rotation handles on lines and arrows."),
                ui.toggle(
                    "settings-every-shape-free-transform",
                    "Every shape free-transform",
                    preferences.editor.every_shape_free_transform,
                    PreferenceChange::SetEveryShapeFreeTransform,
                ),
            ),
            ui.setting(
                "Open with canvas focus",
                Some("Hide editor tools until you leave canvas focus."),
                ui.toggle(
                    "settings-canvas-focus",
                    "Open with canvas focus",
                    preferences.editor.canvas_focus_on_open,
                    PreferenceChange::SetCanvasFocusOnOpen,
                ),
            ),
            ui.setting("Pen smoothing", None, smoothing_control(ui.palette, state)),
        ],
    )
}

fn smoothing_control(p: &Palette, state: &State) -> El {
    let value = state
        .settings_smoothing_preview
        .unwrap_or(state.settings_preferences.editor.pen.smoothing);
    let slider = value_slider(
        p,
        SliderSpec {
            key: "settings-pen-smoothing",
            label: "Pen smoothing",
            min: 0,
            max: 100,
        },
        f32::from(value),
        |s, edit| match edit {
            SliderEdit::Begin(value) | SliderEdit::Preview(value) => {
                s.settings_smoothing_preview = Some(value);
            }
            SliderEdit::Cancel => s.settings_smoothing_preview = None,
            SliderEdit::Finish(value) | SliderEdit::Commit(value) => {
                s.settings_smoothing_preview = None;
                s.change_app_setting(PreferenceChange::SetPenSmoothing(value));
            }
        },
    );
    col()
        .w_full()
        .max_w(220.0)
        .gap(3.0)
        .child(
            row()
                .w_full()
                .justify_end()
                .child(text(format!("{value}%")).font(p.label()).a11y_hidden()),
        )
        .child(slider)
}
