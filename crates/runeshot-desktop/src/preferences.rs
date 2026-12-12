//! Windows settings persistence kept behind a small broker-owned adapter.

use std::ffi::OsStr;
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use runeshot_app::{PreferenceChange, PreferencesDecodeError, UserPreferences};
use runeshot_platform_windows::publish_file_atomically;

pub(crate) const SETTINGS_WRITE_DEBOUNCE: Duration = Duration::from_millis(350);

pub(crate) trait PreferencesPersistence {
    fn load(&self) -> Result<SettingsLoad, SettingsError>;
    fn save(&self, preferences: &UserPreferences) -> Result<(), SettingsError>;
}

#[derive(Clone, Debug)]
pub(crate) struct SettingsStore {
    path: PathBuf,
    enabled: bool,
}

impl SettingsStore {
    pub(crate) fn for_current_user() -> Self {
        let Some(local_app_data) =
            std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())
        else {
            return Self::disabled();
        };
        // Keep the original settings directory so ReClip reads existing preferences in place.
        Self::at(
            PathBuf::from(local_app_data)
                .join("RuneShot")
                .join("settings.json"),
        )
    }

    pub(crate) fn disabled() -> Self {
        Self {
            path: PathBuf::new(),
            enabled: false,
        }
    }

    pub(crate) fn at(path: PathBuf) -> Self {
        Self {
            path,
            enabled: true,
        }
    }

    #[cfg(test)]
    fn path(&self) -> &Path {
        &self.path
    }

    fn read_decoded(path: &Path) -> Result<runeshot_app::DecodedPreferences, ReadFailure> {
        let bytes = fs::read(path).map_err(ReadFailure::Io)?;
        UserPreferences::decode_json(&bytes).map_err(ReadFailure::Decode)
    }

    fn recover_interrupted(&self) -> Result<Option<SettingsLoad>, SettingsError> {
        let Some(parent) = self.path.parent() else {
            return Ok(None);
        };
        let Ok(entries) = fs::read_dir(parent) else {
            return Ok(None);
        };
        let mut candidates = entries
            .filter_map(Result::ok)
            .filter(|entry| interrupted_name_matches(entry.file_name().as_os_str()))
            .collect::<Vec<_>>();
        candidates.sort_by_key(|entry| {
            entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(UNIX_EPOCH)
        });
        candidates.reverse();

        let mut future_schema = None;
        for candidate in candidates {
            match Self::read_decoded(&candidate.path()) {
                Ok(decoded) => {
                    let encoded = decoded.preferences.to_pretty_json()?;
                    self.publish(&encoded)?;
                    fs::remove_file(candidate.path()).map_err(|source| SettingsError::Io {
                        operation: "remove recovered settings temporary",
                        path: candidate.path(),
                        source,
                    })?;
                    return Ok(Some(SettingsLoad {
                        preferences: decoded.preferences,
                        disposition: SettingsLoadDisposition::RecoveredInterrupted,
                        persistence_enabled: true,
                        warning: Some(
                            "Recovered ReClip preferences from an interrupted atomic write."
                                .to_owned(),
                        ),
                    }));
                }
                Err(ReadFailure::Decode(PreferencesDecodeError::FutureSchema(version))) => {
                    future_schema = Some(version);
                }
                Err(ReadFailure::Io(_) | ReadFailure::Decode(_)) => {}
            }
        }
        Ok(future_schema.map(future_defaults))
    }

    fn preserve_corrupt(&self) -> Result<PathBuf, SettingsError> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        for sequence in 0..100_u32 {
            let suffix = if sequence == 0 {
                format!("corrupt-{millis}")
            } else {
                format!("corrupt-{millis}-{sequence}")
            };
            let preserved = self.path.with_extension(format!("json.{suffix}"));
            match fs::rename(&self.path, &preserved) {
                Ok(()) => return Ok(preserved),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(SettingsError::Io {
                        operation: "preserve corrupt settings",
                        path: self.path.clone(),
                        source,
                    });
                }
            }
        }
        Err(SettingsError::CorruptNameExhausted(self.path.clone()))
    }

    fn publish(&self, encoded: &[u8]) -> Result<(), SettingsError> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| SettingsError::InvalidPath(self.path.clone()))?;
        fs::create_dir_all(parent).map_err(|source| SettingsError::Io {
            operation: "create settings directory",
            path: parent.to_path_buf(),
            source,
        })?;
        publish_file_atomically(&self.path, encoded).map_err(|error| SettingsError::AtomicPublish {
            path: self.path.clone(),
            message: error.to_string(),
        })
    }
}

impl PreferencesPersistence for SettingsStore {
    fn load(&self) -> Result<SettingsLoad, SettingsError> {
        if !self.enabled {
            return Ok(SettingsLoad {
                preferences: UserPreferences::default(),
                disposition: SettingsLoadDisposition::Missing,
                persistence_enabled: false,
                warning: Some(
                    "LOCALAPPDATA is unavailable; ReClip preferences are temporary.".to_owned(),
                ),
            });
        }
        if !self.path.exists() {
            return Ok(self.recover_interrupted()?.unwrap_or_else(|| SettingsLoad {
                preferences: UserPreferences::default(),
                disposition: SettingsLoadDisposition::Missing,
                persistence_enabled: true,
                warning: None,
            }));
        }

        match Self::read_decoded(&self.path) {
            Ok(decoded) => {
                let disposition = decoded
                    .migrated_from
                    .map_or(SettingsLoadDisposition::Current, |from| {
                        SettingsLoadDisposition::Migrated { from }
                    });
                Ok(SettingsLoad {
                    preferences: decoded.preferences,
                    disposition,
                    persistence_enabled: true,
                    warning: decoded
                        .migrated_from
                        .map(|from| format!("Migrated ReClip preferences from schema {from}.")),
                })
            }
            Err(ReadFailure::Decode(PreferencesDecodeError::FutureSchema(version))) => {
                Ok(future_defaults(version))
            }
            Err(ReadFailure::Decode(error)) => {
                let preserved = self.preserve_corrupt()?;
                Ok(SettingsLoad {
                    preferences: UserPreferences::default(),
                    disposition: SettingsLoadDisposition::CorruptPreserved {
                        path: preserved.clone(),
                    },
                    persistence_enabled: true,
                    warning: Some(format!(
                        "ReClip settings were unreadable ({error}); the original was preserved at {}.",
                        preserved.display()
                    )),
                })
            }
            Err(ReadFailure::Io(source)) => Err(SettingsError::Io {
                operation: "read settings",
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn save(&self, preferences: &UserPreferences) -> Result<(), SettingsError> {
        if !self.enabled {
            return Err(SettingsError::LocalAppDataUnavailable);
        }
        self.publish(&preferences.to_pretty_json()?)
    }
}

fn interrupted_name_matches(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    (name.starts_with(".settings.json.runeshot-") && name.ends_with(".tmp"))
        || name == "settings.json.tmp"
}

fn future_defaults(version: u32) -> SettingsLoad {
    SettingsLoad {
        preferences: UserPreferences::default(),
        disposition: SettingsLoadDisposition::FutureSchema { version },
        // Never replace a source that this build cannot understand.
        persistence_enabled: false,
        warning: Some(format!(
            "ReClip settings use newer schema {version}; defaults are active and the source was left untouched."
        )),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SettingsLoad {
    pub(crate) preferences: UserPreferences,
    pub(crate) disposition: SettingsLoadDisposition,
    pub(crate) persistence_enabled: bool,
    pub(crate) warning: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SettingsLoadDisposition {
    Missing,
    Current,
    Migrated { from: u32 },
    CorruptPreserved { path: PathBuf },
    FutureSchema { version: u32 },
    RecoveredInterrupted,
}

#[derive(Debug)]
enum ReadFailure {
    Io(io::Error),
    Decode(PreferencesDecodeError),
}

#[derive(Debug)]
pub(crate) enum SettingsError {
    LocalAppDataUnavailable,
    InvalidPath(PathBuf),
    CorruptNameExhausted(PathBuf),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    AtomicPublish {
        path: PathBuf,
        message: String,
    },
    Encode(serde_json::Error),
}

impl From<serde_json::Error> for SettingsError {
    fn from(value: serde_json::Error) -> Self {
        Self::Encode(value)
    }
}

impl Display for SettingsError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::LocalAppDataUnavailable => {
                formatter.write_str("LOCALAPPDATA is unavailable for ReClip settings")
            }
            Self::InvalidPath(path) => {
                write!(formatter, "settings path has no parent: {}", path.display())
            }
            Self::CorruptNameExhausted(path) => write!(
                formatter,
                "could not reserve a corrupt-settings preservation name for {}",
                path.display()
            ),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "{operation} at {}: {source}", path.display()),
            Self::AtomicPublish { path, message } => {
                write!(formatter, "atomically write {}: {message}", path.display())
            }
            Self::Encode(error) => write!(formatter, "serialize settings: {error}"),
        }
    }
}

impl std::error::Error for SettingsError {}

#[derive(Debug)]
pub(crate) struct PreferenceBroker<S> {
    store: S,
    current: UserPreferences,
    persistence_enabled: bool,
    pending_write: Option<Instant>,
    warning: Option<String>,
}

impl<S: PreferencesPersistence> PreferenceBroker<S> {
    pub(crate) fn load(store: S, now: Instant) -> Result<Self, SettingsError> {
        let loaded = store.load()?;
        let migrate_write = matches!(loaded.disposition, SettingsLoadDisposition::Migrated { .. });
        Ok(Self {
            store,
            current: loaded.preferences,
            persistence_enabled: loaded.persistence_enabled,
            pending_write: migrate_write.then_some(now + SETTINGS_WRITE_DEBOUNCE),
            warning: loaded.warning,
        })
    }

    pub(crate) fn defaults(store: S, warning: impl Into<String>) -> Self {
        Self {
            store,
            current: UserPreferences::default(),
            persistence_enabled: false,
            pending_write: None,
            warning: Some(warning.into()),
        }
    }

    pub(crate) fn snapshot(&self) -> &UserPreferences {
        &self.current
    }

    pub(crate) fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    pub(crate) fn apply(&mut self, change: PreferenceChange, now: Instant) -> bool {
        if !self.current.apply(change) {
            return false;
        }
        if self.persistence_enabled {
            self.pending_write = Some(now + SETTINGS_WRITE_DEBOUNCE);
        }
        true
    }

    pub(crate) fn time_until_write(&self, now: Instant) -> Option<Duration> {
        self.pending_write
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    pub(crate) fn flush_due(&mut self, now: Instant) -> Result<bool, SettingsError> {
        let Some(deadline) = self.pending_write else {
            return Ok(false);
        };
        if now < deadline {
            return Ok(false);
        }
        match self.flush_pending() {
            Ok(wrote) => Ok(wrote),
            Err(error) => {
                // A read-only/full disk must not turn the otherwise event-driven broker into a
                // zero-timeout retry loop. Keep the change dirty and retry at a bounded cadence.
                self.pending_write = Some(now + Duration::from_secs(5));
                Err(error)
            }
        }
    }

    pub(crate) fn flush_pending(&mut self) -> Result<bool, SettingsError> {
        if self.pending_write.is_none() || !self.persistence_enabled {
            return Ok(false);
        }
        match self.store.save(&self.current) {
            Ok(()) => {
                self.pending_write = None;
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use runeshot_app::{EditorWorkspaceMode, PreferenceChange};

    use super::*;

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    #[derive(Debug)]
    struct FailingStore;

    impl PreferencesPersistence for FailingStore {
        fn load(&self) -> Result<SettingsLoad, SettingsError> {
            Ok(SettingsLoad {
                preferences: UserPreferences::default(),
                disposition: SettingsLoadDisposition::Missing,
                persistence_enabled: true,
                warning: None,
            })
        }

        fn save(&self, _: &UserPreferences) -> Result<(), SettingsError> {
            Err(SettingsError::LocalAppDataUnavailable)
        }
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "runeshot-settings-test-{}-{sequence:016x}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn store(&self) -> SettingsStore {
            SettingsStore::at(self.0.join("settings.json"))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_settings_use_standard_defaults() {
        let directory = TestDirectory::new();
        let loaded = directory.store().load().unwrap();
        assert_eq!(loaded.disposition, SettingsLoadDisposition::Missing);
        assert_eq!(
            loaded.preferences.editor.workspace_mode,
            EditorWorkspaceMode::Standard
        );
        assert!(!directory.store().path().exists());
    }

    #[test]
    fn expert_round_trip_survives_a_fresh_broker() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        assert!(broker.apply(
            PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Expert),
            now
        ));
        assert!(!broker.flush_due(now).unwrap());
        assert!(broker.flush_due(now + SETTINGS_WRITE_DEBOUNCE).unwrap());

        let restarted = PreferenceBroker::load(store, now).unwrap();
        assert_eq!(
            restarted.snapshot().editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
    }

    #[test]
    fn pen_and_palette_survive_broker_restart_together() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        let custom = runeshot_app::PenSwatch::new("Ocean", [22, 51, 84]);
        for change in [
            PreferenceChange::AddPenSwatch(custom.clone()),
            PreferenceChange::SetPenColor(custom.color),
            PreferenceChange::SetPenWidth(9),
            PreferenceChange::SetPenOpacity(73),
            PreferenceChange::SetPenSmoothing(80),
            PreferenceChange::SetEraserDiameter(32),
        ] {
            assert!(broker.apply(change, now));
        }
        assert!(!broker.flush_due(now).unwrap());
        assert!(broker.flush_due(now + SETTINGS_WRITE_DEBOUNCE).unwrap());
        let restarted = PreferenceBroker::load(store, now).unwrap();
        assert_eq!(restarted.snapshot(), broker.snapshot());
        let editor = &restarted.snapshot().editor;
        assert_eq!(editor.eraser_diameter, 32);
        assert_eq!(editor.pen.palette.last(), Some(&custom));
        assert_eq!(editor.pen.color, custom.color);
        assert_eq!(
            (editor.pen.width, editor.pen.opacity, editor.pen.smoothing),
            (9, 73, 80)
        );
    }

    #[test]
    fn switching_back_to_standard_survives_a_fresh_broker() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        broker.apply(
            PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Expert),
            now,
        );
        broker.flush_due(now + SETTINGS_WRITE_DEBOUNCE).unwrap();
        broker.apply(
            PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Standard),
            now + SETTINGS_WRITE_DEBOUNCE,
        );
        broker
            .flush_due(now + SETTINGS_WRITE_DEBOUNCE + SETTINGS_WRITE_DEBOUNCE)
            .unwrap();

        let restarted = PreferenceBroker::load(store, now).unwrap();
        assert_eq!(
            restarted.snapshot().editor.workspace_mode,
            EditorWorkspaceMode::Standard
        );
    }

    #[test]
    fn corrupt_settings_are_preserved_before_defaults_are_writable() {
        let directory = TestDirectory::new();
        let store = directory.store();
        fs::write(store.path(), b"not-json").unwrap();
        let loaded = store.load().unwrap();
        let SettingsLoadDisposition::CorruptPreserved { path } = loaded.disposition else {
            panic!("expected corrupt preservation")
        };
        assert_eq!(fs::read(path).unwrap(), b"not-json");
        assert!(!store.path().exists());
        assert!(loaded.persistence_enabled);
    }

    #[test]
    fn old_schema_is_migrated_and_rewritten_after_debounce() {
        let directory = TestDirectory::new();
        let store = directory.store();
        fs::write(
            store.path(),
            br#"{"schema_version":0,"theme":"light","workspace_mode":"expert"}"#,
        )
        .unwrap();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        assert_eq!(
            broker.snapshot().editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
        assert!(broker.flush_due(now + SETTINGS_WRITE_DEBOUNCE).unwrap());
        let decoded = UserPreferences::decode_json(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(decoded.migrated_from, None);
    }

    #[test]
    fn output_settings_survive_restart_after_migrating_the_previous_schema() {
        use runeshot_app::{ImageFormat, RecordingFrameRate};

        let directory = TestDirectory::new();
        let store = directory.store();
        fs::write(
            store.path(),
            br#"{
            "schema_version":1,
            "appearance":{"theme":"dark"},
            "editor":{"workspace_mode":"expert"},
            "capture":{"default_target":"window"}
        }"#,
        )
        .unwrap();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        let screenshots = store.path().with_file_name("Screenshots");
        let recordings = store.path().with_file_name("Recordings");
        for change in [
            PreferenceChange::SetImageFormat(ImageFormat::Jpeg),
            PreferenceChange::SetScreenshotAutoSave(true),
            PreferenceChange::SetScreenshotFolder(Some(screenshots.clone())),
            PreferenceChange::SetRecordingAutoSave(false),
            PreferenceChange::SetRecordingFolder(Some(recordings.clone())),
            PreferenceChange::SetRecordingFrameRate(RecordingFrameRate::Fps60),
        ] {
            assert!(broker.apply(change, now));
        }
        assert!(broker.flush_due(now + SETTINGS_WRITE_DEBOUNCE).unwrap());
        let restarted = PreferenceBroker::load(store, now).unwrap();
        let settings = restarted.snapshot();
        assert_eq!(settings, broker.snapshot());
        assert_eq!(settings.editor.workspace_mode, EditorWorkspaceMode::Expert);
        assert_eq!(settings.screenshot.folder, Some(screenshots));
        assert_eq!(settings.recording.folder, Some(recordings));
    }

    #[test]
    fn future_schema_is_left_untouched_and_writes_are_suppressed() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let source = br#"{"schema_version":999,"future":true}"#;
        fs::write(store.path(), source).unwrap();
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(store.clone(), now).unwrap();
        assert!(broker.apply(
            PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Expert),
            now
        ));
        assert!(!broker.flush_pending().unwrap());
        assert_eq!(fs::read(store.path()).unwrap(), source);
    }

    #[test]
    fn valid_interrupted_temporary_is_recovered_when_destination_is_missing() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let temporary = directory.0.join("settings.json.tmp");
        let mut preferences = UserPreferences::default();
        preferences.apply(PreferenceChange::SetWorkspaceMode(
            EditorWorkspaceMode::Expert,
        ));
        fs::write(&temporary, preferences.to_pretty_json().unwrap()).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(
            loaded.disposition,
            SettingsLoadDisposition::RecoveredInterrupted
        );
        assert_eq!(
            loaded.preferences.editor.workspace_mode,
            EditorWorkspaceMode::Expert
        );
        assert!(store.path().exists());
        assert!(!temporary.exists());
    }

    #[test]
    fn failed_write_backs_off_instead_of_creating_an_idle_spin() {
        let now = Instant::now();
        let mut broker = PreferenceBroker::load(FailingStore, now).unwrap();
        broker.apply(
            PreferenceChange::SetWorkspaceMode(EditorWorkspaceMode::Expert),
            now,
        );
        let due = now + SETTINGS_WRITE_DEBOUNCE;
        assert!(broker.flush_due(due).is_err());
        assert_eq!(broker.time_until_write(due), Some(Duration::from_secs(5)));
    }
}
