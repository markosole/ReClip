//! Side-effect-free path construction for atomic file publication.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Paths needed by an external sink to write, flush, close, and atomically rename an export.
///
/// Constructing this value performs no filesystem access and therefore cannot reserve the
/// temporary name. The sink must supply a process-unique token, create `temporary()` with
/// exclusive-create semantics, retry with a new token on collision, flush and close the file,
/// and only then atomically replace `destination()`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AtomicWritePaths {
    destination: PathBuf,
    temporary: PathBuf,
}

impl AtomicWritePaths {
    pub fn new(
        destination: impl Into<PathBuf>,
        unique_token: impl AsRef<std::ffi::OsStr>,
    ) -> Result<Self, SinkPathError> {
        let destination = destination.into();
        let file_name = destination
            .file_name()
            .filter(|name| !name.is_empty())
            .ok_or(SinkPathError::MissingFileName)?;
        let unique_token = unique_token.as_ref();
        let token_is_safe = unique_token.to_str().is_some_and(|token| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        });
        if !token_is_safe {
            return Err(SinkPathError::InvalidUniqueToken);
        }
        let mut temporary_name = OsString::from(".");
        temporary_name.push(file_name);
        temporary_name.push(".");
        temporary_name.push(unique_token);
        temporary_name.push(".partial");
        let temporary = destination
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(temporary_name);
        if temporary == destination {
            return Err(SinkPathError::TemporaryMatchesDestination);
        }
        Ok(Self {
            destination,
            temporary,
        })
    }

    pub fn destination(&self) -> &Path {
        &self.destination
    }

    pub fn temporary(&self) -> &Path {
        &self.temporary
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum SinkPathError {
    #[error("export destination must include a file name")]
    MissingFileName,
    #[error("atomic-write unique token must be one non-empty path component")]
    InvalidUniqueToken,
    #[error("temporary and final export paths must differ")]
    TemporaryMatchesDestination,
}
