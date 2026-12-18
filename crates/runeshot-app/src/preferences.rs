//! Platform-neutral, versioned user preference contract.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

mod pen;
pub use pen::{MAX_PEN_SWATCH_NAME_CHARS, MAX_PEN_SWATCHES, PenPreferences, PenSwatch};

pub const USER_PREFERENCES_SCHEMA_VERSION: u32 = 11;
pub const DEFAULT_CAPTURE_SHORTCUT: &str = "ctrl+alt+s";
pub const CAPTURE_PREVIEW_MIN_SECONDS: u8 = 1;
pub const CAPTURE_PREVIEW_MAX_SECONDS: u8 = 30;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorWorkspaceMode {
    #[default]
    Standard,
    Expert,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawingToolBehavior {
    #[default]
    Smart,
    KeepDrawing,
    SwitchToSelect,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMediaPreference {
    #[default]
    Image,
    Video,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTargetPreference {
    #[default]
    Region,
    Window,
    Display,
    FullDesktop,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureFollowUp {
    #[default]
    Preview,
    Editor,
    None,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapturePreviewDisplay {
    #[default]
    CaptureDisplay,
    Primary,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppearancePreferences {
    pub theme: ThemePreference,
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct SnapPreferences {
    pub pixels: bool,
    pub grid: bool,
    pub guides: bool,
    pub bounds: bool,
    pub centers: bool,
    pub endpoints: bool,
    pub equal_spacing: bool,
}

impl Default for SnapPreferences {
    fn default() -> Self {
        Self {
            pixels: true,
            grid: false,
            guides: true,
            bounds: true,
            centers: true,
            endpoints: true,
            equal_spacing: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorPreferences {
    pub workspace_mode: EditorWorkspaceMode,
    pub drawing_tool_behavior: DrawingToolBehavior,
    pub canvas_focus_on_open: bool,
    pub snap: SnapPreferences,
    pub every_shape_free_transform: bool,
    pub pen: PenPreferences,
    pub eraser_diameter: u8,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            workspace_mode: EditorWorkspaceMode::Standard,
            drawing_tool_behavior: DrawingToolBehavior::default(),
            canvas_focus_on_open: false,
            snap: SnapPreferences::default(),
            every_shape_free_transform: false,
            pen: PenPreferences::default(),
            eraser_diameter: 16,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapturePreferences {
    pub default_media: CaptureMediaPreference,
    pub default_target: CaptureTargetPreference,
    pub screenshot_follow_up: CaptureFollowUp,
    pub recording_follow_up: CaptureFollowUp,
    pub preview_seconds: u8,
    pub preview_display: CapturePreviewDisplay,
    pub copy_screenshot: bool,
    pub copy_recording: bool,
    pub screenshot_sound: bool,
    pub recording_sound: bool,
    pub shortcut: String,
}

impl Default for CapturePreferences {
    fn default() -> Self {
        Self {
            default_media: CaptureMediaPreference::Image,
            default_target: CaptureTargetPreference::Region,
            screenshot_follow_up: CaptureFollowUp::Preview,
            recording_follow_up: CaptureFollowUp::Preview,
            preview_seconds: 5,
            preview_display: CapturePreviewDisplay::CaptureDisplay,
            copy_screenshot: true,
            copy_recording: true,
            screenshot_sound: true,
            recording_sound: true,
            shortcut: DEFAULT_CAPTURE_SHORTCUT.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
}

impl ImageFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCompression {
    Fast,
    #[default]
    Balanced,
    Compact,
}

impl ImageCompression {
    pub const fn jpeg_quality(self) -> u8 {
        match self {
            Self::Fast => 95,
            Self::Balanced => 85,
            Self::Compact => 65,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenshotPreferences {
    pub auto_save: bool,
    pub folder: Option<PathBuf>,
    pub format: ImageFormat,
    pub compression: ImageCompression,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingQuality {
    Compact,
    #[default]
    Balanced,
    High,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingCodec {
    #[default]
    H264,
    Hevc,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingEncoder {
    #[default]
    Hardware,
    Software,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingFrameRate {
    #[default]
    Fps30,
    Fps60,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecordingPreferences {
    pub auto_save: bool,
    pub folder: Option<PathBuf>,
    pub microphone: bool,
    pub microphone_device: Option<String>,
    pub system_sound: bool,
    pub quality: RecordingQuality,
    pub codec: RecordingCodec,
    pub encoder: RecordingEncoder,
    pub fps: RecordingFrameRate,
}

impl Default for RecordingPreferences {
    fn default() -> Self {
        Self {
            auto_save: true,
            folder: None,
            microphone: false,
            microphone_device: None,
            system_sound: true,
            quality: RecordingQuality::default(),
            codec: RecordingCodec::default(),
            encoder: RecordingEncoder::default(),
            fps: RecordingFrameRate::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPreferences {
    schema_version: u32,
    pub appearance: AppearancePreferences,
    pub editor: EditorPreferences,
    pub capture: CapturePreferences,
    #[serde(default)]
    pub screenshot: ScreenshotPreferences,
    #[serde(default)]
    pub recording: RecordingPreferences,
    #[serde(default = "default_check_updates_on_startup")]
    pub check_updates_on_startup: bool,
}

const fn default_check_updates_on_startup() -> bool {
    true
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            schema_version: USER_PREFERENCES_SCHEMA_VERSION,
            appearance: AppearancePreferences::default(),
            editor: EditorPreferences::default(),
            capture: CapturePreferences::default(),
            screenshot: ScreenshotPreferences::default(),
            recording: RecordingPreferences::default(),
            check_updates_on_startup: default_check_updates_on_startup(),
        }
    }
}

impl UserPreferences {
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn decode_json(bytes: &[u8]) -> Result<DecodedPreferences, PreferencesDecodeError> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| PreferencesDecodeError::Malformed(error.to_string()))?;
        let version = value
            .get("schema_version")
            .and_then(Value::as_u64)
            .and_then(|version| u32::try_from(version).ok())
            .ok_or(PreferencesDecodeError::MissingSchemaVersion)?;
        match version {
            1..=USER_PREFERENCES_SCHEMA_VERSION => {
                let mut preferences: Self = serde_json::from_value(value)
                    .map_err(|error| PreferencesDecodeError::Malformed(error.to_string()))?;
                if !preferences.editor.pen.valid()
                    || !(1..=128).contains(&preferences.editor.eraser_diameter)
                {
                    return Err(PreferencesDecodeError::Malformed(
                        "invalid pen settings, palette or eraser diameter".to_owned(),
                    ));
                }
                preferences.capture.preview_seconds = preferences
                    .capture
                    .preview_seconds
                    .clamp(CAPTURE_PREVIEW_MIN_SECONDS, CAPTURE_PREVIEW_MAX_SECONDS);
                preferences.schema_version = USER_PREFERENCES_SCHEMA_VERSION;
                Ok(DecodedPreferences {
                    preferences,
                    migrated_from: (version != USER_PREFERENCES_SCHEMA_VERSION).then_some(version),
                })
            }
            0 => migrate_v0(value),
            future if future > USER_PREFERENCES_SCHEMA_VERSION => {
                Err(PreferencesDecodeError::FutureSchema(future))
            }
            unsupported => Err(PreferencesDecodeError::UnsupportedOldSchema(unsupported)),
        }
    }

    pub fn to_pretty_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec_pretty(self)
    }

    pub fn apply(&mut self, change: PreferenceChange) -> bool {
        let before = self.clone();
        match change {
            PreferenceChange::SetCheckUpdatesOnStartup(enabled) => {
                self.check_updates_on_startup = enabled;
            }
            PreferenceChange::SetTheme(theme) => self.appearance.theme = theme,
            PreferenceChange::SetWorkspaceMode(mode) => self.editor.workspace_mode = mode,
            PreferenceChange::SetDrawingToolBehavior(behavior) => {
                self.editor.drawing_tool_behavior = behavior;
            }
            PreferenceChange::SetCanvasFocusOnOpen(enabled) => {
                self.editor.canvas_focus_on_open = enabled;
            }
            PreferenceChange::SetSnap(snap) => self.editor.snap = snap,
            PreferenceChange::SetSnapToGrid(enabled) => self.editor.snap.grid = enabled,
            PreferenceChange::SetEveryShapeFreeTransform(enabled) => {
                self.editor.every_shape_free_transform = enabled;
            }
            PreferenceChange::SetPenColor(color) => self.editor.pen.color = color,
            PreferenceChange::SetSampledColor(color) => self.editor.pen.sampled_color = Some(color),
            PreferenceChange::SetPenWidth(value) if (1..=64).contains(&value) => {
                self.editor.pen.width = value;
            }
            PreferenceChange::SetPenOpacity(value) if (1..=100).contains(&value) => {
                self.editor.pen.opacity = value;
            }
            PreferenceChange::SetPenSmoothing(value) if value <= 100 => {
                self.editor.pen.smoothing = value;
            }
            PreferenceChange::SetEraserDiameter(value) if (1..=128).contains(&value) => {
                self.editor.eraser_diameter = value;
            }
            PreferenceChange::SetPenWidth(_)
            | PreferenceChange::SetPenOpacity(_)
            | PreferenceChange::SetPenSmoothing(_)
            | PreferenceChange::SetEraserDiameter(_) => return false,
            PreferenceChange::AddPenSwatch(swatch) => {
                return self.editor.pen.write_swatch(None, swatch);
            }
            PreferenceChange::EditPenSwatch { before, after } => {
                return self.editor.pen.write_swatch(Some(&before), after);
            }
            PreferenceChange::RemovePenSwatch(swatch) => {
                return self.editor.pen.remove_swatch(&swatch);
            }
            PreferenceChange::SetDefaultMedia(media) => self.capture.default_media = media,
            PreferenceChange::SetDefaultTarget(target) => self.capture.default_target = target,
            PreferenceChange::SetScreenshotFollowUp(follow_up) => {
                self.capture.screenshot_follow_up = follow_up;
            }
            PreferenceChange::SetRecordingFollowUp(follow_up) => {
                self.capture.recording_follow_up = follow_up;
            }
            PreferenceChange::SetCapturePreviewSeconds(seconds) => {
                self.capture.preview_seconds =
                    seconds.clamp(CAPTURE_PREVIEW_MIN_SECONDS, CAPTURE_PREVIEW_MAX_SECONDS);
            }
            PreferenceChange::SetCapturePreviewDisplay(display) => {
                self.capture.preview_display = display;
            }
            PreferenceChange::SetCopyScreenshot(enabled) => self.capture.copy_screenshot = enabled,
            PreferenceChange::SetCopyRecording(enabled) => self.capture.copy_recording = enabled,
            PreferenceChange::SetScreenshotSound(enabled) => {
                self.capture.screenshot_sound = enabled
            }
            PreferenceChange::SetRecordingSound(enabled) => self.capture.recording_sound = enabled,
            PreferenceChange::SetCaptureShortcut(shortcut) => self.capture.shortcut = shortcut,
            PreferenceChange::SetScreenshotAutoSave(enabled) => self.screenshot.auto_save = enabled,
            PreferenceChange::SetScreenshotFolder(folder) => self.screenshot.folder = folder,
            PreferenceChange::SetImageFormat(format) => self.screenshot.format = format,
            PreferenceChange::SetImageCompression(compression) => {
                self.screenshot.compression = compression;
            }
            PreferenceChange::SetRecordingAutoSave(enabled) => self.recording.auto_save = enabled,
            PreferenceChange::SetRecordingFolder(folder) => self.recording.folder = folder,
            PreferenceChange::SetRecordingMicrophone(enabled) => {
                self.recording.microphone = enabled;
            }
            PreferenceChange::SetRecordingMicrophoneDevice(device) => {
                self.recording.microphone_device = device;
            }
            PreferenceChange::SetRecordingSystemSound(enabled) => {
                self.recording.system_sound = enabled;
            }
            PreferenceChange::SetRecordingQuality(quality) => self.recording.quality = quality,
            PreferenceChange::SetRecordingCodec(codec) => self.recording.codec = codec,
            PreferenceChange::SetRecordingEncoder(encoder) => self.recording.encoder = encoder,
            PreferenceChange::SetRecordingFrameRate(fps) => self.recording.fps = fps,
        }
        *self != before
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedPreferences {
    pub preferences: UserPreferences,
    pub migrated_from: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreferenceChange {
    SetCheckUpdatesOnStartup(bool),
    SetTheme(ThemePreference),
    SetWorkspaceMode(EditorWorkspaceMode),
    SetDrawingToolBehavior(DrawingToolBehavior),
    SetCanvasFocusOnOpen(bool),
    SetSnap(SnapPreferences),
    SetSnapToGrid(bool),
    SetEveryShapeFreeTransform(bool),
    SetPenColor([u8; 3]),
    SetSampledColor([u8; 3]),
    SetPenWidth(u8),
    SetPenOpacity(u8),
    SetPenSmoothing(u8),
    SetEraserDiameter(u8),
    AddPenSwatch(PenSwatch),
    EditPenSwatch { before: PenSwatch, after: PenSwatch },
    RemovePenSwatch(PenSwatch),
    SetDefaultMedia(CaptureMediaPreference),
    SetDefaultTarget(CaptureTargetPreference),
    SetScreenshotFollowUp(CaptureFollowUp),
    SetRecordingFollowUp(CaptureFollowUp),
    SetCapturePreviewSeconds(u8),
    SetCapturePreviewDisplay(CapturePreviewDisplay),
    SetCopyScreenshot(bool),
    SetCopyRecording(bool),
    SetScreenshotSound(bool),
    SetRecordingSound(bool),
    SetCaptureShortcut(String),
    SetScreenshotAutoSave(bool),
    SetScreenshotFolder(Option<PathBuf>),
    SetImageFormat(ImageFormat),
    SetImageCompression(ImageCompression),
    SetRecordingAutoSave(bool),
    SetRecordingFolder(Option<PathBuf>),
    SetRecordingMicrophone(bool),
    SetRecordingMicrophoneDevice(Option<String>),
    SetRecordingSystemSound(bool),
    SetRecordingQuality(RecordingQuality),
    SetRecordingCodec(RecordingCodec),
    SetRecordingEncoder(RecordingEncoder),
    SetRecordingFrameRate(RecordingFrameRate),
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum PreferencesDecodeError {
    #[error("settings JSON is malformed: {0}")]
    Malformed(String),
    #[error("settings JSON does not contain a valid schema_version")]
    MissingSchemaVersion,
    #[error("settings schema {0} is newer than this ReClip build")]
    FutureSchema(u32),
    #[error("settings schema {0} is no longer supported")]
    UnsupportedOldSchema(u32),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserPreferencesV0 {
    schema_version: u32,
    #[serde(default)]
    theme: ThemePreference,
    #[serde(default)]
    workspace_mode: EditorWorkspaceMode,
    #[serde(default)]
    canvas_focus_on_open: bool,
}

fn migrate_v0(value: Value) -> Result<DecodedPreferences, PreferencesDecodeError> {
    let old: UserPreferencesV0 = serde_json::from_value(value)
        .map_err(|error| PreferencesDecodeError::Malformed(error.to_string()))?;
    debug_assert_eq!(old.schema_version, 0);
    let mut preferences = UserPreferences::default();
    preferences.appearance.theme = old.theme;
    preferences.editor.workspace_mode = old.workspace_mode;
    preferences.editor.canvas_focus_on_open = old.canvas_focus_on_open;
    Ok(DecodedPreferences {
        preferences,
        migrated_from: Some(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_install_defaults_to_standard() {
        let preferences = UserPreferences::default();
        assert_eq!(
            preferences.schema_version(),
            USER_PREFERENCES_SCHEMA_VERSION
        );
        assert_eq!(
            preferences.editor.workspace_mode,
            EditorWorkspaceMode::Standard
        );
        assert!(!preferences.screenshot.auto_save);
        assert_eq!(preferences.screenshot.format, ImageFormat::Png);
        assert!(preferences.recording.auto_save);
        assert!(!preferences.recording.microphone);
        assert!(preferences.recording.system_sound);
        assert_eq!(preferences.recording.codec, RecordingCodec::H264);
        assert_eq!(preferences.recording.encoder, RecordingEncoder::Hardware);
        assert_eq!(preferences.recording.fps, RecordingFrameRate::Fps30);
    }

    #[test]
    fn drawing_tool_behavior_defaults_to_smart_on_upgrade_and_round_trips() {
        let mut old = serde_json::to_value(UserPreferences::default()).unwrap();
        old["schema_version"] = 5.into();
        old["editor"]["workspace_mode"] = "expert".into();
        old["editor"]
            .as_object_mut()
            .unwrap()
            .remove("drawing_tool_behavior");
        let decoded = UserPreferences::decode_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(5));
        let mut preferences = decoded.preferences;
        assert_eq!(
            preferences.editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
        assert_eq!(
            preferences.editor.drawing_tool_behavior,
            DrawingToolBehavior::Smart
        );
        for behavior in [
            DrawingToolBehavior::KeepDrawing,
            DrawingToolBehavior::SwitchToSelect,
            DrawingToolBehavior::Smart,
        ] {
            assert!(preferences.apply(PreferenceChange::SetDrawingToolBehavior(behavior)));
            let restored = UserPreferences::decode_json(&preferences.to_pretty_json().unwrap())
                .unwrap()
                .preferences;
            assert_eq!(restored.editor.drawing_tool_behavior, behavior);
        }
    }

    #[test]
    fn v3_restores_brush_defaults_without_losing_other_settings() {
        let decoded = UserPreferences::decode_json(
            br#"{
            "schema_version":3, "appearance":{"theme":"light"},
            "editor":{"workspace_mode":"expert"}, "capture":{"default_target":"window"}
        }"#,
        )
        .unwrap();
        let preferences = decoded.preferences;
        assert_eq!(decoded.migrated_from, Some(3));
        assert_eq!(
            preferences.editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
        assert_eq!(preferences.editor.pen, PenPreferences::default());
        assert_eq!(preferences.editor.pen.color, [79, 168, 255]);
        assert_eq!(preferences.editor.pen.width, 3);
        assert_eq!(preferences.editor.pen.smoothing, 100);
        assert_eq!(preferences.editor.eraser_diameter, 16);
        assert_eq!(
            preferences.editor.pen.brush(),
            crate::DocumentViewState::initial_brush(false)
        );
    }

    #[test]
    fn sampled_color_migrates_and_round_trips_separately_from_manual_swatches() {
        let defaults = UserPreferences::default();
        let mut old = serde_json::to_value(&defaults).unwrap();
        old["schema_version"] = 4.into();
        let decoded = UserPreferences::decode_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(4));
        let mut preferences = decoded.preferences;
        assert_eq!(preferences.editor.pen.sampled_color, None);
        assert!(preferences.apply(PreferenceChange::SetSampledColor([20, 40, 80])));
        assert!(preferences.apply(PreferenceChange::SetSampledColor([12, 34, 56])));
        assert!(!preferences.apply(PreferenceChange::SetSampledColor([12, 34, 56])));
        let restored = UserPreferences::decode_json(&preferences.to_pretty_json().unwrap())
            .unwrap()
            .preferences;
        assert_eq!(restored.editor.pen.sampled_color, Some([12, 34, 56]));
        assert_eq!(restored.editor.pen.palette, defaults.editor.pen.palette);
    }

    #[test]
    fn stale_or_invalid_palette_edits_leave_the_latest_swatch_intact() {
        let mut prefs = UserPreferences::default();
        let original = PenSwatch::new("  Ocean  ", [1, 2, 3]);
        let renamed = PenSwatch::new("Sea", [3, 4, 5]);
        assert!(prefs.apply(PreferenceChange::AddPenSwatch(original.clone())));
        assert_eq!(prefs.editor.pen.palette.last().unwrap().name, "Ocean");
        assert!(!prefs.apply(PreferenceChange::AddPenSwatch(PenSwatch::new(
            "oCEan", [0; 3]
        ))));
        assert!(!prefs.apply(PreferenceChange::EditPenSwatch {
            before: original.clone(),
            after: PenSwatch::new("BLUE", [0; 3])
        }));
        assert!(prefs.apply(PreferenceChange::EditPenSwatch {
            before: original.clone(),
            after: renamed.clone()
        }));
        assert!(!prefs.apply(PreferenceChange::RemovePenSwatch(original.clone())));
        assert!(!prefs.apply(PreferenceChange::EditPenSwatch {
            before: original,
            after: PenSwatch::new("late edit", [0; 3])
        }));
        assert_eq!(prefs.editor.pen.palette.last(), Some(&renamed));
        assert!(prefs.apply(PreferenceChange::RemovePenSwatch(renamed)));
        assert!(!prefs.apply(PreferenceChange::AddPenSwatch(PenSwatch::new("  ", [0; 3]))));
        assert!(!prefs.apply(PreferenceChange::AddPenSwatch(PenSwatch::new(
            "x".repeat(MAX_PEN_SWATCH_NAME_CHARS + 1),
            [0; 3]
        ))));
        assert_eq!(prefs.editor.pen, PenPreferences::default());
    }

    #[test]
    fn pen_limits_reject_invalid_settings_and_preserve_empty_palette_round_trip() {
        let mut prefs = UserPreferences::default();
        for change in [
            PreferenceChange::SetPenWidth(0),
            PreferenceChange::SetPenWidth(65),
            PreferenceChange::SetPenOpacity(0),
            PreferenceChange::SetPenOpacity(101),
            PreferenceChange::SetPenSmoothing(101),
            PreferenceChange::SetEraserDiameter(0),
            PreferenceChange::SetEraserDiameter(129),
        ] {
            assert!(!prefs.apply(change));
        }
        assert_eq!(prefs, UserPreferences::default());
        let mut invalid_json = serde_json::to_value(&prefs).unwrap();
        invalid_json["editor"]["pen"]["smoothing"] = 101.into();
        assert!(matches!(
            UserPreferences::decode_json(&serde_json::to_vec(&invalid_json).unwrap()),
            Err(PreferencesDecodeError::Malformed(_))
        ));
        for swatch in prefs.editor.pen.palette.clone() {
            assert!(prefs.apply(PreferenceChange::RemovePenSwatch(swatch)));
        }
        let restored = UserPreferences::decode_json(&prefs.to_pretty_json().unwrap())
            .unwrap()
            .preferences;
        assert_eq!(restored, prefs);
        for i in 0..MAX_PEN_SWATCHES {
            assert!(prefs.apply(PreferenceChange::AddPenSwatch(PenSwatch::new(
                i.to_string(),
                [0; 3]
            ))));
        }
        assert!(!prefs.apply(PreferenceChange::AddPenSwatch(PenSwatch::new(
            "Overflow", [0; 3]
        ))));
    }

    #[test]
    fn v0_is_migrated_without_losing_supported_values() {
        let decoded = UserPreferences::decode_json(
            br#"{"schema_version":0,"theme":"dark","workspace_mode":"expert","canvas_focus_on_open":true}"#,
        )
        .unwrap();
        assert_eq!(decoded.migrated_from, Some(0));
        assert_eq!(decoded.preferences.appearance.theme, ThemePreference::Dark);
        assert_eq!(
            decoded.preferences.editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
        assert!(decoded.preferences.editor.canvas_focus_on_open);
        assert_eq!(decoded.preferences.editor.snap, SnapPreferences::default());
        assert!(!decoded.preferences.editor.every_shape_free_transform);
    }

    #[test]
    fn microphone_device_defaults_on_upgrade_and_round_trips_by_id() {
        let mut old = serde_json::to_value(UserPreferences::default()).unwrap();
        old["schema_version"] = 2.into();
        old["recording"]["microphone"] = true.into();
        old["recording"]
            .as_object_mut()
            .unwrap()
            .remove("microphone_device");
        let decoded = UserPreferences::decode_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(2));
        let mut preferences = decoded.preferences;
        assert!(preferences.recording.microphone);
        assert_eq!(preferences.recording.microphone_device, None);
        let device = Some("{0.0.1.00000000}.{test-id}".to_owned());
        assert!(
            preferences.apply(PreferenceChange::SetRecordingMicrophoneDevice(
                device.clone()
            ))
        );
        let json = serde_json::to_vec(&preferences).unwrap();
        let restored = UserPreferences::decode_json(&json).unwrap().preferences;
        assert_eq!(restored.recording.microphone_device, device);
        assert!(restored.recording.microphone);
    }

    #[test]
    fn future_schema_is_distinct_from_corruption() {
        assert_eq!(
            UserPreferences::decode_json(br#"{"schema_version":999}"#),
            Err(PreferencesDecodeError::FutureSchema(999))
        );
        assert!(matches!(
            UserPreferences::decode_json(b"not json"),
            Err(PreferencesDecodeError::Malformed(_))
        ));
    }

    #[test]
    fn capture_shortcuts_default_on_migration_and_round_trip() {
        let mut old = serde_json::to_value(UserPreferences::default()).unwrap();
        old["schema_version"] = 6.into();
        old["capture"].as_object_mut().unwrap().remove("shortcut");
        let decoded = UserPreferences::decode_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(6));
        let mut preferences = decoded.preferences;
        assert_eq!(preferences.capture.shortcut, DEFAULT_CAPTURE_SHORTCUT);
        assert!(preferences.apply(PreferenceChange::SetCaptureShortcut("ctrl+shift+f8".into())));
        let bytes = preferences.to_pretty_json().unwrap();
        assert_eq!(
            UserPreferences::decode_json(&bytes).unwrap().preferences,
            preferences
        );
    }

    #[test]
    fn screenshot_follow_up_defaults_for_existing_profiles_and_persists_editor_mode() {
        let mut previous = serde_json::to_value(UserPreferences::default()).unwrap();
        previous["schema_version"] = 7.into();
        previous["capture"]
            .as_object_mut()
            .unwrap()
            .remove("screenshot_follow_up");
        let decoded =
            UserPreferences::decode_json(&serde_json::to_vec(&previous).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(7));
        let mut preferences = decoded.preferences;
        assert_eq!(
            preferences.capture.screenshot_follow_up,
            CaptureFollowUp::Preview
        );
        assert!(preferences.apply(PreferenceChange::SetScreenshotFollowUp(
            CaptureFollowUp::Editor
        )));
        assert_eq!(
            UserPreferences::decode_json(&preferences.to_pretty_json().unwrap())
                .unwrap()
                .preferences,
            preferences
        );
    }

    #[test]
    fn capture_feedback_preferences_migrate_and_persist_independently() {
        let mut previous = serde_json::to_value(UserPreferences::default()).unwrap();
        previous["schema_version"] = 8.into();
        let capture = previous["capture"].as_object_mut().unwrap();
        capture.insert("screenshot_follow_up".to_owned(), "editor".into());
        for field in [
            "recording_follow_up",
            "preview_seconds",
            "preview_display",
            "copy_screenshot",
            "copy_recording",
            "screenshot_sound",
            "recording_sound",
        ] {
            capture.remove(field);
        }
        let decoded =
            UserPreferences::decode_json(&serde_json::to_vec(&previous).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(8));
        let mut preferences = decoded.preferences;
        assert_eq!(
            preferences.capture.screenshot_follow_up,
            CaptureFollowUp::Editor
        );
        assert_eq!(
            preferences.capture.recording_follow_up,
            CaptureFollowUp::Preview
        );
        assert_eq!(preferences.capture.preview_seconds, 5);
        assert!(preferences.capture.copy_screenshot && preferences.capture.copy_recording);
        assert!(preferences.capture.screenshot_sound && preferences.capture.recording_sound);

        assert!(preferences.apply(PreferenceChange::SetCapturePreviewSeconds(0)));
        assert_eq!(
            preferences.capture.preview_seconds,
            CAPTURE_PREVIEW_MIN_SECONDS
        );
        assert!(preferences.apply(PreferenceChange::SetCapturePreviewSeconds(u8::MAX)));
        assert_eq!(
            preferences.capture.preview_seconds,
            CAPTURE_PREVIEW_MAX_SECONDS
        );
        assert!(preferences.apply(PreferenceChange::SetRecordingFollowUp(
            CaptureFollowUp::None
        )));
        assert!(preferences.apply(PreferenceChange::SetCopyScreenshot(false)));
        assert!(preferences.apply(PreferenceChange::SetRecordingSound(false)));
        assert!(preferences.capture.copy_recording);
        assert!(preferences.capture.screenshot_sound);
        assert_eq!(
            preferences.capture.screenshot_follow_up,
            CaptureFollowUp::Editor
        );
        assert_eq!(
            UserPreferences::decode_json(&preferences.to_pretty_json().unwrap())
                .unwrap()
                .preferences,
            preferences
        );
    }

    #[test]
    fn preview_display_defaults_to_capture_display_when_migrating_v9() {
        let mut previous = serde_json::to_value(UserPreferences::default()).unwrap();
        previous["schema_version"] = 9.into();
        previous["capture"]
            .as_object_mut()
            .unwrap()
            .remove("preview_display");
        let decoded =
            UserPreferences::decode_json(&serde_json::to_vec(&previous).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(9));
        let mut preferences = decoded.preferences;
        assert_eq!(
            preferences.capture.preview_display,
            CapturePreviewDisplay::CaptureDisplay
        );
        assert!(
            preferences.apply(PreferenceChange::SetCapturePreviewDisplay(
                CapturePreviewDisplay::Primary
            ))
        );
        assert_eq!(
            UserPreferences::decode_json(&preferences.to_pretty_json().unwrap())
                .unwrap()
                .preferences,
            preferences
        );
    }

    #[test]
    fn v1_migrates_appearance_editor_and_capture_with_new_output_defaults() {
        let decoded = UserPreferences::decode_json(
            br#"{
            "schema_version":1,
            "appearance":{"theme":"light"},
            "editor":{"canvas_focus_on_open":true,"snap":{"pixels":false}},
            "capture":{"default_media":"video","default_target":"window"}
        }"#,
        )
        .unwrap();
        assert_eq!(decoded.migrated_from, Some(1));
        assert_eq!(
            decoded.preferences.schema_version(),
            USER_PREFERENCES_SCHEMA_VERSION
        );
        assert_eq!(decoded.preferences.appearance.theme, ThemePreference::Light);
        assert!(decoded.preferences.editor.canvas_focus_on_open);
        assert!(!decoded.preferences.editor.snap.pixels);
        assert!(!decoded.preferences.editor.every_shape_free_transform);
        assert_eq!(
            decoded.preferences.capture.default_media,
            CaptureMediaPreference::Video
        );
        assert_eq!(
            decoded.preferences.capture.default_target,
            CaptureTargetPreference::Window
        );
        assert_eq!(
            decoded.preferences.screenshot,
            ScreenshotPreferences::default()
        );
        assert_eq!(
            decoded.preferences.recording,
            RecordingPreferences::default()
        );
    }

    #[test]
    fn output_options_are_independent_and_all_round_trip() {
        let changes = [
            PreferenceChange::SetScreenshotAutoSave(true),
            PreferenceChange::SetScreenshotFolder(Some(PathBuf::from("screenshots"))),
            PreferenceChange::SetImageFormat(ImageFormat::Jpeg),
            PreferenceChange::SetImageCompression(ImageCompression::Compact),
            PreferenceChange::SetRecordingAutoSave(false),
            PreferenceChange::SetRecordingFolder(Some(PathBuf::from("recordings"))),
            PreferenceChange::SetRecordingMicrophone(true),
            PreferenceChange::SetRecordingSystemSound(false),
            PreferenceChange::SetRecordingQuality(RecordingQuality::High),
            PreferenceChange::SetRecordingCodec(RecordingCodec::Hevc),
            PreferenceChange::SetRecordingEncoder(RecordingEncoder::Software),
            PreferenceChange::SetRecordingFrameRate(RecordingFrameRate::Fps60),
        ];
        let mut preferences = UserPreferences::default();
        for change in changes {
            assert!(preferences.apply(change.clone()));
            assert!(!preferences.apply(change));
        }
        let encoded = preferences.to_pretty_json().unwrap();
        assert_eq!(
            UserPreferences::decode_json(&encoded).unwrap().preferences,
            preferences
        );
        assert!(preferences.apply(PreferenceChange::SetScreenshotFolder(None)));
        assert_eq!(preferences.screenshot.folder, None);
        assert_eq!(
            preferences.recording.folder,
            Some(PathBuf::from("recordings"))
        );
    }

    #[test]
    fn startup_update_preference_defaults_for_existing_settings_and_persists() {
        let mut old = serde_json::to_value(UserPreferences::default()).unwrap();
        old["schema_version"] = 10.into();
        old.as_object_mut()
            .unwrap()
            .remove("check_updates_on_startup");
        let decoded = UserPreferences::decode_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, Some(10));
        let mut preferences = decoded.preferences;
        assert!(preferences.check_updates_on_startup);
        assert!(preferences.apply(PreferenceChange::SetCheckUpdatesOnStartup(false)));
        let restored =
            UserPreferences::decode_json(&preferences.to_pretty_json().unwrap()).unwrap();
        assert!(!restored.preferences.check_updates_on_startup);
    }

    #[test]
    fn current_schema_round_trips_and_applies_typed_changes() {
        let mut preferences = UserPreferences::default();
        assert!(preferences.apply(PreferenceChange::SetWorkspaceMode(
            EditorWorkspaceMode::Expert
        )));
        assert!(!preferences.apply(PreferenceChange::SetWorkspaceMode(
            EditorWorkspaceMode::Expert
        )));
        let encoded = preferences.to_pretty_json().unwrap();
        let decoded = UserPreferences::decode_json(&encoded).unwrap();
        assert_eq!(decoded.preferences, preferences);
        assert_eq!(decoded.migrated_from, None);
    }
}
