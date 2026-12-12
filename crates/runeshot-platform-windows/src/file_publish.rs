//! Crash-conscious atomic publication of already encoded files.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::fs::{File, OpenOptions};
#[cfg(windows)]
use std::io::{self, Write};
#[cfg(windows)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "file_publish_windows.rs"]
mod native;

#[cfg(windows)]
const TEMP_ATTEMPTS: u64 = 64;
#[cfg(windows)]
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AtomicFileErrorKind {
    InvalidDestination,
    CreateTemporary,
    WriteTemporary,
    FlushTemporary,
    ReplaceDestination,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AtomicFileError {
    kind: AtomicFileErrorKind,
    operation: &'static str,
    destination: PathBuf,
    message: String,
}

impl AtomicFileError {
    fn new(
        kind: AtomicFileErrorKind,
        operation: &'static str,
        destination: &Path,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            operation,
            destination: destination.to_path_buf(),
            message: message.into(),
        }
    }

    pub const fn kind(&self) -> AtomicFileErrorKind {
        self.kind
    }

    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    pub fn destination(&self) -> &Path {
        &self.destination
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for AtomicFileError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} failed for {}: {}",
            self.operation,
            self.destination.display(),
            self.message
        )
    }
}

impl Error for AtomicFileError {}

/// Publishes encoded bytes through an exclusive sibling temporary file.
///
/// The temporary is created with `create_new`, fully written, flushed, and
/// `sync_all`'d before one same-volume replacement with write-through semantics.
/// Existing destinations are replaced; on every pre-replace error they remain
/// untouched and the unique temporary is removed best-effort.
pub fn publish_file_atomically(
    destination: impl AsRef<Path>,
    encoded: &[u8],
) -> Result<(), AtomicFileError> {
    let destination = destination.as_ref();
    let file_name = destination.file_name().ok_or_else(|| {
        AtomicFileError::new(
            AtomicFileErrorKind::InvalidDestination,
            "validate atomic file destination",
            destination,
            "destination has no file name",
        )
    })?;
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };

    #[cfg(windows)]
    {
        let (temporary_path, file) = create_unique_temporary(parent, file_name, destination)?;
        let mut temporary = TemporaryFile::new(temporary_path, file);
        temporary.write_and_flush(encoded, destination)?;
        temporary.close();
        native::replace(&temporary.path, destination).map_err(|message| {
            AtomicFileError::new(
                AtomicFileErrorKind::ReplaceDestination,
                "replace destination atomically",
                destination,
                message,
            )
        })?;
        temporary.published = true;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (file_name, parent, encoded);
        Err(AtomicFileError::new(
            AtomicFileErrorKind::Unsupported,
            "publish file atomically",
            destination,
            "Windows write-through replacement is only available on Windows",
        ))
    }
}

#[cfg(windows)]
fn create_unique_temporary(
    parent: &Path,
    file_name: &std::ffi::OsStr,
    destination: &Path,
) -> Result<(PathBuf, File), AtomicFileError> {
    let process_id = std::process::id();
    for _ in 0..TEMP_ATTEMPTS {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut temporary_name = OsString::from(".");
        temporary_name.push(file_name);
        temporary_name.push(format!(".runeshot-{process_id}-{sequence:016x}.tmp"));
        let temporary_path = parent.join(temporary_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
        {
            Ok(file) => return Ok((temporary_path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(AtomicFileError::new(
                    AtomicFileErrorKind::CreateTemporary,
                    "create exclusive sibling temporary file",
                    destination,
                    error.to_string(),
                ));
            }
        }
    }
    Err(AtomicFileError::new(
        AtomicFileErrorKind::CreateTemporary,
        "create exclusive sibling temporary file",
        destination,
        format!("all {TEMP_ATTEMPTS} unique-name attempts collided"),
    ))
}

#[cfg(windows)]
struct TemporaryFile {
    path: PathBuf,
    file: Option<File>,
    published: bool,
}

#[cfg(windows)]
impl TemporaryFile {
    const fn new(path: PathBuf, file: File) -> Self {
        Self {
            path,
            file: Some(file),
            published: false,
        }
    }

    fn write_and_flush(
        &mut self,
        encoded: &[u8],
        destination: &Path,
    ) -> Result<(), AtomicFileError> {
        let Some(file) = self.file.as_mut() else {
            return Err(AtomicFileError::new(
                AtomicFileErrorKind::WriteTemporary,
                "write sibling temporary file",
                destination,
                "temporary file was already closed",
            ));
        };
        file.write_all(encoded).map_err(|error| {
            AtomicFileError::new(
                AtomicFileErrorKind::WriteTemporary,
                "write sibling temporary file",
                destination,
                error.to_string(),
            )
        })?;
        file.flush().map_err(|error| {
            AtomicFileError::new(
                AtomicFileErrorKind::FlushTemporary,
                "flush sibling temporary file",
                destination,
                error.to_string(),
            )
        })?;
        file.sync_all().map_err(|error| {
            AtomicFileError::new(
                AtomicFileErrorKind::FlushTemporary,
                "sync sibling temporary file",
                destination,
                error.to_string(),
            )
        })
    }

    fn close(&mut self) {
        drop(self.file.take());
    }
}

#[cfg(windows)]
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        self.close();
        if !self.published {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn publication_creates_and_replaces_without_temp_residue() {
        let test_directory = unique_test_directory();
        std::fs::create_dir(&test_directory).expect("test directory should be unique");
        let destination = test_directory.join("capture.png");

        publish_file_atomically(&destination, b"first").expect("first publish should succeed");
        assert_eq!(std::fs::read(&destination).expect("read first"), b"first");
        publish_file_atomically(&destination, b"replacement").expect("replacement should succeed");
        assert_eq!(
            std::fs::read(&destination).expect("read replacement"),
            b"replacement"
        );
        let entries = std::fs::read_dir(&test_directory)
            .expect("list test directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("read entries");
        assert_eq!(entries.len(), 1);

        std::fs::remove_file(&destination).expect("remove test destination");
        std::fs::remove_dir(&test_directory).expect("remove empty test directory");
    }

    fn unique_test_directory() -> PathBuf {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "runeshot-atomic-test-{}-{sequence:016x}",
            std::process::id()
        ))
    }
}
