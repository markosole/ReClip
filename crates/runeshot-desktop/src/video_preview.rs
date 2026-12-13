//! Workflow for one Rune preview window and one video output job at a time.

use std::collections::HashSet;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rune::{App, AppHandle, WindowSpec};
use runeshot_app::RecordingPreferences;
use runeshot_platform_windows::{
    WindowsClipboard, copy_video_to_clipboard, pick_output_folder, reveal_recording,
    save_recording_copy, trim_recording,
};
use runeshot_ui::video_preview::{
    PreviewAction, PreviewState, preview_closed, preview_spec, preview_visibility,
};
use runeshot_ui::{State, ThemeMode, UiIntent};

type ReadyPreview = (u64, AppHandle<PreviewState>);

struct Output {
    window_id: u64,
    job: Job,
    result: Result<Option<File>, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct File {
    path: PathBuf,
    durable: bool,
}

struct Preview {
    id: u64,
    file: File,
    stem: String,
    app: Option<AppHandle<PreviewState>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Job {
    Save,
    Copy,
    Reveal,
    Trim(std::ops::Range<Duration>),
    Discard,
}

pub(crate) struct PreviewHost {
    current: Option<Preview>,
    next_id: u64,
    busy: bool,
    ready: Arc<Mutex<Option<ReadyPreview>>>,
    output: SyncSender<Output>,
    receiver: Receiver<Output>,
}

impl Default for PreviewHost {
    fn default() -> Self {
        let (output, receiver) = mpsc::sync_channel(1);
        Self {
            current: None,
            next_id: 1,
            busy: false,
            ready: Arc::new(Mutex::new(None)),
            output,
            receiver,
        }
    }
}

impl PreviewHost {
    pub(crate) fn is_busy(&self) -> bool {
        self.busy
    }

    pub(crate) fn set_theme(&self, theme: ThemeMode) {
        if let Some(app) = self
            .current
            .as_ref()
            .and_then(|preview| preview.app.as_ref())
        {
            app.update(move |state, _| state.set_theme(theme));
        }
    }

    pub(crate) fn close(&mut self) -> Option<PathBuf> {
        let current = self.current.take()?;
        if let Some(app) = current.app {
            app.close();
        }
        (!current.file.durable).then_some(current.file.path)
    }

    pub(crate) fn open(
        &mut self,
        main: &AppHandle<State>,
        wake: &Sender<UiIntent>,
        path: PathBuf,
        durable: bool,
        theme: ThemeMode,
    ) -> Option<PathBuf> {
        let retained = self.close();
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let stem = path.file_stem().map_or_else(
            || "ReClip recording".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.current = Some(Preview {
            id,
            file: File {
                path: path.clone(),
                durable,
            },
            stem,
            app: None,
        });

        let wake = wake.clone();
        let ready = Arc::clone(&self.ready);
        main.update(move |_, _| {
            let state_wake = wake.clone();
            let editor = App::new(preview_spec())
                .init(move || PreviewState::new(id, path, durable, theme, state_wake))
                .tab_visits_controls(true)
                .release_gpu_when_closed()
                .on_visibility(preview_visibility)
                .on_close(preview_closed);
            let handle = editor.handle();
            rune::open_window(WindowSpec::from_app(
                format!("recording-preview-{id}"),
                editor,
            ))
            .focus();
            let replaced = ready
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace((id, handle));
            if let Some((_, app)) = replaced {
                app.close();
            }
            let _ = wake.send(UiIntent::VideoPreviewReady);
        });
        retained
    }

    pub(crate) fn dispatch(
        &mut self,
        window_id: u64,
        action: PreviewAction,
        preferences: &RecordingPreferences,
        wake: &Sender<UiIntent>,
    ) -> Option<String> {
        let preview = self
            .current
            .as_ref()
            .filter(|preview| preview.id == window_id)?;
        let job = match action {
            PreviewAction::Closed => {
                return self
                    .close()
                    .map(|path| format!("Unsaved recording retained at {}", path.display()));
            }
            PreviewAction::Save => Job::Save,
            PreviewAction::Copy => Job::Copy,
            PreviewAction::Reveal => Job::Reveal,
            PreviewAction::AcceptTrim(range) if range.start < range.end => Job::Trim(range),
            PreviewAction::Discard if !preview.file.durable => Job::Discard,
            _ => return None,
        };
        if self.busy {
            set_error(
                preview,
                "Another video output is in progress. Try again when it finishes.".to_owned(),
            );
            return None;
        }

        let file = preview.file.clone();
        let preferences = preferences.clone();
        let stem = preview.stem.clone();
        let output = self.output.clone();
        let wake = wake.clone();
        match std::thread::Builder::new()
            .name("runeshot-video-output".to_owned())
            .spawn(move || {
                let result = process_job(&job, &file, &preferences, &stem);
                let _ = output.send(Output {
                    window_id,
                    job,
                    result,
                });
                let _ = wake.send(UiIntent::VideoPreviewReady);
            }) {
            Ok(_) => self.busy = true,
            Err(error) => set_error(preview, format!("Could not start video output: {error}")),
        }
        None
    }

    pub(crate) fn drain(&mut self, theme: ThemeMode) -> Option<String> {
        let ready = self
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((id, handle)) = ready {
            if let Some(preview) = self.current.as_mut().filter(|preview| preview.id == id) {
                handle.update(move |state, _| state.set_theme(theme));
                preview.app = Some(handle);
            } else {
                handle.close();
            }
        }
        let output = self.receiver.try_recv().ok()?;
        self.busy = false;
        Some(self.output_ready(output.window_id, &output.job, output.result))
    }

    fn output_ready(
        &mut self,
        window_id: u64,
        job: &Job,
        result: Result<Option<File>, String>,
    ) -> String {
        let preview = self
            .current
            .as_mut()
            .filter(|preview| preview.id == window_id);
        match result {
            Ok(Some(file)) => {
                let status = if file.durable {
                    format!("Video saved to {}", file.path.display())
                } else {
                    "Trim accepted. Save video to keep this recording.".to_owned()
                };
                if let Some(preview) = preview {
                    let previous = std::mem::replace(&mut preview.file, file.clone());
                    if let Some(app) = &preview.app {
                        let output_status = status.clone();
                        app.update(move |state, _| {
                            state.set_source(file.path, file.durable, &output_status);
                            if !previous.durable {
                                retire(previous.path);
                            }
                        });
                    }
                    status
                } else if file.durable {
                    status
                } else {
                    format!("Trimmed recording retained at {}", file.path.display())
                }
            }
            Ok(None) if *job != Job::Discard => {
                let message = match job {
                    Job::Copy => "Video copied to clipboard",
                    Job::Reveal => "Recording located in File Explorer",
                    _ => "Save canceled",
                };
                if let Some(app) = preview.and_then(|preview| preview.app.as_ref()) {
                    app.update(move |state, _| state.finish_action(message.to_owned()));
                }
                message.to_owned()
            }
            Ok(None) => {
                if preview.is_some() {
                    let _ = self.close();
                }
                "Recording discarded".to_owned()
            }
            Err(error) => {
                let message = format!("Could not finish video output: {error}");
                if let Some(preview) = preview {
                    if *job == Job::Discard
                        && let Some(app) = &preview.app
                    {
                        let file = preview.file.clone();
                        let status = message.clone();
                        app.update(move |state, _| {
                            state.set_source(file.path, file.durable, &status);
                        });
                    } else {
                        set_error(preview, message.clone());
                    }
                }
                message
            }
        }
    }
}

fn set_error(preview: &Preview, error: String) {
    if let Some(app) = &preview.app {
        app.update(move |state, _| state.finish_action(error));
    }
}

fn process_job(
    job: &Job,
    source: &File,
    prefs: &RecordingPreferences,
    stem: &str,
) -> Result<Option<File>, String> {
    match job {
        Job::Copy => copy_recording(&source.path, source.durable)?,
        Job::Reveal => reveal_recording(&source.path)?,
        Job::Discard => remove_pending(&source.path)?,
        Job::Save => {
            let folder = if prefs.auto_save {
                let configured = crate::recording::video_output_folder(prefs.folder.as_deref())?;
                if source.durable {
                    let Some(chosen) = pick_output_folder(Some(&configured))? else {
                        return Ok(None);
                    };
                    chosen
                } else {
                    configured
                }
            } else {
                crate::recording::video_output_folder(None)?
            };
            return save_to_folder(source, &folder).map(Some);
        }
        Job::Trim(range) => {
            let folder = crate::recording::recording_work_folder(prefs)?;
            let path = destination(&folder, &format!("{stem}-trimmed"));
            let path = trim_recording(&source.path, range.clone(), Some(&path))?;
            return Ok(Some(File {
                path,
                durable: prefs.auto_save,
            }));
        }
    }
    Ok(None)
}

fn save_to_folder(source: &File, folder: &Path) -> Result<File, String> {
    if source.durable && source.path.parent() == Some(folder) && source.path.is_file() {
        return Ok(source.clone());
    }
    let name = source
        .path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let path = destination(folder, &name);
    save_recording_copy(&source.path, &path)?;
    Ok(File {
        path,
        durable: true,
    })
}

fn destination(folder: &Path, stem: &str) -> PathBuf {
    let mut path = folder.join(format!("{stem}.mp4"));
    for index in 2.. {
        if !path.exists() {
            break;
        }
        path = folder.join(format!("{stem}-{index}.mp4"));
    }
    path
}

fn clipboard_cache_base() -> PathBuf {
    crate::verification::test_profile().map_or_else(std::env::temp_dir, Path::to_path_buf)
}

fn clipboard_cache(base: &Path) -> PathBuf {
    base.join("RuneShot").join("Clipboard")
}

pub(crate) fn cleanup_recording_clipboard() -> Result<(), String> {
    let candidates =
        cached_recordings(&clipboard_cache_base()).map_err(|error| error.to_string())?;
    if candidates.is_empty() {
        return Ok(());
    }
    WindowsClipboard
        .with_file_drop_paths(|paths| remove_unreferenced_recordings(&candidates, paths))
        .map_err(|error| error.to_string())
}

fn cached_recordings(base: &Path) -> io::Result<Vec<PathBuf>> {
    let cache = clipboard_cache(base);
    let contents = match std::fs::read_dir(&cache) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let actual = cache.canonicalize()?;
    let expected = clipboard_cache(&base.canonicalize()?);
    if clipboard_path_key(&actual) != clipboard_path_key(&expected) {
        return Err(io::Error::other(
            "the recording clipboard cache is redirected",
        ));
    }

    let mut candidates = Vec::new();
    for entry in contents {
        let entry = entry?;
        let path = actual.join(entry.file_name());
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
            && entry.file_type()?.is_file()
        {
            candidates.push(path);
        }
    }
    Ok(candidates)
}

fn remove_unreferenced_recordings(candidates: &[PathBuf], clipboard_paths: &[PathBuf]) {
    let clipboard: HashSet<_> = clipboard_paths
        .iter()
        .map(|path| clipboard_path_key(path))
        .collect();
    for path in candidates {
        if !clipboard.contains(&clipboard_path_key(path))
            && let Err(error) = std::fs::remove_file(path)
            && error.kind() != ErrorKind::NotFound
        {
            eprintln!(
                "Could not delete stale recording clipboard file {}: {error}",
                path.display()
            );
        }
    }
}

fn clipboard_path_key(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        return format!(r"\\{unc}");
    }
    if let Some(dos) = path.strip_prefix(r"\\?\") {
        return dos.to_owned();
    }
    path
}

// A Windows file clipboard holds paths. Keep an independent temporary link so a later
// trim, save or discard can retire the pending source while paste still works.
pub(crate) fn copy_recording(source: &Path, durable: bool) -> Result<(), String> {
    static LAST_LINK: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut last = LAST_LINK.lock().unwrap_or_else(PoisonError::into_inner);
    let link = if durable {
        None
    } else {
        let cache = clipboard_cache(&clipboard_cache_base());
        std::fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
        let name = source.file_stem().unwrap_or_default().to_string_lossy();
        let path = destination(&cache, &name);
        if std::fs::hard_link(source, &path).is_err() {
            save_recording_copy(source, &path)?;
        }
        Some(path)
    };
    let result = copy_video_to_clipboard(link.as_deref().unwrap_or(source));
    if let Some(stale) = if result.is_ok() {
        std::mem::replace(&mut *last, link)
    } else {
        link
    } {
        retire(stale);
    }
    result
}

fn retire(path: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("runeshot-video-cleanup".to_owned())
        .spawn(move || {
            if let Err(error) = remove_pending(&path) {
                eprintln!(
                    "Could not delete temporary recording at {}: {error}",
                    path.display()
                );
            }
        });
}

fn remove_pending(path: &Path) -> Result<(), String> {
    for _ in 0..10 {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            // The native decoder can still be releasing its file after the surface is dropped.
            Err(error) if error.raw_os_error() == Some(32) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Windows is still using this recording file".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_cache_cleanup_keeps_current_paths_and_only_removes_stale_mp4_files() {
        let base = std::env::temp_dir().join(format!(
            "reclip-clipboard-cache-{}",
            runeshot_domain::RecordingSessionId::new()
        ));
        let cache = clipboard_cache(&base);
        let nested = cache.join("other");
        std::fs::create_dir_all(&nested).unwrap();
        let current = cache.join("ReClip-current.mp4");
        let also_current = cache.join("ReClip-also-current.mp4");
        let stale = cache.join("ReClip-stale.MP4");
        let unrelated = cache.join("note.txt");
        let nested_file = nested.join("recording.mp4");
        let saved_recording = base.join("saved.mp4");
        for path in [
            &current,
            &also_current,
            &stale,
            &unrelated,
            &nested_file,
            &saved_recording,
        ] {
            std::fs::write(path, b"recording contents").unwrap();
        }

        let candidates = cached_recordings(&base).unwrap();
        assert_eq!(candidates.len(), 3);
        // A Windows file drop can use an ordinary DOS path while read_dir returns a
        // canonical verbatim path. Different casing still names the same recording.
        let active_paths = [
            PathBuf::from(clipboard_path_key(&current.canonicalize().unwrap())),
            also_current.canonicalize().unwrap(),
            saved_recording.clone(),
        ];
        remove_unreferenced_recordings(&candidates, &active_paths);
        assert!(!stale.exists());
        for path in [
            &current,
            &also_current,
            &unrelated,
            &nested_file,
            &saved_recording,
        ] {
            assert_eq!(std::fs::read(path).unwrap(), b"recording contents");
        }

        remove_unreferenced_recordings(&cached_recordings(&base).unwrap(), &[]);
        assert!(!current.exists() && !also_current.exists());
        for path in [&unrelated, &nested_file, &saved_recording] {
            std::fs::remove_file(path).unwrap();
        }
        for path in [&nested, &cache, &base.join("RuneShot"), &base] {
            std::fs::remove_dir(path).unwrap();
        }
    }

    #[test]
    fn closing_keeps_pending_file_and_ignores_stale_window_intents() {
        let mut preview = PreviewHost::default();
        let path = PathBuf::from("pending.mp4");
        preview.current = Some(Preview {
            id: 12,
            file: File {
                path: path.clone(),
                durable: false,
            },
            stem: "pending".to_owned(),
            app: None,
        });
        let (wake, _) = mpsc::channel();
        assert_eq!(
            preview.dispatch(
                11,
                PreviewAction::Closed,
                &RecordingPreferences::default(),
                &wake
            ),
            None
        );
        assert_eq!(preview.close(), Some(path));
        assert!(preview.current.is_none());
    }

    #[test]
    fn a_late_trim_completion_reports_recovery_without_switching_the_newer_preview() {
        let mut preview = PreviewHost::default();
        let current = File {
            path: PathBuf::from("current.mp4"),
            durable: true,
        };
        preview.current = Some(Preview {
            id: 23,
            file: current.clone(),
            stem: "current".to_owned(),
            app: None,
        });
        let trimmed = File {
            path: PathBuf::from("recovered.mp4"),
            durable: false,
        };
        let message = preview.output_ready(
            22,
            &Job::Trim(Duration::ZERO..Duration::from_secs(1)),
            Ok(Some(trimmed)),
        );
        assert!(message.contains("recovered.mp4"));
        assert_eq!(preview.current.unwrap().file, current);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires a native MP4 fixture in RUNESHOT_TRIM_TEST_INPUT"]
    fn trim_of_saved_file_follows_current_auto_save_setting() {
        let original = File {
            path: PathBuf::from(std::env::var_os("RUNESHOT_TRIM_TEST_INPUT").unwrap()),
            durable: true,
        };
        let stem = format!(
            "preview-policy-{}",
            runeshot_domain::RecordingSessionId::new()
        );
        let folder = std::env::temp_dir().join(&stem);
        let mut prefs = RecordingPreferences {
            folder: Some(folder.clone()),
            auto_save: false,
            ..RecordingPreferences::default()
        };
        let trim = Job::Trim(Duration::from_millis(250)..Duration::from_millis(900));
        let pending = process_job(&trim, &original, &prefs, &stem)
            .unwrap()
            .unwrap();
        assert!(!pending.durable);
        assert!(pending.path.is_file());
        assert!(!folder.exists());
        assert_eq!(
            pending.path.parent().unwrap().file_name().unwrap(),
            "PendingRecordings"
        );
        prefs.auto_save = true;
        let saved = process_job(&trim, &original, &prefs, &stem)
            .unwrap()
            .unwrap();
        assert!(saved.durable);
        assert!(saved.path.starts_with(&folder));
        assert!(saved.path.is_file() && original.path.is_file());
        for file in [pending, saved] {
            std::fs::remove_file(file.path).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn manual_output_uses_configured_destination_and_keeps_source_until_handoff() {
        let root = std::env::temp_dir().join(format!(
            "runeshot-preview-save-{}",
            runeshot_domain::RecordingSessionId::new()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let folder = root.join("dest");
        let path = root.join("Clip.mp4");
        std::fs::write(&path, b"original").unwrap();
        let source = File {
            path,
            durable: false,
        };
        let first = save_to_folder(&source, &folder).unwrap();
        assert!(first.durable);
        assert_eq!(first.path, folder.join("Clip.mp4"));
        let second = save_to_folder(&source, &folder).unwrap();
        assert_ne!(first.path, second.path);
        for file in [&source, &first, &second] {
            assert_eq!(std::fs::read(&file.path).unwrap(), b"original");
        }
        assert_eq!(
            process_job(
                &Job::Discard,
                &source,
                &RecordingPreferences::default(),
                "Clip"
            )
            .unwrap(),
            None
        );
        assert!(!source.path.exists());
        for file in [first, second] {
            std::fs::remove_file(file.path).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
